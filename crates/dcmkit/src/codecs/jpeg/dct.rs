//! Scans of the sequential DCT processes with Huffman coding: Baseline, process 1, and Extended,
//! processes 2 and 4 (T.81 Annex F).

use crate::codecs::JpegError;
use crate::codecs::decode::count;
use crate::codecs::jpeg::bits::{Bits, next_marker};
use crate::codecs::jpeg::headers::{Frame, Scan, Tables};
use crate::codecs::jpeg::huffman::Lookup;
use crate::codecs::jpeg::idct::Coefficients;
use crate::codecs::jpeg::lossless::Outcome;
use crate::codecs::jpeg::planes::Planes;
use crate::codecs::markers::Segments;

/// The place in a block, line by line, of each coefficient in the order of the data (T.81 Figure
/// A.6).
pub(super) const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Of an AC coefficient, no more of the block follow (T.81 §F.1.2.2.1).
pub(super) const END_OF_BLOCK: u8 = 0x00;
/// 16 coefficients of 0, and another follows.
pub(super) const SIXTEEN_ZEROS: u8 = 0xF0;

/// The largest DC coefficient before it is dequantized, as the differences make it. Real ones have at
/// most 15 bits and a sign; damaged differences could add up to any number.
const MOST_DC: i32 = 0x7FFF;

/// Decodes the scan with the header `scan`, whose entropy-coded data `segments` has come to, into
/// `planes`, and goes to the marker after it. Samples that are missing are an error unless `fill`ed.
///
/// `at` is where the marker of the scan is. The outcome does not say how many samples are missing: that
/// shows in the end, once the components have the size of the frame.
pub(super) fn decode(
    segments: &mut Segments<'_>,
    (scan, at): (&Scan, usize),
    (frame, tables): (&Frame, &Tables),
    planes: &mut Planes<'_>,
    fill: bool,
) -> Result<Outcome, JpegError> {
    let alone = scan.components.len() == 1;
    // The categories of the coefficients (T.81 Table F.1, Table F.2): the DC ones, which are
    // differences, are a bit longer.
    let most = if frame.precision == 8 { 11 } else { 15 };
    let difference = |category: u8| category <= most;
    let coefficient = |value: u8| {
        let category = value & 0xF;
        (1..most).contains(&category) || matches!(value, END_OF_BLOCK | SIXTEEN_ZEROS)
    };
    let mut lookups: [[Option<Lookup<'_>>; 4]; 2] = [const { [const { None }; 4] }; 2];
    for component in &scan.components {
        for (class, destination) in [(0, component.huffman), (1, component.huffman_ac)] {
            let table = tables.huffman(class, destination, at)?;
            let place = &mut lookups[usize::from(class)][usize::from(destination)];
            if place.is_none() {
                *place = Some(if class == 0 {
                    Lookup::of(table, difference)
                } else {
                    Lookup::of(table, coefficient)
                });
            }
        }
    }
    let mut parts = Vec::with_capacity(scan.components.len());
    for component in &scan.components {
        let lookup =
            |class: usize, destination: u8| lookups[class][usize::from(destination)].as_ref();
        let of_frame = &frame.components[component.place];
        let quantization = tables.quantization(of_frame.quantization, at)?;
        let (Some(dc), Some(ac)) = (
            lookup(0, component.huffman),
            lookup(1, component.huffman_ac),
        ) else {
            continue;
        };
        parts.push(Part {
            component: component.place,
            // A scan of one component has a block for each MCU whatever the factors (T.81 §A.2.2).
            unit: if alone {
                (1, 1)
            } else {
                (of_frame.sampling.0.into(), of_frame.sampling.1.into())
            },
            dc,
            ac,
            quantization,
        });
    }

    let sizes: Vec<(usize, usize)> = parts
        .iter()
        .map(|part| planes.size(part.component))
        .collect();
    // The MCUs of a line and the lines of them, the same by each component (T.81 §A.2.4).
    let mcus = sizes
        .iter()
        .zip(&parts)
        .fold((0_usize, 0_usize), |most, (size, part)| {
            let (width, height) = (8 * part.unit.0, 8 * part.unit.1);
            (
                most.0.max(size.0.div_ceil(width)),
                most.1.max(size.1.div_ceil(height)),
            )
        });
    let reader = Reader {
        parts,
        mcus_per_line: mcus.0,
        mcus: mcus.0 * mcus.1,
        interval: usize::from(tables.restart_interval),
        precision: frame.precision,
        needed: sizes.iter().map(|size| count(size.0) * count(size.1)).sum(),
    };
    reader.read(segments, planes, fill)
}

/// A component in a scan, with its tables.
struct Part<'s> {
    /// Its place in the frame.
    component: usize,
    /// The blocks in a line and the lines of them in an MCU.
    unit: (usize, usize),
    dc: &'s Lookup<'s>,
    ac: &'s Lookup<'s>,
    /// In the order of the data.
    quantization: &'s [u16; 64],
}

/// Why there is no block.
enum Stop {
    /// The data ends.
    End,
    /// There is no code for the bits.
    NoCode,
    /// The code is for no coefficient that there can be.
    NoCoefficient,
}

/// What reading a scan goes on with from block to block.
struct State {
    /// The last DC coefficients of the parts.
    means: [i32; 4],
    block: Coefficients,
    /// Whether a block ended with [`SIXTEEN_ZEROS`].
    zeros_at_end: bool,
}

struct Reader<'s> {
    parts: Vec<Part<'s>>,
    mcus_per_line: usize,
    /// The MCUs of the scan.
    mcus: usize,
    /// Those of a restart interval, 0 for no restarts.
    interval: usize,
    precision: u8,
    /// The samples of the scan.
    needed: u64,
}

