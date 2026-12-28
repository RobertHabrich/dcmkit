//! Scans of the lossless mode with Huffman coding, process 14 (T.81 Annex H).

use crate::codecs::JpegError;
use crate::codecs::decode::count;
use crate::codecs::jpeg::bits::{Bits, next_marker};
use crate::codecs::jpeg::headers::{Frame, Scan, Tables};
use crate::codecs::jpeg::huffman::HuffmanTable;
use crate::codecs::jpeg::segments::Segments;

/// The category of the difference 32768, which has no extra bits (T.81 Table H.2).
const NO_EXTRA_BITS: u8 = 16;

/// The 16 bits that some encoders write after that category all the same: the lowest ones of
/// -32768 - 1, as the extra bits of a negative difference are those of the difference minus 1 (T.81
/// §F.1.2.1.1).
const EXTRA_BITS: u64 = 0x7FFF;

/// The bits that [`Categories`] looks up at once. A longer code, which is a rare one, is searched.
const LOOKED_UP: u32 = 12;

/// The native frame that scans are decoded to, color-by-pixel, and 0 where nothing is decoded.
pub(super) struct Pixels<'f> {
    /// `rows` by `columns` by the components of the frame, a cell for each sample.
    pub(super) data: &'f mut [u8],
    /// Not 0.
    pub(super) rows: usize,
    /// The bytes of a cell, not 0. A sample that does not fit it loses its top bits.
    pub(super) cell: usize,
}

/// What decoding a scan came to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is something found, and reported, by itself"
)]
pub(super) struct Outcome {
    /// The samples there are no data for.
    pub(super) missing: u64,
    /// Whether the data ended too early: also where all that is missing only completes the last
    /// MCUs, beyond the image.
    pub(super) short: bool,
    /// The whole bytes of entropy-coded data that no sample needs.
    pub(super) surplus: u64,
    /// Whether the scan was read with 16 bits after the category of 32768.
    pub(super) extra_bits: bool,
    /// Whether the scan was read by T.81, but could be read with those bits as well.
    pub(super) ambiguous: bool,
    /// Whether a sample has more bits than the precision of the frame.
    pub(super) over_precision: bool,
}

impl Outcome {
    fn uses_all(self) -> bool {
        !self.short && self.surplus == 0
    }
}

