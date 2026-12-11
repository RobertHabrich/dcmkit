//! Data elements of group 0002 in the data set (`V0109`, REQ-VAL-0003): "Data Elements with a
//! group of 0002 shall not be used in Data Sets other than within the File Meta Information"
//! (PS3.10 §7.1), nor "within Sequence Items" (PS3.5 §7.5.1).

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{tags, uids};
use dcmkit_encoding::{EncodeOptions, TransferSyntax};
use dcmkit_object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit_parser::{ReadOptions, encode_dataset, read_file_with};
use dcmkit_validate::{
    Finding, Part, PathStep, Report, Rule, Severity, TagPath, ValidateOptions, validate,
    validate_against, validate_file, validate_with,
};
use proptest::prelude::*;

/// A SOP Instance UID of no meaning.
const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.1";

/// The clause of a group-0002 element at the top level of the data set.
const TOP_LEVEL: &str = "PS3.10 §7.1";

/// The clause of a group-0002 element in a sequence item.
const IN_ITEM: &str = "PS3.5 §7.5.1";

/// A UID value, padded to even length with a NUL (PS3.5 §6.2).
fn uid(text: &str) -> Vec<u8> {
    let mut value = text.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    value
}

/// The element `tag` of VR `vr` with the value field `value`.
fn element(tag: Tag, vr: Vr, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.to_vec())
}

/// A data set of a CT image's SOP Class and Instance, with `extra`.
fn ct(extra: Vec<DataElement<'static>>) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_str(tags::SOP_INSTANCE_UID, INSTANCE)
        .expect("a UID");
    for extra in extra {
        dataset.insert(extra);
    }
    dataset
}

/// The `V0109` findings of `report`.
fn in_dataset(report: &Report) -> Vec<&Finding> {
    report
        .findings
        .iter()
        .filter(|finding| finding.rule == Rule::FileMetaElementInDataset)
        .collect()
}

/// A Transfer Syntax UID (0002,0010) naming Explicit VR Little Endian.
fn transfer_syntax() -> DataElement<'static> {
    element(
        tags::TRANSFER_SYNTAX_UID,
        Vr::Ui,
        &uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
    )
}

#[test]
fn a_group_0002_element_at_the_top_level_is_an_error() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    let dataset = ct(vec![element(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        Vr::Ui,
        &uid(INSTANCE),
    )]);
    let report = validate(&dataset);
    let found = in_dataset(&report);
    assert_eq!(found.len(), 1, "{report:#?}");
    let finding = found[0];
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.part, Part::Dataset);
    assert_eq!(
        finding.path,
        TagPath::element(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
    );
    assert_eq!(finding.clause, TOP_LEVEL);
    assert_eq!(finding.module, None);
    assert_eq!(
        finding.to_string(),
        "V0109 error (0002,0003): Media Storage SOP Instance UID (0002,0003), of group 0002, is \
         in the data set: PS3.10 §7.1 allows data elements of group 0002 only in the File Meta \
         Information"
    );
    assert_eq!(Rule::FileMetaElementInDataset.clause(), TOP_LEVEL);
    assert_eq!(Rule::from_number(109), Some(Rule::FileMetaElementInDataset));
}

#[test]
fn a_group_0002_element_is_no_standard_extended_attribute() {
    // Covers: REQ-VAL-0003
    // The CT Image IOD lists no group 0002: it was reported as V0106 before V0109 took it.
    let dataset = ct(vec![
        element(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui, &uid(INSTANCE)),
        element(tags::FILE_META_INFORMATION_GROUP_LENGTH, Vr::Ul, &[0; 4]),
    ]);
    let report = validate(&dataset);
    assert!(report.iod.is_some());
    assert!(
        report
            .findings
            .iter()
            .all(|finding| finding.rule != Rule::NotInIod || finding.path.steps()[0].tag.group != 2),
        "{report:#?}"
    );
    assert_eq!(in_dataset(&report).len(), 2, "{report:#?}");
}

