use crate::dictionary::cid::Code;
use crate::dictionary::sr::ValueType;

use crate::deid::rule::option_action;
use crate::deid::{Action, Options, ProfileOption, generated};

/// One row of PS3.15 Table E.3.4-1 "Application Level Confidentiality Profile Clean Structured
/// Content Option Content Item Concept Name Codes": a concept name of a Content Item, for one
/// Value Type, with its action in the Basic Profile and in each option that changes it. Shaped
/// like [`Rule`](crate::deid::Rule), the row of an attribute in Table E.1-1.
///
/// The table lists the Content Items whose values the Clean Structured Content Option (§E.3.4)
/// treats as the profile treats the attributes they correspond to: in an SR Content Sequence,
/// an Acquisition Context Sequence or a Specimen Preparation Sequence. A concept name may have
/// a row for each of several Value Types, with actions of their own ([`content_rules_for`]).
///
/// A [`Deidentifier`](crate::deid::Deidentifier) applies the rows to the Content Items of those
/// sequences when the profile has the option, as its documentation describes: the row of an
/// item's concept name and Value Type decides the item's value, in place of the row of Table
/// E.1-1 of the value's attribute.
///
/// # Examples
/// ```
/// use dcmkit::deid::{Action, Options, ProfileOption, content_rules_for};
/// use dcmkit::dictionary::sr::ValueType;
///
/// let [rule] = content_rules_for("DCM", "121028") else { panic!("one row") };
/// assert_eq!(rule.code.meaning, "Subject UID");
/// assert_eq!(rule.value_type, ValueType::UidRef);
/// assert_eq!(rule.basic, Action::Remove);
/// assert_eq!(rule.options, [(ProfileOption::RetainUids, Action::Keep)]);
/// assert_eq!(rule.action(Options::NONE.with(ProfileOption::RetainUids)), Action::Keep);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ContentRule {
    /// The Code Meaning, Code Value and Coding Scheme Designator columns: the concept name of
    /// the Content Item, as the table writes it (white space collapsed), e.g. `("DCM", "121028",
    /// "Subject UID")`. A designator cell the table writes with a version, as `NCDR [2.0b]`
    /// (PS3.16 §6.1), is split: [`Code::scheme`] is the designator alone, `"NCDR"`, and
    /// [`Code::scheme_version`] the version, `Some("2.0b")`; it is `None` for every other row.
    pub code: Code,
    /// The Value Type column: the Value Type (0040,A040) of the Content Item this row applies to.
    pub value_type: ValueType,
    /// The Retd. column: whether the code is retired (PS3.16).
    pub retired: bool,
    /// The In Std. Tpl. column: whether a standard template of PS3.16 uses the concept name.
    pub in_standard_template: bool,
    /// The Basic Prof. column: the action of the Basic Application Level Confidentiality
    /// Profile.
    pub basic: Action,
    /// The option columns that have an action, in column order: each overrides
    /// [`basic`](ContentRule::basic) when its option is selected (§E.1.1). An option without an
    /// action here leaves the Basic Profile's action as it is.
    pub options: &'static [(ProfileOption, Action)],
}

impl ContentRule {
    /// The action for the selected `options`: the action of the first selected option that has
    /// one, in column order, or else the Basic Profile's, as [`Rule::action`] decides it.
    ///
    /// As there, column order decides between two selected options that disagree. In the pinned
    /// edition, besides the two mutually exclusive longitudinal options (Full Dates keeps, `K`,
    /// before Modified Dates cleans, `C`), Equipment Identification (DCM 121122) is kept by
    /// Retain Device Identity and cleaned by Clean Descriptors: should both be selected, Retain
    /// Device Identity (the earlier column) wins here, `Keep`.
    ///
    /// [`Rule::action`]: crate::deid::Rule::action
    ///
    /// # Examples
    /// ```
    /// use dcmkit::deid::{Action, Options, ProfileOption, content_rules_for};
    ///
    /// let [rule] = content_rules_for("DCM", "111018") else { panic!("one row") };
    /// assert_eq!(rule.code.meaning, "Content Date");
    /// assert_eq!(rule.action(Options::NONE), Action::RemoveOrDummy);
    /// let modified = Options::NONE.with(ProfileOption::RetainLongitudinalModifiedDates);
    /// assert_eq!(rule.action(modified), Action::Clean);
    /// ```
    #[must_use]
    pub fn action(&self, options: Options) -> Action {
        option_action(self.basic, self.options, options)
    }
}

/// Every row of PS3.15 Table E.3.4-1, in the standard's order (alphabetical by code meaning).
#[must_use]
pub fn content_rules() -> &'static [ContentRule] {
    &generated::CONTENT_RULES
}

