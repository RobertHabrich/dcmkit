//! Validating the File Meta Information of a file (PS3.10 §7.1): the formats of its values
//! (REQ-VAL-0005), its File Meta Information Version (0002,0001) (`V0005`), and the part of the
//! file each finding is in (REQ-VAL-0007).

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{tags, uids};
use dcmkit_object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit_validate::{
    Finding, Part, Report, Rule, Severity, TagPath, ValidateOptions, validate, validate_file,
    validate_file_with,
};
use proptest::prelude::*;

/// A SOP Instance UID of no meaning.
const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.1";

/// The element `tag` of VR `vr` with the value field `value`.
fn element(tag: Tag, vr: Vr, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.to_vec())
}

/// File Meta Information whose elements are those of a conforming CT image's, the File Meta
/// Information Version `00\01`, and `extra` in place of any of them with the same tag.
fn meta(extra: Vec<DataElement<'static>>) -> FileMeta<'static> {
    let mut meta = Dataset::new();
    meta.insert(element(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        &[0, 1],
    ));
    meta_without_version(meta, extra)
}

/// [`meta`] of the elements of `meta` and those of a conforming CT image's but the File Meta
/// Information Version, and `extra`.
fn meta_without_version(
    mut meta: Dataset<'static>,
    extra: Vec<DataElement<'static>>,
) -> FileMeta<'static> {
    meta.set_str(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    meta.set_str(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, INSTANCE)
        .expect("a UID");
    meta.set_str(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN)
        .expect("a UID");
    meta.set_str(
        tags::IMPLEMENTATION_CLASS_UID,
        "1.2.826.0.1.3680043.9.9999.2",
    )
    .expect("a UID");
    for extra in extra {
        meta.insert(extra);
    }
    FileMeta::new(meta)
}

/// A file of a CT image's SOP Class and Instance, its File Meta Information as [`meta`] makes it
/// with `extra`.
fn file(extra: Vec<DataElement<'static>>) -> DicomFile<'static> {
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_str(tags::SOP_INSTANCE_UID, INSTANCE)
        .expect("a UID");
    DicomFile::new(meta(extra), dataset)
}

/// The findings of `report` in the File Meta Information.
fn in_meta(report: &Report) -> Vec<&Finding> {
    report
        .findings
        .iter()
        .filter(|finding| finding.part == Part::FileMeta)
        .collect()
}

/// The findings of `report` in the File Meta Information, as `rule path`.
fn meta_rules(report: &Report) -> Vec<String> {
    in_meta(report)
        .iter()
        .map(|finding| format!("{} {}", finding.rule, finding.path))
        .collect()
}

#[test]
fn a_conforming_file_meta_has_no_finding() {
    // Covers: REQ-VAL-0005
    let report = validate_file(&file(vec![]));
    assert_eq!(meta_rules(&report), Vec::<String>::new(), "{report:#?}");
}

#[test]
fn file_meta_values_are_checked_against_their_vrs() {
    // Covers: REQ-VAL-0005, REQ-VAL-0007
    let file = file(vec![
        // Spaces alone, which PS3.5 Table 6.2-1 forbids of an AE.
        element(
            tags::SOURCE_APPLICATION_ENTITY_TITLE,
            Vr::Ae,
            b"                ",
        ),
        // A leading zero in a component (PS3.5 §9.1).
        element(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui, b"1.2.03\0"),
        // Longer than an SH's 16 characters.
        element(
            tags::IMPLEMENTATION_VERSION_NAME,
            Vr::Sh,
            b"MAROTECH REGISTER 5.0 ",
        ),
        // A space in a UI.
        element(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            format!("{} ", uids::EXPLICIT_VR_LITTLE_ENDIAN).as_bytes(),
        ),
    ]);
    let report = validate_file(&file);
    assert_eq!(
        meta_rules(&report),
        [
            "V0303 (0002,0003)",
            "V0302 (0002,0010)",
            "V0301 (0002,0013)",
            "V0303 (0002,0016)",
        ],
        "{report:#?}"
    );
    for finding in in_meta(&report) {
        assert_eq!(finding.severity, Severity::Error);
        assert!(finding.element_in(&file).is_some(), "{finding}");
        assert!(
            finding.path.get(&file.dataset).is_none(),
            "a group 0002 path is not in the data set: {finding}"
        );
        assert_eq!(finding.module, None);
    }
    let ae = in_meta(&report)[3];
    assert_eq!(
        ae.to_string(),
        "V0303 error meta (0002,0016): Source Application Entity Title (0002,0016): the AE \
         value \"                \" is spaces alone, which PS3.5 Table 6.2-1 forbids"
    );
}

#[test]
fn file_meta_null_padding_is_a_legacy_form_as_in_the_data_set() {
    // Covers: REQ-VAL-0005
    let report = validate_file(&file(vec![element(
        tags::IMPLEMENTATION_VERSION_NAME,
        Vr::Sh,
        b"DCMKIT_1\0\0",
    )]));
    let found = in_meta(&report);
    assert_eq!(found.len(), 1, "{report:#?}");
    assert_eq!(found[0].rule, Rule::LegacyForm);
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        found[0].path,
        TagPath::element(tags::IMPLEMENTATION_VERSION_NAME)
    );
}

#[test]
fn file_meta_text_is_of_the_default_character_repertoire() {
    // Covers: REQ-VAL-0005
    // The data set declares ISO 8859-1, under which E9H is 'é'; it does not apply to the File
    // Meta Information.
    let mut file = file(vec![element(
        tags::IMPLEMENTATION_VERSION_NAME,
        Vr::Sh,
        b"CAF\xE9",
    )]);
    file.dataset
        .set_str(tags::SPECIFIC_CHARACTER_SET, "ISO_IR 100")
        .expect("a CS");
    file.dataset
        .insert(element(tags::INSTITUTION_NAME, Vr::Lo, b"CAF\xE9"));
    let report = validate_file(&file);
    assert_eq!(meta_rules(&report), ["V0302 (0002,0013)"], "{report:#?}");
    assert!(
        report
            .findings
            .iter()
            .all(|finding| finding.path != TagPath::element(tags::INSTITUTION_NAME)),
        "the data set's own text is under its character set: {report:#?}"
    );
}

/// The [`Rule::FileMetaVersion`] findings of a file whose (0002,0001) is `version`.
fn version_findings(version: &[u8]) -> Vec<Finding> {
    let report = validate_file(&file(vec![element(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        version,
    )]));
    report
        .findings
        .into_iter()
        .filter(|finding| finding.rule == Rule::FileMetaVersion)
        .collect()
}

#[test]
fn a_file_meta_version_without_bit_0_of_its_second_byte_is_reported() {
    // Covers: REQ-VAL-0005, REQ-VAL-0007
    for (version, shown) in [
        (
            &[1u8, 0][..],
            "01\\00 (2 bytes): bit 0 of its second byte is clear",
        ),
        (
            &[0, 0][..],
            "00\\00 (2 bytes): bit 0 of its second byte is clear",
        ),
        (
            &[0, 2][..],
            "00\\02 (2 bytes): bit 0 of its second byte is clear",
        ),
    ] {
        let found = version_findings(version);
        assert_eq!(found.len(), 1, "{version:?}: {found:#?}");
        let finding = &found[0];
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(finding.clause, "PS3.10 §7.1");
        assert_eq!(finding.part, Part::FileMeta);
        assert_eq!(
            finding.path,
            TagPath::element(tags::FILE_META_INFORMATION_VERSION)
        );
        assert!(
            finding.message.starts_with(&format!(
                "File Meta Information Version (0002,0001) is {shown}, "
            )),
            "{}",
            finding.message
        );
        assert!(
            finding
                .to_string()
                .starts_with("V0005 error meta (0002,0001): "),
            "{finding}"
        );
    }
}

#[test]
fn a_file_meta_version_not_of_two_bytes_is_reported() {
    // Covers: REQ-VAL-0005
    for (version, shown) in [
        (&[1u8][..], "01 (1 byte): it is not two bytes"),
        (
            &[0, 1, 0, 0][..],
            "00\\01\\00\\00 (4 bytes): it is not two bytes",
        ),
        (&[][..], "empty: it is not two bytes"),
    ] {
        let found = version_findings(version);
        assert_eq!(found.len(), 1, "{version:?}: {found:#?}");
        assert!(
            found[0].message.starts_with(&format!(
                "File Meta Information Version (0002,0001) is {shown}, "
            )),
            "{}",
            found[0].message
        );
    }
}

#[test]
fn a_file_meta_version_with_bit_0_of_its_second_byte_passes() {
    // Covers: REQ-VAL-0005
    // "All other bits shall not be checked" (PS3.10 Table 7.1-1).
    for version in [[0u8, 1], [0, 0x25], [0xFF, 0xFF], [1, 1]] {
        assert_eq!(version_findings(&version), [], "{version:?}");
    }
}

#[test]
fn an_absent_file_meta_version_is_not_this_rule() {
    // Covers: REQ-VAL-0005
    let mut file = file(vec![]);
    file.meta = meta_without_version(Dataset::new(), vec![]);
    assert!(
        file.meta
            .elements()
            .get(tags::FILE_META_INFORMATION_VERSION)
            .is_none()
    );
    let report = validate_file(&file);
    assert!(
        report
            .findings
            .iter()
            .all(|finding| finding.rule != Rule::FileMetaVersion),
        "{report:#?}"
    );
}

#[test]
fn the_file_meta_findings_come_first_in_their_order() {
    // Covers: REQ-VAL-0002, REQ-VAL-0007
    let mut file = file(vec![
        element(tags::FILE_META_INFORMATION_VERSION, Vr::Ob, &[1, 0]),
        element(tags::SOURCE_APPLICATION_ENTITY_TITLE, Vr::Ae, b"  "),
    ]);
    file.dataset
        .set_str(tags::SOP_CLASS_UID, uids::MR_IMAGE_STORAGE)
        .expect("a UID");
    let report = validate_file(&file);
    let first: Vec<(Rule, Part)> = report
        .findings
        .iter()
        .take(4)
        .map(|finding| (finding.rule, finding.part))
        .collect();
    assert_eq!(
        first[..3],
        [
            (Rule::SopClassMismatch, Part::FileMeta),
            (Rule::FileMetaVersion, Part::FileMeta),
            (Rule::MalformedValue, Part::FileMeta),
        ],
        "{report:#?}"
    );
    assert!(
        report.findings[3..]
            .iter()
            .all(|finding| finding.part == Part::Dataset),
        "{report:#?}"
    );
    let mismatch = &report.findings[0];
    assert_eq!(
        mismatch.path,
        TagPath::element(tags::MEDIA_STORAGE_SOP_CLASS_UID)
    );
    assert!(mismatch.element_in(&file).is_some());
    assert!(
        mismatch
            .to_string()
            .starts_with("V0004 error meta (0002,0002): ")
    );
}

#[test]
fn an_unknown_sop_class_is_in_the_part_that_named_it() {
    // Covers: REQ-VAL-0002, REQ-VAL-0007
    let private = "1.2.826.0.1.3680043.9.9999.77";
    // From the File Meta Information, the data set having no (0008,0016).
    let file = DicomFile::new(
        meta(vec![element(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::Ui,
            format!("{private}\0").as_bytes(),
        )]),
        Dataset::new(),
    );
    let report = validate_file(&file);
    let unknown = report
        .findings
        .iter()
        .find(|finding| finding.rule == Rule::UnknownSopClass)
        .expect("reported");
    assert_eq!(unknown.part, Part::FileMeta);
    assert!(unknown.element_in(&file).is_some());

    // From the data set.
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_CLASS_UID, private)
        .expect("a UID");
    let report = validate(&dataset);
    assert_eq!(report.findings[0].rule, Rule::UnknownSopClass);
    assert_eq!(report.findings[0].part, Part::Dataset);
}

