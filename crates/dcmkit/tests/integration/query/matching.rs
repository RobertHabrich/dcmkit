//! Matching data sets against queries, per kind of matching and VR (PS3.4 §C.2.2.2), and the
//! response Identifier of a match (PS3.4 §C.4.1.1.3.2).

use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::query::{Key, KeyValue, Level, MatchOptions, Matching, Model, Query, View};

/// A data set of `elements`, each a tag, VR and value field.
fn dataset(elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
    let mut set = Dataset::new();
    for &(tag, vr, value) in elements {
        set.insert(DataElement::bytes(tag, vr, value.to_vec()));
    }
    set
}

/// A Study Root study query with the Unique Key universal and `key`.
fn query(key: Key) -> Query {
    Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui).unwrap())
        .with_key(key)
}

fn single(tag: Tag, vr: Vr, value: &str) -> Query {
    query(Key::new(tag, vr, Matching::Single(KeyValue::Text(value.into()))).unwrap())
}

fn wild(tag: Tag, vr: Vr, pattern: &str) -> Query {
    query(Key::new(tag, vr, Matching::WildCard(pattern.into())).unwrap())
}

fn range(tag: Tag, vr: Vr, from: Option<&str>, to: Option<&str>) -> Query {
    let matching = Matching::Range {
        from: from.map(Into::into),
        to: to.map(Into::into),
    };
    query(Key::new(tag, vr, matching).unwrap())
}

