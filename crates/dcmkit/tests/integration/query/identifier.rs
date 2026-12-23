//! Reading an Identifier as a query (PS3.4 §C.2.2.2, §C.4.1.1.3.1), refusing one that breaks the
//! hierarchical rules (PS3.4 §C.4.1.2.1), and writing one from a query.

use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, SpecificCharacterSet};
use dcmkit::query::{
    Key, KeyValue, Level, Matching, MatchingKind, Model, Query, QueryError, ValueProblem, View,
};

/// An Identifier of `level` with `elements`, each a tag, VR and value field.
fn identifier(level: &str, elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::QUERY_RETRIEVE_LEVEL,
        Vr::Cs,
        level.as_bytes().to_vec(),
    ));
    for &(tag, vr, value) in elements {
        set.insert(DataElement::bytes(tag, vr, value.to_vec()));
    }
    set
}

fn study(elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
    let mut all = vec![(tags::STUDY_INSTANCE_UID, Vr::Ui, &b""[..])];
    all.extend_from_slice(elements);
    identifier("STUDY ", &all)
}

fn matching(query: &Query, tag: Tag) -> Matching {
    query.key(tag).expect("the key").matching().clone()
}

fn text(value: &str) -> Matching {
    Matching::Single(KeyValue::Text(value.to_owned()))
}

// Covers: REQ-SVC-0003
#[test]
fn each_kind_of_matching_is_read_from_its_value() {
    let set = study(&[
        (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        (tags::PATIENT_ID, Vr::Lo, b"12*"),
        (tags::STUDY_DATE, Vr::Da, b"20240101-20241231"),
        (tags::STUDY_TIME, Vr::Tm, b"-1200 "),
        (tags::ACCESSION_NUMBER, Vr::Sh, b""),
        (tags::PATIENT_BIRTH_DATE, Vr::Da, b"19700101"),
        (tags::SOP_CLASSES_IN_STUDY, Vr::Ui, b"1.2.3\\1.2.4\0"),
    ]);
    let query = Query::from_identifier(Model::StudyRoot, &set).expect("a valid Identifier");
    assert_eq!(query.level(), Level::Study);
    assert_eq!(matching(&query, tags::PATIENT_NAME), text("DOE^JOHN"));
    assert_eq!(
        matching(&query, tags::PATIENT_ID),
        Matching::WildCard("12*".into())
    );
    assert_eq!(
        matching(&query, tags::STUDY_DATE),
        Matching::Range {
            from: Some("20240101".into()),
            to: Some("20241231".into())
        }
    );
    assert_eq!(
        matching(&query, tags::STUDY_TIME),
        Matching::Range {
            from: None,
            to: Some("1200".into())
        }
    );
    assert_eq!(
        matching(&query, tags::ACCESSION_NUMBER),
        Matching::Universal
    );
    assert_eq!(
        matching(&query, tags::STUDY_INSTANCE_UID),
        Matching::Universal
    );
    assert_eq!(matching(&query, tags::PATIENT_BIRTH_DATE), text("19700101"));
    let uids = ["1.2.3", "1.2.4"]
        .map(|u| Uid::new(u).expect("a UID"))
        .to_vec();
    assert_eq!(
        matching(&query, tags::SOP_CLASSES_IN_STUDY),
        Matching::UidList(uids)
    );
}

// Covers: REQ-SVC-0003
#[test]
fn a_sequence_key_asks_for_sequence_matching_on_its_item() {
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::CODE_VALUE,
        Vr::Sh,
        &b"T-A0100 "[..],
    ));
    item.insert(DataElement::bytes(tags::CODE_MEANING, Vr::Lo, &b""[..]));
    let mut set = study(&[]);
    set.insert(DataElement::sequence(
        tags::PROCEDURE_CODE_SEQUENCE,
        vec![item],
    ));
    set.insert(DataElement::sequence(
        tags::REFERENCED_STUDY_SEQUENCE,
        Vec::new(),
    ));
    set.insert(DataElement::sequence(
        tags::ANATOMIC_REGIONS_IN_STUDY_CODE_SEQUENCE,
        vec![Dataset::new()],
    ));
    let query = Query::from_identifier(Model::StudyRoot, &set).expect("a valid Identifier");
    let Matching::Sequence(keys) = matching(&query, tags::PROCEDURE_CODE_SEQUENCE) else {
        panic!("Sequence Matching");
    };
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].tag(), tags::CODE_VALUE);
    assert_eq!(keys[0].matching(), &text("T-A0100"));
    assert_eq!(keys[1].matching(), &Matching::Universal);
    assert_eq!(
        matching(&query, tags::REFERENCED_STUDY_SEQUENCE),
        Matching::Universal,
        "no item: zero length"
    );
    assert_eq!(
        matching(&query, tags::ANATOMIC_REGIONS_IN_STUDY_CODE_SEQUENCE),
        Matching::Sequence(Vec::new()),
        "an empty item asks for the whole sequence"
    );

    let mut two = study(&[]);
    two.insert(DataElement::sequence(
        tags::PROCEDURE_CODE_SEQUENCE,
        vec![Dataset::new(), Dataset::new()],
    ));
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &two),
        Err(QueryError::InvalidValue {
            tag: tags::PROCEDURE_CODE_SEQUENCE,
            problem: ValueProblem::Items { count: 2 }
        })
    );
}

