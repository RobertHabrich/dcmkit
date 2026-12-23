use crate::core::{Tag, Uid, Vr};
use crate::dictionary::{tags, uids};
use crate::object::dicomdir::{Directory, Record, RecordType};
use crate::object::{DataElement, Dataset};
use proptest::prelude::*;

use super::{DirectoryBuilder, DirectoryError, RECORD_ELEMENTS, RecordId};
use crate::parser::dicomdir::FileId;
use crate::parser::{WriteOptions, read_file, write_file};

fn builder() -> DirectoryBuilder<'static> {
    DirectoryBuilder::with_file_set_uid(Uid::new("1.2.3.4.5").expect("a UID"))
}

fn private_keys() -> Dataset<'static> {
    let mut keys = Dataset::new();
    keys.set_uid(tags::PRIVATE_RECORD_UID, "1.2.3.99")
        .expect("UI");
    keys
}

fn keys_for(record_type: RecordType) -> Dataset<'static> {
    if record_type == RecordType::Private {
        private_keys()
    } else {
        Dataset::new()
    }
}

fn id(text: &str) -> FileId {
    text.parse().expect("a valid File ID")
}

/// A patient, study and series, the usual path to an instance record.
fn series(builder: &mut DirectoryBuilder<'static>) -> RecordId {
    let patient = builder
        .add_root(RecordType::Patient, Dataset::new())
        .expect("root");
    let study = builder
        .add_child(patient, RecordType::Study, Dataset::new())
        .expect("study");
    builder
        .add_child(study, RecordType::Series, Dataset::new())
        .expect("series")
}

#[test]
fn table_f_4_1_decides_where_a_record_may_go() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    for refused in [RecordType::Study, RecordType::Series, RecordType::Image] {
        assert_eq!(
            builder.add_root(refused, Dataset::new()),
            Err(DirectoryError::NotAllowed {
                parent: None,
                child: refused
            })
        );
    }
    let patient = builder
        .add_root(RecordType::Patient, Dataset::new())
        .expect("a patient is a root");
    for refused in [RecordType::Patient, RecordType::Series, RecordType::RtDose] {
        assert_eq!(
            builder.add_child(patient, refused, Dataset::new()),
            Err(DirectoryError::NotAllowed {
                parent: Some(RecordType::Patient),
                child: refused
            })
        );
    }
    let study = builder
        .add_child(patient, RecordType::Study, Dataset::new())
        .expect("a study is under a patient");
    let series = builder
        .add_child(study, RecordType::Series, Dataset::new())
        .expect("a series is under a study");
    let image = builder
        .add_child(series, RecordType::Image, Dataset::new())
        .expect("an image is under a series");
    // SURFACE SCAN has a row of its own, but no row other than PRIVATE's lists it.
    assert_eq!(
        builder.add_child(series, RecordType::SurfaceScan, Dataset::new()),
        Err(DirectoryError::NotAllowed {
            parent: Some(RecordType::Series),
            child: RecordType::SurfaceScan
        })
    );
    assert_eq!(
        builder.add_child(image, RecordType::Image, Dataset::new()),
        Err(DirectoryError::NotAllowed {
            parent: Some(RecordType::Image),
            child: RecordType::Image
        })
    );
    // PRIVATE goes under any type, and takes any type under it.
    let private = builder
        .add_child(image, RecordType::Private, private_keys())
        .expect("PRIVATE under an image");
    for any in RecordType::ALL {
        builder
            .add_child(private, *any, keys_for(*any))
            .unwrap_or_else(|e| panic!("{any} under PRIVATE: {e}"));
    }
    for root in RecordType::ROOT_ENTITY {
        builder
            .add_root(*root, keys_for(*root))
            .unwrap_or_else(|e| panic!("{root} at the root: {e}"));
    }
}

#[test]
fn the_root_types_are_those_of_table_f_4_1() {
    // Covers: REQ-PARSE-0015
    let roots: Vec<&str> = RecordType::ROOT_ENTITY.iter().map(|t| t.as_str()).collect();
    assert_eq!(
        roots,
        [
            "PATIENT",
            "HANGING PROTOCOL",
            "PALETTE",
            "IMPLANT",
            "IMPLANT ASSY",
            "IMPLANT GROUP",
            "INVENTORY",
            "PRIVATE"
        ]
    );
    for record_type in RecordType::ALL {
        assert!(
            RecordType::Private.may_be_under(Some(*record_type)),
            "PRIVATE under {record_type}"
        );
        assert_eq!(
            RecordType::from_code(record_type.as_str()),
            Some(*record_type)
        );
    }
}

