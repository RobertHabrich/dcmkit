//! A Type 1C or 2C attribute present where its condition does not hold (V0108, REQ-VAL-0003):
//! "When the specified conditions are not met, Type 1C Data Elements shall not be included in the
//! Data Set unless it is specified that they may be present otherwise" (PS3.5 §7.4.2; §7.4.4 of
//! Type 2C alike), on data sets built in memory.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Finding, Report, Rule, Severity, validate};

/// A data set of the SOP Class `sop_class`, with its SOP Instance UID.
fn instance(sop_class: &str) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::SOP_CLASS_UID, sop_class);
    set(
        &mut dataset,
        tags::SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.453",
    );
    dataset
}

/// Sets `tag` to the string `value`, its values apart at `\`.
fn set(dataset: &mut Dataset<'static>, tag: Tag, value: &str) {
    let values: Vec<&str> = value.split('\\').collect();
    dataset.set_strs(tag, &values).expect("a valid value");
}

/// Sets `tag` to the US `value`.
fn set_us(dataset: &mut Dataset<'static>, tag: Tag, value: u16) {
    dataset.set_u16s(tag, &[value]).expect("US");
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

/// The rules of the presence findings (V01xx) whose path reads `path`.
fn rules_at(report: &Report, path: &str) -> Vec<Rule> {
    at(report, path)
        .iter()
        .map(|finding| finding.rule)
        .collect()
}

/// The paths of the findings of V0108 in `report`.
fn forbidden(report: &Report) -> Vec<String> {
    report
        .findings
        .iter()
        .filter(|finding| finding.rule == Rule::PresentConditionFalse)
        .map(|finding| finding.path.to_string())
        .collect()
}

/// An item of a code sequence.
fn code(value: &str, meaning: &str) -> Dataset<'static> {
    let mut item = Dataset::new();
    set(&mut item, tags::CODE_VALUE, value);
    set(&mut item, tags::CODING_SCHEME_DESIGNATOR, "DCM");
    set(&mut item, tags::CODE_MEANING, meaning);
    item
}

/// An MR image whose Scanning Sequence (0018,0020) is `scanning`, with an Inversion Time
/// (0018,0082).
fn mr(scanning: &str) -> Dataset<'static> {
    let mut dataset = instance(uids::MR_IMAGE_STORAGE);
    set(&mut dataset, tags::SCANNING_SEQUENCE, scanning);
    set(&mut dataset, tags::INVERSION_TIME, "300");
    dataset
}

#[test]
fn a_type_2c_attribute_present_where_its_condition_does_not_hold_is_an_error() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    // PS3.5 §7.4.4's own example: Inversion Time (0018,0082), Type 2C in the MR Image Module,
    // "Required if Scanning Sequence (0018,0020) has Values of IR." (PS3.3 Table C.8-4).
    let report = validate(&mr("SE"));
    let found = at(&report, "(0018,0082)");
    let [finding] = &found[..] else {
        panic!("one finding about Inversion Time: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::PresentConditionFalse);
    assert_eq!(finding.rule.to_string(), "V0108");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.5 §7.4.2, §7.4.4");
    assert_eq!(finding.module.map(|module| module.section), Some("C.8.3.1"));
    assert_eq!(
        finding.message,
        "Inversion Time (0018,0082), Type 2C in the MR Image Module, is present, but its \
         condition does not hold: Required if Scanning Sequence (0018,0020) has Values of IR.; a \
         Type 2C attribute whose condition is not met shall not be included (PS3.5 §7.4.4)"
    );
    // Inversion recovery, alone or among others: allowed, and required.
    for scanning in ["IR", "SE\\IR"] {
        assert_eq!(rules_at(&validate(&mr(scanning)), "(0018,0082)"), []);
    }
    // A Scanning Sequence not read: not known, no finding.
    let mut unknown = mr("SE");
    unknown.insert(DataElement::bytes(
        tags::SCANNING_SEQUENCE,
        Vr::Cs,
        b"se".to_vec(),
    ));
    assert_eq!(rules_at(&validate(&unknown), "(0018,0082)"), []);
}

/// A Secondary Capture image with a Modality LUT Sequence (0028,3000) of one item, and Rescale
/// Intercept (0028,1052) of the value `intercept`.
fn modality_lut(intercept: &[u8]) -> Report {
    let mut lut = Dataset::new();
    lut.set_u16s(tags::LUT_DESCRIPTOR, &[2, 0, 16]).expect("US");
    set(&mut lut, tags::MODALITY_LUT_TYPE, "US");
    lut.set_u16s(tags::LUT_DATA, &[0, 1]).expect("US");
    let mut dataset = instance(uids::SECONDARY_CAPTURE_IMAGE_STORAGE);
    dataset.insert(DataElement::sequence(
        tags::MODALITY_LUT_SEQUENCE,
        vec![lut],
    ));
    dataset.insert(DataElement::bytes(
        tags::RESCALE_INTERCEPT,
        Vr::Ds,
        intercept.to_vec(),
    ));
    validate(&dataset)
}

#[test]
fn a_type_1c_attribute_that_shall_not_be_present_otherwise_is_an_error() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.11-1 (Modality LUT Module): Rescale Intercept (0028,1052), Type 1C,
    // "Required if Modality LUT Sequence (0028,3000) is not present. Shall not be present
    // otherwise."
    let report = modality_lut(b"0 ");
    assert_eq!(
        rules_at(&report, "(0028,1052)"),
        [Rule::PresentConditionFalse]
    );
    let finding = at(&report, "(0028,1052)")[0];
    assert!(
        finding
            .message
            .contains("Type 1C in the Modality LUT Module")
            && finding
                .message
                .ends_with("shall not be included (PS3.5 §7.4.2)"),
        "{}",
        finding.message
    );
    // Empty as well: it should not be there at all, which is the finding, not its lack of a
    // value.
    assert_eq!(
        rules_at(&modality_lut(b""), "(0028,1052)"),
        [Rule::PresentConditionFalse]
    );
}

