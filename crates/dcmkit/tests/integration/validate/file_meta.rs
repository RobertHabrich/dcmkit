//! Validating the File Meta Information of a file (PS3.10 §7.1): the formats of its values
//! (REQ-VAL-0005), its File Meta Information Version (0002,0001) (`V0005`), the presence of its
//! elements by their types in PS3.10 Table 7.1-1 and the Part-10 header (`V0006`, REQ-VAL-0003),
//! their VRs and VMs (REQ-VAL-0004), its encoding and Group Length (`V0007`, `V0008`,
//! REQ-VAL-0008), and the part of the file each finding is in (REQ-VAL-0007).

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ConformanceWarning, EncodeOptions, TransferSyntax, WarningKind};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Origin};
use dcmkit::parser::{
    ReadOptions, WriteOptions, encode_dataset, read_file, read_file_recovering_from,
    read_file_with, write_file,
};
use dcmkit::validate::{
    Finding, Part, Report, Rule, Severity, TagPath, ValidateOptions, validate, validate_file,
    validate_file_with,
};
use proptest::prelude::*;
use std::io::Cursor;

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
            file.dataset.get_path(&finding.path).is_none(),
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

/// The Type 1 elements of PS3.10 Table 7.1-1 that [`meta`] holds: all but the File Meta
/// Information Group Length (0002,0000), which the reader drops from an intact Explicit VR group
/// of a Part-10 file, as a file built in memory has none.
const TYPE_ONE: [Tag; 5] = [
    tags::FILE_META_INFORMATION_VERSION,
    tags::MEDIA_STORAGE_SOP_CLASS_UID,
    tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
    tags::TRANSFER_SYNTAX_UID,
    tags::IMPLEMENTATION_CLASS_UID,
];

/// The file [`file`] makes with `extra`, its File Meta Information without the elements `absent`.
fn file_without(absent: &[Tag], extra: Vec<DataElement<'static>>) -> DicomFile<'static> {
    let mut file = file(extra);
    let mut kept = Dataset::new();
    for element in file
        .meta
        .elements()
        .iter()
        .filter(|element| !absent.contains(&element.tag))
    {
        kept.insert(element.clone());
    }
    file.meta = FileMeta::new(kept);
    file
}

/// The findings of `report` in the File Meta Information of the presence rules.
fn presence_in_meta(report: &Report) -> Vec<&Finding> {
    in_meta(report)
        .into_iter()
        .filter(|finding| (101..200).contains(&finding.rule.number()))
        .collect()
}

#[test]
fn an_absent_type_1_element_of_the_file_meta_is_reported() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    for tag in TYPE_ONE {
        let file = file_without(&[tag], vec![]);
        let report = validate_file(&file);
        let found = presence_in_meta(&report);
        assert_eq!(found.len(), 1, "{tag}: {report:#?}");
        let finding = found[0];
        assert_eq!(finding.rule, Rule::TypeOneAbsent);
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(finding.path, TagPath::element(tag));
        assert_eq!(finding.clause, "PS3.10 §7.1");
        assert_eq!(finding.module, None);
        assert!(finding.element_in(&file).is_none());
        assert!(
            finding
                .message
                .ends_with(", Type 1 in PS3.10 Table 7.1-1, is absent"),
            "{}",
            finding.message
        );
        assert!(
            finding.to_string().starts_with("V0101 error meta (0002,"),
            "{finding}"
        );
    }
}

#[test]
fn a_type_1_element_of_the_file_meta_without_a_value_is_reported() {
    // Covers: REQ-VAL-0003
    for (tag, vr, value) in [
        (tags::FILE_META_INFORMATION_VERSION, Vr::Ob, &b""[..]),
        (tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b""),
        (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui, b"\0\0"),
        (tags::TRANSFER_SYNTAX_UID, Vr::Ui, b"  "),
        (tags::IMPLEMENTATION_CLASS_UID, Vr::Ui, b""),
    ] {
        let report = validate_file(&file(vec![element(tag, vr, value)]));
        let found = presence_in_meta(&report);
        assert_eq!(found.len(), 1, "{tag}: {report:#?}");
        assert_eq!(found[0].rule, Rule::TypeOneEmpty);
        assert_eq!(found[0].path, TagPath::element(tag));
        assert_eq!(found[0].clause, "PS3.10 §7.1");
    }
}