/// The rows of PS3.15 Table E.3.4-1 of the concept name with the coding scheme designator
/// `scheme` and the code value `value`: one per Value Type the table lists it for, in the
/// standard's order; empty if the table does not list it.
///
/// `scheme` is compared with the plain Coding Scheme Designator (0008,0102) of a row,
/// [`Code::scheme`], and `value` with its Code Value (0008,0100), [`Code::value`]: exactly and
/// case-sensitively, as a Content Item's Concept Name Code Sequence gives them with their padding
/// removed; the lookup does not trim them. The Coding Scheme Version (0008,0103) is not part of
/// the key: `"NCDR"` finds the rows the table writes `NCDR [2.0b]`, whatever version the data
/// set gives, and `"NCDR [2.0b]"` finds nothing. A retired code the table no longer lists
/// (PS3.15 §E.3.4, Note 3) is not found.
///
/// [`Code::scheme`]: crate::dictionary::cid::Code::scheme
/// [`Code::value`]: crate::dictionary::cid::Code::value
///
/// # Examples
/// ```
/// use dcmkit::deid::{Action, content_rules_for};
/// use dcmkit::dictionary::sr::ValueType;
///
/// // Source of Measurement is dummied as an IMAGE, removed as a WAVEFORM.
/// let rules = content_rules_for("DCM", "121112");
/// let actions: Vec<(ValueType, Action)> = rules.iter().map(|r| (r.value_type, r.basic)).collect();
/// assert_eq!(
///     actions,
///     [(ValueType::Image, Action::Dummy), (ValueType::Waveform, Action::Remove)]
/// );
/// assert!(content_rules_for("dcm", "121112").is_empty(), "case-sensitive");
/// ```
#[must_use]
pub fn content_rules_for(scheme: &str, value: &str) -> &'static [ContentRule] {
    let rules = &generated::CONTENT_RULES_BY_CODE;
    let key = |rule: &ContentRule| (rule.code.scheme, rule.code.value);
    let start = rules.partition_point(|rule| key(rule) < (scheme, value));
    let rest = rules.get(start..).unwrap_or_default();
    let len = rest.partition_point(|rule| key(rule) == (scheme, value));
    rest.get(..len).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use crate::dictionary::sr::ValueType;

    use super::{content_rules, content_rules_for};
    use crate::deid::generated::{CONTENT_RULES, CONTENT_RULES_BY_CODE};
    use crate::deid::{Action, Options, ProfileOption};

    // Covers: REQ-DEID-0001
    #[test]
    fn the_table_has_its_214_rows_in_the_standards_order() {
        let rules = content_rules();
        assert_eq!(rules.len(), 214);
        let first = &rules[0];
        assert_eq!(
            (first.code.scheme, first.code.value, first.code.meaning),
            ("DCM", "121022", "Accession Number")
        );
        assert_eq!(first.value_type, ValueType::Text);
        assert!(!first.retired && first.in_standard_template);
        assert_eq!((first.basic, first.options), (Action::Remove, &[][..]));
        let last = rules.last().expect("rows");
        assert_eq!(last.code.meaning, "X-Ray Radiation Dose Report");
        assert_eq!(last.value_type, ValueType::Composite);
    }

    // Covers: REQ-DEID-0001
    #[test]
    fn spot_checks_rows() {
        // The table writes the designator `NCDR [2.0b]`: the version is split off.
        let [rule] = content_rules_for("NCDR", "15") else {
            panic!("one row");
        };
        assert_eq!(rule.code.meaning, "Admission DateTime");
        assert_eq!(rule.code.scheme_version, Some("2.0b"));
        assert!(content_rules_for("NCDR [2.0b]", "15").is_empty());
        let versioned: Vec<&str> = content_rules()
            .iter()
            .filter(|r| r.code.scheme_version.is_some())
            .map(|r| r.code.value)
            .collect();
        assert_eq!(versioned, ["15", "76", "52", "53"]);
        assert!(
            content_rules()
                .iter()
                .all(|r| (r.code.scheme == "NCDR") == r.code.scheme_version.is_some()),
            "only NCDR has a version"
        );
        assert_eq!(rule.value_type, ValueType::DateTime);
        assert_eq!(
            rule.options,
            [
                (ProfileOption::RetainLongitudinalFullDates, Action::Keep),
                (
                    ProfileOption::RetainLongitudinalModifiedDates,
                    Action::Clean
                )
            ]
        );

        let [age] = content_rules_for("DCM", "121033") else {
            panic!("one row");
        };
        assert_eq!(age.code.meaning, "Subject Age");
        assert_eq!(age.value_type, ValueType::Num);
        let characteristics = Options::NONE.with(ProfileOption::RetainPatientCharacteristics);
        assert_eq!(age.action(Options::NONE), Action::Remove);
        assert_eq!(age.action(characteristics), Action::Keep);

        let [udi] = content_rules_for("DCM", "121000") else {
            panic!("one row");
        };
        assert_eq!(udi.value_type, ValueType::Container);
        assert_eq!(
            udi.options,
            [(ProfileOption::RetainDeviceIdentity, Action::Keep)]
        );

        // Kept by Retain Device Identity, cleaned by Clean Descriptors: column order decides.
        let [equipment] = content_rules_for("DCM", "121122") else {
            panic!("one row");
        };
        assert_eq!(equipment.code.meaning, "Equipment Identification");
        let both = Options::NONE
            .with(ProfileOption::RetainDeviceIdentity)
            .with(ProfileOption::CleanDescriptors);
        assert_eq!(equipment.action(both), Action::Keep);
        assert_eq!(
            equipment.action(Options::NONE.with(ProfileOption::CleanDescriptors)),
            Action::Clean
        );
    }

    // Covers: REQ-DEID-0001
    #[test]
    fn a_concept_has_a_row_per_value_type_with_actions_of_its_own() {
        // Clinical Report: a reference is removed unless UIDs are retained, a text cleaned by
        // Clean Descriptors.
        let rules = content_rules_for("SCT", "371524004");
        let value_types: Vec<ValueType> = rules.iter().map(|r| r.value_type).collect();
        assert_eq!(value_types, [ValueType::Composite, ValueType::Text]);
        assert!(rules.iter().all(|r| r.code.meaning == "Clinical Report"));
        let uids = Options::NONE.with(ProfileOption::RetainUids);
        let descriptors = Options::NONE.with(ProfileOption::CleanDescriptors);
        assert_eq!(
            (rules[0].action(uids), rules[0].action(descriptors)),
            (Action::Keep, Action::Remove)
        );
        assert_eq!(
            (rules[1].action(uids), rules[1].action(descriptors)),
            (Action::Remove, Action::Clean)
        );

        // Three Value Types of Patient Radiation Dose Model Data, as the standard orders them.
        let rules = content_rules_for("DCM", "128425");
        let value_types: Vec<ValueType> = rules.iter().map(|r| r.value_type).collect();
        assert_eq!(
            value_types,
            [ValueType::Composite, ValueType::Image, ValueType::UidRef]
        );

        // The seven concepts with more than one row.
        let mut several: Vec<(&str, &str)> = content_rules()
            .iter()
            .map(|r| (r.code.scheme, r.code.value))
            .filter(|&(scheme, value)| content_rules_for(scheme, value).len() > 1)
            .collect();
        several.sort_unstable();
        several.dedup();
        assert_eq!(
            several,
            [
                ("DCM", "121080"),
                ("DCM", "121112"),
                ("DCM", "121435"),
                ("DCM", "128414"),
                ("DCM", "128425"),
                ("DCM", "128470"),
                ("SCT", "371524004")
            ]
        );
    }

    // Covers: REQ-DEID-0001
    #[test]
    fn a_concept_the_table_does_not_list_has_no_rows() {
        assert!(content_rules_for("DCM", "999999").is_empty());
        assert!(
            content_rules_for("SCT", "121028").is_empty(),
            "another scheme"
        );
        assert!(
            content_rules_for("dcm", "121028").is_empty(),
            "case-sensitive"
        );
        assert!(
            content_rules_for("DCM ", "121028").is_empty(),
            "not trimmed"
        );
        assert!(content_rules_for("", "").is_empty());
        assert!(
            content_rules_for("\u{FFFF}", "\u{FFFF}").is_empty(),
            "past the end"
        );
    }

    // Covers: REQ-DEID-0001
    #[test]
    fn the_sorted_copy_has_every_row_once_and_is_sorted() {
        let key = |r: &super::ContentRule| (r.code.scheme, r.code.value);
        assert!(
            CONTENT_RULES_BY_CODE
                .windows(2)
                .all(|pair| key(&pair[0]) <= key(&pair[1]))
        );
        assert_eq!(CONTENT_RULES_BY_CODE.len(), CONTENT_RULES.len());
        for rule in &CONTENT_RULES {
            let copies = CONTENT_RULES_BY_CODE.iter().filter(|r| *r == rule).count();
            assert_eq!(copies, 1, "{rule:?}");
        }
    }

    /// Every row is found by its own concept name, among exactly the rows of that concept, which
    /// are contiguous and in the standard's order.
    // Covers: REQ-DEID-0001
    #[test]
    fn every_row_is_found_by_its_concept_name() {
        for rule in &CONTENT_RULES {
            let key = (rule.code.scheme, rule.code.value);
            let found = content_rules_for(key.0, key.1);
            assert!(found.contains(rule), "{rule:?}");
            let expected: Vec<&super::ContentRule> = CONTENT_RULES
                .iter()
                .filter(|r| (r.code.scheme, r.code.value) == key)
                .collect();
            assert!(found.iter().eq(expected), "{rule:?}");
        }
    }
}
