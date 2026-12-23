//! Attribute presence by type (REQ-VAL-0003, PS3.5 §7.4) on data sets built in memory, checked
//! against the CT Image IOD (PS3.3 §A.3) and others of the tables.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::iod::iod_for_sop_class;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{Finding, Report, Rule, Severity, validate, validate_against};
use proptest::prelude::*;

/// A CT image data set with its SOP Class and Instance UIDs, and nothing else.
fn ct() -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset
        .set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
        .set_str(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")
        .expect("a UID");
    dataset
}

/// Sets `tag` to the string `value`.
fn set(dataset: &mut Dataset<'static>, tag: Tag, value: &str) {
    dataset.set_str(tag, value).expect("a valid value");
}

/// The findings whose path reads `path`.
fn at<'r>(report: &'r Report, path: &str) -> Vec<&'r Finding> {
    report
        .findings
        .iter()
        .filter(|finding| finding.path.to_string() == path)
        .collect()
}

/// The one finding at `path`.
fn one_at<'r>(report: &'r Report, path: &str) -> &'r Finding {
    let found = at(report, path);
    assert_eq!(found.len(), 1, "{path}: {found:#?}");
    found[0]
}

/// The section of the module of `finding`.
fn section(finding: &Finding) -> Option<&'static str> {
    finding.module.map(|module| module.section)
}

#[test]
fn a_type_1_attribute_that_is_absent_is_an_error() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    let report = validate(&ct());
    let study_uid = one_at(&report, "(0020,000D)");
    assert_eq!(study_uid.rule, Rule::TypeOneAbsent);
    assert_eq!(study_uid.severity, Severity::Error);
    assert_eq!(study_uid.clause, "PS3.5 §7.4.1");
    assert_eq!(section(study_uid), Some("C.7.2.1"), "General Study Module");
    assert!(
        study_uid.message.contains("Study Instance UID (0020,000D)"),
        "{}",
        study_uid.message
    );
    assert!(
        at(&report, "(0008,0018)").is_empty(),
        "SOP Instance UID is there"
    );
}

#[test]
fn a_type_1_attribute_with_zero_length_is_an_error() {
    // Covers: REQ-VAL-0003
    let mut dataset = ct();
    set(&mut dataset, tags::SOP_INSTANCE_UID, "");
    let report = validate(&dataset);
    let finding = one_at(&report, "(0008,0018)");
    assert_eq!(finding.rule, Rule::TypeOneEmpty);
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.5 §7.4.1");
    assert_eq!(section(finding), Some("C.12.1"), "SOP Common Module");
    assert!(
        finding.message.contains("zero length"),
        "{}",
        finding.message
    );
}

#[test]
fn a_type_1_value_of_padding_or_delimiters_alone_is_empty() {
    // Covers: REQ-VAL-0003
    // PS3.5 §7.4.1 and its notes: backslashes alone, or a PN of "^" and "=" alone, are no value.
    let cases: [(Tag, Vr, &[u8], &str); 5] = [
        (tags::MODALITY, Vr::Cs, b"  ", "padding alone"),
        (tags::SOP_INSTANCE_UID, Vr::Ui, b"\0\0", "padding alone"),
        (tags::MODALITY, Vr::Cs, b"\\ ", "value delimiters"),
        (tags::SOP_INSTANCE_UID, Vr::Ui, b"\\\\", "value delimiters"),
        // ACR-NEMA NULL padding counts as padding (and is a V0304 of its own).
        (tags::MODALITY, Vr::Cs, b"\0\0", "padding alone"),
    ];
    for (tag, vr, value, said) in cases {
        let mut dataset = ct();
        set(&mut dataset, tags::MODALITY, "CT");
        dataset.insert(DataElement::bytes(tag, vr, value.to_vec()));
        let report = validate(&dataset);
        let finding = report
            .findings
            .iter()
            .find(|finding| {
                finding.path.to_string() == tag.to_string() && finding.rule.number() < 200
            })
            .unwrap_or_else(|| panic!("{tag} {value:?}: {:#?}", report.findings));
        assert_eq!(finding.rule, Rule::TypeOneEmpty, "{value:?}");
        assert!(finding.message.contains(said), "{}", finding.message);
    }

    // A value among delimiters is a value.
    let mut dataset = ct();
    set(&mut dataset, tags::MODALITY, "CT");
    dataset.insert(DataElement::bytes(
        tags::IMAGE_TYPE,
        Vr::Cs,
        b"\\SECONDARY".to_vec(),
    ));
    assert!(
        !validate(&dataset)
            .findings
            .iter()
            .any(|finding| finding.rule == Rule::TypeOneEmpty),
        "Image Type has a value"
    );
}