#[test]
fn a_record_id_of_no_record_is_refused() {
    let mut builder = builder();
    let stranger = RecordId(3);
    assert_eq!(
        builder.add_child(stranger, RecordType::Study, Dataset::new()),
        Err(DirectoryError::NoSuchRecord { record: stranger })
    );
    assert_eq!(
        builder.assign_file_id(stranger),
        Err(DirectoryError::NoSuchRecord { record: stranger })
    );
    assert_eq!(
        builder.set_file_id(stranger, id("A")),
        Err(DirectoryError::NoSuchRecord { record: stranger })
    );
    assert_eq!(builder.file_id(stranger), None);
}

#[test]
fn keys_may_not_hold_what_the_builder_writes() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    // The top-level data set's own attributes have no place in a record either.
    for top in [
        tags::FILE_SET_ID,
        tags::FILE_SET_CONSISTENCY_FLAG,
        tags::DIRECTORY_RECORD_SEQUENCE,
    ] {
        assert!(RECORD_ELEMENTS.contains(&top), "{top}");
    }
    for tag in RECORD_ELEMENTS {
        let mut keys = Dataset::new();
        keys.insert(DataElement::bytes(tag, Vr::Ul, vec![0; 4]));
        assert_eq!(
            builder.add_root(RecordType::Patient, keys),
            Err(DirectoryError::ReservedElement { tag })
        );
    }
}

#[test]
fn a_private_record_needs_its_private_record_uid() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    assert_eq!(
        builder.add_root(RecordType::Private, Dataset::new()),
        Err(DirectoryError::MissingPrivateRecordUid)
    );
    let mut padding = Dataset::new();
    padding.insert(DataElement::bytes(
        tags::PRIVATE_RECORD_UID,
        Vr::Ui,
        vec![0, 0],
    ));
    assert_eq!(
        builder.add_root(RecordType::Private, padding),
        Err(DirectoryError::MissingPrivateRecordUid)
    );
    builder
        .add_root(RecordType::Private, private_keys())
        .expect("with its UID");
}

#[test]
fn automatic_file_ids_mirror_the_tree() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    let series = series(&mut builder);
    let first = builder
        .add_child(series, RecordType::Image, Dataset::new())
        .expect("image");
    let dose = builder
        .add_child(series, RecordType::RtDose, Dataset::new())
        .expect("dose");
    let second = builder
        .add_child(series, RecordType::Image, Dataset::new())
        .expect("image");
    for (record, expected) in [
        (first, r"P0000001\S0000001\E0000001\I0000001"),
        (dose, r"P0000001\S0000001\E0000001\I0000002"),
        (second, r"P0000001\S0000001\E0000001\I0000003"),
    ] {
        assert_eq!(
            builder.assign_file_id(record).map(ToString::to_string),
            Ok(expected.to_owned())
        );
        assert_eq!(builder.file_id(record), Some(&id(expected)));
    }
    assert_eq!(
        builder.assign_file_id(first),
        Err(DirectoryError::FileIdAlreadySet {
            record: first,
            file_id: id(r"P0000001\S0000001\E0000001\I0000001")
        })
    );
    let other = builder
        .add_root(RecordType::Patient, Dataset::new())
        .expect("patient");
    assert_eq!(
        builder.assign_file_id(other).map(ToString::to_string),
        Ok("P0000002".to_owned())
    );
}

#[test]
fn a_record_with_a_file_and_files_under_it_gets_two_components() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    let series = series(&mut builder);
    let image = builder
        .add_child(series, RecordType::Image, Dataset::new())
        .expect("image");
    let private = builder
        .add_child(image, RecordType::Private, private_keys())
        .expect("private");
    let image_id = builder.assign_file_id(image).expect("assigned").clone();
    let private_id = builder.assign_file_id(private).expect("assigned").clone();
    assert_eq!(image_id, id(r"P0000001\S0000001\E0000001\I0000001"));
    assert_eq!(
        private_id,
        id(r"P0000001\S0000001\E0000001\I0000002\I0000001")
    );
}

