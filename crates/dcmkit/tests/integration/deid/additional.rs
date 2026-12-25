//! The rows of the library's own table beside PS3.15 Table E.1-1 (REQ-DEID-0002, ADR 0011).

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{
    Action, AdditionalRule, Options, ProfileOption, Target, additional_action_for,
    additional_rule_for, additional_rules, rule_for, rules,
};
use dcmkit::dictionary::{self, tags};

/// The tag of a row, a repeating group's lowest.
fn tag_of(row: &AdditionalRule) -> Tag {
    match row.target {
        Target::Tag(tag) | Target::Masked { tag, .. } => tag,
        other => panic!("{}: {other:?}", row.name),
    }
}

fn vr_of(tag: Tag) -> Vr {
    dictionary::get(tag)
        .and_then(dictionary::Entry::vr)
        .unwrap_or_else(|| panic!("{tag} has a VR"))
}

fn is_date(vr: Vr) -> bool {
    matches!(vr, Vr::Da | Vr::Dt | Vr::Tm)
}

fn has(row: &AdditionalRule, option: ProfileOption) -> bool {
    row.counterpart.options.iter().any(|&(o, _)| o == option)
}

// Covers: REQ-DEID-0002
#[test]
fn every_row_is_beyond_the_standards_table_and_leads_into_it() {
    assert!(additional_rules().is_sorted_by_key(tag_of));
    assert!(additional_rules().is_sorted_by_key(|row| matches!(row.target, Target::Masked { .. })));
    let mut found = 0;
    for row in additional_rules() {
        let tag = tag_of(row);
        assert!(
            rule_for(tag).is_none(),
            "{} is in Table E.1-1 now",
            row.name
        );
        let entry = dictionary::get(tag).unwrap_or_else(|| panic!("{} is known", row.name));
        assert_eq!(row.name, entry.name);
        match row.target {
            Target::Masked { mask, .. } => assert_eq!(mask, entry.tag_mask, "{}", row.name),
            _ => assert!(!entry.is_repeating(), "{}", row.name),
        }
        assert!(
            rules()
                .iter()
                .any(|rule| std::ptr::eq(rule, row.counterpart)),
            "{}",
            row.name
        );
        assert_eq!(additional_rule_for(tag), Some(row));
        found += 1;
    }
    assert!(found > 200, "{found} rows");
}

/// A counterpart fits the VR: `U` is for UIDs, and a date is kept or moved with the others.
// Covers: REQ-DEID-0002
#[test]
fn every_counterpart_suits_the_attribute() {
    for row in additional_rules() {
        let vr = vr_of(tag_of(row));
        assert_eq!(
            row.counterpart.basic == Action::Uid,
            vr == Vr::Ui,
            "{}",
            row.name
        );
        for option in [
            ProfileOption::RetainLongitudinalFullDates,
            ProfileOption::RetainLongitudinalModifiedDates,
        ] {
            assert_eq!(has(row, option), is_date(vr), "{} {option:?}", row.name);
        }
        for option in [
            ProfileOption::RetainSafePrivate,
            ProfileOption::CleanStructuredContent,
        ] {
            assert!(!has(row, option), "{} {option:?}", row.name);
        }
    }
}

/// Rows by the option that is to act on them, so that a counterpart of the wrong kind is found.
// Covers: REQ-DEID-0002
#[test]
fn the_rows_go_by_the_option_of_their_kind() {
    use ProfileOption::{
        CleanDescriptors, CleanGraphics, RetainDeviceIdentity, RetainInstitutionIdentity,
        RetainLongitudinalFullDates, RetainUids,
    };
    for (tag, option) in [
        (tags::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE, RetainUids),
        (tags::TARGET_FRAME_OF_REFERENCE_UID, RetainUids),
        (tags::CONTEXT_GROUP_EXTENSION_CREATOR_UID, RetainUids),
        (
            tags::PIXEL_SPACING_CALIBRATION_DESCRIPTION,
            CleanDescriptors,
        ),
        (tags::PATIENT_RELIABILITY_INDICATOR, CleanDescriptors),
        (tags::SYSTEM_STATUS_COMMENT, CleanDescriptors),
        (tags::TEXT_VALUE, CleanDescriptors),
        (tags::RETRIEVE_LOCATION_UID, RetainUids),
        (tags::RETRIEVE_LOCATION_UID, RetainDeviceIdentity),
        (tags::DEVICE_ID, RetainDeviceIdentity),
        (tags::NTP_SOURCE_ADDRESS, RetainDeviceIdentity),
        (tags::RADIATION_MACHINE_NAME, RetainDeviceIdentity),
        (tags::APPLICATOR_ID, RetainDeviceIdentity),
        (
            tags::HANGING_PROTOCOL_USER_GROUP_NAME,
            RetainInstitutionIdentity,
        ),
        (tags::SEGMENT_LABEL, CleanDescriptors),
        (tags::SEGMENT_DESCRIPTION, CleanDescriptors),
        (tags::CONTENT_DESCRIPTION, CleanDescriptors),
        (tags::TRACKING_ID, CleanDescriptors),
        (tags::OVERLAY_LABEL, CleanGraphics),
        (tags::STUDY_UPDATE_DATE_TIME, RetainLongitudinalFullDates),
    ] {
        let basic = additional_action_for(tag, Options::NONE).unwrap();
        let action = additional_action_for(tag, option.into()).unwrap();
        assert!(!matches!(basic, Action::Keep | Action::Clean), "{tag}");
        assert!(
            matches!(action, Action::Keep | Action::Clean),
            "{tag}: {action}"
        );
    }
    // Who and where the patient is, a document's own number, and links to originals, no option
    // keeps.
    for tag in [
        tags::PATIENT_BIRTH_DATE_IN_ALTERNATIVE_CALENDAR,
        tags::PATIENT_DEATH_DATE_IN_ALTERNATIVE_CALENDAR,
        tags::BREED_REGISTRATION_NUMBER,
        tags::HL7_INSTANCE_IDENTIFIER,
        tags::CONTACT_DISPLAY_NAME,
        tags::CONTACT_URI,
        tags::RETRIEVE_URL,
        tags::RETRIEVE_URI,
        tags::PIXEL_DATA_PROVIDER_URL,
        tags::FILE_ACCESS_URI,
    ] {
        assert_eq!(additional_rule_for(tag).unwrap().counterpart.options, []);
    }
}

/// As wide as the rows of Table E.1-1 for the overlays ([`Target::Masked`]).
// Covers: REQ-DEID-0002
#[test]
fn the_overlay_rows_match_every_even_group() {
    for group in [0x6000, 0x6002, 0x601E, 0x6020, 0x60FE] {
        for (element, name) in [(0x0022, "Overlay Description"), (0x1500, "Overlay Label")] {
            let row = additional_rule_for(Tag::new(group, element)).expect(name);
            assert_eq!(row.name, name);
            assert_eq!(row.counterpart.name, "Overlay Comments");
        }
    }
    for tag in [
        Tag::new(0x6001, 0x1500),
        Tag::new(0x6000, 0x1501),
        Tag::new(0x6100, 0x1500),
    ] {
        assert!(additional_rule_for(tag).is_none(), "{tag}");
    }
}
