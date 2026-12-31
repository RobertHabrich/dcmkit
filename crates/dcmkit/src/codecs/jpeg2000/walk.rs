//! How long `openjp2` takes to find the packets of a codestream, and the code blocks in them, worked out
//! from the headers alone.
//!
//! Decoding a sample takes a time that depends little on the codestream, and reading a byte as well. But
//! `openjp2` also looks where nothing is. For an order by position it goes over a grid as wide as the
//! narrowest precinct of any component and as high as the lowest one, once for each resolution level,
//! component and progression, and a segment POC of 200 bytes can have 31 progressions. In a packet it
//! looks at each code block, whether the packet has any of it or not. So a codestream of 2000 bytes can
//! take it 20 seconds, whatever memory it needs.
//!
//! What the data say can cost time as well, for each code block, so that these are limited too.

use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::headers::{MainHeader, Order, Progression, Size, Tile};
use crate::codecs::jpeg2000::memory::{layers, style};

/// The steps that finding the packets may take for each sample of the image. One is a position of the
/// grid at one resolution level of one component, which takes 2 to 4 ns. So they all take 30 to 60 ns, and
/// less than decoding a sample of an image that was compressed without a loss, which is 80 to 180 ns.
///
/// Precincts of 2 by 2 samples, the smallest there are but for the lowest resolution level, take a quarter
/// of a step for each sample and resolution level, of which there are 33 at most. So precincts alone
/// do not take an image over this, whatever the order, if its components are cut alike.
const STEPS_PER_SAMPLE: u64 = 16;
/// Those that every image may take, however small: up to 4 ms.
const LEAST_STEPS: u64 = 1 << 20;

/// What else takes time, in steps: the lists for a resolution level of a component of a tile, in each
/// progression.
const LEVEL: u64 = 2;
/// A code block in a packet: the way to it in the tag tree.
const BLOCK: u64 = 4;
/// The layers in which a code block can be looked at without a bit of data for that: `openjp2` takes a
/// value in a tag tree for known at 999.
const LAYERS_WITHOUT_DATA: u64 = 999;

/// The samples for each code block of an image, at least, beyond [`LEAST_BLOCKS`]: those of a block of 16 by
/// 16. The missing bit planes of a code block are a number in a tag tree, and `openjp2` tries each up to 999
/// to find it. A few bits can say so for all blocks of a precinct, which takes up to 20 us for each of them,
/// and with this limit about as long as decoding the samples of a large image.
const SAMPLES_PER_BLOCK: u64 = 256;
/// The code blocks that every image may have, however small: 4 million samples in blocks of 4 by 4, and up to 5 s.
const LEAST_BLOCKS: u64 = 1 << 18;

/// The most progressions of a tile that `openjp2` reads.
const MOST_PROGRESSIONS: usize = 31;

/// How a tile is cut.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cut {
    pub(super) number: u32,
    pub(super) layers: u16,
    /// The most resolution levels that a component has.
    pub(super) resolutions: u8,
    pub(super) packets: u64,
    /// The code blocks of all components.
    pub(super) blocks: u64,
    /// The positions of the grid that an order by position goes over.
    pub(super) positions: u64,
}

/// The samples of an image of this size, in all components.
fn samples(size: &Size) -> u64 {
    let [width, height] = size.image().map(u64::from);
    (width.saturating_mul(height)).saturating_mul(count(size.components.len()))
}

/// The most steps for an image of this size.
pub(super) fn limit(size: &Size) -> u64 {
    (samples(size).saturating_mul(STEPS_PER_SAMPLE)).saturating_add(LEAST_STEPS)
}

/// Checks that an image of this size may have so many code blocks.
pub(super) fn check_blocks(blocks: u64, size: &Size) -> Result<(), Jpeg2000Error> {
    let limit = samples(size) / SAMPLES_PER_BLOCK + LEAST_BLOCKS;
    if blocks > limit {
        return Err(Jpeg2000Error::TooManyBlocks { blocks, limit });
    }
    Ok(())
}

pub(super) fn check(steps: u64, limit: u64) -> Result<(), Jpeg2000Error> {
    if steps > limit {
        return Err(Jpeg2000Error::TooManySteps { steps, limit });
    }
    Ok(())
}

