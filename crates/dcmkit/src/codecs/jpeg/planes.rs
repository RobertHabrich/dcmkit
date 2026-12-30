//! The components of a DCT process as planes, and how they become a frame in which each pixel has a
//! sample of all (T.81 §A.1.1, §A.2.4).

use crate::codecs::decode::count;
use crate::codecs::jpeg::headers::{Frame, Process};
use crate::codecs::jpeg::idct::Samples;

/// The samples of a block in a line, and its lines.
const SIDE: usize = 8;

/// The native frame that the blocks of a DCT process are decoded to, color-by-pixel, and 0 where
/// nothing is decoded.
pub(super) struct Planes<'f> {
    /// `rows` by `columns` by the components of the frame, a cell for each sample.
    data: &'f mut [u8],
    /// Not 0.
    rows: usize,
    /// Not 0.
    columns: usize,
    /// The bytes of a cell, which holds the precision.
    cell: usize,
    components: Vec<Plane>,
}

/// A component.
struct Plane {
    /// The samples per line and the lines, by its sampling factors: less than the frame has where it
    /// is subsampled. A block at the right or lower edge can have samples beyond them.
    columns: usize,
    rows: usize,
    /// The blocks of a line that have samples within `columns`.
    blocks: usize,
    /// Which blocks with such samples are decoded, line by line.
    there: Vec<bool>,
    /// The samples of a subsampled component, in cells as small as they fit; `None` for one that has
    /// a sample for each pixel, which is written to the frame at once.
    subsampled: Option<Subsampled>,
}

struct Subsampled {
    samples: Vec<u8>,
    /// 1 or 2.
    cell: usize,
    /// How many samples it has where the frame has how many, horizontally and vertically.
    horizontal: (u32, u32),
    vertical: (u32, u32),
}

/// Where the samples of a plane are in some bytes: the first, the bytes from one to the next in a
/// line, and from a line to the next.
#[derive(Clone, Copy)]
struct Place {
    first: usize,
    step: usize,
    line: usize,
}

/// The samples of the component with the sampling factor `own`, where `largest` is that of a
/// component with a sample for each of `all` (T.81 §A.1.1).
fn sampled(all: usize, own: u8, largest: u8) -> usize {
    (all * usize::from(own)).div_ceil(usize::from(largest))
}

/// The bits that the codes of `rows` lines of the components of `frame` take at least: one for the DC
/// coefficient of each block, and one for the end of the block or another coefficient.
pub(super) fn least_bits(frame: &Frame, rows: usize) -> u64 {
    let blocks = sizes(frame, rows)
        .map(|(columns, rows)| count(columns.div_ceil(SIDE)) * count(rows.div_ceil(SIDE)));
    2 * blocks.sum::<u64>()
}

/// The bits that the codes of the component at `place` of `frame` take at least, of `rows` lines: as
/// [`least_bits`] counts them in a DCT process, and one for each sample in the lossless one.
pub(super) fn least_bits_of(frame: &Frame, place: usize, rows: usize) -> u64 {
    let Some((columns, rows)) = sizes(frame, rows).nth(place) else {
        return 0;
    };
    if frame.process == Process::Lossless {
        count(columns) * count(rows)
    } else {
        2 * count(columns.div_ceil(SIDE)) * count(rows.div_ceil(SIDE))
    }
}

/// The samples of all components of `frame`, of `rows` lines.
pub(super) fn all_samples(frame: &Frame, rows: usize) -> u64 {
    sizes(frame, rows)
        .map(|(columns, rows)| count(columns) * count(rows))
        .sum()
}

/// The samples per line and the lines of each component.
fn sizes(frame: &Frame, rows: usize) -> impl Iterator<Item = (usize, usize)> {
    let largest = frame.largest_sampling();
    frame.components.iter().map(move |component| {
        let (horizontal, vertical) = component.sampling;
        (
            sampled(frame.columns.into(), horizontal, largest.0),
            sampled(rows, vertical, largest.1),
        )
    })
}

impl<'f> Planes<'f> {
    /// `data` is the native frame of `rows` lines, 0 everywhere, with cells of `cell` bytes.
    ///
    /// A component never has more samples than the frame has pixels, and the cells of the planes are
    /// not larger than those of the frame. So the planes take no more than the frame.
    pub(super) fn new(frame: &Frame, rows: usize, data: &'f mut [u8], cell: usize) -> Self {
        let largest = frame.largest_sampling();
        let components = frame.components.iter().zip(sizes(frame, rows));
        let components = components.map(|(component, (columns, rows))| {
            let blocks = columns.div_ceil(SIDE);
            let cell = usize::from(frame.precision).div_ceil(8);
            let (horizontal, vertical) = component.sampling;
            Plane {
                columns,
                rows,
                blocks,
                there: vec![false; blocks * rows.div_ceil(SIDE)],
                subsampled: (component.sampling != largest).then(|| Subsampled {
                    samples: vec![0; columns * rows * cell],
                    cell,
                    horizontal: (horizontal.into(), largest.0.into()),
                    vertical: (vertical.into(), largest.1.into()),
                }),
            }
        });
        Self {
            data,
            rows,
            columns: frame.columns.into(),
            cell,
            components: components.collect(),
        }
    }

