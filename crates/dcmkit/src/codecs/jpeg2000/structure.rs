//! How an image is cut (T.800 Annex B): into tiles, a component of a tile into resolution levels, these
//! into precincts and subbands, and the subbands into code blocks.

use crate::codecs::jpeg2000::headers::{Size, Style};

/// A part of the image, or of a subband of it: by columns and by rows from the first to the second, the
/// second excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Area(pub(super) [[u64; 2]; 2]);

impl Area {
    /// The tile of this number (T.800 §B.3). No component is subsampled, so that it is that of each.
    pub(super) fn of_tile(size: &Size, number: u32) -> Self {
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

    /// That of an image of this width and height in one tile, which starts where the reference grid does.
    pub(super) fn of_image(sides: [u16; 2]) -> Self {
        Self(sides.map(|side| [0, side.into()]))
    }

    /// The column and row of each sample, or cell, row by row.
    pub(super) fn places(&self) -> impl Iterator<Item = [u64; 2]> + use<> {
        let [columns, rows] = self.0;
        (rows[0]..rows[1])
            .flat_map(move |row| (columns[0]..columns[1]).map(move |column| [column, row]))
    }

    /// The width and height.
    pub(super) fn sides(&self) -> [usize; 2] {
        self.0
            .map(|[start, end]| usize::try_from(end.saturating_sub(start)).unwrap_or(usize::MAX))
    }

    /// The area after `levels` decomposition levels, in the subband that is high-pass or not by side
    /// (T.800 Equations B-14 and B-15).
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

    /// The cells of a grid that have a part of it, by columns and by rows: the grid is anchored at 0 and
    /// its cells have these sizes, as powers of two.
    fn cells(&self, exponents: [u8; 2]) -> Self {
        Self([0, 1].map(|side| {
            let [start, end] = self.0[side];
            if self.is_empty() {
                return [0, 0];
            }
            let first = start >> exponents[side];
            [first, end.div_ceil(1 << exponents[side])]
        }))
    }

    /// The part of it that is in the cell in the column and row `cell` of such a grid.
    fn within(&self, cell: [u64; 2], exponents: [u8; 2]) -> Self {
        Self([0, 1].map(|side| {
            let [start, end] = self.0[side];
            let from = cell[side] << exponents[side];
            let to = (cell[side] + 1) << exponents[side];
            [start.max(from), end.min(to)]
        }))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().any(|[start, end]| start >= end)
    }

    /// How many samples, or cells, it has.
    pub(super) fn len(&self) -> u64 {
        if self.is_empty() {
            return 0;
        }
        (self.0.iter()).fold(1, |all, [start, end]| all.saturating_mul(end - start))
    }
}

/// A resolution level of a component of a tile (T.800 §B.5).
#[derive(Debug, Clone, Copy)]
pub(super) struct Level {
    /// The samples it would have as an image.
    pub(super) area: Area,
    /// Its precincts, as cells of a grid (T.800 §B.6), and the exponents of the size of one.
    pub(super) precincts: Area,
    precinct: [u8; 2],
    /// The decomposition levels between it and the full resolution.
    above: u8,
    bands: [Band; 3],
    is_lowest: bool,
}

/// A subband (T.800 §B.5): of a resolution level, the part of the coefficients that is high-pass or not
/// by columns and by rows.
#[derive(Debug, Clone, Copy)]
pub(super) struct Band {
    pub(super) high: [bool; 2],
    pub(super) area: Area,
    /// The exponents of the size that a precinct has in it, and of that of a code block.
    precinct: [u8; 2],
    block: [u8; 2],
}

impl Level {
    pub(super) fn of(tile: &Area, style: &Style, resolution: u8) -> Self {
        let above = style.levels - resolution;
        let precinct = style.precinct(resolution);
        let area = tile.at(above, [false; 2]);
        let is_lowest = resolution == 0;
        // The lowest level is one subband, and each other one three, of half its size.
        let (levels, in_band) = if is_lowest {
            (above, precinct)
        } else {
            // A precinct of these has two samples a side at least, which `Style` checks.
            (
                above + 1,
                precinct.map(|exponent| exponent.saturating_sub(1)),
            )
        };
        let band = |high| Band {
            high,
            area: tile.at(levels, high),
            precinct: in_band,
            // A code block is within a precinct (T.800 §B.7).
            block: [0, 1].map(|side| style.block[side].min(in_band[side])),
        };
        let bands = if is_lowest {
            [band([false, false]); 3]
        } else {
            [[true, false], [false, true], [true, true]].map(band)
        };
        Self {
            area,
            precincts: area.cells(precinct),
            precinct,
            above,
            bands,
            is_lowest,
        }
    }