/// Decodes the scan with the header `scan`, whose entropy-coded data `segments` has come to, into
/// `pixels`, and goes to the marker after it. Samples that are missing are an error unless
/// `fill`ed.
///
/// `at` is where the marker of the scan is. All components of the frame have the same sampling
/// factors.
///
/// Some encoders write [`EXTRA_BITS`] after the category of the difference 32768, where T.81
/// §H.1.2.2 has none. So if they follow it in a scan, the scan is read once more without them, for
/// which they have to follow each. If that uses the data exactly, it is taken where there was no
/// code for some bits in the first reading, or data was left before a marker. Where the first one has
/// all samples of the image otherwise, it stays, and the outcome is `ambiguous`.
///
/// Where samples are missing, the first reading stays as well: that is what a right scan that was cut
/// off comes to, and the only thing it can come to. The bits up to the cut are codes, and those of
/// one that is cut are the start of a longer one, whatever 0 follow them ([`Categories::search`]), so
/// that the data ends in it.
pub(super) fn decode(
    segments: &mut Segments<'_>,
    (scan, at): (&Scan, usize),
    (frame, tables): (&Frame, &Tables),
    pixels: &mut Pixels<'_>,
    fill: bool,
) -> Result<Outcome, JpegError> {
    let mut lookups: [Option<Categories<'_>>; 4] = [const { None }; 4];
    for (_, destination) in &scan.components {
        let place = usize::from(*destination);
        let table = tables.huffman.get(place).and_then(Option::as_ref);
        let table = table.ok_or(JpegError::NoHuffmanTable {
            destination: *destination,
            offset: count(at),
        })?;
        if let Some(lookup) = lookups.get_mut(place)
            && lookup.is_none()
        {
            *lookup = Some(Categories::of(table));
        }
    }
    let codes: Vec<&Categories<'_>> = scan
        .components
        .iter()
        .filter_map(|(_, destination)| lookups.get(usize::from(*destination))?.as_ref())
        .collect();
    let interval = (tables.restart_interval, at);
    let reader = Reader::new(scan, frame, interval, codes, pixels.rows)?;

    let start = segments.clone();
    let mut special = Special::default();
    let first = reader.read(segments, Some(pixels), fill, &mut special);
    let exact = match &first {
        // At the end of the codestream, a marker that was cut off after its `FF` and a 0 that pads
        // the fragment are data left as well, so that shows nothing.
        Ok(outcome) if outcome.missing == 0 => {
            outcome.surplus == 0 || segments.at() == segments.codestream().len()
        }
        Err(JpegError::InvalidCode { .. }) if !special.ended => false,
        _ => return first,
    };
    // Up to the first such category, the two readings are the same.
    if special.first_followed != Some(true) {
        return first;
    }
    special.extra_bits = true;
    // Without a frame, whose samples are to stay as they are if this is no better.
    let again = reader.read(&mut start.clone(), None, false, &mut special);
    if !again.is_ok_and(Outcome::uses_all) {
        return first;
    }
    if exact {
        return first.map(|outcome| Outcome {
            ambiguous: true,
            ..outcome
        });
    }
    *segments = start;
    reader.read(segments, Some(pixels), false, &mut special)
}

/// A Huffman table of difference categories, with the codes of up to [`LOOKED_UP`] bits by the
/// bits.
struct Categories<'t> {
    table: &'t HuffmanTable,
    /// The length of the code and the category by the first bits. The length is 0 where the code is
    /// longer, there is none, or it is that of [`NO_EXTRA_BITS`].
    entries: Box<[(u8, u8); 1 << LOOKED_UP]>,
}

/// Why there is no difference.
enum Stop {
    /// The data ends.
    End,
    /// There is no code for the bits, or [`EXTRA_BITS`] are not where they are left out.
    NoCode,
}

impl<'t> Categories<'t> {
    fn of(table: &'t HuffmanTable) -> Self {
        let mut entries = Box::new([(0, 0); 1 << LOOKED_UP]);
        for code in table.codes() {
            let length = u32::from(code.length);
            if length <= LOOKED_UP && code.value != NO_EXTRA_BITS {
                let first = (code.bits >> (16 - LOOKED_UP)) as usize;
                let entries = entries.iter_mut().skip(first);
                for entry in entries.take(1 << (LOOKED_UP - length)) {
                    *entry = (code.length, code.value);
                }
            }
        }
        Self { table, entries }
    }

    /// The next difference (T.81 §H.1.2.2, §F.2.2.1), modulo 2^16.
    #[inline]
    fn next(&self, bits: &mut Bits<'_>, special: &mut Special) -> Result<u16, Stop> {
        let next = bits.peek();
        let (length, category) = self.entries[(next >> (64 - LOOKED_UP)) as usize];
        if length == 0 {
            return self.search(bits, special);
        }
        difference(bits, next, length, category)
    }

    #[cold]
    fn search(&self, bits: &mut Bits<'_>, special: &mut Special) -> Result<u16, Stop> {
        let next = bits.peek();
        let Some(code) = self.table.find((next >> 48) as u16) else {
            // The bits after the end are 0, so if there is a code that starts with those before it,
            // one was found.
            return Err(if bits.only_padding() {
                Stop::End
            } else {
                Stop::NoCode
            });
        };
        if code.value != NO_EXTRA_BITS {
            return difference(bits, next, code.length, code.value);
        }
        if !bits.skip(code.length.into()) {
            return Err(Stop::End);
        }
        let followed = bits.peek() >> 48 == EXTRA_BITS;
        special.first_followed.get_or_insert(followed);
        if special.extra_bits && !(followed && bits.skip(16)) {
            return Err(Stop::NoCode);
        }
        Ok(1 << 15)
    }
}