    /// The samples per line and the lines of the component number `component`.
    pub(super) fn size(&self, component: usize) -> (usize, usize) {
        let plane = &self.components[component];
        (plane.columns, plane.rows)
    }

    /// The samples of the block number `column` in the line `line` of blocks of a component that are
    /// not beyond it.
    #[inline]
    pub(super) fn inside(
        &self,
        component: usize,
        (column, line): (usize, usize),
    ) -> (usize, usize) {
        let plane = &self.components[component];
        (
            plane.columns.saturating_sub(column * SIDE).min(SIDE),
            plane.rows.saturating_sub(line * SIDE).min(SIDE),
        )
    }

    /// Puts the `samples` of a block in its place, those [`inside`](Self::inside), of which there are
    /// some.
    pub(super) fn put(
        &mut self,
        component: usize,
        (column, line): (usize, usize),
        (width, height): (usize, usize),
        samples: &Samples,
    ) {
        let number = self.components.len();
        let plane = &mut self.components[component];
        plane.there[line * plane.blocks + column] = true;
        let (data, cell, cells) = if let Some(own) = &mut plane.subsampled {
            let cells = Place {
                first: 0,
                step: own.cell,
                line: plane.columns * own.cell,
            };
            (own.samples.as_mut_slice(), own.cell, cells)
        } else {
            let cells = in_frame(component, number, self.columns, self.cell);
            (&mut *self.data, self.cell, cells)
        };
        let first = cells.first + line * SIDE * cells.line + column * SIDE * cells.step;
        let lines = data[first..].chunks_mut(cells.line).take(height);
        match samples {
            Samples::Same(sample) => {
                for to in lines {
                    write_cells(std::iter::repeat_n(*sample, width), to, cells.step, cell);
                }
            }
            Samples::Each(samples) => {
                for (to, samples) in lines.zip(samples.as_chunks::<SIDE>().0) {
                    let samples = samples.iter().take(width).copied();
                    write_cells(samples, to, cells.step, cell);
                }
            }
        }
    }

    /// Brings the subsampled components to the size of the frame, and returns how many samples are
    /// missing there, which are 0: those of a block that is not there, and those that would be made
    /// from one of them.
    pub(super) fn finish(self) -> u64 {
        let mut missing = 0;
        let number = self.components.len();
        for (component, plane) in self.components.iter().enumerate() {
            let complete = plane.there.iter().all(|there| *there);
            let Some(own) = &plane.subsampled else {
                if !complete {
                    missing += plane.missing();
                }
                continue;
            };
            let place = in_frame(component, number, self.columns, self.cell);
            let across: Vec<Between> = (0..self.columns)
                .map(|at| Between::of(at, own.horizontal, plane.columns))
                .collect();
            let mut mixed = vec![0; plane.columns];
            // At most 64.
            let parts = 2 * own.horizontal.1 * 2 * own.vertical.1;
            let inverse = (1 << 32) / u64::from(parts) + 1;
            let halves = halves(parts, own.vertical.0 != own.vertical.1);
            let halves: Vec<u32> = halves.into_iter().cycle().take(self.columns).collect();
            for (row, to) in self
                .data
                .chunks_exact_mut(place.line)
                .take(self.rows)
                .enumerate()
            {
                let down = Between::of(row, own.vertical, plane.rows);
                own.mix(plane.columns, down, &mut mixed);
                let to = &mut to[place.first..];
                let samples = across.iter().zip(&halves).map(|(between, half)| {
                    let sum = between.weigh(mixed[between.first], mixed[between.second]);
                    quotient(sum + half, inverse)
                });
                if complete {
                    write_cells(samples, to, place.step, self.cell);
                } else {
                    let there = |between: &Between| plane.is_there(between, &down);
                    missing += count(across.iter().filter(|between| !there(between)).count());
                    let samples = samples.zip(&across);
                    let samples = samples.map(|(sample, at)| if there(at) { sample } else { 0 });
                    write_cells(samples, to, place.step, self.cell);
                }
            }
        }
        missing
    }
}