impl Reader<'_> {
    fn read(
        &self,
        segments: &mut Segments<'_>,
        planes: &mut Planes<'_>,
        fill: bool,
    ) -> Result<Outcome, JpegError> {
        let codestream = segments.codestream();
        let interval = match self.interval {
            0 => self.mcus,
            interval => interval,
        };
        let mut surplus = 0;
        let mut actual = 0;
        let mut state = State {
            means: [0; 4],
            block: Coefficients::new(),
            zeros_at_end: false,
        };
        let mut first = 0;
        for number in (0..8).cycle() {
            let mut bits = Bits::new(codestream, segments.at());
            state.means = [0; 4];
            let mut complete = true;
            for mcu in first..self.mcus.min(first + interval) {
                match self.mcu(mcu, &mut bits, &mut state, planes) {
                    (samples, None) => actual += samples,
                    (samples, Some(Stop::End)) => {
                        actual += samples;
                        complete = false;
                        break;
                    }
                    (_, Some(stop)) => {
                        let offset = count(bits.position());
                        return Err(match stop {
                            Stop::NoCoefficient => JpegError::InvalidCoefficient { offset },
                            _ => JpegError::InvalidCode { offset },
                        });
                    }
                }
            }
            let end = bits.end();
            segments.go_to(end.at);
            if complete {
                surplus += count(end.unused);
            }
            let short = JpegError::TooShort {
                offset: count(end.at),
                needed: self.needed,
                actual,
            };
            if !complete && !fill && actual < self.needed {
                return Err(short);
            }
            first += interval;
            if first >= self.mcus {
                break;
            }
            if !segments.restart(number)? {
                if !fill && actual < self.needed {
                    return Err(short);
                }
                break;
            }
        }
        Ok(Outcome {
            surplus: surplus + count(segments.skip_intervals(next_marker)),
            zeros_at_end: state.zeros_at_end,
            ..Outcome::default()
        })
    }

    /// Decodes the MCU `number` into `planes`: how many samples of the image it has, and why there
    /// are no more, if it is not complete.
    #[inline]
    fn mcu(
        &self,
        number: usize,
        bits: &mut Bits<'_>,
        state: &mut State,
        planes: &mut Planes<'_>,
    ) -> (u64, Option<Stop>) {
        let State {
            means,
            block,
            zeros_at_end,
        } = state;
        let mut samples = 0;
        let (line, column) = (number / self.mcus_per_line, number % self.mcus_per_line);
        for (part, mean) in self.parts.iter().zip(means) {
            let (width, height) = part.unit;
            for at in 0..width * height {
                let place = (column * width + at % width, line * height + at / width);
                match part.block(bits, mean, block) {
                    Ok(zeros) => *zeros_at_end |= zeros,
                    Err(stop) => return (samples, Some(stop)),
                }
                // One that only completes the MCU has none.
                let inside = planes.inside(part.component, place);
                if inside.0 > 0 && inside.1 > 0 {
                    planes.put(
                        part.component,
                        place,
                        inside,
                        &block.samples(self.precision),
                    );
                    samples += count(inside.0 * inside.1);
                }
            }
        }
        (samples, None)
    }
}

