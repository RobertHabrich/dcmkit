//! Decoding a scan into the native frame (T.87 Annexes B and D).

use crate::codecs::JpegLsError;
use crate::codecs::decode::{count, put_cells};
use crate::codecs::jpeg_ls::bits::{Bits, next_marker};
use crate::codecs::jpeg_ls::color::Inverse;
use crate::codecs::jpeg_ls::contexts::RunIndex;
use crate::codecs::jpeg_ls::headers::{Frame, Interleave, Scan};
use crate::codecs::jpeg_ls::lines::{Incomplete, Lines, Stop};
use crate::codecs::jpeg_ls::parameters::Coding;
use crate::codecs::markers::Segments;

/// The native frame that scans are decoded to, color-by-pixel, and 0 where nothing is decoded.
pub(super) struct Pixels<'f> {
    /// `rows` by `columns` by the components of the frame, a cell for each sample.
    pub(super) data: &'f mut [u8],
    /// Neither is 0.
    pub(super) rows: usize,
    pub(super) columns: usize,
    /// The bytes of a cell, not 0, which hold the precision of the frame.
    pub(super) cell: usize,
}

/// What decoding a scan came to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Outcome {
    /// The samples there are no data for.
    pub(super) missing: u64,
    /// The whole bytes of coded data that no sample needs.
    pub(super) surplus: u64,
    /// Whether coded data ends in a byte `FF` without the one T.87 has after it.
    pub(super) unstuffed: bool,
    /// Whether undoing the point transform gave a sample more bits than the precision of the frame.
    pub(super) over_precision: bool,
}

/// How a scan is coded, beside what its header says.
#[derive(Debug, Clone, Copy)]
pub(super) struct Mode {
    pub(super) coding: Coding,
    /// The MCUs of a restart interval, 0 for none.
    pub(super) restart_interval: u32,
    /// The color transform to undo, for a scan of all three components of an image, without a point
    /// transform, whose sampling factors are all 1.
    pub(super) transform: Option<Inverse>,
}

/// Components that are coded together: one, or all of a sample-interleaved scan.
struct Group<'s> {
    /// Their places in the frame.
    places: &'s [usize],
    run: RunIndex,
    /// The last line and the one before it, interleaved, with a pixel more at both ends.
    line: Vec<u16>,
    above: Vec<u16>,
}

/// Decodes the `scan` of `frame`, whose coded data `segments` has come to, into `pixels`, and goes to
/// the marker after it. Samples that are missing are an error unless `fill`ed.
pub(super) fn decode(
    segments: &mut Segments<'_>,
    (scan, frame): (&Scan, &Frame),
    mode: &Mode,
    pixels: &mut Pixels<'_>,
    fill: bool,
) -> Result<Outcome, JpegLsError> {
    let mut reader = Reader::new(scan, frame, mode.transform, pixels.columns);
    let start = Lines::new(mode.coding);
    let units = pixels.rows.div_ceil(reader.unit);
    let interval = match usize::try_from(mode.restart_interval) {
        Ok(interval @ 1..) => interval.min(units),
        _ => units,
    };
    let needed = count(pixels.rows) * count(pixels.columns * scan.places.len());
    let mut outcome = Outcome::default();
    let mut actual = 0;
    let mut unit = 0;
    for number in (0..8).cycle() {
        let mut bits = Bits::new(segments.codestream(), segments.at());
        let mut lines = start.clone();
        reader.restart();
        let last = (unit + interval).min(units);
        let mut stop = None;
        while unit < last && stop.is_none() {
            let samples;
            (samples, stop) = reader.unit(&mut lines, &mut bits, unit, pixels);
            actual += count(samples);
            unit += 1;
        }
        let offset = count(bits.position());
        match stop {
            Some(Stop::NoCode) => return Err(JpegLsError::InvalidCode { offset }),
            Some(Stop::Run) => return Err(JpegLsError::RunTooLong { offset }),
            Some(Stop::End) | None => {}
        }

        let end = bits.end();
        segments.go_to(end.at);
        outcome.unstuffed |= end.unstuffed;
        let too_short = JpegLsError::TooShort {
            offset: count(end.at),
            needed,
            actual,
        };
        if stop.is_none() {
            outcome.surplus += count(end.unused);
        } else if !fill && actual < needed {
            // Otherwise all that is missing completes the last MCU, beyond the image.
            return Err(too_short);
        }
        unit = last;
        if unit == units {
            break;
        }
        if !segments.restart(number)? {
            if !fill {
                return Err(too_short);
            }
            break;
        }
    }
    outcome.surplus += count(segments.skip_intervals(next_marker));
    outcome.missing = needed - actual;
    outcome.over_precision = u32::from(reader.all_bits) << scan.low >> frame.precision != 0;
    Ok(outcome)
}

