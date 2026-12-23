use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::ByteOrder;
use crate::iod::AttributeType;
use crate::object::dicomdir::RecordType;
use crate::object::{ByteRange, DataElement, Dataset, DeferredValue, Value};

use super::{
    detach, first_unread_offset, is_empty, key_table, keys, record_keys, trim,
    uses_extended_characters,
};
use crate::fileset::InstanceError;

/// A [`Loader`](super::Loader) of values all read, as `add_file` takes them.
#[allow(
    clippy::unnecessary_wraps,
    reason = "a loader, whose type allows a failure"
)]
fn copy(element: &DataElement<'_>) -> Result<DataElement<'static>, InstanceError> {
    Ok(detach(element))
}

#[test]
fn the_keys_are_those_of_the_table_of_f_5() {
    // Covers: REQ-PARSE-0015
    assert_eq!(
        keys(RecordType::Patient),
        [
            (tags::PATIENT_NAME, AttributeType::Two),
            (tags::PATIENT_ID, AttributeType::One)
        ]
    );
    assert_eq!(
        keys(RecordType::Series),
        [
            (tags::MODALITY, AttributeType::One),
            (tags::SERIES_INSTANCE_UID, AttributeType::One),
            (tags::SERIES_NUMBER, AttributeType::One)
        ],
        "neither Specific Character Set nor the icon image"
    );
    // A macro's keys count: the Content Identification Macro of Table F.5-29.
    let registration = keys(RecordType::Registration);
    for tag in [
        tags::CONTENT_DATE,
        tags::INSTANCE_NUMBER,
        tags::CONTENT_LABEL,
        tags::CONTENT_CREATOR_NAME,
    ] {
        assert!(registration.iter().any(|(t, _)| *t == tag), "{tag}");
    }
    assert_eq!(key_table(RecordType::Image).map(|t| t.table), Some("F.5-4"));
    assert!(key_table(RecordType::Private).is_none());
    assert!(keys(RecordType::Private).is_empty());
}

#[test]
fn padding_is_no_value() {
    assert_eq!(trim(b"  AB C \0"), b"AB C");
    assert_eq!(trim(b"\0\0"), b"");
    assert_eq!(trim(b""), b"");
    assert!(is_empty(&DataElement::bytes(
        tags::PATIENT_ID,
        Vr::Lo,
        &b"  "[..]
    )));
    assert!(is_empty(&DataElement::bytes(
        tags::STUDY_INSTANCE_UID,
        Vr::Ui,
        &b"\0\0"[..]
    )));
    assert!(
        !is_empty(&DataElement::bytes(tags::ROWS, Vr::Us, &[0, 0][..])),
        "zero is a value"
    );
    assert!(is_empty(&DataElement::bytes(
        tags::ROWS,
        Vr::Us,
        Vec::new()
    )));
    assert!(is_empty(&DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        Vec::new()
    )));
}

#[test]
fn extended_characters_are_those_beyond_the_default_repertoire() {
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::SERIES_DESCRIPTION,
        Vr::Lo,
        &b"plain ASCII "[..],
    ));
    assert!(!uses_extended_characters(&set), "the default repertoire");
    set.insert(DataElement::bytes(
        tags::STATION_NAME,
        Vr::Sh,
        &b"\xE9t\xE9"[..],
    ));
    set.insert(DataElement::bytes(
        tags::SERIES_DESCRIPTION,
        Vr::Lo,
        &b"x "[..],
    ));
    assert!(uses_extended_characters(&set), "a byte of 80H or above");
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::MANUFACTURER_MODEL_NAME,
        Vr::Ut,
        &b"\x1B$B"[..],
    ));
    assert!(uses_extended_characters(&set), "an escape sequence");
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1000),
        Vr::Ob,
        &[0xFF, 0x1B][..],
    ));
    set.insert(DataElement::bytes(tags::MODALITY, Vr::Cs, &b"\xE9 "[..]));
    assert!(
        !uses_extended_characters(&set),
        "OB and CS are not text of the set"
    );
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::CODE_MEANING,
        Vr::Lo,
        &b"\xFC "[..],
    ));
    set.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![item],
    ));
    assert!(uses_extended_characters(&set), "in an item");
}

