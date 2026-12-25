//! A property of de-identification: no original value of an attribute the profile removes or
//! replaces is left anywhere in the output, nested items and private elements included
//! (PS3.15 §E.1.1), by Table E.1-1 or by the library's own table beside it; nor the free text of
//! an attribute neither lists inside a sequence that is `D`, or in one the profile cannot go
//! through. (With the Clean Structured Content Option, a content tree is cleaned by the concept
//! names of Table E.3.4-1 instead, and in a Content Item that table does not list, the attributes
//! neither Table E.1-1 nor the library's own lists stay. The Content Items here have no Value Type,
//! so that their Text Value goes too.)

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{
    Action, Deidentifier, Options, Profile, ProfileOption, Target, additional_rule_for,
    additional_rules, rules,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, Value};
use proptest::prelude::*;

/// The rows of Table E.1-1 of one standard tag, and every row of the library's own table, whose
/// dictionary VR is a character string, with that VR: every one of them is removed or replaced by
/// the Basic Profile and by the options that clean (which fall back to the Basic Profile without a
/// cleaned value).
fn text_rows() -> Vec<(Tag, Vr)> {
    rules()
        .iter()
        .filter(|rule| !matches!(rule.basic, Action::Keep | Action::Clean))
        .filter_map(|rule| match rule.target {
            Target::Tag(tag) if !matches!(tag.group, 0x0000 | 0x0002) => Some(tag),
            _ => None,
        })
        .chain(
            additional_rules()
                .iter()
                .filter_map(|row| match row.target {
                    Target::Tag(tag) | Target::Masked { tag, .. } => Some(tag),
                    _ => None,
                }),
        )
        .filter_map(|tag| {
            let vr = dcmkit::dictionary::get(tag)?.vr()?;
            let text = vr.padding().is_some() && !matches!(vr, Vr::Ob | Vr::Un);
            text.then_some((tag, vr))
        })
        .collect()
}

/// The standard tags neither table lists whose dictionary VR is free text, a name or a date, with
/// that VR: kept where no table reaches, given a dummy inside a sequence that is `D`.
fn unlisted_text() -> Vec<(Tag, Vr)> {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| !matches!(entry.tag.group, 0x0000 | 0x0002))
        .filter(|entry| dcmkit::deid::rule_for(entry.tag).is_none())
        .filter(|entry| additional_rule_for(entry.tag).is_none())
        .filter_map(|entry| {
            let vr = entry.vr()?;
            let text = matches!(
                vr,
                Vr::Ae
                    | Vr::As
                    | Vr::Da
                    | Vr::Dt
                    | Vr::Lo
                    | Vr::Lt
                    | Vr::Pn
                    | Vr::Sh
                    | Vr::St
                    | Vr::Tm
                    | Vr::Uc
                    | Vr::Ur
                    | Vr::Ut
            );
            text.then_some((entry.tag, vr))
        })
        .collect()
}

/// The marker value of element number `index`: a UID for UI, letters otherwise, each unique and
/// found nowhere a replacement could put it.
fn marker(index: usize, vr: Vr) -> Vec<u8> {
    let mut value = if vr == Vr::Ui {
        format!("9.{}.7", 1000 + index)
    } else {
        format!("QZX{index:04}Q")
    }
    .into_bytes();
    if value.len() % 2 == 1 {
        value.push(vr.padding().unwrap_or(b' '));
    }
    value
}

