//! A key of a query: its tag, VR and kind of matching (PS3.4 §C.2.2.2).

use crate::core::{CharacterRepertoire, Tag, Uid, Vr};
use crate::dictionary::tags;

use crate::query::error::{QueryError, ValueProblem};
use crate::query::temporal::Span;

/// A key of a query: an attribute, with the matching asked for on it.
///
/// A key is valid by construction: [`Key::new`] refuses a kind of matching the VR does not allow
/// and a value that does not fit its kind, and normalizes what an Identifier cannot tell apart, so
/// that a key written to an Identifier reads back as itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    tag: Tag,
    vr: Vr,
    matching: Matching,
}

/// The kind of matching a key asks for, with its value (PS3.4 §C.2.2.2.1 to §C.2.2.2.6).
///
/// Text is held decoded: an Identifier's Specific Character Set (0008,0005) tells how it is
/// encoded there, and is not part of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Matching {
    /// Universal Matching (PS3.4 §C.2.2.2.3): a zero-length value, which every entity matches;
    /// it asks for the attribute's value to be returned. For a sequence, a sequence of no items.
    Universal,
    /// Single Value Matching (PS3.4 §C.2.2.2.1): one value, without the wild card characters of
    /// the VRs that allow them and without the `-` of a range for DA, TM and DT; for a binary VR,
    /// the whole value field.
    Single(KeyValue),
    /// List of UID Matching (PS3.4 §C.2.2.2.2): two or more UIDs, any of which may match; only
    /// for UI.
    UidList(Vec<Uid>),
    /// Wild Card Matching (PS3.4 §C.2.2.2.4): a pattern with `*`, any run of characters, and `?`,
    /// any one character; only for AE, CS, LO, LT, PN, SH, ST, UC, UR and UT.
    WildCard(String),
    /// Range Matching (PS3.4 §C.2.2.2.5): from a date, time or date-time to another, inclusive,
    /// either open; only for DA, TM and DT. The bounds are values of the key's VR.
    Range {
        /// The first value of the range, or `None` for every value up to `to`.
        from: Option<String>,
        /// The last value of the range, or `None` for every value from `from` on.
        to: Option<String>,
    },
    /// Sequence Matching (PS3.4 §C.2.2.2.6): the keys of the one item of a sequence key, which one
    /// item of the entity's sequence must match all of. With no keys, every entity matches, and
    /// its whole sequence is asked for.
    Sequence(Vec<Key>),
}

/// The value of [`Matching::Single`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a value is characters or binary, by its VR (PS3.5 Table 6.2-1)"
)]
pub enum KeyValue {
    /// One value of a character-string VR, decoded, its insignificant spaces trimmed.
    Text(String),
    /// One value of a binary VR of fixed value size (AT, FD, FL, SL, SS, SV, UL, US, UV), or the
    /// value field of OB, OD, OF, OL, OV, OW or UN, in little-endian byte order, as a data set
    /// holds it.
    Binary(Vec<u8>),
}

/// The kinds of [`Matching`], without their values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MatchingKind {
    /// [`Matching::Universal`].
    Universal,
    /// [`Matching::Single`].
    Single,
    /// [`Matching::UidList`].
    UidList,
    /// [`Matching::WildCard`].
    WildCard,
    /// [`Matching::Range`].
    Range,
    /// [`Matching::Sequence`].
    Sequence,
}

impl MatchingKind {
    /// The kind's name as PS3.4 §C.2.2.2 words it: `"Single Value"`, `"Wild Card"`, ….
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            MatchingKind::Universal => "Universal",
            MatchingKind::Single => "Single Value",
            MatchingKind::UidList => "List of UID",
            MatchingKind::WildCard => "Wild Card",
            MatchingKind::Range => "Range",
            MatchingKind::Sequence => "Sequence",
        }
    }
}