/// Whether `query` matches a data set with `tag` of `vr` holding `value`.
fn matches(query: &Query, tag: Tag, vr: Vr, value: &[u8]) -> bool {
    query.matches(&dataset(&[
        (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
        (tag, vr, value),
    ]))
}

// Covers: REQ-SVC-0003
#[test]
fn single_value_matching_is_exact_and_case_sensitive() {
    let q = single(tags::ACCESSION_NUMBER, Vr::Sh, "A123");
    assert!(matches(&q, tags::ACCESSION_NUMBER, Vr::Sh, b"A123"));
    assert!(
        matches(&q, tags::ACCESSION_NUMBER, Vr::Sh, b" A123 "),
        "spaces are padding"
    );
    assert!(!matches(&q, tags::ACCESSION_NUMBER, Vr::Sh, b"a123"));
    assert!(!matches(&q, tags::ACCESSION_NUMBER, Vr::Sh, b"A1234 "));

    let q = single(tags::MODALITIES_IN_STUDY, Vr::Cs, "CT");
    assert!(
        matches(&q, tags::MODALITIES_IN_STUDY, Vr::Cs, b"MR\\CT "),
        "one of several values"
    );
    assert!(!matches(&q, tags::MODALITIES_IN_STUDY, Vr::Cs, b"MR\\PT "));
}

// Covers: REQ-SVC-0003
#[test]
fn person_names_match_regardless_of_case_unless_asked() {
    let q = single(tags::PATIENT_NAME, Vr::Pn, "Doe^John");
    assert!(matches(&q, tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"));
    assert!(
        matches(&q, tags::PATIENT_NAME, Vr::Pn, b"doe^john^^^ "),
        "trailing components"
    );
    assert!(!matches(&q, tags::PATIENT_NAME, Vr::Pn, b"Doe^Jane"));
    let data = dataset(&[
        (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
        (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    ]);
    let literal = MatchOptions::new().with_case_sensitive_person_names(true);
    assert!(!q.matches_with(&data, literal));

    let w = wild(tags::PATIENT_NAME, Vr::Pn, "doe*");
    assert!(w.matches(&data));
    assert!(!w.matches_with(&data, literal));
}

// Covers: REQ-SVC-0003
#[test]
fn wild_card_matching_of_each_vr() {
    for (tag, vr) in [
        (tags::PATIENT_ID, Vr::Lo),
        (tags::ACCESSION_NUMBER, Vr::Sh),
        (tags::STUDY_DESCRIPTION, Vr::Lo),
        (tags::ADDITIONAL_PATIENT_HISTORY, Vr::Lt),
        (tags::RETRIEVE_AE_TITLE, Vr::Ae),
    ] {
        let q = wild(tag, vr, "AB?D*");
        assert!(matches(&q, tag, vr, b"ABCD"), "{vr}");
        assert!(matches(&q, tag, vr, b"ABXDEFG "), "{vr}");
        assert!(!matches(&q, tag, vr, b"ABD "), "{vr}");
        assert!(!matches(&q, tag, vr, b"abcd"), "{vr} is case-sensitive");
    }
    let q = wild(tags::MODALITIES_IN_STUDY, Vr::Cs, "M?");
    assert!(matches(&q, tags::MODALITIES_IN_STUDY, Vr::Cs, b"CT\\MR "));
    let all = wild(tags::PATIENT_NAME, Vr::Pn, "*");
    assert!(matches(&all, tags::PATIENT_NAME, Vr::Pn, b"Anyone"));
}

// Covers: REQ-SVC-0003
#[test]
fn universal_matching_matches_everything() {
    let q = query(Key::universal(tags::PATIENT_NAME, Vr::Pn).unwrap());
    assert!(matches(&q, tags::PATIENT_NAME, Vr::Pn, b"Doe"));
    assert!(matches(&q, tags::PATIENT_NAME, Vr::Pn, b""));
    assert!(q.matches(&dataset(&[(tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2\0")])));
}

// Covers: REQ-SVC-0003
#[test]
fn an_unknown_value_matches_but_a_unique_key_does_not() {
    // A Required Key of zero length, or absent, is unknown and matches (PS3.4 §C.2.2.1.2).
    let q = single(tags::ACCESSION_NUMBER, Vr::Sh, "A123");
    assert!(matches(&q, tags::ACCESSION_NUMBER, Vr::Sh, b""));
    assert!(q.matches(&dataset(&[(tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2\0")])));
    // Every entity has its Unique Key; one without matches no value of it.
    let unique = Query::new(Model::StudyRoot, Level::Study).with_key(
        Key::new(
            tags::STUDY_INSTANCE_UID,
            Vr::Ui,
            Matching::Single(KeyValue::Text("1.2.3".into())),
        )
        .unwrap(),
    );
    assert!(!unique.matches(&Dataset::new()));
}

// Covers: REQ-SVC-0003
#[test]
fn list_of_uid_matching_matches_any_of_them() {
    let uids = ["1.2.3", "1.2.4"].map(|u| Uid::new(u).unwrap()).to_vec();
    let q = Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::new(tags::STUDY_INSTANCE_UID, Vr::Ui, Matching::UidList(uids)).unwrap());
    let study = |uid: &[u8]| dataset(&[(tags::STUDY_INSTANCE_UID, Vr::Ui, uid)]);
    assert!(q.matches(&study(b"1.2.3\0")));
    assert!(q.matches(&study(b"1.2.4\0")));
    assert!(!q.matches(&study(b"1.2.5\0")));
    assert!(!q.matches(&study(b"1.2.34\0")));
    let one = Query::new(Model::StudyRoot, Level::Study).with_key(
        Key::new(
            tags::STUDY_INSTANCE_UID,
            Vr::Ui,
            Matching::Single(KeyValue::Text("1.2.3".into())),
        )
        .unwrap(),
    );
    assert!(one.matches(&study(b"1.2.3\0")));
    assert!(!one.matches(&study(b"1.2.30")));
}

// Covers: REQ-SVC-0003
#[test]
fn dates_and_times_match_by_meaning() {
    let q = single(tags::STUDY_TIME, Vr::Tm, "2230");
    assert!(matches(&q, tags::STUDY_TIME, Vr::Tm, b"223000"));
    assert!(matches(&q, tags::STUDY_TIME, Vr::Tm, b"223000.000 "));
    assert!(!matches(&q, tags::STUDY_TIME, Vr::Tm, b"223001"));
    let q = single(tags::STUDY_DATE, Vr::Da, "20240315");
    assert!(matches(&q, tags::STUDY_DATE, Vr::Da, b"20240315"));
    assert!(!matches(&q, tags::STUDY_DATE, Vr::Da, b"20240316"));
    let q = single(tags::STUDY_UPDATE_DATE_TIME, Vr::Dt, "19980128103000+0000");
    assert!(matches(
        &q,
        tags::STUDY_UPDATE_DATE_TIME,
        Vr::Dt,
        b"19980128073000-0300 "
    ));
    assert!(!matches(
        &q,
        tags::STUDY_UPDATE_DATE_TIME,
        Vr::Dt,
        b"19980128103000-0300 "
    ));
}

// Covers: REQ-SVC-0003
#[test]
fn range_matching_of_dates_times_and_date_times() {
    let q = range(tags::STUDY_DATE, Vr::Da, Some("20240101"), Some("20240131"));
    assert!(matches(&q, tags::STUDY_DATE, Vr::Da, b"20240101"));
    assert!(matches(&q, tags::STUDY_DATE, Vr::Da, b"20240131"));
    assert!(!matches(&q, tags::STUDY_DATE, Vr::Da, b"20240201"));
    assert!(!matches(&q, tags::STUDY_DATE, Vr::Da, b"20231231"));
    let before = range(tags::STUDY_DATE, Vr::Da, None, Some("20240101"));
    assert!(matches(&before, tags::STUDY_DATE, Vr::Da, b"19000101"));
    assert!(!matches(&before, tags::STUDY_DATE, Vr::Da, b"20240102"));
    let after = range(tags::STUDY_DATE, Vr::Da, Some("20240101"), None);
    assert!(matches(&after, tags::STUDY_DATE, Vr::Da, b"99991231"));
    assert!(!matches(&after, tags::STUDY_DATE, Vr::Da, b"not a date"));

    let q = range(tags::STUDY_TIME, Vr::Tm, Some("1000"), Some("1030"));
    assert!(matches(&q, tags::STUDY_TIME, Vr::Tm, b"1000"));
    assert!(
        matches(&q, tags::STUDY_TIME, Vr::Tm, b"103059.5 "),
        "1030 lasts a minute"
    );
    assert!(!matches(&q, tags::STUDY_TIME, Vr::Tm, b"1031"));
    assert!(!matches(&q, tags::STUDY_TIME, Vr::Tm, b"095959"));

    let q = range(
        tags::STUDY_UPDATE_DATE_TIME,
        Vr::Dt,
        Some("2024"),
        Some("202402"),
    );
    assert!(matches(
        &q,
        tags::STUDY_UPDATE_DATE_TIME,
        Vr::Dt,
        b"20240229235959"
    ));
    assert!(!matches(
        &q,
        tags::STUDY_UPDATE_DATE_TIME,
        Vr::Dt,
        b"20240301"
    ));
}

// Covers: REQ-SVC-0003
#[test]
fn numbers_match_as_numbers_and_binary_values_byte_for_byte() {
    let q = query(
        Key::new(
            tags::PATIENT_WEIGHT,
            Vr::Ds,
            Matching::Single(KeyValue::Text("70".into())),
        )
        .unwrap(),
    );
    assert!(matches(&q, tags::PATIENT_WEIGHT, Vr::Ds, b"70.0"));
    assert!(matches(&q, tags::PATIENT_WEIGHT, Vr::Ds, b"+7E1"));
    assert!(!matches(&q, tags::PATIENT_WEIGHT, Vr::Ds, b"71"));
    let q = query(
        Key::new(
            tags::NUMBER_OF_STUDY_RELATED_SERIES,
            Vr::Is,
            Matching::Single(KeyValue::Text("7".into())),
        )
        .unwrap(),
    );
    assert!(matches(
        &q,
        tags::NUMBER_OF_STUDY_RELATED_SERIES,
        Vr::Is,
        b"007 "
    ));

    let rows = tags::ROWS;
    let q = query(Key::new(rows, Vr::Us, Matching::Single(KeyValue::Binary(vec![0, 2]))).unwrap());
    assert!(matches(&q, rows, Vr::Us, b"\x00\x02"));
    assert!(!matches(&q, rows, Vr::Us, b"\x00\x01"));
}

fn code_item(value: &[u8], meaning: &[u8]) -> Dataset<'static> {
    dataset(&[
        (tags::CODE_VALUE, Vr::Sh, value),
        (tags::CODING_SCHEME_DESIGNATOR, Vr::Sh, b"DCM "),
        (tags::CODE_MEANING, Vr::Lo, meaning),
    ])
}

fn procedure_query(keys: Vec<Key>) -> Query {
    query(
        Key::new(
            tags::PROCEDURE_CODE_SEQUENCE,
            Vr::Sq,
            Matching::Sequence(keys),
        )
        .unwrap(),
    )
}

// Covers: REQ-SVC-0003
#[test]
fn sequence_matching_needs_one_item_to_match_every_item_key() {
    let mut study = dataset(&[(tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0")]);
    study.insert(DataElement::sequence(
        tags::PROCEDURE_CODE_SEQUENCE,
        vec![code_item(b"A1", b"Chest"), code_item(b"B2", b"Head")],
    ));
    let value = |v: &str| {
        Key::new(
            tags::CODE_VALUE,
            Vr::Sh,
            Matching::Single(KeyValue::Text(v.into())),
        )
        .unwrap()
    };
    let meaning =
        |p: &str| Key::new(tags::CODE_MEANING, Vr::Lo, Matching::WildCard(p.into())).unwrap();
    assert!(procedure_query(vec![value("B2")]).matches(&study));
    assert!(procedure_query(vec![value("B2"), meaning("H*")]).matches(&study));
    assert!(
        !procedure_query(vec![value("B2"), meaning("C*")]).matches(&study),
        "both in one item"
    );
    assert!(procedure_query(Vec::new()).matches(&study));

    // The response holds the matching items, each with the requested attributes only.
    let q = procedure_query(vec![
        value("A1"),
        Key::universal(tags::CODE_MEANING, Vr::Lo).unwrap(),
    ]);
    let response = q.response(&study);
    let items = response
        .get(tags::PROCEDURE_CODE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("a sequence");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].len(), 2);
    assert_eq!(
        items[0].get(tags::CODE_MEANING).unwrap().strings().unwrap(),
        ["Chest"]
    );
    assert!(items[0].get(tags::CODING_SCHEME_DESIGNATOR).is_none());

    // Without item keys the whole sequence comes back.
    let whole = procedure_query(Vec::new()).response(&study);
    assert_eq!(
        whole.get(tags::PROCEDURE_CODE_SEQUENCE),
        study.get(tags::PROCEDURE_CODE_SEQUENCE)
    );
}

// Covers: REQ-SVC-0003
#[test]
fn the_response_holds_exactly_the_keys_with_the_entity_values() {
    let q = Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui).unwrap())
        .with_key(Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard("M*".into())).unwrap())
        .with_key(Key::universal(tags::ACCESSION_NUMBER, Vr::Sh).unwrap())
        .with_key(Key::universal(tags::REFERENCED_STUDY_SEQUENCE, Vr::Sq).unwrap());
    let study = dataset(&[
        (tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100"),
        (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
        (tags::PATIENT_NAME, Vr::Pn, b"M\xFCller^Hans"),
        (tags::STUDY_DESCRIPTION, Vr::Lo, b"Not asked for"),
    ]);
    assert!(q.matches(&study));
    let response = q.response(&study);
    let tags_in: Vec<Tag> = response.iter().map(|e| e.tag).collect();
    assert_eq!(
        tags_in,
        [
            tags::SPECIFIC_CHARACTER_SET,
            tags::ACCESSION_NUMBER,
            tags::QUERY_RETRIEVE_LEVEL,
            tags::REFERENCED_STUDY_SEQUENCE,
            tags::PATIENT_NAME,
            tags::STUDY_INSTANCE_UID,
        ]
    );
    assert_eq!(
        response
            .get(tags::QUERY_RETRIEVE_LEVEL)
            .unwrap()
            .value_bytes(),
        Some(&b"STUDY "[..])
    );
    assert_eq!(response.get(tags::ACCESSION_NUMBER).unwrap().value_len(), 0);
    assert_eq!(
        response
            .get(tags::REFERENCED_STUDY_SEQUENCE)
            .and_then(DataElement::items),
        Some(&[][..])
    );
    let name = response.get(tags::PATIENT_NAME).unwrap();
    assert_eq!(
        name.strings_in(response.character_set()).unwrap(),
        ["Müller^Hans"]
    );
}

// Covers: REQ-SVC-0003
#[test]
fn specific_character_set_is_not_matched_and_each_side_decodes_in_its_own() {
    // The query in UTF-8, the entity in Latin-1.
    let q = Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui).unwrap())
        .with_key(
            Key::new(
                tags::PATIENT_NAME,
                Vr::Pn,
                Matching::WildCard("MÜLLER*".into()),
            )
            .unwrap(),
        );
    let study = dataset(&[
        (tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100"),
        (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
        (tags::PATIENT_NAME, Vr::Pn, b"M\xFCller^Hans"),
    ]);
    assert!(q.matches(&study));
}

// Covers: REQ-SVC-0003
#[test]
fn a_binary_key_matches_any_value_of_a_multi_valued_attribute() {
    // Acquisition Matrix (0018,1310), US, VM 4: 0\1\1\0 (PS3.4 §C.2.2.3).
    let one = Key::new(
        tags::ACQUISITION_MATRIX,
        Vr::Us,
        Matching::Single(KeyValue::Binary(vec![1, 0])),
    )
    .unwrap();
    let q = query(one);
    let matrix = b"\x00\x00\x01\x00\x01\x00\x00\x00";
    assert!(matches(&q, tags::ACQUISITION_MATRIX, Vr::Us, matrix));
    let two = query(
        Key::new(
            tags::ACQUISITION_MATRIX,
            Vr::Us,
            Matching::Single(KeyValue::Binary(vec![2, 0])),
        )
        .unwrap(),
    );
    assert!(!matches(&two, tags::ACQUISITION_MATRIX, Vr::Us, matrix));
    // A value straddling two values of the field is none of them.
    let straddling = query(
        Key::new(
            tags::ACQUISITION_MATRIX,
            Vr::Us,
            Matching::Single(KeyValue::Binary(vec![0, 1])),
        )
        .unwrap(),
    );
    assert!(!matches(
        &straddling,
        tags::ACQUISITION_MATRIX,
        Vr::Us,
        matrix
    ));
    // An OB value field is matched whole.
    let private = Tag::new(0x0009, 0x1001);
    let whole = query(
        Key::new(
            private,
            Vr::Ob,
            Matching::Single(KeyValue::Binary(vec![1, 0])),
        )
        .unwrap(),
    );
    assert!(matches(&whole, private, Vr::Ob, b"\x01\x00"));
    assert!(!matches(&whole, private, Vr::Ob, b"\x01\x00\x01\x00"));
}

// Covers: REQ-SVC-0003
#[test]
fn person_name_patterns_ignore_empty_trailing_components() {
    let q = wild(tags::PATIENT_NAME, Vr::Pn, "*JOHN");
    assert!(matches(&q, tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN^^"));
    assert!(matches(&q, tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN=="));
    assert!(!matches(&q, tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHNNY"));
}

// Covers: REQ-SVC-0003
#[test]
fn an_attribute_stored_as_un_is_read_as_the_key_vr() {
    let q = single(tags::ACCESSION_NUMBER, Vr::Sh, "A1");
    assert!(matches(&q, tags::ACCESSION_NUMBER, Vr::Un, b"A1"));
    assert!(matches(&q, tags::ACCESSION_NUMBER, Vr::Un, b"A1\\B2 "));
    assert!(!matches(&q, tags::ACCESSION_NUMBER, Vr::Un, b"B2"));
    let w = wild(tags::PATIENT_NAME, Vr::Pn, "M?LLER*");
    let latin1 = dataset(&[
        (tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100"),
        (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
        (tags::PATIENT_NAME, Vr::Un, b"M\xFCller^Hans"),
    ]);
    assert!(
        w.matches(&latin1),
        "decoded in the data set's character set"
    );
}

// Covers: REQ-SVC-0003
#[test]
fn decimal_strings_compare_as_numbers_zero_included() {
    let q = single(tags::PATIENT_WEIGHT, Vr::Ds, "0");
    assert!(matches(&q, tags::PATIENT_WEIGHT, Vr::Ds, b"-0"));
    assert!(matches(&q, tags::PATIENT_WEIGHT, Vr::Ds, b"0.0 "));
}

// Covers: REQ-SVC-0003
#[test]
fn timezone_offset_and_view_are_never_matched_and_answered() {
    let q = Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui).unwrap())
        .with_timezone_offset("+0100".parse().unwrap())
        .with_view(View::Classic);
    let study = dataset(&[
        (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
        (tags::TIMEZONE_OFFSET_FROM_UTC, Vr::Sh, b"-0500 "),
    ]);
    assert!(q.matches(&study), "the offsets differ, and are not matched");
    let response = q.response(&study);
    assert_eq!(
        response
            .get(tags::TIMEZONE_OFFSET_FROM_UTC)
            .unwrap()
            .value_bytes(),
        Some(&b"-0500 "[..]),
        "the entity's own offset"
    );
    assert_eq!(
        response
            .get(tags::QUERY_RETRIEVE_VIEW)
            .unwrap()
            .value_bytes(),
        Some(&b"CLASSIC "[..]),
        "the view asked for"
    );

    // Never a zero-length offset (PS3.4 §C.4.1.1.3.2).
    let no_offset = dataset(&[(tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0")]);
    assert!(
        q.response(&no_offset)
            .get(tags::TIMEZONE_OFFSET_FROM_UTC)
            .is_none()
    );

    // A query without them answers without them.
    let plain = query(Key::universal(tags::PATIENT_NAME, Vr::Pn).unwrap());
    let response = plain.response(&study);
    assert!(response.get(tags::TIMEZONE_OFFSET_FROM_UTC).is_none());
    assert!(response.get(tags::QUERY_RETRIEVE_VIEW).is_none());
}