// Covers: REQ-SVC-0003
#[test]
fn specific_character_set_decodes_the_keys_and_is_no_key() {
    let set = study(&[
        (tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100"),
        (tags::PATIENT_NAME, Vr::Pn, b"M\xFCller*"),
    ]);
    let query = Query::from_identifier(Model::StudyRoot, &set).expect("a valid Identifier");
    assert_eq!(query.character_set(), SpecificCharacterSet::IsoIr100);
    assert!(query.key(tags::SPECIFIC_CHARACTER_SET).is_none());
    assert_eq!(
        matching(&query, tags::PATIENT_NAME),
        Matching::WildCard("Müller*".into())
    );

    let undeclared = study(&[(tags::PATIENT_NAME, Vr::Pn, b"M\xFCller")]);
    assert!(matches!(
        Query::from_identifier(Model::StudyRoot, &undeclared),
        Err(QueryError::InvalidValue {
            problem: ValueProblem::Undecodable(_),
            ..
        })
    ));
    let unknown = study(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 999")]);
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &unknown),
        Err(QueryError::UnsupportedCharacterSet)
    );
}

#[test]
fn the_level_is_required_and_must_be_one_of_the_model() {
    let mut none = Dataset::new();
    none.insert(DataElement::bytes(
        tags::STUDY_INSTANCE_UID,
        Vr::Ui,
        &b""[..],
    ));
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &none),
        Err(QueryError::MissingLevel)
    );
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &identifier("", &[])),
        Err(QueryError::MissingLevel)
    );
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &identifier("STUDIES ", &[])),
        Err(QueryError::UnknownLevel {
            value: "STUDIES".into()
        })
    );
    let patient = identifier("PATIENT ", &[(tags::PATIENT_ID, Vr::Lo, b"")]);
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &patient),
        Err(QueryError::LevelNotInModel {
            model: Model::StudyRoot,
            level: Level::Patient
        })
    );
    assert!(Query::from_identifier(Model::PatientRoot, &patient).is_ok());
}