#[test]
fn a_type_1_person_name_of_delimiters_alone_is_empty() {
    // Covers: REQ-VAL-0003
    // Verifying Observer Name is Type 1 in the items of Verifying Observer Sequence (SR Document
    // General Module).
    let iod = iod_for_sop_class(uids::BASIC_TEXT_SR_STORAGE).expect("an IOD");
    for (value, empty) in [
        (&b"^^"[..], true),
        (b"==", true),
        (b"^ = ^", true),
        (b"Doe^Jane", false),
        (b"=Yamada", false),
    ] {
        let mut item = Dataset::new();
        item.insert(DataElement::bytes(
            tags::VERIFYING_OBSERVER_NAME,
            Vr::Pn,
            value.to_vec(),
        ));
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::sequence(
            tags::VERIFYING_OBSERVER_SEQUENCE,
            vec![item],
        ));
        let report = validate_against(&dataset, iod);
        let found = at(&report, "(0040,A073)[0].(0040,A075)");
        if empty {
            assert_eq!(found.len(), 1, "{value:?}: {found:#?}");
            assert_eq!(found[0].rule, Rule::TypeOneEmpty);
            assert!(
                found[0].message.contains("delimiters (^, =) alone"),
                "{}",
                found[0].message
            );
        } else {
            assert!(found.is_empty(), "{value:?}: {found:#?}");
        }
    }
}

#[test]
fn a_type_1_sequence_without_items_is_an_error() {
    // Covers: REQ-VAL-0003
    // Person Identification Code Sequence is Type 1 in the items of Physician(s) of Record
    // Identification Sequence (General Study Module, Person Identification Macro).
    let mut item = Dataset::new();
    item.insert(DataElement::sequence(
        tags::PERSON_IDENTIFICATION_CODE_SEQUENCE,
        vec![],
    ));
    let mut dataset = ct();
    dataset.insert(DataElement::sequence(
        tags::PHYSICIANS_OF_RECORD_IDENTIFICATION_SEQUENCE,
        vec![item],
    ));
    let report = validate(&dataset);
    let finding = one_at(&report, "(0008,1049)[0].(0040,1101)");
    assert_eq!(finding.rule, Rule::TypeOneEmpty);
    assert!(
        finding.message.contains("sequence without items"),
        "{}",
        finding.message
    );
    assert_eq!(section(finding), Some("C.7.2.1"), "the top-level module");
}

#[test]
fn a_type_2_attribute_that_is_absent_is_an_error_and_empty_is_fine() {
    // Covers: REQ-VAL-0003
    let report = validate(&ct());
    let name = one_at(&report, "(0010,0010)");
    assert_eq!(name.rule, Rule::TypeTwoAbsent);
    assert_eq!(name.severity, Severity::Error);
    assert_eq!(name.clause, "PS3.5 §7.4.3");
    assert_eq!(section(name), Some("C.7.1.1"), "Patient Module");

    let mut dataset = ct();
    set(&mut dataset, tags::PATIENT_NAME, "");
    assert!(at(&validate(&dataset), "(0010,0010)").is_empty());
}

#[test]
fn a_type_3_attribute_absent_or_empty_is_not_reported() {
    // Covers: REQ-VAL-0003
    // Study Description (0008,1030) is Type 3 in the General Study Module (PS3.5 §7.4.5); a
    // sequence of Type 3 present without items is, below.
    assert!(at(&validate(&ct()), "(0008,1030)").is_empty());
    let mut dataset = ct();
    set(&mut dataset, tags::STUDY_DESCRIPTION, "");
    assert!(at(&validate(&dataset), "(0008,1030)").is_empty());
}

#[test]
fn an_absent_conditional_attribute_is_an_unverified_condition() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    // Planar Configuration (0028,0006) is Type 1C in the Image Pixel Module.
    let report = validate(&ct());
    let finding = one_at(&report, "(0028,0006)");
    assert_eq!(finding.rule, Rule::UnverifiedCondition);
    assert_eq!(finding.severity, Severity::Info);
    assert_eq!(finding.clause, "PS3.5 §7.4.2, §7.4.4; PS3.3 §5.4");
    assert_eq!(section(finding), Some("C.7.6.3"), "Image Pixel Module");
    assert!(
        finding
            .message
            .contains("Required if Samples per Pixel (0028,0002)"),
        "the condition: {}",
        finding.message
    );
}