/// The steps for the lists of all progressions. An error if a tile has more of these than can be read.
pub(super) fn of_lists(header: &MainHeader<'_>, tiles: &[Tile<'_>]) -> Result<u64, Jpeg2000Error> {
    let mut steps = 0_u64;
    for (number, tile) in (0..).zip(tiles) {
        let levels: u64 = (0..header.size.components.len())
            .map(|component| u64::from(style(header, tile, component).levels) + 1)
            .sum();
        let progressions = count(stated(header, number, tile)?.len().max(1));
        steps = steps.saturating_add(levels * progressions * LEVEL);
    }
    Ok(steps)
}

/// The steps for the packets of `tile`, beyond those that its data are read in.
pub(super) fn of_packets(
    header: &MainHeader<'_>,
    tile: &Tile<'_>,
    cut: &Cut,
) -> Result<u64, Jpeg2000Error> {
    let looks = u64::from(cut.layers).min(LAYERS_WITHOUT_DATA);
    let mut steps = cut.blocks.saturating_mul(looks).saturating_mul(BLOCK);
    if !stated(header, cut.number, tile)?.is_empty() {
        let changes = changes(header, cut.number, tile, cut.resolutions)?;
        if changes.is_empty() {
            // None of its packets is in them, and there is no other order for these.
            return Err(Jpeg2000Error::MissingPackets {
                tile: cut.number,
                packets: cut.packets,
                len: count(tile.len),
            });
        }
        for progression in &changes {
            steps = steps.saturating_add(of_progression(progression, cut));
        }
        // Each one goes past the packets that came before.
        let again = cut.packets.saturating_mul(count(changes.len()) - 1);
        return Ok(steps.saturating_add(again));
    }
    let whole = Progression {
        resolutions: [0, cut.resolutions],
        components: [
            0,
            u16::try_from(header.size.components.len()).unwrap_or(u16::MAX),
        ],
        layers: cut.layers,
        order: (tile.parameters.as_ref())
            .and_then(|own| own.coding.as_ref())
            .unwrap_or(&header.coding)
            .order,
    };
    Ok(steps.saturating_add(of_progression(&whole, cut)))
}

fn of_progression(progression: &Progression, cut: &Cut) -> u64 {
    let [first, end] = progression.resolutions;
    let resolutions = u64::from(end - first);
    let [first, end] = progression.components;
    let components = u64::from(end - first);
    let places = match progression.order {
        Order::Lrcp | Order::Rlcp => progression.layers.into(),
        Order::Rpcl | Order::Pcrl | Order::Cprl => cut.positions,
    };
    (places.saturating_mul(resolutions)).saturating_mul(components)
}

/// The progressions that the headers state for `tile`: its own, or else those of the main header (T.800
/// §A.6.6). None if the order is that of the segment COD.
fn stated<'h>(
    header: &'h MainHeader<'_>,
    number: u32,
    tile: &'h Tile<'_>,
) -> Result<&'h [Progression], Jpeg2000Error> {
    let own = tile.parameters.as_ref().map(|own| &own.progressions);
    let stated = own
        .filter(|own| !own.is_empty())
        .unwrap_or(&header.parameters.progressions);
    if stated.len() > MOST_PROGRESSIONS {
        return Err(Jpeg2000Error::Progressions { tile: number });
    }
    Ok(stated)
}

/// These progressions with the bounds that `tile` has, for `openjp2`, which goes over everything up to
/// those that are stated. One with nothing of the tile is left out.
pub(super) fn changes(
    header: &MainHeader<'_>,
    number: u32,
    tile: &Tile<'_>,
    resolutions: u8,
) -> Result<Vec<Progression>, Jpeg2000Error> {
    let components = u16::try_from(header.size.components.len()).unwrap_or(u16::MAX);
    let layers = layers(header, tile);
    let mut found = Vec::new();
    for progression in stated(header, number, tile)? {
        let within = Progression {
            resolutions: progression.resolutions.map(|bound| bound.min(resolutions)),
            components: progression.components.map(|bound| bound.min(components)),
            layers: progression.layers.min(layers),
            order: progression.order,
        };
        let [first_resolution, end_resolution] = within.resolutions;
        let [first_component, end_component] = within.components;
        if first_resolution == end_resolution || first_component == end_component {
            continue;
        }
        // Its end takes a byte if there are 256 components, and `openjp2` does not know what 0 is.
        if end_component == 256 && components == 256 {
            return Err(Jpeg2000Error::Progressions { tile: number });
        }
        found.push(within);
    }
    Ok(found)
}
