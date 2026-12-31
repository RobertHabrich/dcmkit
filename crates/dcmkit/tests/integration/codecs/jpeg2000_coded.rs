//! JPEG 2000 codestreams with random coded data, written from T.800: images and tiles of any size on any place
//! of the reference grid, which an encoder does not make, and code blocks with any coding passes.
//!
//! They are so small that each resolution level is one precinct, and each subband one code block of 64 by 64.

use crate::common::jpeg2000::{segment, tile_part};

/// An image of less than 64 a side with its place on the reference grid, all below 64, and how it is coded.
#[derive(Debug, Clone)]
pub(super) struct Coded {
    pub(super) start: [u32; 2],
    pub(super) size: [u32; 2],
    pub(super) tile: [u32; 2],
    pub(super) first_tile: [u32; 2],
    pub(super) components: u16,
    pub(super) transformed: bool,
    pub(super) reversible: bool,
    pub(super) levels: u8,
    /// The code-block style, without the predictable termination and the segmentation symbols, which random
    /// data does not have.
    pub(super) modes: u8,
    pub(super) precision: u8,
    /// The number of the progression order.
    pub(super) order: u8,
    /// By how many bit planes the region of interest of each component is shifted: 0 if it has none. Then a
    /// code block is either of the region or of the background, and the coefficients are the same as without.
    pub(super) regions: [u8; 3],
    /// Whether the header of each tile says so, and the main header says something else.
    pub(super) regions_in_tiles: bool,
    /// What the coded data are made from.
    pub(super) seed: u64,
}

/// The guard bits of every subband.
const GUARD_BITS: u8 = 2;

/// Where the samples of a tile start and end, by columns and by rows.
pub(super) type Sides = [[u32; 2]; 2];

/// Those of its low-pass coefficients after so many levels (T.800 Equation B-14).
fn low(sides: Sides, levels: u8) -> Sides {
    sides.map(|ends| ends.map(|end| end.div_ceil(1 << levels)))
}

/// Those of a subband of the level of this number, from 1: `high` is whether it is high-pass (T.800 Equation
/// B-15).
fn subband(sides: Sides, level: u8, high: [bool; 2]) -> Sides {
    let mut found = low(sides, level);
    for side in 0..2 {
        if high[side] {
            let half = 1 << (level - 1);
            found[side] = sides[side].map(|end| (end.max(half) - half).div_ceil(1 << level));
        }
    }
    found
}

fn is_empty(sides: Sides) -> bool {
    sides.iter().any(|[start, end]| start >= end)
}

impl Coded {
    /// The tiles of the image, in their order.
    pub(super) fn tiles(&self) -> Vec<Sides> {
        let along = |side: usize| {
            let end = self.start[side] + self.size[side];
            let starts = (self.first_tile[side]..end).step_by(self.tile[side] as usize);
            let tile = move |start: u32| {
                [
                    start.max(self.start[side]),
                    end.min(start + self.tile[side]),
                ]
            };
            starts.map(tile).collect::<Vec<_>>()
        };
        let columns = along(0);
        let rows = along(1).into_iter();
        rows.flat_map(|rows| columns.iter().map(move |columns| [*columns, rows]))
            .collect()
    }

    /// Whether a tile has a resolution level without a sample.
    pub(super) fn has_empty_levels(&self) -> bool {
        self.tiles()
            .iter()
            .any(|tile| is_empty(low(*tile, self.levels)))
    }

    /// Whether the wavelet transformation of the tile has a line of one sample at an odd place, which it halves.
    pub(super) fn halves(&self, tile: &Sides) -> bool {
        (0..self.levels)
            .flat_map(|level| low(*tile, level))
            .any(|[start, end]| end - start == 1 && start % 2 == 1)
    }

