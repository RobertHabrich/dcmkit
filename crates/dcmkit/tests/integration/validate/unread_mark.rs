//! Validating a data set read in part by the mark the parser leaves on it
//! (`Dataset::unread_from`, REQ-VAL-0003): at every level, what may be unread is not reported as
//! missing, and what was read is checked as any other.

use std::collections::BTreeSet;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, ReadLengths, SequenceLength, TransferSyntax};
use dcmkit::object::{
    DataElement, Dataset, DatasetBuilder, DicomFile, EncapsulatedPixelData, FileMeta,
};
use dcmkit::parser::{
    ReadOptions, WriteOptions, read_file, read_file_recovering, read_file_with, write_file,
};
use dcmkit::validate::{
    Finding, Part, Report, Rule, Severity, ValidateOptions, validate, validate_file, validate_with,
};
use proptest::prelude::*;

const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.1";

/// A CT image without Patient's Name (0010,0010), Type 2, nor anything after group 0010.
fn ct() -> Dataset<'static> {
    DatasetBuilder::new()
        .sop_class_uid(uids::CT_IMAGE_STORAGE)
        .sop_instance_uid(INSTANCE)
        .patient_id("12345")
        .modality("CT")
        .build()
        .expect("builds")
}

/// `set`, marked as unread from `tag` on.
fn marked(mut set: Dataset<'static>, tag: Tag) -> Dataset<'static> {
    set.set_unread_from(Some(tag));
    set
}

/// The rules of the findings of `report` at `path`.
fn rules_at(report: &Report, path: &str) -> Vec<Rule> {
    let at = |finding: &&Finding| finding.path.to_string() == path;
    report
        .findings
        .iter()
        .filter(at)
        .map(|finding| finding.rule)
        .collect()
}

#[test]
fn an_attribute_that_may_be_unread_is_not_absent() {
    // Covers: REQ-VAL-0003
    let report = validate(&marked(ct(), tags::PIXEL_DATA));
    assert!(rules_at(&report, "(7FE0,0010)").is_empty(), "{report:#?}");
    // Before the mark: read, and absent.
    assert_eq!(rules_at(&report, "(0010,0010)"), [Rule::TypeTwoAbsent]);
    assert_eq!(rules_at(&report, "(0028,0010)"), [Rule::TypeOneAbsent]);
    let report = validate(&marked(ct(), tags::PATIENT_NAME));
    assert!(rules_at(&report, "(0010,0010)").is_empty(), "{report:#?}");
    assert!(rules_at(&report, "(0028,0010)").is_empty(), "{report:#?}");
}

#[test]
fn of_the_mark_and_the_option_the_lower_tag_counts() {
    // Covers: REQ-VAL-0003
    let lower = validate(&marked(ct(), tags::PATIENT_NAME));
    for (mark, option) in [
        (tags::PATIENT_NAME, tags::PIXEL_DATA),
        (tags::PIXEL_DATA, tags::PATIENT_NAME),
    ] {
        let options = ValidateOptions::new().with_stopped_before(option);
        assert_eq!(validate_with(&marked(ct(), mark), &options), lower);
    }
}

#[test]
fn each_item_has_its_own_mark() {
    // Covers: REQ-VAL-0003
    // Items of the Image SOP Instance Reference Macro (PS3.3 Table 10-3), each without Referenced
    // SOP Instance UID (0008,1155), Type 1: the second was cut short after (0008,1150).
    let item = || {
        let mut item = Dataset::new();
        item.set_str(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
            .expect("a UID");
        item
    };
    let cut = marked(item(), Tag::new(0x0008, 0x1151));
    let mut set = ct();
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item(), cut],
    ));
    let report = validate(&marked(set, tags::REFERENCED_IMAGE_SEQUENCE));
    assert_eq!(
        rules_at(&report, "(0008,1140)[0].(0008,1155)"),
        [Rule::TypeOneAbsent],
        "{report:#?}"
    );
    assert!(rules_at(&report, "(0008,1140)[1].(0008,1155)").is_empty());
    // Before the item's mark, absent from it: reported, though the data set's mark is lower.
    let empty = marked(Dataset::new(), Tag::new(0x0008, 0x1151));
    let mut set = ct();
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![empty],
    ));
    let report = validate(&marked(set, tags::REFERENCED_IMAGE_SEQUENCE));
    assert_eq!(
        rules_at(&report, "(0008,1140)[0].(0008,1150)"),
        [Rule::TypeOneAbsent],
        "{report:#?}"
    );
}

