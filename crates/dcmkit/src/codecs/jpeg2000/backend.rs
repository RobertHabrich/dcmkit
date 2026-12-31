//! Decoding with `openjp2`: the codestream it gets, and what it gives back.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use openjp2::{CoreImage, DecodeLimits, Decoder, J2KFormat, Stream};

use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::headers::{MainHeader, Progression, TileParts, marker};
use crate::codecs::jpeg2000::memory::TileNeeds;
use crate::codecs::jpeg2000::walk;

/// What the codestream decodes to.
pub(super) struct Image {
    /// The samples of each component, by rows.
    pub(super) components: Vec<Vec<i32>>,
    /// The bytes of the data of all tiles that follow their last packets.
    pub(super) surplus: u64,
}

/// Decodes the codestream in `bytes`, whose headers are `header` and `parts`. A tile whose data does not
/// hold all the packets that `needs` has for it is an error. `openjp2` is told to allocate at most `most`
/// bytes.
pub(super) fn decode(
    bytes: &[u8],
    header: &MainHeader<'_>,
    parts: &TileParts<'_>,
    needs: &[TileNeeds],
    most: u64,
) -> Result<Image, Jpeg2000Error> {
    let codestream = canonical(bytes, header, parts, needs)?;
    // Its own functions that take bytes catch a panic, but do not say how much of the data was used.
    // Nothing that a panic could leave in between outlives this call but its table of workspaces, which
    // it means to be used after one.
    let decoded = catch_unwind(AssertUnwindSafe(|| run(codestream, most)));
    let (image, found) = decoded.unwrap_or_else(|panic| {
        let message = format!("internal decoder panic: {}", text(&*panic));
        Err(Jpeg2000Error::Undecodable { message })
    })?;

    let mut surplus = 0;
    for (((number, tile), needed), found) in (0..).zip(&parts.tiles).zip(needs).zip(&found) {
        if found.packets != needed.packets || found.len > count(tile.len) {
            return Err(Jpeg2000Error::MissingPackets {
                tile: number,
                packets: needed.packets,
                len: count(tile.len),
            });
        }
        surplus += count(tile.len) - found.len;
    }
    let [width, height] = header.size.image();
    let samples = u64::from(width) * u64::from(height);
    let complete = found.len() == parts.tiles.len()
        && image.comps.len() == header.size.components.len()
        && (image.comps.iter()).all(|component| count(component.data.len()) == samples);
    if !complete {
        let message = "the decoder returned an image of another size".to_owned();
        return Err(Jpeg2000Error::Undecodable { message });
    }
    let components = image.comps.into_iter().map(|component| component.data);
    Ok(Image {
        components: components.collect(),
        surplus,
    })
}

/// What a panic says.
fn text(panic: &(dyn Any + Send)) -> &str {
    let text = panic.downcast_ref::<&str>().copied();
    text.or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message")
}

/// What was read of a tile.
struct Found {
    packets: u64,
    /// The bytes of its data that its packets took.
    len: u64,
}

fn run(codestream: Vec<u8>, most: u64) -> Result<(CoreImage, Vec<Found>), Jpeg2000Error> {
    let undecodable = |error: openjp2::Error| Jpeg2000Error::Undecodable {
        message: error.to_string(),
    };
    let mut decoder = Decoder::new(J2KFormat::J2K).map_err(undecodable)?;
    decoder.set_strict(true).map_err(undecodable)?;
    let limits = DecodeLimits::new().max_mem_alloc(most);
    decoder.set_limits(limits).map_err(undecodable)?;
    let mut stream = Stream::from_bytes(codestream);
    decoder.read_header(&mut stream).map_err(undecodable)?;
    let image = decoder.decode(&mut stream).map_err(undecodable)?;
    let index = decoder.cstr_index().unwrap_or_default();
    let found = index.tiles.iter().map(|tile| {
        let packets = &tile.packet_index;
        let lens = packets
            .iter()
            .map(|packet| u64::try_from(packet.end_pos - packet.start_pos).unwrap_or(u64::MAX));
        Found {
            packets: count(packets.len()),
            len: lens.fold(0, u64::saturating_add),
        }
    });
    Ok((image, found.collect()))
}

