//! What the validator reports (REQ-VAL-0007): each finding with a stable rule, a severity, the
//! tag path of what it concerns, a message, and the clause of the standard the rule enforces.

use std::cmp::Ordering;
use std::fmt;

use dcmkit_core::Tag;
use dcmkit_iod::Module;
use dcmkit_object::{DataElement, Dataset};

/// How serious a [`Finding`] is.
///
/// Severities are ordered by how serious they are: `Error > Warning > Info`, so that
/// `finding.severity >= Severity::Warning` selects the warnings and errors.
///
/// # Examples
/// ```
/// use dcmkit_validate::Severity;
///
/// assert!(Severity::Error > Severity::Warning);
/// assert!(Severity::Warning > Severity::Info);
/// assert_eq!(Severity::Error.to_string(), "error");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    /// The data set violates a requirement of the standard.
    Error,
    /// The data set is questionable: allowed, but likely not what was meant.
    Warning,
    /// Something the validator could not decide, or worth knowing, that is not a violation.
    Info,
}

impl Severity {
    /// The severity in lower case, as the JSON form writes it: `"error"`, `"warning"`, `"info"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }

    /// 0 for the least serious.
    const fn rank(self) -> u8 {
        match self {
            Self::Info => 0,
            Self::Warning => 1,
            Self::Error => 2,
        }
    }
}

impl PartialOrd for Severity {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Severity {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank().cmp(&other.rank())
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The rule a [`Finding`] reports a breach of.
///
/// Every rule has a number that does not change: a rule is never renumbered and a number is never
/// reused, so a rule stored today means the same to a later version of the library. Its text form
/// ([`Display`](fmt::Display)) is `V` and the number in four digits, such as `V0101`;
/// [`Rule::from_number`] maps a number back. The hundreds group the rules:
///
/// - `V00xx`: finding the IOD to validate against (PS3.4 Annex B), and the report as a whole;
/// - `V01xx`: the presence of attributes and modules by their type and usage (PS3.5 §7.4,
///   PS3.3 §A.1.3);
/// - `V02xx`: the Value Representation and Value Multiplicity of each data element against the
///   data dictionary (PS3.5 §6.2, §6.4; PS3.6 §6);
/// - `V03xx` and `V04xx` are reserved for the value-format and enumerated-value checks (#266,
///   #267).
///
/// Each rule has the [clause](Self::clause) of the standard it enforces and the
/// [severity](Self::severity) of its findings.
///
/// # Examples
/// ```
/// use dcmkit_validate::{Rule, Severity};
///
/// assert_eq!(Rule::TypeOneAbsent.to_string(), "V0101");
/// assert_eq!(Rule::from_number(101), Some(Rule::TypeOneAbsent));
/// assert_eq!(Rule::TypeOneAbsent.clause(), "PS3.5 §7.4.1");
/// assert_eq!(Rule::TypeOneAbsent.severity(), Severity::Error);
/// assert_eq!(Rule::from_number(0), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[repr(u16)]
pub enum Rule {
    /// The data set has no SOP Class UID (0008,0016), or one that does not read as a UID: the IOD
    /// it claims to conform to is unknown (PS3.3 §C.12.1, where the attribute is Type 1).
    NoSopClass = 1,
    /// The SOP Class UID (0008,0016) names no IOD of the tables: not a storage SOP Class of the
    /// pinned edition (PS3.4 §B.5), but a retired, private or other SOP Class. A warning: such a
    /// data set may well be valid, there is just nothing to validate it against.
    UnknownSopClass = 2,
    /// The report was cut short: it holds
    /// [`ValidateOptions::max_findings`](crate::ValidateOptions::max_findings) findings, and the
    /// validation stopped at the next one. Not a rule of the standard: its clause is empty.
    Truncated = 3,