#[test]
fn automatic_file_ids_step_around_those_given() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    let given = builder
        .add_root(RecordType::HangingProtocol, Dataset::new())
        .expect("root");
    builder
        .set_file_id(given, id("P0000001"))
        .expect("a file where the patient folder would be");
    let deep = builder
        .add_root(RecordType::Private, private_keys())
        .expect("root");
    builder
        .set_file_id(deep, id(r"P0000002\S0000001\E0000001\I0000001\X"))
        .expect("a folder where the image file would be");
    let image = series(&mut builder);
    let image = builder
        .add_child(image, RecordType::Image, Dataset::new())
        .expect("image");
    assert_eq!(
        builder.assign_file_id(image).map(ToString::to_string),
        Ok(r"P0000002\S0000001\E0000001\I0000002".to_owned()),
        "the folder P0000001 is a file, and I0000001 a folder"
    );
}

#[test]
fn a_file_id_is_unique_and_names_no_folder_of_another() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    let series = series(&mut builder);
    let images: Vec<RecordId> = (0..4)
        .map(|_| {
            builder
                .add_child(series, RecordType::Image, Dataset::new())
                .expect("image")
        })
        .collect();
    builder
        .set_file_id(images[0], id(r"A\B"))
        .expect("the first");
    assert_eq!(
        builder.set_file_id(images[1], id(r"A\B")),
        Err(DirectoryError::FileIdTaken {
            file_id: id(r"A\B"),
            record: images[0]
        })
    );
    assert_eq!(
        builder.set_file_id(images[1], id("A")),
        Err(DirectoryError::FileIdClash {
            file_id: id("A"),
            other: id(r"A\B")
        }),
        "a file where there is a folder"
    );
    assert_eq!(
        builder.set_file_id(images[1], id(r"A\B\C")),
        Err(DirectoryError::FileIdClash {
            file_id: id(r"A\B\C"),
            other: id(r"A\B")
        }),
        "a folder where there is a file"
    );
    builder
        .set_file_id(images[1], id(r"A\C"))
        .expect("a sibling in the folder");
    assert_eq!(
        builder.set_file_id(images[1], id("D")),
        Err(DirectoryError::FileIdAlreadySet {
            record: images[1],
            file_id: id(r"A\C")
        })
    );
    // An automatic File ID is taken as any other.
    let auto = builder.assign_file_id(images[2]).expect("assigned").clone();
    assert_eq!(
        builder.set_file_id(images[3], auto.clone()),
        Err(DirectoryError::FileIdTaken {
            file_id: auto,
            record: images[2]
        })
    );
    assert_eq!(
        builder.set_file_id(images[3], id("P0000001")),
        Err(DirectoryError::FileIdClash {
            file_id: id("P0000001"),
            other: id(r"P0000001\S0000001\E0000001\I0000001")
        })
    );
}

#[test]
fn check_file_id_tells_what_set_file_id_would_refuse_and_changes_nothing() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    let series = series(&mut builder);
    let image = builder
        .add_child(series, RecordType::Image, Dataset::new())
        .expect("image");
    assert_eq!(builder.check_file_id(&id(r"A\B")), Ok(()));
    builder.set_file_id(image, id(r"A\B")).expect("free");
    for (file_id, expected) in [
        (
            r"A\B",
            DirectoryError::FileIdTaken {
                file_id: id(r"A\B"),
                record: image,
            },
        ),
        (
            "A",
            DirectoryError::FileIdClash {
                file_id: id("A"),
                other: id(r"A\B"),
            },
        ),
        (
            r"A\B\C",
            DirectoryError::FileIdClash {
                file_id: id(r"A\B\C"),
                other: id(r"A\B"),
            },
        ),
    ] {
        assert_eq!(builder.check_file_id(&id(file_id)), Err(expected));
    }
    assert_eq!(builder.check_file_id(&id(r"A\C")), Ok(()));
    // Nothing was registered by checking: "A\C" is still free.
    let other = builder
        .add_child(series, RecordType::Image, Dataset::new())
        .expect("image");
    builder.set_file_id(other, id(r"A\C")).expect("still free");
}

#[test]
fn an_automatic_file_id_has_eight_components_at_most() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    let mut record = builder
        .add_root(RecordType::Private, private_keys())
        .expect("root");
    for depth in 2..=9 {
        record = builder
            .add_child(record, RecordType::Private, private_keys())
            .expect("nested");
        if depth == 8 {
            assert_eq!(
                builder
                    .assign_file_id(record)
                    .map(|id| id.components().len()),
                Ok(8)
            );
        }
    }
    assert_eq!(
        builder.assign_file_id(record),
        Err(DirectoryError::TooDeep { record, depth: 9 })
    );
}

