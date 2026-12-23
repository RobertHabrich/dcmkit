//! Matching a data set against a query, and the response Identifier of a match (PS3.4 §C.2.2.2,
//! §C.4.1.1.3.2).

use std::borrow::Cow;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::iod::query::KeyType;
use crate::object::{
    DataElement, Dataset, SpecificCharacterSet, Value, parse_decimal_string, parse_integer_string,
};

use crate::query::Query;
use crate::query::key::{Key, KeyValue, Matching, is_text, trim, value_size};
use crate::query::temporal::Span;

/// How a [`Query`] matches: the choices PS3.4 §C.2.2.2 leaves to the implementation.
///
/// # Examples
/// ```
/// use dcmkit::query::MatchOptions;
///
/// let literal = MatchOptions::new().with_case_sensitive_person_names(true);
/// assert!(literal.is_case_sensitive_person_names());
/// assert!(!MatchOptions::default().is_case_sensitive_person_names());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct MatchOptions {
    case_sensitive_person_names: bool,
}

impl MatchOptions {
    /// The default options: person names matched regardless of case.
    #[must_use]
    pub const fn new() -> MatchOptions {
        MatchOptions {
            case_sensitive_person_names: false,
        }
    }

    /// Whether Single Value and Wild Card Matching of PN values is case-sensitive, as it is for
    /// every other VR. Off by default: PS3.4 §C.2.2.2.1.1 lets PN matching be insensitive to case,
    /// and §C.2.2.2.4 leaves Wild Card Matching of PN to the implementation.
    ///
    /// Case is ignored by comparing the Unicode lowercase of both sides, which may change the
    /// number of characters a value has (`İ` lowercases to two), and so what a `?` of a pattern
    /// stands for.
    #[must_use]
    pub const fn with_case_sensitive_person_names(mut self, on: bool) -> MatchOptions {
        self.case_sensitive_person_names = on;
        self
    }

    /// Whether PN values are matched case-sensitively.
    #[must_use]
    pub fn is_case_sensitive_person_names(&self) -> bool {
        self.case_sensitive_person_names
    }
}

impl Query {
    /// Whether `dataset` matches every key of the query, with the default [`MatchOptions`].
    ///
    /// See [`matches_with`](Query::matches_with).
    #[must_use]
    pub fn matches(&self, dataset: &Dataset<'_>) -> bool {
        self.matches_with(dataset, MatchOptions::default())
    }

    /// Whether `dataset`, an entity of the query's level with its attributes and those of the
    /// levels above, matches every key of the query (PS3.4 §C.2.2.2), with `options`.
    ///
    /// - An attribute that is absent or zero length matches any key but the Unique Key of a
    ///   level: its value is unknown (PS3.4 §C.2.2.1.2, and §C.2.2.1.3 for an Optional Key matched
    ///   as a Required one). Every entity has a value of each Unique Key (§C.2.2.1.1).
    /// - Of an attribute with several values, one matching value is enough (PS3.4 §C.2.2.3); of a
    ///   binary VR of fixed value size (AT, FD, FL, SL, SS, SV, UL, US, UV), each value of the
    ///   field is one.
    /// - Single Value Matching compares values exactly, case-sensitively, after their
    ///   insignificant spaces are trimmed; except PN, which by default ignores case and the empty
    ///   trailing components and component groups a name may omit (PS3.5 §6.2.1); DA, TM and DT,
    ///   compared by meaning, `"2230"` being `"223000"`, in UTC where both values carry an offset
    ///   from UTC, else as written (§C.2.2.2.1.3); and DS and IS, compared as numbers where both
    ///   parse (§C.2.2.2.1.4). A binary value matches a value of the same bytes; for OB, OD, OF,
    ///   OL, OV, OW and UN, the whole value field.
    /// - An attribute stored as UN is read as the key's VR, its text in the data set's character
    ///   set.
    /// - Range Matching takes a bound to stand for all it covers: `"1030"` ends at 10:30:59.999999
    ///   (§C.2.2.2.5). A value that is no value of its VR matches no range.
    /// - Sequence Matching needs one item of the attribute to match every key of the key's item
    ///   (§C.2.2.2.6).
    ///
    /// Specific Character Set (0008,0005) is not matched (PS3.4 §C.2.2.2): each side's text is
    /// decoded in its own. Neither are Timezone Offset From UTC (0008,0201) and Query/Retrieve
    /// View (0008,0053), which are no keys (PS3.4 §C.4.1.1.3.1): no time is adjusted to an offset
    /// and no view is converted to, which need Extended Negotiation.
    #[must_use]
    pub fn matches_with(&self, dataset: &Dataset<'_>, options: MatchOptions) -> bool {
        self.keys().iter().all(|key| {
            let unique = self
                .model()
                .key(key.tag())
                .is_some_and(|(_, entry)| entry.kind == KeyType::Unique);
            matches_key(key, dataset, unique, options)
        })
    }