#[test]
fn a_group_0002_element_in_a_sequence_item_is_an_error_of_ps3_5() {
    // Covers: REQ-VAL-0003
    let mut inner = Dataset::new();
    inner.insert(transfer_syntax());
    let mut item = Dataset::new();
    item.insert(DataElement::sequence(
        tags::REFERENCED_SERIES_SEQUENCE,
        vec![Dataset::new(), inner],
    ));
    item.insert(transfer_syntax());
    let dataset = ct(vec![DataElement::sequence(
        tags::REFERENCED_STUDY_SEQUENCE,
        vec![item],
    )]);
    let report = validate(&dataset);
    let found: Vec<(TagPath, &str)> = in_dataset(&report)
        .iter()
        .map(|finding| (finding.path.clone(), finding.clause))
        .collect();
    assert_eq!(
        found,
        [
            (
                TagPath::new(vec![
                    PathStep::item(tags::REFERENCED_STUDY_SEQUENCE, 0),
                    PathStep::element(tags::TRANSFER_SYNTAX_UID),
                ]),
                IN_ITEM
            ),
            (
                TagPath::new(vec![
                    PathStep::item(tags::REFERENCED_STUDY_SEQUENCE, 0),
                    PathStep::item(tags::REFERENCED_SERIES_SEQUENCE, 1),
                    PathStep::element(tags::TRANSFER_SYNTAX_UID),
                ]),
                IN_ITEM
            ),
        ],
        "{report:#?}"
    );
    assert!(in_dataset(&report)[0].message.contains("PS3.5 §7.5.1"));
    for finding in in_dataset(&report) {
        assert!(finding.path.get(&dataset).is_some(), "{finding}");
    }
}

#[test]
fn every_tag_of_group_0002_counts_the_group_length_and_unknown_ones_included() {
    // Covers: REQ-VAL-0003
    let unknown = Tag::new(0x0002, 0x00FE);
    assert!(dcmkit_dictionary::get(unknown).is_none());
    let dataset = ct(vec![
        element(tags::FILE_META_INFORMATION_GROUP_LENGTH, Vr::Ul, &[0; 4]),
        element(unknown, Vr::Ob, &[0, 0]),
        element(tags::RTV_META_INFORMATION_VERSION, Vr::Ob, &[0, 1]),
    ]);
    let paths: Vec<String> = in_dataset(&validate(&dataset))
        .iter()
        .map(|finding| finding.path.to_string())
        .collect();
    assert_eq!(paths, ["(0002,0000)", "(0002,0031)", "(0002,00FE)"]);
}

#[test]
fn every_entry_point_reports_it_with_an_iod_or_without() {
    // Covers: REQ-VAL-0003
    let extra = vec![transfer_syntax()];
    let mut no_sop_class = Dataset::new();
    no_sop_class.insert(transfer_syntax());
    let unknown = {
        let mut dataset = no_sop_class.clone();
        dataset
            .set_str(tags::SOP_CLASS_UID, "1.2.826.0.1.3680043.9.9999.3")
            .expect("a UID");
        dataset
    };
    let ct = ct(extra);
    let iod = validate(&ct).iod.expect("the CT Image IOD");
    let mut meta = Dataset::new();
    meta.insert(transfer_syntax());
    let file = DicomFile::new(FileMeta::new(meta), ct.clone());
    let reports = [
        validate(&ct),
        validate(&no_sop_class),
        validate(&unknown),
        validate_with(&ct, &ValidateOptions::new()),
        validate_against(&no_sop_class, iod),
        validate_file(&file),
    ];
    for report in &reports {
        let found = in_dataset(report);
        assert_eq!(found.len(), 1, "{report:#?}");
        assert_eq!(found[0].path, TagPath::element(tags::TRANSFER_SYNTAX_UID));
    }
    // The file's own (0002,0010) is in its File Meta Information, and is no V0109.
    let finding = in_dataset(&reports[5])[0];
    assert_eq!(finding.part, Part::Dataset);
    assert!(std::ptr::eq(
        finding.element_in(&file).expect("there"),
        file.dataset
            .get(tags::TRANSFER_SYNTAX_UID)
            .expect("in the data set")
    ));
}

#[test]
fn the_vr_vm_and_value_checks_still_run_on_it() {
    // Covers: REQ-VAL-0003, REQ-VAL-0004
    let dataset = ct(vec![element(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        Vr::Us,
        &[1, 0],
    )]);
    let rules: Vec<Rule> = validate(&dataset)
        .findings
        .iter()
        .filter(|finding| finding.path == TagPath::element(tags::MEDIA_STORAGE_SOP_INSTANCE_UID))
        .map(|finding| finding.rule)
        .collect();
    assert_eq!(
        rules,
        [Rule::FileMetaElementInDataset, Rule::VrMismatch],
        "{rules:?}"
    );
}

#[test]
fn the_findings_count_against_the_bound() {
    // Covers: REQ-VAL-0007
    let dataset = ct(vec![
        element(tags::FILE_META_INFORMATION_GROUP_LENGTH, Vr::Ul, &[0; 4]),
        transfer_syntax(),
    ]);
    // Without an IOD, V0109 is the first check of the data set, after the V0002.
    let mut unknown = dataset.clone();
    unknown
        .set_str(tags::SOP_CLASS_UID, "1.2.826.0.1.3680043.9.9999.3")
        .expect("a UID");
    let report = validate_with(&unknown, &ValidateOptions::new().with_max_findings(2));
    let rules: Vec<Rule> = report.findings.iter().map(|finding| finding.rule).collect();
    assert_eq!(
        rules,
        [
            Rule::UnknownSopClass,
            Rule::FileMetaElementInDataset,
            Rule::Truncated
        ]
    );
}