impl Part<'_> {
    /// Reads the next block and dequantizes it (T.81 §F.2.2). Returned is whether it ends with
    /// [`SIXTEEN_ZEROS`], where T.81 has [`END_OF_BLOCK`]. That is clear: the 64 coefficients are there.
    #[inline]
    fn block(
        &self,
        bits: &mut Bits<'_>,
        mean: &mut i32,
        block: &mut Coefficients,
    ) -> Result<bool, Stop> {
        let (next, length, category) = code(self.dc, bits)?;
        *mean = (*mean + extended(bits, next, length, category)?).clamp(-MOST_DC, MOST_DC);
        // At most 15 bits and 16, so no product overflows.
        block.start(*mean * i32::from(self.quantization[0]));

        let mut at = 1;
        while at < 64 {
            let (next, length, value) = code(self.ac, bits)?;
            let (zeros, category) = (value >> 4, value & 0xF);
            at += usize::from(zeros);
            if category == 0 {
                if value == END_OF_BLOCK {
                    skip(bits, length)?;
                    return Ok(false);
                }
                at += 1;
            }
            let Some((place, quantization)) = ZIGZAG.get(at).zip(self.quantization.get(at)) else {
                if category == 0 && at == ZIGZAG.len() {
                    skip(bits, length)?;
                    return Ok(true);
                }
                // Of a code that is cut, the end looks like 0.
                return Err(if bits.has(length.into()) {
                    Stop::NoCoefficient
                } else {
                    Stop::End
                });
            };
            if category == 0 {
                skip(bits, length)?;
                continue;
            }
            let coefficient = extended(bits, next, length, category)?;
            block.set(*place, coefficient * i32::from(*quantization));
            at += 1;
        }
        Ok(false)
    }
}

/// The next bits, the length of the code they start with, and its value, which is a usual one of
/// `lookup`. The code is not skipped.
#[inline]
fn code(lookup: &Lookup<'_>, bits: &mut Bits<'_>) -> Result<(u64, u8, u8), Stop> {
    let next = bits.peek();
    let (length, value) = lookup.find(next);
    if length != 0 {
        return Ok((next, length, value));
    }
    let (length, value) = search(lookup, bits, next)?;
    Ok((next, length, value))
}

#[cold]
fn search(lookup: &Lookup<'_>, bits: &Bits<'_>, next: u64) -> Result<(u8, u8), Stop> {
    let Some(code) = lookup.search(next) else {
        // The bits after the end are 0, so if there is a code that starts with those before it, one
        // was found.
        return Err(if bits.only_padding() {
            Stop::End
        } else {
            Stop::NoCode
        });
    };
    if !bits.has(code.length.into()) {
        return Err(Stop::End);
    }
    if !lookup.is_usual(code.value) {
        return Err(Stop::NoCoefficient);
    }
    Ok((code.length, code.value))
}

#[inline]
fn skip(bits: &mut Bits<'_>, length: u8) -> Result<(), Stop> {
    if bits.skip(length.into()) {
        Ok(())
    } else {
        Err(Stop::End)
    }
}

/// The number of `category`, at most 15, whose code of `length` bits is at the start of the `next`
/// bits, followed by as many extra bits as the category says, and goes past both: these are the bits
/// of the number where they start with 1, and those of the number minus 1 where they start with 0
/// (T.81 §F.2.2.1).
#[inline]
fn extended(bits: &mut Bits<'_>, next: u64, length: u8, category: u8) -> Result<i32, Stop> {
    let (length, category) = (u32::from(length), u32::from(category));
    if !bits.skip(length + category) {
        return Err(Stop::End);
    }
    let extra = next << length;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a number of at most 15 bits"
    )]
    let value = (extra >> 1 >> (63 - category)) as i32;
    // Without a branch, as either sign is as likely: 2^category - 1 less where the first bit is 0.
    let negative = i32::from(extra >> 63 == 0).wrapping_neg();
    Ok(value - (((1 << category) - 1) & negative))
}
