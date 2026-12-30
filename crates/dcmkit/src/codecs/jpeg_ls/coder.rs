//! Encoding the lines of a component without a loss (T.87 Annex A).

use crate::codecs::CodecError;
use crate::codecs::jpeg_ls::bit_writer::BitWriter;
use crate::codecs::jpeg_ls::contexts::{Interruption, REGULAR, Regular, RunIndex, Sign};
use crate::codecs::jpeg_ls::parameters::Coding;

/// What encodes the lines of a scan: the parameters, and what the lines before say.
#[derive(Debug)]
pub(super) struct Coder {
    coding: Coding,
    regular: [Regular; REGULAR],
    /// For a sample after which T.87 has `RItype` 0, and 1.
    interruptions: [Interruption; 2],
    /// The numbers of the contexts of a line, kept for its memory.
    contexts: Vec<i16>,
}

impl Coder {
    /// For samples whose range is a whole number of bits, with the parameter NEAR 0.
    pub(super) fn new(coding: Coding) -> Self {
        Self {
            coding,
            regular: [Regular::new(&coding); REGULAR],
            interruptions: [Interruption::new(&coding); 2],
            contexts: Vec::new(),
        }
    }

    /// Encodes a `line` of a component, whose run index is `run`.
    ///
    /// `above` is the line above, all 0 for the first one. Each has a sample more at both ends, which
    /// are for the predictions beyond the edges and which this sets as T.87 §A.2.1 says.
    pub(super) fn line(
        &mut self,
        bits: &mut BitWriter<'_>,
        run: &mut RunIndex,
        above: &mut [u16],
        line: &mut [u16],
    ) -> Result<(), CodecError> {
        let len = above.len().min(line.len());
        let (above, line) = (&mut above[..len], &mut line[..len]);
        // The samples are those from 1 to `end`, without it.
        let Some(end) = len.checked_sub(1).filter(|end| *end > 1) else {
            return Ok(());
        };
        above[end] = above[end - 1];
        line[0] = above[1];
        // No sample takes more: one that ends a run has the bits for the length of the run less.
        bits.reserve(end * self.coding.limit as usize)?;

        self.contexts.resize(end - 1, 0);
        contexts(&self.coding, above, line, &mut self.contexts);

        let mut at = 1;
        while at < end {
            let context = i32::from(self.contexts[at - 1]);
            if context == 0 {
                at = self.run(bits, run, above, line, at);
            } else {
                let around = [line[at - 1], above[at], above[at - 1]].map(i32::from);
                self.regular(bits, context, line[at].into(), around);
                at += 1;
            }
        }
        Ok(())
    }

    /// Encodes a `sample` in regular mode, of the context with the number `signed` or, with its sign the
    /// other way round, `-signed`: from -364 to 364. `around` are the samples a, b and c.
    #[inline]
    fn regular(&mut self, bits: &mut BitWriter<'_>, signed: i32, sample: i32, around: [i32; 3]) {
        let context = &mut self.regular[signed.unsigned_abs() as usize];
        let sign = Sign::of(signed);
        let prediction = context.predict(around, sign, self.coding.max);
        let error = reduced(sign.apply(sample - prediction), &self.coding);

        let golomb = context.golomb();
        // The errors 0, -1, 1, -2, and so on (T.87 Code segment A.11).
        let mut mapped = error << 1 ^ error >> 31;
        if golomb == 0 && context.mostly_negative() {
            mapped ^= 1;
        }
        let escape = self.coding.limit - self.coding.error_bits - 1;
        put_mapped(bits, mapped, golomb, escape, self.coding.error_bits);
        context.update(error, 1, self.coding.reset);
    }

    /// Encodes the run from the sample `at` on, and the sample that ends it unless it goes to the end of
    /// the line. Returns the sample after them.
    fn run(
        &mut self,
        bits: &mut BitWriter<'_>,
        run: &mut RunIndex,
        above: &[u16],
        line: &[u16],
        at: usize,
    ) -> usize {
        let end = line.len() - 1;
        let same = line[at - 1];
        let samples = &line[at..end];
        let len = run_len(samples, same);

        // T.87 Code segment A.15.
        let mut rest = len;
        while rest >= 1 << run.bits() {
            bits.put(1, 1);
            rest -= 1 << run.bits();
            run.up();
        }
        // Code segment A.16.
        if len == samples.len() {
            if rest > 0 {
                bits.put(1, 1);
            }
            return end;
        }
        // A 0 before the length, which is below 2^15.
        bits.put(u32::try_from(rest).unwrap_or_default(), 1 + run.bits());
        let at = at + len;
        self.interruption(bits, *run, line[at].into(), [same.into(), above[at].into()]);
        run.down();
        at + 1
    }

    /// Encodes the `sample` that ends a run, with `left` and `over`, the samples a and b (T.87 §A.7.2).
    fn interruption(
        &mut self,
        bits: &mut BitWriter<'_>,
        run: RunIndex,
        sample: i32,
        [left, over]: [i32; 2],
    ) {
        let alike = left == over;
        // The sample a is that of b if they are alike.
        let error = sample - over;
        let error = if left > over { -error } else { error };
        let error = reduced(error, &self.coding);

        let context = &mut self.interruptions[usize::from(alike)];
        let golomb = context.golomb(alike);
        // Code segments A.21 and A.22: the flag `map`, and the error mapped with it.
        let map = error != 0 && (error < 0) == context.odd_is_negative(golomb);
        let mapped = 2 * error.abs() - i32::from(alike) - i32::from(map);
        // T.87's `glimit` instead of LIMIT.
        let escape = self.coding.limit - run.bits() - 1 - self.coding.error_bits - 1;
        put_mapped(bits, mapped, golomb, escape, self.coding.error_bits);
        context.update(error, mapped, alike, self.coding.reset);
    }
}