/// How the category of the difference 32768 is read.
#[derive(Default)]
struct Special {
    /// Whether [`EXTRA_BITS`] have to follow it, and are left out.
    extra_bits: bool,
    /// Whether they follow the first one, `None` if there was none.
    first_followed: Option<bool>,
    /// Whether the data ended before the samples of a restart interval did.
    ended: bool,
}

/// The difference of `category`, below 16, whose code of `length` bits is at the start of the `next`
/// bits, followed by as many extra bits as the category says (T.81 §F.1.2.1.1): those of the
/// difference where they start with 1, and those of the difference minus 1 where they start with 0.
#[inline]
#[expect(
    clippy::cast_possible_truncation,
    reason = "a number of at most 15 bits, and its difference to 2^16 for a negative one"
)]
fn difference(bits: &mut Bits<'_>, next: u64, length: u8, category: u8) -> Result<u16, Stop> {
    let (length, category) = (u32::from(length), u32::from(category));
    if !bits.skip(length + category) {
        return Err(Stop::End);
    }
    let extra = next << length;
    let value = (extra >> 1 >> (63 - category)) as u16;
    // Without a branch, as either sign is as likely: 2^category - 1 less where the first bit is 0.
    let negative = ((extra >> 63) as u16).wrapping_sub(1);
    Ok(value.wrapping_sub(((1 << category) - 1) & negative))
}

/// What is the same however often a scan is read.
struct Reader<'s> {
    scan: &'s Scan,
    codes: Vec<&'s Categories<'s>>,
    /// The components of the frame.
    in_frame: usize,
    /// The lines and samples per line of a component.
    rows: usize,
    columns: usize,
    /// The samples per line and the lines of a component in an MCU (T.81 §A.2).
    unit: (usize, usize),
    /// The rows of MCUs in a restart interval, all without one.
    interval: usize,
    /// The precision of the frame, without the point transform.
    precision: u8,
}

/// The samples of a row of MCUs, a line after the other, in each the components interleaved, and
/// the line before them.
struct Lines {
    before: Vec<u16>,
    lines: Vec<u16>,
}

impl<'s> Reader<'s> {
    /// `at` is where the marker of the scan is.
    fn new(
        scan: &'s Scan,
        frame: &Frame,
        (restart_interval, at): (u16, usize),
        codes: Vec<&'s Categories<'s>>,
        rows: usize,
    ) -> Result<Self, JpegError> {
        // A scan of one component has a sample for each MCU whatever the factors (T.81 §A.2.2).
        let unit = match (scan.components.as_slice(), frame.components.first()) {
            ([_, _, ..], Some(component)) => {
                (component.sampling.0.into(), component.sampling.1.into())
            }
            _ => (1, 1),
        };
        let columns = usize::from(frame.columns);
        let units = columns.div_ceil(unit.0);
        let all = rows.div_ceil(unit.1);
        let interval = usize::from(restart_interval);
        let interval = if interval == 0 || interval >= units * all {
            all
        } else if interval.is_multiple_of(units) {
            interval / units
        } else {
            return Err(JpegError::RestartInterval {
                interval: restart_interval,
                // At most 65535.
                row: u32::try_from(units).unwrap_or(u32::MAX),
                offset: count(at),
            });
        };
        Ok(Self {
            scan,
            codes,
            in_frame: frame.components.len(),
            rows,
            columns,
            unit,
            interval,
            precision: frame.precision,
        })
    }

    /// The samples of a line, with those that complete the last MCU.
    fn stride(&self) -> usize {
        self.columns.next_multiple_of(self.unit.0) * self.codes.len()
    }