#[test]
fn a_file_set_id_is_sixteen_file_id_characters_at_most() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    builder
        .set_file_set_id("ABCDEFGHIJKLMNO_")
        .expect("sixteen");
    assert_eq!(
        builder.set_file_set_id("ABCDEFGHIJKLMNOPQ"),
        Err(DirectoryError::FileSetIdTooLong { length: 17 })
    );
    assert_eq!(
        builder.set_file_set_id("MY CD"),
        Err(DirectoryError::FileSetIdCharacter { character: ' ' })
    );
    let file = written(&builder);
    let file = read_file(&file).expect("reads");
    assert_eq!(
        file.dataset
            .get(tags::FILE_SET_ID)
            .and_then(DataElement::value_bytes),
        Some(&b"ABCDEFGHIJKLMNO_"[..])
    );
    builder.set_file_set_id("").expect("cleared");
    let file = written(&builder);
    let file = read_file(&file).expect("reads");
    assert_eq!(
        file.dataset
            .get(tags::FILE_SET_ID)
            .and_then(DataElement::value_bytes),
        Some(&b""[..]),
        "Type 2: present, empty"
    );
}

fn written(builder: &DirectoryBuilder<'_>) -> Vec<u8> {
    builder.write(WriteOptions::new()).expect("writes").bytes
}

fn value<'d>(dataset: &'d Dataset<'_>, tag: Tag) -> Option<&'d [u8]> {
    dataset.get(tag).and_then(DataElement::value_bytes)
}

/// The UID value of `tag`, without its padding.
fn uid<'d>(dataset: &'d Dataset<'_>, tag: Tag) -> Option<&'d str> {
    let value = std::str::from_utf8(value(dataset, tag)?).ok()?;
    Some(value.trim_end_matches('\0'))
}