impl Matching {
    /// The kind of matching.
    #[must_use]
    pub fn kind(&self) -> MatchingKind {
        match self {
            Matching::Universal => MatchingKind::Universal,
            Matching::Single(_) => MatchingKind::Single,
            Matching::UidList(_) => MatchingKind::UidList,
            Matching::WildCard(_) => MatchingKind::WildCard,
            Matching::Range { .. } => MatchingKind::Range,
            Matching::Sequence(_) => MatchingKind::Sequence,
        }
    }
}

impl Key {
    /// A key of `tag` and `vr` asking for `matching`.
    ///
    /// Normalizes what an Identifier cannot tell apart: the leading and trailing spaces of a
    /// value and of a range's bounds (the leading ones of LT, ST and UT are kept, being
    /// significant there), an empty bound of a range (none), and the order of a sequence's keys
    /// (by tag).
    ///
    /// # Errors
    /// [`QueryError::NotAKey`] for Specific Character Set (0008,0005), Query/Retrieve Level
    /// (0008,0052), Timezone Offset From UTC (0008,0201), Query/Retrieve View (0008,0053), a
    /// Group Length and the tags of group FFFE; [`QueryError::MatchingNotAllowed`]
    /// for a kind of matching the VR does not allow; [`QueryError::InvalidValue`] for a value that
    /// does not fit the kind of matching, as [`ValueProblem`] tells.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::query::{Key, Matching, QueryError};
    ///
    /// let name = Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard(" DOE^* ".into()))?;
    /// assert_eq!(name.matching(), &Matching::WildCard("DOE^*".into()));
    ///
    /// let range = Matching::Range { from: Some("20240101".into()), to: None };
    /// assert!(matches!(
    ///     Key::new(tags::PATIENT_NAME, Vr::Pn, range),
    ///     Err(QueryError::MatchingNotAllowed { .. })
    /// ));
    /// # Ok::<(), QueryError>(())
    /// ```
    pub fn new(tag: Tag, vr: Vr, matching: Matching) -> Result<Key, QueryError> {
        if !is_key_tag(tag) {
            return Err(QueryError::NotAKey { tag });
        }
        let matching = normalize(tag, vr, matching)?;
        Ok(Key { tag, vr, matching })
    }

    /// A key of `tag` and `vr` with Universal Matching, which asks for the attribute's value.
    ///
    /// # Errors
    /// [`QueryError::NotAKey`], as for [`Key::new`].
    pub fn universal(tag: Tag, vr: Vr) -> Result<Key, QueryError> {
        Key::new(tag, vr, Matching::Universal)
    }

    /// The key's tag.
    #[must_use]
    pub fn tag(&self) -> Tag {
        self.tag
    }

    /// The key's VR.
    #[must_use]
    pub fn vr(&self) -> Vr {
        self.vr
    }

    /// The matching the key asks for.
    #[must_use]
    pub fn matching(&self) -> &Matching {
        &self.matching
    }
}

/// Whether `tag` may be a key: not one a query holds apart from its keys, nor a Group Length,
/// nor an item or delimitation tag.
pub(in crate::query) fn is_key_tag(tag: Tag) -> bool {
    tag != tags::SPECIFIC_CHARACTER_SET
        && tag != tags::QUERY_RETRIEVE_LEVEL
        && tag != tags::TIMEZONE_OFFSET_FROM_UTC
        && tag != tags::QUERY_RETRIEVE_VIEW
        && !tag.is_group_length()
        && tag.group != 0xFFFE
}

/// Whether Wild Card Matching is defined for `vr` (PS3.4 §C.2.2.2.4).
pub(in crate::query) fn allows_wild_card(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::Ae | Vr::Cs | Vr::Lo | Vr::Lt | Vr::Pn | Vr::Sh | Vr::St | Vr::Uc | Vr::Ur | Vr::Ut
    )
}

/// Whether Range Matching is defined for `vr` (PS3.4 §C.2.2.2.5).
pub(in crate::query) fn is_temporal(vr: Vr) -> bool {
    matches!(vr, Vr::Da | Vr::Tm | Vr::Dt)
}

