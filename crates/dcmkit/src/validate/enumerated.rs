//! Enumerated Values and Defined Terms (REQ-VAL-0006; PS3.5 §6.3), as the module and macro
//! tables of PS3.3 give them ([`ValueSet`]).
//!
//! The presence walk ([`presence`](crate::validate::presence)) calls [`breaches`] for each attribute of a
//! checked module that is in the data set and has value lists in its row; nothing is checked
//! without an IOD. Each value of a multi-valued element is compared with the lists for its
//! position ([`ValueSet::applies_to`]): a value none of the Enumerated Values of a list is
//! [`Rule::NotEnumeratedValue`], an error; one none of the Defined Terms,
//! [`Rule::NotDefinedTerm`], a warning, since implementers may extend Defined Terms.
//!
//! How a value is compared with the terms, by the VR it is encoded with:
//! - a character string exactly, case and all, without its padding (PS3.5 §6.3): trailing
//!   spaces, and for AE, CS, LO and SH leading spaces too, which PS3.5 Table 6.2-1 calls
//!   padding or not significant; NULL padding is stripped as well ([`Rule::LegacyForm`] reports
//!   it). The bytes are compared: the terms are
//!   ASCII, which every character set this library decodes encodes as ASCII;
//! - a number by its value (PS3.5 §6.3): US, SS, UL, SL, UV, SV, FL and FD as read, IS and DS
//!   parsed, against terms written in decimal or in hexadecimal with a trailing `H`
//!   (`0001H`), so that `"001"` or `"1.0"` is the term `1`.
//!
//! Not compared: an empty value; a value that does not parse as its VR's number (the value
//! format rules report it); an element whose VR is none of those the dictionary gives its tag
//! ([`Rule::VrMismatch`] reports it), nor a list with a term that is no number of a numeric VR;
//! a value left unread (deferred).

use std::fmt::Write as _;

use crate::core::{CharacterRepertoire, Tag, Vr};
use crate::iod::{ValueKind, ValueSet};
use crate::object::{DataElement, Value, parse_decimal_string, parse_integer_string, split_values};

use crate::validate::finding::Rule;

/// How many terms of a list a message shows.
const SHOWN_TERMS: usize = 12;

/// How much of a value a message shows, in bytes.
const SHOWN: usize = 64;

/// The first breach of a rule by an element's values, and how many values breach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::validate) struct Breach {
    /// [`Rule::NotEnumeratedValue`] or [`Rule::NotDefinedTerm`].
    pub(in crate::validate) rule: Rule,
    /// What the first value breaching the rule is not: `value 2 "XX" is none of the Defined
    /// Terms for Value 2 of {owner}: A, B`, without the element's name.
    pub(in crate::validate) message: String,
    /// How many values breach the rule, the first included.
    pub(in crate::validate) count: usize,
}

/// One value of an element, to compare with the terms.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Item<'b> {
    /// A character string, without its padding.
    Text(&'b [u8]),
    /// An integer.
    Integer(i128),
    /// A real number.
    Real(f64),
}

impl Item<'_> {
    /// Whether the value is `term` (see the module documentation); `None` when the term cannot
    /// be read as a value of this kind.
    fn is(self, term: &str) -> Option<bool> {
        match self {
            Self::Text(value) => Some(value == term.as_bytes()),
            Self::Integer(value) => parse_integer_term(term).map(|t| t == value),
            #[allow(
                clippy::float_cmp,
                reason = "a value equals a term of PS3.3 exactly, as PS3.5 §6.3 has it"
            )]
            Self::Real(value) => parse_real_term(term).map(|t| t == value),
        }
    }

    /// The value for a message.
    fn show(self) -> String {
        match self {
            Self::Text(value) => {
                let mut shown = String::new();
                for &byte in value.iter().take(SHOWN) {
                    if byte == b' ' || byte.is_ascii_graphic() {
                        shown.push(char::from(byte));
                    } else {
                        // Writing to a `String` cannot fail.
                        let _ = write!(shown, "\\x{byte:02X}");
                    }
                }
                if value.len() > SHOWN {
                    shown.push('…');
                }
                format!("\"{shown}\"")
            }
            Self::Integer(value) => value.to_string(),
            Self::Real(value) => value.to_string(),
        }
    }
}

/// The breaches of `lists`, the value lists of the module or macro `owner` (named for the
/// message, e.g. `the CT Image Module (PS3.3 §C.8.2.1)`), by the values of `element`, whose tag
/// is `tag`: at most one per rule, ordered by rule.
pub(in crate::validate) fn breaches(
    tag: Tag,
    element: &DataElement<'_>,
    lists: &[ValueSet],
    owner: &str,
) -> Vec<Breach> {
    if lists.is_empty() {
        return Vec::new();
    }
    let known = crate::dictionary::get(tag).is_some_and(|entry| entry.vrs.contains(&element.vr));
    if !known {
        return Vec::new();
    }
    let Some(values) = items(element) else {
        return Vec::new();
    };
    let many = values.len() > 1;
    let mut out: Vec<Breach> = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let Some(value) = *value else {
            continue;
        };
        let position = index + 1;
        // The rules this value breaches, each once, with the first list it breaches.
        let mut broken: Vec<(Rule, &ValueSet)> = Vec::new();
        for list in lists.iter().filter(|list| list.applies_to(position)) {
            let found: Option<Vec<bool>> = list.terms.iter().map(|term| value.is(term)).collect();
            let Some(found) = found else {
                // A term that is no value of the element's kind: not this list's business.
                continue;
            };
            if found.contains(&true) {
                continue;
            }
            let rule = match list.kind {
                ValueKind::Defined => Rule::NotDefinedTerm,
                _ => Rule::NotEnumeratedValue,
            };
            if !broken.iter().any(|(r, _)| *r == rule) {
                broken.push((rule, list));
            }
        }
        for (rule, list) in broken {
            if let Some(breach) = out.iter_mut().find(|b| b.rule == rule) {
                breach.count += 1;
            } else {
                out.push(Breach {
                    rule,
                    message: message(value, position, many, list, owner),
                    count: 1,
                });
            }
        }
    }
    out.sort_by_key(|breach| breach.rule);
    out
}