/// The number of the context of each sample of a `line`, with its sign: 81 Q1 + 9 Q2 + Q3 of the regions
/// of its gradients (T.87 §A.3.3, §A.3.4), 0 for one that is in a run or starts one.
///
/// Without a loss the samples are known to an encoder before it codes them, so it does this for a whole
/// line in one loop without a branch, which the compiler makes several samples at a time of. A gradient of
/// 0 is a region of its own, as NEAR is 0; [`Coding::region`] is for any NEAR.
fn contexts(coding: &Coding, above: &[u16], line: &[u16], contexts: &mut [i16]) {
    let [first, second, third] = coding
        .thresholds
        .map(|threshold| u16::try_from(threshold).unwrap_or(u16::MAX));
    let region = |from: u16, to: u16| {
        let size = to.abs_diff(from);
        let region = i16::from(size > 0)
            + i16::from(size >= first)
            + i16::from(size >= second)
            + i16::from(size >= third);
        if to < from { -region } else { region }
    };
    let len = contexts.len();
    let (over, above_left, above_right) = (&above[1..=len], &above[..len], &above[2..len + 2]);
    let left = &line[..len];
    for at in 0..len {
        let (a, b, c, d) = (left[at], over[at], above_left[at], above_right[at]);
        contexts[at] = 81 * region(b, d) + 9 * region(c, b) + region(a, c);
    }
}

/// How many of the first `samples` are the `same`.
fn run_len(samples: &[u16], same: u16) -> usize {
    // A long run is compared so many samples at a time.
    const AT_ONCE: usize = 16;
    let (chunks, _) = samples.as_chunks::<AT_ONCE>();
    let is_run = |chunk: &&[u16; AT_ONCE]| {
        chunk
            .iter()
            .fold(0, |other, sample| other | (sample ^ same))
            == 0
    };
    let len = AT_ONCE * chunks.iter().take_while(is_run).count();
    len + samples[len..]
        .iter()
        .take_while(|sample| **sample == same)
        .count()
}

/// `error` modulo RANGE, which is a power of 2 here, from -RANGE / 2 to RANGE / 2 - 1 (T.87 §A.4.5): the
/// number of its lowest bits in two's complement.
#[inline]
fn reduced(error: i32, coding: &Coding) -> i32 {
    let above = i32::BITS - coding.error_bits;
    error << above >> above
}

/// Adds the code of the error that is `mapped` to a number that is not negative: the limited length
/// Golomb code with the variable `golomb`, at most 16, and `escape` zeros before a number of
/// `error_bits` (T.87 §A.5.3).
#[inline]
fn put_mapped(bits: &mut BitWriter<'_>, mapped: i32, golomb: u32, escape: u32, error_bits: u32) {
    let mapped = mapped.unsigned_abs();
    let zeros = mapped >> golomb;
    let len = zeros + 1 + golomb;
    let low = 1 << golomb | mapped & ((1 << golomb) - 1);
    if zeros < escape && len <= BitWriter::MOST {
        bits.put(low, len);
    } else if zeros < escape {
        bits.zeros(zeros);
        bits.put(low, 1 + golomb);
    } else {
        bits.zeros(escape);
        bits.put(1 << error_bits | (mapped - 1), 1 + error_bits);
    }
}

#[cfg(test)]
mod tests {
    use super::{contexts, run_len};
    use crate::codecs::jpeg_ls::parameters::{Coding, Presets};

    // Covers: REQ-CODEC-0007
    #[test]
    fn the_contexts_of_a_line_are_those_of_its_gradients() {
        for precision in [2, 8, 12, 16] {
            let coding = Coding::new(&Presets::default(), precision, 0).unwrap();
            // Numbers in any order, of all magnitudes, and pairs that are alike.
            let numbers = |from: u32| {
                (from..from + 302)
                    .map(|at| (at / 2).wrapping_mul(0x9E37_79B1) >> (at % 5))
                    .map(|number| u16::try_from(number & coding.max.unsigned_abs()).unwrap())
                    .collect::<Vec<_>>()
            };
            let (above, line) = (numbers(1), numbers(1000));
            let mut numbered = vec![0; 300];
            contexts(&coding, &above, &line, &mut numbered);
            for at in 1..=300 {
                let [a, b, c, d] =
                    [line[at - 1], above[at], above[at - 1], above[at + 1]].map(i32::from);
                let regions = [d - b, b - c, c - a].map(|gradient| coding.region(gradient));
                let expected = 81 * regions[0] + 9 * regions[1] + regions[2];
                assert_eq!(i32::from(numbered[at - 1]), expected, "{precision}, {at}");
            }
        }
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn a_run_is_as_long_as_its_samples_are_the_same() {
        for len in 0..70 {
            let mut samples = vec![7; len];
            assert_eq!(run_len(&samples, 7), len);
            samples.extend([8, 7, 7]);
            assert_eq!(run_len(&samples, 7), len);
        }
    }
}
