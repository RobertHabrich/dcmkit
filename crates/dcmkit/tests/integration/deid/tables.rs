//! The generated tables of PS3.15 Table E.1-1, checked against rows of the standard and against
//! the facts the lookups rely on.

use std::collections::HashSet;

use dcmkit::core::Tag;
use dcmkit::deid::{Action, Options, ProfileOption, Rule, Target, action_for, rule_for, rules};
use dcmkit::dictionary::tags;
use proptest::prelude::*;

const ALL_OPTIONS: [ProfileOption; 10] = [
    ProfileOption::RetainSafePrivate,
    ProfileOption::RetainUids,
    ProfileOption::RetainDeviceIdentity,
    ProfileOption::RetainInstitutionIdentity,
    ProfileOption::RetainPatientCharacteristics,
    ProfileOption::RetainLongitudinalFullDates,
    ProfileOption::RetainLongitudinalModifiedDates,
    ProfileOption::CleanDescriptors,
    ProfileOption::CleanStructuredContent,
    ProfileOption::CleanGraphics,
];

fn rule(tag: Tag) -> &'static Rule {
    rule_for(tag).unwrap_or_else(|| panic!("{tag} is in Table E.1-1"))
}

// Covers: REQ-DEID-0001
#[test]
fn every_row_of_table_e_1_1_is_generated() {
    assert_eq!(rules().len(), 657);
    let tagged = rules()
        .iter()
        .filter(|r| matches!(r.target, Target::Tag(_)))
        .count();
    assert_eq!(tagged, 653);
    assert_eq!(rules()[0].name, "Accession Number", "the standard's order");
}

// Covers: REQ-DEID-0001
#[test]
fn every_rule_has_its_own_target_and_is_found_by_it() {
    let mut seen = HashSet::new();
    for rule in rules() {
        assert!(seen.insert(rule.target), "{} twice", rule.name);
        if let Target::Tag(tag) = rule.target {
            assert!(!tag.is_private(), "{}", rule.name);
            assert!(std::ptr::eq(rule_for(tag).unwrap(), rule), "{}", rule.name);
        }
    }
}

// Covers: REQ-DEID-0001
#[test]
fn basic_profile_actions() {
    let accession = rule(tags::ACCESSION_NUMBER);
    assert_eq!(accession.name, "Accession Number");
    assert_eq!(accession.basic, Action::Zero);
    assert!(!accession.retired);
    assert!(accession.in_standard_composite_iod);
    assert_eq!(accession.options, []);
    assert_eq!(accession.action(Options::ALL), Action::Zero);

    assert_eq!(
        action_for(tags::STUDY_INSTANCE_UID, Options::NONE),
        Some(Action::Uid)
    );
    assert_eq!(
        action_for(tags::STUDY_INSTANCE_UID, ProfileOption::RetainUids.into()),
        Some(Action::Keep)
    );
    let acquisition_comments = rule(tags::ACQUISITION_COMMENTS);
    assert!(acquisition_comments.retired);
    assert!(!acquisition_comments.in_standard_composite_iod);
}

// Covers: REQ-DEID-0001
#[test]
fn longitudinal_options_on_a_date() {
    let date = rule(tags::ACQUISITION_DATE);
    assert_eq!(date.basic, Action::RemoveOrZero);
    let full = Options::from(ProfileOption::RetainLongitudinalFullDates);
    let modified = Options::from(ProfileOption::RetainLongitudinalModifiedDates);
    assert_eq!(date.action(Options::NONE), Action::RemoveOrZero);
    assert_eq!(date.action(full), Action::Keep);
    assert_eq!(date.action(modified), Action::Clean);
    // Mutually exclusive (§E.3.6); the table layer answers with the earlier column.
    assert_eq!(date.action(full.union(modified)), Action::Keep);
}

// Covers: REQ-DEID-0001
#[test]
fn retain_patient_characteristics() {
    let options = Options::from(ProfileOption::RetainPatientCharacteristics);
    assert_eq!(
        action_for(tags::PATIENT_AGE, Options::NONE),
        Some(Action::Remove)
    );
    assert_eq!(action_for(tags::PATIENT_AGE, options), Some(Action::Keep));
}

// Covers: REQ-DEID-0001
#[test]
fn private_attributes() {
    let private = rule(Tag::new(0x0009, 0x1001));
    assert_eq!(private.target, Target::Private);
    assert_eq!(private.name, "Private Attributes");
    assert_eq!(private.basic, Action::Remove);
    assert_eq!(
        private.action(ProfileOption::RetainSafePrivate.into()),
        Action::Clean
    );
    // Creator elements and odd groups of repeating-group numbers are private too.
    assert!(std::ptr::eq(rule(Tag::new(0x0029, 0x0010)), private));
    assert!(std::ptr::eq(rule(Tag::new(0x6001, 0x3000)), private));
}

