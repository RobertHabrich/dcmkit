//! The library's own table beside PS3.15 Table E.1-1, and the removal of the attributes the
//! dictionary does not know (REQ-DEID-0002, ADR 0011): the rows, what de-identification makes of
//! them, and a profile by the standard's table alone.

use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::deid::{
    Action, AdditionalRule, Deidentifier, Mapping, MappingError, MemoryMapping, Options, Profile,
    ProfileOption, Target, additional_action_for, additional_rule_for, additional_rules, rule_for,
    rules,
};
use dcmkit::dictionary::{self, EDITION, tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Value};
use dcmkit::parser::{EditOptions, ReadOptions, WriteOptions, read_file, write_file};
use dcmkit_edit_oracle::{ChangeKind, changes};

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

/// The replacements of a [`MemoryMapping`], a shift of ten days back, and `CLEANED` for whatever is
/// cleaned.
struct Cleaning(MemoryMapping);

impl Cleaning {
    fn new() -> Cleaning {
        Cleaning(MemoryMapping::new())
    }
}

impl Mapping for Cleaning {
    fn uid(&mut self, original: &str) -> Result<Uid, MappingError> {
        self.0.uid(original)
    }
    fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError> {
        self.0.dummy(vr, original)
    }
    fn date_shift(&mut self, _: &[u8]) -> Result<i32, MappingError> {
        Ok(-10)
    }
    fn clean(&mut self, _: Tag, _: Vr, _: &[u8]) -> Result<Option<String>, MappingError> {
        Ok(Some("CLEANED".to_owned()))
    }
}

/// An original value of `vr`, which no replacement is.
fn original(vr: Vr) -> &'static [u8] {
    match vr {
        Vr::Da => b"20240301",
        Vr::Tm => b"101500",
        Vr::Dt => b"20240301101500",
        Vr::Ui => b"1.2.826.0.1.3680043.2.1125.77 ",
        Vr::Ur => b"https://hospital.example/doe",
        _ => b"QZXJQZXJ",
    }
}

/// A sequence neither table lists, whose items are gone through.
const KEPT_SEQUENCE: Tag = tags::ANATOMIC_REGION_SEQUENCE;

/// `tag` with the original of its VR at the top level and in an item, de-identified by the options
/// and [`Cleaning`]: what is left of it there.
fn deidentified(tag: Tag, options: &[ProfileOption]) -> [Option<Vec<u8>>; 2] {
    let vr = vr_of(tag);
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(tag, vr, original(vr)));
    let item = set.clone();
    set.insert(DataElement::sequence(KEPT_SEQUENCE, vec![item]));
    let profile = Profile::new(options.iter().copied().collect()).unwrap();
    Deidentifier::with_mapping(profile, Cleaning::new())
        .deidentify(&mut set)
        .unwrap();
    let Value::Sequence(items) = &set.get(KEPT_SEQUENCE).unwrap().value else {
        panic!("a sequence");
    };
    [&set, &items[0]].map(|set| set.get(tag).map(|e| e.value_bytes().unwrap().to_vec()))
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

// Covers: REQ-DEID-0002
#[test]
fn the_basic_profile_leaves_no_original_value_of_a_row() {
    for row in additional_rules() {
        let tag = tag_of(row);
        for (place, left) in ["top level", "item"]
            .into_iter()
            .zip(deidentified(tag, &[]))
        {
            assert_ne!(
                left.as_deref(),
                Some(original(vr_of(tag))),
                "{}, {place}",
                row.name
            );
        }
    }
}