    /// A Type 1 attribute is absent (PS3.5 §7.4.1).
    TypeOneAbsent = 101,
    /// A Type 1 attribute is present with zero length, or, for a sequence, without an item
    /// (PS3.5 §7.4.1). A Type 1C attribute counts too: when present, it needs a value
    /// (PS3.5 §7.4.2).
    TypeOneEmpty = 102,
    /// A Type 2 attribute is absent (PS3.5 §7.4.3).
    TypeTwoAbsent = 103,
    /// A Type 1C or 2C attribute is absent and its condition was not evaluated, so whether it is
    /// required is not known (PS3.5 §7.4.2, §7.4.4).
    UnverifiedCondition = 104,
    /// A Conditional module is absent and its condition was not evaluated, so whether it is
    /// required is not known (PS3.3 §A.1.3.2).
    UnverifiedModuleCondition = 105,

    /// A data element is encoded with a VR that is none of those the data dictionary gives its
    /// tag (PS3.5 §6.2; PS3.6 §6): of an entry with several, such as "US or SS", any one is
    /// accepted. A Group Length is UL (PS3.5 §7.2), a Private Creator LO (PS3.5 §7.8.1). UN
    /// counts as a mismatch only where §6.2.2 forbids it, for a Private Creator or an element of
    /// the File Meta Information (group 0002); elsewhere it is [`Rule::KnownTagAsUn`]. Of a
    /// retired element, [`Rule::RetiredMismatch`].
    VrMismatch = 201,
    /// A data element has a number of values outside the Value Multiplicity the data dictionary
    /// gives its tag (PS3.5 §6.4; PS3.6 §6). An empty value is not checked: whether it may be
    /// empty is the business of the presence rules. Of a retired element,
    /// [`Rule::RetiredMismatch`].
    VmMismatch = 202,
    /// The value of a binary VR of fixed-size values (AT, FD, FL, SL, SS, SV, UL, US, UV) is not
    /// a whole number of them, or that of an OD, OF, OL, OV or OW not a whole number of the
    /// 8-, 4- or 2-byte units it is a stream of (PS3.5 §6.2, Table 6.2-1).
    LengthNotMultiple = 203,
    /// A data element whose tag the data dictionary knows is encoded with VR UN, which PS3.5
    /// §6.2.2 allows for a VR that was unknown where the element was last encoded in Implicit
    /// VR, or for a value too long for its VR's 16-bit length field. Not a violation: its value
    /// is not checked.
    KnownTagAsUn = 204,
    /// A retired data element is encoded with a VR, or has a number of values, other than the
    /// data dictionary gives: [`Rule::VrMismatch`] and [`Rule::VmMismatch`] for an entry PS3.6
    /// marks retired. A warning: PS3.6 §6 gives the VR and VM of the retired data elements that
    /// were in ACR-NEMA 1.0 and 2.0 as a recommendation only, for reading objects of earlier
    /// editions, which may not follow them. That this validator extends the leniency to every
    /// retired entry is its policy, not the standard's.
    RetiredMismatch = 205,
}

impl Rule {
    /// Every rule, in the order of their numbers.
    pub const ALL: &'static [Self] = &[
        Self::NoSopClass,
        Self::UnknownSopClass,
        Self::Truncated,
        Self::TypeOneAbsent,
        Self::TypeOneEmpty,
        Self::TypeTwoAbsent,
        Self::UnverifiedCondition,
        Self::UnverifiedModuleCondition,
        Self::VrMismatch,
        Self::VmMismatch,
        Self::LengthNotMultiple,
        Self::KnownTagAsUn,
        Self::RetiredMismatch,
    ];

    /// The rule's number, which never changes.
    #[must_use]
    pub const fn number(self) -> u16 {
        self as u16
    }

