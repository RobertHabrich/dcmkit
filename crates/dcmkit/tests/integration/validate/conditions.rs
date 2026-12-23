//! The conditions of macro inclusions (PS3.3 §5.4, [`dcmkit::iod::Inclusion::condition`]) on data
//! sets built in memory: a macro whose condition holds is checked, one whose condition does not
//! is skipped, and one whose condition is not known has its absent attributes reported as
//! unverified conditions (REQ-VAL-0003).

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Finding, Report, Rule, Severity, validate};

/// Sets `tag` to the string `value`.
fn set(dataset: &mut Dataset<'static>, tag: Tag, value: &str) {
    dataset.set_str(tag, value).expect("a valid value");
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

/// The presence findings (V01xx) whose path starts `prefix`.
fn under<'r>(report: &'r Report, prefix: &str) -> Vec<&'r Finding> {
    report
        .findings
        .iter()
        .filter(|finding| (100..200).contains(&finding.rule.number()))
        .filter(|finding| finding.path.to_string().starts_with(prefix))
        .collect()
}

/// A Comprehensive SR document whose root CONTAINER holds `item` in its Content Sequence.
fn sr(item: Dataset<'static>) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::COMPREHENSIVE_SR_STORAGE,
    );
    set(&mut dataset, tags::VALUE_TYPE, "CONTAINER");
    dataset.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    dataset
}

/// A content item related by CONTAINS, of Value Type `value_type` if any, with a Concept Name.
fn content_item(value_type: Option<&str>) -> Dataset<'static> {
    let mut item = Dataset::new();
    set(&mut item, tags::RELATIONSHIP_TYPE, "CONTAINS");
    if let Some(value_type) = value_type {
        set(&mut item, tags::VALUE_TYPE, value_type);
    }
    let mut name = Dataset::new();
    set(&mut name, tags::CODE_VALUE, "121071");
    set(&mut name, tags::CODING_SCHEME_DESIGNATOR, "DCM");
    set(&mut name, tags::CODE_MEANING, "Finding");
    item.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![name],
    ));
    item
}

#[test]
fn a_code_content_item_is_checked_against_the_code_macro_only() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.17-5: "Include Table C.18.2-1 … if and only if Value Type (0040,A040) is
    // CODE.", and Table C.18.1-1 (Measured Value Sequence (0040,A300), Type 2) if it is NUM.
    let report = validate(&sr(content_item(Some("CODE"))));
    let code = at(&report, "(0040,A730)[0].(0040,A168)");
    let [code] = &code[..] else {
        panic!("one finding about Concept Code Sequence: {code:#?}");
    };
    assert_eq!(code.rule, Rule::TypeOneAbsent);
    assert_eq!(code.severity, Severity::Error);
    assert_eq!(
        at(&report, "(0040,A730)[0].(0040,A300)"),
        Vec::<&Finding>::new()
    );
    // The macros of the other value types give nothing either: the only error in the item is
    // Concept Code Sequence's. (The Type 1C attributes of the Document Content Macro itself,
    // whose conditions are not evaluated, are unverified conditions.)
    let errors: Vec<&Finding> = under(&report, "(0040,A730)[0].")
        .into_iter()
        .filter(|f| f.severity >= Severity::Warning)
        .collect();
    assert_eq!(errors.len(), 1, "{errors:#?}");

    // A NUM content item, the other way round.
    let report = validate(&sr(content_item(Some("NUM"))));
    assert_eq!(
        at(&report, "(0040,A730)[0].(0040,A168)"),
        Vec::<&Finding>::new()
    );
    let measured = at(&report, "(0040,A730)[0].(0040,A300)");
    assert_eq!(
        measured.iter().map(|f| f.rule).collect::<Vec<_>>(),
        [Rule::TypeTwoAbsent]
    );
}

#[test]
fn a_by_value_content_item_is_checked_against_the_content_macro() {
    // Covers: REQ-VAL-0003
    // The Document Content Macro (Table C.17-5) is included in a content item by-value, one
    // without Referenced Content Item Identifier (0040,DB73) (Table C.17-6): its own rows are
    // checked, Value Type (0040,A040) as Type 1.
    let mut item = Dataset::new();
    set(&mut item, tags::RELATIONSHIP_TYPE, "CONTAINS");
    let report = validate(&sr(item));
    let value_type = at(&report, "(0040,A730)[0].(0040,A040)");
    assert_eq!(
        value_type.iter().map(|f| f.rule).collect::<Vec<_>>(),
        [Rule::TypeOneAbsent]
    );
}

#[test]
fn a_by_reference_content_item_is_not_checked_against_the_content_macro() {
    // Covers: REQ-VAL-0003
    // Table C.17-6 includes itself and Table C.17-5 "if the Target Content Item is included
    // by-value"; a by-reference item has Referenced Content Item Identifier (0040,DB73), "Required
    // if the Target Content Item is denoted by-reference", and no Value Type.
    let mut item = Dataset::new();
    set(&mut item, tags::RELATIONSHIP_TYPE, "INFERRED FROM");
    item.insert(DataElement::bytes(
        tags::REFERENCED_CONTENT_ITEM_IDENTIFIER,
        Vr::Ul,
        [1, 0, 0, 0, 1, 0, 0, 0].to_vec(),
    ));
    let report = validate(&sr(item));
    assert_eq!(
        under(&report, "(0040,A730)[0]."),
        Vec::<&Finding>::new(),
        "no Value Type, Concept Name or value-type attributes are required"
    );
}