#[test]
fn type_1_absent_or_empty_is_refused_type_2_written_empty() {
    // Covers: REQ-PARSE-0015
    let mut instance = Dataset::new();
    assert_eq!(
        record_keys(RecordType::Patient, &instance, &mut copy),
        Err(InstanceError::MissingKey {
            record_type: RecordType::Patient,
            tag: tags::PATIENT_ID
        })
    );
    instance.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &b"  "[..]));
    assert_eq!(
        record_keys(RecordType::Patient, &instance, &mut copy),
        Err(InstanceError::MissingKey {
            record_type: RecordType::Patient,
            tag: tags::PATIENT_ID
        }),
        "empty"
    );
    instance.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &b"12"[..]));
    instance.insert(DataElement::bytes(
        tags::PATIENT_BIRTH_DATE,
        Vr::Da,
        &b"20000101"[..],
    ));
    let record = record_keys(RecordType::Patient, &instance, &mut copy).expect("keys");
    assert_eq!(
        record
            .get(tags::PATIENT_NAME)
            .map(|e| (e.vr, e.value_len())),
        Some((Vr::Pn, 0))
    );
    assert!(
        record.get(tags::PATIENT_BIRTH_DATE).is_none(),
        "any other attribute of the IE is not copied"
    );
    assert_eq!(record.len(), 2);
}

#[test]
fn a_key_past_where_the_read_stopped_is_unread() {
    // Covers: REQ-PARSE-0015
    let mut instance = Dataset::new();
    instance.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"A^B "[..]));
    instance.set_unread_from(Some(tags::PATIENT_ID));
    assert_eq!(
        record_keys(RecordType::Patient, &instance, &mut copy),
        Err(InstanceError::Unread {
            tag: tags::PATIENT_ID
        })
    );
}

#[test]
fn an_sr_record_holds_the_concept_modifiers_of_the_root_only() {
    // Covers: REQ-PARSE-0015
    let item = |relationship: &'static [u8], meaning: &'static [u8]| {
        let mut item = Dataset::new();
        item.insert(DataElement::bytes(
            tags::RELATIONSHIP_TYPE,
            Vr::Cs,
            relationship,
        ));
        item.insert(DataElement::bytes(tags::CODE_MEANING, Vr::Lo, meaning));
        item
    };
    let mut instance = Dataset::new();
    for (tag, vr, value) in [
        (tags::INSTANCE_NUMBER, Vr::Is, &b"1 "[..]),
        (tags::CONTENT_DATE, Vr::Da, b"20240301"),
        (tags::CONTENT_TIME, Vr::Tm, b"120000"),
    ] {
        instance.insert(DataElement::bytes(tag, vr, value));
    }
    instance.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![item(b"", b"title ")],
    ));
    instance.insert(DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![
            item(b"CONTAINS", b"finding "),
            item(b"HAS CONCEPT MOD ", b"language"),
            item(b"HAS OBS CONTEXT ", b"observer"),
        ],
    ));
    let record = record_keys(RecordType::KeyObjectDoc, &instance, &mut copy).expect("keys");
    let content = record
        .get(tags::CONTENT_SEQUENCE)
        .and_then(DataElement::items)
        .expect("the modifiers");
    assert_eq!(content, [item(b"HAS CONCEPT MOD ", b"language")]);

    instance.insert(DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![item(b"CONTAINS", b"finding ")],
    ));
    let record = record_keys(RecordType::KeyObjectDoc, &instance, &mut copy).expect("keys");
    assert!(
        record.get(tags::CONTENT_SEQUENCE).is_none(),
        "1C, none to hold"
    );
}

#[test]
fn specific_character_set_goes_with_extended_characters_only() {
    // Covers: REQ-PARSE-0015
    let mut instance = Dataset::new();
    instance.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        &b"ISO_IR 100"[..],
    ));
    instance.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &b"12"[..]));
    let ascii = record_keys(RecordType::Patient, &instance, &mut copy).expect("keys");
    assert!(
        ascii.get(tags::SPECIFIC_CHARACTER_SET).is_none(),
        "keys of the default repertoire use no other set (PS3.5 7.4.2)"
    );
    instance.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        &b"M\xFCller^Hans"[..],
    ));
    let latin1 = record_keys(RecordType::Patient, &instance, &mut copy).expect("keys");
    assert_eq!(
        latin1
            .get(tags::SPECIFIC_CHARACTER_SET)
            .and_then(DataElement::value_bytes),
        Some(&b"ISO_IR 100"[..])
    );
}

