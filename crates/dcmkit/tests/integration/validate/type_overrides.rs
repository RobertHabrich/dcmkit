//! A module's row that says its Type counts instead of another module's for the same attribute
//! (REQ-VAL-0003, PS3.3 §C.1.2.3; `dcmkit::iod::TypeOverride`), on data sets built in memory.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Finding, Report, Rule, Severity, validate};

const MODALITY: &str = "(0008,0060)";
const FRAME_INCREMENT_POINTER: &str = "(0028,0009)";

/// The SOP Classes of the multi-frame Secondary Capture images (PS3.3 §A.8.2 to §A.8.5).
const MULTI_FRAME: [&str; 4] = [
    uids::MULTI_FRAME_SINGLE_BIT_SECONDARY_CAPTURE_IMAGE_STORAGE,
    uids::MULTI_FRAME_GRAYSCALE_BYTE_SECONDARY_CAPTURE_IMAGE_STORAGE,
    uids::MULTI_FRAME_GRAYSCALE_WORD_SECONDARY_CAPTURE_IMAGE_STORAGE,
    uids::MULTI_FRAME_TRUE_COLOR_SECONDARY_CAPTURE_IMAGE_STORAGE,
];

/// A data set of the SOP Class `sop_class`, with the string values `values`.
fn instance(sop_class: &str, values: &[(Tag, &str)]) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    for &(tag, value) in [(tags::SOP_CLASS_UID, sop_class)].iter().chain(values) {
        dataset.set_str(tag, value).expect("a valid value");
    }
    dataset
}

/// The presence findings (V01xx) whose path reads `path`.
fn at<'r>(report: &'r Report, path: &str) -> Vec<&'r Finding> {
    report
        .findings
        .iter()
        .filter(|finding| (100..200).contains(&finding.rule.number()))
        .filter(|finding| finding.path.to_string() == path)
        .collect()
}

/// The rules of the presence findings of `dataset` whose path reads `path`, each with the section
/// of its module.
fn rules(dataset: &Dataset<'_>, path: &str) -> Vec<(Rule, &'static str)> {
    at(&validate(dataset), path)
        .iter()
        .map(|finding| (finding.rule, finding.module.map_or("", |m| m.section)))
        .collect()
}

/// Frame Increment Pointer (0028,0009) of Frame Time (0018,1063), or without a value.
fn pointer(points: bool) -> DataElement<'static> {
    let value = if points {
        vec![0x18, 0x00, 0x63, 0x10]
    } else {
        Vec::new()
    };
    DataElement::bytes(tags::FRAME_INCREMENT_POINTER, Vr::At, value)
}

#[test]
fn a_secondary_capture_image_needs_no_modality() {
    // Covers: REQ-VAL-0003
    // Type 1 in the General Series Module, Type 3 in the SC Equipment Module (PS3.3 §C.8.6.1),
    // whose "type definition shall override" it.
    for sop_class in [uids::SECONDARY_CAPTURE_IMAGE_STORAGE]
        .iter()
        .chain(&MULTI_FRAME)
    {
        assert_eq!(rules(&instance(sop_class, &[]), MODALITY), []);
        for value in ["", "OT"] {
            let dataset = instance(sop_class, &[(tags::MODALITY, value)]);
            let report = validate(&dataset);
            assert!(
                !report
                    .findings
                    .iter()
                    .any(|f| f.path.to_string() == MODALITY && f.severity == Severity::Error),
                "{value:?}: {report:#?}"
            );
            assert_eq!(rules(&dataset, MODALITY), []);
        }
        // Another Type 1 attribute of the General Series Module is still required.
        assert_eq!(
            rules(&instance(sop_class, &[]), "(0020,000E)"),
            [(Rule::TypeOneAbsent, "C.7.3.1")]
        );
    }
}

#[test]
fn the_value_of_an_overridden_row_is_still_checked() {
    // Covers: REQ-VAL-0006
    let dataset = instance(
        uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
        &[(tags::MODALITY, "XX")],
    );
    let report = validate(&dataset);
    let found: Vec<Rule> = report
        .findings
        .iter()
        .filter(|finding| finding.path.to_string() == MODALITY)
        .map(|finding| finding.rule)
        .collect();
    assert_eq!(found, [Rule::NotDefinedTerm]);
}

#[test]
fn an_image_of_an_iod_without_the_overriding_module_needs_its_modality() {
    // Covers: REQ-VAL-0003
    assert_eq!(
        rules(&instance(uids::CT_IMAGE_STORAGE, &[]), MODALITY),
        [(Rule::TypeOneAbsent, "C.7.3.1")]
    );
    assert_eq!(
        rules(
            &instance(uids::CT_IMAGE_STORAGE, &[(tags::MODALITY, "")]),
            MODALITY
        ),
        [(Rule::TypeOneEmpty, "C.7.3.1")]
    );
}

#[test]
fn an_encapsulated_document_needs_its_modality() {
    // Covers: REQ-VAL-0003
    // Type 3 in the SC Equipment Module, which the Encapsulated Document Series Module's Type 1
    // overrides (PS3.3 §C.24.1).
    let pdf = uids::ENCAPSULATED_PDF_STORAGE;
    assert_eq!(
        rules(&instance(pdf, &[]), MODALITY),
        [(Rule::TypeOneAbsent, "C.24.1")]
    );
    assert_eq!(
        rules(&instance(pdf, &[(tags::MODALITY, "")]), MODALITY),
        [(Rule::TypeOneEmpty, "C.24.1")]
    );
}

