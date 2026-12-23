//! The keys of a directory record, taken from an instance by the key tables of PS3.3 §F.5.

use crate::core::{CharacterRepertoire, Tag, Vr};
use crate::dictionary::tags;
use crate::iod::{AttributeType, Entry, Macro, module_by_section};
use crate::object::dicomdir::RecordType;
use crate::object::{DataElement, Dataset, Value};

use crate::fileset::InstanceError;

/// Relationship Type (0040,A010) of the Content Items that the Content Sequence (0040,A730) of an
/// SR DOCUMENT or KEY OBJECT DOC record holds: "All, and only, Content Items with the HAS CONCEPT
/// MOD relationship from the root Content Item" (PS3.3 Tables F.5-25 and F.5-26).
const HAS_CONCEPT_MOD: &[u8] = b"HAS CONCEPT MOD";

/// ESC, which starts the escape sequence of a code extension (PS3.5 §6.1.2.5).
const ESC: u8 = 0x1B;

/// The key table of `record_type`, PS3.3 Tables F.5-1 to F.5-49: the macro that ">Include Record
/// Selection Keys" of the Directory Record Sequence (0004,1220) selects by Directory Record Type
/// (0004,1430) in the Directory Information Module (PS3.3 §F.3.2.2, Table F.3-3). `None` for
/// PRIVATE, which has none.
pub(in crate::fileset) fn key_table(record_type: RecordType) -> Option<&'static Macro> {
    let module = module_by_section("F.3.2.2")?;
    let records = module.entries.iter().find_map(|entry| match entry {
        Entry::Attribute(attribute) if attribute.tag == tags::DIRECTORY_RECORD_SEQUENCE => {
            Some(attribute)
        }
        _ => None,
    })?;
    records.items.iter().find_map(|entry| match entry {
        Entry::Select(selection) => selection.case(record_type.as_str()),
        _ => None,
    })
}

/// The keys of `record_type` that are taken from an instance, with their types: the attributes
/// at the top level of its key table, macro inclusions expanded, each once. Not among them:
/// Specific Character Set (0008,0005), which a record holds when its keys need it
/// ([`record_keys`]); Icon Image Sequence (0088,0200), an icon image (PS3.3 §F.7) not made here;
/// and the rows that stand for any other attribute of the IE's modules, which are not copied.
fn keys(record_type: RecordType) -> Vec<(Tag, AttributeType)> {
    let mut keys: Vec<(Tag, AttributeType)> = Vec::new();
    let Some(table) = key_table(record_type) else {
        return keys;
    };
    for flat in table.flatten().filter(|flat| flat.depth == 0) {
        let tag = flat.attribute.tag;
        if tag == tags::SPECIFIC_CHARACTER_SET
            || tag == tags::ICON_IMAGE_SEQUENCE
            || keys.iter().any(|(seen, _)| *seen == tag)
        {
            continue;
        }
        keys.push((tag, flat.attribute.kind));
    }
    keys
}