#[test]
fn a_relationship_type_left_unread_is_unread() {
    // Covers: REQ-PARSE-0015
    let mut item = Dataset::new();
    item.insert(DataElement::new(
        tags::RELATIONSHIP_TYPE,
        Vr::Cs,
        Value::Deferred(DeferredValue {
            range: ByteRange {
                offset: 100,
                length: 16,
            },
            byte_order: ByteOrder::LittleEndian,
        }),
    ));
    let mut instance = Dataset::new();
    for (tag, vr, value) in [
        (tags::INSTANCE_NUMBER, Vr::Is, &b"1 "[..]),
        (tags::CONTENT_DATE, Vr::Da, b"20240301"),
        (tags::CONTENT_TIME, Vr::Tm, b"120000"),
    ] {
        instance.insert(DataElement::bytes(tag, vr, value));
    }
    let mut title = Dataset::new();
    title.insert(DataElement::bytes(
        tags::CODE_MEANING,
        Vr::Lo,
        &b"title "[..],
    ));
    instance.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![title],
    ));
    instance.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    assert_eq!(
        record_keys(RecordType::KeyObjectDoc, &instance, &mut copy),
        Err(InstanceError::Unread {
            tag: tags::RELATIONSHIP_TYPE
        }),
        "whether the item is a concept modifier is not known"
    );
}

#[test]
fn loading_starts_at_the_first_value_left_unread() {
    let deferred = |offset| {
        DataElement::new(
            tags::CODE_MEANING,
            Vr::Lo,
            Value::Deferred(DeferredValue {
                range: ByteRange { offset, length: 8 },
                byte_order: ByteOrder::LittleEndian,
            }),
        )
    };
    assert_eq!(first_unread_offset(&deferred(40)), Some(40));
    let mut read = Dataset::new();
    read.insert(DataElement::bytes(tags::CODE_VALUE, Vr::Sh, &b"1 "[..]));
    let mut unread = Dataset::new();
    unread.insert(deferred(300));
    let sequence =
        DataElement::sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, vec![read.clone(), unread]);
    assert_eq!(first_unread_offset(&sequence), Some(300), "in an item");
    let all_read = DataElement::sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, vec![read]);
    assert_eq!(first_unread_offset(&all_read), None);
}

#[test]
fn a_replacement_g0_makes_any_text_use_the_character_set() {
    // Covers: REQ-PARSE-0015
    let charset = |value: &'static [u8]| {
        let mut instance = Dataset::new();
        instance.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            value,
        ));
        instance.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, &b"12"[..]));
        record_keys(RecordType::Patient, &instance, &mut copy)
            .expect("keys")
            .get(tags::SPECIFIC_CHARACTER_SET)
            .and_then(DataElement::value_bytes)
            .map(<[u8]>::to_vec)
    };
    // JIS X 0201 Romaji in G0 (PS3.3 §C.12.1.1.2): 5CH is a YEN SIGN, so ASCII bytes use it.
    assert_eq!(charset(b"ISO_IR 13 "), Some(b"ISO_IR 13 ".to_vec()));
    assert_eq!(
        charset(b"ISO 2022 IR 13\\ISO 2022 IR 87"),
        Some(b"ISO 2022 IR 13\\ISO 2022 IR 87".to_vec())
    );
    // ISO 646 in G0 from the start of each value: ASCII bytes do not use the set.
    assert_eq!(charset(b"ISO_IR 100"), None);
    assert_eq!(charset(b"\\ISO 2022 IR 13"), None);
}

#[test]
fn a_copy_forgets_where_its_items_were_read() {
    let mut item = Dataset::new();
    item.set_item_offset(Some(1234));
    item.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        &b"X "[..],
    ));
    let mut nested = Dataset::new();
    nested.set_item_offset(Some(99));
    item.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![nested],
    ));
    let element = DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item.clone()]);
    let copy = detach(&element);
    assert_eq!(copy, element, "the same elements");
    let items = copy.items().expect("items");
    assert_eq!(items[0].item_offset(), None);
    let inner = items[0]
        .get(tags::CONCEPT_NAME_CODE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("inner");
    assert_eq!(inner[0].item_offset(), None);
}
