//! The inverse discrete cosine transform of a block (T.81 §A.3.3), in integers, so that the samples
//! are the same on every platform.
//!
//! T.81 gives, for the sample in column x and line y,
//!
//! ```text
//! s = 1/4 Σu Σv C(u) C(v) S cos((2x + 1) u π / 16) cos((2y + 1) v π / 16)
//! ```
//!
//! with C(0) = 1/√2 and else 1. With k(u) = √2 C(u) and n = 2x + 1, that is
//!
//! ```text
//! s = 1/8 Σu k(u) cos(n u π / 16) Σv k(v) cos(m v π / 16) S
//! ```
//!
//! and each factor k(u) cos(n u π / 16) is 1 for u = 0, and for others up to its sign one of the seven
//! numbers √2 cos(j π / 16), j from 1 to 7, of which that for j = 4 is 1 too. The others are rounded
//! to [`FRACTION`] bits after the point, and that is the only thing that is not exact: nothing is
//! rounded between the two sums, only the sample at the end, to the nearest integer and up where two
//! are as near. A block that has only a mean is exact.

/// The bits after the point of a [`FACTORS`].
pub(super) const FRACTION: u32 = 20;

/// √2 cos(j π / 16) for j from 1 to 7.
pub(super) const FACTORS: [i64; 7] = [
    1_454_417, 1_370_031, 1_232_995, 1_048_576, 823_861, 567_485, 289_301,
];

/// The largest magnitude of a coefficient that is told from a larger one. The coefficients of
/// samples of 12 bits are below 2^14, and with the error of any quantization below 2^16.
///
/// A sum over a block is then below 2^63 with both [`FACTORS`]: the magnitudes of the 8 factors for a
/// sample add up to less than 7.473, and 2^17 · 7.473² · 2^40 is less than 0.88 · 2^63.
pub(super) const MOST: i32 = 1 << 17;

/// The coefficients of a block, dequantized: line `v` after line `v` of the vertical frequencies, in
/// each the horizontal ones. None has a magnitude over [`MOST`].
#[derive(Debug, Clone)]
pub(super) struct Coefficients {
    values: [i32; 64],
    /// The columns, by bits, that can have one other than 0.
    columns: u8,
    /// Whether any but the first is there.
    more: bool,
}

impl Coefficients {
    pub(super) fn new() -> Self {
        Self {
            values: [0; 64],
            columns: 1,
            more: false,
        }
    }

    /// Those of a block with the mean `first`, that is 8 times the mean, and no other.
    pub(super) fn start(&mut self, first: i32) {
        if self.more {
            self.values = [0; 64];
            self.columns = 1;
            self.more = false;
        }
        self.values[0] = first.clamp(-MOST, MOST);
    }

    /// Sets that at `place`, below 64 and not 0.
    #[inline]
    pub(super) fn set(&mut self, place: u8, value: i32) {
        self.values[usize::from(place & 63)] = value.clamp(-MOST, MOST);
        self.columns |= 1 << (place & 7);
        self.more = true;
    }

