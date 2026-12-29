//! The forward discrete cosine transform of a block and its quantization (T.81 §A.3.3, §A.3.4), in
//! integers, so that a codestream is the same on every platform.
//!
//! It is the inverse transform the other way round, with the same factors ([`idct`](super::idct)):
//! with k(u) = √2 C(u) and n = 2x + 1, the formula of T.81 is
//!
//! ```text
//! S = 1/8 Σx k(u) cos(n u π / 16) Σy k(v) cos(m v π / 16) s
//! ```
//!
//! Nothing is rounded but the factors, to [`FRACTION`] bits after the point, and the quotient of the
//! coefficient and its element of the quantization table, once.

use crate::codecs::jpeg::idct::{FACTORS, FRACTION};

/// The bits after the point of both factors of a coefficient, and the division by 8.
const SCALE: u32 = 2 * FRACTION + 3;

/// The quantized coefficients of a block of `samples`, line after line, with half the range taken
/// away: line `v` after line `v` of the vertical frequencies, in each the horizontal ones.
///
/// Each of `samples` can be the sum of several, which stands for their mean: `covered` says of how
/// many. So the mean is exact, and not rounded before it is transformed. `table` has the elements of
/// the quantization table, none of them 0, in the order of the coefficients.
///
/// A coefficient is rounded to the nearest integer, and away from 0 where two are as near.
pub(super) fn quantized(samples: &[i32; 64], covered: u8, table: &[u8; 64]) -> [i32; 64] {
    // Over the samples of each line, for each horizontal frequency.
    let mut sums = [[0_i64; 8]; 8];
    for (sums, line) in sums.iter_mut().zip(samples.as_chunks::<8>().0) {
        *sums = transform(line.map(i64::from));
    }
    let mut coefficients = [0; 64];
    for column in 0..8 {
        let sums = transform(std::array::from_fn(|line| sums[line][column]));
        for (line, sum) in sums.into_iter().enumerate() {
            let place = line * 8 + column;
            // A sum is below 2^55: 4 samples of at most 2^7, and 8 factors in each direction that
            // add up to at most 2^23. The divisor is below 2^53.
            let divisor = (u64::from(table[place]) * u64::from(covered)) << SCALE;
            let half = divisor / 2;
            let magnitude = sum.unsigned_abs();
            // Most are 0, and a division is slow.
            if magnitude >= half {
                #[expect(clippy::cast_possible_truncation, reason = "at most 1024")]
                let quotient = ((magnitude + half) / divisor) as i32;
                coefficients[place] = if sum < 0 { -quotient } else { quotient };
            }
        }
    }
    coefficients
}