    /// The exponents of the quantization steps, by subband. Those of a reversible codestream are the bits that
    /// its coefficients take (T.800 Equation E-5).
    fn exponents(&self) -> Vec<u8> {
        let gains = [0].into_iter().chain([1, 1, 2].into_iter().cycle());
        let gains = gains.take(1 + 3 * usize::from(self.levels));
        let of = |gain: u8| {
            if self.reversible {
                self.precision + gain + u8::from(self.transformed)
            } else {
                self.precision + 1
            }
        };
        gains.map(of).collect()
    }

    pub(super) fn codestream(&self) -> Vec<u8> {
        let mut random = Random(self.seed | 1);
        let end = [0, 1].map(|side| self.start[side] + self.size[side]);
        let mut size = vec![0, 0];
        for pair in [end, self.start, self.tile, self.first_tile] {
            size.extend(pair.into_iter().flat_map(u32::to_be_bytes));
        }
        size.extend(self.components.to_be_bytes());
        size.extend([self.precision - 1, 1, 1].repeat(self.components.into()));
        let (transformed, reversible) = (self.transformed.into(), self.reversible.into());
        let coding = [
            0,
            self.order,
            0,
            1,
            transformed,
            self.levels,
            4,
            4,
            self.modes,
            reversible,
        ];
        let mut steps = vec![GUARD_BITS << 5 | if self.reversible { 0 } else { 2 }];
        for exponent in self.exponents() {
            steps.push(exponent << 3 | if self.reversible { 0 } else { random.below(8) });
            if !self.reversible {
                steps.push(random.below(255));
            }
        }
        let regions = |other: u8| {
            let shifts = (0..).zip(&self.regions[..self.components.into()]);
            let all =
                shifts.map(|(component, shift)| segment(0x5E, &[component, 0, shift ^ other]));
            all.collect::<Vec<_>>().concat()
        };
        let (main, of_tile) = if self.regions_in_tiles {
            (regions(0x55), regions(0))
        } else if self.regions == [0; 3] {
            (vec![], vec![])
        } else {
            (regions(0), vec![])
        };
        let mut stream = [
            &[0xFF, 0x4F],
            &segment(0x51, &size)[..],
            &segment(0x52, &coding),
            &main,
            &segment(0x5C, &steps),
        ]
        .concat();
        for (number, tile) in (0..).zip(self.tiles()) {
            stream.extend(tile_part(
                number,
                (0, 1),
                &of_tile,
                &self.packets(tile, &mut random),
            ));
        }
        stream.extend([0xFF, 0xD9]);
        stream
    }

    /// The packets of a tile.
    fn packets(&self, tile: Sides, random: &mut Random) -> Vec<u8> {
        let components = u8::try_from(self.components).unwrap();
        // The one precinct of each resolution level is at the corner of the tile, so that the orders differ
        // only in which of the two goes first. All components are the same.
        let levels: Vec<(u8, u8)> = if self.order < 3 {
            (0..=self.levels)
                .flat_map(|level| (0..components).map(move |component| (component, level)))
                .collect()
        } else {
            (0..components)
                .flat_map(|component| (0..=self.levels).map(move |level| (component, level)))
                .collect()
        };
        let mut data = vec![];
        for (component, resolution) in levels {
            if is_empty(low(tile, self.levels - resolution)) {
                // No precinct, and so no packet.
                continue;
            }
            data.extend(self.packet(tile, component, resolution, random));
        }
        data
    }