#[test]
fn a_present_conditional_attribute_is_checked_for_a_value_only() {
    // Covers: REQ-VAL-0003
    let mut dataset = ct();
    dataset
        .set_u16s(tags::PLANAR_CONFIGURATION, &[0])
        .expect("US");
    assert!(at(&validate(&dataset), "(0028,0006)").is_empty());

    // Present but empty: wrong whether the condition holds or not (PS3.5 §7.4.2).
    dataset.insert(DataElement::bytes(
        tags::PLANAR_CONFIGURATION,
        Vr::Us,
        Vec::new(),
    ));
    let report = validate(&dataset);
    let finding = one_at(&report, "(0028,0006)");
    assert_eq!(finding.rule, Rule::TypeOneEmpty);
    assert_eq!(finding.severity, Severity::Error);
    assert!(
        finding.message.contains("Type 1C")
            && finding.message.contains("when present, needs a value"),
        "{}",
        finding.message
    );
}

#[test]
fn an_absent_conditional_module_is_an_unverified_condition() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    let report = validate(&ct());
    let contrast: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|finding| section(finding) == Some("C.7.6.4"))
        .collect();
    assert_eq!(contrast.len(), 1, "{contrast:#?}");
    let finding = contrast[0];
    assert_eq!(finding.rule, Rule::UnverifiedModuleCondition);
    assert_eq!(finding.severity, Severity::Info);
    assert_eq!(finding.clause, "PS3.3 §A.1.3.2");
    assert!(finding.path.is_empty(), "the data set as a whole");
    assert!(
        finding.message.contains("contrast media was used"),
        "{}",
        finding.message
    );
}

#[test]
fn a_present_conditional_module_is_checked() {
    // Covers: REQ-VAL-0003
    // Contrast/Bolus Route (0018,1040), Type 3, makes the Contrast/Bolus Module present; its
    // Contrast/Bolus Agent (0018,0010) is Type 2.
    let mut dataset = ct();
    set(&mut dataset, tags::CONTRAST_BOLUS_ROUTE, "IV");
    let report = validate(&dataset);
    let agent = one_at(&report, "(0018,0010)");
    assert_eq!(agent.rule, Rule::TypeTwoAbsent);
    assert_eq!(section(agent), Some("C.7.6.4"));
    assert!(
        !report
            .findings
            .iter()
            .any(|f| f.rule == Rule::UnverifiedModuleCondition && section(f) == Some("C.7.6.4"))
    );
}

#[test]
fn an_attribute_a_mandatory_module_shares_does_not_make_a_module_present() {
    // Covers: REQ-VAL-0003
    // Modality (0008,0060) is in the General Series Module (M) and the Single-Frame CT Series
    // Module (C) of the CT Image IOD: present, it says nothing about the latter.
    let mut dataset = ct();
    set(&mut dataset, tags::MODALITY, "CT");
    let report = validate(&dataset);
    let single_frame: Vec<Rule> = report
        .findings
        .iter()
        .filter(|finding| section(finding) == Some("C.8.2.3"))
        .map(|finding| finding.rule)
        .collect();
    assert_eq!(single_frame, [Rule::UnverifiedModuleCondition]);
}

/// A Parametric Map data set (PS3.3 §A.75) with the attributes the Image Pixel, the Floating
/// Point and the Double Floating Point Image Pixel Modules share, each Conditional on the kind of
/// pixels (PS3.3 Table A.75-1), and Float Pixel Data, which only the Floating Point one lists.
fn float_parametric_map() -> Dataset<'static> {
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::PARAMETRIC_MAP_STORAGE,
    );
    set(
        &mut dataset,
        tags::SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.2",
    );
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1u16),
        (tags::ROWS, 2),
        (tags::COLUMNS, 2),
        (tags::BITS_ALLOCATED, 32),
    ] {
        dataset.insert(DataElement::bytes(
            tag,
            Vr::Us,
            value.to_le_bytes().to_vec(),
        ));
    }
    set(
        &mut dataset,
        tags::PHOTOMETRIC_INTERPRETATION,
        "MONOCHROME2",
    );
    dataset.insert(DataElement::bytes(
        tags::FLOAT_PIXEL_DATA,
        Vr::Of,
        vec![0; 16],
    ));
    dataset
}

/// The rules of the findings of `report` in the module of `section`.
fn in_section(report: &Report, section_of: &str) -> Vec<Rule> {
    report
        .findings
        .iter()
        .filter(|finding| section(finding) == Some(section_of))
        .map(|finding| finding.rule)
        .collect()
}

