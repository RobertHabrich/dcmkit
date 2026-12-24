use core::fmt;
use core::str::FromStr;

/// A value multiplicity (PS3.5 §6.4; PS3.6 Table 6-1 "VM" column): how many values an element
/// may carry.
///
/// The standard writes it as `1`, `1-n`, `1-3`, `2-2n`, … — a minimum, and either a fixed maximum
/// or "unbounded in steps of *k*".
///
/// # Examples
/// ```
/// use dcmkit::dictionary::Vm;
///
/// let pairs = Vm::unbounded(2, 2); // "2-2n"
/// assert!(pairs.contains(4));
/// assert!(!pairs.contains(3));
/// assert_eq!(pairs.to_string(), "2-2n");
/// assert_eq!("2-2n".parse::<Vm>(), Ok(pairs));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Vm {
    min: u32,
    max: VmMax,
}

/// The upper end of a [`Vm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VmMax {
    /// At most this many values (`1`, `1-3`).
    Fixed(u32),
    /// No upper bound; the count must be a multiple of `step` (`1-n` → 1, `2-2n` → 2).
    Unbounded {
        /// The multiple the value count must satisfy.
        step: u32,
    },
}

impl Vm {
    /// Exactly `n` values (the standard's `n`).
    #[must_use]
    pub const fn fixed(n: u32) -> Self {
        Self {
            min: n,
            max: VmMax::Fixed(n),
        }
    }

    /// Between `min` and `max` values inclusive (`min-max`).
    #[must_use]
    pub const fn range(min: u32, max: u32) -> Self {
        Self {
            min,
            max: VmMax::Fixed(max),
        }
    }

    /// At least `min` values with no upper bound, in multiples of `step` (`min-n`, `min-{step}n`).
    #[must_use]
    pub const fn unbounded(min: u32, step: u32) -> Self {
        Self {
            min,
            max: VmMax::Unbounded { step },
        }
    }

    /// The minimum number of values.
    #[must_use]
    pub const fn min(self) -> u32 {
        self.min
    }

    /// The upper end.
    #[must_use]
    pub const fn max(self) -> VmMax {
        self.max
    }

    /// Returns `true` if the multiplicity is exactly one value.
    #[must_use]
    pub const fn is_single(self) -> bool {
        matches!(self.max, VmMax::Fixed(1)) && self.min == 1
    }

    /// Returns `true` if `count` values satisfy this multiplicity.
    #[must_use]
    pub fn contains(self, count: usize) -> bool {
        let Ok(count) = u32::try_from(count) else {
            return matches!(self.max, VmMax::Unbounded { .. });
        };
        if count < self.min {
            return false;
        }
        match self.max {
            VmMax::Fixed(max) => count <= max,
            VmMax::Unbounded { step } => step == 0 || count % step == 0,
        }
    }
}

impl fmt::Display for Vm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.max {
            VmMax::Fixed(max) if max == self.min => write!(f, "{}", self.min),
            VmMax::Fixed(max) => write!(f, "{}-{max}", self.min),
            VmMax::Unbounded { step: 1 } => write!(f, "{}-n", self.min),
            VmMax::Unbounded { step } => write!(f, "{}-{step}n", self.min),
        }
    }
}

/// The error of parsing a [`Vm`] from text that is none of the standard's forms.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseVmError;

impl fmt::Display for ParseVmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a value multiplicity such as 1, 1-3, 1-n or 2-2n")
    }
}

impl core::error::Error for ParseVmError {}

/// A positive decimal number of ASCII digits alone (no sign, no space), or `None`.
fn decimal(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|&n| n > 0)
}

impl FromStr for Vm {
    type Err = ParseVmError;

