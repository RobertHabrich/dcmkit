use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::core::{Tag, Uid, Vr};
use crate::dictionary::{tags, uids};
use crate::encoding::TransferSyntax;
use crate::object::dicomdir::{Directory, Record, RecordType};
use crate::object::{DataElement, Dataset, DicomFile, FileMeta};
use crate::parser::dicomdir::{DirectoryError, FileId};
use crate::parser::{ParseError, ReadOptions, WriteOptions, read_file, read_file_with, write_file};
use proptest::prelude::*;

use crate::fileset::{FileSetBuilder, InstanceError};

/// The root of the UIDs these tests make up.
const ROOT: &str = "1.2.826.0.1.3680043.9.9999.547";

fn uid(suffix: &str) -> String {
    format!("{ROOT}.{suffix}")
}

fn id(text: &str) -> FileId {
    text.parse().expect("a valid File ID")
}

fn builder() -> FileSetBuilder {
    FileSetBuilder::with_file_set_uid(Uid::new(&uid("0")).expect("a UID"))
}

/// A CT image with every Type 1 key of its PATIENT, STUDY, SERIES and IMAGE records, by the
/// numbers of its patient, study, series and instance.
fn ct(patient: u32, study: u32, series: u32, instance: u32) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("UI");
    set.set_uid(tags::SOP_INSTANCE_UID, &uid(&format!("4.{instance}")))
        .expect("UI");
    set.set_uid(tags::STUDY_INSTANCE_UID, &uid(&format!("2.{study}")))
        .expect("UI");
    set.set_uid(tags::SERIES_INSTANCE_UID, &uid(&format!("3.{series}")))
        .expect("UI");
    for (tag, value) in [
        (tags::PATIENT_ID, format!("P{patient}")),
        (tags::PATIENT_NAME, format!("Doe^Patient{patient}")),
        (tags::STUDY_DATE, "20240301".to_owned()),
        (tags::STUDY_TIME, "120000".to_owned()),
        (tags::STUDY_ID, format!("{study}")),
        (tags::MODALITY, "CT".to_owned()),
        (tags::SERIES_NUMBER, format!("{series}")),
        (tags::INSTANCE_NUMBER, format!("{instance}")),
    ] {
        set.set_str(tag, &value).expect("a valid value");
    }
    set
}

/// `dataset` written as a Part-10 file, whose File Meta Information the writer fills in.
fn bytes(dataset: Dataset<'_>) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::default(), dataset);
    write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .expect("writes")
    .bytes
}

/// `dataset` as a file read back, its File Meta Information complete.
fn file(dataset: Dataset<'_>) -> DicomFile<'static> {
    read_file(&bytes(dataset)).expect("reads").into_owned()
}

/// The DICOMDIR of `builder`, written and read back, checked to have no diagnostics.
fn written(builder: FileSetBuilder) -> (Vec<u8>, DicomFile<'static>) {
    let bytes = builder
        .finish()
        .write(WriteOptions::new())
        .expect("writes")
        .bytes;
    let file = read_file(&bytes).expect("reads").into_owned();
    let directory = Directory::new(&file, bytes.len() as u64, None);
    assert!(
        directory.diagnostics().is_empty(),
        "{:?}",
        directory.diagnostics()
    );
    (bytes, file)
}

fn value<'r>(record: &Record<'_, 'r, '_>, tag: Tag) -> Option<&'r [u8]> {
    record.dataset().get(tag).and_then(DataElement::value_bytes)
}