#[test]
fn a_data_set_alone_has_findings_in_the_data_set_only() {
    // Covers: REQ-VAL-0007
    let mut dataset = Dataset::new();
    dataset.insert(element(tags::STUDY_DATE, Vr::Da, b"1999-99-99"));
    let report = validate(&dataset);
    assert!(!report.findings.is_empty());
    assert!(
        report
            .findings
            .iter()
            .all(|finding| finding.part == Part::Dataset),
        "{report:#?}"
    );
    assert!(report.to_json().contains(r#""part":"dataset""#));
}

#[test]
fn the_json_form_names_the_part_of_every_finding() {
    // Covers: REQ-VAL-0007
    let report = validate_file(&file(vec![element(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        &[1, 0],
    )]));
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).expect("valid JSON");
    let findings = json["findings"].as_array().expect("findings");
    assert_eq!(findings.len(), report.findings.len());
    for (finding, written) in report.findings.iter().zip(findings) {
        assert_eq!(written["part"], finding.part.as_str(), "{written}");
    }
    assert_eq!(findings[0]["rule"], "V0005");
    assert_eq!(findings[0]["part"], "meta");
    assert_eq!(findings[0]["path"], "(0002,0001)");
    assert!(
        findings[1..]
            .iter()
            .all(|finding| finding["part"] == "dataset"),
        "{json}"
    );
}

#[test]
fn file_meta_findings_count_against_the_bound() {
    // Covers: REQ-VAL-0007
    let file = file(vec![
        element(tags::FILE_META_INFORMATION_VERSION, Vr::Ob, &[1, 0]),
        element(tags::SOURCE_APPLICATION_ENTITY_TITLE, Vr::Ae, b"  "),
    ]);
    let report = validate_file_with(&file, &ValidateOptions::new().with_max_findings(1));
    let rules: Vec<Rule> = report.findings.iter().map(|finding| finding.rule).collect();
    assert_eq!(rules, [Rule::FileMetaVersion, Rule::Truncated]);
    assert_eq!(report.findings[1].part, Part::Dataset);
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 8))]

    /// Of a two-byte File Meta Information Version, bit 0 of the second byte alone decides:
    /// "All other bits shall not be checked" (PS3.10 Table 7.1-1).
    #[test]
    fn only_bit_0_of_the_second_byte_decides(first in any::<u8>(), second in any::<u8>()) {
        // Covers: REQ-VAL-0005
        let found = version_findings(&[first, second]);
        prop_assert_eq!(found.is_empty(), second & 1 == 1, "{:?}", found);
    }

    /// A File Meta Information Version of any length but two is reported.
    #[test]
    fn any_other_length_is_reported(version in prop::collection::vec(any::<u8>(), 0..8)) {
        // Covers: REQ-VAL-0005
        prop_assume!(version.len() != 2);
        let found = version_findings(&version);
        prop_assert_eq!(found.len(), 1);
        prop_assert_eq!(found[0].part, Part::FileMeta);
    }
}