    /// Its subbands, in the order that their data comes in.
    pub(super) fn bands(&self) -> &[Band] {
        if self.is_lowest {
            &self.bands[..1]
        } else {
            &self.bands
        }
    }

    /// How many code blocks it has.
    pub(super) fn blocks(&self) -> u64 {
        // A code block is within one precinct, so that these do not matter.
        let blocks = self
            .bands()
            .iter()
            .map(|band| band.area.cells(band.block).len());
        blocks.fold(0, u64::saturating_add)
    }

    /// Where the coefficients of `block`, a code block of the subband `band`, start among those of the level,
    /// by column and row: a subband is after the low-pass one by columns, by rows, or both.
    pub(super) fn corner(&self, band: &Band, block: &Area) -> [usize; 2] {
        [0, 1].map(|side| {
            let start = if band.high[side] {
                low_and_high(self.area.0[side])[0]
            } else {
                0
            };
            let offset = block.0[side][0] - band.area.0[side][0];
            start + usize::try_from(offset).unwrap_or(usize::MAX)
        })
    }

    /// Where a precinct is, by the column and row of the grid, for the orders by position: the column and
    /// row of the tile, on the reference grid, at which T.800 §B.12.1.3 to §B.12.1.5 come to it.
    pub(super) fn position(&self, tile: &Area, precinct: [u64; 2]) -> [u64; 2] {
        [0, 1].map(|side| {
            let start = precinct[side] << self.precinct[side];
            if start < self.area.0[side][0] {
                // It starts before the tile, and is found at its edge.
                tile.0[side][0]
            } else {
                start << self.above
            }
        })
    }
}

impl Band {
    /// The code blocks of this subband that are in a precinct, as cells of a grid.
    pub(super) fn blocks_of(&self, precinct: [u64; 2]) -> Area {
        self.area.within(precinct, self.precinct).cells(self.block)
    }

    /// The samples of the code block in this cell.
    pub(super) fn block(&self, cell: [u64; 2]) -> Area {
        self.area.within(cell, self.block)
    }

    /// The number of this subband in the order of T.800 §F.3.1, by which the quantization steps come.
    pub(super) const fn number(&self, resolution: u8) -> usize {
        match (resolution, self.high) {
            (0, _) => 0,
            (_, [true, false]) => 3 * resolution as usize - 2,
            (_, [false, true]) => 3 * resolution as usize - 1,
            (_, _) => 3 * resolution as usize,
        }
    }