#[test]
fn attributes_optional_modules_share_do_not_make_one_present() {
    // Covers: REQ-VAL-0003
    let report = validate(&float_parametric_map());
    assert_eq!(report.iod.map(|iod| iod.name), Some("Parametric Map IOD"));
    // Neither Bits Stored (0028,0101) of the Image Pixel Module nor Double Float Pixel Data
    // (7FE0,0009) is required: both modules are reported as unverified conditions only.
    assert_eq!(
        in_section(&report, "C.7.6.3"),
        [Rule::UnverifiedModuleCondition]
    );
    assert_eq!(
        in_section(&report, "C.7.6.25"),
        [Rule::UnverifiedModuleCondition]
    );
    // Bits Stored is Type 1C in the Parametric Map Image Module, Mandatory, "Required if Pixel
    // Data (7FE0,0010) or Pixel Data Provider URL (0028,7FE0) is present." (PS3.3 Table
    // C.8.32-2): neither is, so it is not required.
    assert!(
        at(&report, "(0028,0101)").is_empty(),
        "{:#?}",
        report.findings
    );
    // The Floating Point Image Pixel Module, which Float Pixel Data makes present, is checked.
    assert!(
        !in_section(&report, "C.7.6.24").contains(&Rule::UnverifiedModuleCondition),
        "{:#?}",
        report.findings
    );
}

#[test]
fn palette_data_yield_to_the_palette_color_lookup_table_module_when_it_is_present() {
    // Covers: REQ-VAL-0003
    // A palette color US image (PS3.3 Table A.6-1): the Image Pixel Module requires Red, Green
    // and Blue Palette Color Lookup Table Data (0028,1201-1203) of PALETTE COLOR (Table C.7-11c);
    // but with the Palette Color Lookup Table Module present, its conditions take precedence
    // (§C.7.9), and segmented palettes (0028,1221-1223) stand in for them.
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::ULTRASOUND_IMAGE_STORAGE,
    );
    set(
        &mut dataset,
        tags::SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.9.9999.2",
    );
    set(
        &mut dataset,
        tags::PHOTOMETRIC_INTERPRETATION,
        "PALETTE COLOR",
    );
    let palette_data = [
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    ];
    let without = validate(&dataset);
    assert_eq!(
        without.iod.map(|iod| iod.name),
        Some("Ultrasound Image IOD")
    );
    for tag in palette_data {
        let finding = one_at(&without, &tag.to_string());
        assert_eq!(finding.rule, Rule::TypeOneAbsent, "{finding:#?}");
    }
    for tag in [
        tags::SEGMENTED_RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        tags::SEGMENTED_GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        tags::SEGMENTED_BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
    ] {
        dataset.insert(DataElement::bytes(tag, Vr::Ow, vec![0, 0, 1, 0, 0, 0]));
    }
    let segmented = validate(&dataset);
    for tag in palette_data {
        assert!(
            !at(&segmented, &tag.to_string())
                .iter()
                .any(|finding| finding.rule == Rule::TypeOneAbsent),
            "{:#?}",
            segmented.findings
        );
    }
}

#[test]
fn an_attribute_only_one_optional_module_lists_makes_it_present() {
    // Covers: REQ-VAL-0003
    // Pixel Representation (0028,0103) is the Image Pixel Module's alone: with it, the module is
    // there, and its Bits Stored (0028,0101), Type 1, is missing.
    let mut dataset = float_parametric_map();
    dataset.insert(DataElement::bytes(
        tags::PIXEL_REPRESENTATION,
        Vr::Us,
        vec![0, 0],
    ));
    let report = validate(&dataset);
    let bits_stored = one_at(&report, "(0028,0101)");
    assert_eq!(bits_stored.rule, Rule::TypeOneAbsent);
    assert_eq!(section(bits_stored), Some("C.7.6.3"));
}

#[test]
fn a_user_option_module_is_checked_when_present_only() {
    // Covers: REQ-VAL-0003
    let in_clinical_trial_subject = |report: &Report| -> Vec<String> {
        report
            .findings
            .iter()
            .filter(|finding| section(finding) == Some("C.7.1.3"))
            .map(|finding| format!("{} {}", finding.rule, finding.path))
            .collect()
    };
    assert_eq!(
        in_clinical_trial_subject(&validate(&ct())),
        Vec::<String>::new()
    );

    let mut dataset = ct();
    set(&mut dataset, tags::CLINICAL_TRIAL_SPONSOR_NAME, "Sponsor");
    let found = in_clinical_trial_subject(&validate(&dataset));
    for expected in [
        "V0101 (0012,0020)",
        "V0103 (0012,0021)",
        "V0103 (0012,0030)",
        "V0103 (0012,0031)",
    ] {
        assert!(
            found.iter().any(|f| f == expected),
            "{expected}: {found:#?}"
        );
    }
    assert!(!found.iter().any(|f| f.ends_with("(0012,0010)")), "present");
}