#[test]
fn an_attribute_that_may_be_present_otherwise_is_no_finding() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.23.1-1 (Hanging Protocol Definition Module), in an item of Hanging Protocol
    // Definition Sequence (0072,000C): Modality (0008,0060), Type 1C, "Required if Anatomic
    // Region Sequence (0008,2218) is not present. May be present otherwise."
    let mut item = Dataset::new();
    set(&mut item, tags::MODALITY, "CT");
    item.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![code("113681", "Phantom")],
    ));
    let mut dataset = instance(uids::HANGING_PROTOCOL_STORAGE);
    dataset.insert(DataElement::sequence(
        tags::HANGING_PROTOCOL_DEFINITION_SEQUENCE,
        vec![item],
    ));
    let report = validate(&dataset);
    assert_eq!(rules_at(&report, "(0072,000C)[0].(0008,0060)"), []);
    assert_eq!(forbidden(&report), Vec::<String>::new());
}

#[test]
fn an_attribute_whose_condition_is_not_read_is_no_finding() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.7-1 (Patient Module): Patient Breed Code Sequence (0010,2293), Type 2C,
    // "Required if the Patient is a non-human organism.", which the validator does not read.
    let mut dataset = mr("SE\\IR");
    dataset.insert(DataElement::sequence(
        tags::PATIENT_BREED_CODE_SEQUENCE,
        vec![code("109002", "Breed")],
    ));
    let report = validate(&dataset);
    assert_eq!(rules_at(&report, "(0010,2293)"), []);
    assert_eq!(forbidden(&report), Vec::<String>::new());
}

#[test]
fn either_one_or_both_allows_both() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.10-5 (Graphic Annotation Module): Text Object Sequence (0070,0008) and
    // Graphic Object Sequence (0070,0009), Type 1C, "Either one or both of … are required.": the
    // condition of each is false where the other is present, but both may be.
    let mut annotation = Dataset::new();
    set(&mut annotation, tags::GRAPHIC_LAYER, "LAYER");
    annotation.insert(DataElement::sequence(
        tags::TEXT_OBJECT_SEQUENCE,
        vec![Dataset::new()],
    ));
    annotation.insert(DataElement::sequence(
        tags::GRAPHIC_OBJECT_SEQUENCE,
        vec![Dataset::new()],
    ));
    let mut dataset = instance(uids::GRAYSCALE_SOFTCOPY_PRESENTATION_STATE_STORAGE);
    dataset.insert(DataElement::sequence(
        tags::GRAPHIC_ANNOTATION_SEQUENCE,
        vec![annotation],
    ));
    let report = validate(&dataset);
    for path in ["(0070,0001)[0].(0070,0008)", "(0070,0001)[0].(0070,0009)"] {
        assert_eq!(rules_at(&report, path), [], "{path}");
    }
    assert_eq!(forbidden(&report), Vec::<String>::new());
}