#[test]
fn the_group_length_is_absent_only_where_the_read_says_so() {
    // Covers: REQ-VAL-0003
    // The reader drops the (0002,0000) of an intact Explicit VR group of a Part-10 file, and a
    // file built in memory has none.
    let report = validate_file(&file(vec![]));
    assert_eq!(meta_rules(&report), Vec::<String>::new(), "{report:#?}");

    let mut missing = file(vec![]);
    missing.warnings = vec![ConformanceWarning::new(
        132,
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        WarningKind::MissingFileMetaGroupLength,
    )];
    let report = validate_file(&missing);
    assert_eq!(meta_rules(&report), ["V0101 (0002,0000)"], "{report:#?}");
    assert_eq!(in_meta(&report)[0].clause, "PS3.10 §7.1");

    // One the reader kept, of a damaged group, is checked as any element.
    let empty = file(vec![element(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        b"",
    )]);
    let report = validate_file(&empty);
    assert_eq!(meta_rules(&report), ["V0102 (0002,0000)"], "{report:#?}");
    let wrong = file(vec![element(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        &[0; 8],
    )]);
    let report = validate_file(&wrong);
    assert_eq!(meta_rules(&report), ["V0202 (0002,0000)"], "{report:#?}");
}

#[test]
fn private_information_is_required_with_its_creator_and_only_then() {
    // Covers: REQ-VAL-0003
    let creator = element(
        tags::PRIVATE_INFORMATION_CREATOR_UID,
        Vr::Ui,
        b"1.2.826.0.1.3680043.9.9999.3\0",
    );
    let information = element(tags::PRIVATE_INFORMATION, Vr::Ob, &[1, 2]);

    let report = validate_file(&file(vec![creator.clone(), information.clone()]));
    assert_eq!(meta_rules(&report), Vec::<String>::new(), "{report:#?}");

    let report = validate_file(&file(vec![creator.clone()]));
    assert_eq!(meta_rules(&report), ["V0101 (0002,0102)"], "{report:#?}");
    assert!(
        in_meta(&report)[0].message.contains("Type 1C"),
        "{}",
        in_meta(&report)[0].message
    );

    let empty = element(tags::PRIVATE_INFORMATION, Vr::Ob, b"");
    let report = validate_file(&file(vec![creator, empty]));
    assert_eq!(meta_rules(&report), ["V0102 (0002,0102)"], "{report:#?}");

    let report = validate_file(&file(vec![information]));
    assert_eq!(meta_rules(&report), ["V0108 (0002,0102)"], "{report:#?}");
    let finding = in_meta(&report)[0];
    assert_eq!(finding.clause, "PS3.10 §7.1");
    assert_eq!(finding.severity, Severity::Error);

    // Present and empty without its creator: forbidden, which says it all, as a Type 1C
    // attribute of the data set (PS3.5 §7.4.2).
    let empty = element(tags::PRIVATE_INFORMATION, Vr::Ob, b"");
    let report = validate_file(&file(vec![empty]));
    assert_eq!(meta_rules(&report), ["V0108 (0002,0102)"], "{report:#?}");
}

#[test]
fn type_3_elements_of_the_file_meta_may_be_absent_or_empty() {
    // Covers: REQ-VAL-0003
    let report = validate_file(&file(vec![
        element(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b""),
        element(tags::SOURCE_APPLICATION_ENTITY_TITLE, Vr::Ae, b""),
        element(tags::PRIVATE_INFORMATION_CREATOR_UID, Vr::Ui, b""),
        element(tags::PRIVATE_INFORMATION, Vr::Ob, &[0, 0]),
    ]));
    assert_eq!(meta_rules(&report), Vec::<String>::new(), "{report:#?}");
}

#[test]
fn file_meta_vrs_and_vms_are_checked_against_the_dictionary() {
    // Covers: REQ-VAL-0004, REQ-VAL-0007
    let file = file(vec![
        // UN "shall not be used in the File Meta Information" (PS3.10 §7.1).
        element(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Un,
            format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN).as_bytes(),
        ),
        // Two values, where PS3.6 gives VM 1.
        element(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3\\1.2.4",
        ),
        // OW, where PS3.6 gives OB.
        element(tags::FILE_META_INFORMATION_VERSION, Vr::Ow, &[0, 1]),
        // A tag (0002,xxxx) not defined "shall be ignored", UN or not.
        element(Tag::new(0x0002, 0x0004), Vr::Un, b"ABCD"),
    ]);
    let report = validate_file(&file);
    assert_eq!(
        meta_rules(&report),
        [
            "V0201 (0002,0001)",
            "V0202 (0002,0003)",
            "V0201 (0002,0010)",
        ],
        "{report:#?}"
    );
    for finding in in_meta(&report) {
        assert_eq!(finding.severity, Severity::Error);
        assert!(finding.element_in(&file).is_some(), "{finding}");
        assert_eq!(finding.clause, finding.rule.clause());
    }
    let un = in_meta(&report)[2];
    assert_eq!(
        un.to_string(),
        "V0201 error meta (0002,0010): Transfer Syntax UID (0002,0010) is encoded with VR UN; \
         the dictionary gives UI"
    );
}