#[test]
fn a_sequence_read_in_part_is_not_missing_its_items() {
    // Covers: REQ-VAL-0003
    // Referenced Image Sequence (0008,1140), Type 3 in the General Image Module.
    let with = |tag| {
        let mut set = ct();
        set.insert(DataElement::sequence(tag, Vec::new()));
        set
    };
    let tag = tags::REFERENCED_IMAGE_SEQUENCE;
    let whole = validate(&with(tag));
    assert_eq!(
        rules_at(&whole, "(0008,1140)"),
        [Rule::TypeThreeEmptySequence],
        "{whole:#?}"
    );
    let part = validate(&marked(with(tag), tag));
    assert!(rules_at(&part, "(0008,1140)").is_empty(), "{part:#?}");
    // Read before the mark, it is whole, and empty.
    let before = validate(&marked(with(tag), tags::PIXEL_DATA));
    assert_eq!(
        rules_at(&before, "(0008,1140)"),
        [Rule::TypeThreeEmptySequence]
    );

    // Beam Limiting Device Sequence (300A,00B6), Type 1 in a Beam of the RT Beams Module (PS3.3
    // Table C.8-50).
    let plan = |mark: Option<Tag>| {
        let mut beam = Dataset::new();
        beam.insert(DataElement::sequence(
            tags::BEAM_LIMITING_DEVICE_SEQUENCE,
            Vec::new(),
        ));
        beam.set_unread_from(mark);
        let mut plan = DatasetBuilder::new()
            .sop_class_uid(uids::RT_PLAN_STORAGE)
            .sop_instance_uid(INSTANCE)
            .build()
            .expect("builds");
        plan.insert(DataElement::sequence(tags::BEAM_SEQUENCE, vec![beam]));
        plan.set_unread_from(mark.map(|_| tags::BEAM_SEQUENCE));
        validate(&plan)
    };
    let path = "(300A,00B0)[0].(300A,00B6)";
    assert_eq!(rules_at(&plan(None), path), [Rule::TypeOneEmpty]);
    let part = plan(Some(tags::BEAM_LIMITING_DEVICE_SEQUENCE));
    assert!(rules_at(&part, path).is_empty(), "{part:#?}");
}

#[test]
fn encapsulated_pixel_data_read_in_part_is_not_empty() {
    // Covers: REQ-VAL-0003
    let mut set = ct();
    set.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::default(),
    ));
    assert_eq!(
        rules_at(&validate(&set), "(7FE0,0010)"),
        [Rule::TypeOneEmpty]
    );
    let part = validate(&marked(set, tags::PIXEL_DATA));
    assert!(rules_at(&part, "(7FE0,0010)").is_empty(), "{part:#?}");
}

#[test]
fn a_native_value_is_read_whole_wherever_the_mark_is() {
    // Covers: REQ-VAL-0003
    let mut set = ct();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, Vec::new()));
    let part = validate(&marked(set, tags::PIXEL_DATA));
    assert_eq!(rules_at(&part, "(7FE0,0010)"), [Rule::TypeOneEmpty]);
}

#[test]
fn a_condition_that_what_is_unread_decides_forbids_nothing() {
    // Covers: REQ-VAL-0003
    // Dose Grid Scaling (3004,000E), "Required if Pixel Data (7FE0,0010) is present." (PS3.3
    // Table C.8-39): present without Pixel Data, its condition does not hold.
    let mut dose = DatasetBuilder::new()
        .sop_class_uid(uids::RT_DOSE_STORAGE)
        .sop_instance_uid(INSTANCE)
        .modality("RTDOSE")
        .build()
        .expect("builds");
    dose.insert(DataElement::bytes(
        tags::DOSE_GRID_SCALING,
        Vr::Ds,
        b"1 ".to_vec(),
    ));
    assert_eq!(
        rules_at(&validate(&dose), "(3004,000E)"),
        [Rule::PresentConditionFalse]
    );
    let part = validate(&marked(dose, tags::PIXEL_DATA));
    assert!(rules_at(&part, "(3004,000E)").is_empty(), "{part:#?}");
}