#[test]
fn the_items_of_a_present_sequence_are_checked_with_their_path() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    // Referenced Study Sequence (0008,1110), Type 3 in the General Study Module: its items have
    // Referenced SOP Class UID and Referenced SOP Instance UID as Type 1.
    let mut complete = Dataset::new();
    set(
        &mut complete,
        tags::REFERENCED_SOP_CLASS_UID,
        "1.2.826.0.1.3680043.9.9999.2",
    );
    set(&mut complete, tags::REFERENCED_SOP_INSTANCE_UID, "1.2.3");
    let mut incomplete = Dataset::new();
    set(&mut incomplete, tags::REFERENCED_SOP_INSTANCE_UID, "1.2.4");
    let mut dataset = ct();
    dataset.insert(DataElement::sequence(
        tags::REFERENCED_STUDY_SEQUENCE,
        vec![complete, incomplete],
    ));
    let report = validate(&dataset);
    let in_items: Vec<String> = report
        .findings
        .iter()
        .filter(|finding| {
            finding
                .path
                .steps()
                .first()
                .is_some_and(|step| step.tag == tags::REFERENCED_STUDY_SEQUENCE)
        })
        .map(|finding| format!("{} {}", finding.rule, finding.path))
        .collect();
    assert_eq!(in_items, ["V0101 (0008,1110)[1].(0008,1150)"]);

    let finding = one_at(&report, "(0008,1110)[1].(0008,1150)");
    let (items, tag) = finding.path.element_path().expect("an element");
    assert_eq!(items, [(tags::REFERENCED_STUDY_SEQUENCE, 1)]);
    assert_eq!(tag, tags::REFERENCED_SOP_CLASS_UID);
    assert!(dataset.item(tags::REFERENCED_STUDY_SEQUENCE, 1).is_some());
    assert!(dataset.get_path(&finding.path).is_none(), "absent");
}

#[test]
fn an_attribute_of_several_modules_is_reported_once() {
    // Covers: REQ-VAL-0003
    // Samples per Pixel (0028,0002) is Type 1 in both the Image Pixel and the CT Image Module;
    // Instance Number (0020,0013) Type 2 in the General Image Module and Type 3 in SOP Common.
    let report = validate(&ct());
    let samples = one_at(&report, "(0028,0002)");
    assert_eq!(samples.rule, Rule::TypeOneAbsent);
    assert_eq!(
        section(samples),
        Some("C.7.6.3"),
        "the first module of the IOD"
    );
    assert_eq!(one_at(&report, "(0020,0013)").rule, Rule::TypeTwoAbsent);

    // Image Type (0008,0008) is Type 3 in the General Image Module, Type 1 in the CT Image Module:
    // the stricter requirement is reported.
    let image_type = one_at(&report, "(0008,0008)");
    assert_eq!(image_type.rule, Rule::TypeOneAbsent);
    assert_eq!(section(image_type), Some("C.8.2.1"));
}

#[test]
fn repeating_groups_are_checked_in_each_group_present() {
    // Covers: REQ-VAL-0003
    // An overlay in group 6002 makes the Overlay Plane Module present, checked in that group.
    let mut dataset = ct();
    dataset
        .set_u16s(Tag::new(0x6002, 0x0010), &[512])
        .expect("Overlay Rows");
    let report = validate(&dataset);
    let overlay: Vec<String> = report
        .findings
        .iter()
        .filter(|finding| section(finding) == Some("C.9.2"))
        .map(|finding| format!("{} {}", finding.rule, finding.path))
        .collect();
    assert!(
        overlay.contains(&"V0101 (6002,0011)".to_owned()),
        "{overlay:#?}"
    );
    assert!(
        overlay.contains(&"V0101 (6002,3000)".to_owned()),
        "{overlay:#?}"
    );
    assert!(
        !overlay.iter().any(|f| f.contains("(6002,0010)")),
        "present"
    );
    assert!(
        !overlay.iter().any(|f| f.contains("(6000,")),
        "no overlay there"
    );
    let rows = report
        .findings
        .iter()
        .find(|f| f.path.to_string() == "(6002,0011)");
    assert!(
        rows.is_some_and(|f| f.message.starts_with("Overlay Columns (6002,0011)")),
        "{rows:#?}"
    );

    // Without an overlay the User Option module is absent.
    assert!(
        !validate(&ct())
            .findings
            .iter()
            .any(|finding| section(finding) == Some("C.9.2"))
    );
}

