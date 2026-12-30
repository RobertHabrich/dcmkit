//! Decoding the lines of a scan (T.87 Annex F, with the procedures of Annex A and, for several
//! components, Annex B).

use crate::codecs::jpeg_ls::bits::Bits;
use crate::codecs::jpeg_ls::contexts::{Interruption, REGULAR, Regular};
use crate::codecs::jpeg_ls::parameters::Coding;

/// The logarithm of the length of a run that a bit stands for: the table J, by `RUNindex` (T.87
/// §A.2.1).
const RUNS: [u8; 32] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 9, 10, 11, 12, 13,
    14, 15,
];

/// The most samples that a bit can stand for: those of a run, by the last entry of [`RUNS`].
pub(super) const MOST_IN_BIT: u32 = 1 << 15;

/// Why there is no sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    /// The data ends.
    End,
    /// The bits are no code, or the code is for an error that no sample can have.
    NoCode,
    /// A run is longer than what is left of the line.
    Run,
}

/// The first `len` of the `next` bits as a number, for a `len` of at most 32.
#[inline]
fn number(next: u64, len: u32) -> u32 {
    (next >> 32 >> (32 - len)) as u32
}

/// A line that is not complete: the samples it has, and why there are no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Incomplete {
    pub(super) samples: usize,
    pub(super) stop: Stop,
}

/// What decodes the lines of a scan or a restart interval: the parameters, and what the lines before
/// say.
#[derive(Debug, Clone)]
pub(super) struct Lines {
    coding: Coding,
    regular: [Regular; REGULAR],
    /// For a sample after which T.87 has `RItype` 0, and 1.
    interruptions: [Interruption; 2],
}

/// The index `RUNindex` into [`RUNS`], one for each component that is coded by itself.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RunIndex(usize);

impl RunIndex {
    fn bits(self) -> u32 {
        RUNS[self.0].into()
    }

    fn up(&mut self) {
        self.0 = (self.0 + 1).min(RUNS.len() - 1);
    }

    fn down(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }
}

impl Lines {
    pub(super) fn new(coding: Coding) -> Self {
        Self {
            coding,
            regular: [Regular::new(&coding); REGULAR],
            interruptions: [Interruption::new(&coding); 2],
        }
    }

    /// Decodes a line of `components` samples a pixel, from 1 to 4, coded together, where more than
    /// one are sample-interleaved (T.87 §B.3).
    ///
    /// `above` is the line above, all 0 for the first one, and `line` is where this one goes. Each has
    /// the samples of a pixel more at both ends, which are for the predictions beyond the edges and
    /// which this sets as T.87 §A.2.1 says.
    pub(super) fn decode(
        &mut self,
        bits: &mut Bits<'_>,
        run: &mut RunIndex,
        components: usize,
        above: &mut [u16],
        line: &mut [u16],
    ) -> Result<(), Incomplete> {
        match components {
            1 => self.decode_of::<1>(bits, run, above, line),
            2 => self.decode_of::<2>(bits, run, above, line),
            3 => self.decode_of::<3>(bits, run, above, line),
            _ => self.decode_of::<4>(bits, run, above, line),
        }
    }

    fn decode_of<const N: usize>(
        &mut self,
        bits: &mut Bits<'_>,
        run: &mut RunIndex,
        above: &mut [u16],
        line: &mut [u16],
    ) -> Result<(), Incomplete> {
        let above = above.as_chunks_mut::<N>().0;
        let line = line.as_chunks_mut::<N>().0;
        if self.coding.near == 0 {
            self.line::<N, true>(bits, run, above, line)
        } else {
            self.line::<N, false>(bits, run, above, line)
        }
    }