#[test]
fn a_module_that_may_be_unread_is_said_to_be() {
    // Covers: REQ-VAL-0003
    // The Contrast/Bolus Module (PS3.3 §C.7.6.4), Conditional in the CT Image IOD, whose
    // attributes are of group 0018.
    let message = |set: &Dataset<'_>| {
        validate(set)
            .findings
            .into_iter()
            .find(|finding| {
                finding.rule == Rule::UnverifiedModuleCondition
                    && finding
                        .module
                        .is_some_and(|module| module.section == "C.7.6.4")
            })
            .expect("reported")
            .message
    };
    for set in [ct(), marked(ct(), tags::PIXEL_DATA)] {
        let message = message(&set);
        assert!(message.contains(" is absent; "), "{message}");
    }
    let message = message(&marked(ct(), tags::PATIENT_NAME));
    assert!(
        message.contains(" is absent or was not read; "),
        "{message}"
    );
}

#[test]
fn a_private_sequence_read_in_part_may_have_more_items_not_fewer() {
    // Covers: REQ-VAL-0004
    // A definition of (0009,1001), of exactly two items (PS3.3 §C.12.1.1.7.2).
    let mut definition = Dataset::new();
    let set = &mut definition;
    set.set_u16s(tags::PRIVATE_DATA_ELEMENT, &[1]).expect("US");
    set.set_u32s(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, &[1])
        .expect("UL");
    set.set_str(tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION, "SQ")
        .expect("CS");
    set.set_str(tags::PRIVATE_DATA_ELEMENT_KEYWORD, "AcmeThings")
        .expect("UC");
    set.set_str(tags::PRIVATE_DATA_ELEMENT_NAME, "Acme Things")
        .expect("UC");
    let without_count = definition.clone();
    definition
        .set_u32s(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, &[2])
        .expect("UL");
    let described = |definition: Dataset<'static>| {
        let mut block = Dataset::new();
        block
            .set_u16s(tags::PRIVATE_GROUP_REFERENCE, &[0x0009])
            .expect("US");
        block
            .set_str(tags::PRIVATE_CREATOR_REFERENCE, "ACME 1.0")
            .expect("LO");
        block.insert(DataElement::sequence(
            tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE,
            vec![definition],
        ));
        let mut set = ct();
        set.insert(DataElement::sequence(
            tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
            vec![block],
        ));
        set
    };
    let sequence = Tag::new(0x0009, 0x1001);
    let with = |count, mark| {
        let mut set = described(definition.clone());
        set.insert(DataElement::bytes(
            Tag::new(0x0009, 0x0010),
            Vr::Lo,
            b"ACME 1.0".to_vec(),
        ));
        set.insert(DataElement::sequence(sequence, vec![Dataset::new(); count]));
        set.set_unread_from(mark);
        rules_at(&validate(&set), "(0009,1001)")
    };
    let mismatch = [Rule::ItemCountMismatch];
    assert_eq!(with(1, None), mismatch);
    assert_eq!(with(1, Some(tags::PIXEL_DATA)), mismatch, "read whole");
    assert_eq!(with(1, Some(sequence)), []);
    assert_eq!(with(3, Some(sequence)), mismatch, "already too many");

    // A definition of VR SQ cut short before its number of items is not one without it.
    let path = "(0008,0300)[0].(0008,0310)[0].(0008,030B)";
    let report = validate(&described(without_count.clone()));
    assert!(!rules_at(&report, path).is_empty(), "{report:#?}");
    let cut = marked(without_count, tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS);
    let report = validate(&marked(
        described(cut),
        tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
    ));
    assert!(rules_at(&report, path).is_empty(), "{report:#?}");
}

