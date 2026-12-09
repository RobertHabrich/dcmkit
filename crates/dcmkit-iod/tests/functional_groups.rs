//! The functional group macros of the enhanced multi-frame IODs (REQ-VAL-0001): each IOD's
//! Functional Group Macros table of PS3.3 2026c (§C.7.6.16, e.g. Table A.38-2), with the usage
//! and the placement of each macro, and the modules that hold the functional group sequences.

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{tags, uids};
use dcmkit_iod::{
    AttributeType, Entry, FunctionalGroupUse, Iod, Placement, Usage, iod_for_sop_class, iods,
    module_by_section,
};

/// The sections of the modules that hold functional group sequences (PS3.3 §C.7.6.16,
/// §C.7.6.27, §C.7.6.28, §C.7.6.29).
const FUNCTIONAL_GROUP_MODULES: [&str; 4] = ["C.7.6.16", "C.7.6.27", "C.7.6.28", "C.7.6.29"];

fn iod_named(name: &str) -> &'static Iod {
    iods()
        .iter()
        .find(|iod| iod.name == name)
        .unwrap_or_else(|| panic!("no IOD {name}"))
}

/// The functional group of `iod` whose macro is the table `table`.
fn group<'a>(iod: &'a Iod, table: &str) -> &'a FunctionalGroupUse {
    iod.functional_groups
        .iter()
        .find(|g| g.table.table == table)
        .unwrap_or_else(|| panic!("{} has no functional group macro {table}", iod.name))
}

#[test]
fn the_enhanced_ct_image_iod_has_its_functional_group_macros() {
    // Covers: REQ-VAL-0001
    let ct = iod_for_sop_class(uids::ENHANCED_CT_IMAGE_STORAGE).expect("an IOD");
    assert_eq!(ct.section, "A.38.1");
    // Table A.38-2 has 29 rows, in the standard's order: Pixel Measures first.
    assert_eq!(ct.functional_groups.len(), 29);
    assert_eq!(
        ct.functional_groups.first().map(|g| g.table.table),
        Some("C.7.6.16-2")
    );

    let pixel_measures = group(ct, "C.7.6.16-2");
    assert_eq!(pixel_measures.table.name, "Pixel Measures Macro");
    assert_eq!(pixel_measures.table.section, "C.7.6.16.2.1");
    assert_eq!(pixel_measures.usage, Usage::Mandatory);
    assert_eq!(pixel_measures.note, None);
    assert_eq!(pixel_measures.placement, Placement::Any);

    let frame_content = group(ct, "C.7.6.16-3");
    assert_eq!(frame_content.usage, Usage::Mandatory);
    assert_eq!(
        frame_content.note,
        Some("May not be used as a Shared Functional Group.")
    );
    assert_eq!(frame_content.placement, Placement::PerFrame);

    let cardiac = group(ct, "C.7.6.16-8");
    assert_eq!(
        cardiac.usage,
        Usage::Conditional(
            "Required if Cardiac Synchronization Technique (0018,9037) equals other than NONE \
             and if Image Type (0008,0008) Value 1 is ORIGINAL or MIXED. May be present \
             otherwise."
        )
    );
    assert_eq!(cardiac.note, None);
    assert_eq!(cardiac.placement, Placement::Any);

    assert_eq!(group(ct, "C.7.6.16-11").usage, Usage::UserOption);
}

/// The macro's table is the attribute table of the section the row references; its first row
/// is the functional group sequence, a Type 1 sequence (PS3.3 §C.7.6.16.2).
#[test]
fn a_functional_group_macro_starts_with_its_sequence() {
    // Covers: REQ-VAL-0001
    let ct = iod_for_sop_class(uids::ENHANCED_CT_IMAGE_STORAGE).expect("an IOD");
    let pixel_measures = group(ct, "C.7.6.16-2").table;
    let Some(Entry::Attribute(sequence)) = pixel_measures.entries.first() else {
        panic!("the Pixel Measures Macro starts with an attribute");
    };
    assert_eq!(sequence.tag, tags::PIXEL_MEASURES_SEQUENCE);
    assert_eq!(sequence.kind, AttributeType::One);
    assert!(
        pixel_measures
            .flatten()
            .any(|a| a.depth == 1 && a.attribute.tag == tags::PIXEL_SPACING)
    );

    // Every one starts with a sequence (whose items the Unassigned Converted Attributes Macros,
    // §C.7.6.16.2.25, leave open: they hold any attribute).
    for iod in iods() {
        for g in iod.functional_groups {
            let first = match g.table.entries.first() {
                Some(Entry::Attribute(a)) => dcmkit_dictionary::get(a.tag),
                _ => None,
            };
            assert!(
                first.is_some_and(|entry| entry.vrs.contains(&Vr::Sq)),
                "{}: {} does not start with a sequence",
                iod.name,
                g.table.name
            );
        }
    }
}

