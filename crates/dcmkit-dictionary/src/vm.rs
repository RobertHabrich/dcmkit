use core::fmt;

/// A value multiplicity (PS3.5 §6.4; PS3.6 Table 6-1 "VM" column): how many values an element
/// may carry.
///
/// The standard writes it as `1`, `1-n`, `1-3`, `2-2n`, … — a minimum, and either a fixed maximum
/// or "unbounded in steps of *k*".
///
/// # Examples
/// ```
/// use dcmkit_dictionary::Vm;
///
/// let pairs = Vm::unbounded(2, 2); // "2-2n"
/// assert!(pairs.contains(4));
/// assert!(!pairs.contains(3));
/// assert_eq!(pairs.to_string(), "2-2n");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Vm {
    min: u32,
    max: VmMax,
}

/// The upper end of a [`Vm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
}