/// Every option acts on a row as on its counterpart: `K` keeps the value, `C` takes the mapping's,
/// or moves a date and keeps a time under Modified Dates, and any other action leaves no original.
// Covers: REQ-DEID-0002
#[test]
fn an_option_acts_on_a_row_as_on_its_counterpart() {
    for option in Options::ALL.iter() {
        let mut changed = 0;
        for row in additional_rules() {
            let tag = tag_of(row);
            let vr = vr_of(tag);
            let expected = match row.action(option.into()) {
                Action::Keep => Some(original(vr)),
                Action::Clean => match vr {
                    Vr::Da => Some(&b"20240220"[..]),
                    Vr::Dt => Some(&b"20240220101500"[..]),
                    Vr::Tm => Some(original(vr)),
                    _ => Some(&b"CLEANED"[..]),
                },
                _ => None,
            };
            for left in deidentified(tag, &[option]) {
                let left = left
                    .as_deref()
                    .map(|value| value.strip_suffix(b" ").unwrap_or(value));
                let whole = original(vr).strip_suffix(b" ").unwrap_or(original(vr));
                match expected {
                    Some(value) => {
                        let value = value.strip_suffix(b" ").unwrap_or(value);
                        assert_eq!(left, Some(value), "{} {option:?}", row.name);
                        changed += 1;
                    }
                    None => assert_ne!(left, Some(whole), "{} {option:?}", row.name),
                }
            }
        }
        let acts = !matches!(
            option,
            ProfileOption::RetainSafePrivate | ProfileOption::CleanStructuredContent
        );
        assert_eq!(changed > 0, acts, "{option:?}");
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

/// The device dates of the table: Modified Dates wins over Retain Device Identity.
// Covers: REQ-DEID-0002
#[test]
fn modified_dates_win_over_retain_device_identity() {
    let both = [
        ProfileOption::RetainDeviceIdentity,
        ProfileOption::RetainLongitudinalModifiedDates,
    ];
    let shifted = Some(b"20240220".to_vec());
    let kept = Some(b"101500".to_vec());
    assert_eq!(
        deidentified(tags::DATE_OF_GAIN_CALIBRATION, &both),
        [shifted.clone(), shifted]
    );
    assert_eq!(
        deidentified(tags::TIME_OF_GAIN_CALIBRATION, &both),
        [kept.clone(), kept]
    );
}

/// The type of the attribute itself chooses, not that of its counterpart.
// Covers: REQ-DEID-0002
#[test]
fn a_combined_code_goes_by_the_attributes_own_type() {
    for (sop_class, stays) in [
        // Type 2 of the Content Identification Macro, Type 3 of the Manufacturing 3D Model Module.
        (uids::GRAYSCALE_SOFTCOPY_PRESENTATION_STATE_STORAGE, true),
        (uids::ENCAPSULATED_STL_STORAGE, false),
    ] {
        let mut set = Dataset::new();
        set.set_uid(tags::SOP_CLASS_UID, sop_class).unwrap();
        set.set_str(tags::CONTENT_DESCRIPTION, "Mr. Doe's nodule")
            .unwrap();
        Deidentifier::new(Profile::BASIC)
            .deidentify(&mut set)
            .unwrap();
        let left = set.get(tags::CONTENT_DESCRIPTION);
        assert_eq!(left.is_some(), stays, "{sop_class}");
        if let Some(left) = left {
            assert_eq!(left.strings().unwrap(), ["DEID1"]);
        }
    }
}

// Covers: REQ-DEID-0002, REQ-DEID-0003
#[test]
fn a_uid_maps_alike_under_a_row_of_either_table() {
    let uid = "1.2.826.0.1.3680043.2.1125.77";
    let mut source = Dataset::new();
    source.set_uid(tags::SOP_INSTANCE_UID, uid).unwrap();
    let mut part = Dataset::new();
    part.set_uid(tags::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE, uid)
        .unwrap();
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    deidentifier.deidentify(&mut source).unwrap();
    deidentifier.deidentify(&mut part).unwrap();
    let source = source.get(tags::SOP_INSTANCE_UID).unwrap();
    let part = part.get(tags::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE);
    assert_eq!(part.unwrap().value_bytes(), source.value_bytes());
    assert_ne!(source.strings().unwrap(), [uid]);
}

/// What the Basic Profile, or one by Table E.1-1 alone, makes of the attribute `tag` of `value`.
fn by(profile: Profile, tag: Tag, vr: Vr, value: &[u8]) -> Vec<u8> {
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(tag, vr, value.to_vec()));
    Deidentifier::new(profile).deidentify(&mut set).unwrap();
    let left = set.get(tag).unwrap().value_bytes().unwrap();
    left.strip_suffix(b" ").unwrap_or(left).to_vec()
}

/// The vectors with a value per frame keep the number of values, the same label staying the same.
// Covers: REQ-DEID-0002, REQ-DEID-0003
#[test]
fn an_attribute_of_many_values_gets_a_dummy_for_each() {
    let labels = &b"Doe, rest\\Doe, stress\\\\Doe, rest "[..];
    let four = &b"DEID1\\DEID2\\\\DEID1"[..];
    for tag in [
        tags::FRAME_LABEL_VECTOR,
        tags::DISPLAY_WINDOW_LABEL_VECTOR,
        tags::SELECTOR_UC_VALUE,
    ] {
        let vr = vr_of(tag);
        assert_eq!(by(Profile::BASIC, tag, vr, labels), four, "{tag}");
        assert_eq!(by(Profile::BASIC, tag, vr, b"Doe "), b"DEID1");
        assert_eq!(
            by(Profile::BASIC, tag, vr, b"\\\\"),
            b"\\\\",
            "empty values"
        );
    }
    // The first and the last value empty too.
    let tag = tags::FRAME_LABEL_VECTOR;
    assert_eq!(by(Profile::BASIC, tag, Vr::Sh, b"\\Doe\\"), b"\\DEID1\\");
    // A backslash is no delimiter in the attributes, and the VRs, of one value.
    let tag = tags::SEGMENT_LABEL;
    assert_eq!(by(Profile::BASIC, tag, Vr::Lo, b"Doe\\Liver "), b"DEID1");
    let tag = tags::TEXT_VALUE;
    assert_eq!(by(Profile::BASIC, tag, Vr::Ut, b"Doe\\Liver "), b"DEID1");
    // The rows of Table E.1-1 as ever: one dummy.
    let tag = tags::SELECTOR_LO_VALUE;
    for profile in [Profile::BASIC, Profile::BASIC.table_only()] {
        assert_eq!(by(profile, tag, Vr::Lo, labels), b"DEID1");
    }
}

/// In GB18030 a two-byte character can end in the byte of a backslash (PS3.5 §6.1.2.3).
// Covers: REQ-DEID-0002
#[test]
fn the_values_are_split_by_the_character_set() {
    let mut set = Dataset::new();
    set.set_str(tags::SPECIFIC_CHARACTER_SET, "GB18030")
        .unwrap();
    let tag = tags::FRAME_LABEL_VECTOR;
    set.insert(DataElement::bytes(tag, Vr::Sh, &b"\x81\x5CA\\B"[..]));
    Deidentifier::new(Profile::BASIC)
        .deidentify(&mut set)
        .unwrap();
    assert_eq!(set.get(tag).unwrap().strings().unwrap(), ["DEID1", "DEID2"]);
}

/// Cleans a label by dropping the name before it, and has no answer for one without a name.
struct DropName(MemoryMapping, Vec<Vec<u8>>);

impl Mapping for DropName {
    fn uid(&mut self, original: &str) -> Result<Uid, MappingError> {
        self.0.uid(original)
    }
    fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError> {
        self.0.dummy(vr, original)
    }
    fn date_shift(&mut self, patient_id: &[u8]) -> Result<i32, MappingError> {
        self.0.date_shift(patient_id)
    }
    fn clean(&mut self, _: Tag, _: Vr, value: &[u8]) -> Result<Option<String>, MappingError> {
        self.1.push(value.to_vec());
        let text = String::from_utf8_lossy(value);
        Ok(text.strip_prefix("Doe ").map(str::to_owned))
    }
}

/// `C` keeps the number of values: the mapping is asked for each, and one it cannot clean gives the
/// whole attribute the Basic Profile's action.
// Covers: REQ-DEID-0002
#[test]
fn an_attribute_of_many_values_is_cleaned_value_by_value() {
    let clean = |tag: Tag, value: &[u8]| {
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(tag, vr_of(tag), value.to_vec()));
        let profile = Profile::new(ProfileOption::CleanDescriptors.into()).unwrap();
        let mapping = DropName(MemoryMapping::new(), Vec::new());
        let mut deidentifier = Deidentifier::with_mapping(profile, mapping);
        deidentifier.deidentify(&mut set).unwrap();
        let left = set.get(tag).map(|element| {
            let bytes = element.value_bytes().unwrap();
            String::from_utf8(bytes.to_vec())
                .unwrap()
                .trim_end()
                .to_owned()
        });
        (left, deidentifier.into_mapping().1)
    };
    let some = |text: &str| Some(text.to_owned());
    for tag in [
        tags::FRAME_LABEL_VECTOR,
        tags::DISPLAY_WINDOW_LABEL_VECTOR,
        tags::SELECTOR_UC_VALUE,
    ] {
        let (left, asked) = clean(tag, b"Doe rest\\\\Doe stress ");
        assert_eq!(left, some("rest\\\\stress"), "{tag}");
        assert_eq!(
            asked,
            [&b"Doe rest"[..], b"Doe stress"],
            "not for the empty"
        );
        let (left, _) = clean(tag, b"Doe rest\\Mr. Doe\\\\Doe rest");
        assert_eq!(left, some("DEID1\\DEID2\\\\DEID1"), "{tag}");
        let (left, asked) = clean(tag, b"\\\\");
        assert_eq!((left, asked.len()), (some("\\\\"), 0), "{tag}");
    }
    // `X` in the Basic Profile: the whole attribute goes.
    let tag = tags::FRAME_OF_INTEREST_DESCRIPTION;
    assert_eq!(clean(tag, b"Doe rest\\Doe stress ").0, some("rest\\stress"));
    assert_eq!(clean(tag, b"Doe rest\\Mr. Doe").0, None);
    // An attribute of Table E.1-1 is asked about as a whole, as ever.
    let (left, asked) = clean(tags::SELECTOR_LO_VALUE, b"Mr. A\\Mr. B ");
    assert_eq!(left, some("DEID1"));
    assert_eq!(asked, [&b"Mr. A\\Mr. B"[..]]);
}