/// A file read as a bare data set: `meta_group` whether it began with a group 0002, which
/// declared its transfer syntax if `declared`; `meta` its File Meta Information as the reader
/// gives it.
fn raw(meta: FileMeta<'static>, meta_group: bool, declared: bool) -> DicomFile<'static> {
    let mut file = file(vec![]);
    file.meta = meta;
    file.origin = Origin::Raw {
        inferred: TransferSyntax::ImplicitVrLittleEndian,
        meta_group,
        transfer_syntax_declared: declared,
    };
    file
}

#[test]
fn a_bare_data_set_has_no_part_10_header() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    // The reader added the Transfer Syntax UID: there is no File Meta Information to check.
    let mut added = Dataset::new();
    added.insert(element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, b"1.2.03\0"));
    let file = raw(FileMeta::new(added), false, false);
    let report = validate_file(&file);
    assert_eq!(meta_rules(&report), ["V0006 "], "{report:#?}");
    let finding = in_meta(&report)[0];
    assert_eq!(finding.rule, Rule::NoPart10Header);
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.10 §7.1");
    assert!(finding.path.is_empty());
    assert!(finding.element_in(&file).is_none());
    assert_eq!(
        finding.to_string(),
        "V0006 error meta: the file has no File Preamble, DICM Prefix and File Meta \
         Information, which PS3.10 §7.1 requires of every DICOM file: it is a bare data set"
    );
    // The data set is validated as ever.
    assert!(
        report
            .findings
            .iter()
            .any(|finding| finding.part == Part::Dataset),
        "{report:#?}"
    );
}

#[test]
fn a_group_0002_without_preamble_is_checked_as_a_file_meta() {
    // Covers: REQ-VAL-0003
    // It declared its transfer syntax: checked as any element.
    let declared = raw(
        meta(vec![element(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            b"1.2.03\0",
        )]),
        true,
        true,
    );
    let report = validate_file(&declared);
    // The reader keeps such a group whole: without (0002,0000) there, the input has none.
    assert_eq!(
        meta_rules(&report),
        ["V0006 ", "V0101 (0002,0000)", "V0303 (0002,0010)"],
        "{report:#?}"
    );
    assert!(
        in_meta(&report)[0]
            .message
            .contains("begins with the File Meta Information"),
        "{}",
        in_meta(&report)[0].message
    );
    // The reader added it: absent, and its value not checked.
    let added = raw(
        meta(vec![element(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Un,
            b"1.2.03\0",
        )]),
        true,
        false,
    );
    let report = validate_file(&added);
    assert_eq!(
        meta_rules(&report),
        ["V0006 ", "V0101 (0002,0000)", "V0101 (0002,0010)"],
        "{report:#?}"
    );
    // The finding names the element the reader added, which is all there is at its path.
    let transfer_syntax = in_meta(&report)[2];
    assert_eq!(
        transfer_syntax.element_in(&added).map(|element| element.vr),
        Some(Vr::Un)
    );
}

#[test]
fn a_bare_data_set_read_from_bytes_has_no_part_10_header() {
    // Covers: REQ-VAL-0003
    let file = file(vec![]);
    let mut bytes = Vec::new();
    encode_dataset(
        &file.dataset,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::default(),
        &mut bytes,
    )
    .expect("encodes");
    let read = read_file_with(&bytes, ReadOptions::new().with_allow_raw(true)).expect("reads");
    assert!(
        matches!(read.origin, Origin::Raw { .. }),
        "{:?}",
        read.origin
    );
    let report = validate_file(&read);
    assert_eq!(meta_rules(&report), ["V0006 "], "{report:#?}");

    // The same data set written as a Part-10 file has a File Meta Information to no finding.
    let written = write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::default(),
    )
    .expect("writes")
    .bytes;
    let read = read_file(&written).expect("reads");
    assert_eq!(meta_rules(&validate_file(&read)), Vec::<String>::new());
}

