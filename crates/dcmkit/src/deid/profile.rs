use crate::deid::{Options, ProfileOption};

/// A de-identification profile: the Basic Application Level Confidentiality Profile with a set
/// of its options (PS3.15 §E.2, §E.3), checked to be a set that can be applied together.
///
/// [`Profile::BASIC`] is the Basic Profile alone; [`Profile::new`] adds options, and refuses the
/// two that PS3.15 §E.3.6 makes mutually exclusive.
///
/// # Examples
/// ```
/// use dcmkit::deid::{Options, Profile, ProfileError, ProfileOption};
///
/// let profile = Profile::new(
///     Options::NONE
///         .with(ProfileOption::RetainUids)
///         .with(ProfileOption::RetainLongitudinalModifiedDates),
/// )?;
/// assert!(profile.options().contains(ProfileOption::RetainUids));
/// assert_eq!(Profile::BASIC.options(), Options::NONE);
///
/// let both = Options::NONE
///     .with(ProfileOption::RetainLongitudinalFullDates)
///     .with(ProfileOption::RetainLongitudinalModifiedDates);
/// assert!(matches!(Profile::new(both), Err(ProfileError::ConflictingOptions(..))));
/// # Ok::<(), ProfileError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Profile {
    options: Options,
}

impl Profile {
    /// The Basic Application Level Confidentiality Profile alone, without options (PS3.15 §E.2).
    pub const BASIC: Profile = Profile {
        options: Options::NONE,
    };

    /// The Basic Profile with `options`.
    ///
    /// # Errors
    /// [`ProfileError::ConflictingOptions`] if `options` holds both Retain Longitudinal Temporal
    /// Information options, With Full Dates and With Modified Dates, which PS3.15 §E.3.6 makes
    /// mutually exclusive.
    pub const fn new(options: Options) -> Result<Profile, ProfileError> {
        let full = ProfileOption::RetainLongitudinalFullDates;
        let modified = ProfileOption::RetainLongitudinalModifiedDates;
        if options.contains(full) && options.contains(modified) {
            return Err(ProfileError::ConflictingOptions(full, modified));
        }
        Ok(Profile { options })
    }

    /// The options selected besides the Basic Profile.
    #[must_use]
    pub const fn options(&self) -> Options {
        self.options
    }
}

/// Why [`Profile::new`] refused a set of options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ProfileError {
    /// The two options are mutually exclusive: the Retain Longitudinal Temporal Information
    /// options With Full Dates and With Modified Dates (PS3.15 §E.3.6), in column order.
    #[error("the {0} and the {1} are mutually exclusive (PS3.15 E.3.6)")]
    ConflictingOptions(ProfileOption, ProfileOption),
}

#[cfg(test)]
mod tests {
    use super::{Profile, ProfileError};
    use crate::deid::{Options, ProfileOption};

    // Covers: REQ-DEID-0002
    #[test]
    fn rejects_full_dates_with_modified_dates() {
        let full = ProfileOption::RetainLongitudinalFullDates;
        let modified = ProfileOption::RetainLongitudinalModifiedDates;
        assert_eq!(
            Profile::new(Options::NONE.with(full).with(modified)),
            Err(ProfileError::ConflictingOptions(full, modified))
        );
        assert_eq!(
            Profile::new(Options::ALL),
            Err(ProfileError::ConflictingOptions(full, modified))
        );
        for options in [Options::ALL.without(full), Options::ALL.without(modified)] {
            assert_eq!(Profile::new(options).map(|p| p.options()), Ok(options));
        }
        assert_eq!(Profile::new(Options::NONE), Ok(Profile::BASIC));
        assert_eq!(
            Profile::new(Options::ALL).unwrap_err().to_string(),
            "the Retain Longitudinal Temporal Information With Full Dates Option and the Retain \
             Longitudinal Temporal Information With Modified Dates Option are mutually exclusive \
             (PS3.15 E.3.6)"
        );
    }
}
