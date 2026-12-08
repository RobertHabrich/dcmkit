//! The evaluation of conditions on the data set or sequence item they are in: of Type 1C and 2C
//! attributes ([`dcmkit_iod::Attribute::condition`], PS3.5 §7.4.2, §7.4.4), of macro inclusions
//! ([`dcmkit_iod::Inclusion::condition`], PS3.3 §5.4) and of Conditional modules
//! ([`dcmkit_iod::Usage::Conditional`], PS3.3 §A.1.3.2).
//!
//! A condition is the standard's text. This evaluator [reads](read) a few forms of it, and gives
//! [`Truth::Unknown`] for every other text, a longer clause of a known form included.
//!
//! # The single-clause forms
//! `"<lead> <subject> <test>."`, one clause about one attribute:
//! - `<lead>` is "if and only if", "Required if", "Required only if", "Include if" or "if";
//! - `<subject>` is `<Name> (gggg,eeee)`, where `<Name>` must be the data dictionary's name of
//!   the tag, optionally followed by `Value <n>` or preceded by `Value <n> of`, `the Value of` or
//!   `Value of`: "Image Type (0008,0008) Value 1", "Value 3 of Image Type (0008,0008)". With
//!   `Value <n>`, the test is of the attribute's n-th value; without, of its one value;
//! - `<test>` is one of
//!   - `is present`; `is not present` or `is absent`;
//!   - `is <values>`, `equals <values>`, `has a Value of <values>`, `has the Value <values>`,
//!     `has Value <values>`, `Value is <values>`: the value is one of `<values>`;
//!   - `is not <values>`, `Value is not <values>`, `does not equal <values>`: the value is none
//!     of them;
//!   - `is present and has [the] Value <values>`, `is present and has a Value of <values>`,
//!     `is present with [a] Value [of] <values>`, `is present and equals <values>`: as `is`, but
//!     an absent attribute makes the condition false;
//!   - `is absent, or is present and has [the] Value <values>`, `is absent or has [the] Value
//!     <values>`: as `is`, but an absent attribute makes the condition true;
//!   - `contains an Item of Coded Entry Value <codes>`, `contains an Item with the Coded Entry
//!     Value <codes>`, `contains an Item with the value <codes>` (PS3.3 Table C.8.28.2-1): an
//!     item of the code sequence has the Code Value (0008,0100) and Coding Scheme Designator
//!     (0008,0102) of one of `<codes>`;
//! - `<values>` is a list of codes, `A`, `A or B`, `A, B or C`, `A, B, or C`, each code of
//!   capital letters, digits, `_` and single spaces, optionally in quotes (`"01"`);
//! - `<codes>` is a list of coded entries in the same way, each `PS3.16 DCM_<code>`, a code of
//!   the DICOM Controlled Terminology (Coding Scheme Designator `DCM`, PS3.16 Annex D), as the
//!   tables render a link to it, or `(<code>, <scheme>, "<meaning>")`.
//!
//! The clause may be followed by a sentence that leaves it what it is: "May be present
//! otherwise.", "Shall not be present otherwise." or "It shall not be present otherwise.", or
//! by ", may be present otherwise" or "; may be present otherwise"; and the final period may be
//! missing, as in the module conditions of the IOD tables. Anything else, such as a second clause
//! ("and …"), another sentence, a number to compare, a name that is not the tag's, or a value
//! that is no code, gives unknown.
//!
//! What the value tests give, on the attribute of the data set or item the condition is on:
//! - absent: unknown, but for the forms above that say otherwise. An attribute required under
//!   the condition of one that is absent may be required regardless, the absent one being
//!   wrongly so, and its own type is checked apart;
//! - present without a value (zero length, padding alone): no value, so none of the codes;
//! - with `Value <n>`, a value `n` the attribute does not have: as no value; without, more than
//!   one value: unknown;
//! - a value that is a code (padding and, as it is a code, leading spaces aside, PS3.5 §6.2):
//!   compared with the codes;
//! - otherwise unknown: a sequence, a VR without text values, a number (IS, DS), a value left
//!   unread, a value that is no code (NUL padding, small letters, an escape).
//!
//! The code test is unknown when the sequence is absent, is no sequence, or has an item without
//! a single Code Value (0008,0100) and Coding Scheme Designator (0008,0102) and no item of the
//! codes.
//!
//! # The conditions read by their text
//! - The by-value condition of the Document Relationship Macro (PS3.3 Table C.17-6), "if the
//!   Target Content Item is included by-value in the Source Content Item. The Macro shall not
//!   be present if the relationship is by-reference.": a content item is by-value when it has no
//!   Referenced Content Item Identifier (0040,DB73), which the same table's row requires "if the
//!   Target Content Item is denoted by-reference".
//! - The condition of the Image Pixel Description Macro in the Image Pixel Module (PS3.3 Table
//!   C.7-11a), "Required if the IOD is not being transferred in a STOW-RS Request and is not
//!   encoded as metadata and compressed bulk pixel data. May be present otherwise.", holds by
//!   **policy of this validator**: a data set validated here is a whole one, never the metadata
//!   of a STOW-RS Request whose compressed bulk pixel data is apart (PS3.18 §10.5).
//!
//! Which data set or item a condition is evaluated on, and whether the attribute it names is
//! one of that level's, is the caller's business ([`presence`](crate::presence)).

