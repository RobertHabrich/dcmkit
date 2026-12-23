//! The repeating-group attributes of the tables, such as Overlay Data `(60xx,3000)`, which the
//! tables keep with the group's lowest tag, matched in each group of their range (PS3.5 §7.6).

use dcmkit::core::Tag;
use dcmkit::dictionary::tags;
use dcmkit::iod::{Entry, Module, iods, module_by_section};

/// The Overlay Plane Module (PS3.3 §C.9.2, Table C.9-2).
fn overlay_plane() -> &'static Module {
    module_by_section("C.9.2").expect("the Overlay Plane Module")
}

#[test]
fn finds_overlay_data_in_every_overlay_group() {
    // Covers: REQ-VAL-0001, REQ-DICT-0002
    let module = overlay_plane();
    let data = module
        .attribute(tags::OVERLAY_DATA)
        .expect("the module lists Overlay Data");
    assert_eq!(data.tag, tags::OVERLAY_DATA);
    for group in (0x6000..=0x601E).step_by(2) {
        let found = module.attribute(Tag::new(group, 0x3000));
        assert!(
            found.is_some_and(|a| std::ptr::eq(a, data)),
            "({group:04X},3000)"
        );
    }
    for group in [0x5FFE, 0x6001, 0x601F, 0x6020, 0x6022, 0x60FE, 0x6100] {
        assert_eq!(
            module.attribute(Tag::new(group, 0x3000)),
            None,
            "({group:04X},3000)"
        );
    }
}

#[test]
fn overlay_data_matches_the_even_groups_6000_to_601e_alone() {
    // Covers: REQ-VAL-0001, REQ-DICT-0002
    let data = overlay_plane()
        .attribute(tags::OVERLAY_DATA)
        .expect("Overlay Data");
    // Every group, but only a sample of them under Miri, which takes its time over a lookup.
    let step = if cfg!(miri) { 0x0101 } else { 1 };
    for group in (0..=u16::MAX).step_by(step) {
        let expected = (0x6000..=0x601E).contains(&group) && group.is_multiple_of(2);
        assert_eq!(
            data.matches(Tag::new(group, 0x3000)),
            expected,
            "({group:04X},3000)"
        );
    }
    assert!(!data.matches(Tag::new(0x6002, 0x3001)), "another element");
}

// Not under Miri, where this one test took 49 minutes: it scans the static tables of every IOD in
// safe code. The two tests above run the same lookup and matching there.
#[test]
#[cfg_attr(miri, ignore)]
fn every_repeating_attribute_of_the_modules_matches_its_other_groups() {
    // Covers: REQ-VAL-0001
    let mut repeating = 0;
    for iod in iods() {
        for module_use in iod.modules {
            let module = module_use.module;
            for flat in module.flatten().filter(|flat| flat.depth == 0) {
                let attribute = flat.attribute;
                let is_repeating = dcmkit::dictionary::get(attribute.tag)
                    .is_some_and(|e| e.is_repeating() && e.tag == attribute.tag);
                let other = Tag::new(attribute.tag.group.wrapping_add(2), attribute.tag.element);
                assert!(attribute.matches(attribute.tag));
                assert_eq!(
                    attribute.matches(other),
                    is_repeating,
                    "{} of the {}",
                    attribute.tag,
                    module.name
                );
                if is_repeating {
                    repeating += 1;
                    let found = module.attribute(other).expect("listed");
                    assert!(found.matches(attribute.tag), "{}", attribute.tag);
                }
            }
        }
    }
    assert!(repeating > 0, "the overlay modules are used by IODs");
}

#[test]
fn a_literal_attribute_matches_its_own_tag_alone() {
    // Covers: REQ-VAL-0001
    let image_pixel = module_by_section("C.7.6.3").expect("the Image Pixel Module");
    let rows = image_pixel.attribute(tags::ROWS).expect("Rows");
    assert!(rows.matches(tags::ROWS));
    assert!(!rows.matches(tags::COLUMNS));
    assert!(!rows.matches(tags::PLANES));
    assert!(image_pixel.attribute(tags::PATIENT_NAME).is_none());
    // Nested attributes are not at the top level.
    let patient = module_by_section("C.7.1.1").expect("the Patient Module");
    assert!(patient.attribute(tags::CODE_VALUE).is_none());
}

#[test]
fn a_macro_finds_its_top_level_attributes() {
    // Covers: REQ-VAL-0001
    let patient = module_by_section("C.7.1.1").expect("the Patient Module");
    let issuer = patient
        .entries
        .iter()
        .find_map(|entry| match entry {
            Entry::Include(inclusion) if inclusion.table.table == "10-18" => Some(inclusion.table),
            _ => None,
        })
        .expect("the Patient Module includes the Issuer of Patient ID Macro");
    let attribute = issuer
        .attribute(tags::ISSUER_OF_PATIENT_ID)
        .expect("Issuer of Patient ID");
    assert_eq!(attribute.tag, tags::ISSUER_OF_PATIENT_ID);
    assert!(
        patient
            .attribute(tags::ISSUER_OF_PATIENT_ID)
            .is_some_and(|a| std::ptr::eq(a, attribute)),
        "the module finds it through the inclusion"
    );
    assert!(issuer.attribute(tags::PATIENT_NAME).is_none());
}