#[test]
fn a_content_item_of_unknown_value_type_has_unverified_conditions() {
    // Covers: REQ-VAL-0003
    // Without a Value Type (0040,A040), whether a value-type macro applies is not known: its
    // absent attributes are unverified conditions, quoting the inclusion's condition.
    let report = validate(&sr(content_item(None)));
    assert_eq!(
        at(&report, "(0040,A730)[0].(0040,A040)")
            .iter()
            .map(|f| f.rule)
            .collect::<Vec<_>>(),
        [Rule::TypeOneAbsent]
    );
    for (path, condition) in [
        (
            "(0040,A730)[0].(0040,A168)",
            "if and only if Value Type (0040,A040) is CODE.",
        ),
        (
            "(0040,A730)[0].(0040,A300)",
            "if and only if Value Type (0040,A040) is NUM.",
        ),
    ] {
        let found = at(&report, path);
        let [finding] = &found[..] else {
            panic!("one finding at {path}: {found:#?}");
        };
        assert_eq!(finding.rule, Rule::UnverifiedCondition);
        assert_eq!(finding.severity, Severity::Info);
        assert!(finding.message.contains(condition), "{}", finding.message);
        assert!(
            finding.message.contains("PS3.3 Table C.18."),
            "{}",
            finding.message
        );
    }
    // A Type 1C attribute of such a macro quotes its own condition too.
    let qualifier = at(&report, "(0040,A730)[0].(0040,A301)");
    let [qualifier] = &qualifier[..] else {
        panic!("one finding: {qualifier:#?}");
    };
    assert_eq!(qualifier.rule, Rule::UnverifiedCondition);
    assert!(
        qualifier
            .message
            .contains("Required if Measured Value Sequence (0040,A300) is empty."),
        "{}",
        qualifier.message
    );
}

#[test]
fn a_present_attribute_under_an_unknown_condition_is_checked() {
    // Covers: REQ-VAL-0003
    // Present, a Type 1 attribute of a macro whose condition is not known needs a value all
    // the same (PS3.5 §7.4.1), and the items of a sequence that is there are checked.
    let mut item = content_item(None);
    item.insert(DataElement::sequence(
        tags::CONCEPT_CODE_SEQUENCE,
        vec![Dataset::new()],
    ));
    let report = validate(&sr(item));
    assert_eq!(
        at(&report, "(0040,A730)[0].(0040,A168)"),
        Vec::<&Finding>::new()
    );
    assert_eq!(
        at(&report, "(0040,A730)[0].(0040,A168)[0].(0008,0104)")
            .iter()
            .map(|f| f.rule)
            .collect::<Vec<_>>(),
        [Rule::TypeOneAbsent],
        "Code Meaning, Type 1 in the Code Sequence Macro"
    );

    let mut item = content_item(None);
    item.insert(DataElement::sequence(
        tags::CONCEPT_CODE_SEQUENCE,
        Vec::new(),
    ));
    let report = validate(&sr(item));
    assert_eq!(
        at(&report, "(0040,A730)[0].(0040,A168)")
            .iter()
            .map(|f| f.rule)
            .collect::<Vec<_>>(),
        [Rule::TypeOneEmpty]
    );
}

/// A Grayscale Softcopy Presentation State with one compound graphic, a rectangle, Graphic
/// Filled (0070,0024) `filled` if any, with a Fill Style Sequence (0070,0233) of one empty item.
fn presentation_state(filled: Option<&str>) -> Dataset<'static> {
    let mut object = Dataset::new();
    set(&mut object, tags::COMPOUND_GRAPHIC_UNITS, "PIXEL");
    set(&mut object, tags::COMPOUND_GRAPHIC_TYPE, "RECTANGLE");
    if let Some(filled) = filled {
        set(&mut object, tags::GRAPHIC_FILLED, filled);
    }
    object.insert(DataElement::sequence(
        tags::FILL_STYLE_SEQUENCE,
        vec![Dataset::new()],
    ));
    let mut annotation = Dataset::new();
    set(&mut annotation, tags::GRAPHIC_LAYER, "LAYER");
    annotation.insert(DataElement::sequence(
        tags::COMPOUND_GRAPHIC_SEQUENCE,
        vec![object],
    ));
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::GRAYSCALE_SOFTCOPY_PRESENTATION_STATE_STORAGE,
    );
    dataset.insert(DataElement::sequence(
        tags::GRAPHIC_ANNOTATION_SEQUENCE,
        vec![annotation],
    ));
    dataset
}

#[test]
fn the_fill_style_macro_is_checked_if_the_graphic_is_filled() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.10-5 includes the Fill Style Sequence Macro (Table C.10-5c) in an item of
    // Compound Graphic Sequence (0070,0209): "Required if Graphic Filled (0070,0024) equals Y."
    let fill = "(0070,0001)[0].(0070,0209)[0].(0070,0233)[0].";
    let filled = validate(&presentation_state(Some("Y")));
    let rules: Vec<Rule> = under(&filled, fill).iter().map(|f| f.rule).collect();
    assert!(rules.contains(&Rule::TypeOneAbsent), "{rules:?}");
    assert!(
        rules
            .iter()
            .all(|rule| matches!(rule, Rule::TypeOneAbsent | Rule::UnverifiedCondition)),
        "{rules:?}"
    );

    // Not filled: the macro does not apply, and is not checked.
    let unfilled = validate(&presentation_state(Some("N")));
    assert_eq!(under(&unfilled, fill), Vec::<&Finding>::new());
}

#[test]
fn an_image_without_rows_is_an_error_through_the_image_pixel_description_macro() {
    // Covers: REQ-VAL-0003
    // The Image Pixel Module (Table C.7-11a) includes the Image Pixel Description Macro (Table
    // C.7-11c, Rows (0028,0010) Type 1) unless the IOD is STOW-RS metadata with its bulk pixel
    // data apart, which a data set validated here never is: a policy of the validator.
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE);
    let report = validate(&dataset);
    for path in ["(0028,0010)", "(0028,0011)", "(0028,0002)"] {
        let found = at(&report, path);
        assert_eq!(
            found.iter().map(|f| f.rule).collect::<Vec<_>>(),
            [Rule::TypeOneAbsent],
            "{path}"
        );
    }
}

/// The rules of the presence findings (V01xx) whose path reads `path`.
fn rules_at(report: &Report, path: &str) -> Vec<Rule> {
    at(report, path).iter().map(|f| f.rule).collect()
}