/// The size in bytes of one value of `vr`, a binary VR whose values have a fixed size (PS3.5
/// Table 6.2-1): AT, FL, SL and UL 4; SS and US 2; FD, SV and UV 8. `None` for any other VR,
/// whose value field is matched whole.
pub(in crate::query) fn value_size(vr: Vr) -> Option<usize> {
    match vr {
        Vr::Ss | Vr::Us => Some(2),
        Vr::At | Vr::Fl | Vr::Sl | Vr::Ul => Some(4),
        Vr::Fd | Vr::Sv | Vr::Uv => Some(8),
        _ => None,
    }
}

/// Whether `vr` holds character strings.
pub(in crate::query) fn is_text(vr: Vr) -> bool {
    !matches!(vr.repertoire(), CharacterRepertoire::NotApplicable)
}

/// `text` without its insignificant spaces (PS3.5 Table 6.2-1): trailing ones for LT, ST and UT,
/// where leading spaces are significant; leading and trailing ones for the other VRs, and for UI
/// the NULs that pad it as well.
pub(in crate::query) fn trim(vr: Vr, text: &str) -> &str {
    match vr {
        Vr::Lt | Vr::St | Vr::Ut => text.trim_end_matches(' '),
        Vr::Ui => text.trim_matches([' ', '\0']),
        _ => text.trim_matches(' '),
    }
}

fn invalid(tag: Tag, problem: ValueProblem) -> QueryError {
    QueryError::InvalidValue { tag, problem }
}

fn not_allowed(tag: Tag, vr: Vr, matching: &Matching) -> QueryError {
    QueryError::MatchingNotAllowed {
        tag,
        vr,
        matching: matching.kind(),
    }
}

/// `matching`, checked against `vr` and normalized as [`Key::new`] says.
fn normalize(tag: Tag, vr: Vr, matching: Matching) -> Result<Matching, QueryError> {
    if vr == Vr::Sq && !matches!(matching, Matching::Universal | Matching::Sequence(_)) {
        return Err(not_allowed(tag, vr, &matching));
    }
    match matching {
        Matching::Universal => Ok(Matching::Universal),
        Matching::Single(KeyValue::Text(text)) => {
            if !is_text(vr) {
                return Err(invalid(tag, ValueProblem::WrongKind));
            }
            let value = trim(vr, &text);
            check_single(tag, vr, value)?;
            Ok(Matching::Single(KeyValue::Text(value.to_owned())))
        }
        Matching::Single(KeyValue::Binary(bytes)) => {
            check_binary(tag, vr, &bytes)?;
            Ok(Matching::Single(KeyValue::Binary(bytes)))
        }
        Matching::UidList(uids) => {
            if vr != Vr::Ui {
                return Err(not_allowed(tag, vr, &Matching::UidList(uids)));
            }
            if uids.len() < 2 {
                return Err(invalid(tag, ValueProblem::ShortUidList));
            }
            Ok(Matching::UidList(uids))
        }
        Matching::WildCard(pattern) => {
            if !allows_wild_card(vr) {
                return Err(not_allowed(tag, vr, &Matching::WildCard(pattern)));
            }
            let value = trim(vr, &pattern);
            if value.is_empty() {
                return Err(invalid(tag, ValueProblem::Empty));
            }
            if !value.contains(['*', '?']) {
                return Err(invalid(tag, ValueProblem::NoWildCard));
            }
            if vr.is_backslash_delimited() && value.contains('\\') {
                return Err(invalid(tag, ValueProblem::Delimiter));
            }
            Ok(Matching::WildCard(value.to_owned()))
        }
        Matching::Range { from, to } => {
            if !is_temporal(vr) {
                return Err(not_allowed(tag, vr, &Matching::Range { from, to }));
            }
            let bound = |text: Option<String>| -> Result<Option<(String, Span)>, QueryError> {
                let Some(text) = text else { return Ok(None) };
                let text = trim(vr, &text);
                if text.is_empty() {
                    return Ok(None);
                }
                let span =
                    Span::parse(vr, text).map_err(|e| invalid(tag, ValueProblem::Temporal(e)))?;
                Ok(Some((text.to_owned(), span)))
            };
            let from = bound(from)?;
            let to = bound(to)?;
            if let (Some((_, first)), Some((_, last))) = (&from, &to)
                && first.after(*last)
            {
                return Err(invalid(tag, ValueProblem::ReversedRange));
            }
            let from = from.map(|(text, _)| text);
            let to = to.map(|(text, _)| text);
            if from.is_none() && to.is_none() {
                return Err(invalid(tag, ValueProblem::OpenRange));
            }
            // A bound with a '-' of its own (a DT's negative offset) must still split back to
            // these bounds.
            let written = format!(
                "{}-{}",
                from.as_deref().unwrap_or_default(),
                to.as_deref().unwrap_or_default()
            );
            if split_range(vr, &written) != Some((from.clone(), to.clone())) {
                return Err(invalid(tag, ValueProblem::Range));
            }
            Ok(Matching::Range { from, to })
        }
        Matching::Sequence(mut keys) => {
            if vr != Vr::Sq {
                return Err(not_allowed(tag, vr, &Matching::Sequence(keys)));
            }
            keys.sort_by_key(Key::tag);
            if let Some(pair) = keys.windows(2).find(|pair| pair[0].tag == pair[1].tag) {
                return Err(invalid(tag, ValueProblem::DuplicateKey(pair[0].tag)));
            }
            Ok(Matching::Sequence(keys))
        }
    }
}