/// The bytes of a Part-10 file of `dataset`, in Explicit VR Little Endian, whose File Meta
/// Information is in Implicit VR Little Endian, against PS3.10 §7.1, with its Group Length
/// (0002,0000) if `group_length`.
fn implicit_meta_file(dataset: &Dataset<'_>, group_length: bool) -> Vec<u8> {
    let mut group = Vec::new();
    let mut push = |tag: Tag, value: &[u8]| {
        group.extend_from_slice(&tag.group.to_le_bytes());
        group.extend_from_slice(&tag.element.to_le_bytes());
        let length = u32::try_from(value.len()).expect("short");
        group.extend_from_slice(&length.to_le_bytes());
        group.extend_from_slice(value);
    };
    let uid = |text: &str| {
        let mut value = text.as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(0);
        }
        value
    };
    push(tags::FILE_META_INFORMATION_VERSION, &[0, 1]);
    push(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        &uid(uids::CT_IMAGE_STORAGE),
    );
    push(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, &uid(INSTANCE));
    push(
        tags::TRANSFER_SYNTAX_UID,
        &uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
    );
    push(
        tags::IMPLEMENTATION_CLASS_UID,
        &uid("1.2.826.0.1.3680043.9.9999.2"),
    );
    let mut bytes = vec![0; 128];
    bytes.extend_from_slice(b"DICM");
    if group_length {
        let gl = tags::FILE_META_INFORMATION_GROUP_LENGTH;
        bytes.extend_from_slice(&gl.group.to_le_bytes());
        bytes.extend_from_slice(&gl.element.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        let length = u32::try_from(group.len()).expect("short");
        bytes.extend_from_slice(&length.to_le_bytes());
    }
    bytes.extend_from_slice(&group);
    encode_dataset(
        dataset,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::default(),
        &mut bytes,
    )
    .expect("encodes");
    bytes
}

#[test]
fn the_group_length_of_an_implicit_vr_file_meta_is_kept_as_read() {
    // Covers: REQ-VAL-0003
    // The reader reads an Implicit VR group whole, with a warning: its (0002,0000) is in the File
    // Meta Information if the input has one, and absent from it if not. The encoding is a V0007
    // either way.
    let dataset = file(vec![]).dataset;
    for (group_length, expected) in [
        (false, vec!["V0007 ", "V0101 (0002,0000)"]),
        (true, vec!["V0007 "]),
    ] {
        let bytes = implicit_meta_file(&dataset, group_length);
        let read =
            read_file_recovering_from(&mut Cursor::new(bytes), ReadOptions::new()).expect("reads");
        assert!(
            read.file
                .warnings
                .iter()
                .any(|warning| warning.kind == WarningKind::FileMetaNotExplicitVrLittleEndian),
            "{:?}",
            read.file.warnings
        );
        assert_eq!(
            read.file
                .meta
                .elements()
                .get(tags::FILE_META_INFORMATION_GROUP_LENGTH)
                .is_some(),
            group_length
        );
        let report = validate_file(&read.file);
        assert_eq!(meta_rules(&report), expected, "{report:#?}");
    }
}

#[test]
fn a_file_meta_read_in_implicit_vr_is_reported() {
    // Covers: REQ-VAL-0008, REQ-VAL-0007
    let bytes = implicit_meta_file(&file(vec![]).dataset, true);
    let read = read_file(&bytes).expect("reads");
    let report = validate_file(&read);
    // Not a V0008 as well: the reader does not compare the Group Length of an Implicit VR group
    // with the group.
    assert_eq!(meta_rules(&report), ["V0007 "], "{report:#?}");
    let finding = in_meta(&report)[0];
    assert_eq!(finding.rule, Rule::FileMetaNotExplicitVrLittleEndian);
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.10 §7.1");
    assert!(finding.path.is_empty());
    assert!(finding.element_in(&read).is_none());
    assert_eq!(
        finding.to_string(),
        format!(
            "V0007 error meta: the File Meta Information, from byte offset 132, is encoded in \
             Implicit VR Little Endian: its first element does not read as Explicit VR, where \
             PS3.10 §7.1 has the File Meta Information in Explicit VR Little Endian ({}) \
             whatever the transfer syntax of the data set",
            uids::EXPLICIT_VR_LITTLE_ENDIAN
        )
    );
}