/// Reads an element of the instance into the record: an owned copy, with its values left unread
/// read, or the error that says why it cannot be.
pub(in crate::fileset) type Loader<'l> =
    dyn FnMut(&DataElement<'_>) -> Result<DataElement<'static>, InstanceError> + 'l;

/// The keys of a record of `record_type` taken from `dataset`, the data set of an instance, by
/// the key table of PS3.3 §F.5 (see [`keys`]):
/// - a Type 1 key absent or empty is [`InstanceError::MissingKey`];
/// - a Type 2 key absent is written empty;
/// - a key of Type 1C, 2C or 3 is copied where the instance has it;
/// - a key absent where `dataset` was not read ([`Dataset::unread_from`]) is
///   [`InstanceError::Unread`]: whether the instance has it is not known.
///
/// Values are copied as read; `load` makes each copy. The Content Sequence (0040,A730) of an SR
/// DOCUMENT or KEY OBJECT DOC record holds the Content Items with the relationship HAS CONCEPT MOD
/// only, and is left out without any (PS3.3 Tables F.5-25 and F.5-26). The instance's Specific
/// Character Set (0008,0005) is copied too where a key uses a character beyond the default
/// repertoire: a value of a VR the set applies to holds a byte of 80H or above, or an ESC (1BH)
/// of a code extension (PS3.3 Table F.5-1 and the others: "Required if an extended or replacement
/// character set is used in one of the Keys"); or, where the set replaces ISO 646 in G0 (JIS X
/// 0201 Romaji, [`ROMAJI_G0`]), any such value that is not empty. Otherwise it is left out, as a
/// Type 1C attribute whose condition does not hold is (PS3.5 §7.4.2). An unread Relationship
/// Type (0040,A010) in the Content Sequence is [`InstanceError::Unread`].
pub(in crate::fileset) fn record_keys(
    record_type: RecordType,
    dataset: &Dataset<'_>,
    load: &mut Loader<'_>,
) -> Result<Dataset<'static>, InstanceError> {
    let mut record = Dataset::new();
    for (tag, kind) in keys(record_type) {
        let Some(element) = dataset.get(tag) else {
            if dataset.unread_from().is_some_and(|from| tag >= from) {
                return Err(InstanceError::Unread { tag });
            }
            match kind {
                AttributeType::One => {
                    return Err(InstanceError::MissingKey { record_type, tag });
                }
                AttributeType::Two => {
                    record.insert(empty(tag));
                }
                AttributeType::OneC | AttributeType::TwoC | AttributeType::Three => {}
            }
            continue;
        };
        if kind == AttributeType::One && is_empty(element) {
            return Err(InstanceError::MissingKey { record_type, tag });
        }
        if tag == tags::CONTENT_SEQUENCE
            && matches!(
                record_type,
                RecordType::SrDocument | RecordType::KeyObjectDoc
            )
        {
            if let Some(modifiers) = concept_modifiers(element)? {
                record.insert(load(&modifiers)?);
            }
            continue;
        }
        record.insert(load(element)?);
    }
    if let Some(character_set) = dataset.get(tags::SPECIFIC_CHARACTER_SET)
        && !is_empty(character_set)
    {
        let character_set = load(character_set)?;
        let replaces_g0 = character_set.value_bytes().is_some_and(replaces_default_g0);
        if uses_character_set(&record, replaces_g0) {
            record.insert(character_set);
        }
    }
    Ok(record)
}

/// The items of the Content Sequence `element` whose Relationship Type (0040,A010) is HAS
/// CONCEPT MOD, as a Content Sequence; `None` if it has none.
///
/// # Errors
/// [`InstanceError::Unread`] if the Relationship Type of an item was left unread: which items
/// belong is not known.
fn concept_modifiers<'a>(
    element: &DataElement<'a>,
) -> Result<Option<DataElement<'a>>, InstanceError> {
    let Some(items) = element.items() else {
        return Ok(None);
    };
    let mut modifiers: Vec<Dataset<'a>> = Vec::new();
    for item in items {
        let relationship = item.get(tags::RELATIONSHIP_TYPE);
        if relationship.is_some_and(DataElement::is_deferred) {
            return Err(InstanceError::Unread {
                tag: tags::RELATIONSHIP_TYPE,
            });
        }
        if relationship
            .and_then(DataElement::value_bytes)
            .is_some_and(|value| trim(value) == HAS_CONCEPT_MOD)
        {
            modifiers.push(item.clone());
        }
    }
    Ok((!modifiers.is_empty()).then(|| {
        DataElement::sequence(element.tag, modifiers)
            .with_sequence_length(element.sequence_length())
    }))
}

/// The Defined Terms of Specific Character Set (0008,0005) whose G0 is JIS X 0201 Romaji
/// (ISO-IR 14), not ISO 646 (PS3.3 §C.12.1.1.2, Tables C.12-2 and C.12-3): a replacement
/// character set that gives some bytes below 80H another character (5CH a YEN SIGN, 7EH an
/// OVERLINE), so that a value of those bytes alone uses it.
const ROMAJI_G0: [&[u8]; 2] = [b"ISO_IR 13", b"ISO 2022 IR 13"];

/// Whether the Specific Character Set value `value` replaces the default repertoire in G0 from
/// the start of each value: its first value, which sets the initial state (PS3.5 §6.1.2.5.3), is
/// one of [`ROMAJI_G0`].
fn replaces_default_g0(value: &[u8]) -> bool {
    let first = value.split(|&b| b == b'\\').next().unwrap_or_default();
    ROMAJI_G0.contains(&trim(first))
}

/// Whether the keys `record` use the instance's Specific Character Set: where it replaces the
/// default repertoire in G0 (`replaces_g0`), any value of a VR the set applies to that is not
/// empty, at any depth; otherwise one with a character beyond it ([`uses_extended_characters`]).
fn uses_character_set(record: &Dataset<'_>, replaces_g0: bool) -> bool {
    if !replaces_g0 {
        return uses_extended_characters(record);
    }
    record.iter().any(|element| match &element.value {
        Value::Sequence(items) => items.iter().any(|item| uses_character_set(item, true)),
        _ => element.vr.uses_specific_character_set() && !is_empty(element),
    })
}

