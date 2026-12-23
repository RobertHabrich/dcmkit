use std::fmt;

/// An option of the Basic Application Level Confidentiality Profile that Table E.1-1 of PS3.15
/// gives a column of actions: one of the options of PS3.15 §E.3 that act on attributes.
///
/// The variants are in the order of the table's columns. The two options of §E.3 that alter
/// pixel data (Clean Pixel Data, §E.3.1, and Clean Recognizable Visual Features, §E.3.2) have no
/// column, and are not here.
///
/// [`RetainLongitudinalFullDates`](ProfileOption::RetainLongitudinalFullDates) and
/// [`RetainLongitudinalModifiedDates`](ProfileOption::RetainLongitudinalModifiedDates) are
/// mutually exclusive (§E.3.6).
///
/// # Examples
/// ```
/// use dcmkit::deid::ProfileOption;
///
/// let option = ProfileOption::RetainUids;
/// assert_eq!(option.name(), "Retain UIDs Option");
/// assert_eq!(option.section(), "E.3.9");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ProfileOption {
    /// Retain Safe Private Option (PS3.15 §E.3.10): keep private attributes known to be safe
    /// (column "Rtn. Safe Priv. Opt.").
    RetainSafePrivate = 0,
    /// Retain UIDs Option (PS3.15 §E.3.9): keep UIDs (column "Rtn. UIDs Opt.").
    RetainUids = 1,
    /// Retain Device Identity Option (PS3.15 §E.3.8): keep information about the identity of the
    /// device (column "Rtn. Dev. Id. Opt.").
    RetainDeviceIdentity = 2,
    /// Retain Institution Identity Option (PS3.15 §E.3.11): keep information about the identity
    /// of the institution (column "Rtn. Inst. Id. Opt.").
    RetainInstitutionIdentity = 3,
    /// Retain Patient Characteristics Option (PS3.15 §E.3.7): keep physical characteristics of
    /// the patient that are descriptive rather than identifying, such as age, sex and weight
    /// (column "Rtn. Pat. Chars. Opt.").
    RetainPatientCharacteristics = 4,
    /// Retain Longitudinal Temporal Information With Full Dates Option (PS3.15 §E.3.6): keep
    /// dates and times (column "Rtn. Long. Full Dates Opt."). Mutually exclusive with
    /// [`RetainLongitudinalModifiedDates`](ProfileOption::RetainLongitudinalModifiedDates).
    RetainLongitudinalFullDates = 5,
    /// Retain Longitudinal Temporal Information With Modified Dates Option (PS3.15 §E.3.6):
    /// modify dates and times so as to keep their temporal relationships (column "Rtn. Long.
    /// Modif. Dates Opt."). Mutually exclusive with
    /// [`RetainLongitudinalFullDates`](ProfileOption::RetainLongitudinalFullDates).
    RetainLongitudinalModifiedDates = 6,
    /// Clean Descriptors Option (PS3.15 §E.3.5): clean free-text descriptions instead of
    /// removing them (column "Clean Desc. Opt.").
    CleanDescriptors = 7,
    /// Clean Structured Content Option (PS3.15 §E.3.4): clean the content of structured reports
    /// and other content trees instead of removing it (column "Clean Struct. Cont. Opt.").
    CleanStructuredContent = 8,
    /// Clean Graphics Option (PS3.15 §E.3.3): clean graphics, text annotations and overlays
    /// instead of removing them (column "Clean Graph. Opt.").
    CleanGraphics = 9,
}

/// Every option, in column order.
const ALL_OPTIONS: [ProfileOption; 10] = [
    ProfileOption::RetainSafePrivate,
    ProfileOption::RetainUids,
    ProfileOption::RetainDeviceIdentity,
    ProfileOption::RetainInstitutionIdentity,
    ProfileOption::RetainPatientCharacteristics,
    ProfileOption::RetainLongitudinalFullDates,
    ProfileOption::RetainLongitudinalModifiedDates,
    ProfileOption::CleanDescriptors,
    ProfileOption::CleanStructuredContent,
    ProfileOption::CleanGraphics,
];

