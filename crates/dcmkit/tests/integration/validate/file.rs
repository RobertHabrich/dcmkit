//! Validating a file: the SOP Class from the data set's SOP Class UID (0008,0016), or, when the
//! data set has none, from the Media Storage SOP Class UID (0002,0002) of the File Meta
//! Information (PS3.10 §7.1), and the two compared (REQ-VAL-0002, REQ-VAL-0007).

use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::validate::{
    Part, Report, Rule, Severity, TagPath, ValidateOptions, validate, validate_file,
    validate_file_with,
};

/// A UID of no SOP Class of the standard.
const PRIVATE_SOP_CLASS: &str = "1.2.826.0.1.3680043.9.9999.77";

/// The element `tag`, a UI with the bytes `value`.
fn uid(tag: dcmkit::core::Tag, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, Vr::Ui, value.to_vec())
}

/// A file of `dataset` whose File Meta Information holds `media`, its (0002,0002), if any, and
/// the other Type 1 elements of PS3.10 Table 7.1-1 the reader keeps, so that it has no findings
/// of their presence.
fn file(media: Option<DataElement<'static>>, dataset: Dataset<'static>) -> DicomFile<'static> {
    let mut meta = Dataset::new();
    meta.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        vec![0, 1],
    ));
    meta.set_str(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.1",
    )
    .expect("a UID");
    meta.set_str(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN)
        .expect("a UID");
    meta.set_str(
        tags::IMPLEMENTATION_CLASS_UID,
        "1.2.826.0.1.3680043.9.9999.2",
    )
    .expect("a UID");
    if let Some(element) = media {
        meta.insert(element);
    }
    DicomFile::new(FileMeta::new(meta), dataset)
}

/// The (0002,0002) element naming `sop_class`, padded with a NULL as PS3.5 §6.2 pads a UI.
fn media(sop_class: &str) -> DataElement<'static> {
    let mut value = sop_class.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, &value)
}

/// A data set with a SOP Instance UID and, if given, the SOP Class UID element `sop_class`.
fn dataset(sop_class: Option<DataElement<'static>>) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")
        .expect("a UID");
    if let Some(element) = sop_class {
        dataset.insert(element);
    }
    dataset
}

/// The data set of a DICOMDIR, without SOP Class UID (0008,0016) (PS3.3 Annex F, PS3.10 §8).
fn directory() -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset.set_str(tags::FILE_SET_ID, "SET").expect("a CS");
    dataset
}

/// The rules of `report`'s findings, in order.
fn rules(report: &Report) -> Vec<Rule> {
    report.findings.iter().map(|finding| finding.rule).collect()
}

/// `report` without its findings in the File Meta Information: what it says of the data set.
fn of_the_dataset(mut report: Report) -> Report {
    report
        .findings
        .retain(|finding| finding.part == Part::Dataset);
    report
}

#[test]
fn a_dicomdir_is_validated_against_the_basic_directory_iod() {
    // Covers: REQ-VAL-0002, REQ-VAL-0007
    let file = file(
        Some(media(uids::MEDIA_STORAGE_DIRECTORY_STORAGE)),
        directory(),
    );
    let report = validate_file(&file);
    let iod = report.iod.expect("the IOD of (0002,0002)");
    assert_eq!((iod.name, iod.section), ("Basic Directory IOD", "F.3"));
    // The Basic Directory IOD has no SOP Common Module: the absent (0008,0016) is no finding.
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.path != TagPath::element(tags::SOP_CLASS_UID)),
        "{:#?}",
        report.findings
    );
    assert!(!rules(&report).contains(&Rule::NoSopClass));
    // Its presence checks ran, along the modules of the Basic Directory IOD.
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.module.is_some_and(|m| m.section == "F.3.2.1")),
        "{:#?}",
        report.findings
    );
    // The data set alone, without its File Meta Information, names no IOD.
    assert_eq!(rules(&validate(&file.dataset)), [Rule::NoSopClass]);
}