    /// The response Identifier of a match of `dataset` (PS3.4 §C.4.1.1.3.2): each key of the
    /// query with the value of `dataset`, zero length where it has none; for a sequence key with
    /// keys, the items of `dataset`'s sequence that match them, each with only the attributes
    /// those keys ask for, and for one without keys the whole sequence; Query/Retrieve Level
    /// (0008,0052); and `dataset`'s Specific Character Set (0008,0005), if it has one, in which
    /// the values copied are encoded (an item with a set of its own keeps it too).
    ///
    /// If the query has a Timezone Offset From UTC (0008,0201), the response has `dataset`'s, in
    /// which its times are, if it has one with a value; never an empty one (PS3.4 §C.4.1.1.3.2:
    /// "it shall not be sent with a zero-length value"). If the query has a Query/Retrieve View
    /// (0008,0053), the response has that view, the one the SCP answers in, as it has the query's
    /// level; a stored instance holds none.
    ///
    /// It does not check that `dataset` matches: call [`matches`](Query::matches) first. The
    /// items of a sequence are matched with the default [`MatchOptions`]; see
    /// [`response_with`](Query::response_with).
    #[must_use]
    pub fn response<'a>(&self, dataset: &Dataset<'a>) -> Dataset<'a> {
        self.response_with(dataset, MatchOptions::default())
    }

    /// [`response`](Query::response), matching the items of a sequence with `options`.
    #[must_use]
    pub fn response_with<'a>(&self, dataset: &Dataset<'a>, options: MatchOptions) -> Dataset<'a> {
        let mut response = Dataset::new();
        if let Some(set) = dataset.get(tags::SPECIFIC_CHARACTER_SET) {
            response.insert(set.clone());
        }
        response.insert(code_string(
            tags::QUERY_RETRIEVE_LEVEL,
            self.level().as_str(),
        ));
        if self.timezone_offset().is_some()
            && let Some(offset) = dataset.get(tags::TIMEZONE_OFFSET_FROM_UTC)
            && offset.value_len() > 0
        {
            response.insert(offset.clone());
        }
        if let Some(view) = self.view() {
            response.insert(code_string(tags::QUERY_RETRIEVE_VIEW, view.as_str()));
        }
        fill_response(&mut response, self.keys(), dataset, options);
        response
    }
}

/// A CS element of `tag` holding `value`, padded to even length.
fn code_string(tag: Tag, value: &str) -> DataElement<'static> {
    let mut field = value.as_bytes().to_vec();
    if !field.len().is_multiple_of(2) {
        field.push(b' ');
    }
    DataElement::bytes(tag, Vr::Cs, field)
}

/// Adds to `response` the element of each of `keys` from `dataset`.
fn fill_response<'a>(
    response: &mut Dataset<'a>,
    keys: &[Key],
    dataset: &Dataset<'a>,
    options: MatchOptions,
) {
    for key in keys {
        let element = dataset.get(key.tag());
        let item_keys = match key.matching() {
            Matching::Sequence(item_keys) if !item_keys.is_empty() => Some(item_keys),
            _ => None,
        };
        let out = match (element, item_keys) {
            (None, _) if key.vr() == Vr::Sq => DataElement::sequence(key.tag(), Vec::new()),
            (None, _) => DataElement::bytes(key.tag(), key.vr(), Vec::new()),
            (Some(element), Some(item_keys)) => {
                let items = element
                    .items()
                    .unwrap_or_default()
                    .iter()
                    .filter(|item| matches_item(item_keys, item, options))
                    .map(|item| {
                        let mut out = Dataset::inheriting(item.character_set());
                        if let Some(set) = item.get(tags::SPECIFIC_CHARACTER_SET) {
                            out.insert(set.clone());
                        }
                        fill_response(&mut out, item_keys, item, options);
                        out
                    })
                    .collect();
                DataElement::sequence(key.tag(), items)
            }
            (Some(element), None) => element.clone(),
        };
        response.insert(out);
    }
}