#[test]
fn a_file_meta_information_read_in_part_is_not_missing_elements() {
    // Covers: REQ-VAL-0003
    let mut meta = Dataset::new();
    meta.set_str(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    let meta = marked(meta, tags::TRANSFER_SYNTAX_UID);
    let unread = marked(Dataset::new(), tags::COMMAND_GROUP_LENGTH);
    let report = validate_file(&DicomFile::new(FileMeta::new(meta), unread));
    let absent: Vec<String> = report
        .findings
        .iter()
        .filter(|finding| finding.part == Part::FileMeta && finding.rule == Rule::TypeOneAbsent)
        .map(|finding| finding.path.to_string())
        .collect();
    // Before the mark; Transfer Syntax UID and Implementation Class UID may be unread.
    assert_eq!(absent, ["(0002,0001)", "(0002,0003)"], "{report:#?}");
}

#[test]
fn a_sop_class_uid_not_read_is_said_to_be() {
    // Covers: REQ-VAL-0001
    let unread = marked(Dataset::new(), tags::COMMAND_GROUP_LENGTH);
    let report = validate(&unread);
    let [finding] = &report.findings[..] else {
        panic!("{report:#?}")
    };
    assert_eq!(finding.rule, Rule::NoSopClass);
    assert!(
        finding.message.contains("is absent or was not read"),
        "{}",
        finding.message
    );
}

#[test]
fn text_under_a_character_set_that_may_be_unread_is_not_checked() {
    // Covers: REQ-VAL-0005
    const ITEM_PATH: &str = "(0008,1110)[0].(0008,1030)";
    let description =
        |value: &[u8]| DataElement::bytes(tags::STUDY_DESCRIPTION, Vr::Lo, value.to_vec());
    let charset = || cs(tags::SPECIFIC_CHARACTER_SET, b"ISO_IR 100");
    // M\xFCller at the top level and in an item.
    let set = |item: Dataset<'static>| {
        let mut set = ct();
        set.insert(description(b"M\xFCller"));
        set.insert(DataElement::sequence(
            tags::REFERENCED_STUDY_SEQUENCE,
            vec![item],
        ));
        set
    };
    let item = |value: &[u8]| {
        let mut item = Dataset::new();
        item.insert(description(value));
        item
    };
    let plain = || item(b"M\xFCller");
    let (wrong, unknown) = ([Rule::InvalidCharacter], [Rule::ValueNotChecked]);

    // Absent, and known to be: the Default Character Repertoire.
    for from in [tags::PIXEL_DATA, tags::LANGUAGE_CODE_SEQUENCE] {
        let report = validate(&marked(set(plain()), from));
        assert_eq!(rules_at(&report, "(0008,1030)"), wrong, "{from}");
        assert_eq!(rules_at(&report, ITEM_PATH), wrong, "{from}");
    }
    // It may be unread, by the mark or the option, for the item that inherits it too.
    let from = tags::SPECIFIC_CHARACTER_SET;
    let options = ValidateOptions::new().with_stopped_before(from);
    for report in [
        validate(&marked(set(plain()), from)),
        validate_with(&set(plain()), &options),
    ] {
        assert_eq!(rules_at(&report, "(0008,1030)"), unknown);
        assert_eq!(rules_at(&report, ITEM_PATH), unknown);
    }
    // An item that has its own, or the data set does: known.
    let mut own = plain();
    own.insert(charset());
    let report = validate(&marked(set(own), from));
    assert_eq!(rules_at(&report, "(0008,1030)"), unknown);
    assert!(rules_at(&report, ITEM_PATH).is_empty(), "{report:#?}");
    let mut declared = set(plain());
    declared.insert(charset());
    let report = validate(&marked(declared.clone(), from));
    assert!(rules_at(&report, "(0008,1030)").is_empty(), "{report:#?}");
    assert!(rules_at(&report, ITEM_PATH).is_empty(), "{report:#?}");
    // An item that may have its own unread, whatever it would inherit.
    declared.insert(DataElement::sequence(
        tags::REFERENCED_STUDY_SEQUENCE,
        vec![marked(plain(), from)],
    ));
    let report = validate(&declared);
    assert!(rules_at(&report, "(0008,1030)").is_empty(), "{report:#?}");
    assert_eq!(rules_at(&report, ITEM_PATH), unknown);

    // What is the same text under any character set is checked as ever, an escape sequence is not
    // it, and other VRs have no part in (0008,0005).
    let long = item("x".repeat(65).as_bytes());
    let report = validate(&marked(set(long), from));
    assert_eq!(rules_at(&report, ITEM_PATH), [Rule::ValueTooLong]);
    let report = validate(&marked(set(item(b"a\x01")), from));
    assert_eq!(rules_at(&report, ITEM_PATH), wrong);
    let report = validate(&marked(set(item(b"\x1B$B;3\x1B(B")), from));
    assert_eq!(rules_at(&report, ITEM_PATH), unknown);
    let mut code = set(plain());
    code.insert(cs(tags::MODALITY, b"C\xFC"));
    let report = validate(&marked(code, from));
    assert!(rules_at(&report, "(0008,0060)").contains(&Rule::InvalidCharacter));
}

