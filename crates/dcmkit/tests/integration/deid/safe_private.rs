//! The generated PS3.15 Table E.3.10-1 "Safe Private Attributes", checked against rows of the
//! standard and against the facts the lookups rely on.

use std::collections::HashSet;

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{safe_private, safe_private_attributes, safe_private_tag};
use dcmkit::dictionary::{Vm, tags};
use proptest::prelude::*;

const PET: &str = "Philips PET Private Group";

// Covers: REQ-DEID-0001
#[test]
fn every_row_of_table_e_3_10_1_is_generated() {
    let rows = safe_private_attributes();
    assert_eq!(rows.len(), 479);
    let creators: HashSet<&str> = rows.iter().map(|r| r.creator).collect();
    assert_eq!(creators.len(), 20);
    let first = &rows[0];
    assert_eq!(
        (first.creator, first.group, first.element),
        (PET, 0x7053, 0x00),
        "the standard's order"
    );
    assert!(rows.iter().all(|r| r.group & 1 == 1), "private groups only");
}

// Covers: REQ-DEID-0001
#[test]
fn every_row_has_its_own_key_and_is_found_by_it() {
    let mut seen = HashSet::new();
    for row in safe_private_attributes() {
        assert!(
            seen.insert((row.creator, row.group, row.element)),
            "{row:?} twice"
        );
        let found = safe_private(row.creator, row.group, row.element);
        assert!(found.is_some_and(|f| std::ptr::eq(f, row)), "{row:?}");
    }
}

// Covers: REQ-DEID-0001
#[test]
fn rows_of_the_standard() {
    let suv = safe_private(PET, 0x7053, 0x00).expect("(7053,xx00)");
    assert_eq!(suv.vrs, [Vr::Ds]);
    assert_eq!(suv.vr(), Some(Vr::Ds));
    assert_eq!(suv.vm, Some(Vm::fixed(1)));
    assert_eq!(
        suv.meaning,
        "SUV Factor - Multiplying Stored Pixel Values by Rescale Slope then this factor results \
         in SUVbw in g/l"
    );

    // OW/OB: two VRs, in the table's order.
    let frame = safe_private("Philips Imaging DD 001", 0x2001, 0x7D).expect("(2001,xx7d)");
    assert_eq!(frame.vrs, [Vr::Ow, Vr::Ob]);
    assert_eq!(frame.vr(), Some(Vr::Ow));
    assert_eq!(frame.meaning, "Frame Pixel Data");

    // No VR in the table.
    let timer = safe_private("SIEMENS Ultrasound SC2000", 0x0119, 0x11).expect("(0119,xx11)");
    assert_eq!(timer.vrs, []);
    assert_eq!(timer.vr(), None);
    assert_eq!(timer.vm, Some(Vm::fixed(1)));
    assert_eq!(timer.meaning, "Stage Timer Time");

    // No Meaning in the table.
    let blank = safe_private("SIEMENS Ultrasound SC2000", 0x0119, 0x21).expect("(0119,xx21)");
    assert_eq!(blank.vrs, [Vr::Sh]);
    assert_eq!(blank.meaning, "");

    let vms: HashSet<Vm> = safe_private_attributes()
        .iter()
        .filter_map(|r| r.vm)
        .collect();
    for vm in [
        Vm::range(0, 1),
        Vm::unbounded(0, 1),
        Vm::unbounded(4, 1),
        Vm::range(3, 4),
    ] {
        assert!(vms.contains(&vm), "{vm}");
    }
    let without_vr = safe_private_attributes()
        .iter()
        .filter(|r| r.vrs.is_empty())
        .count();
    let without_meaning = safe_private_attributes()
        .iter()
        .filter(|r| r.meaning.is_empty())
        .count();
    assert_eq!((without_vr, without_meaning), (5, 2));
}

// Covers: REQ-DEID-0001
#[test]
fn the_creator_is_compared_exactly() {
    assert!(safe_private(PET, 0x7053, 0x00).is_some());
    assert!(
        safe_private("Philips PET private group", 0x7053, 0x00).is_none(),
        "case"
    );
    assert!(
        safe_private("Philips PET Private Group ", 0x7053, 0x00).is_none(),
        "padding"
    );
    assert!(
        safe_private(" Philips PET Private Group", 0x7053, 0x00).is_none(),
        "padding"
    );
    assert!(
        safe_private("ELSCINT1", 0x7053, 0x00).is_none(),
        "another creator"
    );
    assert!(safe_private("", 0x7053, 0x00).is_none());
    assert!(safe_private(PET, 0x7055, 0x00).is_none(), "another group");
    assert!(
        safe_private(PET, 0x7053, 0x01).is_none(),
        "an element the table does not list"
    );
}

// Covers: REQ-DEID-0001
#[test]
fn a_tag_is_found_in_any_block() {
    for block in 0x10..=0xFF_u16 {
        let tag = Tag::new(0x7053, block << 8 | 0x09);
        let found = safe_private_tag(PET, tag).expect("(7053,xx09)");
        assert_eq!((found.group, found.element), (0x7053, 0x09));
    }
}

// Covers: REQ-DEID-0001
#[test]
fn tags_outside_a_private_block_are_not_found() {
    // The Private Creator element (7053,0010) itself, and its offset 0x10 as if a data element.
    assert!(safe_private_tag(PET, Tag::new(0x7053, 0x0010)).is_none());
    // (7053,0000) is a group length, (7053,0100) in a block no creator element can reserve.
    assert!(safe_private_tag(PET, Tag::new(0x7053, 0x0000)).is_none());
    assert!(safe_private_tag(PET, Tag::new(0x7053, 0x0100)).is_none());
    // A public tag, even with the group number of a listed attribute's even neighbour.
    assert!(safe_private_tag(PET, tags::PATIENT_NAME).is_none());
    assert!(safe_private_tag(PET, Tag::new(0x7052, 0x1000)).is_none());
}

proptest! {
    // Covers: REQ-DEID-0001
    #[test]
    fn every_row_is_found_by_its_tag_in_any_block(
        index in 0..safe_private_attributes().len(),
        block in 0x10..=0xFF_u16,
    ) {
        let row = &safe_private_attributes()[index];
        let tag = Tag::new(row.group, block << 8 | u16::from(row.element));
        let found = safe_private_tag(row.creator, tag);
        prop_assert!(found.is_some_and(|f| std::ptr::eq(f, row)), "{tag} of {:?}", row.creator);
    }

    // Covers: REQ-DEID-0001
    #[test]
    fn a_changed_creator_is_not_found(index in 0..safe_private_attributes().len(), suffix in "[ a-z]{1,3}") {
        let row = &safe_private_attributes()[index];
        let creator = format!("{}{suffix}", row.creator);
        prop_assert!(safe_private(&creator, row.group, row.element).is_none());
        let lower = row.creator.to_lowercase();
        if lower != row.creator {
            prop_assert!(safe_private(&lower, row.group, row.element).is_none());
        }
    }
}