/// Every byte value of `set`, at every depth, one after another.
fn all_bytes(set: &Dataset<'_>, out: &mut Vec<u8>) {
    for element in set {
        match &element.value {
            Value::Bytes(bytes) => {
                out.extend_from_slice(bytes);
                out.push(b'|');
            }
            Value::Sequence(items) => {
                for item in items {
                    all_bytes(item, out);
                }
            }
            _ => {}
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// Where a generated element goes.
#[derive(Debug, Clone, Copy)]
enum Place {
    Top,
    /// In the item of a sequence the table does not list, which is kept and de-identified.
    Unlisted,
    /// In the item of Referenced Image Sequence, X/Z/U*: kept for a Type 1 sequence.
    Referenced,
    /// In the item of a safe private sequence, kept with the Retain Safe Private Option.
    Private,
    /// In an item of Content Sequence, `D` (or `C` with the Clean Structured Content Option,
    /// which goes through it as a Content Item by Table E.3.4-1).
    Content,
    /// In an item of the Concept Name Code Sequence of that item, a sequence the table does not
    /// list inside one that is `D`.
    Nested,
    /// In the item of Acquisition Context Sequence, `X/Z` (or `C` with the Clean Structured
    /// Content Option, which goes through it as a Content Item by Table E.3.4-1).
    Context,
    /// In the value of a sequence encoded as UN and not read as items.
    Undecoded,
}

impl Place {
    /// Whether the place is in a content tree that the Clean Structured Content Option goes
    /// through by Table E.3.4-1 rather than give its unlisted attributes the Basic Profile's
    /// action: there, in a Content Item the table does not list, they stay.
    fn cleaned(self) -> bool {
        matches!(self, Place::Content | Place::Nested | Place::Context)
    }
}

/// The places where an attribute the table does not list is not kept as it is, but for a
/// content tree the Clean Structured Content Option cleans ([`Place::cleaned`]).
fn dummied_place() -> impl Strategy<Value = Place> {
    prop_oneof![
        Just(Place::Content),
        Just(Place::Nested),
        Just(Place::Context),
        Just(Place::Undecoded),
    ]
}

/// Sequences that may hold an undecoded value, each with another action: none, `X/Z/U*`, `D`,
/// `X` (or `C` with the Clean Descriptors Option).
const UNDECODED: [Tag; 4] = [
    tags::REFERENCED_INSTANCE_SEQUENCE,
    tags::SOURCE_IMAGE_SEQUENCE,
    tags::PERSON_IDENTIFICATION_CODE_SEQUENCE,
    tags::REQUEST_ATTRIBUTES_SEQUENCE,
];

const SOP_CLASSES: [Option<&str>; 4] = [
    None,
    Some(uids::CT_IMAGE_STORAGE),
    Some(uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE),
    Some(uids::ENHANCED_XA_IMAGE_STORAGE),
];

/// The options that remove or replace no less than the Basic Profile does.
const CLEANING: [ProfileOption; 4] = [
    ProfileOption::RetainSafePrivate,
    ProfileOption::CleanDescriptors,
    ProfileOption::CleanStructuredContent,
    ProfileOption::CleanGraphics,
];

fn place() -> impl Strategy<Value = Place> {
    prop_oneof![
        Just(Place::Top),
        Just(Place::Unlisted),
        Just(Place::Referenced),
        Just(Place::Private),
        Just(Place::Content),
        Just(Place::Nested),
        Just(Place::Context),
        Just(Place::Undecoded),
    ]
}

/// A private sequence of Table E.3.10-1, and the creator of its block.
const SAFE_SEQUENCE: Tag = Tag::new(0x2001, 0x105F);
const SAFE_CREATOR: &[u8] = b"Philips Imaging DD 001";

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    // Covers: REQ-DEID-0002
    #[test]
    fn no_original_value_remains(
        picks in prop::collection::vec((any::<prop::sample::Index>(), place()), 1..24),
        sop_class in 0..SOP_CLASSES.len(),
        option_bits in 0u8..16,
        free in prop::collection::vec((any::<prop::sample::Index>(), dummied_place()), 0..12),
        private_values in prop::collection::vec((any::<bool>(), place()), 0..4),
        undecoded in 0..UNDECODED.len(),
    ) {
        let options: Options = CLEANING
            .iter()
            .enumerate()
            .filter(|(bit, _)| option_bits & (1 << bit) != 0)
            .map(|(_, option)| *option)
            .collect();
        let structured = options.contains(ProfileOption::CleanStructuredContent);
        let rows = text_rows();
        prop_assert!(rows.len() > 500, "{} rows", rows.len());
        let unlisted_rows = unlisted_text();
        prop_assert!(unlisted_rows.len() > 250, "{} unlisted", unlisted_rows.len());
        let mut set = Dataset::new();
        if let Some(uid) = SOP_CLASSES[sop_class] {
            set.set_uid(tags::SOP_CLASS_UID, uid).unwrap();
        }
        let mut unlisted = Dataset::new();
        let mut referenced = Dataset::new();
        let mut private = Dataset::new();
        private.insert(DataElement::bytes(Tag::new(0x2001, 0x0010), Vr::Lo, SAFE_CREATOR.to_vec()));
        let mut content = Dataset::new();
        let mut nested = Dataset::new();
        let mut context = Dataset::new();
        // The bytes of an item, as the value of a UN sequence: the markers within as they are.
        let mut undecoded_value = b"\xFE\xFF\x00\xE0\xFF\xFF\xFF\xFF".to_vec();
        let mut markers = Vec::new();
        let mut elements = Vec::new();
        for (index, (pick, place)) in picks.iter().enumerate() {
            let (tag, vr) = rows[pick.index(rows.len())];
            let value = marker(index, vr);
            markers.push(value.clone());
            elements.push((*place, DataElement::bytes(tag, vr, value)));
        }
        for (index, (pick, place)) in free.iter().enumerate() {
            let (tag, vr) = unlisted_rows[pick.index(unlisted_rows.len())];
            let value = marker(200 + index, vr);
            if !(structured && place.cleaned()) {
                markers.push(value.clone());
            }
            elements.push((*place, DataElement::bytes(tag, vr, value)));
        }
        // Private elements no table lists, with and without a creator, at any depth.
        for (index, (with_creator, place)) in private_values.iter().enumerate() {
            let value = marker(100 + index, Vr::Lo);
            markers.push(value.clone());
            let block = 0x10 + u16::try_from(index).unwrap();
            if *with_creator {
                let creator = DataElement::bytes(Tag::new(0x0009, block), Vr::Lo, b"ACME 1.1".to_vec());
                elements.push((*place, creator));
            }
            elements.push((*place, DataElement::bytes(Tag::new(0x0009, block << 8), Vr::Lo, value)));
        }
        for (place, element) in elements {
            let target = match place {
                Place::Top => &mut set,
                Place::Unlisted => &mut unlisted,
                Place::Referenced => &mut referenced,
                Place::Private => &mut private,
                Place::Content => &mut content,
                Place::Nested => &mut nested,
                Place::Context => &mut context,
                Place::Undecoded => {
                    undecoded_value.extend_from_slice(element.value_bytes().unwrap_or_default());
                    continue;
                }
            };
            target.insert(element);
        }
        content.insert(DataElement::sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, vec![nested]));
        set.insert(DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![unlisted]));
        set.insert(DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![referenced]));
        set.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![content]));
        set.insert(DataElement::sequence(tags::ACQUISITION_CONTEXT_SEQUENCE, vec![context]));
        set.insert(DataElement::bytes(UNDECODED[undecoded], Vr::Un, undecoded_value));
        set.insert(DataElement::bytes(Tag::new(0x2001, 0x0010), Vr::Lo, SAFE_CREATOR.to_vec()));
        set.insert(DataElement::new(SAFE_SEQUENCE, Vr::Sq, Value::Sequence(vec![private])));

        Deidentifier::new(Profile::new(options).unwrap()).deidentify(&mut set).unwrap();

        let mut out = Vec::new();
        all_bytes(&set, &mut out);
        for value in &markers {
            let trimmed = value.strip_suffix(b" ").or_else(|| value.strip_suffix(b"\0")).unwrap_or(value);
            prop_assert!(!contains(&out, trimmed), "{} remains", String::from_utf8_lossy(trimmed));
        }
    }
}