/// Gives every value the same dummy.
struct Same<'a>(&'a str);

impl Mapping for Same<'_> {
    fn uid(&mut self, _: &str) -> Result<Uid, MappingError> {
        Uid::generate().map_err(MappingError::new)
    }
    fn dummy(&mut self, _: Vr, _: &[u8]) -> Result<String, MappingError> {
        Ok(self.0.to_owned())
    }
    fn date_shift(&mut self, _: &[u8]) -> Result<i32, MappingError> {
        Ok(0)
    }
}

/// The dummies are measured as encoded, without a delimiter after the last: 65534 bytes fit.
// Covers: REQ-DEID-0002
#[test]
fn dummies_fit_up_to_the_last_byte() {
    let tag = tags::FRAME_LABEL_VECTOR;
    let count = |dummy: &str, count: usize| {
        let mut set = Dataset::new();
        set.set_str(tags::SPECIFIC_CHARACTER_SET, "ISO_IR 100")
            .unwrap();
        let labels = vec!["a"; count].join("\\").into_bytes();
        set.insert(DataElement::bytes(tag, Vr::Sh, labels));
        Deidentifier::with_mapping(Profile::BASIC, Same(dummy))
            .deidentify(&mut set)
            .unwrap();
        let left = set.get(tag).unwrap().value_bytes().unwrap();
        (left.split(|&b| b == b'\\').count(), left.len())
    };
    // `most` dummies of `width` bytes and `most - 1` delimiters fill the 65534 bytes of a value,
    // when `(width + 1) * most` is 65535: 13107 of 4 bytes. Under Miri, where a value takes about
    // a hundredth of a second (a letter of Latin-1 four times that), 3855 of 16 (the most an SH
    // value has) with one letter beyond ASCII, and two of the
    // three cases.
    let (width, most) = if cfg!(miri) { (16, 3_855) } else { (4, 13_107) };
    assert_eq!((width + 1) * most, 65_535);
    let plain = "D".repeat(width);
    // Under Miri the fit is shown with the letters below alone.
    if !cfg!(miri) {
        assert_eq!(count(&plain, most), (most, 65_534));
    }
    assert_eq!(count(&plain, most + 1), (1, width));
    // Of one byte each in Latin-1, of two in UTF-8.
    let letters = if cfg!(miri) {
        "\u{e4}"
    } else {
        "\u{e4}\u{f6}\u{fc}"
    };
    let umlauts = format!("{letters}{}", "D".repeat(width - letters.chars().count()));
    assert_eq!(count(&umlauts, most), (most, 65_534));
}