#[test]
fn repeating_groups_end_at_group_601e() {
    // Covers: REQ-VAL-0003, REQ-DICT-0002
    // The last overlay group, 601E, is checked as any other.
    let mut last = ct();
    last.set_u16s(Tag::new(0x601E, 0x0010), &[512])
        .expect("Overlay Rows");
    let report = validate(&last);
    assert!(
        report
            .findings
            .iter()
            .any(|f| section(f) == Some("C.9.2") && f.path.to_string() == "(601E,3000)"),
        "{:#?}",
        report.findings
    );

    // Overlays are in the even groups 6000 to 601E alone (PS3.5 §7.6): Overlay Rows and Overlay
    // Data in group 6020 are no overlay's, and leave the Overlay Plane Module absent.
    let mut past = ct();
    past.insert(DataElement::bytes(
        Tag::new(0x6020, 0x0010),
        Vr::Us,
        512u16.to_le_bytes().to_vec(),
    ));
    past.insert(DataElement::bytes(
        Tag::new(0x6020, 0x3000),
        Vr::Ow,
        vec![0; 2],
    ));
    let report = validate(&past);
    assert!(
        !report
            .findings
            .iter()
            .any(|f| section(f) == Some("C.9.2") || f.path.to_string().starts_with("(6020,")),
        "{:#?}",
        report.findings
    );
}

#[test]
fn a_recursive_content_tree_is_walked_by_its_items() {
    // Covers: REQ-VAL-0003
    // The content tree of an SR document nests the Document Content Macro in itself (PS3.3
    // §C.17.3): Value Type (0040,A040) is Type 1 at every level. (The conditions of the
    // inclusions in the tree are the tests of `conditions.rs`.)
    let mut leaf = Dataset::new();
    set(&mut leaf, tags::RELATIONSHIP_TYPE, "CONTAINS");
    let mut child = Dataset::new();
    set(&mut child, tags::RELATIONSHIP_TYPE, "CONTAINS");
    set(&mut child, tags::VALUE_TYPE, "CONTAINER");
    child.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![leaf]));
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::SOP_CLASS_UID,
        uids::BASIC_TEXT_SR_STORAGE,
    );
    set(&mut dataset, tags::VALUE_TYPE, "CONTAINER");
    dataset.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![child]));

    let report = validate(&dataset);
    assert_eq!(report.iod.map(|iod| iod.section), Some("A.35.1"));
    let value_types: Vec<String> = report
        .findings
        .iter()
        .filter(|f| {
            f.path
                .steps()
                .last()
                .is_some_and(|s| s.tag == tags::VALUE_TYPE)
        })
        .map(|f| format!("{} {}", f.rule, f.path))
        .collect();
    assert_eq!(
        value_types,
        ["V0101 (0040,A730)[0].(0040,A730)[0].(0040,A040)"]
    );
}

#[test]
fn validate_against_takes_the_iod_given() {
    // Covers: REQ-VAL-0003
    let ct_iod = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("an IOD");
    let report = validate_against(&Dataset::new(), ct_iod);
    assert_eq!(report.iod, Some(ct_iod));
    assert_eq!(one_at(&report, "(0008,0016)").rule, Rule::TypeOneAbsent);
    assert!(report.has_errors());
    assert_eq!(report.max_severity(), Some(Severity::Error));
}