#[test]
fn a_header_of_a_damaged_file_is_missing_no_more_than_was_read() {
    // Covers: REQ-VAL-0003
    // Where the bytes after Patient ID are no element, a read up to Pixel Data ends as at it, the
    // elements between still to come; with or without the option, they are not absent.
    let file = DicomFile::new(FileMeta::default(), ct());
    let syntax = TransferSyntax::ExplicitVrLittleEndian;
    let mut bytes = write_file(&file, syntax, WriteOptions::new())
        .expect("writes")
        .bytes;
    bytes.extend([0xD2, 0xAF, 0xFF, 0xD9, 0, 0, 0, 0]);
    let options = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    let read = read_file_with(&bytes, options).expect("reads");
    let option = ValidateOptions::new().with_stopped_before(tags::PIXEL_DATA);
    for report in [
        validate(&read.dataset),
        validate_with(&read.dataset, &option),
    ] {
        assert!(rules_at(&report, "(0020,000D)").is_empty(), "{report:#?}");
        assert_eq!(rules_at(&report, "(0010,0010)"), [Rule::TypeTwoAbsent]);
    }
}

fn cs(tag: Tag, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, Vr::Cs, value.to_vec())
}

/// A CT image with sequences and palette data, and faults.
fn image() -> Dataset<'static> {
    let reference = || {
        let mut item = Dataset::new();
        item.set_str(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
            .expect("a UID");
        item.set_str(tags::REFERENCED_SOP_INSTANCE_UID, INSTANCE)
            .expect("a UID");
        item
    };
    let mut image = ct();
    for element in [
        cs(tags::IMAGE_TYPE, b"ORIGINAL\\PRIMARY\\AXIAL "),
        DataElement::sequence(tags::REFERENCED_STUDY_SEQUENCE, Vec::new()),
        DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![reference(), reference()],
        ),
        DataElement::sequence(tags::SOURCE_IMAGE_SEQUENCE, vec![reference()]),
        cs(tags::PHOTOMETRIC_INTERPRETATION, b"PALETTE COLOR "),
        DataElement::bytes(tags::SAMPLES_PER_PIXEL, Vr::Us, vec![1, 0]),
        DataElement::bytes(tags::PIXEL_REPRESENTATION, Vr::Us, vec![0, 0]),
        DataElement::bytes(tags::PIXEL_PADDING_VALUE, Vr::Us, Vec::new()),
        DataElement::bytes(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Us, vec![0, 0]),
        DataElement::sequence(tags::REQUEST_ATTRIBUTES_SEQUENCE, Vec::new()),
        DataElement::bytes(tags::OVERLAY_ROWS, Vr::Us, vec![1, 0]),
        DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 8]),
    ] {
        image.insert(element);
    }
    image
}

/// An RT Plan with beams of control points, and faults.
fn plan() -> Dataset<'static> {
    let point = |index: &[u8], angle: Option<&[u8]>| {
        let mut point = Dataset::new();
        point.insert(DataElement::bytes(
            tags::CONTROL_POINT_INDEX,
            Vr::Is,
            index.to_vec(),
        ));
        if let Some(angle) = angle {
            point.insert(DataElement::bytes(
                tags::GANTRY_ANGLE,
                Vr::Ds,
                angle.to_vec(),
            ));
        }
        point.insert(DataElement::bytes(
            tags::CUMULATIVE_METERSET_WEIGHT,
            Vr::Ds,
            Vec::new(),
        ));
        point
    };
    let beam = |angles: [Option<&[u8]>; 3]| {
        let mut beam = Dataset::new();
        beam.insert(cs(tags::BEAM_TYPE, b"STATIC"));
        beam.insert(DataElement::sequence(
            tags::BEAM_LIMITING_DEVICE_SEQUENCE,
            Vec::new(),
        ));
        beam.insert(DataElement::bytes(
            tags::NUMBER_OF_WEDGES,
            Vr::Is,
            b"1 ".to_vec(),
        ));
        beam.insert(DataElement::sequence(
            tags::CONTROL_POINT_SEQUENCE,
            angles
                .into_iter()
                .zip([b"0 ", b"1 ", b"2 "])
                .map(|(angle, index)| point(index, angle))
                .collect(),
        ));
        beam
    };
    let mut plan = DatasetBuilder::new()
        .sop_class_uid(uids::RT_PLAN_STORAGE)
        .sop_instance_uid(INSTANCE)
        .modality("RTPLAN")
        .build()
        .expect("builds");
    plan.insert(DataElement::sequence(
        tags::BEAM_SEQUENCE,
        vec![
            beam([Some(b"10"), Some(b"20"), None]),
            beam([None, Some(b"10"), Some(b"10")]),
        ],
    ));
    plan.insert(DataElement::sequence(
        tags::REFERENCED_STRUCTURE_SET_SEQUENCE,
        Vec::new(),
    ));
    plan.insert(cs(tags::APPROVAL_STATUS, b"APPROVED"));
    plan
}

