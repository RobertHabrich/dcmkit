//! Enumerated Values and Defined Terms (REQ-VAL-0006; PS3.5 §6.3), as the module and macro tables
//! of PS3.3 give them, on data sets built in memory and validated against an IOD.

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{tags, uids};
use dcmkit_iod::{Iod, iod_for_sop_class};
use dcmkit_object::{DataElement, Dataset};
use dcmkit_validate::{Finding, Rule, Severity, validate, validate_against};
use proptest::prelude::*;

/// The IOD of the storage SOP Class `uid`.
fn iod(uid: &str) -> &'static Iod {
    iod_for_sop_class(uid).expect("a storage SOP Class")
}

/// A data set of the elements `(tag, vr, value)`.
fn dataset(elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    for &(tag, vr, value) in elements {
        dataset.insert(DataElement::bytes(tag, vr, value.to_vec()));
    }
    dataset
}

/// The V04xx findings of validating `dataset` against the IOD of `uid`.
fn enums(uid: &str, dataset: &Dataset<'_>) -> Vec<Finding> {
    validate_against(dataset, iod(uid))
        .findings
        .into_iter()
        .filter(|finding| (400..500).contains(&finding.rule.number()))
        .collect()
}

/// The V04xx findings of the one element `(tag, vr, value)` against the IOD of `uid`.
fn of(uid: &str, tag: Tag, vr: Vr, value: &[u8]) -> Vec<Finding> {
    enums(uid, &dataset(&[(tag, vr, value)]))
}

/// The rules of the V04xx findings of the one element `(tag, vr, value)`, by rule.
fn rules(uid: &str, tag: Tag, vr: Vr, value: &[u8]) -> Vec<Rule> {
    let mut rules: Vec<Rule> = of(uid, tag, vr, value).iter().map(|f| f.rule).collect();
    rules.sort();
    rules
}

/// The one V04xx finding of the one element `(tag, vr, value)`.
fn one(uid: &str, tag: Tag, vr: Vr, value: &[u8]) -> Finding {
    let found = of(uid, tag, vr, value);
    assert_eq!(
        found.len(),
        1,
        "{}: {found:#?}",
        String::from_utf8_lossy(value)
    );
    found.into_iter().next().expect("one")
}

/// Asserts that the element `(tag, vr, value)` has no V04xx finding.
fn fine(uid: &str, tag: Tag, vr: Vr, value: &[u8]) {
    let found = of(uid, tag, vr, value);
    assert!(
        found.is_empty(),
        "{}: {found:#?}",
        String::from_utf8_lossy(value)
    );
}

#[test]
fn the_rules_are_numbered_with_their_severities_and_clauses() {
    // Covers: REQ-VAL-0006, REQ-VAL-0007
    assert_eq!(Rule::NotEnumeratedValue.number(), 401);
    assert_eq!(Rule::NotEnumeratedValue.severity(), Severity::Error);
    assert_eq!(Rule::NotEnumeratedValue.clause(), "PS3.5 §6.3");
    assert_eq!(Rule::NotDefinedTerm.number(), 402);
    assert_eq!(Rule::NotDefinedTerm.severity(), Severity::Warning);
    assert_eq!(Rule::NotDefinedTerm.clause(), "PS3.5 §6.3");
    assert_eq!(Rule::from_number(401), Some(Rule::NotEnumeratedValue));
    assert_eq!(Rule::NotDefinedTerm.to_string(), "V0402");
}

#[test]
fn a_value_outside_the_enumerated_values_is_an_error() {
    // Covers: REQ-VAL-0006
    // Patient's Sex (0010,0040): Enumerated Values M, F, O (PS3.3 Table C.7-1).
    let ct = uids::CT_IMAGE_STORAGE;
    for sex in [&b"M "[..], b"F ", b"O "] {
        fine(ct, tags::PATIENT_SEX, Vr::Cs, sex);
    }
    let finding = one(ct, tags::PATIENT_SEX, Vr::Cs, b"X ");
    assert_eq!(finding.rule, Rule::NotEnumeratedValue);
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.path.to_string(), "(0010,0040)");
    assert_eq!(finding.module.map(|m| m.section), Some("C.7.1.1"));
    assert_eq!(
        finding.message,
        "Patient's Sex (0010,0040): the value \"X\" is none of the Enumerated Values of the \
         Patient Module (PS3.3 §C.7.1.1): M, F, O"
    );
}