#[test]
fn instances_are_filed_by_patient_study_and_series() {
    // Covers: REQ-PARSE-0015
    let mut file_set = builder();
    let layout = [
        (1, 1, 1, 1),
        (1, 1, 1, 2),
        (1, 1, 2, 3),
        (1, 2, 3, 4),
        (2, 3, 4, 5),
    ];
    for (patient, study, series, instance) in layout {
        file_set
            .add_file(
                id(&format!("IMG{instance}")),
                &file(ct(patient, study, series, instance)),
            )
            .expect("added");
    }
    let (bytes, dicomdir) = written(file_set);
    let directory = Directory::new(&dicomdir, bytes.len() as u64, None);
    let patients: Vec<_> = directory.roots().collect();
    assert_eq!(patients.len(), 2);
    assert_eq!(value(&patients[0], tags::PATIENT_ID), Some(&b"P1"[..]));
    assert_eq!(
        value(&patients[0], tags::PATIENT_NAME),
        Some(&b"Doe^Patient1"[..])
    );
    let studies: Vec<_> = patients[0].children().collect();
    assert_eq!(studies.len(), 2);
    for study in &studies {
        assert_eq!(study.known_record_type(), Some(RecordType::Study));
        for tag in [tags::STUDY_DATE, tags::STUDY_TIME, tags::STUDY_ID] {
            assert!(value(study, tag).is_some(), "{tag}");
        }
        // Type 2 keys the instance lacks are there, empty (PS3.3 Table F.5-2).
        for tag in [tags::STUDY_DESCRIPTION, tags::ACCESSION_NUMBER] {
            assert_eq!(value(study, tag), Some(&b""[..]), "{tag}");
        }
    }
    let series: Vec<_> = studies[0].children().collect();
    assert_eq!(series.len(), 2);
    let images: Vec<_> = series[0].children().collect();
    assert_eq!(images.len(), 2);
    let image = &images[1];
    assert_eq!(image.known_record_type(), Some(RecordType::Image));
    assert_eq!(image.referenced_file_id(), Some(vec!["IMG2"]));
    assert_eq!(
        image.referenced_sop_class_uid(),
        Some(uids::CT_IMAGE_STORAGE)
    );
    let instance_uid = uid("4.2");
    assert_eq!(
        image.referenced_sop_instance_uid(),
        Some(instance_uid.as_str())
    );
    assert_eq!(
        image.referenced_transfer_syntax_uid(),
        Some(uids::EXPLICIT_VR_LITTLE_ENDIAN)
    );
    assert_eq!(value(image, tags::INSTANCE_NUMBER), Some(&b"2 "[..]));
    assert!(
        image.dataset().get(tags::SOP_INSTANCE_UID).is_none(),
        "no attribute but the keys"
    );
    assert_eq!(directory.records().count(), 2 + 3 + 4 + 5);
}

#[test]
fn a_study_takes_its_keys_from_its_first_instance() {
    // Covers: REQ-PARSE-0015
    let mut file_set = builder();
    file_set
        .add_file(id("A"), &file(ct(1, 1, 1, 1)))
        .expect("added");
    let mut second = ct(1, 1, 1, 2);
    second.remove(tags::STUDY_ID);
    second.remove(tags::PATIENT_NAME);
    let record = file_set
        .add_file(id("B"), &file(second))
        .expect("the study is filed already");
    assert_eq!(record.index(), 4, "an image record and nothing else");
}

#[test]
fn a_refused_instance_adds_nothing() {
    // Covers: REQ-PARSE-0015
    let mut file_set = builder();
    for (remove, record_type) in [
        (tags::PATIENT_ID, RecordType::Patient),
        (tags::STUDY_INSTANCE_UID, RecordType::Study),
        (tags::STUDY_ID, RecordType::Study),
        (tags::SERIES_INSTANCE_UID, RecordType::Series),
        (tags::MODALITY, RecordType::Series),
        (tags::INSTANCE_NUMBER, RecordType::Image),
    ] {
        let mut instance = ct(1, 1, 1, 1);
        instance.remove(remove);
        assert_eq!(
            file_set.add_file(id("A"), &file(instance)),
            Err(InstanceError::MissingKey {
                record_type,
                tag: remove
            })
        );
    }
    let mut empty = ct(1, 1, 1, 1);
    empty.insert(DataElement::bytes(tags::STUDY_DATE, Vr::Da, Vec::new()));
    assert_eq!(
        file_set.add_file(id("A"), &file(empty)),
        Err(InstanceError::MissingKey {
            record_type: RecordType::Study,
            tag: tags::STUDY_DATE
        }),
        "empty is missing"
    );
    let record = file_set
        .add_file(id("A"), &file(ct(1, 1, 1, 1)))
        .expect("added");
    assert_eq!(record.index(), 3, "patient, study and series before it");
    written(file_set);
}

#[test]
fn the_file_meta_names_the_file() {
    // Covers: REQ-PARSE-0015
    let full = file(ct(1, 1, 1, 1));
    for missing in [
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        tags::TRANSFER_SYNTAX_UID,
    ] {
        let mut meta = full.meta.elements().clone();
        meta.remove(missing);
        let lacking = DicomFile::new(FileMeta::new(meta), full.dataset.clone());
        assert_eq!(
            builder().add_file(id("A"), &lacking),
            Err(InstanceError::NoFileMeta { tag: missing })
        );
    }
}

