//! The evaluation of the conditions of macro inclusions ([`dcmkit_iod::Inclusion::condition`],
//! PS3.3 §5.4) on the data set or sequence item the inclusion is in.
//!
//! A condition is the standard's text. This evaluator reads a few forms of it, and gives
//! [`Truth::Unknown`] for every other text, a longer clause of a known form included:
//! - `"<lead> <Name> (gggg,eeee) <verb> <VALUE>."`, where `<lead>` is "if and only if",
//!   "Required if", "Include if" or "if" and `<verb>` is "is" or "equals": a single sentence, as
//!   "if and only if Value Type (0040,A040) is CODE." (PS3.3 Table C.17-5) or "Required if
//!   Graphic Filled (0070,0024) equals Y." (Table C.10-5). `<Name>` must be the data
//!   dictionary's name of the tag, and `<VALUE>` a code: capital letters, digits, `_` and single
//!   spaces. The condition holds when the element in the data set or item has exactly
//!   that one value (padding and, as the value is a code, leading spaces aside, PS3.5 §6.2), and
//!   does not when it has another code or no value (zero length); it is unknown when the element
//!   is absent, has more than one value, is a sequence, has a VR without text values, has its
//!   value left unread, or has a value that is no code (NUL padding, small letters, an escape).
//!   Anything else after the name, such as "is not", "is present", "and …", "or …", a list of
//!   values, or a second sentence, gives unknown.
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

use dcmkit_core::{CharacterRepertoire, Tag};
use dcmkit_dictionary::tags;
use dcmkit_object::{Dataset, split_values};

/// The by-value condition of PS3.3 Table C.17-6, as the tables have it.
const BY_VALUE: &str = "if the Target Content Item is included by-value in the Source Content \
                        Item. The Macro shall not be present if the relationship is by-reference.";

/// The condition of the Image Pixel Description Macro in PS3.3 Table C.7-11a, as the tables have
/// it.
const NOT_STOW_RS_METADATA: &str = "Required if the IOD is not being transferred in a STOW-RS \
                                    Request and is not encoded as metadata and compressed bulk \
                                    pixel data. May be present otherwise.";

/// How the single-sentence form may start.
const LEADS: &[&str] = &["if and only if ", "Required if ", "Include if ", "if "];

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

/// Evaluates `condition`, the condition of a macro inclusion, on `dataset`, the data set or
/// sequence item the inclusion is in (see the module documentation).
pub(crate) fn evaluate(condition: &str, dataset: &Dataset<'_>) -> Truth {
    match condition {
        BY_VALUE => (dataset
            .get(tags::REFERENCED_CONTENT_ITEM_IDENTIFIER)
            .is_none())
        .into(),
        NOT_STOW_RS_METADATA => Truth::True,
        _ => match parse_equality(condition) {
            Some((tag, value)) => equals(dataset, tag, value),
            None => Truth::Unknown,
        },
    }
}