/// A code sequence item of `code` of the DICOM Controlled Terminology (PS3.16 Annex D).
fn dcm(code: &str, meaning: &str) -> Dataset<'static> {
    let mut item = Dataset::new();
    set(&mut item, tags::CODE_VALUE, code);
    set(&mut item, tags::CODING_SCHEME_DESIGNATOR, "DCM");
    set(&mut item, tags::CODE_MEANING, meaning);
    item
}

#[test]
fn a_type_1c_attribute_whose_condition_holds_is_required() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.7.6.16-1 (Multi-frame Functional Groups Module): In-concatenation Number
    // (0020,9162), Type 1C, "Required if Concatenation UID (0020,9161) is present." A Type 1C
    // attribute whose condition is met has the requirements of Type 1 (PS3.5 §7.4.2).
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::ENHANCED_CT_IMAGE_STORAGE,
    );
    let report = validate(&dataset);
    assert_eq!(rules_at(&report, "(0020,9162)"), [], "not required");

    set(&mut dataset, tags::CONCATENATION_UID, "1.2.3.4");
    let report = validate(&dataset);
    let found = at(&report, "(0020,9162)");
    let [finding] = &found[..] else {
        panic!("one finding about In-concatenation Number: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::TypeOneAbsent);
    assert_eq!(finding.severity, Severity::Error);
    assert!(
        finding
            .message
            .contains("its condition holds: Required if Concatenation UID (0020,9161) is present."),
        "{}",
        finding.message
    );

    // Present without a value, it needs one all the same.
    dataset.insert(DataElement::bytes(
        tags::IN_CONCATENATION_NUMBER,
        Vr::Us,
        Vec::new(),
    ));
    let report = validate(&dataset);
    assert_eq!(rules_at(&report, "(0020,9162)"), [Rule::TypeOneEmpty]);
}

#[test]
fn a_type_2c_attribute_whose_condition_holds_is_required() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.23.1-1 (Hanging Protocol Definition Module), in an item of Hanging Protocol
    // Definition Sequence (0072,000C): Laterality (0020,0060), Type 2C, "Required if Anatomic
    // Region Sequence (0008,2218) is present."; Modality (0008,0060) and Anatomic Region
    // Sequence, Type 1C, each "Required if" the other "is not present. May be present
    // otherwise." A Type 2C attribute whose condition is met has the requirements of Type 2
    // (PS3.5 §7.4.4).
    let definition = |item: Dataset<'static>| {
        let mut dataset = Dataset::new();
        set(
            &mut dataset,
            tags::SOP_CLASS_UID,
            uids::HANGING_PROTOCOL_STORAGE,
        );
        dataset.insert(DataElement::sequence(
            tags::HANGING_PROTOCOL_DEFINITION_SEQUENCE,
            vec![item],
        ));
        validate(&dataset)
    };
    let mut item = Dataset::new();
    item.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![dcm("113681", "Phantom")],
    ));
    let report = definition(item);
    assert_eq!(
        rules_at(&report, "(0072,000C)[0].(0020,0060)"),
        [Rule::TypeTwoAbsent]
    );
    assert_eq!(
        rules_at(&report, "(0072,000C)[0].(0008,0060)"),
        [],
        "Modality is not required with an Anatomic Region Sequence"
    );

    // With neither, each of the two is required; Laterality is not.
    let report = definition(Dataset::new());
    assert_eq!(rules_at(&report, "(0072,000C)[0].(0020,0060)"), []);
    assert_eq!(
        rules_at(&report, "(0072,000C)[0].(0008,0060)"),
        [Rule::TypeOneAbsent]
    );
    assert_eq!(
        rules_at(&report, "(0072,000C)[0].(0008,2218)"),
        [Rule::TypeOneAbsent]
    );
}

/// An Ophthalmic Thickness Map of the map type `code` (Ophthalmic Thickness Map Type Code
/// Sequence (0022,1436)), lossy compressed, with the elements `more`.
fn thickness_map(code: &str, more: Vec<DataElement<'static>>) -> Report {
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::OPHTHALMIC_THICKNESS_MAP_STORAGE,
    );
    set(&mut dataset, tags::LOSSY_IMAGE_COMPRESSION, "01");
    dataset.insert(DataElement::sequence(
        tags::OPHTHALMIC_THICKNESS_MAP_TYPE_CODE_SEQUENCE,
        vec![dcm(code, "Map type")],
    ));
    for element in more {
        dataset.insert(element);
    }
    validate(&dataset)
}

#[test]
fn coded_entry_conditions_read_the_code_sequence() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8.28.2-1 (Ophthalmic Thickness Map Module): the Real World Value Mapping
    // Macro "Include if Ophthalmic Thickness Map Type Code Sequence (0022,1436) contains an Item
    // of Coded Entry Value (111930, DCM, …) or (111932, DCM, …). May be present otherwise.", and
    // Pixel Value Mapping to Coded Concept Sequence (0022,1450), Type 1C, required if it
    // "contains an Item of Coded Entry Value (111931, DCM, …)".
    let mapping = "(0040,9096)";
    let coded = "(0022,1450)";
    let thickness = thickness_map("111930", Vec::new());
    assert_eq!(rules_at(&thickness, mapping), [Rule::TypeOneAbsent]);
    assert_eq!(rules_at(&thickness, coded), []);

    let category = thickness_map("111931", Vec::new());
    assert_eq!(rules_at(&category, coded), [Rule::TypeOneAbsent]);
    assert_eq!(
        rules_at(&category, mapping),
        [],
        "a macro that may be present otherwise is not required, nor its absence unverified"
    );

    // Lossy Image Compression Ratio (0028,2112), "Required if Lossy Image Compression
    // (0028,2110) is \"01\".", in the same module.
    assert_eq!(rules_at(&category, "(0028,2112)"), [Rule::TypeOneAbsent]);
}