#[test]
fn the_real_world_value_mapping_macro_is_the_first_table_of_its_section() {
    // Covers: REQ-VAL-0001
    // §C.7.6.16.2.11 has Table C.7.6.16-12, the functional group macro, and Table
    // C.7.6.16-12b, an item macro the first includes.
    let ct = iod_for_sop_class(uids::ENHANCED_CT_IMAGE_STORAGE).expect("an IOD");
    let mapping = ct
        .functional_groups
        .iter()
        .find(|g| g.table.section == "C.7.6.16.2.11")
        .expect("the Real World Value Mapping functional group");
    assert_eq!(mapping.table.table, "C.7.6.16-12");
    assert_eq!(mapping.table.name, "Real World Value Mapping Macro");
    assert!(
        mapping
            .table
            .flatten()
            .any(|a| a.from.is_some_and(|m| m.table == "C.7.6.16-12b")),
        "Table C.7.6.16-12 includes Table C.7.6.16-12b"
    );
}

#[test]
fn placements_are_read_from_the_usage_text() {
    // Covers: REQ-VAL-0001
    let us = iod_for_sop_class(uids::ENHANCED_US_VOLUME_STORAGE).expect("an IOD");
    // "M - May not be used as a Per-Frame Functional Group. See A.59.4.1.2."
    let orientation = group(us, "C.7.6.16.2.22-1");
    assert_eq!(orientation.table.name, "Plane Orientation (Volume) Macro");
    assert_eq!(orientation.usage, Usage::Mandatory);
    assert_eq!(orientation.placement, Placement::Shared);
    // "M - May not be used as a Shared Functional Group. See A.59.4.1.2."
    assert_eq!(group(us, "C.7.6.16.2.21-1").placement, Placement::PerFrame);

    // "M - Shall be used as a Shared Functional Group." (Table A.32.8-2)
    let slide = iod_named("VL Whole Slide Microscopy Image IOD");
    let pixel_measures = group(slide, "C.7.6.16-2");
    assert_eq!(pixel_measures.placement, Placement::Shared);
    assert_eq!(
        pixel_measures.note,
        Some("Shall be used as a Shared Functional Group.")
    );
    // "U - Shall not be used as a Shared Functional Group."
    let frame_content = group(slide, "C.7.6.16-3");
    assert_eq!(frame_content.usage, Usage::UserOption);
    assert_eq!(frame_content.placement, Placement::PerFrame);
    // "U - May be used only if Photometric Interpretation (0028,0004) is MONOCHROME2.": a
    // note, no placement.
    let mapping = group(slide, "C.7.6.16-12");
    assert_eq!(mapping.placement, Placement::Any);
    assert_eq!(
        mapping.note,
        Some("May be used only if Photometric Interpretation (0028,0004) is MONOCHROME2.")
    );

    // A placement in a condition: the condition keeps it, as the standard words it.
    let legacy = iod_for_sop_class(uids::LEGACY_CONVERTED_ENHANCED_CT_IMAGE_STORAGE).expect("IOD");
    let source = group(legacy, "C.7.6.16.2.25.3-1");
    assert_eq!(
        source.usage,
        Usage::Conditional(
            "Required if created by conversion from a DICOM source; may not be used as a Shared \
             Functional Group"
        )
    );
    assert_eq!(source.placement, Placement::PerFrame);
    assert_eq!(
        group(legacy, "C.7.6.16.2.25.1-1").placement,
        Placement::Shared
    );

    // "C - Required if not empty. Shall not be used as a Shared Functional Group." (Table A.51-2)
    let segmentation = iod_for_sop_class(uids::SEGMENTATION_STORAGE).expect("an IOD");
    let frame_content = group(segmentation, "C.7.6.16-3");
    assert!(matches!(frame_content.usage, Usage::Conditional(_)));
    assert_eq!(frame_content.placement, Placement::PerFrame);
}