/// The tag and value of a condition of the single-sentence form `"<lead> <Name> (gggg,eeee)
/// is|equals <VALUE>."`, if it is one.
fn parse_equality(condition: &str) -> Option<(Tag, &str)> {
    let sentence = condition.strip_suffix('.')?;
    if sentence.contains('.') {
        return None;
    }
    let clause = LEADS.iter().find_map(|lead| sentence.strip_prefix(lead))?;
    let open = clause.find(" (")?;
    let name = clause.get(..open)?;
    let rest = clause.get(open + 2..)?;
    let close = rest.find(')')?;
    let tag = parse_tag(rest.get(..close)?)?;
    let after = rest.get(close + 1..)?;
    let value = after
        .strip_prefix(" is ")
        .or_else(|| after.strip_prefix(" equals "))?;
    let named = dcmkit_dictionary::get(tag).is_some_and(|entry| entry.name == name);
    (named && is_code(value)).then_some((tag, value))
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

/// Whether the element `tag` of `dataset` has the one value `value`.
fn equals(dataset: &Dataset<'_>, tag: Tag, value: &str) -> Truth {
    let Some(element) = dataset.get(tag) else {
        return Truth::Unknown;
    };
    if element.vr.repertoire() == CharacterRepertoire::NotApplicable {
        return Truth::Unknown;
    }
    let Some(values) = element
        .value_bytes()
        .and_then(|bytes| split_values(element.vr, bytes))
    else {
        return Truth::Unknown;
    };
    match values.as_slice() {
        [] => Truth::False,
        [one] => {
            let start = one.iter().position(|&b| b != b' ').unwrap_or(one.len());
            match one
                .get(start..)
                .and_then(|code| std::str::from_utf8(code).ok())
            {
                Some(code) if is_code(code) => (code == value).into(),
                // Not a code (NUL padding, small letters, an escape): what it means is not known.
                _ => Truth::Unknown,
            }
        }
        _ => Truth::Unknown,
    }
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
        let empty = dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"")]);
        assert_eq!(evaluate(CODE, &empty), Truth::False);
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
        assert_eq!(
            evaluate("Include if Graphic Filled (0070,0024) is Y.", &filled(b"Y")),
            Truth::True
        );
        assert_eq!(
            evaluate("if Graphic Filled (0070,0024) is Y.", &filled(b"N")),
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
    }

    #[test]
    fn longer_clauses_are_unknown() {
        let filled = dataset(&[
            (tags::GRAPHIC_FILLED, Vr::Cs, b"Y"),
            (tags::VALUE_TYPE, Vr::Cs, b"CODE"),
            (tags::GRAPHIC_TYPE, Vr::Cs, b"CIRCLE"),
        ]);
        for condition in [
            // More than one clause or value.
            "Required if Graphic Filled (0070,0024) equals Y and Value Type (0040,A040) is CODE.",
            "Required if Graphic Filled (0070,0024) equals Y or N.",
            "Required if Graphic Type (0070,0023) is CIRCLE or ELLIPSE.",
            "Required if Graphic Type (0070,0023) is CIRCLE, ELLIPSE.",
            // Not an equality.
            "Required if Graphic Filled (0070,0024) is present.",
            "Required if Graphic Filled (0070,0024) is not N.",
            "Required if Graphic Filled (0070,0024) is absent.",
            "Required if Graphic Filled (0070,0024) is greater than 1.",
            "Required if Graphic Filled (0070,0024) has a Value of Y.",
            // A second sentence, or none.
            "Required if Graphic Filled (0070,0024) equals Y. May be present otherwise.",
            "Required if Graphic Filled (0070,0024) equals Y",
            // A name that is not the tag's, or no tag.
            "Required if Graphic Fill (0070,0024) equals Y.",
            "Required if the Value of Graphic Filled (0070,0024) equals Y.",
            "Required if Graphic Filled equals Y.",
            "Required if Graphic Filled (0070,00G4) equals Y.",
            // Another lead, or other text.
            "Shall be present if Graphic Filled (0070,0024) equals Y.",
            "if a Modality LUT is to be applied to referenced image(s).",
            "",
        ] {
            assert_eq!(evaluate(condition, &filled), Truth::Unknown, "{condition}");
        }
    }

    /// Each inclusion condition of the tables this evaluator reads by its text is there, word for
    /// word: a new edition that rewords one fails here rather than going unknown silently.
    #[test]
    fn the_conditions_read_by_text_are_in_the_tables() {
        use dcmkit_iod::{Entry, iods};
        use std::collections::HashSet;

        fn walk(entries: &'static [Entry], seen: &mut HashSet<usize>, out: &mut Vec<&str>) {
            for entry in entries {
                match entry {
                    Entry::Include(inclusion) => {
                        out.extend(inclusion.condition);
                        if seen.insert(std::ptr::from_ref(inclusion.table).addr()) {
                            walk(inclusion.table.entries, seen, out);
                        }
                    }
                    Entry::Attribute(attribute) => walk(attribute.items, seen, out),
                }
            }
        }
        let mut seen = HashSet::new();
        let mut conditions = Vec::new();
        for row in iods().iter().flat_map(|iod| iod.modules) {
            walk(row.module.entries, &mut seen, &mut conditions);
        }
        assert!(conditions.contains(&BY_VALUE));
        assert!(conditions.contains(&NOT_STOW_RS_METADATA));
        // The single-sentence form reads the ten Value Type conditions and the Fill Style one.
        let read: HashSet<&str> = conditions
            .iter()
            .copied()
            .filter(|c| parse_equality(c).is_some())
            .collect();
        assert_eq!(read.len(), 11, "{read:#?}");
    }
}