    /// The samples, line by line, of 8 or 12 bits by `precision`: half the range added, and limited to
    /// the range (T.81 §A.3.1).
    pub(super) fn samples(&self, precision: u8) -> Samples {
        let top = (1_i64 << precision) - 1;
        // The half that rounds, and half the range.
        let rounding =
            |bits: u32| (1_i64 << (bits - 1)) + (1_i64 << (bits + u32::from(precision) - 1));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "from 0 to the largest sample"
        )]
        let sample = |sum: i64, bits: u32| (sum >> bits).clamp(0, top) as u16;
        if !self.more {
            return Samples::Same(sample(i64::from(self.values[0]) + rounding(3), 3));
        }

        // Over the vertical frequencies, for each column of coefficients.
        let mut sums = [[0_i64; 8]; 8];
        for column in (0..8).filter(|column| self.columns >> column & 1 == 1) {
            let values: [i64; 8] =
                std::array::from_fn(|line| i64::from(self.values[line * 8 + column]));
            let [first, rest @ ..] = values;
            if rest == [0; 7] {
                for line in &mut sums {
                    line[column] = first << FRACTION;
                }
                continue;
            }
            for (line, sum) in sums.iter_mut().zip(transform(values)) {
                line[column] = sum;
            }
        }

        let bits = 2 * FRACTION + 3;
        let rounding = rounding(bits);
        let mut samples = [0; 64];
        let low_only = self.columns & 0xF0 == 0;
        for (line, samples) in sums.iter().zip(samples.as_chunks_mut::<8>().0) {
            let sums = if low_only {
                let [a, b, c, d, ..] = *line;
                transform([a, b, c, d, 0, 0, 0, 0])
            } else {
                transform(*line)
            };
            for (to, sum) in samples.iter_mut().zip(sums) {
                *to = sample(sum + rounding, bits);
            }
        }
        Samples::Each(samples)
    }
}

/// The samples of a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Samples {
    /// All 64 are this one.
    Same(u16),
    /// Line by line.
    Each([u16; 64]),
}