/// An Ophthalmic Photography 8 Bit image of Image Type ORIGINAL with a Source Image Sequence
/// (0008,2112), and a Derivation Description (0008,2111) if `described`.
fn ophthalmic(described: bool) -> Report {
    let mut source = Dataset::new();
    set(
        &mut source,
        tags::REFERENCED_SOP_CLASS_UID,
        uids::OPHTHALMIC_PHOTOGRAPHY8_BIT_IMAGE_STORAGE,
    );
    set(
        &mut source,
        tags::REFERENCED_SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.454",
    );
    let mut dataset = instance(uids::OPHTHALMIC_PHOTOGRAPHY8_BIT_IMAGE_STORAGE);
    set(&mut dataset, tags::IMAGE_TYPE, "ORIGINAL\\PRIMARY");
    dataset.insert(DataElement::sequence(
        tags::SOURCE_IMAGE_SEQUENCE,
        vec![source],
    ));
    if described {
        set(&mut dataset, tags::DERIVATION_DESCRIPTION, "none");
    }
    validate(&dataset)
}

#[test]
fn an_attribute_another_row_allows_is_no_finding() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table A.41-1 (Ophthalmic Photography 8 Bit Image IOD): Source Image Sequence
    // (0008,2112) is Type 2C in the Ophthalmic Photography Image Module (M, Table C.8-158),
    // "Required if Image Type (0008,0008) Value 1 is DERIVED.", and Type 3 in the General
    // Reference Module (U, Table C.12-10). The first forbids it to an ORIGINAL image, the second
    // allows it: the most permissive row wins, of a module present or not. Without anything
    // else of the General Reference Module, the sequence may be what the module is there for.
    for described in [false, true] {
        let report = ophthalmic(described);
        assert_eq!(rules_at(&report, "(0008,2112)"), [], "{described}");
        assert_eq!(forbidden(&report), Vec::<String>::new(), "{described}");
    }
}

#[test]
fn an_attribute_every_row_forbids_is_reported_once() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table A.32.1-1 (VL Endoscopic Image IOD): Planar Configuration (0028,0006) is Type
    // 1C in the Image Pixel Module and in the VL Image Module, each "Required if Samples per
    // Pixel (0028,0002) has a Value greater than 1."
    let mut dataset = instance(uids::VL_ENDOSCOPIC_IMAGE_STORAGE);
    set_us(&mut dataset, tags::SAMPLES_PER_PIXEL, 1);
    set_us(&mut dataset, tags::PLANAR_CONFIGURATION, 0);
    let report = validate(&dataset);
    assert_eq!(forbidden(&report), ["(0028,0006)"]);
    // Three samples: required by both.
    set_us(&mut dataset, tags::SAMPLES_PER_PIXEL, 3);
    assert_eq!(forbidden(&validate(&dataset)), Vec::<String>::new());
}

#[test]
fn an_attribute_of_a_sequence_item_is_checked_in_its_item() {
    // Covers: REQ-VAL-0003
    // The Icon Image Sequence (0088,0200) of the General Image Module (PS3.3 Table C.7-9) is of
    // the Image Pixel Macro (Table C.7-11b): its Planar Configuration (0028,0006) is read on the
    // item's Samples per Pixel (0028,0002), not the image's.
    let icon = |samples: u16| {
        let mut item = Dataset::new();
        set_us(&mut item, tags::SAMPLES_PER_PIXEL, samples);
        set_us(&mut item, tags::PLANAR_CONFIGURATION, 0);
        let mut dataset = mr("SE\\IR");
        set_us(&mut dataset, tags::SAMPLES_PER_PIXEL, 3);
        dataset.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![item]));
        validate(&dataset)
    };
    let gray = icon(1);
    let path = "(0088,0200)[0].(0028,0006)";
    assert_eq!(rules_at(&gray, path), [Rule::PresentConditionFalse]);
    assert_eq!(rules_at(&icon(3), path), []);
}