/// The files the property cuts: the image, native and with encapsulated Pixel Data, and the plan.
fn files() -> Vec<Vec<u8>> {
    let (image, plan) = (image(), plan());
    let mut compressed = image.clone();
    compressed.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(vec![], vec![vec![1; 8], vec![2; 8]]),
    ));

    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("supported");
    let mut files = Vec::new();
    for (set, syntax) in [
        (&image, explicit),
        (&image, TransferSyntax::ImplicitVrLittleEndian),
        (&compressed, jpeg),
        (&plan, explicit),
    ] {
        for length in [SequenceLength::Defined, SequenceLength::Undefined] {
            let encoding = EncodeOptions::new()
                .with_sequence_length(length)
                .with_read_lengths(ReadLengths::Ignore);
            let options = WriteOptions::new().with_encoding(encoding);
            let file = DicomFile::new(FileMeta::default(), set.clone());
            files.push(write_file(&file, syntax, options).expect("writes").bytes);
        }
    }
    files
}

/// The findings of severity warning or error of `file`: each its rule, part and path.
fn findings(file: &DicomFile<'_>) -> BTreeSet<(Rule, bool, String)> {
    validate_file(file)
        .findings
        .into_iter()
        .filter(|finding| finding.severity >= Severity::Warning)
        .map(|finding| {
            (
                finding.rule,
                finding.part == Part::FileMeta,
                finding.path.to_string(),
            )
        })
        .collect()
}

/// The findings of `part`, read in part of the file `whole` is the read of, that `whole` does not
/// have. Not counted: that there is no IOD, where the SOP Class UID is unread ([`Rule::NoSopClass`]);
/// and an empty Type 1C attribute (V0102) that the whole file shows is not to be there at all
/// (V0108), at fault either way.
fn made_up(part: &DicomFile<'_>, whole: &DicomFile<'_>) -> Vec<(Rule, bool, String)> {
    let known = findings(whole);
    findings(part)
        .into_iter()
        .filter(|finding| !known.contains(finding))
        .filter(|(rule, meta, path)| match rule {
            Rule::NoSopClass => false,
            Rule::TypeOneEmpty => {
                !known.contains(&(Rule::PresentConditionFalse, *meta, path.clone()))
            }
            _ => true,
        })
        .collect()
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 2))]

    /// What a read cut short did not read is never the ground of a finding: a file cut at any
    /// byte, or read up to any tag, has no finding the whole file does not have.
    #[test]
    fn a_read_cut_short_makes_up_no_finding(
        which in any::<prop::sample::Index>(),
        cut in any::<prop::sample::Index>(),
        tag in any::<prop::sample::Index>(),
    ) {
        // Covers: REQ-VAL-0003
        let files = files();
        let bytes = which.get(&files);
        let whole = read_file(bytes).expect("reads");
        let cut = cut.index(bytes.len());
        // A cut between two top-level elements leaves a file that reads to its end.
        if let Ok(read) = read_file_recovering(&bytes[..cut], ReadOptions::new())
            && read.stopped_at.is_some()
        {
            prop_assert_eq!(made_up(&read.file, &whole), [], "cut at {}", cut);
        }
        let held: Vec<Tag> = whole.dataset.iter().map(|element| element.tag).collect();
        let before = *tag.get(&held);
        let options = ReadOptions::new().with_stop_before(before);
        let read = read_file_with(bytes, options).expect("reads");
        prop_assert_eq!(made_up(&read, &whole), [], "stopped before {}", before);
    }
}