    fn line<const N: usize, const LOSSLESS: bool>(
        &mut self,
        bits: &mut Bits<'_>,
        run: &mut RunIndex,
        above: &mut [[u16; N]],
        line: &mut [[u16; N]],
    ) -> Result<(), Incomplete> {
        let len = above.len().min(line.len());
        let (above, line) = (&mut above[..len], &mut line[..len]);
        // The pixels are those from 1 to `end`, without it.
        let Some(end) = len.checked_sub(1).filter(|end| *end > 1) else {
            return Ok(());
        };
        above[end] = above[end - 1];
        line[0] = above[1];

        let mut at = 1;
        while at < end {
            // The pixels around the next one: a, b, c and d of T.87 Figure 3.
            let mut left = line[at - 1];
            let mut above_left = above[at - 1];
            let mut over = above[at];
            // The gradients that the next pixel shares with this one.
            let mut second: [i32; N] = std::array::from_fn(|n| {
                self.quantize(i32::from(over[n]) - i32::from(above_left[n]))
            });
            loop {
                let above_right = above[at + 1];
                let mut contexts = [0; N];
                let mut first = [0; N];
                for n in 0..N {
                    first[n] = self.quantize(i32::from(above_right[n]) - i32::from(over[n]));
                    let third = self.quantize(i32::from(above_left[n]) - i32::from(left[n]));
                    contexts[n] = 81 * first[n] + 9 * second[n] + third;
                }
                if contexts == [0; N] {
                    break;
                }
                let pixel = &mut line[at];
                for n in 0..N {
                    let around = [left[n], over[n], above_left[n]].map(i32::from);
                    match self.regular::<LOSSLESS>(bits, contexts[n], around) {
                        Ok(sample) => pixel[n] = sample,
                        Err(stop) => {
                            let samples = (at - 1) * N + n;
                            return Err(Incomplete { samples, stop });
                        }
                    }
                }
                at += 1;
                if at == end {
                    return Ok(());
                }
                (left, above_left, over, second) = (*pixel, over, above_right, first);
            }
            at = self.run(bits, run, above, line, at)?;
        }
        Ok(())
    }

    /// The number, from -4 to 4, of the region that a gradient is in (T.87 Code segment A.4).
    #[inline]
    fn quantize(&self, gradient: i32) -> i32 {
        let size = gradient.abs();
        let [first, second, third] = self.coding.thresholds;
        let region = i32::from(size > self.coding.near)
            + i32::from(size >= first)
            + i32::from(size >= second)
            + i32::from(size >= third);
        if gradient < 0 { -region } else { region }
    }

    /// The next sample in regular mode, of the context with the number `signed` or, with its sign the
    /// other way round, `-signed`: from -364 to 364. `around` are the reconstructed samples a, b and c.
    #[inline]
    fn regular<const LOSSLESS: bool>(
        &mut self,
        bits: &mut Bits<'_>,
        signed: i32,
        [left, over, above_left]: [i32; 3],
    ) -> Result<u16, Stop> {
        let coding = &self.coding;
        let context = &mut self.regular[signed.unsigned_abs() as usize];
        // Either 0 or -1, with which a number is negated without a branch.
        let sign = signed >> 31;
        let negated = |number: i32| (number ^ sign) - sign;

        // Of a, b and a + b - c, the one in the middle (T.87 Code segment A.5).
        let (least, most) = (left.min(over), left.max(over));
        let prediction = (left + over - above_left).clamp(least, most);
        let prediction = (prediction + negated(context.correction)).clamp(0, coding.max);

        let golomb = context.golomb();
        let escape = coding.limit - coding.error_bits - 1;
        let mapped = mapped_error(bits, golomb, escape, coding)?;
        // The errors 0, -1, 1, -2, and so on.
        let mut error = (mapped >> 1) ^ -(mapped & 1);
        if LOSSLESS && golomb == 0 && context.mostly_negative() {
            error = !error;
        }
        let step = if LOSSLESS { 1 } else { coding.step() };
        context.update(error, step, coding.reset);
        Ok(reconstructed(prediction + negated(error) * step, coding))
    }

    /// Decodes a run from the pixel `at` on, and the one that ends it unless it goes to the end of the
    /// line. Returns the pixel after them.
    fn run<const N: usize>(
        &mut self,
        bits: &mut Bits<'_>,
        run: &mut RunIndex,
        above: &[[u16; N]],
        line: &mut [[u16; N]],
        mut at: usize,
    ) -> Result<usize, Incomplete> {
        let end = line.len() - 1;
        let same = line[at - 1];
        let stopped = |at: usize, stop: Stop| Incomplete {
            samples: (at - 1) * N,
            stop,
        };
        loop {
            let (next, left) = bits.peek();
            // The bit after which it goes on and, after the one that stops it, the length of the rest.
            if next >> 63 != 0 {
                bits.skip(1);
                let len = 1 << run.bits();
                let rest = &mut line[at..end];
                if rest.len() < len {
                    rest.fill(same);
                    return Ok(end);
                }
                rest[..len].fill(same);
                run.up();
                at += len;
                if at == end {
                    return Ok(end);
                }
                continue;
            }
            let len = 1 + run.bits();
            if left < len {
                return Err(stopped(at, Stop::End));
            }
            // At most 15 bits, after a 0.
            let rest = number(next, len) as usize;
            if rest >= end - at {
                return Err(stopped(at, Stop::Run));
            }
            bits.skip(len);
            line[at..at + rest].fill(same);
            at += rest;
            break;
        }

        for n in 0..N {
            let (left, over) = (same[n].into(), above[at][n].into());
            match self.interruption::<N>(bits, *run, left, over) {
                Ok(sample) => line[at][n] = sample,
                Err(stop) => {
                    return Err(Incomplete {
                        samples: (at - 1) * N + n,
                        stop,
                    });
                }
            }
        }
        run.down();
        Ok(at + 1)
    }

