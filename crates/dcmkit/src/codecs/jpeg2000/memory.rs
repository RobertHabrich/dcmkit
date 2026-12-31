//! How much memory `openjp2` takes to decode a codestream, and how many packets there have to be, both
//! worked out from the headers alone, and with them how long it looks for these (`walk`).
//!
//! The codestream says how finely an image is cut into tiles, precincts, code blocks and layers, and
//! `openjp2` allocates for each of them before it looks for data. So a codestream of a hundred bytes can
//! ask for gigabytes, whatever the size of the image. `openjp2` has a limit, but it is on single
//! allocations and leaves some out.

use crate::codecs::decode::count;
use crate::codecs::jpeg2000::Jpeg2000Error;
use crate::codecs::jpeg2000::headers::{MOST_RESOLUTIONS, MainHeader, Size, Style, Tile};
use crate::codecs::jpeg2000::walk;

/// What decoding takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Needs {
    /// The bytes `openjp2` allocates, beside the codestream.
    pub(super) bytes: u64,
    pub(super) tiles: Vec<TileNeeds>,
}

/// What there is of a tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TileNeeds {
    /// Its packets: one for each layer, component, resolution level and precinct (T.800 §B.9).
    pub(super) packets: u64,
    /// The most resolution levels that a component has.
    pub(super) resolutions: u8,
}

/// The most packets of a tile that `openjp2` keeps the positions of, which is what shows that none is
/// missing.
pub(super) const MOST_PACKETS: u64 = 1 << 20;

// What `openjp2` 0.7.2 allocates for each thing, in bytes on a 64-bit target, from the sizes of its
// types. The test `the_estimate_covers_what_is_allocated` in `tests/bounded_memory.rs` holds them against
// what it does allocate.

/// A sample: an `i32`.
const SAMPLE: u64 = 4;
/// The coding parameters of a tile, with room for 32 progression order changes and 100 layers.
const TILE: u64 = 6 * 1024;
/// The segment POC that each tile gets of its own, at most, three times as the codestream.
const TILE_ORDER: u64 = 3 * 284;
/// Those of a component of a tile, with the step sizes of 97 subbands and 33 precinct sizes.
const TILE_COMPONENT: u64 = 1100;
/// A resolution level of a component, with its three subbands. A list of them has room for four at least.
const RESOLUTION: u64 = 512;
const LEAST_RESOLUTIONS: u64 = 4;
/// A precinct of a subband, with its two tag trees, and the room for four code blocks that a list has at
/// least.
const PRECINCT: u64 = 512;
/// A code block: itself, its first 10 segments, its first 4 pieces of data, and its nodes in the tag
/// trees.
const BLOCK: u64 = 512;
/// A piece of the data of a code block, one for each layer that has any.
const PIECE: u64 = 16;
/// A segment of a code block: of its data where that is ended early, beyond the first 10.
const SEGMENT: u64 = 24;
/// A flag for each layer, resolution level, component and precinct, that its packet was read: an `i16`,
/// and once more while they are moved to where they stay.
const PACKET_FLAG: u64 = 4;
/// The position of a packet, 56 bytes in a list that doubles, and once more to look at it.
const PACKET: u64 = 168;
/// A resolution level of a component in one progression.
const PROGRESSION_LEVEL: u64 = 24;
/// The progressions of a tile: the first one, and 32 changes.
const PROGRESSIONS: u64 = 33;

/// The most coding passes that a packet has of a code block (T.800 Table B.4).
const PASSES: u64 = 164;
/// The bits of the code-block style by which one pass or a few end a segment: the selective arithmetic
/// coding bypass, and termination on each coding pass (T.800 Table A.19).
const SEGMENT_MODES: u8 = 0x01 | 0x04;
/// The fewest bits of a packet header for a piece of data, and for a further segment in it: the length of
/// each has 3 at least (T.800 §B.10.7).
const PIECE_BITS: u64 = 4;
const SEGMENT_BITS: u64 = 3;