/// Tags of the dictionary's literal entries (`dcmkit::dictionary::entries`): the repeating-group
/// entries, such as `(60xx,0010)`, are `repeating_entries` and not sampled.
fn dictionary_tag() -> impl Strategy<Value = Tag> {
    let entries = dcmkit::dictionary::entries();
    (0..entries.len()).prop_map(move |index| entries[index].tag)
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    /// Whatever attributes a CT data set holds, empty or not, a finding agrees with what is
    /// there, each attribute path is reported once by the presence checks, and the report writes
    /// valid JSON. The attributes are encoded as UN, which the VR checks note of each.
    #[test]
    fn findings_agree_with_the_data_set(
        elements in proptest::collection::vec((dictionary_tag(), any::<bool>()), 0..40)
    ) {
        // Covers: REQ-VAL-0003, REQ-VAL-0007
        let mut dataset = ct();
        for (tag, empty) in elements {
            if tag == tags::SOP_CLASS_UID {
                continue;
            }
            let value = if empty { Vec::new() } else { b"1 ".to_vec() };
            dataset.insert(DataElement::bytes(tag, Vr::Un, value));
        }
        let report = validate(&dataset);
        prop_assert!(report.iod.is_some());
        let mut paths = std::collections::HashSet::new();
        for finding in &report.findings {
            prop_assert_eq!(finding.severity, finding.rule.severity());
            prop_assert_eq!(finding.clause, finding.rule.clause());
            let element = dataset.get_path(&finding.path);
            // UN is a VR finding of its own (V0204), or, in group 0002, a mismatch (V0201); its
            // value, counted by the dictionary VR, may be no whole number of values (V0203) or
            // too many (V0202, or V0205 if retired).
            if (200..300).contains(&finding.rule.number()) {
                prop_assert!(element.is_some_and(|e| e.vr == Vr::Un), "{}", finding);
                prop_assert!(finding.module.is_none());
                continue;
            }
            // An attribute no module of the IOD lists (V0106) is there, and of no module.
            if finding.rule == Rule::NotInIod {
                prop_assert!(element.is_some(), "{}", finding);
                prop_assert!(finding.module.is_none());
                prop_assert!(paths.insert(finding.path.clone()), "twice: {}", finding);
                continue;
            }
            // A group-0002 element (V0109) is there, of no module, and no V0106.
            if finding.rule == Rule::FileMetaElementInDataset {
                prop_assert!(element.is_some(), "{}", finding);
                prop_assert!(finding.module.is_none());
                prop_assert!(paths.insert(finding.path.clone()), "twice: {}", finding);
                continue;
            }
            prop_assert!(finding.module.is_some());
            match finding.rule {
                Rule::TypeOneAbsent | Rule::TypeTwoAbsent | Rule::UnverifiedCondition => {
                    prop_assert!(element.is_none(), "{}", finding);
                }
                Rule::TypeOneEmpty => {
                    prop_assert!(element.is_some_and(|e| e.value_len() == 0), "{}", finding);
                }
                // A conditional attribute there whose condition does not hold.
                Rule::PresentConditionFalse => prop_assert!(element.is_some(), "{}", finding),
                Rule::UnverifiedModuleCondition => prop_assert!(finding.path.is_empty()),
                _ => prop_assert!(false, "unexpected {}", finding),
            }
            if !finding.path.is_empty() {
                prop_assert!(paths.insert(finding.path.clone()), "twice: {}", finding);
            }
        }
        let json: serde_json::Value = serde_json::from_str(&report.to_json()).expect("JSON");
        prop_assert_eq!(
            json["findings"].as_array().map(Vec::len),
            Some(report.findings.len())
        );
    }
}

/// The findings of `rule` in `report`, as `"path"` strings.
fn paths_of(report: &Report, rule: Rule) -> Vec<String> {
    report
        .findings
        .iter()
        .filter(|finding| finding.rule == rule)
        .map(|finding| finding.path.to_string())
        .collect()
}

#[test]
fn an_attribute_no_module_of_the_iod_lists_is_information() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    // Ultrasound Color Data Present (0028,0014) is in the US Image Module (PS3.3 §C.8.5.6), and
    // in no module of the CT Image IOD: a Standard Extended Attribute (PS3.4 §B.4.1).
    let mut dataset = ct();
    dataset.insert(DataElement::bytes(
        tags::ULTRASOUND_COLOR_DATA_PRESENT,
        Vr::Us,
        vec![0, 0],
    ));
    let report = validate(&dataset);
    let finding = one_at(&report, "(0028,0014)");
    assert_eq!(finding.rule, Rule::NotInIod);
    assert_eq!(finding.severity, Severity::Info);
    assert_eq!(finding.clause, "PS3.4 §B.4.1");
    assert_eq!(finding.module, None);
    assert!(
        finding.message.starts_with(
            "Ultrasound Color Data Present (0028,0014) is in no module of the CT Image IOD"
        ) && finding
            .message
            .contains("the US Image Module (PS3.3 §C.8.5.6)"),
        "{}",
        finding.message
    );

    // Length to End (0008,0001), retired, is in no module of a composite IOD.
    let mut dataset = ct();
    dataset.insert(DataElement::bytes(tags::LENGTH_TO_END, Vr::Ul, vec![0; 4]));
    let report = validate(&dataset);
    let finding = one_at(&report, "(0008,0001)");
    assert_eq!(finding.rule, Rule::NotInIod);
    assert!(
        finding.message.contains("retired")
            && finding.message.ends_with(
                "no module of a composite IOD (PS3.3 Annex A) lists it at its top level"
            ),
        "{}",
        finding.message
    );
}

