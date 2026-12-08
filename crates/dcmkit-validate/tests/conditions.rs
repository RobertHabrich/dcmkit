//! The conditions of macro inclusions (PS3.3 §5.4, [`dcmkit_iod::Inclusion::condition`]) on data
//! sets built in memory: a macro whose condition holds is checked, one whose condition does not
//! is skipped, and one whose condition is not known has its absent attributes reported as
//! unverified conditions (REQ-VAL-0003).

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{tags, uids};
use dcmkit_object::{DataElement, Dataset};
use dcmkit_validate::{Finding, Report, Rule, Severity, validate};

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
    let code = at(&report, "(0040,A730)[0]/(0040,A168)");
    let [code] = &code[..] else {
        panic!("one finding about Concept Code Sequence: {code:#?}");
    };
    assert_eq!(code.rule, Rule::TypeOneAbsent);
    assert_eq!(code.severity, Severity::Error);
    assert_eq!(
        at(&report, "(0040,A730)[0]/(0040,A300)"),
        Vec::<&Finding>::new()
    );
    // The macros of the other value types give nothing either: the only error in the item is
    // Concept Code Sequence's. (The Type 1C attributes of the Document Content Macro itself,
    // whose conditions are not evaluated, are unverified conditions.)
    let errors: Vec<&Finding> = under(&report, "(0040,A730)[0]/")
        .into_iter()
        .filter(|f| f.severity >= Severity::Warning)
        .collect();
    assert_eq!(errors.len(), 1, "{errors:#?}");

    // A NUM content item, the other way round.
    let report = validate(&sr(content_item(Some("NUM"))));
    assert_eq!(
        at(&report, "(0040,A730)[0]/(0040,A168)"),
        Vec::<&Finding>::new()
    );
    let measured = at(&report, "(0040,A730)[0]/(0040,A300)");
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
    let value_type = at(&report, "(0040,A730)[0]/(0040,A040)");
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
        under(&report, "(0040,A730)[0]/"),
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
        at(&report, "(0040,A730)[0]/(0040,A040)")
            .iter()
            .map(|f| f.rule)
            .collect::<Vec<_>>(),
        [Rule::TypeOneAbsent]
    );
    for (path, condition) in [
        (
            "(0040,A730)[0]/(0040,A168)",
            "if and only if Value Type (0040,A040) is CODE.",
        ),
        (
            "(0040,A730)[0]/(0040,A300)",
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
    let qualifier = at(&report, "(0040,A730)[0]/(0040,A301)");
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
        at(&report, "(0040,A730)[0]/(0040,A168)"),
        Vec::<&Finding>::new()
    );
    assert_eq!(
        at(&report, "(0040,A730)[0]/(0040,A168)[0]/(0008,0104)")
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
        at(&report, "(0040,A730)[0]/(0040,A168)")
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
    let fill = "(0070,0001)[0]/(0070,0209)[0]/(0070,0233)[0]/";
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