#[test]
fn a_macro_that_may_be_present_otherwise_is_checked_when_present() {
    // Covers: REQ-VAL-0003
    // The Real World Value Mapping Macro of an Ophthalmic Thickness Map whose condition does not
    // hold may be present all the same: present, its attributes are checked.
    let report = thickness_map(
        "111931",
        vec![DataElement::sequence(
            tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE,
            Vec::new(),
        )],
    );
    assert_eq!(rules_at(&report, "(0040,9096)"), [Rule::TypeOneEmpty]);
}

/// An RT Beams Treatment Record whose Treatment Record Content Origin (300A,0709) is `origin`,
/// if any.
fn treatment_record(origin: Option<&str>) -> Report {
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::RT_BEAMS_TREATMENT_RECORD_STORAGE,
    );
    if let Some(origin) = origin {
        set(&mut dataset, tags::TREATMENT_RECORD_CONTENT_ORIGIN, origin);
    }
    validate(&dataset)
}

/// The names of the modules of the unverified module conditions (V0105) of `report`.
fn unverified_modules(report: &Report) -> Vec<&'static str> {
    report
        .findings
        .iter()
        .filter(|f| f.rule == Rule::UnverifiedModuleCondition)
        .filter_map(|f| f.module.map(|m| m.name))
        .collect()
}

#[test]
fn a_conditional_module_whose_condition_holds_is_required() {
    // Covers: REQ-VAL-0001, REQ-VAL-0003
    // PS3.3 Table A.29.3-1 (RT Beams Treatment Record IOD): the RT Beams Session Record Module is
    // "Required if Treatment Record Content Origin (300A,0709) is absent, or is present and has
    // Value DEVICE or SIMULATION", the RT Beams Salvage Record Module "Required if Treatment
    // Record Content Origin (300A,0709) is present and has Value USER". A Conditional module
    // whose condition is met is Mandatory (PS3.3 §A.1.3.2): its absent attributes are reported
    // by their types. Both list Treatment Session Beam Sequence (3008,0020), Type 1.
    let beams = "(3008,0020)";
    for origin in [None, Some("DEVICE"), Some("USER")] {
        let report = treatment_record(origin);
        let found = at(&report, beams);
        let [finding] = &found[..] else {
            panic!("one finding about {beams} ({origin:?}): {found:#?}");
        };
        assert_eq!(finding.rule, Rule::TypeOneAbsent, "{origin:?}");
        let expected = if origin == Some("USER") {
            "RT Beams Salvage Record Module"
        } else {
            "RT Beams Session Record Module"
        };
        assert_eq!(finding.module.map(|m| m.name), Some(expected), "{origin:?}");
        assert!(
            finding.message.contains(
                "the module is required, its condition holding: Required if Treatment Record \
                 Content Origin (300A,0709)"
            ),
            "{}",
            finding.message
        );
        let unverified = unverified_modules(&report);
        assert!(
            !unverified.iter().any(|m| m.starts_with("RT Beams S")),
            "{unverified:?}"
        );
    }
}

#[test]
fn a_condition_in_an_item_on_a_top_level_attribute_is_read_at_the_top_level() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-76 (Intra-Oral Image Module): in an item of Anatomic Region Sequence
    // (0008,2218), Anatomic Region Modifier Sequence (0008,2220), Type 1C, "Required if Primary
    // Anatomic Structure Sequence (0008,2228) is not present." Primary Anatomic Structure
    // Sequence is an attribute of the module's top level, not of the item: the condition is read
    // at the top level of the data set.
    let mut region = Dataset::new();
    set(&mut region, tags::CODE_VALUE, "T-D0003");
    set(&mut region, tags::CODING_SCHEME_DESIGNATOR, "SRT");
    set(&mut region, tags::CODE_MEANING, "Jaw region");
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::DIGITAL_INTRA_ORAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION,
    );
    dataset.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![region],
    ));
    let report = validate(&dataset);
    let found = at(&report, "(0008,2218)[0].(0008,2220)");
    let [finding] = &found[..] else {
        panic!("one finding about Anatomic Region Modifier Sequence: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::TypeOneAbsent);
    assert_eq!(finding.severity, Severity::Error);
    assert!(
        finding.message.contains(
            "its condition holds: Required if Primary Anatomic Structure Sequence (0008,2228) is \
             not present."
        ),
        "{}",
        finding.message
    );

    // With the top-level sequence, the condition does not hold.
    let mut tooth = Dataset::new();
    set(&mut tooth, tags::CODE_VALUE, "T-54210");
    set(&mut tooth, tags::CODING_SCHEME_DESIGNATOR, "SRT");
    set(&mut tooth, tags::CODE_MEANING, "Tooth");
    dataset.insert(DataElement::sequence(
        tags::PRIMARY_ANATOMIC_STRUCTURE_SEQUENCE,
        vec![tooth],
    ));
    let report = validate(&dataset);
    assert_eq!(
        at(&report, "(0008,2218)[0].(0008,2220)"),
        Vec::<&Finding>::new()
    );
}

#[test]
fn a_condition_that_names_an_attribute_without_its_tag_is_read_at_the_level() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.11-1b (Modality LUT Macro): Rescale Slope (0028,1053) and Rescale Type
    // (0028,1054), Type 1C, "Required if Rescale Intercept is present." The condition names the
    // attribute without its tag: the one of that name at the top level of the IOD.
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::COMPUTED_RADIOGRAPHY_IMAGE_STORAGE,
    );
    for path in ["(0028,1053)", "(0028,1054)"] {
        assert_eq!(
            at(&validate(&dataset), path),
            Vec::<&Finding>::new(),
            "{path}"
        );
    }
    set(&mut dataset, tags::RESCALE_INTERCEPT, "0");
    let report = validate(&dataset);
    for path in ["(0028,1053)", "(0028,1054)"] {
        let found = at(&report, path);
        let [finding] = &found[..] else {
            panic!("one finding about {path}: {found:#?}");
        };
        assert_eq!(finding.rule, Rule::TypeOneAbsent, "{path}");
        assert!(
            finding
                .message
                .contains("Required if Rescale Intercept is present."),
            "{}",
            finding.message
        );
    }
    set(&mut dataset, tags::RESCALE_SLOPE, "1");
    set(&mut dataset, tags::RESCALE_TYPE, "US");
    let report = validate(&dataset);
    for path in ["(0028,1053)", "(0028,1054)"] {
        assert_eq!(at(&report, path), Vec::<&Finding>::new(), "{path}");
    }
}

