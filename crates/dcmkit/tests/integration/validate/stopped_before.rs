//! Validating a data set whose reading stopped before a tag the caller names
//! (`ValidateOptions::stopped_before`, REQ-VAL-0003): its top-level attributes at or after that tag
//! are unread, not absent. A header read up to Pixel Data (7FE0,0010) by means that leave no mark
//! on the data set is so validated without judging Pixel Data, which the Image Pixel Module makes
//! Type 1C, "Required if Pixel Data Provider URL (0028,7FE0) is not present." (PS3.3 Table
//! C.7-11a). `unread_mark.rs` has the data sets the parser marks.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::iod::iod_for_sop_class;
use dcmkit::object::{DataElement, Dataset, DatasetBuilder, DicomFile, FileMeta};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file_with, write_file};
use dcmkit::validate::{
    Finding, Report, Rule, ValidateOptions, validate, validate_file, validate_file_with,
    validate_with,
};
use proptest::prelude::*;

/// A SOP Instance UID of no meaning.
const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.1";

/// The rules that report an attribute absent, or its condition not known.
const ABSENCE: [Rule; 3] = [
    Rule::TypeOneAbsent,
    Rule::TypeTwoAbsent,
    Rule::UnverifiedCondition,
];

/// The header of a CT image, a data set without Pixel Data (7FE0,0010) nor Patient's Name
/// (0010,0010), Type 2 in the Patient Module.
fn ct_header() -> Dataset<'static> {
    DatasetBuilder::new()
        .sop_class_uid(uids::CT_IMAGE_STORAGE)
        .sop_instance_uid(INSTANCE)
        .patient_id("12345")
        .modality("CT")
        .build()
        .expect("builds")
}

/// The finding of `report` about the top-level attribute `tag`, if any.
fn about(report: &Report, tag: Tag) -> Option<&Finding> {
    report
        .findings
        .iter()
        .find(|f| f.path.steps().len() == 1 && f.path.steps()[0].tag == tag)
}

/// The rule of the finding of `report` about the top-level attribute `tag`, if any.
fn rule_about(report: &Report, tag: Tag) -> Option<Rule> {
    about(report, tag).map(|f| f.rule)
}

/// The options of a header read, up to Pixel Data.
fn header_only() -> ValidateOptions<'static> {
    ValidateOptions::new().with_stopped_before(tags::PIXEL_DATA)
}

#[test]
fn a_header_without_pixel_data_is_not_judged_on_it() {
    // Covers: REQ-VAL-0003
    let header = ct_header();
    // As given, the data set has no Pixel Data: its condition holds, (0028,7FE0) being absent.
    let whole = validate(&header);
    assert_eq!(
        rule_about(&whole, tags::PIXEL_DATA),
        Some(Rule::TypeOneAbsent),
        "{whole:#?}"
    );

    let read = validate_with(&header, &header_only());
    assert_eq!(rule_about(&read, tags::PIXEL_DATA), None, "{read:#?}");
    // Nor anything else at or after it.
    assert!(
        read.findings.iter().all(|f| f
            .path
            .steps()
            .first()
            .is_none_or(|s| s.tag < tags::PIXEL_DATA)),
        "{read:#?}"
    );
    // An attribute before the tag is read, and absent: Patient's Name, Type 2.
    assert_eq!(
        rule_about(&read, tags::PATIENT_NAME),
        Some(Rule::TypeTwoAbsent),
        "{read:#?}"
    );
    // The rest of the report is the same.
    let others = |report: &Report| -> Vec<Finding> {
        report
            .findings
            .iter()
            .filter(|f| {
                f.path
                    .steps()
                    .first()
                    .is_none_or(|s| s.tag != tags::PIXEL_DATA)
            })
            .cloned()
            .collect()
    };
    assert_eq!(others(&read), others(&whole));
}

