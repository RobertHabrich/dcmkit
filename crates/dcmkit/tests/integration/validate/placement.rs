//! Data elements of group 0002 at the top level of the data set (`V0109`, REQ-VAL-0003): "Data
//! Elements with a group of 0002 shall not be used in Data Sets other than within the File Meta
//! Information" (PS3.10 §7.1); and of groups 0000, 0002 and 0006 in sequence items (`V0110`):
//! they "shall not be present within Sequence Items" (PS3.5 §7.5.1); and of groups 0001, 0003,
//! 0005, 0007 and FFFF anywhere (`V0111`): not private groups (PS3.5 §7.1), their elements "shall
//! not be used" (PS3.5 §7.8.1).

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, TransferSyntax};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{ReadOptions, encode_dataset, read_file_with};
use dcmkit::validate::{
    Finding, Part, PathStep, Report, Rule, Severity, TagPath, ValidateOptions, validate,
    validate_against, validate_file, validate_with,
};
use proptest::prelude::*;

/// A SOP Instance UID of no meaning.
const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.1";

/// The clause of a group-0002 element at the top level of the data set.
const TOP_LEVEL: &str = "PS3.10 §7.1";

/// The clause of an element of group 0000, 0002 or 0006 in a sequence item.
const IN_ITEM: &str = "PS3.5 §7.5.1";

/// The Group Length of group 0006 (PS3.5 §7.2).
const RTP_GROUP_LENGTH: Tag = Tag::new(0x0006, 0x0000);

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

/// The `V0110` findings of `report`.
fn in_items(report: &Report) -> Vec<&Finding> {
    report
        .findings
        .iter()
        .filter(|finding| finding.rule == Rule::ForbiddenGroupInItem)
        .collect()
}

/// The `V0111` findings of `report`.
fn illegal(report: &Report) -> Vec<&Finding> {
    report
        .findings
        .iter()
        .filter(|finding| finding.rule == Rule::IllegalGroup)
        .collect()
}

/// The clause of an element of an illegal group.
const ILLEGAL: &str = "PS3.5 §7.1, §7.8.1";

/// The groups that are odd but not private (PS3.5 §7.1, §7.8.1).
const ILLEGAL_GROUPS: [u16; 5] = [0x0001, 0x0003, 0x0005, 0x0007, 0xFFFF];