/// A Type 2 key the instance lacks, written zero-length in the VR of the data dictionary (PS3.5
/// §7.4.3).
fn empty(tag: Tag) -> DataElement<'static> {
    match crate::dictionary::get(tag).and_then(crate::dictionary::Entry::vr) {
        Some(Vr::Sq) => DataElement::sequence(tag, Vec::new()),
        vr => DataElement::bytes(tag, vr.unwrap_or(Vr::Un), Vec::new()),
    }
}

/// Whether `element` has no value: zero length, a character string of padding only, or a
/// sequence without items (PS3.5 §7.4.1). A value left unread has one.
pub(in crate::fileset) fn is_empty(element: &DataElement<'_>) -> bool {
    match &element.value {
        Value::Bytes(bytes) if element.vr.repertoire() != CharacterRepertoire::NotApplicable => {
            trim(bytes).is_empty()
        }
        Value::Bytes(bytes) => bytes.is_empty(),
        Value::Sequence(items) => items.is_empty(),
        Value::Encapsulated(_) | Value::Deferred(_) | Value::DeferredEncapsulated(_) => false,
    }
}

/// `value` without the leading and trailing spaces and the trailing NULs that pad it (PS3.5
/// §6.2).
pub(in crate::fileset) fn trim(value: &[u8]) -> &[u8] {
    let end = value
        .iter()
        .rposition(|&b| b != b' ' && b != 0)
        .map_or(0, |last| last + 1);
    let value = value.get(..end).unwrap_or_default();
    let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
    value.get(start..).unwrap_or_default()
}

/// Whether `dataset` holds, at any depth, a value of a VR that Specific Character Set (0008,0005)
/// applies to (PS3.5 §6.1.2.3) with a character beyond the default repertoire (ISO 646, PS3.5
/// §6.1.2.1): a byte of 80H or above, or an ESC (1BH) that starts a code extension (PS3.5
/// §6.1.2.5). A value left unread may hold one.
fn uses_extended_characters(dataset: &Dataset<'_>) -> bool {
    dataset.iter().any(|element| match &element.value {
        Value::Sequence(items) => items.iter().any(uses_extended_characters),
        Value::Bytes(bytes) => {
            element.vr.uses_specific_character_set() && bytes.iter().any(|&b| b >= 0x80 || b == ESC)
        }
        Value::Deferred(_) => element.vr.uses_specific_character_set(),
        Value::Encapsulated(_) | Value::DeferredEncapsulated(_) => false,
    })
}

/// Whether `element`, or an element in its items at any depth, has a value left unread.
pub(in crate::fileset) fn has_unread(element: &DataElement<'_>) -> bool {
    element.is_deferred()
        || element
            .items()
            .is_some_and(|items| items.iter().any(|item| item.iter().any(has_unread)))
}

/// The offset in the source of the first value of `element` left unread, at any depth, in the
/// order the source holds them: where loading it starts.
pub(in crate::fileset) fn first_unread_offset(element: &DataElement<'_>) -> Option<u64> {
    match &element.value {
        Value::Deferred(deferred) => Some(deferred.range.offset),
        Value::DeferredEncapsulated(deferred) => Some(deferred.offset_table.offset),
        Value::Sequence(items) => items
            .iter()
            .flat_map(|item| item.iter())
            .find_map(first_unread_offset),
        Value::Bytes(_) | Value::Encapsulated(_) => None,
    }
}

/// An owned copy of `element`, its items, at any depth, no longer recording where they were read:
/// where a writer places them is its own (PS3.3 §F.3.2.2), and the item offsets of an instance
/// mean nothing in a DICOMDIR.
pub(in crate::fileset) fn detach(element: &DataElement<'_>) -> DataElement<'static> {
    match element.items() {
        Some(items) => DataElement::sequence(element.tag, items.iter().map(detach_item).collect())
            .with_sequence_length(element.sequence_length()),
        None => element.clone().into_owned(),
    }
}

/// An owned copy of the sequence item `item`: see [`detach`].
fn detach_item(item: &Dataset<'_>) -> Dataset<'static> {
    let mut copy = Dataset::new();
    for element in item {
        copy.insert(detach(element));
    }
    copy.set_item_length(item.item_length());
    copy.set_unread_from(item.unread_from());
    copy
}

#[cfg(test)]
mod tests;