// Covers: REQ-SVC-0003
#[test]
fn identifiers_that_break_the_hierarchy_are_refused() {
    // A series query of Study Root needs the study's Unique Key, as one value.
    let no_study = identifier("SERIES", &[(tags::SERIES_INSTANCE_UID, Vr::Ui, b"")]);
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &no_study),
        Err(QueryError::MissingUniqueKey {
            level: Level::Study,
            tag: tags::STUDY_INSTANCE_UID
        })
    );
    let listed = identifier(
        "SERIES",
        &[
            (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\\1.2.4\0"),
            (tags::SERIES_INSTANCE_UID, Vr::Ui, b""),
        ],
    );
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &listed),
        Err(QueryError::UniqueKeyNotSingle {
            level: Level::Study,
            tag: tags::STUDY_INSTANCE_UID
        })
    );
    let universal = identifier(
        "SERIES",
        &[
            (tags::STUDY_INSTANCE_UID, Vr::Ui, b""),
            (tags::SERIES_INSTANCE_UID, Vr::Ui, b""),
        ],
    );
    assert!(matches!(
        Query::from_identifier(Model::StudyRoot, &universal),
        Err(QueryError::UniqueKeyNotSingle { .. })
    ));

    // The query level's own Unique Key must be there too.
    assert_eq!(
        Query::from_identifier(
            Model::StudyRoot,
            &identifier("STUDY", &[(tags::PATIENT_NAME, Vr::Pn, b"DOE*")])
        ),
        Err(QueryError::MissingUniqueKey {
            level: Level::Study,
            tag: tags::STUDY_INSTANCE_UID
        })
    );

    // No Required or Optional Key of a level above the query level.
    let above = identifier(
        "SERIES",
        &[
            (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
            (tags::STUDY_DATE, Vr::Da, b"20240101"),
            (tags::SERIES_INSTANCE_UID, Vr::Ui, b""),
        ],
    );
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &above),
        Err(QueryError::KeyAboveLevel {
            tag: tags::STUDY_DATE,
            key_level: Level::Study,
            level: Level::Series
        })
    );
    // Patient's Name is a patient-level key of Patient Root.
    let name = identifier(
        "STUDY",
        &[
            (tags::PATIENT_ID, Vr::Lo, b"123 "),
            (tags::PATIENT_NAME, Vr::Pn, b"DOE*"),
            (tags::STUDY_INSTANCE_UID, Vr::Ui, b""),
        ],
    );
    assert!(matches!(
        Query::from_identifier(Model::PatientRoot, &name),
        Err(QueryError::KeyAboveLevel { .. })
    ));
    assert!(
        Query::from_identifier(Model::StudyRoot, &name).is_ok(),
        "a study-level key of Study Root"
    );

    // No key of a level below.
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &study(&[(tags::MODALITY, Vr::Cs, b"CT")])),
        Err(QueryError::KeyBelowLevel {
            tag: tags::MODALITY,
            key_level: Level::Series,
            level: Level::Study
        })
    );
}