/// Whether `item` matches every one of `keys`, the keys of a sequence key's item.
fn matches_item(keys: &[Key], item: &Dataset<'_>, options: MatchOptions) -> bool {
    keys.iter()
        .all(|key| matches_key(key, item, false, options))
}

/// Whether `dataset` matches `key`; `unique` if the key is the Unique Key of a level, which an
/// absent or empty attribute does not match.
fn matches_key(key: &Key, dataset: &Dataset<'_>, unique: bool, options: MatchOptions) -> bool {
    let unknown = !unique;
    let element = match dataset.get(key.tag()) {
        Some(element)
            if element.value_len() > 0 || element.items().is_some_and(|i| !i.is_empty()) =>
        {
            element
        }
        _ => return matches!(key.matching(), Matching::Universal) || unknown,
    };
    match key.matching() {
        Matching::Universal => true,
        Matching::Sequence(item_keys) => {
            item_keys.is_empty()
                || element
                    .items()
                    .unwrap_or_default()
                    .iter()
                    .any(|item| matches_item(item_keys, item, options))
        }
        Matching::Single(KeyValue::Binary(bytes)) => {
            let Some(field) = element.value_bytes() else {
                return false;
            };
            match value_size(key.vr()) {
                Some(size) => field
                    .chunks_exact(size)
                    .any(|value| value == bytes.as_slice()),
                None => field == bytes.as_slice(),
            }
        }
        matching => {
            let Some(values) = values(element, key.vr(), dataset.character_set()) else {
                return false;
            };
            if values.is_empty() {
                return unknown;
            }
            values
                .iter()
                .any(|value| matches_value(key.vr(), matching, value, options))
        }
    }
}

/// The values of `element`, a character-string element, decoded in `charset`; one stored as UN
/// read as `key_vr`, the VR of the key it is matched against, if that holds text. `None` if they
/// do not decode, or the element holds no text.
fn values(
    element: &DataElement<'_>,
    key_vr: Vr,
    charset: SpecificCharacterSet,
) -> Option<Vec<String>> {
    let Value::Bytes(bytes) = &element.value else {
        return None;
    };
    let owned = |values: Vec<Cow<'_, str>>| values.into_iter().map(Cow::into_owned).collect();
    if element.vr == Vr::Un && is_text(key_vr) {
        let read_as = DataElement::bytes(element.tag, key_vr, bytes.as_ref());
        read_as.strings_in(charset).ok().map(owned)
    } else {
        element.strings_in(charset).ok().map(owned)
    }
}

/// Whether one value of the entity's attribute, of `vr`, matches `matching`.
fn matches_value(vr: Vr, matching: &Matching, value: &str, options: MatchOptions) -> bool {
    let fold = vr == Vr::Pn && !options.case_sensitive_person_names;
    match matching {
        Matching::Single(KeyValue::Text(key)) => matches_single(vr, key, value, fold),
        Matching::UidList(uids) => {
            let value = trim(Vr::Ui, value);
            uids.iter().any(|uid| uid.as_str() == value)
        }
        Matching::WildCard(pattern) => {
            let named;
            let value = if vr == Vr::Pn {
                named = person_name(value);
                named.as_str()
            } else {
                trim(vr, value)
            };
            if fold {
                wild_card(&pattern.to_lowercase(), &value.to_lowercase())
            } else {
                wild_card(pattern, value)
            }
        }
        Matching::Range { from, to } => {
            let Ok(value) = Span::parse(vr, value) else {
                return false;
            };
            let bound = |text: &Option<String>| text.as_deref().map(|t| Span::parse(vr, t));
            let from_ok = match bound(from) {
                None => true,
                Some(Ok(from)) => value.not_before(from),
                Some(Err(_)) => false,
            };
            let to_ok = match bound(to) {
                None => true,
                Some(Ok(to)) => value.not_after(to),
                Some(Err(_)) => false,
            };
            from_ok && to_ok
        }
        Matching::Universal | Matching::Single(KeyValue::Binary(_)) | Matching::Sequence(_) => {
            false
        }
    }
}