use dcmkit_core::{CharacterRepertoire, Tag, Vr};
use dcmkit_dictionary::tags;
use dcmkit_object::{DataElement, Dataset, split_values};

/// The by-value condition of PS3.3 Table C.17-6, as the tables have it.
const BY_VALUE: &str = "if the Target Content Item is included by-value in the Source Content \
                        Item. The Macro shall not be present if the relationship is by-reference.";

/// The condition of the Image Pixel Description Macro in PS3.3 Table C.7-11a, as the tables have
/// it.
const NOT_STOW_RS_METADATA: &str = "Required if the IOD is not being transferred in a STOW-RS \
                                    Request and is not encoded as metadata and compressed bulk \
                                    pixel data. May be present otherwise.";

/// How a single-clause condition may start.
const LEADS: &[&str] = &[
    "if and only if ",
    "Required only if ",
    "Required if ",
    "Include if ",
    "if ",
];

/// The words after a clause that leave it what it is, and whether they say that what the
/// condition is about may be present when it does not hold.
const OTHERWISE: &[(&str, bool)] = &[
    (" May be present otherwise.", true),
    (" May be present otherwise", true),
    (", may be present otherwise.", true),
    (", may be present otherwise", true),
    ("; may be present otherwise.", true),
    ("; may be present otherwise", true),
    (" Shall not be present otherwise.", false),
    (" It shall not be present otherwise.", false),
];

/// The tests of the single-clause form after the subject, longest first where one starts
/// another.
const TESTS: &[(&str, Form)] = &[
    (
        " is absent, or is present and has the Value ",
        Form::Values(Truth::True),
    ),
    (
        " is absent, or is present and has Value ",
        Form::Values(Truth::True),
    ),
    (" is absent or has the Value ", Form::Values(Truth::True)),
    (" is absent or has Value ", Form::Values(Truth::True)),
    (" is present and has the Value ", Form::Values(Truth::False)),
    (" is present and has Value ", Form::Values(Truth::False)),
    (
        " is present and has a Value of ",
        Form::Values(Truth::False),
    ),
    (" is present with a Value of ", Form::Values(Truth::False)),
    (" is present with Value ", Form::Values(Truth::False)),
    (" is present and equals ", Form::Values(Truth::False)),
    (" Value is not ", Form::NotValues),
    (" does not equal ", Form::NotValues),
    (" is not ", Form::NotValues),
    (" has a Value of ", Form::Values(Truth::Unknown)),
    (" has the Value ", Form::Values(Truth::Unknown)),
    (" has Value ", Form::Values(Truth::Unknown)),
    (" Value is ", Form::Values(Truth::Unknown)),
    (" equals ", Form::Values(Truth::Unknown)),
    (" is ", Form::Values(Truth::Unknown)),
    (" contains an Item of Coded Entry Value ", Form::Codes),
    (" contains an Item with the Coded Entry Value ", Form::Codes),
    (" contains an Item with the value ", Form::Codes),
];

/// What a test of [`TESTS`] compares.
#[derive(Debug, Clone, Copy)]
enum Form {
    /// The value is one of a list; the truth is the condition's when the attribute is absent.
    Values(Truth),
    /// The value is none of a list.
    NotValues,
    /// An item of the code sequence is one of a list of coded entries.
    Codes,
}

/// What evaluating a condition gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Truth {
    /// The condition holds.
    True,
    /// The condition does not hold.
    False,
    /// The condition is of no form the evaluator reads, or what it depends on is not known.
    Unknown,
}

impl From<bool> for Truth {
    fn from(holds: bool) -> Self {
        if holds { Self::True } else { Self::False }
    }
}

/// A condition of a form the evaluator reads ([`read`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Condition<'c> {
    test: Test<'c>,
    /// Whether the text says that what the condition is about may be present when it does not
    /// hold ("May be present otherwise."): a conditional attribute or macro that is there is then
    /// no breach, whatever the condition gives.
    pub(crate) may_be_present_otherwise: bool,
}

/// What a [`Condition`] tests.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Test<'c> {
    /// Holds by policy (the STOW-RS condition).
    Always,
    /// The attribute is present.
    Present(Tag),
    /// The attribute is absent.
    Absent(Tag),
    /// The attribute's value, or its value `index` (from 0), is one of `values` (`negated`:
    /// none of them); `absent` is the truth when the attribute is absent.
    Values {
        tag: Tag,
        index: Option<usize>,
        values: Vec<&'c str>,
        negated: bool,
        absent: Truth,
    },
    /// An item of the code sequence has one of `codes`, each a Code Value and a Coding Scheme
    /// Designator.
    Codes {
        tag: Tag,
        codes: Vec<(&'c str, &'c str)>,
    },
}

impl Condition<'_> {
    /// The attribute the condition is about, `None` for one that holds by policy.
    pub(crate) fn tag(&self) -> Option<Tag> {
        match &self.test {
            Test::Always => None,
            Test::Present(tag)
            | Test::Absent(tag)
            | Test::Values { tag, .. }
            | Test::Codes { tag, .. } => Some(*tag),
        }
    }

    /// Evaluates the condition on `dataset`, the data set or sequence item it is in.
    pub(crate) fn evaluate(&self, dataset: &Dataset<'_>) -> Truth {
        match &self.test {
            Test::Always => Truth::True,
            Test::Present(tag) => dataset.get(*tag).is_some().into(),
            Test::Absent(tag) => dataset.get(*tag).is_none().into(),
            Test::Values {
                tag,
                index,
                values,
                negated,
                absent,
            } => match dataset.get(*tag) {
                None => *absent,
                Some(element) => match (code(element, *index), negated) {
                    (Value::Code(code), false) => values.contains(&code).into(),
                    (Value::Code(code), true) => (!values.contains(&code)).into(),
                    (Value::None, negated) => (*negated).into(),
                    (Value::Unknown, _) => Truth::Unknown,
                },
            },
            Test::Codes { tag, codes } => contains(dataset, *tag, codes),
        }
    }
}