/// Dummies longer than the labels they replace must not make a value Explicit VR cannot hold.
// Covers: REQ-DEID-0002
#[test]
fn dummies_that_would_not_fit_the_value_are_one() {
    let labels = |count: usize| {
        let labels: Vec<String> = (0..count).map(|label| format!("{label:x}")).collect();
        let mut value = labels.join("\\").into_bytes();
        value.resize(value.len().next_multiple_of(2), b' ');
        value
    };
    let tag = tags::FRAME_LABEL_VECTOR;
    let count = |value: &[u8]| value.split(|&b| b == b'\\').count();
    if cfg!(miri) {
        // The dummies are of 16 bytes, so that fewer values do: 3000 of them fit (51000 bytes),
        // and 4000 do not, though their labels of a byte each would.
        let sixteen = "D".repeat(16);
        let by_sixteen = |labels: usize| {
            let mut set = Dataset::new();
            let value = vec!["a"; labels].join("\\").into_bytes();
            set.insert(DataElement::bytes(tag, Vr::Sh, value));
            Deidentifier::with_mapping(Profile::BASIC, Same(&sixteen))
                .deidentify(&mut set)
                .unwrap();
            set.get(tag).unwrap().value_bytes().unwrap().to_vec()
        };
        assert_eq!(count(&by_sixteen(3000)), 3000);
        assert_eq!(count(&by_sixteen(4000)), 1);
        return;
    }
    let most = by(Profile::BASIC, tag, Vr::Sh, &labels(6000));
    assert_eq!(count(&most), 6000);
    let long = labels(9000);
    assert!(long.len() < 65_534, "the labels fit");
    assert_eq!(count(&by(Profile::BASIC, tag, Vr::Sh, &long)), 1);
}