    /// The rule numbered `number`, if there is one.
    #[must_use]
    pub fn from_number(number: u16) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|rule| rule.number() == number)
    }

    /// The clause of the standard the rule enforces, e.g. `"PS3.5 §7.4.1"`; empty for
    /// [`Rule::Truncated`], which is about the report.
    #[must_use]
    pub const fn clause(self) -> &'static str {
        match self {
            Self::NoSopClass => "PS3.3 §C.12.1",
            Self::UnknownSopClass => "PS3.4 §B.5",
            Self::Truncated => "",
            Self::TypeOneAbsent | Self::TypeOneEmpty => "PS3.5 §7.4.1",
            Self::TypeTwoAbsent => "PS3.5 §7.4.3",
            Self::UnverifiedCondition => "PS3.5 §7.4.2, §7.4.4",
            Self::UnverifiedModuleCondition => "PS3.3 §A.1.3.2",
            Self::VrMismatch | Self::LengthNotMultiple => "PS3.5 §6.2",
            Self::VmMismatch => "PS3.5 §6.4",
            Self::KnownTagAsUn => "PS3.5 §6.2.2",
            Self::RetiredMismatch => "PS3.6 §6",
        }
    }

    /// The severity of the rule's findings.
    #[must_use]
    #[allow(
        clippy::match_same_arms,
        reason = "the rules of the V02xx group each on their own line"
    )]
    pub const fn severity(self) -> Severity {
        // One arm per rule, so that a rule's severity is a change of its own line.
        match self {
            Self::NoSopClass | Self::TypeOneAbsent | Self::TypeOneEmpty | Self::TypeTwoAbsent => {
                Severity::Error
            }
            Self::UnknownSopClass | Self::Truncated => Severity::Warning,
            Self::UnverifiedCondition | Self::UnverifiedModuleCondition => Severity::Info,
            Self::VrMismatch => Severity::Error,
            Self::VmMismatch => Severity::Error,
            Self::LengthNotMultiple => Severity::Error,
            Self::KnownTagAsUn => Severity::Info,
            Self::RetiredMismatch => Severity::Warning,
        }
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "V{:04}", self.number())
    }
}

/// One step of a [`TagPath`]: a data element, and, unless it is the last step, which item of
/// that sequence the path goes on in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathStep {
    /// The tag of the data element, in the data set or item the steps before lead to.
    pub tag: Tag,
    /// The index, from zero, of the item of the sequence `tag` that the path goes on in. `None`
    /// on the last step when the path names the data element itself; `Some` on the last step
    /// names that item as a whole.
    pub item: Option<usize>,
}

impl PathStep {
    /// The step to the data element `tag` itself.
    #[must_use]
    pub const fn element(tag: Tag) -> Self {
        Self { tag, item: None }
    }

    /// The step into item `index` (from zero) of the sequence `tag`.
    #[must_use]
    pub const fn item(tag: Tag, index: usize) -> Self {
        Self {
            tag,
            item: Some(index),
        }
    }
}

/// Where in a data set's tree of sequences and items a [`Finding`] is: the steps from the top
/// level down. `(0040,A730)[2]/(0008,0100)` is Code Value in the third item of Content Sequence;
/// items count from zero.
///
/// The empty path is the data set as a whole, which a finding about a module has.
/// [`element_path`](Self::element_path) gives the form [`Dataset::get_path`] takes, and
/// [`get`](Self::get) looks the path up directly.
///
/// # Examples
/// ```
/// use dcmkit_dictionary::tags;
/// use dcmkit_validate::{PathStep, TagPath};
///
/// let path = TagPath::new(vec![
///     PathStep::item(tags::CONTENT_SEQUENCE, 2),
///     PathStep::element(tags::CODE_VALUE),
/// ]);
/// assert_eq!(path.to_string(), "(0040,A730)[2]/(0008,0100)");
/// assert_eq!(
///     path.element_path(),
///     Some((vec![(tags::CONTENT_SEQUENCE, 2)], tags::CODE_VALUE))
/// );
/// assert!(TagPath::root().is_empty());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct TagPath(Vec<PathStep>);