/// What decoding `header` and its `tiles` takes. An error if a tile has fewer bytes than packets, as each
/// takes one at least, or if finding them takes too long.
///
/// It looks at each resolution level of each component of each tile, and there is a byte of the
/// codestream for each of these components or an error before.
pub(super) fn needs(header: &MainHeader<'_>, tiles: &[Tile<'_>]) -> Result<Needs, Jpeg2000Error> {
    let size = &header.size;
    let components = count(size.components.len());
    let data: u64 = tiles.iter().map(|tile| count(tile.len)).sum();
    if let Some((number, tile)) = (0..)
        .zip(tiles)
        .find(|(_, tile)| count(tile.len) < components)
    {
        return Err(Jpeg2000Error::MissingPackets {
            tile: number,
            packets: components,
            len: count(tile.len),
        });
    }
    let limit = walk::limit(size);
    // Before anything is looked at so often here.
    walk::check(walk::of_lists(header, tiles)?, limit)?;
    let areas: Vec<Area> = (0..size.tiles())
        .map(|number| Area::of_tile(size, number))
        .collect();
    let mut cuts = vec![Cut::default(); tiles.len()];
    let mut kept = Kept::default();
    for component in 0..size.components.len() {
        let mut levels = [Level::default(); MOST_RESOLUTIONS];
        for ((area, tile), cut) in areas.iter().zip(tiles).zip(&mut cuts) {
            let style = style(header, tile, component);
            cut.resolutions = cut.resolutions.max(style.levels + 1);
            for (resolution, level) in (0..=style.levels).zip(&mut levels) {
                let (precincts, blocks) = level.add(area, style, resolution);
                cut.precincts = cut.precincts.saturating_add(precincts);
                cut.most_precincts = cut.most_precincts.max(precincts);
                cut.blocks = cut.blocks.saturating_add(blocks);
                // On the reference grid, a precinct is larger the lower its level is.
                let precinct = style.precinct(resolution);
                let precinct = precinct.map(|exponent| exponent + style.levels - resolution);
                cut.finest = [0, 1].map(|side| cut.finest[side].min(precinct[side]));
            }
            kept.segment_modes |= style.modes & SEGMENT_MODES != 0;
        }
        kept.levels +=
            count(levels.iter().filter(|level| level.is_used).count()).max(LEAST_RESOLUTIONS);
        for level in &levels {
            kept.add(level);
        }
    }

    let Packets {
        of_tiles,
        steps,
        flags,
        most_layers,
        reordered,
    } = Packets::of(header, tiles, &areas, &cuts)?;
    walk::check(steps, limit)?;
    let blocks = cuts.iter().map(|cut| cut.blocks);
    walk::check_blocks(blocks.fold(0, u64::saturating_add), size)?;
    let all: u64 = of_tiles.iter().map(|tile| tile.packets).sum();
    let number = count(tiles.len());
    let bits = data.saturating_mul(8);
    // The structures of a tile stay for the next one, and grow, which can double them.
    let growth = if number > 1 { 2 } else { 1 };
    let pieces = kept.blocks.saturating_mul(most_layers);
    let segments = if kept.segment_modes {
        pieces.saturating_mul(PASSES).min(bits / SEGMENT_BITS)
    } else {
        0
    };
    let image = size.image().map(u64::from);
    // The one tile becomes the image. Of several, there is one at a time beside it.
    let tile = if number > 1 {
        areas.iter().map(Area::samples).max().unwrap_or(0)
    } else {
        0
    };
    let progressions = if reordered { PROGRESSIONS } else { 1 };
    let terms = [
        product([image[0], image[1], components, SAMPLE]),
        product([tile, components, SAMPLE]),
        product([number, TILE]),
        product([number, if reordered { TILE_ORDER } else { 0 }]),
        // Those of the main header as well, and once more while they are copied to a tile.
        product([number + 2, components, TILE_COMPONENT]),
        product([kept.levels, growth, RESOLUTION]),
        product([kept.precincts, growth, PRECINCT]),
        product([kept.blocks, growth, BLOCK]),
        product([pieces.min(bits / PIECE_BITS), 2, PIECE]),
        product([segments, 2, SEGMENT]),
        product([flags, PACKET_FLAG]),
        product([all, PACKET]),
        product([kept.levels, progressions, PROGRESSION_LEVEL]),
    ];
    Ok(Needs {
        bytes: terms.into_iter().fold(0, u64::saturating_add),
        tiles: of_tiles,
    })
}