/// What decodes a scan MCU by MCU.
struct Reader<'s> {
    groups: Vec<Group<'s>>,
    /// The components of a group.
    together: usize,
    /// The lines of a component in an MCU (T.87 §B.4).
    unit: usize,
    transform: Option<Inverse>,
    /// The components of the frame.
    in_frame: usize,
    precision: u8,
    point_transform: u8,
    /// All bits that are set in a sample, before the point transform is undone.
    all_bits: u16,
}

impl<'s> Reader<'s> {
    fn new(scan: &'s Scan, frame: &Frame, transform: Option<Inverse>, columns: usize) -> Self {
        let (together, unit) = match scan.interleave {
            Interleave::None => (1, 1),
            Interleave::Line => (1, frame.vertical.into()),
            Interleave::Sample => (scan.places.len(), 1),
        };
        let line = vec![0; (columns + 2) * together];
        let group = |places| Group {
            places,
            run: RunIndex::default(),
            line: line.clone(),
            above: line.clone(),
        };
        Self {
            groups: scan.places.chunks(together).map(group).collect(),
            together,
            unit,
            transform,
            in_frame: frame.components.len(),
            precision: frame.precision,
            point_transform: scan.low,
            all_bits: 0,
        }
    }

    /// Starts a restart interval: the line above the next one is 0 (T.87 §D.4).
    fn restart(&mut self) {
        for group in &mut self.groups {
            group.run = RunIndex::default();
            group.line.fill(0);
        }
    }

    /// Decodes the MCU `number` into `pixels`. Returns how many samples of the image it has, and why
    /// they are not all.
    fn unit(
        &mut self,
        lines: &mut Lines,
        bits: &mut Bits<'_>,
        number: usize,
        pixels: &mut Pixels<'_>,
    ) -> (usize, Option<Stop>) {
        let first = number * self.unit;
        let mut all = 0;
        for at in 0..self.groups.len() {
            for row in first..first + self.unit {
                let group = &mut self.groups[at];
                std::mem::swap(&mut group.line, &mut group.above);
                let (above, line) = (&mut group.above, &mut group.line);
                let decoded = lines.decode(bits, &mut group.run, self.together, above, line);
                let incomplete = decoded.err();
                let len = incomplete.map_or(pixels.columns * self.together, |line| line.samples);
                // Others only complete the last MCU.
                if row < pixels.rows {
                    self.put(at, len, row, pixels);
                    all += len;
                }
                if let Some(Incomplete { stop, .. }) = incomplete {
                    if let Some(transform) = self.transform {
                        // Of the pixels of which one is missing, the others say nothing.
                        let last = at + 1 == self.groups.len();
                        let whole = if last { len / self.together } else { 0 };
                        all = 3 * whole;
                        self.undo(transform, whole, row, pixels);
                    }
                    return (all, Some(stop));
                }
            }
        }
        if let Some(transform) = self.transform {
            self.undo(transform, pixels.columns, first, pixels);
        }
        (all, None)
    }

    /// Puts the first `len` samples of the last line of the group `at` into the `row` of `pixels`.
    fn put(&mut self, at: usize, len: usize, row: usize, pixels: &mut Pixels<'_>) {
        let Group { places, line, .. } = &self.groups[at];
        let line = &line[self.together..self.together + len];
        let (cell, shift) = (pixels.cell, self.point_transform);
        if shift > 0 {
            self.all_bits |= line.iter().fold(0, |all, sample| all | sample);
        }
        let to = pixels.row(row, self.in_frame);
        if places.iter().copied().eq(0..self.in_frame) {
            put_cells(line.iter(), to.chunks_exact_mut(cell), shift, cell);
            return;
        }
        for (nth, place) in places.iter().enumerate() {
            let to = to
                .chunks_exact_mut(cell)
                .skip(*place)
                .step_by(self.in_frame);
            put_cells(
                line.iter().skip(nth).step_by(self.together),
                to,
                shift,
                cell,
            );
        }
    }

    /// Undoes the color transform for the first `whole` pixels of a `row`, and makes the others 0.
    fn undo(&self, transform: Inverse, whole: usize, row: usize, pixels: &mut Pixels<'_>) {
        let cell = pixels.cell;
        let row = pixels.row(row, self.in_frame);
        let (whole, rest) = row.split_at_mut(whole * self.in_frame * cell);
        transform.undo(whole, cell, self.precision);
        rest.fill(0);
    }
}

impl Pixels<'_> {
    /// The cells of a row, of `components` samples a pixel.
    fn row(&mut self, row: usize, components: usize) -> &mut [u8] {
        let len = self.columns * components * self.cell;
        &mut self.data[row * len..(row + 1) * len]
    }
}