impl TagPath {
    /// The path of `steps`, outermost first.
    #[must_use]
    pub const fn new(steps: Vec<PathStep>) -> Self {
        Self(steps)
    }

    /// The empty path: the data set as a whole.
    #[must_use]
    pub const fn root() -> Self {
        Self(Vec::new())
    }

    /// The path of the top-level data element `tag`.
    #[must_use]
    pub fn element(tag: Tag) -> Self {
        Self(vec![PathStep::element(tag)])
    }

    /// The steps, outermost first.
    #[must_use]
    pub fn steps(&self) -> &[PathStep] {
        &self.0
    }

    /// Whether the path has no steps: the data set as a whole.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The path as [`Dataset::get_path`] takes it: the `(sequence, item)` steps down to the item
    /// the element is in, and the element's tag. `None` for a path that names no data element:
    /// the empty path, a path that names an item as a whole, or one with an inner step that
    /// names no item.
    #[must_use]
    pub fn element_path(&self) -> Option<(Vec<(Tag, usize)>, Tag)> {
        let (last, inner) = self.0.split_last()?;
        if last.item.is_some() {
            return None;
        }
        let items = inner
            .iter()
            .map(|step| step.item.map(|index| (step.tag, index)))
            .collect::<Option<Vec<_>>>()?;
        Some((items, last.tag))
    }

    /// The data element the path names in `dataset`, if it is there (see
    /// [`element_path`](Self::element_path)).
    #[must_use]
    pub fn get<'d, 'a>(&self, dataset: &'d Dataset<'a>) -> Option<&'d DataElement<'a>> {
        let (items, tag) = self.element_path()?;
        dataset.get_path(&items, tag)
    }
}

impl FromIterator<PathStep> for TagPath {
    fn from_iter<I: IntoIterator<Item = PathStep>>(steps: I) -> Self {
        Self(steps.into_iter().collect())
    }
}

impl fmt::Display for TagPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, step) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("/")?;
            }
            write!(f, "{}", step.tag)?;
            if let Some(item) = step.item {
                write!(f, "[{item}]")?;
            }
        }
        Ok(())
    }
}

/// One thing the validator found: which [`Rule`] it breaches and how seriously, where, what, and
/// the clause of the standard the rule enforces (REQ-VAL-0007).
///
/// # Examples
/// ```
/// use dcmkit_dictionary::tags;
/// use dcmkit_object::Dataset;
/// use dcmkit_validate::{Rule, Severity, TagPath, validate};
///
/// let report = validate(&Dataset::new());
/// let finding = &report.findings[0];
/// assert_eq!(finding.rule, Rule::NoSopClass);
/// assert_eq!(finding.severity, Severity::Error);
/// assert_eq!(finding.path, TagPath::element(tags::SOP_CLASS_UID));
/// assert_eq!(finding.clause, "PS3.3 §C.12.1");
/// assert_eq!(
///     finding.to_string(),
///     "V0001 error (0008,0016): SOP Class UID (0008,0016) is absent: no IOD to validate against"
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Finding {
    /// The rule breached. Match on this, not on the message.
    pub rule: Rule,
    /// How serious the finding is: the rule's [severity](Rule::severity).
    pub severity: Severity,
    /// Where in the data set: the attribute concerned, or the empty path for the data set as a
    /// whole.
    pub path: TagPath,
    /// A description for people. Its wording may change; the `rule` is what to match on.
    pub message: String,
    /// The clause of the standard the rule enforces: the rule's [clause](Rule::clause).
    pub clause: &'static str,
    /// The module of the IOD whose table the requirement is in, where there is one. For an
    /// attribute nested in sequence items, the module of the top-level sequence.
    pub module: Option<&'static Module>,
}

impl Finding {
    /// A finding of `rule` at `path`, with the rule's severity and clause, and no module.
    #[must_use]
    pub(crate) fn new(rule: Rule, path: TagPath, message: impl Into<String>) -> Self {
        Self {
            rule,
            severity: rule.severity(),
            path,
            message: message.into(),
            clause: rule.clause(),
            module: None,
        }
    }