    /// Reads the scan, into `pixels` if there are any.
    fn read(
        &self,
        segments: &mut Segments<'_>,
        mut pixels: Option<&mut Pixels<'_>>,
        fill: bool,
        special: &mut Special,
    ) -> Result<Outcome, JpegError> {
        let codestream = segments.codestream();
        let stride = self.stride();
        let mut lines = Lines {
            before: vec![0; stride],
            lines: vec![0; stride * self.unit.1],
        };
        let needed = count(self.rows) * count(self.columns * self.codes.len());
        let mut outcome = Outcome {
            extra_bits: special.extra_bits,
            ..Outcome::default()
        };
        let mut actual = 0;
        let mut all_bits = 0;

        let rows = self.rows.div_ceil(self.unit.1);
        let mut row = 0;
        for number in (0..8).cycle() {
            let mut bits = Bits::new(codestream, segments.at());
            let mut complete = true;
            for in_interval in 0..self.interval.min(rows - row) {
                let decoded = self.differences(&mut bits, &mut lines.lines, special);
                let decoded = decoded.map_err(|_| JpegError::InvalidCode {
                    offset: count(bits.position()),
                })?;
                self.undo_prediction(&mut lines, in_interval == 0);
                complete = decoded == lines.lines.len();
                if !complete {
                    // Undone as differences of 0, they would be guesses.
                    for at in decoded..lines.lines.len() {
                        lines.lines[self.place(at)] = 0;
                    }
                }
                let first = (row + in_interval) * self.unit.1;
                all_bits |= self.put(&lines, first, pixels.as_deref_mut());
                actual += self.inside(decoded, self.rows - first);
                if !complete {
                    break;
                }
            }
            let end = bits.end();
            segments.go_to(end.at);
            if complete {
                outcome.surplus += count(end.unused);
            } else {
                outcome.short = true;
                special.ended = true;
            }
            if !complete && !fill && actual < needed {
                return Err(JpegError::TooShort {
                    offset: count(end.at),
                    needed,
                    actual,
                });
            }

            row += self.interval;
            if row >= rows {
                break;
            }
            match segments.marker()? {
                Some(marker) if marker.restart() == Some(number) => {}
                Some(marker) if let Some(found) = marker.restart() => {
                    return Err(JpegError::RestartOrder {
                        expected: number,
                        found,
                        offset: count(marker.at),
                    });
                }
                _ => {
                    segments.go_to(end.at);
                    outcome.short = true;
                    special.ended = true;
                    if !fill {
                        return Err(JpegError::TooShort {
                            offset: count(end.at),
                            needed,
                            actual,
                        });
                    }
                    break;
                }
            }
        }

        outcome.surplus += count(skip_intervals(segments));
        outcome.missing = needed - actual;
        let bits = u32::from(self.precision - self.scan.point_transform);
        outcome.over_precision = u32::from(all_bits) >> bits != 0;
        Ok(outcome)
    }

    /// Reads the differences of a row of MCUs to their places in `lines`, and returns how many
    /// there are, fewer than `lines` has if the data ends.
    fn differences(
        &self,
        bits: &mut Bits<'_>,
        lines: &mut [u16],
        special: &mut Special,
    ) -> Result<usize, Stop> {
        if self.unit == (1, 1) {
            // In the order of `lines`.
            return match self.codes.as_slice() {
                [one] => in_order([*one], bits, lines, special),
                [one, two] => in_order([*one, *two], bits, lines, special),
                [one, two, three] => in_order([*one, *two, *three], bits, lines, special),
                [one, two, three, four] => {
                    in_order([*one, *two, *three, *four], bits, lines, special)
                }
                _ => Ok(0),
            };
        }
        let in_unit = self.unit.0 * self.unit.1;
        let codes = self.codes.iter();
        let codes = codes.flat_map(|codes| std::iter::repeat_n(codes, in_unit));
        for (at, codes) in (0..lines.len()).zip(codes.cycle()) {
            match codes.next(bits, special) {
                Ok(difference) => lines[self.place(at)] = difference,
                Err(Stop::End) => return Ok(at),
                Err(stop) => return Err(stop),
            }
        }
        Ok(lines.len())
    }