/// The codestream in the form that `openjp2` cannot misunderstand, with the same samples:
/// - each tile is one tile-part, so that it does not matter how many the others stated;
/// - only the segments that decoding needs are there;
/// - each tile has the progressions that count for it in one segment POC of its own, within the bounds of
///   what it has, and the main header has none: `openjp2` would add those of a tile to them;
/// - it ends with EOC;
/// - the data of each tile has a byte 0 after it, by which data that end too early show: `openjp2` takes
///   the bits of a packet header that are not there for 0, and would return an image without the rest.
///   Of data that are complete, that byte stays unread.
fn canonical(
    bytes: &[u8],
    header: &MainHeader<'_>,
    parts: &TileParts<'_>,
    needs: &[TileNeeds],
) -> Result<Vec<u8>, Jpeg2000Error> {
    const SOT_LEN: usize = 12;
    let components = header.size.components.len();
    let mut of_tiles: Vec<_> = parts.parts.iter().collect();
    // Stable: those of a tile stay in their order.
    of_tiles.sort_by_key(|part| part.tile);

    let kept = header.segments.iter().chain(&parts.segments);
    let kept: usize = kept.map(ExactSizeIterator::len).sum();
    let data: usize = parts.tiles.iter().map(|tile| tile.len).sum();
    let mut all = Vec::with_capacity(4 + kept + data + parts.tiles.len() * (SOT_LEN + 3));
    all.extend([0xFF, marker::SOC]);
    for segment in &header.segments {
        all.extend(&bytes[segment.clone()]);
    }
    for of_tile in of_tiles.chunk_by(|one, next| one.tile == next.tile) {
        let start = all.len();
        all.extend([0xFF, marker::SOT, 0, 10]);
        all.extend(of_tile[0].tile.to_be_bytes());
        // Its length, the first tile-part, of one.
        all.extend([0, 0, 0, 0, 0, 1]);
        for part in of_tile {
            for segment in &parts.segments[part.segments.clone()] {
                all.extend(&bytes[segment.clone()]);
            }
        }
        let number = usize::from(of_tile[0].tile);
        if let (Some(tile), Some(needed)) = (parts.tiles.get(number), needs.get(number)) {
            let number = of_tile[0].tile.into();
            // After COD, as `openjp2` holds it against the layers that there are by then.
            let order = walk::changes(header, number, tile, needed.resolutions)?;
            write_order(&order, components, &mut all);
        }
        all.extend([0xFF, marker::SOD]);
        for part in of_tile {
            all.extend(&bytes[part.data.clone()]);
        }
        all.push(0);
        let length = all.len() - start;
        let length = u32::try_from(length).map_err(|_| Jpeg2000Error::Undecodable {
            message: format!("a tile has {length} bytes, more than a tile-part can have"),
        })?;
        all[start + 6..start + 10].copy_from_slice(&length.to_be_bytes());
    }
    all.extend([0xFF, marker::EOC]);
    Ok(all)
}

/// Writes the segment POC with these progressions, if there are any (T.800 §A.6.6).
fn write_order(progressions: &[Progression], components: usize, to: &mut Vec<u8>) {
    if progressions.is_empty() {
        return;
    }
    let wide = components >= 257;
    let start = to.len();
    to.extend([0xFF, marker::POC, 0, 0]);
    let component = |number: u16, to: &mut Vec<u8>| {
        let [high, low] = number.to_be_bytes();
        if wide {
            to.push(high);
        }
        to.push(low);
    };
    for progression in progressions {
        let [first_resolution, end_resolution] = progression.resolutions;
        let [first_component, end_component] = progression.components;
        to.push(first_resolution);
        component(first_component, to);
        to.extend(progression.layers.to_be_bytes());
        to.push(end_resolution);
        component(end_component, to);
        to.push(progression.order.number());
    }
    // There are 31 at most, of 9 bytes.
    let length = u16::try_from(to.len() - start - 2).unwrap_or(u16::MAX);
    to[start + 2..start + 4].copy_from_slice(&length.to_be_bytes());
}