#[test]
fn a_value_outside_the_defined_terms_is_a_warning() {
    // Covers: REQ-VAL-0006
    // Modality (0008,0060): Defined Terms of PS3.3 §C.7.3.1.1.1, which the General Series
    // Module refers to; implementers may add to them (PS3.5 §6.3).
    let ct = uids::CT_IMAGE_STORAGE;
    fine(ct, tags::MODALITY, Vr::Cs, b"CT");
    let finding = one(ct, tags::MODALITY, Vr::Cs, b"XX");
    assert_eq!(finding.rule, Rule::NotDefinedTerm);
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.module.map(|m| m.section), Some("C.7.3.1"));
    assert!(
        finding
            .message
            .starts_with("Modality (0008,0060): the value \"XX\" is none of the Defined Terms of the General Series Module (PS3.3 §C.7.3.1): "),
        "{}",
        finding.message
    );
    // The Retired Defined Terms are among the Defined Terms.
    fine(ct, tags::MODALITY, Vr::Cs, b"DS");
}

#[test]
fn each_value_is_checked_against_the_lists_for_its_position() {
    // Covers: REQ-VAL-0006
    // Image Type (0008,0008) in the CT Image IOD: Enumerated Values for Value 1 (ORIGINAL,
    // DERIVED) and Value 2 (PRIMARY, SECONDARY) in the General Image Module (PS3.3
    // §C.7.6.1.1.2), Defined Terms for Value 3 (AXIAL, LOCALIZER) in the CT Image Module
    // (§C.8.2.1.1.1). Value 4 has no list.
    let ct = uids::CT_IMAGE_STORAGE;
    let image_type = |value: &[u8]| rules(ct, tags::IMAGE_TYPE, Vr::Cs, value);
    assert_eq!(image_type(b"ORIGINAL\\PRIMARY\\AXIAL\\ANYTHING"), []);
    assert_eq!(image_type(b"DERIVED\\SECONDARY\\LOCALIZER "), []);
    // AXIAL is no Value 1, ORIGINAL no Value 3.
    assert_eq!(
        image_type(b"AXIAL\\PRIMARY\\ORIGINAL "),
        [Rule::NotEnumeratedValue, Rule::NotDefinedTerm]
    );

    let found = of(ct, tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY\\OTHER ");
    let [finding] = &found[..] else {
        panic!("one finding: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::NotDefinedTerm);
    assert_eq!(finding.module.map(|m| m.section), Some("C.8.2.1"));
    assert_eq!(
        finding.message,
        "Image Type (0008,0008): value 3 \"OTHER\" is none of the Defined Terms for Value 3 of \
         the CT Image Module (PS3.3 §C.8.2.1): AXIAL, LOCALIZER"
    );

    let found = of(ct, tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\TERTIARY ");
    let [finding] = &found[..] else {
        panic!("one finding: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::NotEnumeratedValue);
    assert_eq!(finding.module.map(|m| m.section), Some("C.7.6.1"));
    assert!(
        finding.message.contains(
            "value 2 \"TERTIARY\" is none of the Enumerated Values for Value 2 of the General \
             Image Module"
        ),
        "{}",
        finding.message
    );
}

#[test]
fn an_attribute_several_modules_list_is_checked_against_each() {
    // Covers: REQ-VAL-0006
    // Photometric Interpretation (0028,0004) in the MR Image IOD: Enumerated Values
    // MONOCHROME1, MONOCHROME2 in the MR Image Module (PS3.3 §C.8.3.1.1.3), Defined Terms
    // (MONOCHROME1, …, RGB, …) in the Image Pixel Description Macro (§C.7.6.3.1.2).
    let mr = uids::MR_IMAGE_STORAGE;
    let interpretation = |value: &[u8]| of(mr, tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, value);
    assert_eq!(interpretation(b"MONOCHROME2 "), []);
    // A Defined Term of the macro, none of the MR Image Module's Enumerated Values.
    let found = interpretation(b"RGB ");
    let [finding] = &found[..] else {
        panic!("one finding: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::NotEnumeratedValue);
    assert_eq!(finding.module.map(|m| m.section), Some("C.8.3.1"));
    // None of either.
    let found = interpretation(b"MONOCHROME ");
    let mut rules: Vec<(Rule, &str)> = found
        .iter()
        .map(|f| (f.rule, f.module.map_or("", |m| m.section)))
        .collect();
    rules.sort();
    assert_eq!(
        rules,
        [
            (Rule::NotEnumeratedValue, "C.8.3.1"),
            (Rule::NotDefinedTerm, "C.7.6.3")
        ]
    );
    let macro_finding = found
        .iter()
        .find(|f| f.rule == Rule::NotDefinedTerm)
        .expect("the macro's");
    assert!(
        macro_finding
            .message
            .contains("of the Image Pixel Description Macro (PS3.3 Table C.7-11c)"),
        "{}",
        macro_finding.message
    );
}

#[test]
fn an_element_is_reported_once_per_rule_with_the_number_of_other_values() {
    // Covers: REQ-VAL-0006
    // Scan Options (0018,0022) in the MR Image Module: Defined Terms PER, RG, … (PS3.3 Table
    // C.8-4).
    let mr = uids::MR_IMAGE_STORAGE;
    let finding = one(mr, tags::SCAN_OPTIONS, Vr::Cs, b"PER\\XX\\YY\\FS\\ZZ ");
    assert_eq!(finding.rule, Rule::NotDefinedTerm);
    assert!(
        finding
            .message
            .starts_with("Scan Options (0018,0022): value 2 \"XX\" is none of the Defined Terms"),
        "{}",
        finding.message
    );
    assert!(
        finding.message.ends_with("; and 2 more values"),
        "{}",
        finding.message
    );
    let finding = one(mr, tags::SCAN_OPTIONS, Vr::Cs, b"XX\\YY ");
    assert!(
        finding.message.ends_with("; and 1 more value"),
        "{}",
        finding.message
    );
}

#[test]
fn a_string_is_compared_exactly_without_its_padding() {
    // Covers: REQ-VAL-0006
    // PS3.5 Table 6.2-1: the leading and trailing spaces of a CS are not significant.
    let ct = uids::CT_IMAGE_STORAGE;
    fine(ct, tags::PATIENT_SEX, Vr::Cs, b" M");
    fine(ct, tags::PATIENT_SEX, Vr::Cs, b"  F ");
    fine(ct, tags::PATIENT_SEX, Vr::Cs, b"O\0");
    fine(
        ct,
        tags::IMAGE_TYPE,
        Vr::Cs,
        b" ORIGINAL \\ PRIMARY\\  AXIAL ",
    );
    // So are the leading spaces of an LO or SH (Table 6.2-1: "may be padded with leading
    // and/or trailing spaces"): Rescale Type (0028,1054), LO, Defined Terms OD, HU, … in the
    // Modality LUT Macro (PS3.3 §C.11.1.1.2).
    let cr = uids::COMPUTED_RADIOGRAPHY_IMAGE_STORAGE;
    fine(cr, tags::RESCALE_TYPE, Vr::Lo, b" HU ");
    assert_eq!(
        rules(cr, tags::RESCALE_TYPE, Vr::Lo, b" HUX"),
        [Rule::NotDefinedTerm]
    );
    // Case and inner spaces are significant.
    assert_eq!(
        rules(ct, tags::PATIENT_SEX, Vr::Cs, b"m "),
        [Rule::NotEnumeratedValue]
    );
    assert_eq!(
        rules(ct, tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL PRIMARY"),
        [Rule::NotEnumeratedValue]
    );
}

#[test]
fn empty_values_are_not_checked() {
    // Covers: REQ-VAL-0006
    let ct = uids::CT_IMAGE_STORAGE;
    fine(ct, tags::PATIENT_SEX, Vr::Cs, b"");
    fine(ct, tags::PATIENT_SEX, Vr::Cs, b"  ");
    fine(ct, tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY\\");
    fine(ct, tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\\\AXIAL ");
}

#[test]
fn numbers_are_compared_by_their_value() {
    // Covers: REQ-VAL-0006
    // PS3.5 §6.3: for IS and DS the meaning of the Value counts, not the literal string.
    let dx = uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION;
    // Rescale Slope (0028,1053), DS: Enumerated Value 1 in the DX Image Module (PS3.3 Table
    // C.8-70).
    for slope in [&b"1 "[..], b"1.0 ", b"001 ", b" 1.0E+00", b"+1."] {
        fine(dx, tags::RESCALE_SLOPE, Vr::Ds, slope);
    }
    assert_eq!(
        rules(dx, tags::RESCALE_SLOPE, Vr::Ds, b"1.5 "),
        [Rule::NotEnumeratedValue]
    );
    // A DS that is no number is the value format's business (V0303), not this one's.
    fine(dx, tags::RESCALE_SLOPE, Vr::Ds, b"one ");
    // Pixel Intensity Relationship Sign (0028,1041), SS: Enumerated Values +1, -1.
    fine(
        dx,
        tags::PIXEL_INTENSITY_RELATIONSHIP_SIGN,
        Vr::Ss,
        &(-1i16).to_le_bytes(),
    );
    fine(
        dx,
        tags::PIXEL_INTENSITY_RELATIONSHIP_SIGN,
        Vr::Ss,
        &1i16.to_le_bytes(),
    );
    let finding = one(
        dx,
        tags::PIXEL_INTENSITY_RELATIONSHIP_SIGN,
        Vr::Ss,
        &0i16.to_le_bytes(),
    );
    assert_eq!(finding.rule, Rule::NotEnumeratedValue);
    assert!(
        finding.message.contains("the value 0 is none of the Enumerated Values of the DX Image Module (PS3.3 §C.8.11.3): +1, -1"),
        "{}",
        finding.message
    );

    // Pixel Representation (0028,0103), US: Enumerated Value 0000H in the US Image Module
    // (PS3.3 §C.8.5.6.1.3), written in hexadecimal.
    let us = uids::ULTRASOUND_IMAGE_STORAGE;
    fine(us, tags::PIXEL_REPRESENTATION, Vr::Us, &0u16.to_le_bytes());
    assert_eq!(
        rules(us, tags::PIXEL_REPRESENTATION, Vr::Us, &1u16.to_le_bytes()),
        [Rule::NotEnumeratedValue]
    );
}

#[test]
fn an_element_of_a_vr_the_dictionary_does_not_give_is_not_compared() {
    // Covers: REQ-VAL-0006
    // V0201 reports the VR; its value is not what the lists are about.
    let ct = uids::CT_IMAGE_STORAGE;
    fine(ct, tags::PATIENT_SEX, Vr::Lo, b"X ");
    fine(ct, tags::PATIENT_SEX, Vr::Un, b"X ");
}

#[test]
fn the_items_of_sequences_are_checked_with_their_path() {
    // Covers: REQ-VAL-0006
    // Type of Patient ID (0010,0022) in the items of Other Patient IDs Sequence (0010,1002):
    // Defined Terms TEXT, RFID, BARCODE (PS3.3 Table C.7-1).
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::TYPE_OF_PATIENT_ID,
        Vr::Cs,
        b"BADGE ".to_vec(),
    ));
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::sequence(
        tags::OTHER_PATIENT_I_DS_SEQUENCE,
        vec![Dataset::new(), item],
    ));
    let found = enums(uids::CT_IMAGE_STORAGE, &dataset);
    let [finding] = &found[..] else {
        panic!("one finding: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::NotDefinedTerm);
    assert_eq!(finding.path.to_string(), "(0010,1002)[1]/(0010,0022)");
    assert!(finding.path.get(&dataset).is_some());
}

/// A Comprehensive SR content item of Value Type `value_type` (none if `None`) with Graphic
/// Type (0070,0023) `graphic`, in the content tree of a CONTAINER.
fn scoord_item(value_type: Option<&[u8]>, graphic: &[u8]) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::RELATIONSHIP_TYPE,
        Vr::Cs,
        b"CONTAINS".to_vec(),
    ));
    if let Some(value_type) = value_type {
        item.insert(DataElement::bytes(
            tags::VALUE_TYPE,
            Vr::Cs,
            value_type.to_vec(),
        ));
    }
    item.insert(DataElement::bytes(
        tags::GRAPHIC_TYPE,
        Vr::Cs,
        graphic.to_vec(),
    ));
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::bytes(
        tags::VALUE_TYPE,
        Vr::Cs,
        b"CONTAINER ".to_vec(),
    ));
    dataset.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    dataset
}

#[test]
fn an_sr_content_item_is_checked_against_the_macro_of_its_value_type() {
    // Covers: REQ-VAL-0006
    // The content item of a Comprehensive SR includes the Spatial Coordinates Macro (PS3.3
    // Table C.18.6-1) "if and only if Value Type (0040,A040) is SCOORD", and the 3D Spatial
    // Coordinates Macro (Table C.18.9-1) if it is SCOORD3D (Table C.17-5). CIRCLE is a 2D
    // Graphic Type (0070,0023) only, ELLIPSOID a 3D one only.
    let sr = uids::COMPREHENSIVE_SR_STORAGE;
    assert_eq!(enums(sr, &scoord_item(Some(b"SCOORD"), b"CIRCLE")), []);
    assert_eq!(
        enums(sr, &scoord_item(Some(b"SCOORD3D"), b"ELLIPSOID ")),
        []
    );
    for (value_type, graphic, table) in [
        (&b"SCOORD"[..], &b"ELLIPSOID "[..], "C.18.6-1"),
        (b"SCOORD3D", b"CIRCLE", "C.18.9-1"),
    ] {
        let found = enums(sr, &scoord_item(Some(value_type), graphic));
        let [finding] = &found[..] else {
            panic!("one finding: {found:#?}");
        };
        assert_eq!(finding.rule, Rule::NotEnumeratedValue);
        assert_eq!(finding.path.to_string(), "(0040,A730)[0]/(0070,0023)");
        assert!(finding.message.contains(table), "{}", finding.message);
    }
    // Neither macro applies to a TEXT content item.
    assert_eq!(enums(sr, &scoord_item(Some(b"TEXT"), b"SQUARE")), []);
}

#[test]
fn alternative_macros_of_an_sr_content_item_of_unknown_value_type_accept_a_value_of_either() {
    // Covers: REQ-VAL-0006
    // Without a Value Type (0040,A040), which of the 2D and 3D Spatial Coordinates Macros
    // applies is not known: Graphic Type (0070,0023) is a value of one or the other.
    let sr = uids::COMPREHENSIVE_SR_STORAGE;
    assert_eq!(enums(sr, &scoord_item(None, b"CIRCLE")), []);
    assert_eq!(enums(sr, &scoord_item(None, b"ELLIPSOID ")), []);
    let found = enums(sr, &scoord_item(None, b"SQUARE"));
    let [finding] = &found[..] else {
        panic!("one finding: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::NotEnumeratedValue);
    assert_eq!(finding.path.to_string(), "(0040,A730)[0]/(0070,0023)");
}

#[test]
fn an_optional_module_present_by_shared_attributes_alone_is_not_checked() {
    // Covers: REQ-VAL-0006
    // The Parametric Map IOD has the Floating Point and the Double Floating Point Image Pixel
    // Modules (PS3.3 §C.7.6.24, §C.7.6.25), each Conditional and each with Bits Allocated
    // (0028,0100): Enumerated Value 32 and 64. Double Float Pixel Data (7FE0,0009) makes the
    // second present; the first shares Bits Allocated with it, which says nothing.
    let map = uids::PARAMETRIC_MAP_STORAGE;
    let double = |bits: u16| {
        dataset(&[
            (tags::BITS_ALLOCATED, Vr::Us, &bits.to_le_bytes()),
            (tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od, &[0; 8]),
        ])
    };
    assert_eq!(enums(map, &double(64)), []);
    let found = enums(map, &double(32));
    let [finding] = &found[..] else {
        panic!("one finding: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::NotEnumeratedValue);
    assert_eq!(finding.module.map(|m| m.section), Some("C.7.6.25"));
}

#[test]
fn without_an_iod_nothing_is_checked() {
    // Covers: REQ-VAL-0006
    let dataset = dataset(&[
        (
            tags::SOP_CLASS_UID,
            Vr::Ui,
            b"1.2.826.0.1.3680043.9.9999.2\0",
        ),
        (tags::PATIENT_SEX, Vr::Cs, b"X "),
    ]);
    let report = validate(&dataset);
    assert!(report.iod.is_none());
    assert!(
        report
            .findings
            .iter()
            .all(|f| !(400..500).contains(&f.rule.number())),
        "{:#?}",
        report.findings
    );
}

/// A CS value of one to three uppercase letters or digits.
fn code() -> impl Strategy<Value = String> {
    "[A-Z0-9]{1,3}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(if cfg!(miri) { 2 } else { 64 }))]

    /// A CS value is an Enumerated Value exactly when it is one of the list, whatever spaces
    /// pad it on either side: Patient's Sex (0010,0040), M, F or O.
    #[test]
    fn a_code_is_reported_unless_it_is_a_term(
        value in prop_oneof![Just("M".to_owned()), Just("F".to_owned()), Just("O".to_owned()), code()],
        before in 0usize..3,
        after in 0usize..3,
    ) {
        // Covers: REQ-VAL-0006
        let field = format!("{}{value}{}", " ".repeat(before), " ".repeat(after));
        let found = rules(uids::CT_IMAGE_STORAGE, tags::PATIENT_SEX, Vr::Cs, field.as_bytes());
        if ["M", "F", "O"].contains(&value.as_str()) {
            prop_assert_eq!(found, []);
        } else {
            prop_assert_eq!(found, [Rule::NotEnumeratedValue]);
        }
    }

    /// Each value of Image Type (0008,0008) is checked against the lists of its own position:
    /// the finding of each rule is about the first value that breaches it, and counts the
    /// others.
    #[test]
    fn each_position_has_its_own_lists(
        values in proptest::collection::vec(
            prop_oneof![
                Just("ORIGINAL"), Just("DERIVED"), Just("PRIMARY"), Just("SECONDARY"),
                Just("AXIAL"), Just("LOCALIZER"), Just("OTHER")
            ],
            1..5,
        )
    ) {
        // Covers: REQ-VAL-0006
        let lists: [&[&str]; 3] = [&["ORIGINAL", "DERIVED"], &["PRIMARY", "SECONDARY"], &["AXIAL", "LOCALIZER"]];
        let bad = |rule_positions: std::ops::Range<usize>| -> Vec<usize> {
            values
                .iter()
                .enumerate()
                .filter(|(i, v)| rule_positions.contains(i) && !lists[*i].contains(v))
                .map(|(i, _)| i + 1)
                .collect()
        };
        let enumerated = bad(0..2);
        let defined = bad(2..3);
        let field = values.join("\\");
        let found = of(uids::CT_IMAGE_STORAGE, tags::IMAGE_TYPE, Vr::Cs, field.as_bytes());
        let message = |rule: Rule| found.iter().find(|f| f.rule == rule).map(|f| f.message.clone());
        for (rule, positions) in [(Rule::NotEnumeratedValue, enumerated), (Rule::NotDefinedTerm, defined)] {
            match (positions.first(), message(rule)) {
                (None, None) => {}
                (Some(first), Some(message)) => {
                    let shown = if values.len() > 1 {
                        format!("value {first} ")
                    } else {
                        "the value ".to_owned()
                    };
                    prop_assert!(message.contains(&shown), "{}", message);
                    let more = positions.len() - 1;
                    prop_assert_eq!(message.contains("more value"), more > 0, "{}", message);
                }
                (expected, found) => prop_assert!(false, "{rule}: {expected:?} / {found:?}"),
            }
        }
    }
}

#[test]
fn many_items_are_checked_in_linear_time() {
    // Covers: REQ-VAL-0006
    // The value checks of a module's walk group the elements met in one pass: a sequence of
    // many items, each with an attribute of a value list, takes time in proportion to their
    // number. Grouped pairwise, 200 000 items took minutes; a bound far above the linear time
    // and far below that keeps the test from depending on the machine.
    let count = if cfg!(miri) { 20 } else { 200_000 };
    // Each item complete, so that no presence finding fills the report and stops the walk.
    let item = dataset(&[
        (tags::PATIENT_ID, Vr::Lo, b"ID"),
        (tags::TYPE_OF_PATIENT_ID, Vr::Cs, b"TEXT"),
    ]);
    let mut odd = item.clone();
    let mut items = vec![item; count - 1];
    odd.insert(DataElement::bytes(
        tags::TYPE_OF_PATIENT_ID,
        Vr::Cs,
        b"BADGE".to_vec(),
    ));
    items.push(odd);
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::sequence(
        tags::OTHER_PATIENT_I_DS_SEQUENCE,
        items,
    ));
    let start = std::time::Instant::now();
    let found = enums(uids::CT_IMAGE_STORAGE, &dataset);
    let elapsed = start.elapsed();
    // The walk reached the last item.
    let paths: Vec<String> = found.iter().map(|f| f.path.to_string()).collect();
    assert_eq!(paths, [format!("(0010,1002)[{}]/(0010,0022)", count - 1)]);
    assert!(
        elapsed < std::time::Duration::from_secs(30),
        "{count} items took {elapsed:?}"
    );
}