#[test]
fn a_name_without_a_tag_in_an_item_is_the_one_of_the_item() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.10-9 (Waveform Module): in an item of Channel Definition Sequence
    // (003A,0200), Channel Time Skew (003A,0214), Type 1C, "Required if Channel Sample Skew is
    // not present." Channel Sample Skew (003A,0215) is the one attribute of that name of the
    // item's rows: read on the item, and not at the top level of the data set.
    let path = "(5400,0100)[0].(003A,0200)[0].(003A,0214)";
    let build = |item: Dataset<'static>, top: Option<&str>| {
        let mut waveform = Dataset::new();
        waveform.insert(DataElement::sequence(
            tags::CHANNEL_DEFINITION_SEQUENCE,
            vec![item],
        ));
        let mut dataset = Dataset::new();
        set(
            &mut dataset,
            tags::SOP_CLASS_UID,
            uids::TWELVE_LEAD_ECG_WAVEFORM_STORAGE,
        );
        dataset.insert(DataElement::sequence(
            tags::WAVEFORM_SEQUENCE,
            vec![waveform],
        ));
        if let Some(skew) = top {
            set(&mut dataset, tags::CHANNEL_SAMPLE_SKEW, skew);
        }
        validate(&dataset)
    };
    // Absent from the item: the condition holds, and the attribute is required.
    let report = build(Dataset::new(), None);
    let found = at(&report, path);
    let [finding] = &found[..] else {
        panic!("one finding about Channel Time Skew: {found:#?}");
    };
    assert_eq!(finding.rule, Rule::TypeOneAbsent);
    // Present in the item: the condition does not hold.
    let mut item = Dataset::new();
    set(&mut item, tags::CHANNEL_SAMPLE_SKEW, "0");
    let report = build(item, None);
    assert_eq!(at(&report, path), Vec::<&Finding>::new());
    // Present only at the top level of the data set, not the item's: it does not count.
    let report = build(Dataset::new(), Some("0"));
    let found = at(&report, path);
    assert_eq!(found.len(), 1, "{found:#?}");
}

/// An RT Plan whose one beam has a control point sequence of `points` empty items.
fn rt_plan(points: usize) -> Dataset<'static> {
    let mut beam = Dataset::new();
    beam.insert(DataElement::sequence(
        tags::CONTROL_POINT_SEQUENCE,
        (0..points).map(|_| Dataset::new()).collect(),
    ));
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::SOP_CLASS_UID, uids::RT_PLAN_STORAGE);
    dataset.insert(DataElement::sequence(tags::BEAM_SEQUENCE, vec![beam]));
    dataset
}

/// The items of a control point sequence, one per value of `values`, with the attribute `tag` of
/// the VR `vr` of that value where it is one.
fn control_points(tag: Tag, vr: Vr, values: &[Option<&[u8]>]) -> Vec<Dataset<'static>> {
    values
        .iter()
        .map(|value| {
            let mut item = Dataset::new();
            if let Some(value) = value {
                item.insert(DataElement::bytes(tag, vr, value.to_vec()));
            }
            item
        })
        .collect()
}

/// An RT Plan whose one beam has a control point sequence of the items `points`.
fn plan(points: Vec<Dataset<'static>>) -> Report {
    let mut beam = Dataset::new();
    beam.insert(DataElement::sequence(tags::CONTROL_POINT_SEQUENCE, points));
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::SOP_CLASS_UID, uids::RT_PLAN_STORAGE);
    dataset.insert(DataElement::sequence(tags::BEAM_SEQUENCE, vec![beam]));
    validate(&dataset)
}

#[test]
fn a_condition_for_the_first_item_of_a_sequence_is_read_at_the_item() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-50 (RT Beams Module): Gantry Angle (300A,011E) in the items of Control Point
    // Sequence (300A,0111), Type 1C, "Required for first Item of Control Point Sequence
    // (300A,0111), or if Gantry Angle changes during Beam." The first item requires it; no item
    // states an angle, so none states a change, and the others do not.
    let report = validate(&rt_plan(2));
    assert_eq!(
        rules_at(&report, "(300A,00B0)[0].(300A,0111)[0].(300A,011E)"),
        [Rule::TypeOneAbsent]
    );
    assert_eq!(
        rules_at(&report, "(300A,00B0)[0].(300A,0111)[1].(300A,011E)"),
        Vec::<Rule>::new()
    );
}

#[test]
fn an_attribute_that_changes_during_the_beam_is_required_at_every_control_point() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-50: Gantry Angle (300A,011E), "Required for first Item of Control Point
    // Sequence (300A,0111), or if Gantry Angle changes during Beam."; §C.8.8.14.5: "All
    // parameters that change at any control point of a given beam shall be specified explicitly
    // at all control points (including those preceding the change)". The angle changes where the
    // values the control points state of it differ.
    let path = |index: usize| format!("(300A,00B0)[0].(300A,0111)[{index}].(300A,011E)");
    let none = Vec::<Rule>::new();
    let gantry =
        |values: &[Option<&[u8]>]| plan(control_points(tags::GANTRY_ANGLE, Vr::Ds, values));

    // 180, absent, 190: the beam changes it, and the middle control point lacks it.
    let changed = gantry(&[Some(b"180"), None, Some(b"190")]);
    assert_eq!(rules_at(&changed, &path(1)), [Rule::TypeOneAbsent]);
    assert_eq!(rules_at(&changed, &path(0)), none);
    assert_eq!(rules_at(&changed, &path(2)), none);

    // 180, absent, 180 (or 180.0): the same angle, no change; a vendor that repeats a constant
    // value states no change, and the value repeated is one the condition does not allow
    // (PS3.5 §7.4.2: "shall not be included").
    for last in [&b"180"[..], b"180.0"] {
        let constant = gantry(&[Some(b"180"), None, Some(last)]);
        for index in 0..2 {
            assert_eq!(rules_at(&constant, &path(index)), none, "{index}");
        }
        assert_eq!(rules_at(&constant, &path(2)), [Rule::PresentConditionFalse]);
    }

    // The static beam of §C.8.8.14.5: the angle at Control Point 0 alone.
    let fixed = gantry(&[Some(b"180"), None]);
    assert_eq!(rules_at(&fixed, &path(1)), none);

    // A value that is no decimal string: whether it changes is not known.
    let unread = gantry(&[Some(b"180"), None, Some(b"abc")]);
    assert_eq!(rules_at(&unread, &path(1)), [Rule::UnverifiedCondition]);
}