/// The packets of all tiles.
struct Packets {
    of_tiles: Vec<TileNeeds>,
    /// How long it takes to find them all, in the steps of `walk`.
    steps: u64,
    /// The most flags that `openjp2` has for those of a tile.
    flags: u64,
    /// The most layers of a tile.
    most_layers: u64,
    /// Whether a header changes their order.
    reordered: bool,
}

impl Packets {
    fn of(
        header: &MainHeader<'_>,
        tiles: &[Tile<'_>],
        areas: &[Area],
        cuts: &[Cut],
    ) -> Result<Self, Jpeg2000Error> {
        let components = count(header.size.components.len());
        let mut found = Self {
            of_tiles: Vec::with_capacity(tiles.len()),
            steps: 0,
            flags: 0,
            most_layers: 0,
            reordered: !header.parameters.progressions.is_empty(),
        };
        for (((number, tile), area), cut) in (0..).zip(tiles).zip(areas).zip(cuts) {
            let of_tile = layers(header, tile);
            let layers = u64::from(of_tile);
            let packets = cut.precincts.saturating_mul(layers);
            let len = count(tile.len);
            if packets > len {
                return Err(Jpeg2000Error::MissingPackets {
                    tile: number,
                    packets,
                    len,
                });
            }
            if packets > MOST_PACKETS {
                return Err(Jpeg2000Error::TooManyPackets {
                    tile: number,
                    packets,
                });
            }
            found.of_tiles.push(TileNeeds {
                packets,
                resolutions: cut.resolutions,
            });
            let walked = walk::Cut {
                number,
                layers: of_tile,
                resolutions: cut.resolutions,
                packets,
                blocks: cut.blocks,
                positions: product(area.cells(cut.finest)),
            };
            let steps = walk::of_packets(header, tile, &walked)?;
            found.steps = found.steps.saturating_add(steps);
            let slots = [
                layers + 1,
                cut.resolutions.into(),
                components,
                cut.most_precincts,
            ];
            found.flags = found.flags.max(product(slots));
            found.most_layers = found.most_layers.max(layers);
            let own = tile.parameters.as_ref();
            found.reordered |= own.is_some_and(|own| !own.progressions.is_empty());
        }
        Ok(found)
    }
}

fn product<const N: usize>(factors: [u64; N]) -> u64 {
    factors.into_iter().fold(1, u64::saturating_mul)
}

/// How the component is coded in `tile`: by what its own header says before the main one, and of either
/// by what is for the component before what is for all (T.800 §A.6.1, §A.6.2).
pub(super) fn style<'h>(
    header: &'h MainHeader<'_>,
    tile: &'h Tile<'_>,
    component: usize,
) -> &'h Style {
    let component = u16::try_from(component).unwrap_or(u16::MAX);
    let own = tile.parameters.as_deref();
    own.and_then(|own| own.components.get(component))
        .or_else(|| Some(&own?.coding.as_ref()?.style))
        .or_else(|| header.parameters.components.get(component))
        .unwrap_or(&header.coding.style)
}

/// The number of layers in `tile`.
pub(super) fn layers(header: &MainHeader<'_>, tile: &Tile<'_>) -> u16 {
    let own = tile.parameters.as_ref();
    let own = own.and_then(|own| own.coding.as_ref());
    own.unwrap_or(&header.coding).layers
}

/// How a tile is cut, in all components and resolution levels together.
#[derive(Debug, Clone, Copy)]
struct Cut {
    precincts: u64,
    /// The most that one level of one component has.
    most_precincts: u64,
    blocks: u64,
    /// The most resolution levels that a component has.
    resolutions: u8,
    /// The exponents of the least width and the least height of a precinct on the reference grid.
    finest: [u8; 2],
}

impl Default for Cut {
    fn default() -> Self {
        Self {
            precincts: 0,
            most_precincts: 0,
            blocks: 0,
            resolutions: 0,
            // More than any has: 15, and 32 decomposition levels.
            finest: [47; 2],
        }
    }
}

/// A part of the image, by columns and rows, the second of each two excluded.
#[derive(Debug, Clone, Copy)]
struct Area([[u64; 2]; 2]);