    /// Parses the text form of the standard (PS3.6 §6, the "VM" column), as [`Vm`]'s `Display`
    /// writes it: `n` (exactly n values), `min-max` with `max` ≥ `min`, `min-n` (no upper
    /// bound), or `min-kn` with `k` ≥ 1 (no upper bound, in multiples of k). The numbers are
    /// decimal digits alone; no sign or space is allowed. `min` is at least 1: no VM of the
    /// standard allows zero values (an empty value is the business of the attribute types,
    /// PS3.5 §7.4), so `0`, `0-3` and `0-n` are errors.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::Vm;
    ///
    /// assert_eq!("1".parse(), Ok(Vm::fixed(1)));
    /// assert_eq!("1-3".parse(), Ok(Vm::range(1, 3)));
    /// assert_eq!("1-n".parse(), Ok(Vm::unbounded(1, 1)));
    /// assert_eq!("3-3n".parse(), Ok(Vm::unbounded(3, 3)));
    /// assert!("3-1".parse::<Vm>().is_err());
    /// assert!("1-0n".parse::<Vm>().is_err());
    /// ```
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let Some((min, max)) = text.split_once('-') else {
            return decimal(text).map(Vm::fixed).ok_or(ParseVmError);
        };
        let min = decimal(min).ok_or(ParseVmError)?;
        if let Some(step) = max.strip_suffix('n') {
            let step = if step.is_empty() {
                1
            } else {
                decimal(step).ok_or(ParseVmError)?
            };
            return if step == 0 {
                Err(ParseVmError)
            } else {
                Ok(Vm::unbounded(min, step))
            };
        }
        match decimal(max) {
            Some(max) if max >= min => Ok(Vm::range(min, max)),
            _ => Err(ParseVmError),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Vm;

    #[test]
    fn contains_follows_the_standards_forms() {
        // Covers: REQ-DICT-0001
        assert!(Vm::fixed(1).contains(1));
        assert!(!Vm::fixed(1).contains(0));
        assert!(!Vm::fixed(1).contains(2));

        assert!(Vm::range(1, 3).contains(3));
        assert!(!Vm::range(1, 3).contains(4));

        assert!(Vm::unbounded(1, 1).contains(1));
        assert!(Vm::unbounded(1, 1).contains(1000));
        assert!(!Vm::unbounded(1, 1).contains(0));

        assert!(Vm::unbounded(3, 3).contains(6));
        assert!(!Vm::unbounded(3, 3).contains(4));
        assert!(!Vm::unbounded(3, 3).contains(0));
    }

    #[test]
    fn displays_like_the_standard() {
        assert_eq!(Vm::fixed(1).to_string(), "1");
        assert_eq!(Vm::range(1, 3).to_string(), "1-3");
        assert_eq!(Vm::unbounded(1, 1).to_string(), "1-n");
        assert_eq!(Vm::unbounded(2, 2).to_string(), "2-2n");
        assert!(Vm::fixed(1).is_single());
        assert!(!Vm::unbounded(1, 1).is_single());
    }

    #[test]
    fn parses_the_standards_forms() {
        // Covers: REQ-DICT-0005
        for (text, vm) in [
            ("1", Vm::fixed(1)),
            ("16", Vm::fixed(16)),
            ("1-2", Vm::range(1, 2)),
            ("2-2", Vm::fixed(2)),
            ("1-n", Vm::unbounded(1, 1)),
            ("5-n", Vm::unbounded(5, 1)),
            ("2-2n", Vm::unbounded(2, 2)),
            ("1-2n", Vm::unbounded(1, 2)),
        ] {
            assert_eq!(text.parse::<Vm>(), Ok(vm), "{text}");
        }
        for text in [
            "",
            "-",
            "n",
            "1-",
            "-1",
            "1-n-2",
            "1-2-3",
            "3-1",
            "1-0n",
            "1-xn",
            "+1",
            "1 ",
            " 1",
            "1 - 3",
            "1-+3",
            "1-nn",
            "0x1",
            "4294967296",
            "1-N",
            "0",
            "00",
            "0-3",
            "0-n",
            "0-2n",
        ] {
            assert!(text.parse::<Vm>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn every_vm_of_the_dictionary_reads_back_from_its_text() {
        // Covers: REQ-DICT-0005
        for entry in crate::dictionary::entries()
            .iter()
            .chain(crate::dictionary::repeating_entries())
        {
            if let Some(vm) = entry.vm {
                assert_eq!(vm.to_string().parse::<Vm>(), Ok(vm), "{}", entry.keyword);
            }
        }
    }

    proptest::proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 8))]

        #[test]
        fn text_round_trips(min in 1u32..1000, span in 0u32..1000, step in 1u32..10, unbounded: bool) {
            // Covers: REQ-DICT-0005
            let vm = if unbounded { Vm::unbounded(min, step) } else { Vm::range(min, min + span) };
            proptest::prop_assert_eq!(vm.to_string().parse::<Vm>(), Ok(vm));
        }

        #[test]
        fn any_text_parses_or_fails_without_panicking(text in "\\PC{0,12}|[0-9n-]{0,8}") {
            // Covers: REQ-DICT-0005
            if let Ok(vm) = text.parse::<Vm>() {
                proptest::prop_assert_eq!(vm.to_string().parse::<Vm>(), Ok(vm));
            }
        }
    }
}