/// Evaluates `condition` on `dataset`, the data set or sequence item it is in: unknown when the
/// condition is of no form the evaluator reads ([`read`]).
#[cfg(test)]
pub(crate) fn evaluate(condition: &str, dataset: &Dataset<'_>) -> Truth {
    read(condition).map_or(Truth::Unknown, |condition| condition.evaluate(dataset))
}

/// Reads `condition`, if it is of a form the evaluator reads (see the module documentation).
pub(crate) fn read(condition: &str) -> Option<Condition<'_>> {
    match condition {
        BY_VALUE => {
            return Some(Condition {
                test: Test::Absent(tags::REFERENCED_CONTENT_ITEM_IDENTIFIER),
                may_be_present_otherwise: false,
            });
        }
        NOT_STOW_RS_METADATA => {
            return Some(Condition {
                test: Test::Always,
                may_be_present_otherwise: true,
            });
        }
        _ => {}
    }
    let (sentence, may_be_present_otherwise) = OTHERWISE
        .iter()
        .find_map(|&(tail, may)| condition.strip_suffix(tail).map(|rest| (rest, may)))
        .unwrap_or((condition, false));
    let sentence = sentence.strip_suffix('.').unwrap_or(sentence).trim_end();
    if sentence.contains(". ") || sentence.ends_with('.') {
        return None;
    }
    let clause = LEADS.iter().find_map(|lead| sentence.strip_prefix(lead))?;
    let (tag, index, rest) = subject(clause)?;
    let test = match rest {
        " is present" => Test::Present(tag),
        " is not present" | " is absent" => Test::Absent(tag),
        _ => {
            let (form, list) = TESTS
                .iter()
                .find_map(|&(test, form)| rest.strip_prefix(test).map(|list| (form, list)))?;
            match form {
                Form::Values(absent) => Test::Values {
                    tag,
                    index,
                    values: values(list)?,
                    negated: false,
                    absent,
                },
                Form::NotValues => Test::Values {
                    tag,
                    index,
                    values: values(list)?,
                    negated: true,
                    absent: Truth::Unknown,
                },
                Form::Codes if index.is_none() => Test::Codes {
                    tag,
                    codes: codes(list)?,
                },
                Form::Codes => return None,
            }
        }
    };
    Some(Condition {
        test,
        may_be_present_otherwise,
    })
}

/// The tag, the value index (from 0) if any, and what follows of the subject `<Name>
/// (gggg,eeee)` that starts `clause`, with its `Value <n>` (see the module documentation).
fn subject(clause: &str) -> Option<(Tag, Option<usize>, &str)> {
    let (index, clause) = if let Some(rest) = clause
        .strip_prefix("the Value of ")
        .or_else(|| clause.strip_prefix("Value of "))
    {
        (None, rest)
    } else if let Some((index, rest)) = clause
        .strip_prefix("Value ")
        .and_then(|rest| rest.split_once(" of "))
        .and_then(|(number, rest)| Some((value_index(number)?, rest)))
    {
        (Some(index), rest)
    } else {
        (None, clause)
    };
    // The first " (gggg,eeee)" ends the name, which may hold parentheses of its own ("Image
    // Position (Patient) (0020,0032)").
    let (open, tag) = clause.match_indices(" (").find_map(|(open, _)| {
        let tag = parse_tag(clause.get(open + 2..open + 11)?)?;
        clause
            .get(open + 11..)?
            .starts_with(')')
            .then_some((open, tag))
    })?;
    let name = clause.get(..open)?;
    let after = clause.get(open + 12..)?;
    if dcmkit_dictionary::get(tag).is_none_or(|entry| entry.name != name) {
        return None;
    }
    if index.is_some() {
        return Some((tag, index, after));
    }
    // "<Name> (gggg,eeee) Value <n> …"
    if let Some(rest) = after.strip_prefix(" Value ") {
        let end = rest.find(' ').unwrap_or(rest.len());
        if let Some(index) = rest.get(..end).and_then(value_index) {
            return Some((tag, Some(index), rest.get(end..)?));
        }
    }
    Some((tag, None, after))
}

/// The index from 0 of value `number`, a number from 1 without a sign or leading zero.
fn value_index(number: &str) -> Option<usize> {
    if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse::<usize>().ok()?.checked_sub(1)
}

/// A tag written `gggg,eeee` in hexadecimal.
fn parse_tag(text: &str) -> Option<Tag> {
    let (group, element) = text.split_once(',')?;
    let hex = |part: &str| {
        (part.len() == 4 && part.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u16::from_str_radix(part, 16).ok())
            .flatten()
    };
    Some(Tag::new(hex(group)?, hex(element)?))
}

/// Splits `list` at its separators, ", or ", " or " and ", ", into at least one item.
fn items(list: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut rest = list;
    loop {
        let next = [", or ", " or ", ", "]
            .iter()
            .filter_map(|separator| rest.find(separator).map(|at| (at, separator.len())))
            .min_by_key(|&(at, _)| at);
        let Some((at, len)) = next else {
            items.push(rest);
            return items;
        };
        items.push(rest.get(..at).unwrap_or_default());
        rest = rest.get(at + len..).unwrap_or_default();
    }
}