/// Checks `bytes` as the value of Single Value Matching of `vr`, a binary VR: one value of a VR of
/// fixed value size, else a value field of even length.
fn check_binary(tag: Tag, vr: Vr, bytes: &[u8]) -> Result<(), QueryError> {
    if is_text(vr) {
        return Err(invalid(tag, ValueProblem::WrongKind));
    }
    if bytes.is_empty() {
        return Err(invalid(tag, ValueProblem::Empty));
    }
    if !bytes.len().is_multiple_of(2) {
        return Err(invalid(tag, ValueProblem::OddLength));
    }
    match value_size(vr) {
        Some(size) if bytes.len() > size => Err(invalid(tag, ValueProblem::MultipleValues)),
        Some(size) if bytes.len() < size => Err(invalid(tag, ValueProblem::PartialValue)),
        _ => Ok(()),
    }
}

/// Checks `value`, trimmed, as the value of Single Value Matching of `vr`, a character-string VR.
fn check_single(tag: Tag, vr: Vr, value: &str) -> Result<(), QueryError> {
    if value.is_empty() {
        return Err(invalid(tag, ValueProblem::Empty));
    }
    if vr.is_backslash_delimited() && value.contains('\\') {
        return Err(invalid(tag, ValueProblem::Delimiter));
    }
    if allows_wild_card(vr) && value.contains(['*', '?']) {
        return Err(invalid(tag, ValueProblem::WildCardCharacter));
    }
    if is_temporal(vr) {
        if value.contains('-') {
            return Err(invalid(tag, ValueProblem::RangeCharacter));
        }
        Span::parse(vr, value).map_err(|e| invalid(tag, ValueProblem::Temporal(e)))?;
    }
    if vr == Vr::Ui {
        Uid::new(value).map_err(|e| invalid(tag, ValueProblem::Uid(e)))?;
    }
    Ok(())
}

/// The bounds of the range `text` of `vr` writes, if it splits at a `-` into them in exactly one
/// way: each side empty or a value of `vr` (trimmed), not both empty.
pub(in crate::query) fn split_range(
    vr: Vr,
    text: &str,
) -> Option<(Option<String>, Option<String>)> {
    let side = |part: &str| -> Option<Option<String>> {
        let part = trim(vr, part);
        if part.is_empty() {
            Some(None)
        } else {
            Span::parse(vr, part).ok().map(|_| Some(part.to_owned()))
        }
    };
    let mut found = None;
    for (at, _) in text.match_indices('-') {
        let (Some(from), Some(to)) = (side(&text[..at]), side(&text[at + 1..])) else {
            continue;
        };
        if from.is_none() && to.is_none() {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some((from, to));
    }
    found
}