/// What to add to a sum of `parts` before it is divided by them, so that it is rounded to the nearest,
/// in the even columns, counted from 0, and in the odd ones.
///
/// Where a sample is just in the middle of two, it is rounded up in one column and down in the next.
/// Always up would make the component larger on the whole: with two pixels a sample, one of four
/// sums is in the middle, and that is 1/8 on the mean. Which columns begin makes no difference to
/// that. It was chosen by measuring which is nearer to what DCMTK decodes: the odd ones go up where
/// two pixels of a line share a sample, and the even ones where four of two lines do
/// (`shared_by_lines`). The other sampling factors go by the same rule.
fn halves(parts: u32, shared_by_lines: bool) -> [u32; 2] {
    let (up, down) = (parts / 2, parts / 2 - 1);
    if shared_by_lines {
        [up, down]
    } else {
        [down, up]
    }
}

/// `sum` by the number of parts, without a division, as that is slow: `inverse` is 2^32 by that
/// number, rounded down, and 1. That is too much by at most 1 / 2^32 for each of `sum`, which is
/// below 2^19 for samples of 12 bits in 64 parts, so less than the part that is missing to the next
/// whole number.
#[inline]
fn quotient(sum: u32, inverse: u64) -> u16 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a sample of at most 12 bits"
    )]
    let sample = ((u64::from(sum) * inverse) >> 32) as u16;
    sample
}

/// Where the samples of a component are in a frame of `number` components.
fn in_frame(component: usize, number: usize, columns: usize, cell: usize) -> Place {
    Place {
        first: component * cell,
        step: number * cell,
        line: columns * number * cell,
    }
}

/// Writes `samples` into cells of `cell` bytes, little-endian, each `step` bytes after the one before
/// it. The bytes of a cell above the second are 0 already.
#[inline]
fn write_cells(samples: impl Iterator<Item = u16>, to: &mut [u8], step: usize, cell: usize) {
    match (cell, step) {
        (1, 1) => to
            .iter_mut()
            .zip(samples)
            .for_each(|(to, sample)| [*to, _] = sample.to_le_bytes()),
        (1, 3) => {
            for (to, sample) in to.chunks_mut(3).zip(samples) {
                [to[0], _] = sample.to_le_bytes();
            }
        }
        (1, _) => {
            for (to, sample) in to.chunks_mut(step).zip(samples) {
                [to[0], _] = sample.to_le_bytes();
            }
        }
        (2, 2) => {
            for (to, sample) in to.as_chunks_mut::<2>().0.iter_mut().zip(samples) {
                *to = sample.to_le_bytes();
            }
        }
        _ => {
            for (to, sample) in to.chunks_mut(step).zip(samples) {
                to[..2].copy_from_slice(&sample.to_le_bytes());
            }
        }
    }
}

impl Plane {
    /// The samples of the blocks that are not there.
    fn missing(&self) -> u64 {
        let blocks = self.there.iter().enumerate().filter(|(_, there)| !**there);
        let samples = blocks.map(|(at, _)| {
            let (column, line) = (at % self.blocks, at / self.blocks);
            (self.columns - column * SIDE).min(SIDE) * (self.rows - line * SIDE).min(SIDE)
        });
        count(samples.sum())
    }

    /// Whether the blocks of all samples are there that one of the frame is made from.
    fn is_there(&self, across: &Between, down: &Between) -> bool {
        down.taken().all(|line| {
            let line = line / SIDE * self.blocks;
            across
                .taken()
                .all(|column| self.there[line + column / SIDE])
        })
    }
}

impl Subsampled {
    /// The line of the frame at `down`, of `columns` samples, as sums of parts.
    fn mix(&self, columns: usize, down: Between, mixed: &mut [u32]) {
        let line =
            |number: usize| &self.samples[number * columns * self.cell..][..columns * self.cell];
        let (first, second) = (line(down.first), line(down.second));
        if self.cell == 1 {
            for ((mixed, first), second) in mixed.iter_mut().zip(first).zip(second) {
                *mixed = down.weigh((*first).into(), (*second).into());
            }
        } else {
            let (first, second) = (first.as_chunks().0, second.as_chunks().0);
            for ((mixed, first), second) in mixed.iter_mut().zip(first).zip(second) {
                let of = |sample: &[u8; 2]| u32::from(u16::from_le_bytes(*sample));
                *mixed = down.weigh(of(first), of(second));
            }
        }
    }
}

/// The place of a sample of the frame between two of a subsampled component, in one direction.
///
/// A sample of the component is in the middle of the pixels it covers, as JFIF has it and PS3.3
/// §C.7.6.3.1.2 says of JPEG, and what is between two of them is on the line from one to the other.
/// Before the first one and after the last one it is as that one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Between {
    first: usize,
    second: usize,
    /// The part each of them has in it. Together, that is twice the larger sampling factor.
    weights: (u32, u32),
}

