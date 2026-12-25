use crate::core::Tag;

use crate::deid::{Action, Options, ProfileOption};

/// The attributes a [`Rule`] applies to: the Tag column of PS3.15 Table E.1-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Target {
    /// One tag, e.g. `(0008,0050)` Accession Number.
    Tag(Tag),
    /// A repeating group (PS3.5 §7.6), e.g. `(60xx,3000)` Overlay Data: the tags of an even group
    /// whose `value & mask == tag.as_u32()`, with [`Tag::as_u32`] the 32-bit value. `tag` has
    /// the placeholder digits zero and `mask` a zero nibble for each, as
    /// [`dictionary::Entry::tag_mask`] has them.
    ///
    /// Every even group the mask admits matches, wider on purpose than the dictionary
    /// ([`dictionary::get`]), which bounds a repeating group to the groups xx00 to xx1E
    /// (PS3.5 §7.6). A tag such as `(6020,3000)` or `(50FE,0005)` is no standard attribute; a
    /// writer that puts one in a data set most likely means overlay or curve data by it, which
    /// can hold identifying marks. De-identification by the table alone
    /// ([`Profile::table_only`](crate::deid::Profile::table_only)) keeps an attribute the table
    /// does not list, so matching only the bounded groups would keep it as it is; matching it here
    /// removes it, or cleans it under the Clean Graphics Option, the safe side. PS3.15 §E.1.1:
    /// "If non-pixel data graphics or overlays contain identification, the de-identifier is
    /// required to remove them, or clean them if the Clean Graphics Option is supported", and its
    /// Note 1: "It is the responsibility of the de-identifier to ensure that all identifying
    /// information is removed."
    ///
    /// [`dictionary::Entry::tag_mask`]: crate::dictionary::Entry::tag_mask
    /// [`dictionary::get`]: crate::dictionary::get
    Masked {
        /// The tag with the placeholder digits zero, e.g. `(6000,3000)`.
        tag: Tag,
        /// The significant digits, e.g. `0xFF00_FFFF` for `(60xx,3000)`.
        mask: u32,
    },
    /// The private attributes: every tag of an odd group (PS3.5 §7.8), written
    /// "(gggg,eeee) where gggg is odd" in the table; the odd groups 0001, 0003, 0005, 0007 and
    /// FFFF are not private groups (PS3.5 §7.1), and their tags match no target
    /// ([`Tag::is_private`]).
    Private,
}

impl Target {
    /// Whether `tag` is one of the attributes this target names. A private tag, or one of an
    /// illegal group ([`Tag::is_illegal_group`]), never matches a repeating group, as in the
    /// dictionary ([`dictionary::get`]); an even group past
    /// xx1E does, unlike in the dictionary ([`Target::Masked`]).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Tag;
    /// use dcmkit::deid::Target;
    /// use dcmkit::dictionary::tags;
    ///
    /// let overlay = Target::Masked { tag: tags::OVERLAY_DATA, mask: 0xFF00_FFFF };
    /// assert!(overlay.matches(Tag::new(0x6002, 0x3000)));
    /// assert!(!overlay.matches(Tag::new(0x6003, 0x3000)), "odd: a private tag");
    /// assert!(overlay.matches(Tag::new(0x6020, 0x3000)), "past 601E: matched on purpose");
    /// assert!(Target::Private.matches(Tag::new(0x0009, 0x1001)));
    /// assert!(!Target::Private.matches(Tag::new(0x0003, 0x1001)), "an illegal group");
    /// ```
    ///
    /// [`dictionary::get`]: crate::dictionary::get
    #[must_use]
    pub const fn matches(self, tag: Tag) -> bool {
        match self {
            Target::Tag(target) => target.as_u32() == tag.as_u32(),
            Target::Masked { tag: target, mask } => {
                !tag.is_private()
                    && !tag.is_illegal_group()
                    && tag.as_u32() & mask == target.as_u32()
            }
            Target::Private => tag.is_private(),
        }
    }
}