impl ProfileOption {
    /// The option's name, as the title of its section of PS3.15 §E.3 or §E.3.6 names it, e.g.
    /// `"Retain Safe Private Option"`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            ProfileOption::RetainSafePrivate => "Retain Safe Private Option",
            ProfileOption::RetainUids => "Retain UIDs Option",
            ProfileOption::RetainDeviceIdentity => "Retain Device Identity Option",
            ProfileOption::RetainInstitutionIdentity => "Retain Institution Identity Option",
            ProfileOption::RetainPatientCharacteristics => "Retain Patient Characteristics Option",
            ProfileOption::RetainLongitudinalFullDates => {
                "Retain Longitudinal Temporal Information With Full Dates Option"
            }
            ProfileOption::RetainLongitudinalModifiedDates => {
                "Retain Longitudinal Temporal Information With Modified Dates Option"
            }
            ProfileOption::CleanDescriptors => "Clean Descriptors Option",
            ProfileOption::CleanStructuredContent => "Clean Structured Content Option",
            ProfileOption::CleanGraphics => "Clean Graphics Option",
        }
    }

    /// The section of PS3.15 that specifies the option, e.g. `"E.3.10"`.
    #[must_use]
    pub const fn section(self) -> &'static str {
        match self {
            ProfileOption::RetainSafePrivate => "E.3.10",
            ProfileOption::RetainUids => "E.3.9",
            ProfileOption::RetainDeviceIdentity => "E.3.8",
            ProfileOption::RetainInstitutionIdentity => "E.3.11",
            ProfileOption::RetainPatientCharacteristics => "E.3.7",
            ProfileOption::RetainLongitudinalFullDates
            | ProfileOption::RetainLongitudinalModifiedDates => "E.3.6",
            ProfileOption::CleanDescriptors => "E.3.5",
            ProfileOption::CleanStructuredContent => "E.3.4",
            ProfileOption::CleanGraphics => "E.3.3",
        }
    }

    /// The option's bit in [`Options`].
    const fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

impl fmt::Display for ProfileOption {
    /// Writes the [`ProfileOption::name`].
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A set of [`ProfileOption`]s: the options selected in addition to the Basic Application Level
/// Confidentiality Profile. [`Options::NONE`] is the Basic Profile alone.
///
/// The set does not keep [`RetainLongitudinalFullDates`](ProfileOption::RetainLongitudinalFullDates)
/// and [`RetainLongitudinalModifiedDates`](ProfileOption::RetainLongitudinalModifiedDates) from
/// being selected together, though PS3.15 §E.3.6 makes them mutually exclusive: the tables answer
/// for any set ([`Rule::action`](crate::deid::Rule::action)), and
/// [`Profile::new`](crate::deid::Profile::new), which a [`Deidentifier`](crate::deid::Deidentifier)
/// applies, rejects that one.
///
/// # Examples
/// ```
/// use dcmkit::deid::{Options, ProfileOption};
///
/// const OPTIONS: Options = Options::NONE
///     .with(ProfileOption::RetainUids)
///     .with(ProfileOption::CleanDescriptors);
/// assert!(OPTIONS.contains(ProfileOption::RetainUids));
/// assert!(!OPTIONS.contains(ProfileOption::RetainSafePrivate));
/// assert_eq!(
///     OPTIONS.iter().collect::<Vec<_>>(),
///     [ProfileOption::RetainUids, ProfileOption::CleanDescriptors]
/// );
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Options(u16);

impl Options {
    /// No option: the Basic Profile alone.
    pub const NONE: Options = Options(0);

    /// Every option of [`ProfileOption`], the two mutually exclusive longitudinal ones included.
    pub const ALL: Options = Options((1 << ALL_OPTIONS.len()) - 1);

    /// This set with `option` added.
    #[must_use]
    pub const fn with(self, option: ProfileOption) -> Options {
        Options(self.0 | option.bit())
    }

    /// This set with `option` removed.
    #[must_use]
    pub const fn without(self, option: ProfileOption) -> Options {
        Options(self.0 & !option.bit())
    }

    /// Whether `option` is in this set.
    #[must_use]
    pub const fn contains(self, option: ProfileOption) -> bool {
        self.0 & option.bit() != 0
    }

    /// The options in this set or in `other`.
    #[must_use]
    pub const fn union(self, other: Options) -> Options {
        Options(self.0 | other.0)
    }

    /// The options in both this set and `other`.
    #[must_use]
    pub const fn intersection(self, other: Options) -> Options {
        Options(self.0 & other.0)
    }

    /// Whether this set has no option: the Basic Profile alone.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The number of options in this set.
    #[must_use]
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// The options in this set, in the order of Table E.1-1's columns.
    pub fn iter(self) -> impl Iterator<Item = ProfileOption> {
        ALL_OPTIONS.into_iter().filter(move |&o| self.contains(o))
    }
}

impl From<ProfileOption> for Options {
    fn from(option: ProfileOption) -> Options {
        Options::NONE.with(option)
    }
}

impl FromIterator<ProfileOption> for Options {
    fn from_iter<I: IntoIterator<Item = ProfileOption>>(iter: I) -> Options {
        iter.into_iter().fold(Options::NONE, Options::with)
    }
}

impl Extend<ProfileOption> for Options {
    fn extend<I: IntoIterator<Item = ProfileOption>>(&mut self, iter: I) {
        *self = iter.into_iter().fold(*self, Options::with);
    }
}

impl fmt::Debug for Options {
    /// Writes the set of options, e.g. `{RetainUids, CleanDescriptors}`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}