    /// The place in the lines of a row of MCUs of the sample that is number `at` in the data: each
    /// MCU has the samples of a component line by line, component by component (T.81 §A.2.3).
    fn place(&self, at: usize) -> usize {
        let (width, height) = self.unit;
        let components = self.codes.len();
        let (unit, at) = (
            at / (components * width * height),
            at % (components * width * height),
        );
        let (component, at) = (at / (width * height), at % (width * height));
        let (line, column) = (at / width, at % width);
        line * self.stride() + (unit * width + column) * components + component
    }

    /// How many of the first `decoded` samples of a row of MCUs are in the image, of which `rows`
    /// are left, and not only there to complete an MCU.
    fn inside(&self, decoded: usize, rows: usize) -> u64 {
        let line = self.columns * self.codes.len();
        if decoded == self.stride() * self.unit.1 {
            return count(line * rows.min(self.unit.1));
        }
        let inside = |at: &usize| {
            let place = self.place(*at);
            place % self.stride() < line && place / self.stride() < rows
        };
        count((0..decoded).filter(inside).count())
    }

    /// Makes the samples of the differences in `lines`, those of a row of MCUs, which is the first
    /// one of the scan or a restart interval or not (T.81 §H.1.2.1), and keeps the last line for
    /// the next row.
    fn undo_prediction(&self, lines: &mut Lines, first: bool) {
        let stride = self.stride();
        let mut above = lines.before.as_mut_slice();
        for (number, line) in lines.lines.chunks_exact_mut(stride).enumerate() {
            let predictor = if first && number == 0 {
                above.fill(1 << (self.precision - self.scan.point_transform - 1));
                1
            } else {
                self.scan.predictor
            };
            match self.codes.len() {
                1 => undo::<1>(predictor, above, line),
                2 => undo::<2>(predictor, above, line),
                3 => undo::<3>(predictor, above, line),
                _ => undo::<4>(predictor, above, line),
            }
            above = line;
        }
        lines
            .before
            .copy_from_slice(&lines.lines[stride * (self.unit.1 - 1)..]);
    }

    /// Puts the samples of a row of MCUs, whose first line is number `row` of the image, into
    /// `pixels`. Returns all bits that are set in one of them, before the point transform is undone.
    fn put(&self, lines: &Lines, row: usize, pixels: Option<&mut Pixels<'_>>) -> u16 {
        let in_scan = self.codes.len();
        let shift = self.scan.point_transform;
        let lines = lines.lines.chunks_exact(self.stride());
        let lines = lines.map(|line| &line[..self.columns * in_scan]);
        let Some(pixels) = pixels else {
            return 0;
        };
        let cell = pixels.cell;
        let line_len = self.columns * self.in_frame * cell;
        let rows = pixels.data.chunks_exact_mut(line_len).skip(row);
        let mut all = 0;
        let in_order = in_scan == self.in_frame
            && self
                .scan
                .components
                .iter()
                .enumerate()
                .all(|(at, (place, _))| at == *place);
        for (line, to) in lines.zip(rows) {
            all |= line.iter().fold(0, |all, sample| all | sample);
            if in_order {
                put_cells(line.iter(), to.chunks_exact_mut(cell), shift, cell);
                continue;
            }
            for (at, (place, _)) in self.scan.components.iter().enumerate() {
                let to = to
                    .chunks_exact_mut(cell)
                    .skip(*place)
                    .step_by(self.in_frame);
                put_cells(line.iter().skip(at).step_by(in_scan), to, shift, cell);
            }
        }
        all
    }
}