    /// The exponent of the gain of this subband (T.800 Table E.1).
    pub(super) fn gain(&self) -> i32 {
        self.high.map(i32::from).iter().sum()
    }
}

/// How many of the indices from the first to the second are even, and how many odd.
pub(super) fn low_and_high([start, end]: [u64; 2]) -> [usize; 2] {
    let low = end.div_ceil(2) - start.div_ceil(2);
    [low, end - start - low].map(|len| usize::try_from(len).unwrap_or(usize::MAX))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// A tile on the reference grid and a style with small precincts and code blocks.
    fn tiles() -> impl Strategy<Value = (Area, Style)> {
        let most: u64 = if cfg!(miri) { 12 } else { 40 };
        let side = move || (0..most, 1..most).prop_map(|(start, len)| [start, start + len]);
        let precincts = prop::collection::vec([1_u8..5, 1_u8..5], 1..5);
        ([side(), side()], precincts, [2_u8..4, 2_u8..4]).prop_map(|(sides, sizes, block)| {
            let mut precincts = [0xFF; 33];
            for (precinct, [width, height]) in precincts.iter_mut().zip(&sizes) {
                *precinct = height << 4 | width;
            }
            let style = Style {
                levels: u8::try_from(sizes.len() - 1).unwrap(),
                block,
                modes: 0,
                reversible: true,
                precincts,
            };
            (Area(sides), style)
        })
    }

    fn cells(area: &Area) -> impl Iterator<Item = [u64; 2]> {
        let [columns, rows] = area.0;
        (rows[0]..rows[1])
            .flat_map(move |row| (columns[0]..columns[1]).map(move |column| [column, row]))
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 2))]

        /// Each sample of a subband is in one code block of one precinct, and the subbands of a resolution
        /// level have as many samples as it, less those of the level below.
        // Covers: REQ-CODEC-0008
        #[test]
        fn code_blocks_cover_every_subband_once((tile, style) in tiles()) {
            let mut below = 0;
            for resolution in 0..=style.levels {
                let level = Level::of(&tile, &style, resolution);
                let samples: u64 = level.bands().iter().map(|band| band.area.len()).sum();
                prop_assert_eq!(below + samples, level.area.len());
                below = level.area.len();
                let mut blocks = 0;
                for band in level.bands() {
                    let mut found = std::collections::BTreeSet::new();
                    for precinct in cells(&level.precincts) {
                        for block in cells(&band.blocks_of(precinct)) {
                            blocks += 1;
                            for sample in cells(&band.block(block)) {
                                prop_assert!(found.insert(sample), "{sample:?} twice");
                            }
                        }
                    }
                    let mut all: Vec<_> = cells(&band.area).collect();
                    all.sort_unstable();
                    prop_assert_eq!(found.into_iter().collect::<Vec<_>>(), all);
                }
                prop_assert_eq!(blocks, level.blocks());
            }
            prop_assert_eq!(below, tile.len());
        }

        /// The precincts in the order of their positions are those that the loops of T.800 §B.12.1.3 find,
        /// which go through every row and column of the tile.
        // Covers: REQ-CODEC-0008
        #[test]
        fn precincts_are_where_the_loops_of_the_standard_find_them((tile, style) in tiles()) {
            for resolution in 0..=style.levels {
                let level = Level::of(&tile, &style, resolution);
                let above = style.levels - resolution;
                let precinct = style.precinct(resolution);
                let found = cells(&tile).filter_map(|place| {
                    let mut cell = [0; 2];
                    for side in 0..2 {
                        let of_precinct = 1_u64 << (precinct[side] + above);
                        let start = level.area.0[side][0];
                        let is_first = place[side] == tile.0[side][0]
                            && !(start << above).is_multiple_of(of_precinct);
                        if !place[side].is_multiple_of(of_precinct) && !is_first {
                            return None;
                        }
                        cell[side] = place[side].div_ceil(1 << above) >> precinct[side];
                    }
                    (!level.area.is_empty()).then_some((place, cell))
                });
                let expected = cells(&level.precincts).map(|cell| (level.position(&tile, cell), cell));
                prop_assert!(found.eq(expected), "resolution level {resolution}");
            }
        }
    }

    // Covers: REQ-CODEC-0008
    #[test]
    fn tiles_start_where_the_image_or_the_grid_does() {
        let size = Size {
            start: [13, 7],
            end: [113, 60],
            tile: [50, 40],
            first_tile: [5, 0],
            components: vec![],
        };
        let areas = (0..6).map(|number| Area::of_tile(&size, number).0);
        assert_eq!(
            areas.collect::<Vec<_>>(),
            [
                [[13, 55], [7, 40]],
                [[55, 105], [7, 40]],
                [[105, 113], [7, 40]],
                [[13, 55], [40, 60]],
                [[55, 105], [40, 60]],
                [[105, 113], [40, 60]],
            ]
        );
    }
}