// Covers: REQ-DEID-0001
#[test]
fn repeating_groups() {
    let overlay = rule(Tag::new(0x6002, 0x3000));
    assert_eq!(overlay.name, "Overlay Data");
    assert_eq!(
        overlay.target,
        Target::Masked {
            tag: tags::OVERLAY_DATA,
            mask: 0xFF00_FFFF
        }
    );
    assert!(std::ptr::eq(rule(tags::OVERLAY_DATA), overlay));
    assert_eq!(
        overlay.action(ProfileOption::CleanGraphics.into()),
        Action::Clean
    );
    assert_eq!(rule(Tag::new(0x601E, 0x4000)).name, "Overlay Comments");
    let curve = rule(Tag::new(0x5004, 0x3000));
    assert_eq!(curve.name, "Curve Data");
    assert!(curve.retired);
    assert!(std::ptr::eq(rule(Tag::new(0x50FE, 0x0005)), curve));
}

// Covers: REQ-DEID-0001
#[test]
fn repeating_groups_past_the_range_are_matched_on_purpose() {
    // The dictionary bounds the repeating groups to xx00..=xx1E (PS3.5 §7.6); de-identification
    // matches every even group the mask admits, so that a non-standard overlay or curve element
    // is removed rather than kept as an attribute the table does not list (`Target::Masked`).
    assert!(dcmkit::dictionary::get(Tag::new(0x6020, 0x3000)).is_none());
    assert!(dcmkit::dictionary::get(Tag::new(0x50FE, 0x0005)).is_none());
    let overlay = rule(tags::OVERLAY_DATA);
    for tag in [Tag::new(0x6020, 0x3000), Tag::new(0x60FE, 0x3000)] {
        assert!(std::ptr::eq(rule(tag), overlay), "{tag}");
        assert_eq!(rule(tag).basic, Action::Remove);
    }
    assert_eq!(rule(Tag::new(0x6020, 0x4000)).name, "Overlay Comments");
    let curve = rule(tags::CURVE_DATA);
    assert!(std::ptr::eq(rule(Tag::new(0x50FE, 0x0005)), curve));
    assert_eq!(curve.basic, Action::Remove);
}

// Covers: REQ-DEID-0001
#[test]
fn tags_the_table_does_not_list() {
    for tag in [
        tags::PIXEL_DATA,
        tags::ROWS,
        tags::TRANSFER_SYNTAX_UID,
        Tag::new(0x6002, 0x0010),
    ] {
        assert_eq!(rule_for(tag), None, "{tag}");
        assert_eq!(action_for(tag, Options::ALL), None, "{tag}");
    }
}

/// Where two option columns of a row disagree, [`Rule::action`]'s column order decides. Apart
/// from the mutually exclusive longitudinal pair (§E.3.6), the pinned edition has exactly these
/// disagreements: Retain Device Identity keeps (`K`) what Retain Longitudinal Temporal
/// Information With Modified Dates cleans (`C`), for eleven date and time attributes of a
/// device. An edition that adds or removes one fails here.
#[test]
fn option_columns_disagree_only_where_known() {
    let longitudinal = [
        ProfileOption::RetainLongitudinalFullDates,
        ProfileOption::RetainLongitudinalModifiedDates,
    ];
    let mut conflicts = Vec::new();
    for rule in rules() {
        let columns: Vec<ProfileOption> = rule.options.iter().map(|&(o, _)| o).collect();
        assert!(columns.is_sorted(), "{}: column order", rule.name);
        for (i, &(a, action_a)) in rule.options.iter().enumerate() {
            for &(b, action_b) in &rule.options[i + 1..] {
                if longitudinal.contains(&a) && longitudinal.contains(&b) {
                    continue;
                }
                if action_a != action_b {
                    let Target::Tag(tag) = rule.target else {
                        panic!("{}: a conflict on a pattern", rule.name);
                    };
                    conflicts.push((tag, a, action_a, b, action_b));
                }
            }
        }
    }
    conflicts.sort_by_key(|c| c.0);
    let mut expected: Vec<Tag> = vec![
        tags::BEAM_HOLD_TRANSITION_DATE_TIME,
        tags::CALIBRATION_DATE,
        tags::CALIBRATION_DATE_TIME,
        tags::CALIBRATION_TIME,
        tags::DATE_OF_INSTALLATION,
        tags::DATE_OF_MANUFACTURE,
        tags::DATE_OF_LAST_CALIBRATION,
        tags::DATE_TIME_OF_LAST_CALIBRATION,
        tags::TIME_OF_LAST_CALIBRATION,
        tags::DATE_OF_LAST_DETECTOR_CALIBRATION,
        tags::TIME_OF_LAST_DETECTOR_CALIBRATION,
    ];
    expected.sort();
    let expected: Vec<_> = expected
        .into_iter()
        .map(|tag| {
            (
                tag,
                ProfileOption::RetainDeviceIdentity,
                Action::Keep,
                ProfileOption::RetainLongitudinalModifiedDates,
                Action::Clean,
            )
        })
        .collect();
    assert_eq!(conflicts, expected);
}