#[test]
fn the_directory_has_its_structural_attributes() {
    // Covers: REQ-PARSE-0015
    let mut builder = builder();
    let series = series(&mut builder);
    let mut keys = Dataset::new();
    keys.set_uid(tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE, "1.2.3.4.6")
        .expect("UI");
    let image = builder
        .add_child(series, RecordType::Image, keys)
        .expect("image");
    builder.assign_file_id(image).expect("assigned");
    let bytes = written(&builder);
    let file = read_file(&bytes).expect("reads");

    let meta = file.meta.elements();
    assert_eq!(
        file.meta.transfer_syntax_uid(),
        Some(uids::EXPLICIT_VR_LITTLE_ENDIAN)
    );
    assert_eq!(
        uid(meta, tags::MEDIA_STORAGE_SOP_CLASS_UID),
        Some(uids::MEDIA_STORAGE_DIRECTORY_STORAGE)
    );
    assert_eq!(
        uid(meta, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        Some("1.2.3.4.5"),
        "the File-set UID"
    );
    assert_eq!(
        value(&file.dataset, tags::FILE_SET_CONSISTENCY_FLAG),
        Some(&[0, 0][..])
    );
    let directory = Directory::new(&file, bytes.len() as u64, None);
    assert!(directory.is_consistent(), "{:?}", directory.diagnostics());
    let records: Vec<Record<'_, '_, '_>> = directory.records().collect();
    let types: Vec<_> = records.iter().map(Record::known_record_type).collect();
    assert_eq!(
        types,
        [
            Some(RecordType::Patient),
            Some(RecordType::Study),
            Some(RecordType::Series),
            Some(RecordType::Image)
        ],
        "depth-first pre-order"
    );
    for record in &records {
        assert_eq!(
            value(record.dataset(), tags::RECORD_IN_USE_FLAG),
            Some(&[0xFF, 0xFF][..])
        );
    }
    let image = records[3];
    assert_eq!(
        image.referenced_file_id(),
        Some(vec!["P0000001", "S0000001", "E0000001", "I0000001"])
    );
    assert_eq!(image.referenced_sop_instance_uid(), Some("1.2.3.4.6"));
    assert_eq!(records[0].referenced_file_id(), None);
}

#[test]
fn an_empty_directory_has_zero_offsets() {
    // Covers: REQ-PARSE-0015
    let bytes = written(&builder());
    let file = read_file(&bytes).expect("reads");
    for tag in [
        tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    ] {
        assert_eq!(value(&file.dataset, tag), Some(&[0; 4][..]));
    }
    let directory = Directory::new(&file, bytes.len() as u64, None);
    assert!(directory.is_consistent(), "{:?}", directory.diagnostics());
    assert_eq!(directory.records().count(), 0);
}

#[test]
fn the_file_writer_writes_a_built_directory_back_as_it_is() {
    // Covers: REQ-PARSE-0015, REQ-PARSE-0018
    let mut builder = builder();
    let series = series(&mut builder);
    for _ in 0..3 {
        let image = builder
            .add_child(series, RecordType::Image, Dataset::new())
            .expect("image");
        builder.assign_file_id(image).expect("assigned");
    }
    builder
        .add_root(RecordType::Patient, Dataset::new())
        .expect("patient");
    let bytes = written(&builder);
    let file = read_file(&bytes).expect("reads");
    let again = write_file(
        &file,
        crate::encoding::TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::pass_through(),
    )
    .expect("writes");
    assert_eq!(again.bytes, bytes, "one placement of the offsets");
}

/// The tree as a value: each record's type and File ID, and the records under it.
#[derive(Debug, PartialEq, Eq)]
struct Tree(Vec<(String, Option<Vec<String>>, Tree)>);

/// The tree the builder was given, from the parent of each record.
fn expected(
    builder: &DirectoryBuilder<'_>,
    records: &[(Option<usize>, RecordType)],
    parent: Option<usize>,
) -> Tree {
    Tree(
        records
            .iter()
            .enumerate()
            .filter(|(_, (p, _))| *p == parent)
            .map(|(index, (_, record_type))| {
                let file_id = builder
                    .file_id(RecordId(index))
                    .map(|id| id.components().map(str::to_owned).collect());
                (
                    record_type.as_str().to_owned(),
                    file_id,
                    expected(builder, records, Some(index)),
                )
            })
            .collect(),
    )
}

/// The tree the read model reads.
fn read_back<'r>(records: impl Iterator<Item = Record<'r, 'r, 'r>>) -> Tree {
    Tree(
        records
            .map(|record| {
                let file_id = record
                    .referenced_file_id()
                    .map(|id| id.into_iter().map(str::to_owned).collect());
                (
                    record.record_type().unwrap_or_default().to_owned(),
                    file_id,
                    read_back(record.children()),
                )
            })
            .collect(),
    )
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 4))]

    #[test]
    fn the_read_model_reads_back_any_tree_written(
        steps in proptest::collection::vec(
            (
                any::<prop::sample::Index>(),
                any::<prop::sample::Index>(),
                0_u8..3,
                proptest::collection::vec(0_u8..4, 1..4),
            ),
            0..40,
        ),
        file_set_id in "[A-Z0-9_]{0,16}",
    ) {
        // Covers: REQ-PARSE-0015
        let mut builder = builder();
        builder.set_file_set_id(&file_set_id).expect("valid");
        let mut records: Vec<(Option<usize>, RecordType)> = Vec::new();
        // Each step: a parent picked among the root and the records so far, a type among those it
        // may hold, and a File ID: none, the builder's, or one given.
        for (parent, pick, file, given) in steps {
            let parent = parent.index(records.len() + 1).checked_sub(1);
            let allowed = parent
                .and_then(|p| records.get(p))
                .map_or(RecordType::ROOT_ENTITY, |(_, t)| t.lower_level());
            let record_type = *pick.get(allowed);
            let record = match parent {
                Some(p) => builder.add_child(RecordId(p), record_type, keys_for(record_type)),
                None => builder.add_root(record_type, keys_for(record_type)),
            }
            .expect("allowed by Table F.4-1");
            prop_assert_eq!(record.index(), records.len());
            records.push((parent, record_type));
            match file {
                1 => match builder.assign_file_id(record) {
                    Ok(_) | Err(DirectoryError::TooDeep { .. }) => {}
                    Err(error) => prop_assert!(false, "{}", error),
                },
                2 => {
                    // Few names, so that they collide.
                    let given = FileId::new(given.iter().map(|n| ["A", "B", "P0000001", "I0000001"][usize::from(*n)]))
                        .expect("valid");
                    match builder.set_file_id(record, given) {
                        Ok(()) | Err(DirectoryError::FileIdTaken { .. } | DirectoryError::FileIdClash { .. }) => {}
                        Err(error) => prop_assert!(false, "{}", error),
                    }
                }
                _ => {}
            }
        }

        let bytes = written(&builder);
        let file = read_file(&bytes).expect("reads");
        let directory = Directory::new(&file, bytes.len() as u64, None);
        prop_assert!(directory.is_consistent(), "{:?}", directory.diagnostics());
        prop_assert_eq!(directory.records().count(), records.len());
        prop_assert_eq!(read_back(directory.roots()), expected(&builder, &records, None));
        prop_assert_eq!(
            value(&file.dataset, tags::FILE_SET_ID).map(|v| String::from_utf8_lossy(v).trim_end().to_owned()),
            Some(file_set_id)
        );
    }
}