#[test]
fn a_multi_frame_secondary_capture_image_needs_a_pointer_with_more_than_one_frame() {
    // Covers: REQ-VAL-0003
    // Type 1 in the Multi-frame Module, Type 1C in the SC Multi-frame Image Module (PS3.3
    // §C.8.6.3): "Shall be present if Number of Frames is greater than 1, overriding
    // (specializing) the Type 1 requirement on this Attribute in the Multi-frame Module".
    for sop_class in MULTI_FRAME {
        let one = instance(sop_class, &[(tags::NUMBER_OF_FRAMES, "1")]);
        assert_eq!(rules(&one, FRAME_INCREMENT_POINTER), []);

        let mut two = instance(sop_class, &[(tags::NUMBER_OF_FRAMES, "2")]);
        assert_eq!(
            rules(&two, FRAME_INCREMENT_POINTER),
            [(Rule::TypeOneAbsent, "C.8.6.3")]
        );
        two.insert(pointer(false));
        assert_eq!(
            rules(&two, FRAME_INCREMENT_POINTER),
            [(Rule::TypeOneEmpty, "C.8.6.3")]
        );
        two.insert(pointer(true));
        assert_eq!(rules(&two, FRAME_INCREMENT_POINTER), []);

        // Without the number of frames, which is missing itself, the condition is not known.
        let unknown = instance(sop_class, &[]);
        assert_eq!(
            rules(&unknown, FRAME_INCREMENT_POINTER),
            [(Rule::UnverifiedCondition, "C.8.6.3")]
        );
    }
}

#[test]
fn a_pointer_with_one_frame_is_not_allowed_by_the_overridden_row() {
    // Covers: REQ-VAL-0003
    // The Type that counts is 1C, whose condition does not hold (PS3.5 §7.4.2).
    let mut one = instance(MULTI_FRAME[1], &[(tags::NUMBER_OF_FRAMES, "1")]);
    one.insert(pointer(true));
    assert_eq!(
        rules(&one, FRAME_INCREMENT_POINTER),
        [(Rule::PresentConditionFalse, "C.8.6.3")]
    );
}

#[test]
fn a_multi_frame_image_of_another_iod_needs_its_pointer() {
    // Covers: REQ-VAL-0003
    let one = instance(
        uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE,
        &[(tags::NUMBER_OF_FRAMES, "1")],
    );
    assert_eq!(
        rules(&one, FRAME_INCREMENT_POINTER),
        [(Rule::TypeOneAbsent, "C.7.6.6")]
    );
}

/// The presentation states with both the Mask and the Presentation State Mask Modules (PS3.3
/// §A.33.1, §A.33.3, §A.33.8).
const MASKED_STATES: [&str; 3] = [
    uids::GRAYSCALE_SOFTCOPY_PRESENTATION_STATE_STORAGE,
    uids::PSEUDO_COLOR_SOFTCOPY_PRESENTATION_STATE_STORAGE,
    uids::VARIABLE_MODALITY_LUT_SOFTCOPY_PRESENTATION_STATE_STORAGE,
];

#[test]
fn a_viewing_mode_of_a_presentation_state_needs_a_mask() {
    // Covers: REQ-VAL-0003
    // Type 2 in the Mask Module, which the Type 1C of the Presentation State Mask Module overrides
    // (PS3.3 §C.11.13): "Required if Mask Subtraction Sequence (0028,6100) is present."
    let path = "(0028,1090)";
    for sop_class in MASKED_STATES {
        assert_eq!(rules(&instance(sop_class, &[]), path), []);
        let mut state = instance(sop_class, &[(tags::RECOMMENDED_VIEWING_MODE, "SUB")]);
        assert_eq!(
            rules(&state, path),
            [(Rule::PresentConditionFalse, "C.11.13")]
        );
        state.insert(DataElement::sequence(
            tags::MASK_SUBTRACTION_SEQUENCE,
            vec![Dataset::new()],
        ));
        assert_eq!(rules(&state, path), []);
        state.remove(tags::RECOMMENDED_VIEWING_MODE);
        assert_eq!(rules(&state, path), [(Rule::TypeOneAbsent, "C.11.13")]);
    }
}

#[test]
fn the_other_overriding_rows_of_a_presentation_state_forbid_nothing_known() {
    // Covers: REQ-VAL-0003
    // Shutter Presentation Value is allowed by the Bitmap Display Shutter Module's Type 1, which no
    // row overrides; the conditions of the two others are not read (PS3.3 §C.11.12, §C.11.13).
    for sop_class in MASKED_STATES
        .iter()
        .chain(&[uids::COLOR_SOFTCOPY_PRESENTATION_STATE_STORAGE])
    {
        let mut mask = Dataset::new();
        mask.set_u16s(tags::MASK_FRAME_NUMBERS, &[1]).expect("US");
        mask.set_u16s(tags::CONTRAST_FRAME_AVERAGING, &[1])
            .expect("US");
        let mut state = instance(sop_class, &[]);
        state
            .set_u16s(tags::SHUTTER_PRESENTATION_VALUE, &[0])
            .expect("US");
        state
            .set_u16s(tags::SHUTTER_PRESENTATION_COLOR_CIE_LAB_VALUE, &[0, 0, 0])
            .expect("US");
        state.insert(DataElement::sequence(
            tags::MASK_SUBTRACTION_SEQUENCE,
            vec![mask],
        ));
        for path in ["(0018,1622)", "(0018,1624)", "(0028,6100)[0].(0028,6112)"] {
            assert_eq!(rules(&state, path), [], "{sop_class} {path}");
        }
    }
}