/// A Referenced Study Sequence (0008,1110) of one item, which holds `elements`.
fn in_an_item(elements: Vec<DataElement<'static>>) -> DataElement<'static> {
    let mut item = Dataset::new();
    for element in elements {
        item.insert(element);
    }
    DataElement::sequence(tags::REFERENCED_STUDY_SEQUENCE, vec![item])
}

/// The path of the element `tag` in the item of [`in_an_item`].
fn in_the_item(tag: Tag) -> TagPath {
    TagPath::new(vec![
        PathStep::item(tags::REFERENCED_STUDY_SEQUENCE, 0),
        PathStep::element(tag),
    ])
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
fn a_group_0002_element_in_a_sequence_item_is_an_error_of_ps3_5_alone() {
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
    assert!(in_dataset(&report).is_empty(), "{report:#?}");
    let found: Vec<(TagPath, &str)> = in_items(&report)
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
    let finding = in_items(&report)[0];
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.part, Part::Dataset);
    assert_eq!(finding.module, None);
    assert_eq!(
        finding.to_string(),
        "V0110 error (0008,1110)[0].(0002,0010): Transfer Syntax UID (0002,0010), of group 0002, \
         is in a sequence item, where PS3.5 §7.5.1 forbids data elements of groups 0000, 0002 \
         and 0006"
    );
    assert_eq!(Rule::ForbiddenGroupInItem.clause(), IN_ITEM);
    assert_eq!(Rule::ForbiddenGroupInItem.severity(), Severity::Error);
    assert_eq!(Rule::from_number(110), Some(Rule::ForbiddenGroupInItem));
    for finding in in_items(&report) {
        assert!(dataset.get_path(&finding.path).is_some(), "{finding}");
    }
}

#[test]
fn groups_0000_and_0006_in_a_sequence_item_are_errors_their_group_lengths_included() {
    // Covers: REQ-VAL-0003
    let dataset = ct(vec![in_an_item(vec![
        element(tags::COMMAND_GROUP_LENGTH, Vr::Ul, &[0; 4]),
        element(tags::COMMAND_FIELD, Vr::Us, &[1, 0]),
        element(RTP_GROUP_LENGTH, Vr::Ul, &[0; 4]),
        DataElement::sequence(
            tags::CURRENT_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![Dataset::new()],
        ),
        element(tags::STUDY_INSTANCE_UID, Vr::Ui, &uid(INSTANCE)),
    ])]);
    let report = validate(&dataset);
    let found: Vec<TagPath> = in_items(&report)
        .iter()
        .map(|finding| finding.path.clone())
        .collect();
    assert_eq!(
        found,
        [
            in_the_item(tags::COMMAND_GROUP_LENGTH),
            in_the_item(tags::COMMAND_FIELD),
            in_the_item(RTP_GROUP_LENGTH),
            in_the_item(tags::CURRENT_FRAME_FUNCTIONAL_GROUPS_SEQUENCE),
        ],
        "{report:#?}"
    );
    assert!(in_dataset(&report).is_empty(), "{report:#?}");
    let messages: Vec<&str> = in_items(&report)
        .iter()
        .map(|finding| finding.message.as_str())
        .collect();
    assert!(
        messages[1].starts_with("Command Field (0000,0100), of group 0000, is in a sequence item")
    );
    assert!(messages[3].starts_with(
        "Current Frame Functional Groups Sequence (0006,0001), of group 0006, is in a sequence item"
    ));
}

/// A command element is named by the dictionary, but is no attribute, so that it extends no SOP
/// Class: no V0106. Its VR, VM and value are checked as any element's.
#[test]
fn a_command_element_at_the_top_level_is_no_standard_extended_attribute() {
    // Covers: REQ-VAL-0003
    let dataset = ct(vec![
        element(tags::COMMAND_FIELD, Vr::Us, &[1, 0, 2, 0]),
        element(tags::ERROR_COMMENT, Vr::Un, b"No reason "),
        element(tags::AFFECTED_SOP_INSTANCE_UID, Vr::Ui, &uid(INSTANCE)),
    ]);
    let report = validate(&dataset);
    let of_commands: Vec<(Rule, Tag)> = report
        .findings
        .iter()
        .filter_map(|finding| {
            let tag = finding.path.steps().last()?.tag;
            (tag.group == 0x0000).then_some((finding.rule, tag))
        })
        .collect();
    assert_eq!(
        of_commands,
        [
            (Rule::VmMismatch, tags::COMMAND_FIELD),
            (Rule::KnownTagAsUn, tags::ERROR_COMMENT),
        ],
        "{report:#?}"
    );
}

#[test]
fn groups_0000_and_0006_at_the_top_level_are_not_reported() {
    // Covers: REQ-VAL-0003
    // PS3.3 §C.7.6.27 places (0006,0001) at the top level; PS3.5 §7.5.1 is about items only.
    let dataset = ct(vec![
        element(tags::COMMAND_GROUP_LENGTH, Vr::Ul, &[0; 4]),
        element(tags::COMMAND_FIELD, Vr::Us, &[1, 0]),
        element(RTP_GROUP_LENGTH, Vr::Ul, &[0; 4]),
        DataElement::sequence(
            tags::CURRENT_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            vec![Dataset::new()],
        ),
    ]);
    let report = validate(&dataset);
    assert!(in_items(&report).is_empty(), "{report:#?}");
    assert!(in_dataset(&report).is_empty(), "{report:#?}");
}

#[test]
fn the_vr_vm_and_value_checks_still_run_on_it_in_an_item() {
    // Covers: REQ-VAL-0003, REQ-VAL-0004
    let tag = tags::CURRENT_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
    let dataset = ct(vec![in_an_item(vec![element(tag, Vr::Us, &[1, 0])])]);
    let rules: Vec<Rule> = validate(&dataset)
        .findings
        .iter()
        .filter(|finding| finding.path == in_the_item(tag))
        .map(|finding| finding.rule)
        .collect();
    assert_eq!(
        rules,
        [Rule::ForbiddenGroupInItem, Rule::VrMismatch],
        "{rules:?}"
    );
}

#[test]
fn every_tag_of_group_0002_counts_the_group_length_and_unknown_ones_included() {
    // Covers: REQ-VAL-0003
    let unknown = Tag::new(0x0002, 0x00FE);
    assert!(dcmkit::dictionary::get(unknown).is_none());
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

/// The tags of groups 0000, 0002 and 0006 the data dictionary names, and a Group Length it does
/// not: a sample of what may stray into a data set or a sequence item.
fn reserved_group_tags() -> Vec<Tag> {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| {
            matches!(entry.tag.group, 0x0000 | 0x0002 | 0x0006) && !entry.is_repeating()
        })
        .map(|entry| entry.tag)
        .chain([RTP_GROUP_LENGTH])
        .collect()
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 8))]

    /// An element of group 0000, 0002 or 0006 in a sequence item is reported exactly once, at
    /// its path, as a V0110; at the top level, one of group 0002 as a V0109 and the others not.
    #[test]
    fn each_occurrence_is_reported_once_at_its_path(
        tag in prop::sample::select(reserved_group_tags()),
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
        let (found, other) = if depth == 0 {
            (in_dataset(&report), in_items(&report))
        } else {
            (in_items(&report), in_dataset(&report))
        };
        prop_assert!(other.is_empty(), "{:#?}", report);
        if depth == 0 && tag.group != 0x0002 {
            prop_assert!(found.is_empty(), "{:#?}", report);
            return Ok(());
        }
        prop_assert_eq!(found.len(), 1, "{:#?}", report);
        prop_assert_eq!(&found[0].path, &TagPath::new(steps));
        let clause = if depth == 0 { TOP_LEVEL } else { IN_ITEM };
        prop_assert_eq!(found[0].clause, clause);
        prop_assert!(dataset.get_path(&found[0].path).is_some());
    }
}