#[test]
fn a_sop_class_without_a_record_type_is_refused() {
    // Covers: REQ-PARSE-0015
    for sop_class in [
        "1.2.826.0.1.3680043.9.9999.547.99",
        uids::ULTRASOUND_IMAGE_STORAGE_RETIRED,
        uids::CT_DEFINED_PROCEDURE_PROTOCOL_STORAGE,
    ] {
        let mut instance = ct(1, 1, 1, 1);
        instance
            .set_uid(tags::SOP_CLASS_UID, sop_class)
            .expect("UI");
        assert_eq!(
            builder().add_file(id("A"), &file(instance)),
            Err(InstanceError::NoRecordType {
                sop_class: sop_class.to_owned()
            })
        );
    }
}

#[test]
fn an_instance_that_contradicts_the_file_set_is_refused() {
    // Covers: REQ-PARSE-0015
    let mut file_set = builder();
    file_set
        .add_file(id("A"), &file(ct(1, 1, 1, 1)))
        .expect("added");
    assert_eq!(
        file_set.add_file(id("B"), &file(ct(1, 1, 1, 1))),
        Err(InstanceError::Conflict {
            tag: tags::MEDIA_STORAGE_SOP_INSTANCE_UID
        }),
        "the same instance twice"
    );
    assert_eq!(
        file_set.add_file(id("B"), &file(ct(2, 1, 2, 2))),
        Err(InstanceError::Conflict {
            tag: tags::STUDY_INSTANCE_UID
        }),
        "the study under another patient"
    );
    assert_eq!(
        file_set.add_file(id("B"), &file(ct(1, 2, 1, 2))),
        Err(InstanceError::Conflict {
            tag: tags::SERIES_INSTANCE_UID
        }),
        "the series in another study"
    );
    let record = file_set
        .add_file(id("B"), &file(ct(1, 2, 2, 2)))
        .expect("added");
    assert_eq!(record.index(), 6, "a study, a series, an image");
}

#[test]
fn the_directory_refuses_what_it_refuses() {
    // Covers: REQ-PARSE-0015
    let mut file_set = builder();
    file_set
        .add_file(id(r"A\B"), &file(ct(1, 1, 1, 1)))
        .expect("added");
    assert!(matches!(
        file_set.add_file(id(r"A\B"), &file(ct(1, 1, 1, 2))),
        Err(InstanceError::Directory(DirectoryError::FileIdTaken { .. }))
    ));
    assert!(matches!(
        file_set.add_file(id("A"), &file(ct(1, 1, 1, 2))),
        Err(InstanceError::Directory(DirectoryError::FileIdClash { .. }))
    ));
    // PS3.3 Table F.4-1 lets SURFACE SCAN be under no SERIES record.
    let mut scan = ct(1, 1, 1, 3);
    scan.set_uid(tags::SOP_CLASS_UID, uids::SURFACE_SCAN_MESH_STORAGE)
        .expect("UI");
    assert_eq!(
        file_set.add_file(id("C"), &file(scan)),
        Err(InstanceError::Directory(DirectoryError::NotAllowed {
            parent: Some(RecordType::Series),
            child: RecordType::SurfaceScan
        }))
    );
    let record = file_set
        .add_file(id("C"), &file(ct(1, 1, 1, 2)))
        .expect("added");
    assert_eq!(record.index(), 4);
}

#[test]
fn a_new_patient_under_a_file_id_refused_leaves_no_record() {
    // Covers: REQ-PARSE-0015
    let mut file_set = builder();
    file_set
        .add_file(id(r"A\B"), &file(ct(1, 1, 1, 1)))
        .expect("added");
    // A patient, study and series not yet filed, each of which would be a new record.
    assert!(matches!(
        file_set.add_file(id(r"A\B"), &file(ct(2, 9, 9, 2))),
        Err(InstanceError::Directory(DirectoryError::FileIdTaken { .. }))
    ));
    assert!(matches!(
        file_set.add_file(id("A"), &file(ct(2, 9, 9, 2))),
        Err(InstanceError::Directory(DirectoryError::FileIdClash { .. }))
    ));
    let record = file_set
        .add_file(id("C"), &file(ct(2, 9, 9, 2)))
        .expect("added");
    assert_eq!(
        record.index(),
        7,
        "four records before, and the new patient, study and series, but none left behind"
    );
    let (bytes, dicomdir) = written(file_set);
    let directory = Directory::new(&dicomdir, bytes.len() as u64, None);
    assert_eq!(
        directory.roots().count(),
        2,
        "two patients, the refused adds none"
    );
}