#[test]
fn an_attribute_before_the_tag_is_reported_absent() {
    // Covers: REQ-VAL-0003
    // Stopped before Patient's Name (0010,0010): SOP Instance UID (0008,0018), Type 1 in the SOP
    // Common Module, is read, and absent; Patient's Name and Patient ID are unread.
    let mut header = ct_header();
    header.remove(tags::SOP_INSTANCE_UID);
    let options = ValidateOptions::new().with_stopped_before(tags::PATIENT_NAME);
    let read = validate_with(&header, &options);
    assert_eq!(
        rule_about(&read, tags::SOP_INSTANCE_UID),
        Some(Rule::TypeOneAbsent),
        "{read:#?}"
    );
    assert_eq!(rule_about(&read, tags::PATIENT_NAME), None, "{read:#?}");
    assert_eq!(
        rule_about(&validate(&header), tags::PATIENT_NAME),
        Some(Rule::TypeTwoAbsent)
    );
}

#[test]
fn an_attribute_of_a_sequence_item_is_read_whatever_its_tag() {
    // Covers: REQ-VAL-0003
    // The parser stops at a top-level element only: the items of a sequence read before the tag
    // are whole. Referenced Image Sequence (0008,1140), Type 3 in the General Image Module, has
    // items of the Image SOP Instance Reference Macro (PS3.3 Table 10-3), whose Referenced SOP
    // Class UID (0008,1150) is Type 1: absent from an item, it is absent, though at the tag the
    // reading stopped before.
    let mut item = Dataset::new();
    item.set_str(tags::REFERENCED_SOP_INSTANCE_UID, INSTANCE)
        .expect("a UID");
    let mut header = ct_header();
    header.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    let options = ValidateOptions::new().with_stopped_before(tags::REFERENCED_SOP_CLASS_UID);
    let read = validate_with(&header, &options);
    let finding = read
        .findings
        .iter()
        .find(|f| f.path.to_string() == "(0008,1140)[0].(0008,1150)")
        .expect("reported");
    assert_eq!(finding.rule, Rule::TypeOneAbsent, "{read:#?}");
    // At the top level, it would be unread.
    assert_eq!(rule_about(&read, tags::PATIENT_NAME), None, "{read:#?}");
}

#[test]
fn a_condition_on_an_unread_attribute_is_not_known() {
    // Covers: REQ-VAL-0003
    // Dose Grid Scaling (3004,000E), Type 1C in the RT Dose Module (PS3.3 Table C.8-39),
    // "Required if Pixel Data (7FE0,0010) is present.": not required of a dose without Pixel
    // Data, and not known of a header read before it.
    let dose = DatasetBuilder::new()
        .sop_class_uid(uids::RT_DOSE_STORAGE)
        .sop_instance_uid(INSTANCE)
        .modality("RTDOSE")
        .build()
        .expect("builds");
    let whole = validate(&dose);
    assert_eq!(
        rule_about(&whole, tags::DOSE_GRID_SCALING),
        None,
        "{whole:#?}"
    );
    let read = validate_with(&dose, &header_only());
    let finding = about(&read, tags::DOSE_GRID_SCALING).expect("reported");
    assert_eq!(finding.rule, Rule::UnverifiedCondition, "{read:#?}");
    assert!(
        finding
            .message
            .contains("Required if Pixel Data (7FE0,0010) is present."),
        "{}",
        finding.message
    );
}

#[test]
fn an_element_present_at_or_after_the_tag_is_checked() {
    // Covers: REQ-VAL-0003
    // A caller may say where a reading stopped of a data set read further: Pixel Data present
    // without a value is still Type 1C without one.
    let mut dataset = ct_header();
    dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, Vec::new()));
    for options in [ValidateOptions::new(), header_only()] {
        let report = validate_with(&dataset, &options);
        assert_eq!(
            rule_about(&report, tags::PIXEL_DATA),
            Some(Rule::TypeOneEmpty),
            "{options:?}: {report:#?}"
        );
    }
}