#[test]
fn keys_no_table_lists_belong_to_the_query_level() {
    let set = identifier(
        "IMAGE ",
        &[
            (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
            (tags::SERIES_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"),
            (tags::SOP_INSTANCE_UID, Vr::Ui, b""),
            (tags::ROWS, Vr::Us, b"\x00\x02"),
            (Tag::new(0x0009, 0x0010), Vr::Lo, b"PRIVATE "),
            (Tag::new(0x0009, 0x1001), Vr::Un, b"\x01\x02"),
        ],
    );
    let query = Query::from_identifier(Model::StudyRoot, &set).expect("a valid Identifier");
    assert_eq!(
        matching(&query, tags::ROWS),
        Matching::Single(KeyValue::Binary(vec![0x00, 0x02]))
    );
    assert_eq!(
        matching(&query, Tag::new(0x0009, 0x1001)),
        Matching::Single(KeyValue::Binary(vec![0x01, 0x02]))
    );
}

#[test]
fn a_matching_its_vr_does_not_allow_is_refused() {
    let wild_date = study(&[(tags::STUDY_DATE, Vr::Da, b"2024*")]);
    assert!(matches!(
        Query::from_identifier(Model::StudyRoot, &wild_date),
        Err(QueryError::InvalidValue {
            tag: tags::STUDY_DATE,
            problem: ValueProblem::Temporal(_)
        })
    ));
    let range_name = Key::new(
        tags::PATIENT_NAME,
        Vr::Pn,
        Matching::Range {
            from: Some("A".into()),
            to: None,
        },
    );
    assert_eq!(
        range_name,
        Err(QueryError::MatchingNotAllowed {
            tag: tags::PATIENT_NAME,
            vr: Vr::Pn,
            matching: MatchingKind::Range
        })
    );
    let list = Key::new(
        tags::PATIENT_ID,
        Vr::Lo,
        Matching::UidList(vec![Uid::new("1.2").unwrap(), Uid::new("1.3").unwrap()]),
    );
    assert!(matches!(list, Err(QueryError::MatchingNotAllowed { .. })));
    let wild_uid = Key::new(
        tags::STUDY_INSTANCE_UID,
        Vr::Ui,
        Matching::WildCard("1.2*".into()),
    );
    assert!(matches!(
        wild_uid,
        Err(QueryError::MatchingNotAllowed { .. })
    ));
    let wild_number = Key::new(tags::SERIES_NUMBER, Vr::Is, Matching::WildCard("1*".into()));
    assert!(matches!(
        wild_number,
        Err(QueryError::MatchingNotAllowed { .. })
    ));
    let single_sequence = Key::new(
        tags::PROCEDURE_CODE_SEQUENCE,
        Vr::Sq,
        Matching::Single(KeyValue::Text("x".into())),
    );
    assert!(matches!(
        single_sequence,
        Err(QueryError::MatchingNotAllowed { .. })
    ));
    let sequence_of_text = Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::Sequence(Vec::new()));
    assert!(matches!(
        sequence_of_text,
        Err(QueryError::MatchingNotAllowed { .. })
    ));
}

/// An element of an Identifier, and whether a problem is the one it has.
type Case = (Tag, Vr, &'static [u8], fn(&ValueProblem) -> bool);

#[test]
fn invalid_values_are_refused() {
    let cases: [Case; 6] = [
        (tags::STUDY_DATE, Vr::Da, b"20240230", |p| {
            matches!(p, ValueProblem::Temporal(_))
        }),
        (tags::STUDY_DATE, Vr::Da, b"20241231-20240101", |p| {
            *p == ValueProblem::ReversedRange
        }),
        (tags::STUDY_DATE, Vr::Da, b"- ", |p| {
            *p == ValueProblem::Range
        }),
        (tags::ACCESSION_NUMBER, Vr::Sh, b"A\\B ", |p| {
            *p == ValueProblem::MultipleValues
        }),
        (tags::SOP_CLASSES_IN_STUDY, Vr::Ui, b"1.02\0", |p| {
            matches!(p, ValueProblem::Uid(_))
        }),
        (tags::SOP_CLASSES_IN_STUDY, Vr::Ui, b"1.2\\x\0", |p| {
            matches!(p, ValueProblem::Uid(_))
        }),
    ];
    for (tag, vr, value, expected) in cases {
        match Query::from_identifier(Model::StudyRoot, &study(&[(tag, vr, value)])) {
            Err(QueryError::InvalidValue { tag: t, problem }) if t == tag && expected(&problem) => {
            }
            other => panic!("{tag} {value:?}: {other:?}"),
        }
    }
    assert_eq!(
        Key::new(
            tags::ROWS,
            Vr::Us,
            Matching::Single(KeyValue::Binary(vec![1]))
        ),
        Err(QueryError::InvalidValue {
            tag: tags::ROWS,
            problem: ValueProblem::OddLength
        })
    );
    assert_eq!(
        Key::new(
            tags::PATIENT_NAME,
            Vr::Pn,
            Matching::Single(KeyValue::Text("DOE*".into()))
        ),
        Err(QueryError::InvalidValue {
            tag: tags::PATIENT_NAME,
            problem: ValueProblem::WildCardCharacter
        })
    );
    assert_eq!(
        Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard("DOE".into())),
        Err(QueryError::InvalidValue {
            tag: tags::PATIENT_NAME,
            problem: ValueProblem::NoWildCard
        })
    );
    assert_eq!(
        Key::new(tags::STUDY_INSTANCE_UID, Vr::Ui, Matching::UidList(vec![])),
        Err(QueryError::InvalidValue {
            tag: tags::STUDY_INSTANCE_UID,
            problem: ValueProblem::ShortUidList
        })
    );
    assert_eq!(
        Key::universal(tags::SPECIFIC_CHARACTER_SET, Vr::Cs),
        Err(QueryError::NotAKey {
            tag: tags::SPECIFIC_CHARACTER_SET
        })
    );
    let code = Key::universal(tags::CODE_VALUE, Vr::Sh).expect("a key");
    assert_eq!(
        Key::new(
            tags::PROCEDURE_CODE_SEQUENCE,
            Vr::Sq,
            Matching::Sequence(vec![code.clone(), code])
        ),
        Err(QueryError::InvalidValue {
            tag: tags::PROCEDURE_CODE_SEQUENCE,
            problem: ValueProblem::DuplicateKey(tags::CODE_VALUE)
        })
    );
}

#[test]
fn a_date_time_range_splits_where_its_bounds_parse() {
    // A DT bound may carry a negative offset from UTC.
    let set = study(&[(
        tags::STUDY_UPDATE_DATE_TIME,
        Vr::Dt,
        b"20240101120000-0500-20240102",
    )]);
    let query = Query::from_identifier(Model::StudyRoot, &set).expect("a valid Identifier");
    assert_eq!(
        matching(&query, tags::STUDY_UPDATE_DATE_TIME),
        Matching::Range {
            from: Some("20240101120000-0500".into()),
            to: Some("20240102".into())
        }
    );
}

// Covers: REQ-SVC-0003
#[test]
fn a_query_writes_the_identifier_it_reads_back() {
    let query = Query::new(Model::PatientRoot, Level::Series)
        .with_character_set(SpecificCharacterSet::IsoIr100)
        .with_key(Key::new(tags::MODALITY, Vr::Cs, Matching::WildCard("C?".into())).unwrap())
        .with_key(Key::universal(tags::SERIES_INSTANCE_UID, Vr::Ui).unwrap())
        .with_key(
            Key::new(
                tags::STUDY_INSTANCE_UID,
                Vr::Ui,
                Matching::Single(KeyValue::Text("1.2.3".into())),
            )
            .unwrap(),
        )
        .with_key(
            Key::new(
                tags::PATIENT_ID,
                Vr::Lo,
                Matching::Single(KeyValue::Text("Jürgen".into())),
            )
            .unwrap(),
        );
    query.validate().expect("valid");
    let set = query.to_identifier().expect("encodable");
    assert_eq!(
        set.get(tags::SPECIFIC_CHARACTER_SET).unwrap().value_bytes(),
        Some(&b"ISO_IR 100"[..])
    );
    assert_eq!(
        set.get(tags::QUERY_RETRIEVE_LEVEL).unwrap().value_bytes(),
        Some(&b"SERIES"[..])
    );
    assert_eq!(
        set.get(tags::PATIENT_ID).unwrap().value_bytes(),
        Some(&b"J\xFCrgen"[..])
    );
    assert_eq!(
        set.get(tags::STUDY_INSTANCE_UID).unwrap().value_bytes(),
        Some(&b"1.2.3\0"[..])
    );
    assert_eq!(Query::from_identifier(Model::PatientRoot, &set), Ok(query));

    let ascii_only = Query::new(Model::StudyRoot, Level::Study).with_key(
        Key::new(
            tags::PATIENT_NAME,
            Vr::Pn,
            Matching::Single(KeyValue::Text("Jürgen".into())),
        )
        .unwrap(),
    );
    assert_eq!(
        ascii_only.to_identifier(),
        Err(QueryError::Unencodable {
            tag: tags::PATIENT_NAME
        })
    );
}

#[test]
fn with_key_replaces_a_key_of_the_same_tag() {
    let query = Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::universal(tags::PATIENT_NAME, Vr::Pn).unwrap())
        .with_key(Key::universal(tags::STUDY_DATE, Vr::Da).unwrap())
        .with_key(Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard("A*".into())).unwrap());
    let tags: Vec<Tag> = query.keys().iter().map(Key::tag).collect();
    assert_eq!(tags, [tags::STUDY_DATE, tags::PATIENT_NAME]);
    assert_eq!(
        query.key(tags::PATIENT_NAME).unwrap().matching(),
        &Matching::WildCard("A*".into())
    );
}