    /// The sample that ends a run, with `left` and `over`, the reconstructed samples a and b (T.87
    /// §A.7.2). Of several interleaved components, nothing says which one ended it (T.87 §B.3.1).
    fn interruption<const N: usize>(
        &mut self,
        bits: &mut Bits<'_>,
        run: RunIndex,
        left: i32,
        over: i32,
    ) -> Result<u16, Stop> {
        let coding = &self.coding;
        let alike = N == 1 && (left - over).abs() <= coding.near;
        let context = &mut self.interruptions[usize::from(alike)];
        let golomb = context.golomb(alike);
        // T.87's `glimit` instead of LIMIT.
        let escape = coding.limit - run.bits() - 1 - coding.error_bits - 1;
        let mapped = mapped_error(bits, golomb, escape, coding)?;

        // Twice the size of the error, less the flag `map`.
        let doubled = mapped + i32::from(alike);
        let odd = doubled & 1 == 1;
        let size = (doubled + 1) >> 1;
        let error = if odd == context.odd_is_negative(golomb) {
            -size
        } else {
            size
        };
        context.update(error, mapped, alike, coding.reset);
        let error = error * coding.step();
        let sample = if alike {
            left + error
        } else if left > over {
            over - error
        } else {
            over + error
        };
        Ok(reconstructed(sample, coding))
    }
}

/// The next error, mapped to a number that is not negative: a code of the limited length Golomb code
/// with the variable `golomb`, at most 16, and `escape` zeros before a number that is written out (T.87
/// §A.5.3).
#[inline]
fn mapped_error(
    bits: &mut Bits<'_>,
    golomb: u32,
    escape: u32,
    coding: &Coding,
) -> Result<i32, Stop> {
    let (next, left) = bits.peek();
    let zeros = next.leading_zeros();
    let len = zeros + 1 + golomb;
    if zeros < escape && len <= left {
        let low = number(next << zeros << 1, golomb);
        let mapped = checked(zeros << golomb | low, coding)?;
        bits.skip(len);
        return Ok(mapped);
    }
    long_mapped_error(bits, golomb, escape, coding)
}

/// [`mapped_error`] of a code that is longer than what was looked at, or none. Where it is none, `bits`
/// stays where it is.
#[cold]
fn long_mapped_error(
    bits: &mut Bits<'_>,
    golomb: u32,
    escape: u32,
    coding: &Coding,
) -> Result<i32, Stop> {
    let start = bits.clone();
    // No code has more zeros than that: at most 56.
    let (next, left) = bits.peek_long();
    let zeros = next.leading_zeros();
    if zeros > escape {
        return Err(if left <= escape {
            Stop::End
        } else {
            Stop::NoCode
        });
    }
    bits.skip(zeros + 1);
    let len = if zeros < escape {
        golomb
    } else {
        coding.error_bits
    };
    let (next, left) = bits.peek();
    let result = if left < len {
        Err(Stop::End)
    } else {
        let low = number(next, len);
        let mapped = if zeros < escape {
            zeros << golomb | low
        } else {
            low + 1
        };
        checked(mapped, coding)
    };
    match result {
        Ok(_) => bits.skip(len),
        Err(_) => *bits = start,
    }
    result
}

/// The `mapped` error if a sample can have it. The errors that are told apart are RANGE, and the last
/// of them can be mapped to RANGE itself (T.87 §A.4.5, §A.5.2). The check is loose there on purpose:
/// whether RANGE can come up depends on RANGE and the mapping of the context, and where it cannot, it
/// is taken all the same, for a sample that is still in range.
#[inline]
fn checked(mapped: u32, coding: &Coding) -> Result<i32, Stop> {
    match i32::try_from(mapped) {
        Ok(mapped) if mapped <= coding.range => Ok(mapped),
        _ => Err(Stop::NoCode),
    }
}

/// The sample with this value modulo RANGE times the step, in the range of the samples (T.87 §F.1, step
/// 14).
#[inline]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "from 0 to MAXVAL, which fits 16 bits"
)]
fn reconstructed(value: i32, coding: &Coding) -> u16 {
    let all = coding.range * coding.step();
    let value = if value < -coding.near {
        value + all
    } else if value > coding.max + coding.near {
        value - all
    } else {
        value
    };
    value.clamp(0, coding.max) as u16
}