/// The bytes of a Part-10 file whose File Meta Information Group Length (0002,0000) ends the
/// group before a second Media Storage SOP Instance UID (0002,0003), which so starts the data
/// set, in Explicit VR Little Endian; the data set is `dataset` after it.
fn group_0002_after_the_meta(dataset: &Dataset<'_>) -> Vec<u8> {
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    let mut meta = Dataset::new();
    meta.insert(element(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        &[0, 1],
    ));
    meta.insert(element(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        Vr::Ui,
        &uid(uids::CT_IMAGE_STORAGE),
    ));
    meta.insert(element(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        Vr::Ui,
        &uid(INSTANCE),
    ));
    meta.insert(transfer_syntax());
    meta.insert(element(
        tags::IMPLEMENTATION_CLASS_UID,
        Vr::Ui,
        &uid("1.2.826.0.1.3680043.9.9999.2"),
    ));
    let mut group = Vec::new();
    encode_dataset(&meta, explicit, EncodeOptions::default(), &mut group).expect("encodes");
    let mut bytes = vec![0; 128];
    bytes.extend_from_slice(b"DICM");
    let mut length = Dataset::new();
    let group_length = u32::try_from(group.len()).expect("short");
    length.insert(element(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        &group_length.to_le_bytes(),
    ));
    encode_dataset(&length, explicit, EncodeOptions::default(), &mut bytes).expect("encodes");
    bytes.extend_from_slice(&group);
    let mut late = Dataset::new();
    late.insert(element(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        Vr::Ui,
        &uid(INSTANCE),
    ));
    encode_dataset(&late, explicit, EncodeOptions::default(), &mut bytes).expect("encodes");
    encode_dataset(dataset, explicit, EncodeOptions::default(), &mut bytes).expect("encodes");
    bytes
}

#[test]
fn a_group_0002_element_the_group_length_leaves_out_is_in_the_data_set() {
    // Covers: REQ-VAL-0003
    let bytes = group_0002_after_the_meta(&ct(vec![]));
    let file = read_file_with(&bytes, ReadOptions::new()).expect("reads");
    assert!(file.warnings.is_empty(), "{:?}", file.warnings);
    let report = validate_file(&file);
    let found = in_dataset(&report);
    assert_eq!(found.len(), 1, "{report:#?}");
    assert_eq!(found[0].part, Part::Dataset);
    assert_eq!(
        found[0].path,
        TagPath::element(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
    );
    assert!(found[0].element_in(&file).is_some());
    assert!(
        report
            .findings
            .iter()
            .all(|finding| finding.part == Part::Dataset),
        "the File Meta Information is whole: {report:#?}"
    );
}

/// The group-0002 tags the data dictionary names: a sample of what may stray into a data set.
fn group_0002_tags() -> Vec<Tag> {
    dcmkit_dictionary::entries()
        .iter()
        .filter(|entry| entry.tag.group == 0x0002 && !entry.is_repeating())
        .map(|entry| entry.tag)
        .collect()
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 8))]

    /// A group-0002 element anywhere in the data set is reported exactly once, at its path,
    /// with the clause of its level.
    #[test]
    fn each_occurrence_is_reported_once_at_its_path(
        tag in prop::sample::select(group_0002_tags()),
        depth in 0usize..4,
        index in 0usize..3,
    ) {
        // Covers: REQ-VAL-0003
        let mut nested = Dataset::new();
        nested.insert(element(tag, Vr::Un, &[]));
        let mut steps = vec![PathStep::element(tag)];
        for _ in 0..depth {
            let mut items = vec![Dataset::new(); index];
            items.push(nested);
            nested = Dataset::new();
            nested.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, items));
            steps.insert(0, PathStep::item(tags::CONTENT_SEQUENCE, index));
        }
        let mut dataset = ct(vec![]);
        for element in &nested {
            dataset.insert(element.clone());
        }
        let report = validate(&dataset);
        let found = in_dataset(&report);
        prop_assert_eq!(found.len(), 1, "{:#?}", report);
        prop_assert_eq!(&found[0].path, &TagPath::new(steps));
        let clause = if depth == 0 { TOP_LEVEL } else { IN_ITEM };
        prop_assert_eq!(found[0].clause, clause);
        prop_assert!(found[0].path.get(&dataset).is_some());
    }
}