// Covers: REQ-SVC-0003
#[test]
fn a_binary_key_holds_one_value_of_its_vr() {
    let matrix = study(&[(
        tags::ACQUISITION_MATRIX,
        Vr::Us,
        b"\x00\x00\x01\x00\x01\x00\x00\x00",
    )]);
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &matrix),
        Err(QueryError::InvalidValue {
            tag: tags::ACQUISITION_MATRIX,
            problem: ValueProblem::MultipleValues
        })
    );
    assert_eq!(
        Key::new(
            tags::REFERENCED_FRAME_NUMBERS,
            Vr::Ul,
            Matching::Single(KeyValue::Binary(vec![1, 0]))
        ),
        Err(QueryError::InvalidValue {
            tag: tags::REFERENCED_FRAME_NUMBERS,
            problem: ValueProblem::PartialValue
        })
    );
}

// Covers: REQ-SVC-0003
#[test]
fn the_unique_key_of_the_query_level_may_ask_for_any_matching() {
    // Beyond PS3.4 §C.4.1.2.1, which lists Single, Universal and List of UID Matching.
    let wild = identifier("PATIENT", &[(tags::PATIENT_ID, Vr::Lo, b"12*")]);
    let query = Query::from_identifier(Model::PatientRoot, &wild).expect("accepted");
    assert_eq!(
        matching(&query, tags::PATIENT_ID),
        Matching::WildCard("12*".into())
    );
    query.validate().expect("valid");
    let listed = identifier(
        "STUDY",
        &[(tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3\\1.2.4\0")],
    );
    assert!(Query::from_identifier(Model::StudyRoot, &listed).is_ok());
}

// Covers: REQ-SVC-0003
#[test]
fn timezone_offset_and_view_are_carried_apart_from_the_keys() {
    let set = study(&[
        (tags::TIMEZONE_OFFSET_FROM_UTC, Vr::Sh, b"+0100 "),
        (tags::QUERY_RETRIEVE_VIEW, Vr::Cs, b"CLASSIC "),
    ]);
    let query = Query::from_identifier(Model::StudyRoot, &set).expect("a valid Identifier");
    assert_eq!(query.timezone_offset(), Some("+0100".parse().unwrap()));
    assert_eq!(query.view(), Some(View::Classic));
    assert!(query.key(tags::TIMEZONE_OFFSET_FROM_UTC).is_none());
    assert!(query.key(tags::QUERY_RETRIEVE_VIEW).is_none());
    assert_eq!(query.keys().len(), 1);

    let written = query.to_identifier().expect("encodable");
    assert_eq!(
        written
            .get(tags::TIMEZONE_OFFSET_FROM_UTC)
            .unwrap()
            .value_bytes(),
        Some(&b"+0100 "[..])
    );
    assert_eq!(
        written
            .get(tags::QUERY_RETRIEVE_VIEW)
            .unwrap()
            .value_bytes(),
        Some(&b"CLASSIC "[..])
    );
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &written),
        Ok(query)
    );

    let built = Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui).unwrap())
        .with_timezone_offset("-0500".parse().unwrap())
        .with_view(View::Enhanced);
    let identifier = built.to_identifier().expect("encodable");
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &identifier),
        Ok(built)
    );

    // Empty: none. Not a value: refused.
    let empty = study(&[(tags::TIMEZONE_OFFSET_FROM_UTC, Vr::Sh, b"")]);
    let query = Query::from_identifier(Model::StudyRoot, &empty).expect("valid");
    assert_eq!(query.timezone_offset(), None);
    let bad = study(&[(tags::TIMEZONE_OFFSET_FROM_UTC, Vr::Sh, b"0100")]);
    assert!(matches!(
        Query::from_identifier(Model::StudyRoot, &bad),
        Err(QueryError::InvalidValue {
            tag: tags::TIMEZONE_OFFSET_FROM_UTC,
            problem: ValueProblem::Temporal(_)
        })
    ));
    let view = study(&[(tags::QUERY_RETRIEVE_VIEW, Vr::Cs, b"OTHER ")]);
    assert_eq!(
        Query::from_identifier(Model::StudyRoot, &view),
        Err(QueryError::InvalidValue {
            tag: tags::QUERY_RETRIEVE_VIEW,
            problem: ValueProblem::UnknownTerm("OTHER".into())
        })
    );

    for tag in [tags::TIMEZONE_OFFSET_FROM_UTC, tags::QUERY_RETRIEVE_VIEW] {
        assert_eq!(
            Key::universal(tag, Vr::Sh),
            Err(QueryError::NotAKey { tag })
        );
    }
}