/// The items of a control point sequence, one per value of `angles`, with the angle `tag` (FL) of
/// that value where it is one.
fn angles(tag: Tag, angles: &[Option<f32>]) -> Vec<Dataset<'static>> {
    angles
        .iter()
        .map(|angle| {
            let mut item = Dataset::new();
            if let Some(angle) = angle {
                item.insert(DataElement::bytes(
                    tag,
                    Vr::Fl,
                    angle.to_le_bytes().to_vec(),
                ));
            }
            item
        })
        .collect()
}

/// An RT Plan whose one beam has a control point sequence with Table Top Pitch Angle (300A,0140)
/// of the values `pitch`, absent where `None`.
fn pitched_plan(pitch: &[Option<f32>]) -> Report {
    plan(angles(tags::TABLE_TOP_PITCH_ANGLE, pitch))
}

#[test]
fn a_table_top_angle_is_required_where_the_beams_control_points_state_it() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-50 (RT Beams Module): Table Top Pitch Angle (300A,0140) in the items of
    // Control Point Sequence (300A,0111), Type 1C, "If required by treatment delivery device,
    // shall be present for first Item of Control Point Sequence (300A,0111). If required by
    // treatment delivery device and if Table Top Pitch Angle changes during Beam, shall be
    // present in all subsequent Items of Control Point Sequence (300A,0111). …"; §C.8.8.14.5.
    let path = |index: usize| format!("(300A,00B0)[0].(300A,0111)[{index}].(300A,0140)");
    let none = Vec::<Rule>::new();

    // Differing angles at the first and the last control point: the beam changes it, and the
    // middle one lacks it.
    let changed = pitched_plan(&[Some(0.0), None, Some(5.0)]);
    assert_eq!(rules_at(&changed, &path(0)), none);
    assert_eq!(rules_at(&changed, &path(1)), [Rule::TypeOneAbsent]);
    assert_eq!(rules_at(&changed, &path(2)), none);

    // The same angle repeated: the beam does not change it, and the repeated one is not allowed.
    let repeated = pitched_plan(&[Some(0.0), None, Some(0.0)]);
    for index in 0..2 {
        assert_eq!(rules_at(&repeated, &path(index)), none, "{index}");
    }
    assert_eq!(rules_at(&repeated, &path(2)), [Rule::PresentConditionFalse]);

    // At the first control point alone: the device requires it, and it does not change.
    let constant = pitched_plan(&[Some(0.0), None, None]);
    for index in 0..3 {
        assert_eq!(rules_at(&constant, &path(index)), none, "{index}");
    }

    // At a subsequent control point alone: the device requires it at the first; one value
    // states no change.
    let late = pitched_plan(&[None, None, Some(0.0)]);
    assert_eq!(rules_at(&late, &path(0)), [Rule::TypeOneAbsent]);
    assert_eq!(rules_at(&late, &path(1)), none);

    // Nowhere: whether the device requires it is not in the data set.
    let absent = pitched_plan(&[None, None, None]);
    assert_eq!(rules_at(&absent, &path(0)), [Rule::UnverifiedCondition]);
    assert_eq!(rules_at(&absent, &path(1)), none);
    assert_eq!(rules_at(&absent, &path(2)), none);
}

/// An RT Beams Treatment Record whose one delivered beam has a Control Point Delivery Sequence
/// with the angle `tag` of the values `angles`, absent where `None`.
fn delivered_record(tag: Tag, angles: &[Option<f32>]) -> Report {
    let items = self::angles(tag, angles);
    let mut beam = Dataset::new();
    beam.insert(DataElement::sequence(
        tags::CONTROL_POINT_DELIVERY_SEQUENCE,
        items,
    ));
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::RT_BEAMS_TREATMENT_RECORD_STORAGE,
    );
    dataset.insert(DataElement::sequence(
        tags::TREATMENT_SESSION_BEAM_SEQUENCE,
        vec![beam],
    ));
    validate(&dataset)
}

