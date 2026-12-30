//! The parameters of the coding process: those a codestream can state, and what follows from them (T.87
//! §A.2.1, §C.2.4.1.1).

/// The JPEG-LS preset coding parameters as an LSE segment has them (T.87 Table C.1): 0 for one that has
/// its default value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Presets {
    pub(super) max: u16,
    pub(super) thresholds: [u16; 3],
    pub(super) reset: u16,
}

/// A preset coding parameter that has a value it cannot have in a scan: its place in the segment,
/// counted from 0, its name, and the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Refused {
    pub(super) place: usize,
    pub(super) name: &'static str,
    pub(super) value: u16,
}

/// What a scan is coded with. The names of T.87 are in capitals.
///
/// Every value fits 17 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Coding {
    /// The largest sample: MAXVAL, from 1 to 2^16 - 1.
    pub(super) max: i32,
    /// How far a decoded sample can be from what it was: NEAR, at most half of MAXVAL.
    pub(super) near: i32,
    /// The thresholds of the gradients, ascending: T1, T2 and T3.
    pub(super) thresholds: [i32; 3],
    /// After how many samples the counters of a context are halved: RESET.
    pub(super) reset: i32,
    /// How many errors of a prediction are told apart: RANGE.
    pub(super) range: i32,
    /// The bits of a mapped error: qbpp.
    pub(super) error_bits: u32,
    /// The most bits of a code: LIMIT, from 20 to 64.
    pub(super) limit: u32,
}

impl Coding {
    /// The parameters of a scan of samples of `precision` bits, from 2 to 16, with this value of NEAR,
    /// which [`most_near`] allows.
    ///
    /// The default thresholds are worked out for each scan, from the values of MAXVAL and NEAR that it
    /// has (T.87 §C.2.4.1.1).
    pub(super) fn new(presets: &Presets, precision: u8, near: u8) -> Result<Self, Refused> {
        let max = largest(presets, precision)?;
        let near = i32::from(near);
        let or_default = |value: u16, default: i32| match value {
            0 => default,
            value => value.into(),
        };

        let mut thresholds = [0; 3];
        let mut least = near + 1;
        let unclamped = default_thresholds(max, near);
        let names = ["the threshold T1", "the threshold T2", "the threshold T3"];
        for (nth, name) in names.into_iter().enumerate() {
            let default = unclamped[nth];
            // CLAMP of T.87 Figure C.3.
            let default = if default > max || default < least {
                least
            } else {
                default
            };
            let value = presets.thresholds[nth];
            let threshold = or_default(value, default);
            if !(least..=max).contains(&threshold) {
                let place = nth + 1;
                return Err(Refused { place, name, value });
            }
            thresholds[nth] = threshold;
            least = threshold;
        }
        let reset = or_default(presets.reset, 64);
        if !(3..=max.max(255)).contains(&reset) {
            return Err(Refused {
                place: 4,
                name: "the parameter RESET",
                value: presets.reset,
            });
        }

        let range = (max + 2 * near) / (2 * near + 1) + 1;
        let bits = bits(max + 1).max(2);
        Ok(Self {
            max,
            near,
            thresholds,
            reset,
            range,
            error_bits: self::bits(range),
            limit: 2 * (bits + bits.max(8)),
        })
    }

    /// What an error is multiplied by: 1 where nothing is lost.
    pub(super) fn step(&self) -> i32 {
        2 * self.near + 1
    }

    /// The number, from -4 to 4, of the region that a gradient is in (T.87 Code segment A.4).
    #[inline]
    pub(super) fn region(&self, gradient: i32) -> i32 {
        let size = gradient.abs();
        let [first, second, third] = self.thresholds;
        let region = i32::from(size > self.near)
            + i32::from(size >= first)
            + i32::from(size >= second)
            + i32::from(size >= third);
        if gradient < 0 { -region } else { region }
    }

    /// What every A starts with.
    pub(super) fn first_sum(&self) -> i32 {
        ((self.range + 32) / 64).max(2)
    }
}

/// MAXVAL for samples of `precision` bits.
fn largest(presets: &Presets, precision: u8) -> Result<i32, Refused> {
    let most = (1 << precision) - 1;
    match i32::from(presets.max) {
        0 => Ok(most),
        max if max <= most => Ok(max),
        _ => Err(Refused {
            place: 0,
            name: "the parameter MAXVAL",
            value: presets.max,
        }),
    }
}

/// The largest NEAR that samples of `precision` bits can have (T.87 §C.2.3).
pub(super) fn most_near(presets: &Presets, precision: u8) -> Result<u8, Refused> {
    let most = largest(presets, precision)? / 2;
    Ok(u8::try_from(most).unwrap_or(u8::MAX))
}

/// The default values of the thresholds, before they are clamped (T.87 Figures C.4 and C.5).
fn default_thresholds(max: i32, near: i32) -> [i32; 3] {
    // For MAXVAL 255.
    const BASIC: [i32; 3] = [3, 7, 21];
    let [first, second, third] = BASIC;
    if max >= 128 {
        let factor = (max.min(4095) + 128) / 256;
        [
            factor * (first - 2) + 2 + 3 * near,
            factor * (second - 3) + 3 + 5 * near,
            factor * (third - 4) + 4 + 7 * near,
        ]
    } else {
        let factor = 256 / (max + 1);
        [
            (first / factor + 3 * near).max(2),
            (second / factor + 5 * near).max(3),
            (third / factor + 7 * near).max(4),
        ]
    }
}

/// The logarithm of `number`, at least 1, to the base 2, rounded up.
fn bits(number: i32) -> u32 {
    i32::BITS - (number - 1).leading_zeros()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: REQ-CODEC-0007
    #[test]
    fn the_defaults_follow_maxval_and_near() {
        let presets = Presets::default();
        // By hand, of T.87 Figures C.4 and C.5: precision, NEAR, the thresholds, RANGE, qbpp, LIMIT.
        for (precision, near, thresholds, range, error_bits, limit) in [
            (8, 0, [3, 7, 21], 256, 8, 32),
            (8, 3, [12, 22, 42], 38, 6, 32),
            (12, 0, [18, 67, 276], 4096, 12, 48),
            (16, 0, [18, 67, 276], 65536, 16, 64),
            (7, 0, [2, 3, 10], 128, 7, 30),
            (2, 0, [2, 3, 3], 4, 2, 20),
            (2, 1, [3, 3, 3], 2, 1, 20),
        ] {
            let coding = Coding::new(&presets, precision, near).unwrap();
            assert_eq!(coding.thresholds, thresholds, "{precision} {near}");
            let rest = (coding.range, coding.error_bits, coding.limit, coding.reset);
            assert_eq!(rest, (range, error_bits, limit, 64));
        }
    }

    /// CLAMP takes the threshold before it as it is in the scan, so the three always ascend.
    // Covers: REQ-CODEC-0007
    #[test]
    fn a_default_is_not_below_a_threshold_that_is_stated() {
        let presets = Presets {
            thresholds: [100, 0, 0],
            ..Presets::default()
        };
        let coding = Coding::new(&presets, 8, 0).unwrap();
        assert_eq!(coding.thresholds, [100; 3]);
    }
}