/// The codes of `list`, `A`, `A or B`, `A, B or C`, `A, B, or C`, each optionally in quotes, if
/// each item reads as a code.
fn values(list: &str) -> Option<Vec<&str>> {
    items(list)
        .into_iter()
        .map(|item| {
            let item = item
                .strip_prefix('"')
                .and_then(|quoted| quoted.strip_suffix('"'))
                .unwrap_or(item);
            is_code(item).then_some(item)
        })
        .collect()
}

/// The coded entries of `list`, each `PS3.16 DCM_<code>` or `(<code>, <scheme>, "<meaning>")`,
/// as a Code Value and a Coding Scheme Designator.
fn codes(list: &str) -> Option<Vec<(&str, &str)>> {
    let mut codes = Vec::new();
    let mut rest = list;
    loop {
        let (code, after) = if let Some(after) = rest.strip_prefix("PS3.16 DCM_") {
            let end = after
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(after.len());
            ((after.get(..end)?, "DCM"), after.get(end..)?)
        } else {
            let after = rest.strip_prefix('(')?;
            let end = after.find("\")")?;
            let mut parts = after.get(..end)?.splitn(3, ", ");
            let (value, scheme, meaning) = (parts.next()?, parts.next()?, parts.next()?);
            if !meaning.starts_with('"') {
                return None;
            }
            ((value, scheme), after.get(end + 2..)?)
        };
        let (value, scheme) = code;
        if value.is_empty() || value.contains(' ') || !is_code(scheme) {
            return None;
        }
        codes.push(code);
        let after = after.trim_start_matches(' ');
        if after.is_empty() {
            return Some(codes);
        }
        rest = after
            .strip_prefix(", or ")
            .or_else(|| after.strip_prefix("or "))
            .or_else(|| after.strip_prefix(", "))?;
    }
}

/// Whether `value` reads as one code: capital letters, digits and `_`, in words a single space
/// apart.
fn is_code(value: &str) -> bool {
    !value.is_empty()
        && value.split(' ').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
}

/// A value of an attribute, as the value tests see it.
enum Value<'v> {
    /// A code.
    Code(&'v str),
    /// No value.
    None,
    /// A value that is not known to be a code, or none.
    Unknown,
}

/// The value of `element`, or its value `index`, as the value tests see it (see the module
/// documentation).
fn code<'v>(element: &'v DataElement<'_>, index: Option<usize>) -> Value<'v> {
    // A number is no code: "1", " 1" and "1.0" are one value of a DS (PS3.5 Table 6.2-1), which
    // a comparison of the characters would tell apart.
    if element.vr.repertoire() == CharacterRepertoire::NotApplicable
        || matches!(element.vr, Vr::Is | Vr::Ds)
    {
        return Value::Unknown;
    }
    let Some(values) = element
        .value_bytes()
        .and_then(|bytes| split_values(element.vr, bytes))
    else {
        return Value::Unknown;
    };
    let one = match (index, values.as_slice()) {
        (_, []) => return Value::None,
        (None, [one]) => *one,
        (None, _) => return Value::Unknown,
        (Some(index), values) => match values.get(index) {
            Some(one) => *one,
            None => return Value::None,
        },
    };
    let start = one.iter().position(|&b| b != b' ').unwrap_or(one.len());
    match one
        .get(start..)
        .and_then(|code| std::str::from_utf8(code).ok())
    {
        Some("") => Value::None,
        Some(code) if is_code(code) => Value::Code(code),
        // Not a code (NUL padding, small letters, an escape): what it means is not known.
        _ => Value::Unknown,
    }
}

/// Whether an item of the code sequence `tag` of `dataset` has one of `codes`.
fn contains(dataset: &Dataset<'_>, tag: Tag, codes: &[(&str, &str)]) -> Truth {
    let Some(items) = dataset.get(tag).and_then(DataElement::items) else {
        return Truth::Unknown;
    };
    let mut known = true;
    for item in items {
        match (
            text(item, tags::CODE_VALUE),
            text(item, tags::CODING_SCHEME_DESIGNATOR),
        ) {
            (Some(value), Some(scheme)) => {
                if codes.contains(&(value, scheme)) {
                    return Truth::True;
                }
            }
            _ => known = false,
        }
    }
    if known { Truth::False } else { Truth::Unknown }
}

/// The one value of the text element `tag` of `item`, without its leading and trailing spaces,
/// if it has one.
fn text<'v>(item: &'v Dataset<'_>, tag: Tag) -> Option<&'v str> {
    let element = item.get(tag)?;
    if element.vr.repertoire() == CharacterRepertoire::NotApplicable {
        return None;
    }
    let values = split_values(element.vr, element.value_bytes()?)?;
    let [one] = values.as_slice() else {
        return None;
    };
    let one = std::str::from_utf8(one).ok()?.trim_matches(' ');
    (!one.is_empty()).then_some(one)
}

#[cfg(test)]
mod tests {
    use dcmkit_core::Vr;
    use dcmkit_object::DataElement;

    use super::*;

    /// A data set of the text elements `elements`.
    fn dataset(elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        for &(tag, vr, value) in elements {
            dataset.insert(DataElement::bytes(tag, vr, value.to_vec()));
        }
        dataset
    }