/// One row of PS3.15 Table E.1-1 "Application Level Confidentiality Profile Attributes": an
/// attribute, or a group of them, with its action in the Basic Profile and in each option that
/// changes it.
///
/// # Examples
/// ```
/// use dcmkit::deid::{Action, Options, ProfileOption, rule_for};
/// use dcmkit::dictionary::tags;
///
/// let rule = rule_for(tags::PATIENT_AGE).expect("in Table E.1-1");
/// assert_eq!(rule.name, "Patient's Age");
/// assert_eq!(rule.basic, Action::Remove);
/// assert_eq!(rule.options, [(ProfileOption::RetainPatientCharacteristics, Action::Keep)]);
/// assert_eq!(rule.action(Options::NONE), Action::Remove);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Rule {
    /// The Attribute Name column as the table writes it, with the standard's zero-width spaces
    /// removed and white space collapsed, e.g. `"Patient's Age"` (which, for a row, refers to a
    /// note of §E.1.1: `"Icon Image Sequence (see Note 11)"`).
    pub name: &'static str,
    /// The Tag column: the attributes the rule applies to.
    pub target: Target,
    /// The Retd. column: whether the attribute is retired (PS3.6).
    pub retired: bool,
    /// The In Std. Comp. IOD column: whether a standard composite IOD of PS3.3 uses the
    /// attribute.
    pub in_standard_composite_iod: bool,
    /// The Basic Prof. column: the action of the Basic Application Level Confidentiality
    /// Profile.
    pub basic: Action,
    /// The option columns that have an action, in column order: each overrides
    /// [`basic`](Rule::basic) when its option is selected (§E.1.1). An option without an action
    /// here leaves the Basic Profile's action as it is.
    pub options: &'static [(ProfileOption, Action)],
}

impl Rule {
    /// The action for the selected `options`: the action of the first selected option that has
    /// one, in column order, or else the Basic Profile's.
    ///
    /// The table layer stays neutral where two selected options disagree; column order decides.
    /// Two cases exist in the pinned edition:
    /// - the two longitudinal options, which PS3.15 §E.3.6 makes mutually exclusive: Full Dates
    ///   keeps a date (`K`), Modified Dates cleans it (`C`). Should both be selected, Full Dates
    ///   (the earlier column) wins here;
    /// - eleven date and time attributes of a device, such as Date of Last Calibration
    ///   (0018,1200): Retain Device Identity keeps them (`K`), Retain Longitudinal Temporal
    ///   Information With Modified Dates cleans them (`C`). Should both be selected, Retain
    ///   Device Identity (the earlier column) wins here: `Keep`.
    ///
    /// The API that applies a profile decides otherwise in both: [`Profile::new`] rejects
    /// selecting both longitudinal options, and a [`Deidentifier`] lets Modified Dates win over
    /// Retain Device Identity, so that device dates kept as they are cannot give the shift away.
    ///
    /// [`Profile::new`]: crate::deid::Profile::new
    /// [`Deidentifier`]: crate::deid::Deidentifier
    ///
    /// # Examples
    /// ```
    /// use dcmkit::deid::{Action, Options, ProfileOption, rule_for};
    /// use dcmkit::dictionary::tags;
    ///
    /// let rule = rule_for(tags::ACQUISITION_DATE).expect("in Table E.1-1");
    /// assert_eq!(rule.action(Options::NONE), Action::RemoveOrZero);
    /// let full = Options::NONE.with(ProfileOption::RetainLongitudinalFullDates);
    /// assert_eq!(rule.action(full), Action::Keep);
    /// let modified = Options::NONE.with(ProfileOption::RetainLongitudinalModifiedDates);
    /// assert_eq!(rule.action(modified), Action::Clean);
    /// ```
    #[must_use]
    pub fn action(&self, options: Options) -> Action {
        option_action(self.basic, self.options, options)
    }
}

/// The action of a row of PS3.15 Table E.1-1 or E.3.4-1 whose Basic Profile action is `basic`
/// and whose option columns with an action are `columns`, for the `selected` options: the action
/// of the first selected option in column order, or else `basic` (§E.1.1).
pub(in crate::deid) fn option_action(
    basic: Action,
    columns: &[(ProfileOption, Action)],
    selected: Options,
) -> Action {
    columns
        .iter()
        .find(|(option, _)| selected.contains(*option))
        .map_or(basic, |&(_, action)| action)
}
