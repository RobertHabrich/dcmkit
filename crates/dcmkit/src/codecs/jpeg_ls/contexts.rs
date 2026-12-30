//! The contexts of a scan: what the samples coded so far say of how the next one is to be coded (T.87
//! §A.2.1, §A.5, §A.6, §A.7.2).

use crate::codecs::jpeg_ls::parameters::Coding;

/// The contexts of regular mode: T.87 has 365, one for each vector of quantized gradients without its
/// sign.
pub(super) const REGULAR: usize = 365;

/// The logarithm of the length of a run that a bit stands for: the table J, by `RUNindex` (T.87
/// §A.2.1).
const RUNS: [u8; 32] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 9, 10, 11, 12, 13,
    14, 15,
];

/// The most samples that a bit can stand for: those of a run, by the last entry of [`RUNS`].
pub(super) const MOST_IN_BIT: u32 = 1 << 15;

/// A context of regular mode. The names of T.87 are in capitals.
///
/// No sum overflows: an error is at most 2^15, and RESET at most 2^16 - 1, so A is below 2^31.
#[derive(Debug, Clone, Copy)]
pub(super) struct Regular {
    /// The sum of the magnitudes of the errors: A.
    sum: i32,
    /// The sum of the errors: B.
    bias: i32,
    /// What the prediction is corrected by: C.
    correction: i32,
    /// The samples there were: N.
    number: i32,
}

/// A context of the samples that end a run.
#[derive(Debug, Clone, Copy)]
pub(super) struct Interruption {
    /// A, for which the sums of [`Regular`] hold.
    sum: i32,
    /// N.
    number: i32,
    /// The errors below 0: Nn.
    negative: i32,
}

/// The smallest number that is a power of 2 times `number`, at least 1, and not below `sum`: which one
/// it is (T.87 Code segment A.10).
#[inline]
fn golomb(number: i32, sum: i32) -> u32 {
    let close = number.leading_zeros().saturating_sub(sum.leading_zeros());
    close + u32::from(number << close < sum)
}

/// The index `RUNindex` into [`RUNS`], one for each component that is coded by itself.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RunIndex(usize);

impl RunIndex {
    pub(super) fn bits(self) -> u32 {
        RUNS[self.0].into()
    }

    pub(super) fn up(&mut self) {
        self.0 = (self.0 + 1).min(RUNS.len() - 1);
    }

    pub(super) fn down(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }
}

/// The sign of a context: SIGN, by which the number of its quantized gradients and the error of its
/// prediction are the other way round (T.87 §A.3.4).
#[derive(Debug, Clone, Copy)]
pub(super) struct Sign(i32);

impl Sign {
    /// That of a number of the quantized gradients. 0 is not below 0.
    #[inline]
    pub(super) fn of(signed: i32) -> Self {
        // Either 0 or -1, with which a number is negated without a branch.
        Self(signed >> 31)
    }

    /// `number`, negated if the sign is -1.
    #[inline]
    pub(super) fn apply(self, number: i32) -> i32 {
        (number ^ self.0) - self.0
    }
}

impl Regular {
    pub(super) fn new(coding: &Coding) -> Self {
        Self {
            sum: coding.first_sum(),
            bias: 0,
            correction: 0,
            number: 1,
        }
    }

    /// The prediction of a sample whose neighbours a, b and c are these, at most `max`, that is MAXVAL
    /// (T.87 §A.4.1, §A.4.2).
    #[inline]
    pub(super) fn predict(&self, [left, over, above_left]: [i32; 3], sign: Sign, max: i32) -> i32 {
        // Of a, b and a + b - c, the one in the middle (Code segment A.5).
        let (least, most) = (left.min(over), left.max(over));
        let prediction = (left + over - above_left).clamp(least, most);
        (prediction + sign.apply(self.correction)).clamp(0, max)
    }

    /// The Golomb coding variable k (T.87 §A.5.1).
    #[inline]
    pub(super) fn golomb(&self) -> u32 {
        golomb(self.number, self.sum)
    }

    /// Whether the errors are mapped the other way round where k is 0 and nothing is lost (T.87
    /// §A.5.2).
    #[inline]
    pub(super) fn mostly_negative(&self) -> bool {
        2 * self.bias <= -self.number
    }

    /// Takes the `error` of a sample into account, of a magnitude of at most 2^15, which stands for
    /// `step` times as much (T.87 §A.6).
    #[inline]
    pub(super) fn update(&mut self, error: i32, step: i32, reset: i32) {
        self.bias += error * step;
        self.sum += error.abs();
        if self.number == reset {
            self.sum >>= 1;
            // Rounded down, as the formula of T.87 for a negative one comes to.
            self.bias >>= 1;
            self.number >>= 1;
        }
        self.number += 1;
        // Code segment A.13, without a branch: which way it goes is hard to foretell.
        let change = i32::from(self.bias > 0) - i32::from(self.bias <= -self.number);
        self.correction = (self.correction + change).clamp(-128, 127);
        // Without a change it is in these bounds already.
        self.bias = (self.bias - change * self.number).clamp(1 - self.number, 0);
    }
}

impl Interruption {
    pub(super) fn new(coding: &Coding) -> Self {
        Self {
            sum: coding.first_sum(),
            number: 1,
            negative: 0,
        }
    }

    /// The Golomb coding variable k, for a sample next to which there are two that are alike or not:
    /// `RItype`, 1 or 0 (T.87 §A.7.2, steps 4 and 5).
    #[inline]
    pub(super) fn golomb(&self, alike: bool) -> u32 {
        let more = if alike { self.number >> 1 } else { 0 };
        golomb(self.number, self.sum + more)
    }

    /// Whether an odd mapped error, one of which T.87 calls the flag `map`, is one below 0 (T.87 Code
    /// segment A.21).
    #[inline]
    pub(super) fn odd_is_negative(&self, golomb: u32) -> bool {
        golomb != 0 || 2 * self.negative >= self.number
    }

    /// Takes a sample into account whose `error` was `mapped` to a number (T.87 Code segment A.23).
    #[inline]
    pub(super) fn update(&mut self, error: i32, mapped: i32, alike: bool, reset: i32) {
        self.negative += i32::from(error < 0);
        self.sum += (mapped + 1 - i32::from(alike)) >> 1;
        if self.number == reset {
            self.sum >>= 1;
            self.number >>= 1;
            self.negative >>= 1;
        }
        self.number += 1;
    }
}