#[test]
fn an_attribute_under_a_macro_of_unknown_condition_is_checked_by_its_own() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.17-5 includes the Numeric Measurement Macro (Table C.18.1-1) "if and only if
    // Value Type (0040,A040) is NUM": a content item without a Value Type leaves that unknown.
    // The macro's Numeric Value Qualifier Code Sequence (0040,A301), Type 1C, "Required if
    // Measured Value Sequence (0040,A300) is empty.", present beside a Measured Value Sequence
    // with an item, is forbidden by its own condition all the same.
    let mut measured = Dataset::new();
    set(&mut measured, tags::NUMERIC_VALUE, "1");
    measured.insert(DataElement::sequence(
        tags::MEASUREMENT_UNITS_CODE_SEQUENCE,
        vec![code("mm", "millimeter")],
    ));
    let mut item = Dataset::new();
    set(&mut item, tags::RELATIONSHIP_TYPE, "CONTAINS");
    item.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![code("121206", "Distance")],
    ));
    item.insert(DataElement::sequence(
        tags::MEASURED_VALUE_SEQUENCE,
        vec![measured],
    ));
    item.insert(DataElement::sequence(
        tags::NUMERIC_VALUE_QUALIFIER_CODE_SEQUENCE,
        vec![code("114006", "Measurement failure")],
    ));
    let mut dataset = instance(uids::COMPREHENSIVE_SR_STORAGE);
    set(&mut dataset, tags::VALUE_TYPE, "CONTAINER");
    dataset.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    let report = validate(&dataset);
    assert_eq!(
        rules_at(&report, "(0040,A730)[0].(0040,A301)"),
        [Rule::PresentConditionFalse]
    );
}

/// An X-Ray Angiographic image whose Table Motion (0018,1134) is `motion`, with a Table Vertical
/// Increment (0018,1135).
fn table(motion: &[u8]) -> Report {
    let mut dataset = instance(uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE);
    dataset.insert(DataElement::bytes(
        tags::TABLE_MOTION,
        Vr::Cs,
        motion.to_vec(),
    ));
    set(&mut dataset, tags::TABLE_VERTICAL_INCREMENT, "0");
    validate(&dataset)
}

#[test]
fn a_condition_on_a_value_not_known_forbids_nothing() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-29 (X-Ray Table Module): Table Vertical Increment (0018,1135), Type 2C,
    // "Required if Table Motion is DYNAMIC.", Table Motion (0018,1134) being Type 2. Empty, its
    // value is unknown (PS3.5 §7.4.3): it may be DYNAMIC, so the increment is no finding.
    assert_eq!(rules_at(&table(b""), "(0018,1135)"), []);
    assert_eq!(forbidden(&table(b"")), Vec::<String>::new());
    assert_eq!(
        rules_at(&table(b"STATIC"), "(0018,1135)"),
        [Rule::PresentConditionFalse]
    );
    assert_eq!(rules_at(&table(b"DYNAMIC "), "(0018,1135)"), []);

    // An empty Scanning Sequence (0018,0020), Type 1 in the MR Image Module, is a finding of its
    // own, and says nothing of the Inversion Time (0018,0082) that the condition reads on it.
    let mut empty = mr("SE");
    empty.insert(DataElement::bytes(
        tags::SCANNING_SEQUENCE,
        Vr::Cs,
        Vec::new(),
    ));
    let report = validate(&empty);
    assert_eq!(rules_at(&report, "(0018,0020)"), [Rule::TypeOneEmpty]);
    assert_eq!(rules_at(&report, "(0018,0082)"), []);
    assert_eq!(forbidden(&report), Vec::<String>::new());
}

/// An RT Dose whose Dose Summation Type (3004,000A) is `summation`, with a Plan Overview Sequence
/// (300C,0116) if `overview`.
fn dose(summation: &str, overview: bool) -> Report {
    let mut dataset = instance(uids::RT_DOSE_STORAGE);
    dataset.insert(DataElement::bytes(
        tags::DOSE_SUMMATION_TYPE,
        Vr::Cs,
        summation.as_bytes().to_vec(),
    ));
    if overview {
        let mut item = Dataset::new();
        set_us(&mut item, tags::PLAN_OVERVIEW_INDEX, 1);
        dataset.insert(DataElement::sequence(
            tags::PLAN_OVERVIEW_SEQUENCE,
            vec![item],
        ));
    }
    validate(&dataset)
}

