use crate::deid::{Options, ProfileOption};

/// A de-identification profile: the Basic Application Level Confidentiality Profile with a set
/// of its options (PS3.15 §E.2, §E.3), checked to be a set that can be applied together.
///
/// [`Profile::BASIC`] is the Basic Profile alone; [`Profile::new`] adds options, and refuses the
/// two that PS3.15 §E.3.6 makes mutually exclusive.
///
/// By default a [`Deidentifier`](crate::deid::Deidentifier) applies PS3.15 Table E.1-1 and the
/// library's own table beside it ([`additional_rules`](crate::deid::additional_rules)), and
/// removes the attributes of the standard groups the dictionary does not know.
/// [`Profile::table_only`] is for who needs the standard's table and nothing more.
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
///
/// let by_the_standard = profile.table_only();
/// assert!(by_the_standard.is_table_only() && !profile.is_table_only());
/// assert_eq!(by_the_standard.options(), profile.options());
/// # Ok::<(), ProfileError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Profile {
    options: Options,
    /// Whether the library's own table and the removal of unknown attributes are off.
    table_only: bool,
}

impl Profile {
    /// The Basic Application Level Confidentiality Profile alone, without options (PS3.15 §E.2).
    pub const BASIC: Profile = Profile {
        options: Options::NONE,
        table_only: false,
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
        Ok(Profile {
            options,
            table_only: false,
        })
    }

    /// This profile by PS3.15 Table E.1-1 alone: the library's own table
    /// ([`additional_rules`](crate::deid::additional_rules)) is not applied, and an attribute of a
    /// standard group that the dictionary does not know is not removed. Both are kept as any
    /// attribute the table does not list.
    ///
    /// What then stays can identify the patient, such as Patient's Birth Date in Alternative
    /// Calendar (0010,0033): finding it is up to the caller (PS3.15 §E.1.1).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::deid::{Deidentifier, Profile};
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::Dataset;
    ///
    /// let mut set = Dataset::new();
    /// set.set_str(tags::SEGMENT_DESCRIPTION, "Liver of Mr. Doe")?;
    /// let mut by_table = set.clone();
    ///
    /// Deidentifier::new(Profile::BASIC).deidentify(&mut set)?;
    /// assert!(set.get(tags::SEGMENT_DESCRIPTION).is_none());
    /// Deidentifier::new(Profile::BASIC.table_only()).deidentify(&mut by_table)?;
    /// assert!(by_table.get(tags::SEGMENT_DESCRIPTION).is_some(), "not in Table E.1-1");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub const fn table_only(self) -> Profile {
        Profile {
            table_only: true,
            ..self
        }
    }

    /// Whether the profile is by PS3.15 Table E.1-1 alone ([`table_only`](Self::table_only)).
    #[must_use]
    pub const fn is_table_only(&self) -> bool {
        self.table_only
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
        assert_eq!(Profile::default(), Profile::BASIC);
        assert_eq!(
            Profile::new(Options::ALL).unwrap_err().to_string(),
            "the Retain Longitudinal Temporal Information With Full Dates Option and the Retain \
             Longitudinal Temporal Information With Modified Dates Option are mutually exclusive \
             (PS3.15 E.3.6)"
        );
    }
}