    fn packet(&self, tile: Sides, component: u8, resolution: u8, random: &mut Random) -> Vec<u8> {
        let mut header = Bits::default();
        if random.below(8) == 0 {
            header.put(0, 1);
            return header.end();
        }
        header.put(1, 1);
        let exponents = self.exponents();
        let bands = if resolution == 0 {
            vec![(0, low(tile, self.levels))]
        } else {
            let level = self.levels - resolution + 1;
            let first = 3 * usize::from(resolution) - 2;
            let bands = (first..).zip([[true, false], [false, true], [true, true]]);
            bands
                .map(|(number, high)| (number, subband(tile, level, high)))
                .collect()
        };
        let mut data = vec![];
        for (number, area) in bands {
            if is_empty(area) {
                continue;
            }
            // Whether the code block is in the packet. Its tag trees have one node each.
            let is_included = random.below(8) > 0;
            header.put(is_included.into(), 1);
            if !is_included {
                continue;
            }
            // The bit planes of 0, and the coding passes of the others.
            let most = GUARD_BITS + exponents[number] - 1;
            let zero = 2 + random.below(most - 2);
            let passes = 1 + random.below(3 * (most - zero) - 2);
            // The bit planes of a region of interest are above those of the background (T.800 §H.2.1), which is
            // in as many below the shift. So those of either code block are its highest ones.
            let shift = self.regions[usize::from(component)];
            let is_background = most - zero <= shift && (zero + passes).is_multiple_of(2);
            let above = if is_background { shift } else { 0 };
            header.put(1, u32::from(zero) + u32::from(above) + 1);
            match passes {
                1 => header.put(0, 1),
                2 => header.put(0b10, 2),
                3..=5 => header.put(0b1100 | u32::from(passes - 3), 4),
                6..=36 => header.put(0b1111 << 5 | u32::from(passes - 6), 9),
                _ => header.put(0x1FF << 7 | u32::from(passes - 37), 16),
            }
            // Lengths of 11 bits, and more for more coding passes, in place of 3.
            header.put(0x1FE, 9);
            let mut done = 0;
            while done < passes {
                let len = self.passes_to_end(done).min(passes - done);
                done += len;
                let bytes = u32::from(random.below(200)) * u32::from(len) / 16;
                header.put(bytes, 11 + len.ilog2());
                random.code(bytes, &mut data);
            }
        }
        [header.end(), data].concat()
    }

    /// How many coding passes the segment has that starts after `done` ones (T.800 Tables D.8 and D.9).
    fn passes_to_end(&self, done: u8) -> u8 {
        let (bypass, terminate) = (self.modes & 1 != 0, self.modes & 4 != 0);
        match done {
            _ if terminate => 1,
            _ if !bypass => u8::MAX,
            0..10 => 10 - done,
            _ if done % 3 == 1 => 2,
            _ => 1,
        }
    }
}

/// The bits of a packet header: the byte after `FF` has seven (T.800 §B.10.1).
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    byte: u8,
    /// How many bits `byte` has.
    len: u8,
}

impl Bits {
    /// Puts the lowest `len` bits of `value`, the highest first.
    fn put(&mut self, value: u32, len: u32) {
        for at in (0..len).rev() {
            let bit = value.checked_shr(at).unwrap_or(0) & 1;
            self.byte = self.byte << 1 | u8::from(bit == 1);
            self.len += 1;
            if self.len == self.room() {
                self.bytes.push(self.byte);
                (self.byte, self.len) = (0, 0);
            }
        }
    }

    fn room(&self) -> u8 {
        if self.bytes.last() == Some(&0xFF) {
            7
        } else {
            8
        }
    }

    /// The bytes, of which the last is not `FF`.
    fn end(mut self) -> Vec<u8> {
        if self.len > 0 || self.bytes.last() == Some(&0xFF) {
            self.bytes.push(self.byte << (self.room() - self.len));
        }
        self.bytes
    }
}

/// Numbers that are the same for the same seed, which is not 0.
struct Random(u64);

impl Random {
    fn below(&mut self, end: u8) -> u8 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u8::try_from((self.0 >> 11) % u64::from(end)).unwrap()
    }

    /// Adds so many bytes of the data of a code block: none after `FF` is above 7F, and the last is not `FF`.
    fn code(&mut self, bytes: u32, data: &mut Vec<u8>) {
        let mut last = 0;
        for left in (0..bytes).rev() {
            let byte = if self.below(6) == 0 {
                0xFF
            } else {
                self.below(255)
            };
            last = match (last, left) {
                (0xFF, _) => byte & 0x7F,
                (_, 0) => byte & 0xFE,
                _ => byte,
            };
            data.push(last);
        }
    }
}