/// A TEXT Content Item of a private concept, which Table E.3.4-1 does not list.
fn text_item() -> Dataset<'static> {
    let mut name = Dataset::new();
    name.set_str(tags::CODE_VALUE, "NOTE").unwrap();
    name.set_str(tags::CODING_SCHEME_DESIGNATOR, "99ACME")
        .unwrap();
    let mut item = Dataset::new();
    item.set_str(tags::VALUE_TYPE, "TEXT").unwrap();
    item.set_sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, vec![name])
        .unwrap();
    item.set_str(tags::TEXT_VALUE, ALLERGIC).unwrap();
    item
}

const ALLERGIC: &str = "Mr. Doe is allergic";

/// The Text Value of [`text_item`] at `path`, the sequences around it, de-identified by `options`.
fn text_at(path: &[Tag], options: &[ProfileOption]) -> String {
    let mut set = text_item();
    for &tag in path.iter().rev() {
        let mut outer = Dataset::new();
        outer.set_sequence(tag, vec![set]).unwrap();
        set = outer;
    }
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    let profile = Profile::new(options.iter().copied().collect()).unwrap();
    Deidentifier::with_mapping(profile, Cleaning::new())
        .deidentify(&mut set)
        .unwrap();
    let mut level = &set;
    for &tag in path {
        let Value::Sequence(items) = &level.get(tag).unwrap().value else {
            panic!("a sequence");
        };
        level = &items[0];
    }
    level.get(tags::TEXT_VALUE).unwrap().strings().unwrap()[0].to_string()
}