#[test]
fn what_the_iod_lists_private_tags_and_group_lengths_are_not_outside_it() {
    // Covers: REQ-VAL-0003
    let mut dataset = ct();
    // A module of the CT Image IOD lists these: the Patient Module, and the Overlay Plane
    // Module (U) with Overlay Rows (60xx,0010), in any group of its range (PS3.5 §7.6).
    set(&mut dataset, tags::PATIENT_ID, "12345");
    dataset.insert(DataElement::bytes(
        Tag::new(tags::OVERLAY_ROWS.group + 2, tags::OVERLAY_ROWS.element),
        Vr::Us,
        vec![1, 0],
    ));
    // Private data elements, a Private Creator among them (PS3.5 §7.8).
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        b"ACME".to_vec(),
    ));
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Lo,
        b"X ".to_vec(),
    ));
    // A Group Length (PS3.5 §7.2), and a tag the data dictionary does not know.
    dataset.insert(DataElement::bytes(
        Tag::new(0x0018, 0x0000),
        Vr::Ul,
        vec![0; 4],
    ));
    let unknown = Tag::new(0x0018, 0x0002);
    assert!(dcmkit::dictionary::get(unknown).is_none());
    dataset.insert(DataElement::bytes(unknown, Vr::Un, vec![0; 2]));
    // The padding of a file.
    dataset.insert(DataElement::bytes(
        tags::DATA_SET_TRAILING_PADDING,
        Vr::Ob,
        vec![0; 2],
    ));
    let report = validate(&dataset);
    assert_eq!(paths_of(&report, Rule::NotInIod), Vec::<String>::new());
}

/// An item of a code sequence: Code Value, Coding Scheme Designator and Code Meaning.
fn code(value: &str, scheme: &str, meaning: &str) -> Dataset<'static> {
    let mut item = Dataset::new();
    set(&mut item, tags::CODE_VALUE, value);
    set(&mut item, tags::CODING_SCHEME_DESIGNATOR, scheme);
    set(&mut item, tags::CODE_MEANING, meaning);
    item
}

#[test]
fn a_type_3_sequence_present_without_items_is_an_error() {
    // Covers: REQ-VAL-0003, REQ-VAL-0007
    // Anatomic Region Sequence (0008,2218) is Type 3 in the General Image Module, the one module
    // of the CT Image IOD that lists it: present, it needs an item (PS3.5 §7.4.5).
    let mut dataset = ct();
    dataset.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![],
    ));
    let report = validate(&dataset);
    let finding = one_at(&report, "(0008,2218)");
    assert_eq!(finding.rule, Rule::TypeThreeEmptySequence);
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.5 §7.4.5");
    assert_eq!(section(finding), Some("C.7.6.1"), "General Image Module");
    assert!(
        finding.message.starts_with(
            "Anatomic Region Sequence (0008,2218), Type 3 in the General Image Module, is a \
             sequence without items"
        ),
        "{}",
        finding.message
    );

    // So in an item: Anatomic Region Modifier Sequence (0008,2220), Type 3 in the items of
    // Anatomic Region Sequence.
    let mut region = code("T-D3000", "SRT", "Chest");
    region.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_MODIFIER_SEQUENCE,
        vec![],
    ));
    let mut dataset = ct();
    dataset.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![region],
    ));
    let report = validate(&dataset);
    assert_eq!(
        paths_of(&report, Rule::TypeThreeEmptySequence),
        ["(0008,2218)[0].(0008,2220)"]
    );

    // With an item, nothing.
    let mut dataset = ct();
    dataset.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![code("T-D3000", "SRT", "Chest")],
    ));
    let report = validate(&dataset);
    assert_eq!(
        paths_of(&report, Rule::TypeThreeEmptySequence),
        Vec::<String>::new()
    );
}

#[test]
fn a_type_2_row_allows_a_sequence_without_items_that_a_type_3_row_does_not() {
    // Covers: REQ-VAL-0003
    // In the Digital X-Ray Image IOD, Anatomic Region Sequence (0008,2218) is Type 3 in the
    // General Image Module and Type 2 in the DX Anatomy Imaged Module: the Type 2 row allows it
    // present without items (PS3.5 §7.4.3), and no finding is made.
    let dx = iod_for_sop_class(uids::DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION).expect("DX");
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![],
    ));
    let report = validate_against(&dataset, dx);
    assert_eq!(at(&report, "(0008,2218)"), Vec::<&Finding>::new());

    // Of a Type 1 row and a Type 3 row, the Type 1's finding: in the Digital Mammography X-Ray
    // Image IOD, View Code Sequence (0054,0220) is Type 3 in the DX Positioning Module and
    // Type 1 in the Mammography Image Module.
    let mammography =
        iod_for_sop_class(uids::DIGITAL_MAMMOGRAPHY_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION)
            .expect("MG");
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::sequence(tags::VIEW_CODE_SEQUENCE, vec![]));
    let report = validate_against(&dataset, mammography);
    assert_eq!(one_at(&report, "(0054,0220)").rule, Rule::TypeOneEmpty);
}