/// Retain Device Identity's `K` comes before Modified Dates' `C` in column order.
#[test]
fn device_identity_and_modified_dates_on_a_calibration_date() {
    let rule = rule(tags::DATE_OF_LAST_CALIBRATION);
    let modified = Options::from(ProfileOption::RetainLongitudinalModifiedDates);
    let both = modified.with(ProfileOption::RetainDeviceIdentity);
    assert_eq!(rule.action(modified), Action::Clean);
    assert_eq!(rule.action(both), Action::Keep);
    assert_eq!(
        action_for(tags::DATE_OF_LAST_CALIBRATION, both),
        Some(Action::Keep)
    );
}

#[test]
fn every_code_is_as_table_e_1_1a_writes_it() {
    let codes = [
        (Action::Dummy, "D"),
        (Action::Zero, "Z"),
        (Action::Remove, "X"),
        (Action::Keep, "K"),
        (Action::Clean, "C"),
        (Action::Uid, "U"),
        (Action::ZeroOrDummy, "Z/D"),
        (Action::RemoveOrZero, "X/Z"),
        (Action::RemoveOrDummy, "X/D"),
        (Action::RemoveOrZeroOrDummy, "X/Z/D"),
        (Action::RemoveOrZeroOrUid, "X/Z/U*"),
    ];
    for (action, code) in codes {
        assert_eq!(action.code(), code);
        assert_eq!(action.to_string(), code);
    }
    // Every action the tables use is one of those.
    for rule in rules() {
        for action in std::iter::once(rule.basic).chain(rule.options.iter().map(|&(_, a)| a)) {
            assert!(codes.iter().any(|&(a, _)| a == action), "{}", rule.name);
        }
    }
}

#[test]
fn options_name_their_section() {
    let named: Vec<(&str, &str)> = ALL_OPTIONS
        .iter()
        .map(|o| (o.section(), o.name()))
        .collect();
    assert_eq!(named[0], ("E.3.10", "Retain Safe Private Option"));
    assert_eq!(
        named[6],
        (
            "E.3.6",
            "Retain Longitudinal Temporal Information With Modified Dates Option"
        )
    );
    assert_eq!(named[9], ("E.3.3", "Clean Graphics Option"));
    assert_eq!(
        ProfileOption::CleanDescriptors.to_string(),
        "Clean Descriptors Option"
    );
    assert_eq!(Options::ALL.iter().collect::<Vec<_>>(), ALL_OPTIONS);
    assert_eq!(Options::ALL.len(), 10);
    assert!(Options::NONE.is_empty());
    assert_eq!(Options::default(), Options::NONE);
    assert_eq!(
        format!(
            "{:?}",
            Options::NONE
                .with(ProfileOption::CleanGraphics)
                .with(ProfileOption::RetainUids)
        ),
        "{RetainUids, CleanGraphics}"
    );
}

fn options() -> impl Strategy<Value = Vec<ProfileOption>> {
    proptest::collection::vec(proptest::sample::select(ALL_OPTIONS.to_vec()), 0..12)
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// `Options` behaves as the set of the options put in it.
    #[test]
    fn options_are_a_set(a in options(), b in options(), removed in proptest::sample::select(ALL_OPTIONS.to_vec())) {
        let set_a: Options = a.iter().copied().collect();
        let set_b: Options = b.iter().copied().collect();
        let model_a: HashSet<ProfileOption> = a.iter().copied().collect();
        let model_b: HashSet<ProfileOption> = b.iter().copied().collect();
        for option in ALL_OPTIONS {
            prop_assert_eq!(set_a.contains(option), model_a.contains(&option));
            prop_assert_eq!(set_a.union(set_b).contains(option), model_a.contains(&option) || model_b.contains(&option));
            prop_assert_eq!(set_a.intersection(set_b).contains(option), model_a.contains(&option) && model_b.contains(&option));
            prop_assert_eq!(set_a.without(removed).contains(option), option != removed && model_a.contains(&option));
        }
        prop_assert_eq!(set_a.len(), model_a.len());
        prop_assert_eq!(set_a.is_empty(), model_a.is_empty());
        prop_assert_eq!(set_a.iter().collect::<Options>(), set_a);
        prop_assert!(set_a.iter().collect::<Vec<_>>().is_sorted(), "column order");
        let mut extended = set_a;
        extended.extend(b.iter().copied());
        prop_assert_eq!(extended, set_a.union(set_b));
        prop_assert_eq!(set_a.union(Options::ALL), Options::ALL);
        prop_assert_eq!(set_a.intersection(Options::NONE), Options::NONE);
    }

    /// The action is the first selected option's that the row has, in column order, or else the
    /// Basic Profile's.
    #[test]
    fn the_action_is_the_basic_or_a_selected_options(index in 0..656usize, a in options()) {
        let set: Options = a.iter().copied().collect();
        let rule = &rules()[index];
        let action = rule.action(set);
        let selected: Vec<Action> = rule.options.iter().filter(|(o, _)| set.contains(*o)).map(|&(_, a)| a).collect();
        prop_assert_eq!(action, selected.first().copied().unwrap_or(rule.basic));
    }
}