#[test]
fn a_table_top_angle_is_required_where_the_delivered_control_points_state_it() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-57 (RT Beams Session Record Module): Table Top Pitch Angle (300A,0140) and
    // Table Top Roll Angle (300A,0144) in the items of Control Point Delivery Sequence
    // (3008,0040), Type 1C, "If required by treatment delivery device, shall be present for first
    // Item of Control Point Sequence. If required by treatment delivery device and if Table Top
    // Pitch Angle changes during Beam, shall be present in all subsequent Items of Control Point
    // Sequence. …": the untagged sequence is the item's own; §C.8.8.21.1; PS3.5 §7.4.2.
    for tag in [tags::TABLE_TOP_PITCH_ANGLE, tags::TABLE_TOP_ROLL_ANGLE] {
        let path = |index: usize| format!("(3008,0020)[0].(3008,0040)[{index}].{tag}");
        let none = Vec::<Rule>::new();

        // Differing angles at the first and the last control point: the beam changes it, and the
        // middle one lacks it.
        let changed = delivered_record(tag, &[Some(0.0), None, Some(5.0)]);
        assert_eq!(rules_at(&changed, &path(0)), none, "{tag}");
        assert_eq!(rules_at(&changed, &path(1)), [Rule::TypeOneAbsent], "{tag}");
        assert_eq!(rules_at(&changed, &path(2)), none, "{tag}");

        // The same angle repeated: the beam does not change it, and the repeated one is not
        // allowed.
        let repeated = delivered_record(tag, &[Some(5.0), None, Some(5.0)]);
        for index in 0..2 {
            assert_eq!(rules_at(&repeated, &path(index)), none, "{tag} {index}");
        }
        assert_eq!(
            rules_at(&repeated, &path(2)),
            [Rule::PresentConditionFalse],
            "{tag}"
        );

        // At the first control point alone: the device requires it, and it does not change.
        let constant = delivered_record(tag, &[Some(0.0), None, None]);
        for index in 0..3 {
            assert_eq!(rules_at(&constant, &path(index)), none, "{tag} {index}");
        }

        // At a subsequent control point alone: the device requires it at the first; one value
        // states no change.
        let late = delivered_record(tag, &[None, None, Some(0.0)]);
        assert_eq!(rules_at(&late, &path(0)), [Rule::TypeOneAbsent], "{tag}");
        assert_eq!(rules_at(&late, &path(1)), none, "{tag}");
        assert_eq!(rules_at(&late, &path(2)), none, "{tag}");

        // Nowhere: whether the device requires it is not in the data set.
        let absent = delivered_record(tag, &[None, None, None]);
        assert_eq!(
            rules_at(&absent, &path(0)),
            [Rule::UnverifiedCondition],
            "{tag}"
        );
        assert_eq!(rules_at(&absent, &path(1)), none, "{tag}");
        assert_eq!(rules_at(&absent, &path(2)), none, "{tag}");
    }
}

/// An RT Ion Plan whose one beam has an Ion Control Point Sequence with Table Top Pitch Angle
/// (300A,0140) of the values `pitch`, absent where `None`.
fn ion_plan(pitch: &[Option<f32>]) -> Report {
    let mut beam = Dataset::new();
    beam.insert(DataElement::sequence(
        tags::ION_CONTROL_POINT_SEQUENCE,
        angles(tags::TABLE_TOP_PITCH_ANGLE, pitch),
    ));
    let mut dataset = Dataset::new();
    set(&mut dataset, tags::SOP_CLASS_UID, uids::RT_ION_PLAN_STORAGE);
    dataset.insert(DataElement::sequence(tags::ION_BEAM_SEQUENCE, vec![beam]));
    validate(&dataset)
}

#[test]
fn a_table_top_angle_of_an_ion_beam_is_required_where_its_control_points_change_it() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8.8.25-1 (RT Ion Beams Module): Table Top Pitch Angle (300A,0140) in the
    // items of Ion Control Point Sequence (300A,03A8), Type 2C, "Required for first Item of
    // Control Point Sequence, or if Table Top Pitch Angle changes during Beam.": the untagged
    // sequence is the item's own.
    let path = |index: usize| format!("(300A,03A2)[0].(300A,03A8)[{index}].(300A,0140)");
    let none = Vec::<Rule>::new();

    let changed = ion_plan(&[Some(0.0), None, Some(5.0)]);
    assert_eq!(rules_at(&changed, &path(1)), [Rule::TypeTwoAbsent]);

    let repeated = ion_plan(&[Some(5.0), None, Some(5.0)]);
    for index in 0..2 {
        assert_eq!(rules_at(&repeated, &path(index)), none, "{index}");
    }
    assert_eq!(rules_at(&repeated, &path(2)), [Rule::PresentConditionFalse]);

    // The first item requires it.
    let late = ion_plan(&[None, Some(5.0), None]);
    assert_eq!(rules_at(&late, &path(0)), [Rule::TypeTwoAbsent]);
    assert_eq!(rules_at(&late, &path(2)), none);
}

/// An RT Radiation Salvage Record with one tolerance violation, whose Treatment Tolerance Violation
/// Attribute Sequence has `attributes` items, if any.
fn violation(attributes: Option<usize>) -> Report {
    let mut item = Dataset::new();
    if let Some(attributes) = attributes {
        item.insert(DataElement::sequence(
            tags::TREATMENT_TOLERANCE_VIOLATION_ATTRIBUTE_SEQUENCE,
            (0..attributes).map(|_| Dataset::new()).collect(),
        ));
    }
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::RT_RADIATION_SALVAGE_RECORD_STORAGE,
    );
    dataset.insert(DataElement::sequence(
        tags::TREATMENT_TOLERANCE_VIOLATION_SEQUENCE,
        vec![item],
    ));
    validate(&dataset)
}

#[test]
fn a_condition_on_the_number_of_items_of_a_sequence_is_read_in_the_item() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.36.22-1 (RT Radiation Record Common Module): in an item of
    // Treatment Tolerance Violation Sequence (300A,0731), Treatment Tolerance Violation
    // Identification (300A,0735) is Type 1C, "Required if Treatment Tolerance Violation Attribute
    // Sequence (300A,0733) is not present or has zero Items. May be present otherwise."
    let path = "(300A,0731)[0].(300A,0735)";
    for attributes in [None, Some(0)] {
        assert_eq!(
            rules_at(&violation(attributes), path),
            [Rule::TypeOneAbsent],
            "{attributes:?}"
        );
    }
    assert_eq!(
        rules_at(&violation(Some(1)), path),
        Vec::<Rule>::new(),
        "the sequence has an item"
    );
}