/// For each u from 0 to 7, the sum over x of k(u) cos((2x + 1) u π / 16) `samples[x]`, with
/// [`FRACTION`] more bits after the point.
///
/// The factors for 7 - x are those for x, but for the sign where u is odd. So the even u take the sum
/// of the two samples, and the odd ones the difference.
#[inline]
fn transform([s0, s1, s2, s3, s4, s5, s6, s7]: [i64; 8]) -> [i64; 8] {
    let [k1, k2, k3, _, k5, k6, k7] = FACTORS;
    let (a0, a1, a2, a3) = (s0 + s7, s1 + s6, s2 + s5, s3 + s4);
    let (d0, d1, d2, d3) = (s0 - s7, s1 - s6, s2 - s5, s3 - s4);
    let (outer, inner) = (a0 + a3, a1 + a2);
    let (far, near) = (a0 - a3, a1 - a2);
    [
        (outer + inner) << FRACTION,
        d0 * k1 + d1 * k3 + d2 * k5 + d3 * k7,
        far * k2 + near * k6,
        d0 * k3 - d1 * k7 - d2 * k1 - d3 * k5,
        (outer - inner) << FRACTION,
        d0 * k5 - d1 * k1 + d2 * k7 + d3 * k3,
        far * k6 - near * k2,
        d0 * k7 - d1 * k5 + d2 * k3 - d3 * k1,
    ]
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::quantized;

    /// The formula of T.81 §A.3.3 as it is printed, with floating-point numbers.
    fn direct(samples: &[f64; 64]) -> [f64; 64] {
        let factor = |frequency: usize| {
            if frequency == 0 { 0.5_f64.sqrt() } else { 1.0 }
        };
        let cos = |at: usize, frequency: usize| {
            let angle = u32::try_from((2 * at + 1) * frequency).unwrap();
            (f64::from(angle) * PI / 16.0).cos()
        };
        std::array::from_fn(|place| {
            let (v, u) = (place / 8, place % 8);
            let terms = samples.iter().enumerate();
            let terms = terms.map(|(at, sample)| sample * cos(at % 8, u) * cos(at / 8, v));
            terms.sum::<f64>() * factor(u) * factor(v) / 4.0
        })
    }

    /// Checks the coefficients of a block against the formula: each is the nearest integer to the
    /// quotient, but where the quotient is within 0.001 of the middle of two.
    fn check(samples: &[i32; 64], covered: u8, table: &[u8; 64]) -> [i32; 64] {
        let exact = direct(&samples.map(|sample| f64::from(sample) / f64::from(covered)));
        let ours = quantized(samples, covered, table);
        for ((ours, exact), element) in ours.iter().zip(exact).zip(table) {
            let away = (f64::from(*ours) - exact / f64::from(*element)).abs();
            assert!(away < 0.501, "{ours} for {exact} by {element}");
        }
        ours
    }

    fn random(low: i32, high: i32) -> impl FnMut() -> i32 {
        let mut state = 1_u32;
        move || {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            low + i32::try_from(state >> 16).unwrap() % (high - low + 1)
        }
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn the_coefficients_are_those_of_the_formula() {
        let mut element = random(1, 255);
        for (low, high) in [(-128, 127), (-3, 3), (100, 127)] {
            for covered in [1, 2, 4] {
                let times = i32::from(covered);
                let mut next = random(low * times, high * times);
                for _ in 0..if cfg!(miri) { 1 } else { 300 } {
                    let samples = std::array::from_fn(|_| next());
                    check(&samples, covered, &[1; 64]);
                    let table = std::array::from_fn(|_| u8::try_from(element()).unwrap());
                    check(&samples, covered, &table);
                }
            }
        }
    }

    /// For each coefficient the block that makes it largest, of either sign: none leaves what Baseline
    /// has codes for, 10 bits for an AC coefficient and 11 for the difference of two DC ones (T.81
    /// §F.1.2).
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_largest_coefficients_have_a_code() {
        // Under Miri a few places do: those with the largest coefficients (the DC term, the first
        // of each direction and the 4th of both) and the last. All 64, each with two transforms,
        // take the better part of an hour there.
        let places: &[usize] = if cfg!(miri) {
            &[0, 4, 32, 36, 1, 63]
        } else {
            &std::array::from_fn::<usize, 64, _>(|place| place)
        };
        for &place in places {
            let waves: [i32; 64] = std::array::from_fn(|at| {
                let mut one = [0.0; 64];
                one[at] = 1.0;
                if direct(&one)[place] > 0.0 { 127 } else { -128 }
            });
            for samples in [waves, waves.map(|sample| -1 - sample)] {
                for (covered, samples) in [(1, samples), (4, samples.map(|sample| sample * 4))] {
                    let ours = check(&samples, covered, &[1; 64])[place];
                    let most = if place == 0 { 1024 } else { 1023 };
                    assert!(ours.abs() <= most, "{place}: {ours}");
                }
            }
        }
        assert_eq!(quantized(&[-128; 64], 1, &[1; 64])[0], -1024);
        assert_eq!(quantized(&[127; 64], 1, &[1; 64])[0], 1016);
    }

    /// Half of an element, exactly: 8 times a mean of 1 by 16.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_middle_is_rounded_away_from_0() {
        for (sample, element, expected) in [
            (1, 16, 1),
            (-1, 16, -1),
            (1, 17, 0),
            (-1, 17, 0),
            (3, 16, 2),
        ] {
            let mut coefficients = [0; 64];
            coefficients[0] = expected;
            for covered in [1, 2, 4] {
                let samples = [sample * i32::from(covered); 64];
                assert_eq!(quantized(&samples, covered, &[element; 64]), coefficients);
            }
        }
        // A sum of one in two pixels that is odd is not rounded first: 0.5 · 8 by 4 is 1.
        assert_eq!(quantized(&[1; 64], 2, &[4; 64])[0], 1);
        assert_eq!(quantized(&[1; 64], 2, &[9; 64])[0], 0);
    }
}