#[test]
fn add_path_reads_a_grouping_key_left_unread() {
    // Covers: REQ-PARSE-0015
    use std::io::Cursor;

    let bytes = bytes(ct(1, 1, 1, 1));
    let options = ReadOptions::new().with_defer_values_above(4);
    let deferred = read_file_with(&bytes, options).expect("reads");
    assert!(
        deferred
            .dataset
            .get(tags::STUDY_INSTANCE_UID)
            .is_some_and(DataElement::is_deferred)
    );
    let mut file_set = builder();
    let mut source = Cursor::new(&bytes);
    let mut load = |element: &DataElement<'_>| crate::fileset::load_from(&mut source, element);
    file_set
        .add(id("A"), &deferred, &mut load)
        .expect("the keys read as needed");
    let (written_bytes, dicomdir) = written(file_set);
    let directory = Directory::new(&dicomdir, written_bytes.len() as u64, None);
    let study = directory
        .records()
        .find(|record| record.known_record_type() == Some(RecordType::Study))
        .expect("a STUDY record");
    assert_eq!(
        value(&study, tags::STUDY_INSTANCE_UID),
        Some(uid("2.1").as_bytes())
    );
}

#[test]
fn a_key_not_read_is_refused() {
    // Covers: REQ-PARSE-0015
    let bytes = bytes(ct(1, 1, 1, 1));
    let deferred =
        read_file_with(&bytes, ReadOptions::new().with_defer_values_above(4)).expect("reads");
    assert_eq!(
        builder().add_file(id("A"), &deferred),
        Err(InstanceError::Unread {
            tag: tags::STUDY_INSTANCE_UID
        })
    );
    let stopped = read_file_with(
        &bytes,
        ReadOptions::new().with_stop_before(tags::INSTANCE_NUMBER),
    )
    .expect("reads");
    assert_eq!(
        builder().add_file(id("A"), &stopped),
        Err(InstanceError::Unread {
            tag: tags::INSTANCE_NUMBER
        })
    );
    let header = read_file_with(
        &bytes,
        ReadOptions::new().with_stop_before(tags::PIXEL_DATA),
    )
    .expect("reads");
    builder()
        .add_file(id("A"), &header)
        .expect("every key is before Pixel Data");
}

#[test]
fn an_instance_without_a_patient_goes_in_the_root_directory_entity() {
    // Covers: REQ-PARSE-0015
    let mut palette = Dataset::new();
    palette
        .set_uid(tags::SOP_CLASS_UID, uids::COLOR_PALETTE_STORAGE)
        .expect("UI");
    palette
        .set_uid(tags::SOP_INSTANCE_UID, &uid("5.1"))
        .expect("UI");
    palette
        .set_str(tags::CONTENT_LABEL, "HOT_IRON")
        .expect("CS");
    let mut file_set = builder();
    file_set
        .add_file(id("A"), &file(ct(1, 1, 1, 1)))
        .expect("added");
    let record = file_set.add_file(id("PAL"), &file(palette)).expect("added");
    assert_eq!(record.index(), 4);
    let (bytes, dicomdir) = written(file_set);
    let directory = Directory::new(&dicomdir, bytes.len() as u64, None);
    let roots: Vec<_> = directory
        .roots()
        .filter_map(|r| r.known_record_type())
        .collect();
    assert_eq!(roots, [RecordType::Patient, RecordType::Palette]);
    let palette = directory.roots().nth(1).expect("the palette");
    assert_eq!(value(&palette, tags::CONTENT_DESCRIPTION), Some(&b""[..]));
}

#[test]
fn extended_characters_bring_their_specific_character_set() {
    // Covers: REQ-PARSE-0015
    let mut instance = ct(1, 1, 1, 1);
    instance.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        &b"ISO_IR 100"[..],
    ));
    instance.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        &b"M\xFCller^Hans"[..],
    ));
    let mut file_set = builder();
    file_set.add_file(id("A"), &file(instance)).expect("added");
    let (bytes, dicomdir) = written(file_set);
    let directory = Directory::new(&dicomdir, bytes.len() as u64, None);
    let by_type: BTreeMap<_, _> = directory
        .records()
        .map(|r| {
            (
                r.record_type().unwrap_or_default().to_owned(),
                value(&r, tags::SPECIFIC_CHARACTER_SET).map(<[u8]>::to_vec),
            )
        })
        .collect();
    let latin1 = Some(b"ISO_IR 100".to_vec());
    assert_eq!(by_type["PATIENT"], latin1, "a name beyond ASCII");
    assert_eq!(by_type["STUDY"], None, "text keys, but ASCII only");
    assert_eq!(by_type["SERIES"], None, "CS, UI and IS keys only");
    assert_eq!(by_type["IMAGE"], None);
    let patient = directory.roots().next().expect("the patient");
    assert_eq!(
        patient
            .dataset()
            .get(tags::PATIENT_NAME)
            .map(|name| name.strings_in(patient.dataset().character_set())),
        Some(Ok(vec!["Müller^Hans".into()]))
    );
}