/// Single Value Matching of the text `key` against `value`, of `vr` (PS3.4 §C.2.2.2.1); `fold`
/// to ignore the case of a PN.
fn matches_single(vr: Vr, key: &str, value: &str, fold: bool) -> bool {
    let value = trim(vr, value);
    match vr {
        Vr::Da | Vr::Tm | Vr::Dt => match (Span::parse(vr, key), Span::parse(vr, value)) {
            (Ok(key), Ok(value)) => key.same(value),
            _ => key == value,
        },
        Vr::Ds => match (parse_decimal_string(key), parse_decimal_string(value)) {
            #[allow(
                clippy::float_cmp,
                reason = "equal numbers, -0 being 0 (PS3.4 §C.2.2.2.1.4)"
            )]
            (Ok(key), Ok(value)) => key == value,
            _ => key == value,
        },
        Vr::Is => match (parse_integer_string(key), parse_integer_string(value)) {
            (Ok(key), Ok(value)) => key == value,
            _ => key == value,
        },
        Vr::Pn => {
            let (key, value) = (person_name(key), person_name(value));
            if fold {
                key.to_lowercase() == value.to_lowercase()
            } else {
                key == value
            }
        }
        _ => key == value,
    }
}

/// A PN value without the empty trailing components of each component group, nor the empty
/// trailing groups, which a name may omit (PS3.5 §6.2.1), nor the spaces at its ends.
fn person_name(value: &str) -> String {
    let groups: Vec<&str> = value
        .trim_matches(' ')
        .split('=')
        .map(|group| group.trim_end_matches([' ', '^']))
        .collect();
    let used = groups
        .iter()
        .rposition(|group| !group.is_empty())
        .map_or(0, |last| last + 1);
    groups[..used].join("=")
}

/// Whether `text` matches `pattern`, where `*` matches any run of characters, none included, and
/// `?` any one character (PS3.4 §C.2.2.2.4). Runs in time proportional to the product of their
/// lengths at most.
pub(in crate::query) fn wild_card(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    // The last `*` seen, and the position in `text` it is taken to have matched up to.
    let mut star: Option<(usize, usize)> = None;
    while let Some(&c) = text.get(t) {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(&k) if k == '?' || k == c => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((at, upto)) => {
                    p = at + 1;
                    t = upto + 1;
                    star = Some((at, upto + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .unwrap_or_default()
        .iter()
        .all(|&k| k == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wild_cards_match_runs_and_single_characters() {
        assert!(wild_card("*", ""));
        assert!(wild_card("DOE*", "DOE^JOHN"));
        assert!(wild_card("D?E*", "DOE"));
        assert!(!wild_card("D?E", "DE"));
        assert!(wild_card("*JOHN", "DOE^JOHN"));
        assert!(wild_card("*O*N*", "DOE^JOHN"));
        assert!(!wild_card("*X*", "DOE^JOHN"));
        assert!(wild_card("a*b*c", "aXbYbZc"));
        assert!(!wild_card("a*b*c", "aXbYbZ"));
        assert!(wild_card("王*", "王^小東"));
        assert!(wild_card("?^小東", "王^小東"), "a character, not a byte");
    }

    #[test]
    fn person_names_drop_empty_trailing_components() {
        assert_eq!(person_name("Doe^John^^^"), "Doe^John");
        assert_eq!(person_name(" Doe^John== "), "Doe^John");
        assert_eq!(
            person_name("Wang^XiaoDong=王^小東"),
            "Wang^XiaoDong=王^小東"
        );
        assert_eq!(person_name("=王^小東"), "=王^小東");
    }
}