/// The text of a Content Item in a sequence that no table lists, and that the Clean Structured
/// Content Option does not go through, does not survive.
// Covers: REQ-DEID-0002
#[test]
fn a_text_value_outside_the_content_trees_gets_a_dummy() {
    use ProfileOption::{CleanDescriptors, CleanStructuredContent};
    let protocol = tags::PERFORMED_PROTOCOL_CODE_SEQUENCE;
    for path in [
        &[protocol, tags::PROTOCOL_CONTEXT_SEQUENCE][..],
        &[
            protocol,
            tags::PROTOCOL_CONTEXT_SEQUENCE,
            tags::CONTENT_ITEM_MODIFIER_SEQUENCE,
        ],
        &[
            tags::SPECIMEN_DESCRIPTION_SEQUENCE,
            tags::SPECIMEN_LOCALIZATION_CONTENT_ITEM_SEQUENCE,
        ],
        &[
            tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE,
            tags::QUANTITY_DEFINITION_SEQUENCE,
        ],
        &[tags::PROCEDURE_STEP_PROGRESS_PARAMETERS_SEQUENCE],
        &[],
        // In a content tree, but of a sequence the option does not go through as content.
        &[
            tags::ACQUISITION_CONTEXT_SEQUENCE,
            tags::CONCEPT_CODE_SEQUENCE,
            tags::PROTOCOL_CONTEXT_SEQUENCE,
        ],
    ] {
        if path.first() != Some(&tags::ACQUISITION_CONTEXT_SEQUENCE) {
            assert_eq!(text_at(path, &[]), "DEID1", "{path:?}");
            assert_eq!(text_at(path, &[CleanDescriptors]), "CLEANED", "{path:?}");
        }
        assert_eq!(
            text_at(path, &[CleanStructuredContent]),
            "DEID1",
            "{path:?}"
        );
        assert_eq!(
            text_at(path, &[CleanStructuredContent, CleanDescriptors]),
            "CLEANED",
            "{path:?}"
        );
    }
}

/// In a Content Item that the Clean Structured Content Option goes through, the row does not act:
/// an unlisted one keeps its text. Without the option, the sequence is `D`, and the text a dummy.
// Covers: REQ-DEID-0002
#[test]
fn the_row_of_text_value_does_not_act_in_a_content_tree() {
    use ProfileOption::{CleanDescriptors, CleanStructuredContent};
    let content = tags::CONTENT_SEQUENCE;
    for path in [
        &[content][..],
        &[content, content],
        &[content, tags::CONTENT_ITEM_MODIFIER_SEQUENCE],
        &[tags::ACQUISITION_CONTEXT_SEQUENCE],
        &[
            tags::SPECIMEN_DESCRIPTION_SEQUENCE,
            tags::SPECIMEN_PREPARATION_SEQUENCE,
            tags::SPECIMEN_PREPARATION_STEP_CONTENT_ITEM_SEQUENCE,
        ],
    ] {
        for options in [
            &[CleanStructuredContent][..],
            &[CleanStructuredContent, CleanDescriptors],
        ] {
            assert_eq!(text_at(path, options), ALLERGIC, "{path:?} {options:?}");
        }
        if path[0] == content {
            assert!(text_at(path, &[]).starts_with("DEID"), "{path:?}");
            assert!(
                text_at(path, &[CleanDescriptors]).starts_with("DEID"),
                "{path:?}"
            );
        }
    }
}