/// The values of `element` that are compared, by position (`None` for an empty value, or one
/// that does not parse as its VR's number); `None` for a VR whose values are not compared, or
/// a value that cannot be read.
fn items<'e>(element: &'e DataElement<'_>) -> Option<Vec<Option<Item<'e>>>> {
    let Value::Bytes(bytes) = &element.value else {
        return None;
    };
    let vr = element.vr;
    let integers = |values: Vec<i128>| values.into_iter().map(|v| Some(Item::Integer(v))).collect();
    let reals = |values: Vec<f64>| values.into_iter().map(|v| Some(Item::Real(v))).collect();
    let list = match vr {
        Vr::Us => integers(element.as_u16s().ok()?.iter().map(|&v| v.into()).collect()),
        Vr::Ss => integers(element.as_i16s().ok()?.iter().map(|&v| v.into()).collect()),
        Vr::Ul => integers(element.as_u32s().ok()?.iter().map(|&v| v.into()).collect()),
        Vr::Sl => integers(element.as_i32s().ok()?.iter().map(|&v| v.into()).collect()),
        Vr::Uv => integers(element.as_u64s().ok()?.iter().map(|&v| v.into()).collect()),
        Vr::Sv => integers(element.as_i64s().ok()?.iter().map(|&v| v.into()).collect()),
        Vr::Fl => reals(element.as_f32s().ok()?.iter().map(|&v| v.into()).collect()),
        Vr::Fd => reals(element.as_f64s().ok()?.to_vec()),
        _ if vr.repertoire() == CharacterRepertoire::NotApplicable => return None,
        _ => {
            // NULL padding, which only UI has by the standard, is stripped as padding too.
            let end = bytes
                .iter()
                .rposition(|&byte| byte != 0 && byte != b' ')
                .map_or(0, |at| at + 1);
            let field = bytes.get(..end).unwrap_or(bytes);
            let values = split_values(vr, field)?;
            values
                .into_iter()
                .map(|value| text_item(vr, value))
                .collect()
        }
    };
    Some(list)
}

/// One value of a character string VR to compare: IS and DS parsed; AE, CS, LO and SH without
/// their leading spaces, which PS3.5 Table 6.2-1 calls padding or not significant; the others as
/// they are, their trailing padding already stripped (LT, ST and UT: leading spaces are
/// significant).
fn text_item(vr: Vr, value: &[u8]) -> Option<Item<'_>> {
    if value.is_empty() {
        return None;
    }
    match vr {
        Vr::Is => {
            let text = std::str::from_utf8(value).ok()?;
            parse_integer_string(text)
                .ok()
                .map(|v| Item::Integer(v.into()))
        }
        Vr::Ds => {
            let text = std::str::from_utf8(value).ok()?;
            parse_decimal_string(text).ok().map(Item::Real)
        }
        Vr::Ae | Vr::Cs | Vr::Lo | Vr::Sh => {
            let start = value.iter().position(|&byte| byte != b' ')?;
            value.get(start..).map(Item::Text)
        }
        _ => Some(Item::Text(value)),
    }
}

/// The message about `value`, value `position` of the element (`many`: it has more than one),
/// which is none of the terms of `list` of `owner`.
fn message(value: Item<'_>, position: usize, many: bool, list: &ValueSet, owner: &str) -> String {
    let which = if many {
        format!("value {position} {}", value.show())
    } else {
        format!("the value {}", value.show())
    };
    let scope = match list.position {
        Some(p) => format!(" for Value {p}"),
        None => String::new(),
    };
    let mut terms: Vec<&str> = list.terms.iter().take(SHOWN_TERMS).copied().collect();
    if list.terms.len() > SHOWN_TERMS {
        terms.push("…");
    }
    format!(
        "{which} is none of the {}{scope} of {owner}: {}",
        list.kind,
        terms.join(", ")
    )
}

/// An integer term: decimal with an optional sign, or hexadecimal with a trailing `H`.
pub(in crate::validate) fn parse_integer_term(term: &str) -> Option<i128> {
    if let Some(hex) = term.strip_suffix('H') {
        if hex.is_empty() || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        return i128::from_str_radix(hex, 16).ok();
    }
    let digits = term.strip_prefix(['+', '-']).unwrap_or(term);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    term.trim_start_matches('+').parse().ok()
}

/// A real term: an integer term, or a decimal number with a fraction or an exponent.
fn parse_real_term(term: &str) -> Option<f64> {
    if let Some(integer) = parse_integer_term(term) {
        #[allow(
            clippy::cast_precision_loss,
            reason = "the terms of PS3.3 are small integers, exact in an f64"
        )]
        return Some(integer as f64);
    }
    parse_decimal_string(term).ok()
}