#[test]
fn the_meta_sop_class_takes_the_place_of_an_absent_one_in_the_data_set() {
    // Covers: REQ-VAL-0002
    // The IOD is the CT Image IOD, whose SOP Common Module reports the absent (0008,0016).
    let file = file(Some(media(uids::CT_IMAGE_STORAGE)), dataset(None));
    let report = validate_file(&file);
    assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
    let sop_class = report
        .findings
        .iter()
        .find(|f| f.path == TagPath::element(tags::SOP_CLASS_UID))
        .expect("reported");
    assert_eq!(sop_class.rule, Rule::TypeOneAbsent);
    assert_eq!(sop_class.module.map(|m| m.section), Some("C.12.1"));
    assert!(!rules(&report).contains(&Rule::NoSopClass));
}

#[test]
fn a_meta_sop_class_of_no_iod_is_reported_on_the_meta() {
    // Covers: REQ-VAL-0007
    let report = validate_file(&file(Some(media(PRIVATE_SOP_CLASS)), dataset(None)));
    assert_eq!(report.iod, None);
    assert_eq!(rules(&report), [Rule::UnknownSopClass]);
    let finding = &report.findings[0];
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(
        finding.path,
        TagPath::element(tags::MEDIA_STORAGE_SOP_CLASS_UID)
    );
    assert!(
        finding
            .message
            .contains("(0002,0002) 1.2.826.0.1.3680043.9.9999.77"),
        "{}",
        finding.message
    );
    assert!(
        !finding.message.contains("(0008,0016)"),
        "{}",
        finding.message
    );
}

#[test]
fn without_either_sop_class_there_is_no_iod() {
    // Covers: REQ-VAL-0007
    for meta in [
        None,
        Some(uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, b"")),
        Some(uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, b"\0\0")),
        Some(uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, &[0xFF, 0x00])),
        Some(DataElement::sequence(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            vec![],
        )),
    ] {
        let file = file(meta.clone(), dataset(None));
        // A (0002,0002) that does not read as a UID may have findings of its value's format.
        let report = of_the_dataset(validate_file(&file));
        assert_eq!(report.iod, None, "{meta:?}");
        assert_eq!(rules(&report), [Rule::NoSopClass], "{meta:?}");
        assert_eq!(report, validate(&file.dataset), "as the data set alone");
    }
}

#[test]
fn a_present_sop_class_that_does_not_read_is_not_replaced() {
    // Covers: REQ-VAL-0007
    // Only an absent (0008,0016) falls back on (0002,0002): one present but empty, or not text,
    // is reported as it is.
    for value in [&b""[..], b"\0\0", &[0xFF, 0x00]] {
        let element = uid(tags::SOP_CLASS_UID, value);
        let file = file(
            Some(media(uids::MEDIA_STORAGE_DIRECTORY_STORAGE)),
            dataset(Some(element)),
        );
        let report = validate_file(&file);
        assert_eq!(report.iod, None, "{value:?}");
        assert_eq!(report.findings[0].rule, Rule::NoSopClass, "{value:?}");
        assert_eq!(report, validate(&file.dataset), "as the data set alone");
    }
}

#[test]
fn differing_sop_classes_are_an_error_and_the_data_set_s_own_one_wins() {
    // Covers: REQ-VAL-0002, REQ-VAL-0007
    let sop_class = uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE.as_bytes());
    let file = file(
        Some(media(uids::MR_IMAGE_STORAGE)),
        dataset(Some(sop_class)),
    );
    let report = validate_file(&file);
    assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
    let first = &report.findings[0];
    assert_eq!(first.rule, Rule::SopClassMismatch);
    assert_eq!(first.rule.to_string(), "V0004");
    assert_eq!(first.severity, Severity::Error);
    assert_eq!(first.clause, "PS3.10 §7.1");
    assert_eq!(first.module, None);
    assert_eq!(
        first.path,
        TagPath::element(tags::MEDIA_STORAGE_SOP_CLASS_UID)
    );
    assert!(
        first.message.contains(uids::CT_IMAGE_STORAGE),
        "{}",
        first.message
    );
    assert!(
        first.message.contains(uids::MR_IMAGE_STORAGE),
        "{}",
        first.message
    );
    // The rest is the report of the data set alone.
    assert_eq!(report.findings[1..], validate(&file.dataset).findings[..]);
    assert_eq!(
        rules(&report)
            .iter()
            .filter(|&&rule| rule == Rule::SopClassMismatch)
            .count(),
        1
    );

    // It comes before the finding that the data set's own SOP Class names no IOD.
    let sop_class = uid(tags::SOP_CLASS_UID, b"1.2.826.0.1.3680043.9.9999.77\0");
    let file = self::file(
        Some(media(uids::CT_IMAGE_STORAGE)),
        dataset(Some(sop_class)),
    );
    let report = validate_file(&file);
    assert_eq!(report.iod, None);
    assert_eq!(
        rules(&report),
        [Rule::SopClassMismatch, Rule::UnknownSopClass]
    );
    assert_eq!(
        report.findings[1].path,
        TagPath::element(tags::SOP_CLASS_UID)
    );
}