#[test]
fn the_options_say_where_the_reading_stopped() {
    // Covers: REQ-VAL-0003
    assert_eq!(ValidateOptions::default().stopped_before, None);
    let options = header_only();
    assert_eq!(options.stopped_before, Some(tags::PIXEL_DATA));
    assert!(
        format!("{options:?}").contains("stopped_before: Some("),
        "{options:?}"
    );
}

/// A Part-10 file of a CT image with Pixel Data and a Digital Signatures Sequence (FFFA,FFFA)
/// after it, in Explicit VR Little Endian.
fn ct_file() -> Vec<u8> {
    let mut dataset = ct_header();
    dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0, 0]));
    dataset.insert(DataElement::sequence(
        tags::DIGITAL_SIGNATURES_SEQUENCE,
        vec![Dataset::new()],
    ));
    let mut meta = Dataset::new();
    meta.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        vec![0, 1],
    ));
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
    let file = DicomFile::new(FileMeta::new(meta), dataset);
    write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::default(),
    )
    .expect("writes")
    .bytes
}

#[test]
fn a_header_read_of_a_file_validates_without_the_pixel_data_finding() {
    // Covers: REQ-VAL-0003
    let bytes = ct_file();
    let header = read_file_with(
        &bytes,
        ReadOptions::new().with_stop_before(tags::PIXEL_DATA),
    )
    .expect("reads");
    assert!(header.dataset.get(tags::PIXEL_DATA).is_none());
    assert!(
        header
            .dataset
            .get(tags::DIGITAL_SIGNATURES_SEQUENCE)
            .is_none()
    );

    // The parser marked it: no option is needed, and giving it changes nothing.
    let read = validate_file(&header);
    assert_eq!(rule_about(&read, tags::PIXEL_DATA), None, "{read:#?}");
    assert_eq!(validate_file_with(&header, &header_only()), read);
    // Taken for whole, it has no Pixel Data.
    let mut whole = header.clone();
    whole.clear_unread();
    assert_eq!(
        rule_about(&validate_file(&whole), tags::PIXEL_DATA),
        Some(Rule::TypeOneAbsent)
    );
    assert_eq!(validate_file_with(&whole, &header_only()), read);

    // The whole file: Pixel Data is there, and so is what follows it, which are checked as any
    // other whatever the options say of where the reading stopped.
    let whole = read_file_with(&bytes, ReadOptions::new()).expect("reads");
    let full = validate_file(&whole);
    assert_eq!(rule_about(&full, tags::PIXEL_DATA), None, "{full:#?}");
    assert_eq!(validate_file_with(&whole, &header_only()), full);
}

/// The tags at the top level of the modules of the CT Image IOD, macro inclusions expanded, in
/// ascending order: real dictionary tags to stop a reading before.
fn ct_tags() -> Vec<Tag> {
    let iod = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("the CT Image IOD");
    let mut tags: Vec<Tag> = iod
        .modules
        .iter()
        .flat_map(|row| row.module.flatten())
        .filter(|flat| flat.depth == 0)
        .map(|flat| flat.attribute.tag)
        .collect();
    tags.sort_unstable();
    tags.dedup();
    tags
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    /// Wherever the reading stopped, no top-level attribute at or after that tag that the data
    /// set does not hold is reported absent, nor its condition unknown; and what is reported of
    /// the attributes the data set holds, before or after the tag, is reported as well of the
    /// data set read whole.
    #[test]
    fn no_unread_attribute_is_reported_absent(index in any::<prop::sample::Index>()) {
        // Covers: REQ-VAL-0003
        let tags = ct_tags();
        let before = *index.get(&tags);
        let header = ct_header();
        let options = ValidateOptions::new().with_stopped_before(before);
        let read = validate_with(&header, &options);
        let whole = validate(&header);
        for finding in &read.findings {
            let [step] = finding.path.steps() else { continue };
            if step.tag >= before && header.get(step.tag).is_none() {
                prop_assert!(!ABSENCE.contains(&finding.rule), "{finding:?}");
            }
            if header.get(step.tag).is_some() {
                prop_assert!(whole.findings.contains(finding), "{finding:?}");
            }
        }
    }
}