/// Puts `samples` into the cells `to` of `cell` bytes, which are 0 or have the same samples,
/// little-endian.
fn put_cells<'c>(
    samples: impl Iterator<Item = &'c u16>,
    to: impl Iterator<Item = &'c mut [u8]>,
    shift: u8,
    cell: usize,
) {
    if cell == 1 {
        for (sample, to) in samples.zip(to) {
            [to[0], _] = (sample << shift).to_le_bytes();
        }
    } else {
        for (sample, to) in samples.zip(to) {
            to[..2].copy_from_slice(&(sample << shift).to_le_bytes());
        }
    }
}

/// Reads the differences of `lines`, in the order of the data, with the codes of one component
/// after the other.
fn in_order<const N: usize>(
    codes: [&Categories<'_>; N],
    bits: &mut Bits<'_>,
    lines: &mut [u16],
    special: &mut Special,
) -> Result<usize, Stop> {
    for (pixel, differences) in lines.as_chunks_mut::<N>().0.iter_mut().enumerate() {
        for (component, (difference, codes)) in differences.iter_mut().zip(codes).enumerate() {
            match codes.next(bits, special) {
                Ok(value) => *difference = value,
                Err(Stop::End) => return Ok(pixel * N + component),
                Err(stop) => return Err(stop),
            }
        }
    }
    Ok(lines.len())
}

/// Makes the samples of the differences in `line`, of `N` interleaved components, with `above`, the
/// samples of the line above, and the predictor of a selection value (T.81 Table H.1). The sample
/// above predicts the first one of a line.
fn undo<const N: usize>(predictor: u8, above: &[u16], line: &mut [u16]) {
    // The halves are of numbers of 17 bits with a sign, so they fit 16 bits.
    #[expect(clippy::cast_possible_truncation, reason = "as said above")]
    let half = |more: u16, less: u16| ((i32::from(more) - i32::from(less)) >> 1) as i16;
    match predictor {
        1 => undo_with::<N>(above, line, |a, _, _| a),
        2 => undo_with::<N>(above, line, |_, b, _| b),
        3 => undo_with::<N>(above, line, |_, _, c| c),
        4 => undo_with::<N>(above, line, |a, b, c| a.wrapping_add(b).wrapping_sub(c)),
        5 => undo_with::<N>(above, line, |a, b, c| a.wrapping_add_signed(half(b, c))),
        6 => undo_with::<N>(above, line, |a, b, c| b.wrapping_add_signed(half(a, c))),
        _ => undo_with::<N>(above, line, u16_mean),
    }
}

/// Half the sum of `a` and `b`, rounded down.
fn u16_mean(a: u16, b: u16, _: u16) -> u16 {
    a.midpoint(b)
}

/// [`undo`] with the prediction of a sample from that to its left, above it, and above to its left.
fn undo_with<const N: usize>(
    above: &[u16],
    line: &mut [u16],
    predict: impl Fn(u16, u16, u16) -> u16,
) {
    let mut pixels = line
        .as_chunks_mut::<N>()
        .0
        .iter_mut()
        .zip(above.as_chunks::<N>().0);
    let Some((first, first_above)) = pixels.next() else {
        return;
    };
    for (sample, above) in first.iter_mut().zip(first_above) {
        *sample = sample.wrapping_add(*above);
    }
    let (mut left, mut above_left) = (*first, *first_above);
    for (pixel, above) in pixels {
        for component in 0..N {
            let prediction = predict(left[component], above[component], above_left[component]);
            pixel[component] = pixel[component].wrapping_add(prediction);
        }
        (left, above_left) = (*pixel, *above);
    }
}

/// Skips the restart intervals that follow the last one of a scan, and returns their bytes.
fn skip_intervals(segments: &mut Segments<'_>) -> usize {
    let start = segments.at();
    loop {
        let end = segments.at();
        match segments.marker() {
            Ok(Some(marker)) if marker.restart().is_some() => {
                let next = next_marker(segments.codestream(), segments.at());
                segments.go_to(next);
            }
            _ => {
                segments.go_to(end);
                return end - start;
            }
        }
    }
}