    /// A code sequence `tag` of one item per code, each a Code Value and a Coding Scheme
    /// Designator.
    fn coded(tag: Tag, codes: &[(&str, &str)]) -> Dataset<'static> {
        let items = codes
            .iter()
            .map(|&(value, scheme)| {
                dataset(&[
                    (tags::CODE_VALUE, Vr::Sh, value.as_bytes()),
                    (tags::CODING_SCHEME_DESIGNATOR, Vr::Sh, scheme.as_bytes()),
                ])
            })
            .collect();
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::sequence(tag, items));
        dataset
    }

    const CODE: &str = "if and only if Value Type (0040,A040) is CODE.";

    #[test]
    fn value_type_conditions_compare_the_value() {
        let code = dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"CODE")]);
        let num = dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"NUM ")]);
        assert_eq!(evaluate(CODE, &code), Truth::True);
        assert_eq!(evaluate(CODE, &num), Truth::False);
        assert_eq!(
            evaluate(CODE, &dataset(&[(tags::VALUE_TYPE, Vr::Cs, b" CODE ")])),
            Truth::True,
            "padding and leading spaces of a code are insignificant"
        );
        assert_eq!(
            evaluate(
                "if and only if Value Type (0040,A040) is SCOORD3D.",
                &dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"SCOORD3D")])
            ),
            Truth::True
        );
        assert_eq!(
            evaluate(
                "if and only if Value Type (0040,A040) is SCOORD.",
                &dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"SCOORD3D")])
            ),
            Truth::False
        );
    }

    #[test]
    fn an_absent_or_unreadable_value_is_unknown() {
        assert_eq!(evaluate(CODE, &Dataset::new()), Truth::Unknown);
        let two = dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"CODE\\NUM")]);
        assert_eq!(evaluate(CODE, &two), Truth::Unknown, "two values");
        let binary = dataset(&[(tags::VALUE_TYPE, Vr::Ob, b"CODE")]);
        assert_eq!(evaluate(CODE, &binary), Truth::Unknown, "no text VR");
        let mut sequence = Dataset::new();
        sequence.insert(DataElement::sequence(tags::VALUE_TYPE, Vec::new()));
        assert_eq!(evaluate(CODE, &sequence), Truth::Unknown, "a sequence");
        // Present without a value: not CODE.
        for empty in [&b""[..], b"  "] {
            let empty = dataset(&[(tags::VALUE_TYPE, Vr::Cs, empty)]);
            assert_eq!(evaluate(CODE, &empty), Truth::False);
        }
        // A value that is no code says nothing either way.
        for value in [&b"CODE\0"[..], b"code", b"CO-DE", b"\x1b(BCODE", b"CODE  X"] {
            let odd = dataset(&[(tags::VALUE_TYPE, Vr::Cs, value)]);
            assert_eq!(evaluate(CODE, &odd), Truth::Unknown, "{value:?}");
        }
    }

    #[test]
    fn equals_conditions_compare_the_value() {
        let fill = "Required if Graphic Filled (0070,0024) equals Y.";
        let filled = |value: &[u8]| dataset(&[(tags::GRAPHIC_FILLED, Vr::Cs, value)]);
        assert_eq!(evaluate(fill, &filled(b"Y ")), Truth::True);
        assert_eq!(evaluate(fill, &filled(b"N ")), Truth::False);
        assert_eq!(evaluate(fill, &Dataset::new()), Truth::Unknown);
        for (condition, value, truth) in [
            (
                "Include if Graphic Filled (0070,0024) is Y.",
                &b"Y"[..],
                Truth::True,
            ),
            ("if Graphic Filled (0070,0024) is Y.", b"N", Truth::False),
            // The module conditions of the IOD tables end without a period.
            (
                "Required if Graphic Filled (0070,0024) equals Y",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) has a Value of Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) has the Value Y.",
                b"N",
                Truth::False,
            ),
            (
                "Required if Graphic Filled (0070,0024) has Value Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) Value is Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if the Value of Graphic Filled (0070,0024) is Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required only if Graphic Filled (0070,0024) is Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) is \"Y\".",
                b"Y",
                Truth::True,
            ),
        ] {
            assert_eq!(evaluate(condition, &filled(value)), truth, "{condition}");
        }
    }

    #[test]
    fn a_list_of_values_holds_for_any_of_them() {
        let condition = "Required if Scan Mode (300A,0308) is MODULATED or MODULATED_SPEC.";
        let mode = |value: &[u8]| dataset(&[(tags::SCAN_MODE, Vr::Cs, value)]);
        assert_eq!(evaluate(condition, &mode(b"MODULATED ")), Truth::True);
        assert_eq!(evaluate(condition, &mode(b"MODULATED_SPEC")), Truth::True);
        assert_eq!(evaluate(condition, &mode(b"UNIFORM ")), Truth::False);
        assert_eq!(evaluate(condition, &mode(b"MODULATED_")), Truth::False);
        let three = "Required if Image Type (0008,0008) Value 3 is TOMO, GATED TOMO, RECON TOMO or \
                     RECON GATED TOMO";
        let image_type = |value: &[u8]| dataset(&[(tags::IMAGE_TYPE, Vr::Cs, value)]);
        for (value, truth) in [
            (&b"ORIGINAL\\PRIMARY\\GATED TOMO"[..], Truth::True),
            (b"ORIGINAL\\PRIMARY\\RECON TOMO\\X", Truth::True),
            (b"ORIGINAL\\PRIMARY\\GATED", Truth::False),
            (b"ORIGINAL\\PRIMARY", Truth::False),
            (b"ORIGINAL\\PRIMARY\\recon tomo", Truth::Unknown),
        ] {
            assert_eq!(evaluate(three, &image_type(value)), truth, "{value:?}");
        }
        for condition in [
            "Required if Image Type (0008,0008) Value 1 is ORIGINAL, DERIVED, or MIXED.",
            "Required if Value 1 of Image Type (0008,0008) is ORIGINAL or MIXED.",
        ] {
            assert_eq!(
                evaluate(condition, &image_type(b"MIXED\\PRIMARY")),
                Truth::True,
                "{condition}"
            );
            assert_eq!(
                evaluate(condition, &image_type(b"DERIVATIVE\\PRIMARY")),
                Truth::False,
                "{condition}"
            );
        }
    }

    #[test]
    fn numbers_are_not_compared_as_codes() {
        // "1" and "01" are the same IS value: a number is not known to be the code it is
        // compared with, whether its characters match or not.
        let condition = "Required if Number of Frames (0028,0008) is 1.";
        for value in [&b"1"[..], b"01", b"2 "] {
            let frames = dataset(&[(tags::NUMBER_OF_FRAMES, Vr::Is, value)]);
            assert_eq!(evaluate(condition, &frames), Truth::Unknown, "{value:?}");
        }
        let thickness = dataset(&[(tags::SLICE_THICKNESS, Vr::Ds, b"1.0 ")]);
        assert_eq!(
            evaluate(
                "Required if Slice Thickness (0018,0050) is not 1.",
                &thickness
            ),
            Truth::Unknown
        );
    }

    #[test]
    fn negated_conditions_hold_for_any_other_value() {
        let condition = "Required if Photometric Interpretation (0028,0004) is not MONOCHROME2";
        let photometric =
            |value: &[u8]| dataset(&[(tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, value)]);
        assert_eq!(evaluate(condition, &photometric(b"RGB ")), Truth::True);
        assert_eq!(
            evaluate(condition, &photometric(b"MONOCHROME2 ")),
            Truth::False
        );
        assert_eq!(
            evaluate(condition, &photometric(b"")),
            Truth::True,
            "no value"
        );
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::Unknown);
        let list = "Required if Graphic Type (0070,0023) is not CIRCLE or ELLIPSE.";
        let graphic = |value: &[u8]| dataset(&[(tags::GRAPHIC_TYPE, Vr::Cs, value)]);
        assert_eq!(evaluate(list, &graphic(b"POINT ")), Truth::True);
        assert_eq!(evaluate(list, &graphic(b"ELLIPSE ")), Truth::False);
        let shadow = "Required if Shadow Style (0070,0244) Value is not OFF.";
        let style = |value: &[u8]| dataset(&[(tags::SHADOW_STYLE, Vr::Cs, value)]);
        assert_eq!(evaluate(shadow, &style(b"NORMAL")), Truth::True);
        assert_eq!(evaluate(shadow, &style(b"OFF ")), Truth::False);
    }

    #[test]
    fn presence_conditions_read_the_presence() {
        let present = "Required if Concatenation UID (0020,9161) is present.";
        let absent = "Required if Exposure in mAs (0018,9332) is not present. May be present \
                      otherwise.";
        let uid = dataset(&[(tags::CONCATENATION_UID, Vr::Ui, b"1.2.3\0")]);
        let empty = dataset(&[(tags::CONCATENATION_UID, Vr::Ui, b"")]);
        assert_eq!(evaluate(present, &uid), Truth::True);
        assert_eq!(evaluate(present, &empty), Truth::True, "present, if empty");
        assert_eq!(evaluate(present, &Dataset::new()), Truth::False);
        let exposure = dataset(&[(tags::EXPOSURE_INM_AS, Vr::Fd, &[0; 8])]);
        assert_eq!(evaluate(absent, &exposure), Truth::False);
        assert_eq!(evaluate(absent, &Dataset::new()), Truth::True);
        assert_eq!(
            evaluate(
                "Required if Exposure in mAs (0018,9332) is absent.",
                &Dataset::new()
            ),
            Truth::True
        );
        assert!(read(absent).is_some_and(|c| c.may_be_present_otherwise));
        assert!(read(present).is_some_and(|c| !c.may_be_present_otherwise));
    }

    #[test]
    fn present_with_a_value_is_false_when_absent() {
        let user = "Required if Treatment Record Content Origin (300A,0709) is present and has \
                    Value USER";
        let origin =
            |value: &[u8]| dataset(&[(tags::TREATMENT_RECORD_CONTENT_ORIGIN, Vr::Cs, value)]);
        assert_eq!(evaluate(user, &origin(b"USER")), Truth::True);
        assert_eq!(evaluate(user, &origin(b"DEVICE")), Truth::False);
        assert_eq!(evaluate(user, &Dataset::new()), Truth::False);
        let device = "Required if Treatment Record Content Origin (300A,0709) is absent, or is \
                      present and has Value DEVICE or SIMULATION";
        assert_eq!(evaluate(device, &origin(b"USER")), Truth::False);
        assert_eq!(evaluate(device, &origin(b"SIMULATION")), Truth::True);
        assert_eq!(evaluate(device, &Dataset::new()), Truth::True);
        let flag = "Required if Compensator Surface Representation Flag (300A,02EC) is absent or \
                    has the Value NO.";
        let surface = |value: &[u8]| {
            dataset(&[(tags::COMPENSATOR_SURFACE_REPRESENTATION_FLAG, Vr::Cs, value)])
        };
        assert_eq!(evaluate(flag, &surface(b"NO")), Truth::True);
        assert_eq!(evaluate(flag, &surface(b"YES ")), Truth::False);
        assert_eq!(evaluate(flag, &Dataset::new()), Truth::True);
        let with = "Required if Dimension Organization Type (0020,9311) is present with a Value of \
                    TILED_FULL. May be present otherwise.";
        assert_eq!(evaluate(with, &Dataset::new()), Truth::False);
        assert_eq!(
            evaluate(
                with,
                &dataset(&[(tags::DIMENSION_ORGANIZATION_TYPE, Vr::Cs, b"TILED_FULL")])
            ),
            Truth::True
        );
    }

    #[test]
    fn coded_entry_conditions_read_the_items() {
        // PS3.3 Table C.8.28.2-1.
        let map_type = tags::OPHTHALMIC_THICKNESS_MAP_TYPE_CODE_SEQUENCE;
        let condition = "Required if Ophthalmic Thickness Map Type Code Sequence (0022,1436) \
                         contains an Item of Coded Entry Value PS3.16 DCM_111931. May be present \
                         otherwise.";
        assert_eq!(
            evaluate(condition, &coded(map_type, &[("111931", "DCM")])),
            Truth::True
        );
        assert_eq!(
            evaluate(
                condition,
                &coded(map_type, &[("111930", "DCM"), ("111931", "DCM ")])
            ),
            Truth::True
        );
        assert_eq!(
            evaluate(condition, &coded(map_type, &[("111931", "SCT")])),
            Truth::False
        );
        assert_eq!(evaluate(condition, &coded(map_type, &[])), Truth::False);
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::Unknown);
        // An item whose code is not known, as one without a Code Value.
        let mut unknown = Dataset::new();
        unknown.insert(DataElement::sequence(
            map_type,
            vec![
                dataset(&[
                    (tags::CODE_VALUE, Vr::Sh, b"111930"),
                    (tags::CODING_SCHEME_DESIGNATOR, Vr::Sh, b"DCM"),
                ]),
                dataset(&[(tags::LONG_CODE_VALUE, Vr::Uc, b"111931")]),
            ],
        ));
        assert_eq!(evaluate(condition, &unknown), Truth::Unknown);

        let two = "Include if Ophthalmic Thickness Map Type Code Sequence (0022,1436) contains an \
                   Item of Coded Entry Value PS3.16 DCM_111930 or PS3.16 DCM_111932. May be \
                   present otherwise.";
        assert_eq!(
            evaluate(two, &coded(map_type, &[("111932", "DCM")])),
            Truth::True
        );
        let device = tags::ACQUISITION_DEVICE_TYPE_CODE_SEQUENCE;
        let sct = "Required if Acquisition Device Type Code Sequence (0022,0015) contains an Item \
                   with the value (392012008, SCT, \"Optical Coherence Tomography Scanner\") . \
                   May be present otherwise.";
        assert_eq!(
            evaluate(sct, &coded(device, &[("392012008", "SCT")])),
            Truth::True
        );
        assert_eq!(
            evaluate(sct, &coded(device, &[("392012008", "DCM")])),
            Truth::False
        );
    }

    #[test]
    fn the_by_value_condition_reads_referenced_content_item_identifier() {
        let by_value = dataset(&[(tags::RELATIONSHIP_TYPE, Vr::Cs, b"CONTAINS")]);
        let by_reference = dataset(&[
            (tags::RELATIONSHIP_TYPE, Vr::Cs, b"INFERRED FROM "),
            (
                tags::REFERENCED_CONTENT_ITEM_IDENTIFIER,
                Vr::Ul,
                &[1, 0, 0, 0],
            ),
        ]);
        assert_eq!(evaluate(BY_VALUE, &by_value), Truth::True);
        assert_eq!(evaluate(BY_VALUE, &by_reference), Truth::False);
    }

    #[test]
    fn the_stow_rs_condition_holds_by_policy() {
        assert_eq!(evaluate(NOT_STOW_RS_METADATA, &Dataset::new()), Truth::True);
        assert_eq!(read(NOT_STOW_RS_METADATA).and_then(|c| c.tag()), None);
    }

    #[test]
    fn other_texts_are_unknown() {
        let filled = dataset(&[
            (tags::GRAPHIC_FILLED, Vr::Cs, b"Y"),
            (tags::VALUE_TYPE, Vr::Cs, b"CODE"),
            (tags::GRAPHIC_TYPE, Vr::Cs, b"CIRCLE"),
            (tags::SAMPLES_PER_PIXEL, Vr::Us, &[3, 0]),
        ]);
        for condition in [
            // More than one clause.
            "Required if Graphic Filled (0070,0024) equals Y and Value Type (0040,A040) is CODE.",
            "Required if Graphic Filled (0070,0024) equals Y or Value Type (0040,A040) is CODE.",
            "Required if Graphic Type (0070,0023) is CIRCLE, and Graphic Filled (0070,0024) is Y.",
            "Required if Graphic Filled (0070,0024) is present and Value Type (0040,A040) is CODE.",
            // No test of the forms read.
            "Required if Graphic Filled (0070,0024) is greater than 1.",
            "Required if Samples per Pixel (0028,0002) has a Value greater than 1.",
            "Required if Samples per Pixel (0028,0002) is non-zero.",
            "Required if Graphic Filled (0070,0024) is not present or has the Value Y.",
            "Required if Graphic Type (0070,0023) is A (Anterior).",
            "Required if Graphic Type (0070,0023) is \"1.2.3.4\".",
            "Required if Graphic Type (0070,0023), Value 1 is CIRCLE.",
            "Required if Graphic Type (0070,0023) Value 0 is CIRCLE.",
            // A second sentence, or a period at the end of the clause.
            "Required if Graphic Filled (0070,0024) equals Y. See Section C.10.5.",
            "Required if Graphic Filled (0070,0024) equals Y..",
            // A name that is not the tag's, or no tag.
            "Required if Graphic Fill (0070,0024) equals Y.",
            "Required if Graphic Filled equals Y.",
            "Required if Graphic Filled (0070,00G4) equals Y.",
            "Required if Graphic Filled (0070,0024 equals Y.",
            // Another lead, or other text.
            "Shall be present if Graphic Filled (0070,0024) equals Y.",
            "if a Modality LUT is to be applied to referenced image(s).",
            "",
            // Coded entries the form does not read: in a nested sequence, or of no code.
            "Required if Concept Name Code Sequence (0040,A043) within Value Type (0040,A040) \
             contains an Item with the value (1, SCT, \"x\").",
            "Required if Concept Name Code Sequence (0040,A043) contains an Item with the value \
             or PS3.16 DCM_111931.",
            "Required if Concept Name Code Sequence (0040,A043) contains an Item with the value \
             (1, SCT).",
            "Required if Concept Name Code Sequence (0040,A043) Value 1 contains an Item with the \
             value PS3.16 DCM_111931.",
        ] {
            assert_eq!(evaluate(condition, &filled), Truth::Unknown, "{condition}");
        }
    }

    /// The forms the evaluator reads, counted over the distinct condition texts of the tables:
    /// a new edition that rewords a condition changes the counts here rather than going unknown
    /// silently. Each text read by its own is there word for word.
    #[test]
    fn the_conditions_read_are_counted() {
        use dcmkit_iod::{Entry, Usage, iods};
        use std::collections::{BTreeMap, BTreeSet, HashSet};

        /// The distinct condition texts of attributes and inclusions under `entries`, by kind.
        fn walk(
            entries: &'static [Entry],
            seen: &mut HashSet<usize>,
            out: &mut BTreeSet<(&'static str, &'static str)>,
        ) {
            for entry in entries {
                match entry {
                    Entry::Include(inclusion) => {
                        if let Some(condition) = inclusion.condition {
                            out.insert(("inclusion", condition));
                        }
                        if seen.insert(std::ptr::from_ref(inclusion.table).addr()) {
                            walk(inclusion.table.entries, seen, out);
                        }
                    }
                    Entry::Attribute(attribute) => {
                        if let Some(condition) = attribute.condition {
                            out.insert(("attribute", condition));
                        }
                        walk(attribute.items, seen, out);
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        let mut conditions = BTreeSet::new();
        for iod in iods() {
            for row in iod.modules {
                if let Usage::Conditional(condition) = row.usage {
                    conditions.insert(("module", condition));
                }
                if seen.insert(std::ptr::from_ref(row.module).addr()) {
                    walk(row.module.entries, &mut seen, &mut conditions);
                }
            }
        }
        assert!(conditions.contains(&("inclusion", BY_VALUE)));
        assert!(conditions.contains(&("inclusion", NOT_STOW_RS_METADATA)));

        let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for &(kind, condition) in &conditions {
            let form = match read(condition).map(|c| c.test) {
                None => "unknown",
                Some(Test::Always) => "policy",
                Some(Test::Present(_)) => "present",
                Some(Test::Absent(_)) => "absent",
                Some(Test::Values { negated: true, .. }) => "is not",
                Some(Test::Values {
                    absent: Truth::False,
                    ..
                }) => "is present and has",
                Some(Test::Values {
                    absent: Truth::True,
                    ..
                }) => "is absent or has",
                Some(Test::Values { values, .. }) if values.len() > 1 => "is one of",
                Some(Test::Values { .. }) => "is",
                Some(Test::Codes { .. }) => "contains an item",
            };
            *counts.entry((kind, form)).or_default() += 1;
        }
        let expected: BTreeMap<(&str, &str), usize> = [
            (("attribute", "present"), 59),
            (("attribute", "absent"), 74),
            (("attribute", "is"), 179),
            (("attribute", "is one of"), 37),
            (("attribute", "is not"), 5),
            (("attribute", "is present and has"), 12),
            (("attribute", "is absent or has"), 2),
            (("attribute", "contains an item"), 10),
            (("attribute", "unknown"), 810),
            (("inclusion", "absent"), 1),
            (("inclusion", "is"), 11),
            (("inclusion", "contains an item"), 1),
            (("inclusion", "policy"), 1),
            (("inclusion", "unknown"), 1),
            (("module", "is"), 16),
            (("module", "is one of"), 4),
            (("module", "is not"), 1),
            (("module", "is present and has"), 4),
            (("module", "is absent or has"), 1),
            (("module", "unknown"), 109),
        ]
        .into_iter()
        .collect();
        assert_eq!(counts, expected);
    }
}