#[test]
fn a_bare_data_set_led_by_an_implicit_vr_file_meta_is_reported() {
    // Covers: REQ-VAL-0008
    let bytes = implicit_meta_file(&file(vec![]).dataset, true);
    let bare = bytes.get(132..).expect("a Part-10 file");
    let read = read_file_with(bare, ReadOptions::new().with_allow_raw(true)).expect("reads");
    assert!(
        matches!(
            read.origin,
            Origin::Raw {
                meta_group: true,
                ..
            }
        ),
        "{:?}",
        read.origin
    );
    let report = validate_file(&read);
    assert_eq!(meta_rules(&report), ["V0006 ", "V0007 "], "{report:#?}");
    assert!(
        in_meta(&report)[1].message.contains("from byte offset 0,"),
        "{}",
        in_meta(&report)[1].message
    );
}

/// The bytes of a Part-10 file of [`file`], its File Meta Information in Explicit VR Little
/// Endian, its Group Length (0002,0000) `delta` off the byte count of the group after it; and
/// that byte count.
fn group_length_off_by(delta: i64) -> (Vec<u8>, u32) {
    let mut bytes = write_file(
        &file(vec![]),
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::default(),
    )
    .expect("writes")
    .bytes;
    // Preamble, "DICM", then (0002,0000) UL 4: tag, VR and length, 8 bytes, before its value.
    let value = bytes.get_mut(140..144).expect("a Group Length");
    let actual = u32::from_le_bytes(value.try_into().expect("four bytes"));
    let declared = u32::try_from(i64::from(actual) + delta).expect("a UL");
    value.copy_from_slice(&declared.to_le_bytes());
    (bytes, actual)
}

#[test]
fn a_group_length_the_group_does_not_end_at_is_reported() {
    // Covers: REQ-VAL-0008, REQ-VAL-0007
    for delta in [-4, 2, 6] {
        let (bytes, actual) = group_length_off_by(delta);
        let read = read_file(&bytes).expect("reads");
        let declared = u32::try_from(i64::from(actual) + delta).expect("a UL");
        assert!(
            read.warnings.iter().any(|warning| warning.kind
                == WarningKind::FileMetaGroupLengthMismatch {
                    declared,
                    actual: u64::from(actual),
                }),
            "{delta}: {:?}",
            read.warnings
        );
        let report = validate_file(&read);
        assert_eq!(
            meta_rules(&report),
            ["V0008 (0002,0000)"],
            "{delta}: {report:#?}"
        );
        let finding = in_meta(&report)[0];
        assert_eq!(finding.rule, Rule::FileMetaGroupLengthMismatch);
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(finding.clause, "PS3.10 §7.1");
        assert_eq!(
            finding.element_in(&read).map(|element| element.tag),
            Some(tags::FILE_META_INFORMATION_GROUP_LENGTH)
        );
        assert_eq!(
            finding.to_string(),
            format!(
                "V0008 error meta (0002,0000): File Meta Information Group Length (0002,0000) \
                 is {declared}, where the group after it, read up to the first element of \
                 another group, has {actual} bytes: PS3.10 Table 7.1-1 gives it as the number \
                 of bytes after its value up to the end of the group"
            )
        );
    }
    // The group as long as it says: no finding, and the reader keeps no Group Length.
    let (bytes, _) = group_length_off_by(0);
    let read = read_file(&bytes).expect("reads");
    assert_eq!(meta_rules(&validate_file(&read)), Vec::<String>::new());
}

#[test]
fn a_longer_group_length_is_judged_by_its_first_four_bytes() {
    // Covers: REQ-VAL-0008
    // A (0002,0000) of eight bytes, two values: the reader takes the Group Length from the first
    // four, which here say 4 bytes fewer than the group has.
    let (mut bytes, actual) = group_length_off_by(0);
    let length = bytes.get_mut(138..140).expect("a length field");
    length.copy_from_slice(&8_u16.to_le_bytes());
    let declared = actual - 4;
    bytes.splice(140..144, [declared.to_le_bytes(), [0; 4]].concat());
    let read = read_file(&bytes).expect("reads");
    assert!(
        read.warnings.iter().any(|warning| warning.kind
            == WarningKind::FileMetaGroupLengthMismatch {
                declared,
                actual: u64::from(actual),
            }),
        "{:?}",
        read.warnings
    );
    let report = validate_file(&read);
    assert_eq!(
        meta_rules(&report),
        ["V0008 (0002,0000)", "V0202 (0002,0000)"],
        "{report:#?}"
    );
}