/// A scratch directory of its own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "dcmkit-fileset-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("creates the directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[cfg_attr(miri, ignore = "file system access")]
fn add_path_reads_the_header_and_the_keys_it_needs() {
    // Covers: REQ-PARSE-0015
    let scratch = Scratch::new();
    let mut instance = ct(1, 1, 1, 1);
    // A key longer than what `add_path` reads at first, and Pixel Data it does not read.
    let description = "D".repeat(5000);
    instance.insert(DataElement::bytes(
        tags::STUDY_DESCRIPTION,
        Vr::Lo,
        description.clone().into_bytes(),
    ));
    instance.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 64]));
    std::fs::create_dir_all(scratch.0.join("CT")).expect("a folder");
    std::fs::write(scratch.0.join("CT").join("IMG1"), bytes(instance)).expect("written");

    let mut file_set = builder();
    file_set
        .add_path(&scratch.0, id(r"CT\IMG1"))
        .expect("added");
    let missing = file_set.add_path(&scratch.0, id(r"CT\IMG2"));
    assert!(
        matches!(missing, Err(InstanceError::Read(ParseError::Io { .. }))),
        "{missing:?}"
    );
    std::fs::write(scratch.0.join("JUNK"), b"not DICOM").expect("written");
    assert!(matches!(
        file_set.add_path(&scratch.0, id("JUNK")),
        Err(InstanceError::Read(_))
    ));
    let (bytes, dicomdir) = written(file_set);
    let directory = Directory::new(&dicomdir, bytes.len() as u64, None);
    let study = directory
        .records()
        .find(|r| r.known_record_type() == Some(RecordType::Study))
        .expect("the study");
    assert_eq!(
        value(&study, tags::STUDY_DESCRIPTION),
        Some(description.as_bytes())
    );
}

/// One instance of a generated File-set: the numbers of its patient, study and series, the
/// patient's and the study's taken from the series', so that the tree is consistent.
fn layouts() -> impl Strategy<Value = Vec<(u32, u32, u32)>> {
    prop::collection::vec((0..3u32, 0..2u32, 0..2u32), 1..24).prop_map(|draws| {
        draws
            .into_iter()
            .map(|(patient, study, series)| {
                let study = patient * 2 + study;
                (patient, study, study * 2 + series)
            })
            .collect()
    })
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(32, 2))]

    #[test]
    fn a_file_set_reads_back_as_built(layout in layouts()) {
        // Covers: REQ-PARSE-0015
        let mut file_set = builder();
        let mut expected: BTreeMap<u32, BTreeMap<u32, BTreeMap<u32, Vec<String>>>> =
            BTreeMap::new();
        for (instance, &(patient, study, series)) in (1..).zip(&layout) {
            let file_id = format!("I{instance}");
            file_set
                .add_file(id(&file_id), &file(ct(patient, study, series, instance)))
                .expect("added");
            expected
                .entry(patient)
                .or_default()
                .entry(study)
                .or_default()
                .entry(series)
                .or_default()
                .push(file_id);
        }
        let (bytes, dicomdir) = written(file_set);
        let directory = Directory::new(&dicomdir, bytes.len() as u64, None);
        prop_assert!(directory.is_consistent());
        let mut actual: BTreeMap<u32, BTreeMap<u32, BTreeMap<u32, Vec<String>>>> =
            BTreeMap::new();
        let number = |record: &Record<'_, '_, '_>, tag: Tag| -> u32 {
            let text = record.dataset().get(tag).map(|e| e.strings()).expect("the key").expect("text");
            text[0].trim_start_matches(|c: char| !c.is_ascii_digit()).trim().parse().expect("a number")
        };
        for patient in directory.roots() {
            let p = number(&patient, tags::PATIENT_ID);
            for study in patient.children() {
                let s = number(&study, tags::STUDY_ID);
                for series in study.children() {
                    let e = number(&series, tags::SERIES_NUMBER);
                    for image in series.children() {
                        prop_assert_eq!(image.known_record_type(), Some(RecordType::Image));
                        let file_id = image.referenced_file_id().expect("a file").join("\\");
                        let instance = number(&image, tags::INSTANCE_NUMBER);
                        prop_assert_eq!(&file_id, &format!("I{instance}"));
                        let instance_uid = uid(&format!("4.{instance}"));
                        prop_assert_eq!(
                            image.referenced_sop_instance_uid(),
                            Some(instance_uid.as_str())
                        );
                        actual.entry(p).or_default().entry(s).or_default().entry(e).or_default().push(file_id);
                    }
                }
            }
        }
        prop_assert_eq!(actual, expected);
    }
}