impl Area {
    /// The tile of this number (T.800 §B.3). No component is subsampled, so that it is that of each.
    fn of_tile(size: &Size, number: u32) -> Self {
        let [across, _] = size.grid();
        let place = [number % across, number / across].map(u64::from);
        Self([0, 1].map(|side| {
            let step = u64::from(size.tile[side]);
            let start = u64::from(size.first_tile[side]) + place[side] * step;
            [
                start.max(size.start[side].into()),
                (start + step).min(size.end[side].into()),
            ]
        }))
    }

    fn samples(&self) -> u64 {
        self.0.iter().map(|[start, end]| end - start).product()
    }

    /// The area at `levels` decomposition levels, of the subband that is high-pass or not by side (T.800
    /// §B.5).
    fn at(&self, levels: u8, high: [bool; 2]) -> Self {
        let mut sides = self.0;
        for (side, high) in sides.iter_mut().zip(high) {
            let offset = if high { 1 << (levels - 1) } else { 0 };
            for end in side {
                *end = end.saturating_sub(offset).div_ceil(1 << levels);
            }
        }
        Self(sides)
    }

    /// How many cells of the grid with cells of these sizes, as powers of two, have a part of it, by
    /// side.
    fn cells(&self, exponents: [u8; 2]) -> [u64; 2] {
        [0, 1].map(|side| {
            let [start, end] = self.0[side];
            if start >= end {
                return 0;
            }
            let cell = 1 << exponents[side];
            end.div_ceil(cell) - start / cell
        })
    }

    fn is_empty(&self) -> bool {
        self.0.iter().any(|[start, end]| start >= end)
    }
}

/// What `openjp2` has for a resolution level of a component once all tiles were decoded: it keeps the
/// structures of the tiles before.
#[derive(Debug, Clone, Copy, Default)]
struct Level {
    /// The most precincts of a tile.
    precincts: u64,
    bands: [Band; 3],
    is_used: bool,
}

/// The code blocks of a subband.
#[derive(Debug, Clone, Copy, Default)]
struct Band {
    is_used: bool,
    /// The most in a precinct.
    most: u64,
    /// Those of all tiles.
    all: u64,
}

impl Level {
    /// Adds the resolution level of a tile, and says how many precincts and code blocks it has there.
    fn add(&mut self, tile: &Area, style: &Style, resolution: u8) -> (u64, u64) {
        self.is_used = true;
        let levels = style.levels - resolution;
        let precinct = style.precinct(resolution);
        let area = tile.at(levels, [false; 2]);
        if area.is_empty() {
            return (0, 0);
        }
        let precincts = product(area.cells(precinct));
        self.precincts = self.precincts.max(precincts);

        // The lowest level is one subband, and each other one three, of half its size.
        let bands: &[[bool; 2]] = if resolution == 0 {
            &[[false, false]]
        } else {
            &[[true, false], [false, true], [true, true]]
        };
        let (levels, precinct) = if resolution == 0 {
            (levels, precinct)
        } else {
            (
                levels + 1,
                precinct.map(|exponent| exponent.saturating_sub(1)),
            )
        };
        // A code block is within a precinct (T.800 §B.7).
        let block = [0, 1].map(|side| style.block[side].min(precinct[side]));
        let mut all = 0_u64;
        for (high, band) in bands.iter().zip(&mut self.bands) {
            band.is_used = true;
            let area = tile.at(levels, *high);
            if area.is_empty() {
                continue;
            }
            let blocks = area.cells(block);
            let in_precinct =
                [0, 1].map(|side| blocks[side].min(1 << (precinct[side] - block[side])));
            band.most = band.most.max(product(in_precinct));
            band.all = band.all.saturating_add(product(blocks));
            all = all.saturating_add(product(blocks));
        }
        (precincts, all)
    }
}

/// What is there for all components.
#[derive(Debug, Default)]
struct Kept {
    levels: u64,
    precincts: u64,
    blocks: u64,
    /// Whether a component has a mode in which a code block has many segments.
    segment_modes: bool,
}

impl Kept {
    fn add(&mut self, level: &Level) {
        for band in level.bands.iter().filter(|band| band.is_used) {
            self.precincts = self.precincts.saturating_add(level.precincts);
            let blocks = level.precincts.saturating_mul(band.most).min(band.all);
            self.blocks = self.blocks.saturating_add(blocks);
        }
    }
}