#[test]
fn a_group_length_changed_after_the_read_is_not_reported() {
    // Covers: REQ-VAL-0008
    let (bytes, actual) = group_length_off_by(-4);
    let read = read_file(&bytes).expect("reads");
    let group_length = tags::FILE_META_INFORMATION_GROUP_LENGTH;

    // Set to what the group has: the warning is stale.
    let mut fixed = read.clone();
    let mut elements = fixed.meta.elements().clone();
    elements.insert(element(group_length, Vr::Ul, &actual.to_le_bytes()));
    fixed.meta = FileMeta::new(elements);
    assert_eq!(meta_rules(&validate_file(&fixed)), Vec::<String>::new());

    // Removed: absent from the group the reader kept whole, which is a V0101, not a V0008.
    let mut removed = read.clone();
    let mut elements = Dataset::new();
    for element in removed.meta.elements() {
        if element.tag != group_length {
            elements.insert(element.clone());
        }
    }
    removed.meta = FileMeta::new(elements);
    assert_eq!(meta_rules(&validate_file(&removed)), ["V0101 (0002,0000)"]);
}

#[test]
fn a_file_meta_built_in_memory_has_no_encoding_finding() {
    // Covers: REQ-VAL-0008
    // A Group Length set by hand, wrong or not, is not judged: the writer computes its own, and
    // writes the group in Explicit VR Little Endian.
    for value in [0_u32, 4, 1000] {
        let file = file(vec![element(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            Vr::Ul,
            &value.to_le_bytes(),
        )]);
        assert!(file.warnings.is_empty());
        let report = validate_file(&file);
        assert_eq!(meta_rules(&report), Vec::<String>::new(), "{report:#?}");
    }
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 8))]

    /// Whatever Type 1 elements of the File Meta Information are absent, exactly those are
    /// reported, in the order of their tags.
    #[test]
    fn exactly_the_absent_type_1_elements_are_reported(
        absent in prop::sample::subsequence(TYPE_ONE.to_vec(), 0..=TYPE_ONE.len())
    ) {
        // Covers: REQ-VAL-0003
        let report = validate_file(&file_without(&absent, vec![]));
        let found: Vec<(Rule, TagPath)> = presence_in_meta(&report)
            .iter()
            .map(|finding| (finding.rule, finding.path.clone()))
            .collect();
        let expected: Vec<(Rule, TagPath)> = absent
            .iter()
            .map(|&tag| (Rule::TypeOneAbsent, TagPath::element(tag)))
            .collect();
        prop_assert_eq!(found, expected);
    }
}

#[test]
fn a_retired_sop_class_is_in_the_part_that_named_it() {
    // Covers: REQ-VAL-0002
    let retired = uids::NUCLEAR_MEDICINE_IMAGE_STORAGE_RETIRED;
    // From the File Meta Information, the data set having no (0008,0016).
    let file = DicomFile::new(
        meta(vec![element(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::Ui,
            retired.as_bytes(),
        )]),
        Dataset::new(),
    );
    let report = validate_file(&file);
    assert_eq!(report.iod, None);
    let finding = report
        .findings
        .iter()
        .find(|finding| finding.rule == Rule::RetiredSopClass)
        .expect("reported");
    assert_eq!(finding.part, Part::FileMeta);
    assert_eq!(
        finding.path,
        TagPath::element(tags::MEDIA_STORAGE_SOP_CLASS_UID)
    );
    assert!(finding.element_in(&file).is_some());
    assert!(
        finding.message.contains(&format!(
            "Media Storage SOP Class UID (0002,0002) {retired} of the File Meta Information is \
             the retired SOP Class Nuclear Medicine Image Storage (Retired), replaced by Nuclear \
             Medicine Image Storage {}",
            uids::NUCLEAR_MEDICINE_IMAGE_STORAGE
        )),
        "{}",
        finding.message
    );
    assert!(
        !report
            .findings
            .iter()
            .any(|finding| finding.rule == Rule::UnknownSopClass)
    );

    // From the data set.
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_CLASS_UID, retired)
        .expect("a UID");
    let report = validate(&dataset);
    assert_eq!(report.findings[0].rule, Rule::RetiredSopClass);
    assert_eq!(report.findings[0].part, Part::Dataset);
}