/// The reviewed attributes no row covers because their group is removed whole are gone wherever
/// items are gone through: in a kept sequence, one that is `D`, a content tree, and a private one.
// Covers: REQ-DEID-0002
#[test]
fn the_groups_with_no_place_in_a_data_set_are_removed_at_every_depth() {
    let private = Tag::new(0x2001, 0x905F);
    let foreign: Vec<Tag> = dictionary::entries()
        .iter()
        .filter(|entry| matches!(entry.tag.group, 0x0000 | 0x0002 | 0x0004))
        .filter(|entry| entry.vr() != Some(Vr::Sq))
        .map(|entry| entry.tag)
        .collect();
    assert!(foreign.len() > 50);
    let mut item = Dataset::new();
    item.set_str(tags::MODALITY, "CT").unwrap();
    for &tag in &foreign {
        item.insert(DataElement::bytes(tag, vr_of(tag), &b"QZXJ"[..]));
    }
    let places = [
        KEPT_SEQUENCE,
        tags::CONTENT_SEQUENCE,
        tags::ACQUISITION_CONTEXT_SEQUENCE,
        private,
    ];
    for table_only in [false, true] {
        let mut set = item.clone();
        let creator = Tag::new(0x2001, 0x0090);
        let name = &b"Philips Imaging DD 001"[..];
        set.insert(DataElement::bytes(creator, Vr::Lo, name));
        for tag in places {
            set.insert(DataElement::sequence(tag, vec![item.clone()]));
        }
        let options = [
            ProfileOption::CleanStructuredContent,
            ProfileOption::RetainSafePrivate,
        ];
        let mut profile = Profile::new(options.into_iter().collect()).unwrap();
        if table_only {
            profile = profile.table_only();
        }
        Deidentifier::new(profile).deidentify(&mut set).unwrap();
        for tag in places {
            let Value::Sequence(items) = &set.get(tag).expect("stays").value else {
                panic!("a sequence");
            };
            let left: Vec<Tag> = items[0].iter().map(|element| element.tag).collect();
            assert_eq!(left, [tags::MODALITY], "{tag}");
        }
        assert!(foreign.iter().all(|&tag| set.get(tag).is_none()));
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

/// Attributes of standard groups this edition does not define: a text, an unread sequence, one in a
/// group it does not have, and one past the range of the overlay groups.
fn unknown() -> [DataElement<'static>; 4] {
    let mut item = Dataset::new();
    item.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    let elements = [
        DataElement::bytes(Tag::new(0x0010, 0x0FF0), Vr::Lo, &b"Doe^John"[..]),
        DataElement::sequence(Tag::new(0x0040, 0xFFF0), vec![item]).into_owned(),
        DataElement::bytes(Tag::new(0x0066, 0xFFF1), Vr::Un, &b"Doe^John"[..]),
        DataElement::bytes(Tag::new(0x6020, 0x0010), Vr::Us, vec![2, 0]),
    ];
    for element in &elements {
        assert!(dictionary::get(element.tag).is_none(), "{}", element.tag);
        assert!(rule_for(element.tag).is_none(), "{}", element.tag);
        assert!(
            additional_rule_for(element.tag).is_none(),
            "{}",
            element.tag
        );
    }
    elements
}

/// A CT with kept attributes at the top level and in an item, `extra` added to both.
fn instance(extra: &[DataElement<'static>]) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_str(tags::CODE_MEANING, "Chest").unwrap();
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1")
        .unwrap();
    set.set_str(tags::MODALITY, "CT").unwrap();
    set.set_str(tags::BODY_PART_EXAMINED, "HEAD").unwrap();
    // A Group Length, which the dictionary does not list, is not an unknown attribute.
    let length = Tag::new(0x0018, 0x0000);
    set.insert(DataElement::bytes(length, Vr::Ul, vec![12, 0, 0, 0]));
    for element in extra {
        item.insert(element.clone());
        set.insert(element.clone());
    }
    set.insert(DataElement::sequence(KEPT_SEQUENCE, vec![item]));
    set.insert(DataElement::bytes(
        tags::PIXEL_DATA,
        Vr::Ow,
        vec![1, 2, 3, 4],
    ));
    set
}

// Covers: REQ-DEID-0002
#[test]
fn an_attribute_the_dictionary_does_not_know_is_removed_under_every_option() {
    let modified = ProfileOption::RetainLongitudinalModifiedDates;
    for options in [Options::NONE, Options::ALL.without(modified)] {
        let mut deidentifier = Deidentifier::new(Profile::new(options).unwrap());
        let mut with = instance(&unknown());
        let mut without = instance(&[]);
        deidentifier.deidentify(&mut with).unwrap();
        deidentifier.deidentify(&mut without).unwrap();
        assert_eq!(with, without, "{options:?}");
        assert!(with.get(Tag::new(0x0018, 0x0000)).is_some());
    }

    // Inside a sequence that is `D` too, where one of the table's own would get a dummy.
    let mut set = Dataset::new();
    let mut item = Dataset::new();
    item.set_str(tags::CODE_MEANING, "Doe, John").unwrap();
    for element in unknown() {
        item.insert(element);
    }
    set.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    Deidentifier::new(Profile::BASIC)
        .deidentify(&mut set)
        .unwrap();
    let Value::Sequence(items) = &set.get(tags::CONTENT_SEQUENCE).unwrap().value else {
        panic!("a sequence");
    };
    let left: Vec<Tag> = items[0].iter().map(|element| element.tag).collect();
    assert_eq!(left, [tags::CODE_MEANING]);
}

fn part10(set: Dataset<'_>) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    write_file(&file, explicit, WriteOptions::new())
        .unwrap()
        .bytes
}

// Covers: REQ-DEID-0002, REQ-DEID-0005
#[test]
fn an_unknown_attribute_is_removed_through_the_edit_and_nothing_else_changes() {
    let (read, edit) = (ReadOptions::new(), EditOptions::new());
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    let bytes = part10(instance(&unknown()));
    let out = deidentifier.deidentify_bytes(&bytes, &read, &edit).unwrap();
    let without = part10(instance(&[]));
    let expected = deidentifier
        .deidentify_bytes(&without, &read, &edit)
        .unwrap();
    assert_eq!(out, expected, "as if they had never been there");

    let removed: Vec<Tag> = changes(&bytes, &out, &read, &edit)
        .unwrap()
        .iter()
        .filter(|change| change.kind == ChangeKind::Removed)
        .filter_map(|change| change.path.steps().last())
        .map(|step| step.tag)
        .filter(|&tag| tag != tags::FILE_META_INFORMATION_GROUP_LENGTH)
        .collect();
    let tags = unknown().map(|element| element.tag);
    for tag in tags {
        assert_eq!(removed.iter().filter(|&&t| t == tag).count(), 2, "{tag}");
    }
    assert_eq!(removed.len(), 2 * tags.len(), "{removed:?}");
}

/// By Table E.1-1 alone: the rows of the other table and the unknown attributes stay, the
/// standard's own rows act as ever, and the method says nothing of another table.
// Covers: REQ-DEID-0002, REQ-DEID-0004
#[test]
fn a_profile_by_the_table_alone_keeps_what_it_does_not_list() {
    let mut extra: Vec<DataElement<'static>> = additional_rules()
        .iter()
        .map(|row| {
            let vr = vr_of(tag_of(row));
            DataElement::bytes(tag_of(row), vr, original(vr))
        })
        .collect();
    extra.extend(unknown());
    let profile = Profile::BASIC.table_only();
    let mut deidentifier = Deidentifier::new(profile);

    let mut set = instance(&extra);
    set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    let bytes = part10(set.clone());
    deidentifier.deidentify(&mut set).unwrap();
    let out = deidentifier
        .deidentify_bytes(&bytes, &ReadOptions::new(), &EditOptions::new())
        .unwrap();
    let out = read_file(&out).unwrap();

    for set in [&set, &out.dataset] {
        assert_eq!(set.get(tags::PATIENT_NAME).unwrap().value_len(), 0);
        let Value::Sequence(items) = &set.get(KEPT_SEQUENCE).unwrap().value else {
            panic!("a sequence");
        };
        for element in &extra {
            for level in [set, &items[0]] {
                let left = level
                    .get(element.tag)
                    .unwrap_or_else(|| panic!("{} stays", element.tag));
                // The items of the unknown sequence are gone through, as those of any kept one.
                if element.vr != Vr::Sq {
                    assert_eq!(left.value, element.value, "{}", element.tag);
                }
            }
        }
        let method = set.get(tags::DEIDENTIFICATION_METHOD).unwrap();
        assert_eq!(
            method.strings().unwrap(),
            [
                "Basic Application Confidentiality Profile",
                "dcmkit: pixel data not examined"
            ]
        );
    }
}

// Covers: REQ-DEID-0004
#[test]
fn the_method_names_the_table_each_time_it_was_applied() {
    let basic = "Basic Application Confidentiality Profile";
    let additional = format!("dcmkit additional attributes, DICOM {EDITION}");
    let pixels = "dcmkit: pixel data not examined";
    let mut set = instance(&[]);
    Deidentifier::new(Profile::BASIC)
        .deidentify(&mut set)
        .unwrap();
    Deidentifier::new(Profile::BASIC.table_only())
        .deidentify(&mut set)
        .unwrap();
    Deidentifier::new(Profile::BASIC)
        .deidentify(&mut set)
        .unwrap();
    let method = set.get(tags::DEIDENTIFICATION_METHOD).unwrap();
    assert_eq!(
        method.strings().unwrap(),
        [
            basic,
            &additional,
            pixels,
            basic,
            pixels,
            basic,
            &additional,
            pixels
        ]
    );
    let codes = set
        .get(tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE)
        .unwrap();
    let Value::Sequence(codes) = &codes.value else {
        panic!("a sequence");
    };
    assert_eq!(codes.len(), 3, "no code of the library's own");
}