    /// The finding, about a requirement of `module`.
    #[must_use]
    pub(crate) const fn in_module(mut self, module: &'static Module) -> Self {
        self.module = Some(module);
        self
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.rule, self.severity)?;
        if !self.path.is_empty() {
            write!(f, " {}", self.path)?;
        }
        write!(f, ": {}", self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::{PathStep, Rule, Severity, TagPath};
    use dcmkit_dictionary::tags;

    #[test]
    fn rules_are_numbered_once_and_spelled_with_four_digits() {
        // Covers: REQ-VAL-0007
        let numbers: Vec<u16> = Rule::ALL.iter().map(|rule| rule.number()).collect();
        assert!(
            numbers.windows(2).all(|pair| pair[0] < pair[1]),
            "ascending and unique: {numbers:?}"
        );
        for &rule in Rule::ALL {
            assert_eq!(Rule::from_number(rule.number()), Some(rule));
            let text = rule.to_string();
            assert_eq!(text.len(), 5, "{text}");
            assert_eq!(text, format!("V{:04}", rule.number()));
            assert!(
                rule.clause().starts_with("PS3.") || rule == Rule::Truncated,
                "{rule}: {}",
                rule.clause()
            );
        }
        assert_eq!(Rule::from_number(0), None);
        assert_eq!(Rule::NoSopClass.to_string(), "V0001");
    }

    #[test]
    fn the_numbers_are_the_documented_ones() {
        // Covers: REQ-VAL-0007
        // Stored rule ids must keep their meaning: these never change.
        let fixed = [
            (Rule::NoSopClass, 1),
            (Rule::UnknownSopClass, 2),
            (Rule::Truncated, 3),
            (Rule::TypeOneAbsent, 101),
            (Rule::TypeOneEmpty, 102),
            (Rule::TypeTwoAbsent, 103),
            (Rule::UnverifiedCondition, 104),
            (Rule::UnverifiedModuleCondition, 105),
            (Rule::VrMismatch, 201),
            (Rule::VmMismatch, 202),
            (Rule::LengthNotMultiple, 203),
            (Rule::KnownTagAsUn, 204),
            (Rule::RetiredMismatch, 205),
        ];
        assert_eq!(fixed.len(), Rule::ALL.len());
        for (rule, number) in fixed {
            assert_eq!(rule.number(), number, "{rule:?}");
        }
    }

    #[test]
    fn severities_order_by_seriousness() {
        // Covers: REQ-VAL-0007
        let mut severities = vec![Severity::Warning, Severity::Error, Severity::Info];
        severities.sort();
        assert_eq!(
            severities,
            [Severity::Info, Severity::Warning, Severity::Error]
        );
        assert_eq!(Severity::Info.to_string(), "info");
        assert_eq!(Severity::Warning.to_string(), "warning");
    }

    #[test]
    fn paths_display_and_resolve() {
        // Covers: REQ-VAL-0007
        let element = TagPath::element(tags::PATIENT_ID);
        assert_eq!(element.to_string(), "(0010,0020)");
        assert_eq!(element.element_path(), Some((vec![], tags::PATIENT_ID)));

        assert_eq!(TagPath::root().to_string(), "");
        assert_eq!(TagPath::root().element_path(), None);

        let item = TagPath::new(vec![PathStep::item(tags::REFERENCED_STUDY_SEQUENCE, 0)]);
        assert_eq!(item.to_string(), "(0008,1110)[0]");
        assert_eq!(item.element_path(), None, "names an item");

        let gap = TagPath::new(vec![
            PathStep::element(tags::REFERENCED_STUDY_SEQUENCE),
            PathStep::element(tags::REFERENCED_SOP_CLASS_UID),
        ]);
        assert_eq!(gap.element_path(), None, "no item on an inner step");
    }
}