impl Between {
    /// The place of the pixel number `at`, where the component has `own` samples for `all` pixels,
    /// and `samples` in total, not 0.
    fn of(at: usize, (own, all): (u32, u32), samples: usize) -> Self {
        // The middle of the pixel is at (at + 1/2) · own/all, in samples of the component, and that of
        // sample n at n + 1/2. So this is the way from sample 0, in parts of 2 · all to a sample, and
        // that much again before it.
        let (own, all) = (u64::from(own), u64::from(all));
        let parts = 2 * all;
        let way = (2 * count(at) + 1) * own + parts - all;
        // A place in a line, and less than `parts`, so both fit.
        let before = usize::try_from(way / parts).unwrap_or(usize::MAX);
        let part = |part: u64| u32::try_from(part).unwrap_or_default();
        let last = samples - 1;
        Self {
            first: before.saturating_sub(1).min(last),
            second: before.min(last),
            weights: (part(parts - way % parts), part(way % parts)),
        }
    }

    #[inline]
    fn weigh(&self, first: u32, second: u32) -> u32 {
        first * self.weights.0 + second * self.weights.1
    }

    /// The samples that have a part in it: the first always has one.
    fn taken(&self) -> impl Iterator<Item = usize> {
        [self.first, self.second]
            .into_iter()
            .take(1 + usize::from(self.weights.1 > 0))
    }
}

#[cfg(test)]
mod tests {
    use super::{Between, halves, quotient, sampled};

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_component_has_the_samples_of_a_1_1() {
        // The example of T.81 §A.1.1: 512 by 512 with factors of 4 by 1, 2 by 2 and 1 by 1.
        assert_eq!([4, 2, 1].map(|own| sampled(512, own, 4)), [512, 256, 128]);
        assert_eq!([1, 2, 1].map(|own| sampled(512, own, 2)), [256, 512, 256]);
        assert_eq!([1, 2, 3].map(|own| sampled(7, own, 3)), [3, 5, 7]);
        assert_eq!(sampled(1, 1, 4), 1);
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn the_quotient_is_exact() {
        for parts in [1_u32, 2, 3, 4]
            .map(|h| [1, 2, 3, 4].map(|v| 4 * h * v))
            .concat()
        {
            let inverse = (1 << 32) / u64::from(parts) + 1;
            for sum in (0..=4095 * parts + parts / 2).step_by(if cfg!(miri) { 997 } else { 1 }) {
                assert_eq!(u32::from(quotient(sum, inverse)), sum / parts);
            }
        }
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn only_the_middle_goes_up_and_down_in_turn() {
        for parts in [4, 6, 8, 12, 16, 24, 32, 36, 48, 64] {
            for shared_by_lines in [false, true] {
                let halves = halves(parts, shared_by_lines);
                let sums = 0..=3 * parts;
                let of = |half: u32| sums.clone().map(move |sum| (sum + half) / parts);
                for (sum, (even, odd)) in (0..).zip(of(halves[0]).zip(of(halves[1]))) {
                    let (below, over) = (sum / parts, sum % parts);
                    if over == parts / 2 {
                        let (first, second) = if shared_by_lines { (1, 0) } else { (0, 1) };
                        assert_eq!((even, odd), (below + first, below + second));
                    } else {
                        let nearest = below + u32::from(over > parts / 2);
                        assert_eq!((even, odd), (nearest, nearest));
                    }
                }
            }
        }
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_pixel_is_between_the_nearest_samples() {
        let places = |own: u8, all: u8, pixels: usize| -> Vec<(usize, usize, u32, u32)> {
            let samples = sampled(pixels, own, all);
            (0..pixels)
                .map(|at| {
                    let Between {
                        first,
                        second,
                        weights,
                    } = Between::of(at, (own.into(), all.into()), samples);
                    (first, second, weights.0, weights.1)
                })
                .collect()
        };
        // Two pixels a sample: a quarter of the way to the next one.
        let two = [
            (0, 0, 1, 3),
            (0, 1, 3, 1),
            (0, 1, 1, 3),
            (1, 2, 3, 1),
            (1, 2, 1, 3),
        ];
        assert_eq!(places(1, 2, 5), two);
        // Three pixels a sample: the middle one is at the sample.
        let three = [
            (0, 0, 2, 4),
            (0, 1, 6, 0),
            (0, 1, 4, 2),
            (0, 1, 2, 4),
            (1, 1, 6, 0),
        ];
        assert_eq!(places(1, 3, 5), three);
        // Three pixels for two samples, whose middles are at 3/4 and 9/4 pixels.
        let half = [(0, 0, 1, 5), (0, 1, 3, 3), (1, 1, 5, 1)];
        assert_eq!(places(2, 3, 3), half);
        // As many samples as pixels.
        assert_eq!(places(4, 4, 2), [(0, 1, 8, 0), (1, 1, 8, 0)]);
    }
}