#[test]
fn an_attribute_that_may_be_present_if_is_an_error_where_neither_condition_holds() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-39 (RT Dose Module): Plan Overview Sequence (300C,0116), Type 1C, "Required
    // if Dose Summation Type (3004,000A) is PLAN_OVERVIEW. May be present if Dose Summation Type
    // (3004,000A) is PLAN, MULTI_PLAN or RECORD."
    let path = "(300C,0116)";
    for (summation, absent, present) in [
        ("PLAN_OVERVIEW", &[Rule::TypeOneAbsent][..], &[][..]),
        ("MULTI_PLAN", &[], &[]),
        ("BEAM", &[], &[Rule::PresentConditionFalse]),
        // Not known: an unverified condition, and no ban.
        ("beam", &[Rule::UnverifiedCondition], &[]),
    ] {
        assert_eq!(rules_at(&dose(summation, false), path), absent);
        assert_eq!(rules_at(&dose(summation, true), path), present);
    }
}

#[test]
fn a_block_or_compensator_is_checked_by_its_material() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-50 (RT Beams Module), in the items of Block Sequence (300A,00F4): Block
    // Transmission (300A,0102), Type 2C, "Required if Material ID (300A,00E1) is zero length. May
    // be present if Material ID (300A,00E1) is non-zero length.", and Block Thickness
    // (300A,0100), the other way round; and of Compensator Sequence (300A,00E3): Source to
    // Compensator Distance (300A,02E2), Type 1C, "Required if Material ID (300A,00E1) is non-zero
    // length, and Compensator Mounting Position (300A,02E1) is DOUBLE_SIDED. May be present if
    // Material ID (300A,00E1) is zero length and Compensator Mounting Position (300A,02E1) is
    // DOUBLE_SIDED."
    let plan = |sequence: Tag, material: &[u8], others: &[(Tag, Vr, &[u8])]| {
        let mut item = Dataset::new();
        item.insert(DataElement::bytes(
            tags::MATERIAL_ID,
            Vr::Sh,
            material.to_vec(),
        ));
        for &(tag, vr, value) in others {
            item.insert(DataElement::bytes(tag, vr, value.to_vec()));
        }
        let mut beam = Dataset::new();
        beam.insert(DataElement::sequence(sequence, vec![item]));
        let mut dataset = instance(uids::RT_PLAN_STORAGE);
        dataset.insert(DataElement::sequence(tags::BEAM_SEQUENCE, vec![beam]));
        validate(&dataset)
    };
    let transmission = "(300A,00B0)[0].(300A,00F4)[0].(300A,0102)";
    let thickness = "(300A,00B0)[0].(300A,00F4)[0].(300A,0100)";
    for (material, missing, optional) in [
        (&b""[..], transmission, thickness),
        (b"Lead", thickness, transmission),
    ] {
        let bare = plan(tags::BLOCK_SEQUENCE, material, &[]);
        assert_eq!(rules_at(&bare, missing), [Rule::TypeTwoAbsent]);
        assert_eq!(rules_at(&bare, optional), []);
        // Both may be there, whatever the material.
        let both = plan(
            tags::BLOCK_SEQUENCE,
            material,
            &[
                (tags::BLOCK_THICKNESS, Vr::Ds, b"10"),
                (tags::BLOCK_TRANSMISSION, Vr::Ds, b"0.1 "),
            ],
        );
        assert_eq!(rules_at(&both, missing), []);
        assert_eq!(rules_at(&both, optional), []);
    }

    let distance = "(300A,00B0)[0].(300A,00E3)[0].(300A,02E2)";
    let compensator = |material: &[u8], position: &[u8], stated: bool| {
        let others: [(Tag, Vr, &[u8]); 2] = [
            (tags::COMPENSATOR_MOUNTING_POSITION, Vr::Cs, position),
            (tags::SOURCE_TO_COMPENSATOR_DISTANCE, Vr::Ds, b"500 "),
        ];
        let others = if stated { &others[..] } else { &others[..1] };
        let report = plan(tags::COMPENSATOR_SEQUENCE, material, others);
        rules_at(&report, distance)
    };
    assert_eq!(
        compensator(b"Lead", b"DOUBLE_SIDED", false),
        [Rule::TypeOneAbsent]
    );
    assert_eq!(compensator(b"Lead", b"DOUBLE_SIDED", true), []);
    assert_eq!(compensator(b"", b"DOUBLE_SIDED", false), []);
    assert_eq!(compensator(b"", b"DOUBLE_SIDED", true), []);
    for material in [&b""[..], b"Lead"] {
        assert_eq!(compensator(material, b"SOURCE_SIDE ", false), []);
        assert_eq!(
            compensator(material, b"SOURCE_SIDE ", true),
            [Rule::PresentConditionFalse]
        );
        // The position empty, it may be any (PS3.5 §7.4.3).
        assert_eq!(compensator(material, b"", true), []);
    }
}