#[test]
fn an_element_of_an_illegal_group_is_an_error() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    for group in ILLEGAL_GROUPS {
        let tag = Tag::new(group, 0x1001);
        let dataset = ct(vec![element(tag, Vr::Lo, b"Doe^John")]);
        let report = validate(&dataset);
        assert!(report.iod.is_some());
        let found = illegal(&report);
        assert_eq!(found.len(), 1, "{report:#?}");
        let finding = found[0];
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(finding.part, Part::Dataset);
        assert_eq!(finding.path, TagPath::element(tag));
        assert_eq!(finding.clause, ILLEGAL);
        assert_eq!(finding.module, None);
        assert!(dataset.get_path(&finding.path).is_some());
        // Neither private nor a Standard Extended Attribute.
        assert!(
            report
                .findings
                .iter()
                .all(|finding| finding.rule == Rule::IllegalGroup
                    || finding.path != TagPath::element(tag)),
            "{report:#?}"
        );
    }
    let report = validate(&ct(vec![element(
        Tag::new(0x0003, 0x3000),
        Vr::Lo,
        b"Doe^John",
    )]));
    assert_eq!(
        illegal(&report)[0].to_string(),
        "V0111 error (0003,3000): (0003,3000), of group 0003, is in the data set: PS3.5 §7.1 \
         makes the groups 0001, 0003, 0005, 0007 and FFFF no private groups, and PS3.5 §7.8.1 \
         says their elements shall not be used"
    );
    assert_eq!(Rule::IllegalGroup.clause(), ILLEGAL);
    assert_eq!(Rule::IllegalGroup.severity(), Severity::Error);
    assert_eq!(Rule::from_number(111), Some(Rule::IllegalGroup));
}