#[test]
fn the_enhanced_mr_color_image_iod_shares_the_enhanced_mr_image_iods_table() {
    // Covers: REQ-VAL-0001
    let mr = iod_for_sop_class(uids::ENHANCED_MR_IMAGE_STORAGE).expect("an IOD");
    let color = iod_for_sop_class(uids::ENHANCED_MR_COLOR_IMAGE_STORAGE).expect("an IOD");
    let spectroscopy = iod_for_sop_class(uids::MR_SPECTROSCOPY_STORAGE).expect("an IOD");
    assert_eq!(
        (mr.section, color.section, spectroscopy.section),
        ("A.36.2", "A.36.4", "A.36.3")
    );
    // §A.36.4.4 refers to Table A.36-2: the same static.
    assert!(!mr.functional_groups.is_empty());
    assert!(std::ptr::eq(mr.functional_groups, color.functional_groups));
    // Table A.36-4 is MR Spectroscopy's own: MR Spectroscopy Frame Type, not MR Image Frame
    // Type.
    assert!(!std::ptr::eq(
        mr.functional_groups,
        spectroscopy.functional_groups
    ));
    assert_eq!(group(spectroscopy, "C.8-104").usage, Usage::Mandatory);
    assert!(
        spectroscopy
            .functional_groups
            .iter()
            .all(|g| g.table.table != "C.8-88")
    );
    assert_eq!(group(mr, "C.8-88").usage, Usage::Mandatory);
}

#[test]
fn the_real_time_audio_waveform_iod_has_its_current_frame_functional_group() {
    // Covers: REQ-VAL-0001
    let audio = iod_named("Real-Time Audio Waveform IOD");
    assert!(audio.modules.iter().any(|m| m.module.section == "C.7.6.27"));
    let [time] = audio.functional_groups else {
        panic!("Table A.34.11-2 has one row");
    };
    assert_eq!(time.table.table, "C.7.6.16.2.29-1");
    assert_eq!(time.table.name, "Time of Frame Functional Group Macro");
    assert_eq!(time.usage, Usage::Mandatory);
    assert_eq!(time.placement, Placement::PerFrame);
}

/// An IOD has functional groups exactly when it uses a module that holds functional group
/// sequences; 33 IODs in PS3.3 2026c.
#[test]
fn every_iod_with_a_functional_groups_module_has_its_macros() {
    // Covers: REQ-VAL-0001
    let mut with = 0;
    for iod in iods() {
        let holds = iod
            .modules
            .iter()
            .any(|m| FUNCTIONAL_GROUP_MODULES.contains(&m.module.section));
        assert_eq!(
            !iod.functional_groups.is_empty(),
            holds,
            "{} ({})",
            iod.name,
            iod.section
        );
        with += usize::from(holds);
    }
    assert_eq!(with, 33);
}

/// The rows "Include … Functional Group Macros" stand for the IOD's functional groups: they are
/// not in the modules' entries, whose functional group sequences have no items of their own.
#[test]
fn the_functional_group_sequences_hold_no_rows_of_their_modules() {
    // Covers: REQ-VAL-0001
    let current_frame = Tag::new(0x0006, 0x0001); // Not in the dictionary (PS3.6 Table 9-1).
    let sequences = [
        ("C.7.6.16", tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE),
        ("C.7.6.16", tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE),
        ("C.7.6.27", current_frame),
        ("C.7.6.28", tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE),
        ("C.7.6.29", tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE),
        ("C.7.6.29", tags::SELECTED_FRAME_FUNCTIONAL_GROUPS_SEQUENCE),
    ];
    for (section, tag) in sequences {
        let module = module_by_section(section).expect("the module");
        let sequence = module
            .entries
            .iter()
            .find_map(|e| match e {
                Entry::Attribute(a) if a.tag == tag => Some(a),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{} has no {tag}", module.name));
        assert!(
            sequence
                .items
                .iter()
                .all(|e| matches!(e, Entry::Attribute(_))),
            "{} {tag}",
            module.name
        );
        if tag != tags::SELECTED_FRAME_FUNCTIONAL_GROUPS_SEQUENCE {
            assert!(sequence.items.is_empty(), "{} {tag}", module.name);
        }
    }
    // The Selected Frame Functional Groups Sequence keeps the one attribute of its own items.
    let sparse = module_by_section("C.7.6.29").expect("the module");
    let nested: Vec<Tag> = sparse
        .flatten()
        .filter(|a| a.depth > 0)
        .map(|a| a.attribute.tag)
        .collect();
    assert_eq!(nested, [tags::SELECTED_FRAME_NUMBER]);

    // The Multi-frame Functional Groups Module keeps its other attributes.
    let module = module_by_section("C.7.6.16").expect("the module");
    assert!(
        module
            .flatten()
            .any(|a| a.attribute.tag == tags::NUMBER_OF_FRAMES)
    );
}