#[test]
fn an_attribute_that_otherwise_may_be_present_if_is_an_error_where_neither_condition_holds() {
    // Covers: REQ-VAL-0003
    // PS3.3 §C.8.14.2 (MR Spectroscopy Pulse Sequence Module): Coverage of k-Space (0018,9094),
    // Type 1C, "Required if Image Type (0008,0008) Value 1 is ORIGINAL or MIXED and MR
    // Spectroscopy Acquisition Type (0018,9200) equals VOLUME. Otherwise may be present if Image
    // Type (0008,0008) Value 1 is DERIVED and MR Spectroscopy Acquisition Type (0018,9200) equals
    // VOLUME."
    let spectroscopy = |image: &str, acquisition: &str, coverage: bool| {
        let mut dataset = instance(uids::MR_SPECTROSCOPY_STORAGE);
        set(&mut dataset, tags::IMAGE_TYPE, image);
        dataset.insert(DataElement::bytes(
            tags::MR_SPECTROSCOPY_ACQUISITION_TYPE,
            Vr::Cs,
            acquisition.as_bytes().to_vec(),
        ));
        if coverage {
            set(&mut dataset, tags::COVERAGE_OF_K_SPACE, "WEIGHTED");
        }
        rules_at(&validate(&dataset), "(0018,9094)")
    };
    let original = "ORIGINAL\\PRIMARY\\SPECTROSCOPY\\NONE";
    let derived = "DERIVED\\PRIMARY\\SPECTROSCOPY\\NONE";
    for (image, acquisition, absent, present) in [
        (original, "VOLUME", &[Rule::TypeOneAbsent][..], &[][..]),
        (derived, "VOLUME", &[], &[]),
        (original, "PLANE", &[], &[Rule::PresentConditionFalse]),
        (derived, "PLANE", &[], &[Rule::PresentConditionFalse]),
        // No code, so not known: an unverified condition of an original, and no ban.
        (original, "volume", &[Rule::UnverifiedCondition], &[]),
        (derived, "volume", &[], &[]),
    ] {
        assert_eq!(spectroscopy(image, acquisition, false), absent);
        assert_eq!(spectroscopy(image, acquisition, true), present);
    }
}

#[test]
fn a_pixel_padding_value_is_checked_by_the_pixel_data_and_the_range_limit() {
    // Covers: REQ-VAL-0003
    // PS3.3 §C.7.5.1 (General Equipment Module): Pixel Padding Value (0028,0120), Type 1C,
    // "Required if Pixel Padding Range Limit (0028,0121) is present and either Pixel Data
    // (7FE0,0010) or Pixel Data Provider URL (0028,7FE0) is present. May be present otherwise only
    // if Pixel Data (7FE0,0010) or Pixel Data Provider URL (0028,7FE0) is present."
    let image = |range: bool, pixels: bool, padding: bool| {
        let mut dataset = instance(uids::CT_IMAGE_STORAGE);
        for (stated, tag) in [
            (range, tags::PIXEL_PADDING_RANGE_LIMIT),
            (padding, tags::PIXEL_PADDING_VALUE),
        ] {
            if stated {
                set_us(&mut dataset, tag, 0);
            }
        }
        if pixels {
            dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0, 0]));
        }
        rules_at(&validate(&dataset), "(0028,0120)")
    };
    assert_eq!(image(true, true, false), [Rule::TypeOneAbsent]);
    assert_eq!(image(true, true, true), []);
    assert_eq!(image(false, true, false), []);
    assert_eq!(image(false, true, true), []);
    for range in [false, true] {
        assert_eq!(image(range, false, false), []);
        assert_eq!(image(range, false, true), [Rule::PresentConditionFalse]);
    }
}