/// For each n = 2x + 1 of x from 0 to 7, the sum over u of k(u) cos(n u π / 16) `values[u]`, with
/// [`FRACTION`] more bits after the point.
///
/// The factors for 7 - x are those for x, but for the sign where u is odd. So the sums over the even
/// and over the odd u are made for x from 0 to 3, and added and subtracted.
#[inline]
fn transform([s0, s1, s2, s3, s4, s5, s6, s7]: [i64; 8]) -> [i64; 8] {
    let [k1, k2, k3, _, k5, k6, k7] = FACTORS;
    let (sum, difference) = ((s0 + s4) << FRACTION, (s0 - s4) << FRACTION);
    let (outer, inner) = (s2 * k2 + s6 * k6, s2 * k6 - s6 * k2);
    let even = [
        sum + outer,
        difference + inner,
        difference - inner,
        sum - outer,
    ];
    let odd = [
        s1 * k1 + s3 * k3 + s5 * k5 + s7 * k7,
        s1 * k3 - s3 * k7 - s5 * k1 - s7 * k5,
        s1 * k5 - s3 * k1 + s5 * k7 + s7 * k3,
        s1 * k7 - s3 * k5 + s5 * k3 - s7 * k1,
    ];
    std::array::from_fn(|x| match x {
        0..4 => even[x] + odd[x],
        _ => even[7 - x] - odd[7 - x],
    })
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{PI, SQRT_2};

    use super::{Coefficients, FACTORS, FRACTION, MOST, Samples};

    /// C(u) of the formula.
    fn factor(frequency: usize) -> f64 {
        if frequency == 0 { 1.0 / SQRT_2 } else { 1.0 }
    }

    /// The formula of T.81 §A.3.3 with floating-point numbers, before the sample is rounded and
    /// limited.
    fn direct(coefficients: &[i32; 64]) -> [f64; 64] {
        let cos = |at: usize, frequency: usize| {
            // At most 15 · 7.
            let angle = u32::try_from((2 * at + 1) * frequency).unwrap();
            (f64::from(angle) * PI / 16.0).cos()
        };
        std::array::from_fn(|at| {
            let (y, x) = (at / 8, at % 8);
            let terms = coefficients.iter().enumerate().map(|(place, value)| {
                let (v, u) = (place / 8, place % 8);
                factor(u) * factor(v) * f64::from(*value) * cos(x, u) * cos(y, v)
            });
            terms.sum::<f64>() / 4.0
        })
    }

    /// The forward transform of T.81 §A.3.3, rounded.
    fn forward(samples: &[i32; 64]) -> [i32; 64] {
        std::array::from_fn(|place| {
            let (v, u) = (place / 8, place % 8);
            let terms = samples.iter().enumerate().map(|(at, sample)| {
                let (y, x) = (at / 8, at % 8);
                let angle = |at: usize, frequency: usize| {
                    f64::from(u32::try_from((2 * at + 1) * frequency).unwrap()) * PI / 16.0
                };
                f64::from(*sample) * angle(x, u).cos() * angle(y, v).cos()
            });
            #[expect(clippy::cast_possible_truncation, reason = "below 2^15")]
            let rounded = (terms.sum::<f64>() * factor(u) * factor(v) / 4.0).round() as i32;
            rounded
        })
    }

    fn samples(coefficients: &[i32; 64], precision: u8) -> [u16; 64] {
        let mut block = Coefficients::new();
        // As if a block with every coefficient came before.
        for place in 1..64 {
            block.set(place, 77);
        }
        block.start(coefficients[0]);
        for (place, value) in (0..64).zip(coefficients).skip(1) {
            if *value != 0 {
                block.set(place, *value);
            }
        }
        match block.samples(precision) {
            Samples::Same(sample) => [sample; 64],
            Samples::Each(samples) => samples,
        }
    }

    /// The sample that `value` of the formula is, rounded and limited.
    fn sample(value: f64, precision: u8) -> i64 {
        let half = 1_i64 << (precision - 1);
        #[expect(clippy::cast_possible_truncation, reason = "far below 2^63")]
        let rounded = (value + 0.5).floor() as i64;
        (rounded + half).clamp(0, 2 * half - 1)
    }

    /// A generator of numbers from `low` to `high`.
    fn random(low: i32, high: i32) -> impl FnMut() -> i32 {
        let mut state = 1_u32;
        move || {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let span = i64::from(high) - i64::from(low) + 1;
            i32::try_from(i64::from(low) + ((i64::from(state >> 1) * span) >> 31)).unwrap()
        }
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn the_factors_are_the_cosines() {
        for (j, factor) in (1..).zip(FACTORS) {
            let exact = SQRT_2 * (f64::from(j) * PI / 16.0).cos() * f64::from(1 << FRACTION);
            #[expect(clippy::cast_possible_truncation, reason = "below 2^21")]
            let rounded = exact.round() as i64;
            assert_eq!(rounded, factor, "{j}");
        }
        // The bound that `MOST` is chosen by.
        let sum = i128::from(FACTORS.iter().sum::<i64>() + (1 << FRACTION));
        let half_range = 1 << (2 * FRACTION + 3 + 12);
        assert!(i128::from(MOST) * sum * sum + half_range < i128::from(i64::MAX));
    }

    /// In the manner of IEEE 1180-1990: random blocks of samples in three ranges, and the negative of
    /// each, are transformed and rounded, and their inverse is compared with that of the formula.
    /// That standard permits a peak error of 1, for each place a mean square error of 0.06 and a mean
    /// error of 0.015, and over all places 0.02 and 0.0015. Here one
    /// sample in 1000 may be off, by 1: those for which the formula gives almost the middle between two
    /// integers, nearer than the factors tell. That is more likely for 12 bits, with their larger
    /// coefficients.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_samples_are_those_of_the_formula_rounded() {
        let blocks = if cfg!(miri) { 2 } else { 1_000 };
        for precision in [8, 12] {
            let half = 1 << (precision - 1);
            for (low, high) in [
                (-half, half - 1),
                (-half / 50, half / 50),
                (-half * 6 / 5, half * 6 / 5),
            ] {
                let mut next = random(low, high);
                let (mut errors, mut squares) = ([0_i64; 64], [0_i64; 64]);
                for _ in 0..blocks {
                    let block = std::array::from_fn(|_| next());
                    for block in [block, block.map(|sample| -sample)] {
                        let coefficients = forward(&block);
                        let exact = direct(&coefficients);
                        let ours = samples(&coefficients, precision);
                        for (at, (ours, exact)) in ours.iter().zip(exact).enumerate() {
                            let error = i64::from(*ours) - sample(exact, precision);
                            assert!(error.abs() <= 1, "{coefficients:?}");
                            let to_middle = (exact - exact.floor() - 0.5).abs();
                            assert!(error == 0 || to_middle < 0.002, "{exact}");
                            errors[at] += error;
                            squares[at] += error * error;
                        }
                    }
                }
                let wrong: i64 = squares.iter().sum();
                let all = 2 * 64 * blocks;
                assert!(wrong <= all / 1000, "{precision}: {wrong} of {all}");
                // Of 2 · `blocks` samples at each place, 0.015 are 30 of 2000.
                let most = 2 * blocks * 15 / 1000;
                assert!(squares.iter().all(|wrong| *wrong <= most));
                assert!(errors.iter().all(|error| error.abs() <= most));
            }
        }
    }

    /// Every coefficient alone, of either sign: the smallest, those of real blocks, and more.
    // Covers: REQ-CODEC-0006
    #[test]
    fn each_coefficient_is_the_wave_of_the_formula() {
        let values: &[i32] = if cfg!(miri) {
            &[1000]
        } else {
            &[1, 7, 100, 1000, 9999]
        };
        for place in 0..64 {
            for value in values.iter().flat_map(|value| [*value, -value]) {
                let mut coefficients = [0; 64];
                coefficients[place] = value;
                let exact = direct(&coefficients);
                let ours = samples(&coefficients, 12);
                for (ours, exact) in ours.iter().zip(exact) {
                    // Where the formula is between two, floating-point numbers do not say which.
                    let near = [exact - 1e-6, exact + 1e-6].map(|exact| sample(exact, 12));
                    let ours = i64::from(*ours);
                    assert!((near[0]..=near[1]).contains(&ours), "{place} {value}");
                }
            }
        }
    }

    /// A block with only a mean: 8 times the mean, and up from the middle.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_mean_alone_is_exact() {
        for (first, sample) in [
            (0, 128),
            (3, 128),
            (4, 129),
            (-4, 128),
            (-5, 127),
            (1016, 255),
            (1024, 255),
            (-1024, 0),
            (i32::MAX, 255),
            (i32::MIN, 0),
        ] {
            let mut coefficients = [0; 64];
            coefficients[0] = first;
            assert_eq!(samples(&coefficients, 8), [sample; 64], "{first}");
        }
        // The same by the general way: k(4) is 1, so that this one is exact too.
        let mut coefficients = [0; 64];
        (coefficients[0], coefficients[32]) = (8, 4);
        // 128 + (8 ± 4) / 8, the second 128.5, which is rounded up.
        let lines = [130, 129, 129, 130, 130, 129, 129, 130];
        let expected: Vec<u16> = lines.iter().flat_map(|sample| [*sample; 8]).collect();
        assert_eq!(samples(&coefficients, 8)[..], expected);
    }

    /// Whatever the coefficients, there is no overflow, and the sample is at the right end.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_largest_coefficients_do_not_overflow() {
        for (x, y) in [(0, 0), (3, 5), (7, 7)] {
            for sign in [1, -1] {
                let coefficients: [i32; 64] = std::array::from_fn(|place| {
                    let mut wave = [0; 64];
                    wave[place] = 1000;
                    let positive = direct(&wave)[y * 8 + x] > 0.0;
                    if positive == (sign == 1) {
                        i32::MAX
                    } else {
                        i32::MIN
                    }
                });
                let sample = samples(&coefficients, 12)[y * 8 + x];
                assert_eq!(sample, if sign == 1 { 4095 } else { 0 });
            }
        }
        let mut next = random(-MOST, MOST);
        for _ in 0..if cfg!(miri) { 2 } else { 500 } {
            let coefficients = std::array::from_fn(|_| next());
            let exact = direct(&coefficients);
            for (ours, exact) in samples(&coefficients, 12).iter().zip(exact) {
                assert!((i64::from(*ours) - sample(exact, 12)).abs() <= 1);
            }
        }
    }
}