#[test]
fn every_tag_of_an_illegal_group_counts_group_length_and_would_be_creators_included() {
    // Covers: REQ-VAL-0003
    for group in ILLEGAL_GROUPS {
        let dataset = ct(vec![
            element(Tag::new(group, 0x0000), Vr::Ul, &[0; 4]),
            element(Tag::new(group, 0x0010), Vr::Lo, b"ACME 1.0"),
            element(Tag::new(group, 0x1000), Vr::Un, &[1, 2]),
        ]);
        let report = validate(&dataset);
        let paths: Vec<TagPath> = illegal(&report)
            .iter()
            .map(|finding| finding.path.clone())
            .collect();
        assert_eq!(
            paths,
            [
                TagPath::element(Tag::new(group, 0x0000)),
                TagPath::element(Tag::new(group, 0x0010)),
                TagPath::element(Tag::new(group, 0x1000)),
            ],
            "{report:#?}"
        );
    }
}

/// (gggg,0010) of an illegal group is no Private Creator: encoded as UN, it is no VR mismatch,
/// as a Private Creator encoded as UN is (PS3.5 §6.2.2), and its value is not checked as LO.
#[test]
fn a_would_be_creator_of_an_illegal_group_is_not_checked_as_a_private_creator() {
    // Covers: REQ-VAL-0003, REQ-VAL-0004
    let creator = |group| Tag::new(group, 0x0010);
    let mut extra: Vec<DataElement<'static>> = ILLEGAL_GROUPS
        .iter()
        .map(|&group| element(creator(group), Vr::Un, b"ACME\\1.0 "))
        .collect();
    extra.push(element(creator(0x0009), Vr::Un, b"ACME 1.0"));
    let report = validate(&ct(extra));
    let rules = |group| -> Vec<Rule> {
        report
            .findings
            .iter()
            .filter(|finding| finding.path == TagPath::element(creator(group)))
            .map(|finding| finding.rule)
            .collect()
    };
    for group in ILLEGAL_GROUPS {
        assert_eq!(rules(group), [Rule::IllegalGroup], "{report:#?}");
    }
    assert_eq!(rules(0x0009), [Rule::VrMismatch], "{report:#?}");
}

#[test]
fn every_entry_point_reports_an_illegal_group_with_an_iod_or_without() {
    // Covers: REQ-VAL-0003
    let tag = Tag::new(0x0005, 0x1001);
    let mut no_sop_class = Dataset::new();
    no_sop_class.insert(element(tag, Vr::Lo, b"Doe^John"));
    let unknown = {
        let mut dataset = no_sop_class.clone();
        dataset
            .set_str(tags::SOP_CLASS_UID, "1.2.826.0.1.3680043.9.9999.3")
            .expect("a UID");
        dataset
    };
    let ct = ct(vec![element(tag, Vr::Lo, b"Doe^John")]);
    let iod = validate(&ct).iod.expect("the CT Image IOD");
    let file = DicomFile::new(FileMeta::new(Dataset::new()), ct.clone());
    let reports = [
        validate(&ct),
        validate(&no_sop_class),
        validate(&unknown),
        validate_with(&ct, &ValidateOptions::new()),
        validate_against(&no_sop_class, iod),
        validate_file(&file),
    ];
    for report in &reports {
        let found = illegal(report);
        assert_eq!(found.len(), 1, "{report:#?}");
        assert_eq!(found[0].path, TagPath::element(tag));
    }
    assert!(illegal(&reports[5])[0].element_in(&file).is_some());
}

/// A tag of an illegal group, any element number.
fn illegal_tag() -> impl Strategy<Value = Tag> {
    (prop::sample::select(ILLEGAL_GROUPS.to_vec()), any::<u16>())
        .prop_map(|(group, element)| Tag::new(group, element))
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 8))]

    /// An element of an illegal group is reported exactly once, at its path, as a V0111, at the
    /// top level and in sequence items at any depth, and as nothing of V0109 or V0110.
    #[test]
    fn each_illegal_occurrence_is_reported_once_at_its_path(
        tag in illegal_tag(),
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
        prop_assert!(in_dataset(&report).is_empty(), "{:#?}", report);
        prop_assert!(in_items(&report).is_empty(), "{:#?}", report);
        let found = illegal(&report);
        prop_assert_eq!(found.len(), 1, "{:#?}", report);
        prop_assert_eq!(&found[0].path, &TagPath::new(steps));
        prop_assert_eq!(found[0].clause, ILLEGAL);
        prop_assert!(dataset.get_path(&found[0].path).is_some());
    }
}