#[test]
fn equal_sop_classes_padded_differently_agree() {
    // Covers: REQ-VAL-0007
    let ct = uids::CT_IMAGE_STORAGE;
    for (data, meta) in [
        (format!("{ct}\0"), format!("{ct}\0")),
        (format!("{ct}\0"), format!("{ct} ")),
        (ct.to_owned(), format!("{ct}\0\0")),
    ] {
        let file = file(
            Some(uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, meta.as_bytes())),
            dataset(Some(uid(tags::SOP_CLASS_UID, data.as_bytes()))),
        );
        let report = validate_file(&file);
        assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
        assert!(
            !rules(&report).contains(&Rule::SopClassMismatch),
            "{data:?} {meta:?}"
        );
        // A UID padded with a space, which PS3.5 §9.1 pads with NULL, is a V0302 of the File
        // Meta Information, and no mismatch.
        assert_eq!(of_the_dataset(report), validate(&file.dataset));
    }
}

#[test]
fn the_mismatch_counts_against_the_bound() {
    // Covers: REQ-VAL-0007
    let sop_class = uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE.as_bytes());
    let file = file(
        Some(media(uids::MR_IMAGE_STORAGE)),
        dataset(Some(sop_class)),
    );
    let report = validate_file_with(&file, &ValidateOptions::new().with_max_findings(1));
    assert_eq!(rules(&report), [Rule::SopClassMismatch, Rule::Truncated]);
}

#[test]
fn a_directory_record_requires_the_reference_attributes_when_it_references_an_instance() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table F.3-3: a record references a SOP Instance when any of (0004,1500),
    // (0004,1510), (0004,1511) and (0004,1512) is present; the others are then required.
    let mut referencing = Dataset::new();
    referencing
        .set_str(tags::DIRECTORY_RECORD_TYPE, "IMAGE")
        .expect("a CS");
    referencing.insert(DataElement::bytes(
        tags::REFERENCED_FILE_ID,
        Vr::Cs,
        b"DIR\\IM1 ".to_vec(),
    ));
    referencing.insert(uid(
        tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE,
        b"1.2.826.0.1.3680043.9.9999.2\0",
    ));
    let mut empty = Dataset::new();
    empty
        .set_str(tags::DIRECTORY_RECORD_TYPE, "PATIENT")
        .expect("a CS");
    let mut dataset = directory();
    dataset.insert(DataElement::sequence(
        tags::DIRECTORY_RECORD_SEQUENCE,
        vec![referencing, empty],
    ));
    let report = validate_file(&file(
        Some(media(uids::MEDIA_STORAGE_DIRECTORY_STORAGE)),
        dataset,
    ));
    let at = |path: &str| -> Vec<Rule> {
        report
            .findings
            .iter()
            .filter(|f| f.path.to_string() == path)
            .map(|f| f.rule)
            .collect()
    };
    // The first record references an instance: the absent two of the four are required.
    assert_eq!(at("(0004,1220)[0].(0004,1510)"), [Rule::TypeOneAbsent]);
    assert_eq!(at("(0004,1220)[0].(0004,1512)"), [Rule::TypeOneAbsent]);
    assert_eq!(at("(0004,1220)[0].(0004,1500)"), []);
    assert_eq!(at("(0004,1220)[0].(0004,1511)"), []);
    // Whether the instance encodes (0008,001A) is in its file.
    assert_eq!(
        at("(0004,1220)[0].(0004,151A)"),
        [Rule::UnverifiedCondition]
    );
    // The second references none: none of the five is required.
    for tag in ["1500", "1510", "1511", "1512", "151A"] {
        assert_eq!(at(&format!("(0004,1220)[1].(0004,{tag})")), [], "{tag}");
    }
}
