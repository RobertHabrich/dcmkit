use std::fmt;

/// What a de-identifier does to an attribute: one action code of PS3.15 Table E.1-1a, as Table
/// E.1-1 assigns it for the Basic Profile or an option.
///
/// The combined codes (`Z/D`, `X/Z`, …) stay combined: which of their actions applies depends on
/// the attribute's type in the IOD of the instance (Type 1, 2 or 3, PS3.5 §7.4), which the table
/// does not know.
///
/// Per PS3.15 §E.1.1, the actions apply to Sequence and non-Sequence attributes alike; for a
/// Sequence, to the Sequence and all of its contents.
///
/// # Examples
/// ```
/// use dcmkit::deid::Action;
///
/// assert_eq!(Action::RemoveOrZeroOrUid.code(), "X/Z/U*");
/// assert_eq!(Action::Zero.to_string(), "Z");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Action {
    /// `D`: replace with a non-zero length value that may be a dummy value and consistent with
    /// the VR.
    Dummy,
    /// `Z`: replace with a zero length value, or a non-zero length value that may be a dummy
    /// value and consistent with the VR.
    Zero,
    /// `X`: remove the attribute, and if it is a Sequence, all its Items and their contained
    /// attributes.
    Remove,
    /// `K`: keep (unchanged for non-Sequence attributes, cleaned for Sequences).
    Keep,
    /// `C`: clean, that is replace with values of similar meaning known not to contain
    /// identifying information and consistent with the VR.
    Clean,
    /// `U`: replace with a non-zero length UID that is internally consistent within a set of
    /// Instances.
    Uid,
    /// `Z/D`: `Z` unless `D` is required to maintain IOD conformance (Type 2 versus Type 1).
    ZeroOrDummy,
    /// `X/Z`: `X` unless `Z` is required to maintain IOD conformance (Type 3 versus Type 2).
    RemoveOrZero,
    /// `X/D`: `X` unless `D` is required to maintain IOD conformance (Type 3 versus Type 1).
    RemoveOrDummy,
    /// `X/Z/D`: `X` unless `Z` or `D` is required to maintain IOD conformance (Type 3 versus
    /// Type 2 versus Type 1).
    RemoveOrZeroOrDummy,
    /// `X/Z/U*`: `X` unless `Z` or replacement of contained instance UIDs (`U`) is required to
    /// maintain IOD conformance (Type 3 versus Type 2 versus Type 1 sequences containing UID
    /// references).
    RemoveOrZeroOrUid,
}

impl Action {
    /// The action code exactly as PS3.15 Table E.1-1a writes it, e.g. `"X/Z/U*"`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Action::Dummy => "D",
            Action::Zero => "Z",
            Action::Remove => "X",
            Action::Keep => "K",
            Action::Clean => "C",
            Action::Uid => "U",
            Action::ZeroOrDummy => "Z/D",
            Action::RemoveOrZero => "X/Z",
            Action::RemoveOrDummy => "X/D",
            Action::RemoveOrZeroOrDummy => "X/Z/D",
            Action::RemoveOrZeroOrUid => "X/Z/U*",
        }
    }
}

impl fmt::Display for Action {
    /// Writes the [`Action::code`].
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}