/// A Grayscale Softcopy Presentation State with one graphic annotation, with a Text Object
/// Sequence (0070,0008) of one unformatted text if `text`, and otherwise neither a text nor a
/// graphic object.
fn annotated(text: bool) -> Dataset<'static> {
    let mut annotation = Dataset::new();
    set(&mut annotation, tags::GRAPHIC_LAYER, "LAYER");
    if text {
        let mut object = Dataset::new();
        set(&mut object, tags::UNFORMATTED_TEXT_VALUE, "Text");
        annotation.insert(DataElement::sequence(
            tags::TEXT_OBJECT_SEQUENCE,
            vec![object],
        ));
    }
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::GRAYSCALE_SOFTCOPY_PRESENTATION_STATE_STORAGE,
    );
    dataset.insert(DataElement::sequence(
        tags::GRAPHIC_ANNOTATION_SEQUENCE,
        vec![annotation],
    ));
    dataset
}

#[test]
fn a_graphic_annotation_needs_a_text_or_a_graphic_object() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.10-5: in an item of Graphic Annotation Sequence (0070,0001), Text Object
    // Sequence (0070,0008) and Graphic Object Sequence (0070,0009) are Type 1C, "Either one or
    // both of Text Object Sequence (0070,0008) or Graphic Object Sequence (0070,0009) are
    // required."
    let (text, graphic) = ("(0070,0001)[0].(0070,0008)", "(0070,0001)[0].(0070,0009)");
    let neither = validate(&annotated(false));
    assert_eq!(rules_at(&neither, text), [Rule::TypeOneAbsent]);
    assert_eq!(rules_at(&neither, graphic), [Rule::TypeOneAbsent]);

    // A text object: the graphic object is not required.
    let one = validate(&annotated(true));
    assert_eq!(rules_at(&one, text), Vec::<Rule>::new());
    assert_eq!(rules_at(&one, graphic), Vec::<Rule>::new());
}

/// An RT Beams Treatment Record whose one delivered beam has a Control Point Delivery Sequence of
/// one item per index of `indices`, each with that Referenced Control Point Index (300C,00F0),
/// and no Gantry Angle.
fn resumed_record(indices: &[&str]) -> Report {
    let items = indices
        .iter()
        .map(|index| {
            let mut item = Dataset::new();
            set(&mut item, tags::REFERENCED_CONTROL_POINT_INDEX, index);
            item
        })
        .collect();
    let mut beam = Dataset::new();
    beam.insert(DataElement::sequence(
        tags::CONTROL_POINT_DELIVERY_SEQUENCE,
        items,
    ));
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::RT_BEAMS_TREATMENT_RECORD_STORAGE,
    );
    dataset.insert(DataElement::sequence(
        tags::TREATMENT_SESSION_BEAM_SEQUENCE,
        vec![beam],
    ));
    validate(&dataset)
}

#[test]
fn a_resumed_delivery_has_no_control_point_0() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.8-57: Gantry Angle (300A,011E), "Required for Control Point 0 of Control
    // Point Delivery Sequence (3008,0040) or if Gantry Angle changes during beam
    // administration.": Control Point 0 is the delivered control point whose Referenced Control
    // Point Index (300C,00F0) is 0, not the first delivered one.
    let path = |index: usize| format!("(3008,0020)[0].(3008,0040)[{index}].(300A,011E)");
    let none = Vec::<Rule>::new();
    let resumed = resumed_record(&["5", "6"]);
    assert_eq!(rules_at(&resumed, &path(0)), none);
    assert_eq!(rules_at(&resumed, &path(1)), none);
    let whole = resumed_record(&["0", "1"]);
    assert_eq!(rules_at(&whole, &path(0)), [Rule::TypeOneAbsent]);
    assert_eq!(rules_at(&whole, &path(1)), none);
}

/// A DX image whose Acquisition Context Sequence (0040,0555) has a NUMERIC content item with the
/// Numeric Value (0040,A30A) `value`, if any, and a Numeric Value Qualifier Code Sequence
/// (0040,A301) if `qualified`.
fn measured_context(value: Option<&[u8]>, qualified: bool) -> Report {
    let code = |value: &str, meaning: &str| {
        let mut item = Dataset::new();
        set(&mut item, tags::CODE_VALUE, value);
        set(&mut item, tags::CODING_SCHEME_DESIGNATOR, "DCM");
        set(&mut item, tags::CODE_MEANING, meaning);
        item
    };
    let mut item = Dataset::new();
    set(&mut item, tags::VALUE_TYPE, "NUMERIC");
    item.insert(DataElement::sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![code("121206", "Distance")],
    ));
    if let Some(value) = value {
        item.insert(DataElement::bytes(
            tags::NUMERIC_VALUE,
            Vr::Ds,
            value.to_vec(),
        ));
    }
    if qualified {
        item.insert(DataElement::sequence(
            tags::NUMERIC_VALUE_QUALIFIER_CODE_SEQUENCE,
            vec![code("114006", "Measurement failure")],
        ));
    }
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION,
    );
    dataset.insert(DataElement::sequence(
        tags::ACQUISITION_CONTEXT_SEQUENCE,
        vec![item],
    ));
    validate(&dataset)
}

#[test]
fn an_empty_numeric_value_needs_a_qualifier() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table 10-2, Numeric Value Qualifier Code Sequence (0040,A301), Type 1C: "Required if
    // Numeric Value (0040,A30A) is zero length."
    let rules = |value: Option<&[u8]>, qualified: bool| -> Vec<Rule> {
        let report = measured_context(value, qualified);
        at(&report, "(0040,0555)[0].(0040,A301)")
            .iter()
            .map(|finding| finding.rule)
            .collect()
    };
    assert_eq!(rules(Some(b""), false), [Rule::TypeOneAbsent]);
    assert_eq!(rules(Some(b""), true), []);
    assert_eq!(rules(Some(b"42"), false), []);
    // With a value the condition does not hold, and the text does not say "May be present
    // otherwise" (PS3.5 §7.4.2).
    assert_eq!(rules(Some(b"42"), true), [Rule::PresentConditionFalse]);
    // Numeric Value itself absent, which is a finding of its own: not known.
    assert_eq!(rules(None, false), [Rule::UnverifiedCondition]);
    assert_eq!(rules(None, true), []);
}
