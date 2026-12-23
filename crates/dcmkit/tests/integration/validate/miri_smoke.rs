//! A short pass through the validator's entry points, for Miri.
//!
//! The Miri job (`.github/workflows/hardening.yml`) runs no other integration test of the
//! validator: validating a data set takes many minutes under Miri, and the whole suite would take
//! hours. It is one test, so that what a process builds once (the parsed conditions, the tables'
//! indexes) is built once, and it uses few, small data sets.

use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::iod::iod_for_sop_class;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, write_file};
use dcmkit::validate::{
    Report, Rule, Severity, ValidateOptions, validate, validate_against, validate_file,
    validate_with,
};

const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.1";

/// A CT image data set with its SOP Class and Instance UIDs, and a Referenced Image Sequence
/// (0008,1140) of one item that names no SOP Instance.
fn ct() -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_str(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_str(tags::SOP_INSTANCE_UID, INSTANCE)
        .expect("a UID");
    dataset.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    dataset
}

/// A file of [`ct`] whose Media Storage SOP Class UID (0002,0002) is `media`.
fn file(media: &str) -> DicomFile<'static> {
    let mut meta = Dataset::new();
    meta.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        vec![0, 1],
    ));
    for (tag, value) in [
        (tags::MEDIA_STORAGE_SOP_CLASS_UID, media),
        (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, INSTANCE),
        (tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
        (
            tags::IMPLEMENTATION_CLASS_UID,
            "1.2.826.0.1.3680043.9.9999.2",
        ),
    ] {
        meta.set_str(tag, value).expect("a UID");
    }
    DicomFile::new(FileMeta::new(meta), ct())
}

/// Whether `report` has a finding of `rule` at the path that reads `path`.
fn has(report: &Report, rule: Rule, path: &str) -> bool {
    report
        .findings
        .iter()
        .any(|finding| finding.rule == rule && finding.path.to_string() == path)
}

#[test]
fn the_entry_points_report_what_a_small_file_lacks() {
    // Covers: REQ-VAL-0007
    let dataset = ct();
    let report = validate(&dataset);
    assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
    assert!(has(&report, Rule::TypeOneAbsent, "(0020,000D)"));
    assert!(has(
        &report,
        Rule::TypeOneAbsent,
        "(0008,1140)[0].(0008,1155)"
    ));
    let study = report
        .findings
        .iter()
        .find(|finding| finding.path.to_string() == "(0020,000D)")
        .expect("reported");
    assert_eq!(study.severity, Severity::Error);
    assert_eq!(study.clause, "PS3.5 §7.4.1");
    assert!(report.to_json().contains("\"V0101\""));

    let iod = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("an IOD");
    assert_eq!(validate_against(&dataset, iod).findings, report.findings);

    let mut options = ValidateOptions::default();
    options.max_findings = 1;
    let cut = validate_with(&dataset, &options);
    assert_eq!(cut.findings.len(), 2);
    assert_eq!(cut.findings[1].rule, Rule::Truncated);

    // A file whose File Meta Information names another SOP Class than its data set.
    let of_file = validate_file(&file(uids::MR_IMAGE_STORAGE));
    assert!(has(&of_file, Rule::SopClassMismatch, "(0002,0002)"));
    assert!(has(&of_file, Rule::TypeOneAbsent, "(0020,000D)"));

    // From bytes: what the parser reads is what the validator sees.
    let bytes = write_file(
        &file(uids::CT_IMAGE_STORAGE),
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::default(),
    )
    .expect("writes")
    .bytes;
    let read = read_file(&bytes).expect("reads");
    let of_read = validate_file(&read);
    assert!(
        !of_read
            .findings
            .iter()
            .any(|f| f.rule == Rule::SopClassMismatch)
    );
    assert!(has(
        &of_read,
        Rule::TypeOneAbsent,
        "(0008,1140)[0].(0008,1155)"
    ));
}
