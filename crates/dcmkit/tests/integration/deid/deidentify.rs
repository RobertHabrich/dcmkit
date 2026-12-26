//! De-identifying data sets: the actions of PS3.15 Table E.1-1 and Table E.1-1a, the options of
//! §E.3, consistent replacement across a run, and the recording of the method (§E.1.1).

use std::collections::BTreeSet;

use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::deid::{
    DeidError, Deidentifier, Mapping, MappingError, MemoryMapping, Options, Profile, ProfileOption,
    safe_private,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::ByteOrder;
use dcmkit::object::{ByteRange, DataElement, Dataset, DeferredValue, DicomFile, FileMeta, Value};
use dcmkit::parser::{EditOptions, ReadOptions, WriteOptions, read_file, write_file};

/// A data set of the SOP Class `sop_class`, with an instance and patient.
fn instance(sop_class: &str) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, sop_class).unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1")
        .unwrap();
    set.set_str(tags::PATIENT_ID, "PAT-0001").unwrap();
    set
}

fn profile(options: &[ProfileOption]) -> Profile {
    Profile::new(options.iter().copied().collect()).unwrap()
}

fn run(set: &mut Dataset<'_>, options: &[ProfileOption]) {
    Deidentifier::new(profile(options)).deidentify(set).unwrap();
}

fn strings(set: &Dataset<'_>, tag: Tag) -> Vec<String> {
    set.get(tag)
        .unwrap_or_else(|| panic!("{tag} is there"))
        .strings_in(set.character_set())
        .unwrap()
        .into_iter()
        .map(std::borrow::Cow::into_owned)
        .collect()
}

fn bytes<'s>(set: &'s Dataset<'_>, tag: Tag) -> &'s [u8] {
    set.get(tag)
        .unwrap_or_else(|| panic!("{tag} is there"))
        .value_bytes()
        .expect("bytes")
}

fn items<'s, 'a>(set: &'s Dataset<'a>, tag: Tag) -> &'s [Dataset<'a>] {
    match &set
        .get(tag)
        .unwrap_or_else(|| panic!("{tag} is there"))
        .value
    {
        Value::Sequence(items) => items,
        other => panic!("{tag} is no sequence: {other:?}"),
    }
}

/// A mapping with a fixed date shift that cleans descriptions to `CLEANED`.
struct Fixed {
    inner: MemoryMapping,
    shift: i32,
    asked: Vec<Vec<u8>>,
}

impl Fixed {
    fn new(shift: i32) -> Fixed {
        Fixed {
            inner: MemoryMapping::new(),
            shift,
            asked: Vec::new(),
        }
    }
}

impl Mapping for Fixed {
    fn uid(&mut self, original: &str) -> Result<Uid, MappingError> {
        self.inner.uid(original)
    }
    fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError> {
        self.inner.dummy(vr, original)
    }
    fn date_shift(&mut self, patient_id: &[u8]) -> Result<i32, MappingError> {
        self.asked.push(patient_id.to_vec());
        Ok(self.shift)
    }
    fn clean(&mut self, tag: Tag, _: Vr, _: &[u8]) -> Result<Option<String>, MappingError> {
        Ok((tag == tags::STUDY_DESCRIPTION).then(|| "CLEANED".to_owned()))
    }
}

// Covers: REQ-DEID-0002
#[test]
fn x_removes_and_an_option_keeps() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::PATIENT_AGE, "042Y").unwrap();
    let mut kept = set.clone();
    run(&mut set, &[]);
    assert!(set.get(tags::PATIENT_AGE).is_none(), "X");

    run(&mut kept, &[ProfileOption::RetainPatientCharacteristics]);
    assert_eq!(strings(&kept, tags::PATIENT_AGE), ["042Y"], "K");
}

// Covers: REQ-DEID-0002
#[test]
fn z_empties() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    set.set_str(tags::ACCESSION_NUMBER, "ACC123").unwrap();
    set.set_str(tags::STUDY_DATE, "20240301").unwrap();
    run(&mut set, &[]);
    for tag in [tags::PATIENT_NAME, tags::ACCESSION_NUMBER, tags::STUDY_DATE] {
        assert_eq!(set.get(tag).map(DataElement::value_len), Some(0), "{tag}");
    }
}

// Covers: REQ-DEID-0002
#[test]
fn z_on_a_sequence_empties_it() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    let mut note = Dataset::new();
    note.set_str(tags::PRESCRIPTION_NOTES, "call Mrs Doe")
        .unwrap();
    set.set_sequence(tags::PRESCRIPTION_NOTES_SEQUENCE, vec![note])
        .unwrap();
    run(&mut set, &[]);
    assert!(items(&set, tags::PRESCRIPTION_NOTES_SEQUENCE).is_empty());
}

// Covers: REQ-DEID-0002, REQ-DEID-0003
#[test]
fn d_replaces_with_a_dummy_of_the_vr() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::PERSON_NAME, "Doe^Jane").unwrap();
    set.set_str(tags::CLINICAL_TRIAL_PROTOCOL_ID, "TRIAL-7")
        .unwrap();
    set.set_str(tags::DATE, "20240301").unwrap();
    set.set_str(tags::TIME, "101010").unwrap();
    set.set_str(tags::DATE_TIME, "20240301101010").unwrap();
    set.set_str(tags::SELECTOR_AS_VALUE, "042Y").unwrap();
    set.insert(DataElement::bytes(
        tags::SELECTOR_OB_VALUE,
        Vr::Ob,
        b"secret".to_vec(),
    ));
    set.set_sequence(tags::CONTENT_SEQUENCE, Vec::new())
        .unwrap();
    let mut observer = Dataset::new();
    observer
        .set_str(tags::VERIFYING_OBSERVER_NAME, "Roe^Richard")
        .unwrap();
    set.set_sequence(tags::VERIFYING_OBSERVER_SEQUENCE, vec![observer])
        .unwrap();
    run(&mut set, &[]);

    assert_eq!(strings(&set, tags::PATIENT_ID), ["DEID1"]);
    let person = strings(&set, tags::PERSON_NAME);
    let trial = strings(&set, tags::CLINICAL_TRIAL_PROTOCOL_ID);
    assert!(person[0].starts_with("DEID^"), "{person:?}");
    assert!(trial[0].starts_with("DEID"), "{trial:?}");
    assert_eq!(strings(&set, tags::DATE), ["19000101"]);
    assert_eq!(strings(&set, tags::TIME), ["000000"]);
    assert_eq!(strings(&set, tags::DATE_TIME), ["19000101000000"]);
    assert_eq!(strings(&set, tags::SELECTOR_AS_VALUE), ["000D"]);
    assert_eq!(bytes(&set, tags::SELECTOR_OB_VALUE), [0, 0]);
    assert_eq!(
        items(&set, tags::CONTENT_SEQUENCE),
        [Dataset::new()],
        "a sequence without items gets an empty one"
    );
    let observer = items(&set, tags::VERIFYING_OBSERVER_SEQUENCE);
    assert_eq!(observer.len(), 1, "a sequence keeps its items");
    let name = strings(&observer[0], tags::VERIFYING_OBSERVER_NAME);
    assert!(name[0].starts_with("DEID^"), "{name:?}");
}

// Covers: REQ-DEID-0002
#[test]
fn k_keeps_a_sequence_and_de_identifies_its_items() {
    // Referenced Series Sequence is not in Table E.1-1: kept like a K, its items cleaned.
    assert!(dcmkit::deid::rule_for(tags::REFERENCED_SERIES_SEQUENCE).is_none());
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    let mut series = Dataset::new();
    series
        .set_uid(tags::SERIES_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.9")
        .unwrap();
    series.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    series.set_str(tags::SERIES_DESCRIPTION, "kept").unwrap();
    set.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![series])
        .unwrap();
    // Retain UIDs keeps them (K), and Series Instance UID with them.
    let mut retained = set.clone();
    run(&mut set, &[]);
    run(&mut retained, &[ProfileOption::RetainUids]);

    let item = &items(&set, tags::REFERENCED_SERIES_SEQUENCE)[0];
    assert_ne!(
        strings(item, tags::SERIES_INSTANCE_UID),
        ["1.2.826.0.1.3680043.2.1125.9"]
    );
    assert_eq!(item.get(tags::PATIENT_NAME).unwrap().value_len(), 0);
    assert!(item.get(tags::SERIES_DESCRIPTION).is_none(), "X");
    let item = &items(&retained, tags::REFERENCED_SERIES_SEQUENCE)[0];
    assert_eq!(
        strings(item, tags::SERIES_INSTANCE_UID),
        ["1.2.826.0.1.3680043.2.1125.9"]
    );
}

// Covers: REQ-DEID-0001, REQ-DEID-0002
#[test]
fn an_overlay_or_curve_past_the_repeating_group_range_is_removed() {
    // No standard attributes (PS3.5 §7.6 ends the groups at xx1E), but matched by the Overlay
    // Data and Curve Data rows on purpose (`Target::Masked`): removed, not kept as unlisted.
    let overlay = Tag::new(0x6020, 0x3000);
    let curve = Tag::new(0x50FE, 0x0005);
    for options in [&[][..], &[ProfileOption::CleanGraphics]] {
        let mut set = instance(uids::CT_IMAGE_STORAGE);
        set.insert(DataElement::bytes(overlay, Vr::Ow, vec![0xFF; 8]));
        set.insert(DataElement::bytes(curve, Vr::Ob, b"JOHN DOE".to_vec()));
        run(&mut set, options);
        assert!(set.get(overlay).is_none(), "{options:?}");
        assert!(set.get(curve).is_none(), "{options:?}");
    }
}

// Covers: REQ-DEID-0002
#[test]
fn c_cleans_through_the_mapping_or_falls_back_to_the_basic_profile() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::STUDY_DESCRIPTION, "Head CT of John Doe")
        .unwrap();
    set.set_str(tags::SERIES_DESCRIPTION, "John's series")
        .unwrap();
    let mut fallback = set.clone();
    let clean = profile(&[ProfileOption::CleanDescriptors]);
    Deidentifier::with_mapping(clean, Fixed::new(-10))
        .deidentify(&mut set)
        .unwrap();
    assert_eq!(strings(&set, tags::STUDY_DESCRIPTION), ["CLEANED"]);
    assert!(
        set.get(tags::SERIES_DESCRIPTION).is_none(),
        "not cleaned by the mapping: X, the Basic Profile's action"
    );

    Deidentifier::new(clean).deidentify(&mut fallback).unwrap();
    assert!(fallback.get(tags::STUDY_DESCRIPTION).is_none());
}

// Covers: REQ-DEID-0002, REQ-DEID-0003
#[test]
fn u_replaces_every_uid_and_keeps_class_uids() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_uids(
        tags::FAILED_SOP_INSTANCE_UID_LIST,
        &["1.2.3", "1.2.4", "1.2.3"],
    )
    .unwrap();
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    deidentifier.deidentify(&mut set).unwrap();
    let failed = strings(&set, tags::FAILED_SOP_INSTANCE_UID_LIST);
    assert_eq!(failed.len(), 3);
    assert_ne!(failed[0], failed[1]);
    assert_eq!(
        failed[0], failed[2],
        "the same original, the same replacement"
    );
    assert!(failed.iter().all(|uid| uid.starts_with("2.25.")));
    let mut mapping = deidentifier.into_mapping();
    assert_eq!(mapping.uid("1.2.3").unwrap().as_str(), failed[0]);
    assert_eq!(strings(&set, tags::SOP_CLASS_UID), [uids::CT_IMAGE_STORAGE]);
    assert_ne!(
        strings(&set, tags::SOP_INSTANCE_UID),
        ["1.2.826.0.1.3680043.2.1125.1"]
    );
}

/// The data set of `sop_class` with `tag` set to `value`, de-identified by the Basic Profile:
/// the element afterwards, if any.
fn combined(sop_class: Option<&str>, tag: Tag, value: &str) -> Option<DataElement<'static>> {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    match sop_class {
        Some(uid) => set.set_uid(tags::SOP_CLASS_UID, uid).unwrap(),
        None => drop(set.remove(tags::SOP_CLASS_UID)),
    }
    set.set_str(tag, value).unwrap();
    run(&mut set, &[]);
    set.get(tag).cloned()
}

// Covers: REQ-DEID-0002
#[test]
fn combined_codes_resolve_by_the_type_in_the_iod() {
    let dummy = |e: Option<DataElement<'_>>| e.and_then(|e| e.strings().ok().map(|s| s.concat()));
    let empty = |e: Option<DataElement<'_>>| e.map(|e| e.value_len());

    // Z/D: Content Date, Type 1 in Enhanced XA, Type 2 in CR; unknown: Z.
    let date = tags::CONTENT_DATE;
    let enhanced = Some(uids::ENHANCED_XA_IMAGE_STORAGE);
    let cr = Some(uids::COMPUTED_RADIOGRAPHY_IMAGE_STORAGE);
    assert_eq!(
        dummy(combined(enhanced, date, "20240301")).as_deref(),
        Some("19000101")
    );
    assert_eq!(empty(combined(cr, date, "20240301")), Some(0));
    assert_eq!(empty(combined(None, date, "20240301")), Some(0));

    // X/Z: Acquisition Date, Type 2 in PET, Type 3 in CR; unknown: X.
    let pet = Some(uids::POSITRON_EMISSION_TOMOGRAPHY_IMAGE_STORAGE);
    let date = tags::ACQUISITION_DATE;
    assert_eq!(empty(combined(pet, date, "20240301")), Some(0));
    assert!(combined(cr, date, "20240301").is_none());
    assert!(combined(None, date, "20240301").is_none());

    // X/D: Series Date, Type 1 in PET, Type 3 in CR; RT Plan Date, Type 2 in RT Plan: D.
    let date = tags::SERIES_DATE;
    assert_eq!(
        dummy(combined(pet, date, "20240301")).as_deref(),
        Some("19000101")
    );
    assert!(combined(cr, date, "20240301").is_none());
    assert!(combined(None, date, "20240301").is_none());
    let plan = Some(uids::RT_PLAN_STORAGE);
    let rt_date = dummy(combined(plan, tags::RT_PLAN_DATE, "20240301"));
    assert_eq!(rt_date.as_deref(), Some("19000101"));

    // X/Z/D: Device Serial Number, Type 1 in Encapsulated STL; Operators' Name, Type 2 in RT
    // Image, Type 3 in CR.
    let stl = Some(uids::ENCAPSULATED_STL_STORAGE);
    let serial = dummy(combined(stl, tags::DEVICE_SERIAL_NUMBER, "SN-1"));
    assert!(serial.is_some_and(|s| s.starts_with("DEID")));
    let rt_image = Some(uids::RT_IMAGE_STORAGE);
    assert_eq!(
        empty(combined(rt_image, tags::OPERATORS_NAME, "Roe")),
        Some(0)
    );
    assert!(combined(cr, tags::OPERATORS_NAME, "Roe").is_none());
    assert!(combined(None, tags::OPERATORS_NAME, "Roe").is_none());
}

/// A data set of `sop_class` with a Referenced Image Sequence (or `tag`) of one reference.
fn referencing(sop_class: &str, tag: Tag) -> Dataset<'static> {
    let mut set = instance(sop_class);
    let mut reference = Dataset::new();
    reference
        .set_uid(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    reference
        .set_uid(
            tags::REFERENCED_SOP_INSTANCE_UID,
            "1.2.826.0.1.3680043.2.1125.2",
        )
        .unwrap();
    set.set_sequence(tag, vec![reference]).unwrap();
    set
}

// Covers: REQ-DEID-0002
#[test]
fn x_z_u_keeps_a_type_1_sequence_with_its_instance_uids_replaced() {
    let tag = tags::REFERENCED_IMAGE_SEQUENCE;
    // Type 1 in X-Ray Angiographic Image (its X-Ray Image Module).
    let mut xa = referencing(uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE, tag);
    run(&mut xa, &[]);
    let item = &items(&xa, tag)[0];
    assert_eq!(
        strings(item, tags::REFERENCED_SOP_CLASS_UID),
        [uids::CT_IMAGE_STORAGE],
        "a class UID stays"
    );
    let instance_uid = strings(item, tags::REFERENCED_SOP_INSTANCE_UID);
    assert!(instance_uid[0].starts_with("2.25."), "{instance_uid:?}");

    // Type 3 in CR: X.
    let mut cr = referencing(uids::COMPUTED_RADIOGRAPHY_IMAGE_STORAGE, tag);
    run(&mut cr, &[]);
    assert!(cr.get(tag).is_none());

    // Source Image Sequence, Type 2 in Ophthalmic Photography 8 Bit: Z.
    let tag = tags::SOURCE_IMAGE_SEQUENCE;
    let mut op = referencing(uids::OPHTHALMIC_PHOTOGRAPHY8_BIT_IMAGE_STORAGE, tag);
    run(&mut op, &[]);
    assert!(items(&op, tag).is_empty());
}

// Covers: REQ-DEID-0002, REQ-DEID-0003
#[test]
fn modified_dates_shift_dates_by_the_patients_shift() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::STUDY_DATE, "20240301").unwrap();
    set.set_str(tags::STUDY_TIME, "101010").unwrap();
    set.set_str(tags::ACQUISITION_DATE_TIME, "20240301101010.5")
        .unwrap();
    set.insert(DataElement::bytes(
        tags::CONTENT_DATE,
        Vr::Da,
        b"garbage!".to_vec(),
    ));
    set.set_str(tags::DATE_OF_LAST_CALIBRATION, "20231231")
        .unwrap();
    let mut device = set.clone();

    let modified = profile(&[ProfileOption::RetainLongitudinalModifiedDates]);
    let mut deidentifier = Deidentifier::with_mapping(modified, Fixed::new(-1));
    deidentifier.deidentify(&mut set).unwrap();
    assert_eq!(strings(&set, tags::STUDY_DATE), ["20240229"]);
    assert_eq!(strings(&set, tags::STUDY_TIME), ["101010"], "times stay");
    assert_eq!(
        strings(&set, tags::ACQUISITION_DATE_TIME),
        ["20240229101010.5"]
    );
    assert_eq!(
        set.get(tags::CONTENT_DATE).map(DataElement::value_len),
        Some(0),
        "no date: Z/D of the Basic Profile, Z in CT"
    );
    assert_eq!(strings(&set, tags::DATE_OF_LAST_CALIBRATION), ["20231230"]);
    assert_eq!(
        deidentifier.mapping().asked,
        [b"PAT-0001".to_vec()],
        "once per data set"
    );

    // Retain Device Identity keeps device dates, unless Modified Dates moves them too.
    let mut kept = device.clone();
    let retain = profile(&[ProfileOption::RetainDeviceIdentity]);
    Deidentifier::with_mapping(retain, Fixed::new(-1))
        .deidentify(&mut kept)
        .unwrap();
    assert_eq!(strings(&kept, tags::DATE_OF_LAST_CALIBRATION), ["20231231"]);
    let both = profile(&[
        ProfileOption::RetainDeviceIdentity,
        ProfileOption::RetainLongitudinalModifiedDates,
    ]);
    Deidentifier::with_mapping(both, Fixed::new(-1))
        .deidentify(&mut device)
        .unwrap();
    assert_eq!(
        strings(&device, tags::DATE_OF_LAST_CALIBRATION),
        ["20231230"]
    );
}

// Covers: REQ-DEID-0002
#[test]
fn full_dates_keep_dates() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::STUDY_DATE, "20240301").unwrap();
    run(&mut set, &[ProfileOption::RetainLongitudinalFullDates]);
    assert_eq!(strings(&set, tags::STUDY_DATE), ["20240301"]);
    assert_eq!(
        strings(&set, tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED),
        ["UNMODIFIED"]
    );
}

/// A private element `(group,element)` of VR LO holding `value`.
fn private(set: &mut Dataset<'_>, group: u16, element: u16, vr: Vr, value: &[u8]) {
    set.insert(DataElement::bytes(
        Tag::new(group, element),
        vr,
        value.to_vec(),
    ));
}

// Covers: REQ-DEID-0002
#[test]
fn safe_private_elements_are_kept_with_their_creator() {
    assert!(safe_private("Philips PET Private Group", 0x7053, 0x00).is_some());
    assert!(safe_private("Philips PET Private Group", 0x7053, 0x01).is_none());
    assert!(
        safe_private("Philips Imaging DD 001", 0x2001, 0x5F).is_some(),
        "an SQ"
    );
    assert!(safe_private("Philips Imaging DD 001", 0x2001, 0x02).is_some());
    assert!(safe_private("Philips Imaging DD 001", 0x2001, 0xF0).is_none());

    let mut set = instance(uids::CT_IMAGE_STORAGE);
    // Block 0x10: the creator with its LO padding, one safe and one unsafe element.
    private(
        &mut set,
        0x7053,
        0x0010,
        Vr::Lo,
        b"Philips PET Private Group ",
    );
    private(&mut set, 0x7053, 0x1000, Vr::Ds, b"1.5 ");
    private(&mut set, 0x7053, 0x1001, Vr::Lo, b"Doe^John");
    // Block 0x11: another creator, at the safe element's offset: nothing kept.
    private(&mut set, 0x7053, 0x0011, Vr::Lo, b"ACME 1.1");
    private(&mut set, 0x7053, 0x1100, Vr::Ds, b"2.5 ");
    // An element without a creator.
    private(&mut set, 0x0009, 0x1001, Vr::Lo, b"Doe^John");
    // A safe private sequence, whose items are handled element by element.
    private(&mut set, 0x2001, 0x0010, Vr::Lo, b"Philips Imaging DD 001");
    let mut item = Dataset::new();
    private(&mut item, 0x2001, 0x0010, Vr::Lo, b"Philips Imaging DD 001");
    private(&mut item, 0x2001, 0x1002, Vr::Is, b"7 ");
    private(&mut item, 0x2001, 0x10F0, Vr::Lo, b"Doe^John");
    item.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    set.insert(DataElement::new(
        Tag::new(0x2001, 0x105F),
        Vr::Sq,
        Value::Sequence(vec![item]),
    ));
    let mut basic = set.clone();

    run(&mut set, &[ProfileOption::RetainSafePrivate]);
    let private_tags: BTreeSet<Tag> = set
        .iter()
        .map(|e| e.tag)
        .filter(|t| t.is_private())
        .collect();
    let expected: BTreeSet<Tag> = [
        Tag::new(0x2001, 0x0010),
        Tag::new(0x2001, 0x105F),
        Tag::new(0x7053, 0x0010),
        Tag::new(0x7053, 0x1000),
    ]
    .into();
    assert_eq!(private_tags, expected);
    assert_eq!(bytes(&set, Tag::new(0x7053, 0x1000)), b"1.5 ");
    let item = &items(&set, Tag::new(0x2001, 0x105F))[0];
    assert_eq!(bytes(item, Tag::new(0x2001, 0x1002)), b"7 ");
    assert!(item.get(Tag::new(0x2001, 0x0010)).is_some());
    assert!(item.get(Tag::new(0x2001, 0x10F0)).is_none());
    assert_eq!(item.get(tags::PATIENT_NAME).unwrap().value_len(), 0);

    run(&mut basic, &[]);
    assert!(
        basic.iter().all(|e| !e.tag.is_private()),
        "X without the option"
    );
}

const PHILIPS: &[u8] = b"Philips Imaging DD 001";

/// Items as bytes, Doe^John in them.
fn secret_items() -> Vec<u8> {
    b"\xFE\xFF\x00\xE0\x08\x00\x00\x00Doe^John".to_vec()
}

/// A data set with Harmonisation Sequence (2001,xx79) of Philips Imaging DD 001, a listed
/// sequence, in block 0x10 as `held` and in block 0x11 as `lone`, and a listed element of another
/// VR as UN, (7053,xx00) of Philips PET Private Group, a DS. Block 0x10 also holds the listed
/// MR Image Chemical Shift Number (2001,xx02), so that its creator stays; block 0x11 holds nothing
/// else.
fn with_unseen_private_sequences(
    held: DataElement<'static>,
    lone: DataElement<'static>,
) -> Dataset<'static> {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    private(&mut set, 0x2001, 0x0010, Vr::Lo, PHILIPS);
    private(&mut set, 0x2001, 0x0011, Vr::Lo, PHILIPS);
    private(&mut set, 0x2001, 0x1002, Vr::Is, b"7 ");
    set.insert(held);
    set.insert(lone);
    private(
        &mut set,
        0x7053,
        0x0010,
        Vr::Lo,
        b"Philips PET Private Group ",
    );
    private(&mut set, 0x7053, 0x1000, Vr::Un, b"1.5 ");
    set
}

fn assert_unseen_sequences_removed(set: &Dataset<'_>) {
    assert!(set.get(Tag::new(0x2001, 0x1079)).is_none());
    assert!(set.get(Tag::new(0x2001, 0x1179)).is_none());
    // Its block has nothing else: the creator goes too; the other block stays.
    assert!(set.get(Tag::new(0x2001, 0x0011)).is_none());
    assert!(set.get(Tag::new(0x2001, 0x0010)).is_some());
    assert_eq!(bytes(set, Tag::new(0x2001, 0x1002)), b"7 ");
    // A listed element of another VR stays as UN.
    let kept = set.get(Tag::new(0x7053, 0x1000)).unwrap();
    assert_eq!(kept.vr, Vr::Un);
    assert_eq!(bytes(set, Tag::new(0x7053, 0x1000)), b"1.5 ");
}

// Covers: REQ-DEID-0002
#[test]
fn a_listed_private_sequence_not_read_as_items_is_removed_in_memory() {
    let un = |tag| DataElement::bytes(tag, Vr::Un, secret_items());
    // At the top level and inside an item of a kept sequence, as UN bytes and left unread.
    for (held, lone) in [
        (un(Tag::new(0x2001, 0x1079)), un(Tag::new(0x2001, 0x1179))),
        (
            deferred(Tag::new(0x2001, 0x1079), Vr::Un),
            deferred(Tag::new(0x2001, 0x1179), Vr::Un),
        ),
        (
            deferred(Tag::new(0x2001, 0x1079), Vr::Sq),
            un(Tag::new(0x2001, 0x1179)),
        ),
    ] {
        let mut set = with_unseen_private_sequences(held.clone(), lone.clone());
        let item = with_unseen_private_sequences(held, lone);
        set.insert(DataElement::new(
            Tag::new(0x2001, 0x105F),
            Vr::Sq,
            Value::Sequence(vec![item]),
        ));
        private(&mut set, 0x2001, 0x0012, Vr::Lo, PHILIPS);
        run(&mut set, &[ProfileOption::RetainSafePrivate]);
        assert_unseen_sequences_removed(&set);
        assert_unseen_sequences_removed(&items(&set, Tag::new(0x2001, 0x105F))[0]);
        // Block 0x12 held nothing: its creator goes.
        assert!(set.get(Tag::new(0x2001, 0x0012)).is_none());
    }
}

// Covers: REQ-DEID-0002
#[test]
fn a_listed_private_sequence_read_as_items_is_kept_with_its_items_de_identified() {
    let mut item = Dataset::new();
    item.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    private(&mut item, 0x2001, 0x0010, Vr::Lo, PHILIPS);
    private(&mut item, 0x2001, 0x1002, Vr::Is, b"7 ");
    private(&mut item, 0x2001, 0x10F0, Vr::Lo, b"Doe^John");
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    private(&mut set, 0x2001, 0x0010, Vr::Lo, PHILIPS);
    set.insert(DataElement::new(
        Tag::new(0x2001, 0x1079),
        Vr::Sq,
        Value::Sequence(vec![item]),
    ));
    run(&mut set, &[ProfileOption::RetainSafePrivate]);
    let item = &items(&set, Tag::new(0x2001, 0x1079))[0];
    assert_eq!(item.get(tags::PATIENT_NAME).unwrap().value_len(), 0);
    assert_eq!(bytes(item, Tag::new(0x2001, 0x1002)), b"7 ");
    assert!(item.get(Tag::new(0x2001, 0x10F0)).is_none());
    assert!(set.get(Tag::new(0x2001, 0x0010)).is_some());
}

// Covers: REQ-DEID-0002
#[test]
fn a_listed_private_sequence_not_read_as_items_is_removed_through_deidentify_bytes() {
    let un = |tag| DataElement::bytes(tag, Vr::Un, secret_items());
    let mut set =
        with_unseen_private_sequences(un(Tag::new(0x2001, 0x1079)), un(Tag::new(0x2001, 0x1179)));
    let mut item = Dataset::new();
    private(&mut item, 0x2001, 0x0010, Vr::Lo, PHILIPS);
    private(&mut item, 0x2001, 0x1002, Vr::Is, b"7 ");
    item.insert(un(Tag::new(0x2001, 0x1079)));
    set.insert(DataElement::new(
        Tag::new(0x2001, 0x105F),
        Vr::Sq,
        Value::Sequence(vec![item]),
    ));
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    let explicit = dcmkit::encoding::TransferSyntax::ExplicitVrLittleEndian;
    let input = write_file(&file, explicit, WriteOptions::new())
        .unwrap()
        .bytes;
    assert!(
        input.windows(8).any(|w| w == b"Doe^John"),
        "the name is in the input"
    );

    let mut deidentifier = Deidentifier::new(profile(&[ProfileOption::RetainSafePrivate]));
    let out = deidentifier
        .deidentify_bytes(&input, &ReadOptions::new(), &EditOptions::new())
        .unwrap();
    assert!(!out.windows(8).any(|w| w == b"Doe^John"));
    let edited = read_file(&out).unwrap();
    assert_unseen_sequences_removed(&edited.dataset);
    let item = &items(&edited.dataset, Tag::new(0x2001, 0x105F))[0];
    assert!(item.get(Tag::new(0x2001, 0x1079)).is_none());
    assert_eq!(bytes(item, Tag::new(0x2001, 0x1002)), b"7 ");
    let mut memory = read_file(&input).unwrap();
    deidentifier.deidentify_file(&mut memory).unwrap();
    assert_eq!(edited.dataset, memory.dataset);
}

/// An element whose value was left unread.
fn deferred(tag: Tag, vr: Vr) -> DataElement<'static> {
    let range = ByteRange {
        offset: 0,
        length: 8,
    };
    let value = DeferredValue::new(range, ByteOrder::LittleEndian);
    DataElement::new(tag, vr, Value::Deferred(value))
}

// Covers: REQ-DEID-0002
#[test]
fn values_left_unread_are_read_only_when_an_action_needs_them() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.insert(deferred(tags::PATIENT_AGE, Vr::As)); // X
    set.insert(deferred(tags::PATIENT_NAME, Vr::Pn)); // Z
    set.insert(deferred(tags::DATE, Vr::Da)); // D, a fixed dummy
    set.insert(deferred(tags::PIXEL_DATA, Vr::Ow)); // not in the table: kept
    run(&mut set, &[]);
    assert!(set.get(tags::PATIENT_AGE).is_none());
    assert_eq!(set.get(tags::PATIENT_NAME).unwrap().value_len(), 0);
    assert_eq!(strings(&set, tags::DATE), ["19000101"]);
    assert!(set.get(tags::PIXEL_DATA).unwrap().is_deferred());

    for (tag, vr) in [
        (tags::STUDY_INSTANCE_UID, Vr::Ui), // U
        (tags::PERSON_NAME, Vr::Pn),        // D through the mapping
        (tags::PATIENT_ID, Vr::Lo),         // the patient's dummy
    ] {
        let mut set = instance(uids::CT_IMAGE_STORAGE);
        set.insert(deferred(tag, vr));
        let error = Deidentifier::new(Profile::BASIC)
            .deidentify(&mut set)
            .unwrap_err();
        assert!(
            matches!(error, DeidError::Deferred { tag: t } if t == tag),
            "{error}"
        );
    }
}

// Covers: REQ-DEID-0004
#[test]
fn records_the_profile_and_options_applied() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::PATIENT_IDENTITY_REMOVED, "NO").unwrap();
    set.set_str(tags::DEIDENTIFICATION_METHOD, "earlier tool")
        .unwrap();
    let mut earlier = Dataset::new();
    earlier.set_str(tags::CODE_VALUE, "113100").unwrap();
    earlier
        .set_str(tags::CODING_SCHEME_DESIGNATOR, "DCM")
        .unwrap();
    earlier
        .set_str(
            tags::CODE_MEANING,
            "Basic Application Confidentiality Profile",
        )
        .unwrap();
    set.set_sequence(tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE, vec![earlier])
        .unwrap();
    run(
        &mut set,
        &[
            ProfileOption::RetainUids,
            ProfileOption::RetainLongitudinalModifiedDates,
        ],
    );

    assert_eq!(strings(&set, tags::PATIENT_IDENTITY_REMOVED), ["YES"]);
    assert_eq!(
        strings(&set, tags::DEIDENTIFICATION_METHOD),
        [
            "earlier tool",
            "Basic Application Confidentiality Profile",
            "Retain UIDs Option",
            "Retain Longitudinal Temporal Information Modified Dates Option",
            &format!(
                "dcmkit additional attributes, DICOM {}",
                dcmkit::dictionary::EDITION
            ),
        ]
    );
    let codes: Vec<(String, String, String)> =
        items(&set, tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE)
            .iter()
            .map(|item| {
                (
                    strings(item, tags::CODE_VALUE).concat(),
                    strings(item, tags::CODING_SCHEME_DESIGNATOR).concat(),
                    strings(item, tags::CODE_MEANING).concat(),
                )
            })
            .collect();
    let code =
        |value: &str, meaning: &str| (value.to_owned(), "DCM".to_owned(), meaning.to_owned());
    assert_eq!(
        codes,
        [
            code("113100", "Basic Application Confidentiality Profile"),
            code("113100", "Basic Application Confidentiality Profile"),
            code("113110", "Retain UIDs Option"),
            code(
                "113107",
                "Retain Longitudinal Temporal Information Modified Dates Option"
            ),
        ]
    );
    assert_eq!(
        strings(&set, tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED),
        ["MODIFIED"]
    );

    let mut basic = instance(uids::CT_IMAGE_STORAGE);
    Deidentifier::new(Profile::BASIC.table_only())
        .deidentify(&mut basic)
        .unwrap();
    assert_eq!(
        strings(&basic, tags::DEIDENTIFICATION_METHOD),
        ["Basic Application Confidentiality Profile"],
        "by Table E.1-1 alone: nothing more to say"
    );
    assert_eq!(
        items(&basic, tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE).len(),
        1
    );
    assert_eq!(
        strings(&basic, tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED),
        ["REMOVED"],
        "neither longitudinal option (PS3.15 §E.3.6)"
    );
}

// Covers: REQ-DEID-0004
#[test]
fn an_element_added_drops_the_group_length_of_its_group() {
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    // Group Lengths of the groups the record adds to, which hold nothing else here.
    for group in [0x0012, 0x0028] {
        set.insert(DataElement::bytes(
            Tag::new(group, 0x0000),
            Vr::Ul,
            vec![0; 4],
        ));
    }
    run(&mut set, &[]);
    assert!(
        set.get(tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED)
            .is_some()
    );
    assert!(set.get(tags::PATIENT_IDENTITY_REMOVED).is_some());
    for group in [0x0012, 0x0028] {
        assert!(set.get(Tag::new(group, 0x0000)).is_none(), "{group:04X}");
    }
}

// Covers: REQ-DEID-0004
#[test]
fn an_earlier_code_sequence_not_read_as_items_fails_before_any_change() {
    let tag = tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE;
    for (element, deferred_value) in [
        (
            DataElement::bytes(tag, Vr::Un, b"\xFE\xFF\x00\xE0".to_vec()),
            false,
        ),
        (deferred(tag, Vr::Un), true),
    ] {
        let mut set = instance(uids::CT_IMAGE_STORAGE);
        set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
        set.insert(element);
        let before = set.clone();
        let error = Deidentifier::new(Profile::BASIC)
            .deidentify(&mut set)
            .unwrap_err();
        if deferred_value {
            assert!(
                matches!(error, DeidError::Deferred { tag: t } if t == tag),
                "{error}"
            );
        } else {
            assert!(
                matches!(error, DeidError::NotASequence { tag: t } if t == tag),
                "{error}"
            );
        }
        assert_eq!(set, before, "nothing changed");
    }
}

// Covers: REQ-DEID-0003
#[test]
fn a_patient_id_with_leading_spaces_is_the_same_patient() {
    let mut padded = instance(uids::CT_IMAGE_STORAGE);
    padded.insert(DataElement::bytes(
        tags::PATIENT_ID,
        Vr::Lo,
        b"  PAT-0001".to_vec(),
    ));
    let mut plain = instance(uids::CT_IMAGE_STORAGE);
    for set in [&mut padded, &mut plain] {
        set.set_str(tags::STUDY_DATE, "20240301").unwrap();
    }
    let modified = profile(&[ProfileOption::RetainLongitudinalModifiedDates]);
    let mut deidentifier = Deidentifier::with_mapping(modified, Fixed::new(-1));
    deidentifier.deidentify(&mut padded).unwrap();
    deidentifier.deidentify(&mut plain).unwrap();
    assert_eq!(
        strings(&padded, tags::PATIENT_ID),
        strings(&plain, tags::PATIENT_ID)
    );
    assert_eq!(
        deidentifier.mapping().asked,
        [b"PAT-0001".to_vec(), b"PAT-0001".to_vec()],
        "the date shift's key"
    );
}

// Covers: REQ-DEID-0002
#[test]
fn group_0004_is_removed_at_every_depth() {
    let has_group = |set: &Dataset<'_>| set.iter().any(|element| element.tag.group == 0x0004);
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::FILE_SET_ID, "DOE_JOHN").unwrap();
    let mut inner = Dataset::new();
    inner.set_str(tags::FILE_SET_ID, "DOE_JOHN").unwrap();
    let mut item = Dataset::new();
    item.set_str(tags::FILE_SET_ID, "DOE_JOHN").unwrap();
    item.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![inner])
        .unwrap();
    set.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![item])
        .unwrap();
    run(&mut set, &[]);
    assert!(!has_group(&set));
    let item = &items(&set, tags::REFERENCED_SERIES_SEQUENCE)[0];
    assert!(!has_group(item));
    assert!(!has_group(
        &items(item, tags::REFERENCED_SERIES_SEQUENCE)[0]
    ));
}

// Covers: REQ-DEID-0002
#[test]
fn group_0002_and_the_command_group_are_removed_at_every_depth_under_every_option() {
    // PS3.10 §7.1: group 0002 is the File Meta Information's alone; PS3.5 §7.1, §7.5.1: group
    // 0000 is a DIMSE command's. Neither belongs in a stored data set, nor survives in one.
    let misplaced = |set: &mut Dataset<'_>| {
        set.insert(DataElement::bytes(
            tags::COMMAND_GROUP_LENGTH,
            Vr::Ul,
            vec![0; 4],
        ));
        set.insert(DataElement::bytes(tags::COMMAND_FIELD, Vr::Us, vec![1, 0]));
        set.set_str(tags::SOURCE_APPLICATION_ENTITY_TITLE, "HOSPITAL_AE")
            .unwrap();
        set.set_uid(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3.4.5")
            .unwrap();
    };
    let has_misplaced = |set: &Dataset<'_>| {
        set.iter()
            .any(|element| matches!(element.tag.group, 0x0000 | 0x0002))
    };
    let each: Vec<Vec<ProfileOption>> = std::iter::once(Vec::new())
        .chain(Options::ALL.iter().map(|option| vec![option]))
        .collect();
    for options in &each {
        let mut set = instance(uids::CT_IMAGE_STORAGE);
        misplaced(&mut set);
        let mut item = Dataset::new();
        misplaced(&mut item);
        let mut inner = Dataset::new();
        misplaced(&mut inner);
        item.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![inner])
            .unwrap();
        set.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![item])
            .unwrap();
        run(&mut set, options);
        assert!(!has_misplaced(&set), "{options:?}");
        let item = &items(&set, tags::REFERENCED_SERIES_SEQUENCE)[0];
        assert!(!has_misplaced(item), "{options:?}");
        assert!(
            !has_misplaced(&items(item, tags::REFERENCED_SERIES_SEQUENCE)[0]),
            "{options:?}"
        );
    }
}

// Covers: REQ-DEID-0002
#[test]
fn the_illegal_groups_are_removed_at_every_depth_under_every_option() {
    // PS3.5 §7.1, §7.8.1: 0001, 0003, 0005, 0007 and FFFF are not private groups, and no row
    // of PS3.15 Table E.1-1 lists them; nothing of them may survive, Retain Safe Private or not.
    const GROUPS: [u16; 5] = [0x0001, 0x0003, 0x0005, 0x0007, 0xFFFF];
    for group in GROUPS {
        for element in [0x0000, 0x0010, 0x1001, 0x3000] {
            assert!(dcmkit::deid::rule_for(Tag::new(group, element)).is_none());
        }
    }
    let illegal = |set: &mut Dataset<'_>| {
        for group in GROUPS {
            for element in [0x0000, 0x0010, 0x1001, 0x3000] {
                let vr = if element == 0x0000 { Vr::Ul } else { Vr::Lo };
                let value: &[u8] = if element == 0x0000 {
                    &[0; 4]
                } else {
                    b"Doe^John"
                };
                set.insert(DataElement::bytes(
                    Tag::new(group, element),
                    vr,
                    value.to_vec(),
                ));
            }
        }
    };
    let has_illegal = |set: &Dataset<'_>| set.iter().any(|element| element.tag.is_illegal_group());
    let each: Vec<Vec<ProfileOption>> = std::iter::once(Vec::new())
        .chain(Options::ALL.iter().map(|option| vec![option]))
        .collect();
    for options in &each {
        let mut set = instance(uids::CT_IMAGE_STORAGE);
        illegal(&mut set);
        let mut item = Dataset::new();
        illegal(&mut item);
        let mut inner = Dataset::new();
        illegal(&mut inner);
        item.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![inner])
            .unwrap();
        set.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![item])
            .unwrap();
        run(&mut set, options);
        assert!(!has_illegal(&set), "{options:?}");
        let item = &items(&set, tags::REFERENCED_SERIES_SEQUENCE)[0];
        assert!(!has_illegal(item), "{options:?}");
        assert!(
            !has_illegal(&items(item, tags::REFERENCED_SERIES_SEQUENCE)[0]),
            "{options:?}"
        );
    }
}

// Covers: REQ-DEID-0002
#[test]
fn a_dicomdir_is_refused_unchanged() {
    // A data set holding a Directory Record Sequence.
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.set_str(tags::FILE_SET_ID, "DOE_JOHN").unwrap();
    set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    set.set_sequence(tags::DIRECTORY_RECORD_SEQUENCE, vec![Dataset::new()])
        .unwrap();
    let before = set.clone();
    let error = Deidentifier::new(Profile::BASIC)
        .deidentify(&mut set)
        .unwrap_err();
    assert!(matches!(error, DeidError::Directory), "{error}");
    assert_eq!(set, before);

    // A file of Media Storage Directory Storage, whatever its data set holds.
    let mut file = ct("1.2.826.0.1.3680043.2.1125.1", None);
    file.preamble = [0xAB; DicomFile::PREAMBLE_LEN];
    let mut meta = file.meta.elements().clone();
    meta.set_uid(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        uids::MEDIA_STORAGE_DIRECTORY_STORAGE,
    )
    .unwrap();
    file.meta = FileMeta::new(meta);
    let dataset = file.dataset.clone();
    let meta = file.meta.elements().clone();
    let error = Deidentifier::new(Profile::BASIC)
        .deidentify_file(&mut file)
        .unwrap_err();
    assert!(matches!(error, DeidError::Directory), "{error}");
    assert_eq!(file.dataset, dataset);
    assert_eq!(file.meta.elements(), &meta);
    assert_eq!(file.preamble, [0xAB; DicomFile::PREAMBLE_LEN]);
}

// Covers: REQ-DEID-0002
#[test]
fn a_file_declares_this_library_as_the_de_identifying_application() {
    let mut file = ct("1.2.826.0.1.3680043.2.1125.1", None);
    file.preamble = [0xAB; DicomFile::PREAMBLE_LEN];
    let mut meta = file.meta.elements().clone();
    for tag in [
        tags::SOURCE_APPLICATION_ENTITY_TITLE,
        tags::SENDING_APPLICATION_ENTITY_TITLE,
        tags::RECEIVING_APPLICATION_ENTITY_TITLE,
    ] {
        meta.set_str(tag, "DOE_WORKSTATION").unwrap();
    }
    meta.set_uid(
        tags::PRIVATE_INFORMATION_CREATOR_UID,
        "1.2.826.0.1.3680043.2.1125.7",
    )
    .unwrap();
    meta.insert(DataElement::bytes(
        tags::PRIVATE_INFORMATION,
        Vr::Ob,
        b"Doe^John".to_vec(),
    ));
    meta.set_uid(
        tags::IMPLEMENTATION_CLASS_UID,
        "1.2.826.0.1.3680043.2.1125.8",
    )
    .unwrap();
    meta.set_str(tags::IMPLEMENTATION_VERSION_NAME, "OTHER_1")
        .unwrap();
    meta.set_str(tags::SOURCE_PRESENTATION_ADDRESS, "dicom://doe-pc:104")
        .unwrap();
    meta.set_uid(
        tags::RTV_COMMUNICATION_SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.2.1125.9",
    )
    .unwrap();
    meta.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        vec![0, 1],
    ));
    // An element of group 0002 this edition does not know.
    meta.insert(DataElement::bytes(
        Tag::new(0x0002, 0x0050),
        Vr::Un,
        b"Doe^John".to_vec(),
    ));
    file.meta = FileMeta::new(meta);
    file.dataset.set_str(tags::FILE_SET_ID, "DOE_JOHN").unwrap();

    Deidentifier::new(Profile::BASIC)
        .deidentify_file(&mut file)
        .unwrap();
    assert_eq!(file.preamble, [0; DicomFile::PREAMBLE_LEN]);
    let meta = file.meta.elements();
    let kept: Vec<Tag> = meta.iter().map(|element| element.tag).collect();
    assert_eq!(
        kept,
        [
            tags::FILE_META_INFORMATION_VERSION,
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            tags::TRANSFER_SYNTAX_UID,
            tags::IMPLEMENTATION_CLASS_UID,
            tags::IMPLEMENTATION_VERSION_NAME,
        ],
        "the AE Titles, Presentation Address, RTV, private and unknown elements removed"
    );
    assert_eq!(
        uid_of(meta, tags::IMPLEMENTATION_CLASS_UID),
        dcmkit::parser::IMPLEMENTATION_CLASS_UID
    );
    assert_eq!(
        strings(meta, tags::IMPLEMENTATION_VERSION_NAME),
        [dcmkit::parser::IMPLEMENTATION_VERSION_NAME]
    );
    assert_eq!(
        uid_of(meta, tags::TRANSFER_SYNTAX_UID),
        uids::EXPLICIT_VR_LITTLE_ENDIAN
    );
    assert!(file.dataset.get(tags::FILE_SET_ID).is_none());
}

/// The text of the element `tag` of `set`, as a string whatever its VR.
fn text(set: &Dataset<'_>, tag: Tag) -> String {
    String::from_utf8_lossy(bytes(set, tag)).into_owned()
}

/// A code item: Code Value, Coding Scheme Designator, Code Meaning.
fn code(value: &str, meaning: &str) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_str(tags::CODE_VALUE, value).unwrap();
    item.set_str(tags::CODING_SCHEME_DESIGNATOR, "99ACME")
        .unwrap();
    item.set_str(tags::CODE_MEANING, meaning).unwrap();
    item
}

/// A TEXT content item saying `text`, with `nested` content items under it.
fn text_item(text: &str, nested: Vec<Dataset<'static>>) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_str(tags::RELATIONSHIP_TYPE, "CONTAINS").unwrap();
    item.set_str(tags::VALUE_TYPE, "TEXT").unwrap();
    item.set_sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![code("FALL-1", "Fall of John Doe")],
    )
    .unwrap();
    item.set_str(tags::TEXT_VALUE, text).unwrap();
    item.set_str(tags::OBSERVATION_DATE_TIME, "20240301101010")
        .unwrap();
    if !nested.is_empty() {
        item.set_sequence(tags::CONTENT_SEQUENCE, nested).unwrap();
    }
    item
}

/// Checks that `item`, a content item of [`text_item`], has been de-identified as inside a `D`
/// sequence.
fn assert_dummied(item: &Dataset<'_>) {
    assert_eq!(
        strings(item, tags::RELATIONSHIP_TYPE),
        ["CONTAINS"],
        "CS kept"
    );
    assert_eq!(strings(item, tags::VALUE_TYPE), ["TEXT"], "CS kept");
    let text = strings(item, tags::TEXT_VALUE);
    assert!(text[0].starts_with("DEID"), "free text: a dummy, {text:?}");
    let name = &items(item, tags::CONCEPT_NAME_CODE_SEQUENCE)[0];
    for tag in [
        tags::CODE_VALUE,
        tags::CODING_SCHEME_DESIGNATOR,
        tags::CODE_MEANING,
    ] {
        let value = strings(name, tag);
        assert!(value[0].starts_with("DEID"), "{tag}: {value:?}");
    }
    assert!(
        item.get(tags::OBSERVATION_DATE_TIME).is_none(),
        "a row keeps its own action: X/D, X with the type unknown"
    );
}

// Covers: REQ-DEID-0002
#[test]
fn d_on_a_sequence_gives_what_the_table_does_not_list_a_dummy() {
    let tag = tags::CONTENT_SEQUENCE;
    assert!(dcmkit::deid::rule_for(tags::TEXT_VALUE).is_none());
    assert!(dcmkit::deid::rule_for(tags::CODE_MEANING).is_none());
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    let mut first = text_item(
        "John Doe fell",
        vec![text_item("from his bike in Leeds", Vec::new())],
    );
    let mut reference = Dataset::new();
    reference
        .set_uid(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    reference
        .set_uid(
            tags::REFERENCED_SOP_INSTANCE_UID,
            "1.2.826.0.1.3680043.2.1125.2",
        )
        .unwrap();
    first
        .set_sequence(tags::REFERENCED_SOP_SEQUENCE, vec![reference])
        .unwrap();
    let mut measured = Dataset::new();
    measured.set_str(tags::NUMERIC_VALUE, "42").unwrap();
    first
        .set_sequence(tags::MEASURED_VALUE_SEQUENCE, vec![measured])
        .unwrap();
    // A text read as UN: binary to the dummy, so zeros.
    let mut second = text_item("John Doe", Vec::new());
    second.insert(DataElement::bytes(
        tags::TEXT_VALUE,
        Vr::Un,
        b"Doe^John".to_vec(),
    ));
    set.set_sequence(tag, vec![first, second]).unwrap();
    set.set_sequence(
        tags::PERSON_IDENTIFICATION_CODE_SEQUENCE,
        vec![code("BADGE-17", "Badge of John Doe")],
    )
    .unwrap();
    run(&mut set, &[]);

    let content = items(&set, tag);
    assert_dummied(&content[0]);
    assert_dummied(&items(&content[0], tag)[0]);
    let reference = &items(&content[0], tags::REFERENCED_SOP_SEQUENCE)[0];
    assert_eq!(
        strings(reference, tags::REFERENCED_SOP_CLASS_UID),
        [uids::CT_IMAGE_STORAGE],
        "a class UID stays"
    );
    assert_ne!(
        strings(reference, tags::REFERENCED_SOP_INSTANCE_UID),
        ["1.2.826.0.1.3680043.2.1125.2"],
        "U"
    );
    let measured = &items(&content[0], tags::MEASURED_VALUE_SEQUENCE)[0];
    assert_eq!(strings(measured, tags::NUMERIC_VALUE), ["42"], "DS kept");
    assert_eq!(bytes(&content[1], tags::TEXT_VALUE), [0, 0]);

    let person = &items(&set, tags::PERSON_IDENTIFICATION_CODE_SEQUENCE)[0];
    for tag in [tags::CODE_VALUE, tags::CODE_MEANING] {
        assert!(text(person, tag).starts_with("DEID"), "{tag}");
    }
}

/// A sequence that is `C` and not a content tree of the Clean Structured Content Option
/// (PS3.15 §E.3.4) gets the Basic Profile's action: Waveform Annotation Sequence (0040,B020),
/// though `C` under that option, and Admitting Diagnoses Code Sequence (0008,1084) under Clean
/// Descriptors. The three content trees are cleaned by Table E.3.4-1
/// (`tests/clean_structured_content.rs`).
// Covers: REQ-DEID-0002
#[test]
fn c_on_a_sequence_gives_the_basic_profiles_action() {
    for (tag, option) in [
        (
            tags::WAVEFORM_ANNOTATION_SEQUENCE,
            ProfileOption::CleanStructuredContent,
        ),
        (
            tags::ADMITTING_DIAGNOSES_CODE_SEQUENCE,
            ProfileOption::CleanDescriptors,
        ),
    ] {
        for sop_class in [
            None,
            Some(uids::CT_IMAGE_STORAGE),
            Some(uids::GENERAL_ECG_WAVEFORM_STORAGE),
        ] {
            let mut set = instance(uids::CT_IMAGE_STORAGE);
            match sop_class {
                Some(uid) => set.set_uid(tags::SOP_CLASS_UID, uid).unwrap(),
                None => drop(set.remove(tags::SOP_CLASS_UID)),
            }
            set.set_sequence(tag, vec![text_item("John Doe fell", Vec::new())])
                .unwrap();
            let mut basic = set.clone();
            run(&mut set, &[option]);
            run(&mut basic, &[]);
            assert_eq!(set.get(tag), basic.get(tag), "{tag} {sop_class:?}");
            if let Some(element) = set.get(tag) {
                for item in items(&set, element.tag) {
                    assert_dummied(item);
                }
            }
        }
    }
}

// Covers: REQ-DEID-0002
#[test]
fn a_sequence_not_read_as_items_is_removed_where_it_would_stay() {
    let secret = b"\xFE\xFF\x00\xE0\x08\x00\x00\x00Doe^John".to_vec();
    let un = |tag| DataElement::bytes(tag, Vr::Un, secret.clone());
    // No row: kept as such, D, C, and X/Z/U* on Type 1 (X-Ray Image Module, XA).
    let mut set = instance(uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE);
    set.insert(un(tags::REFERENCED_SERIES_SEQUENCE));
    set.insert(un(tags::CONTENT_SEQUENCE));
    set.insert(un(tags::REFERENCED_IMAGE_SEQUENCE));
    set.insert(un(tags::ACQUISITION_CONTEXT_SEQUENCE));
    // Z: emptied, which discloses nothing.
    set.insert(un(tags::PRESCRIPTION_NOTES_SEQUENCE));
    run(&mut set, &[ProfileOption::CleanStructuredContent]);
    for tag in [
        tags::REFERENCED_SERIES_SEQUENCE,
        tags::CONTENT_SEQUENCE,
        tags::REFERENCED_IMAGE_SEQUENCE,
        tags::ACQUISITION_CONTEXT_SEQUENCE,
    ] {
        assert!(set.get(tag).is_none(), "{tag}");
    }
    assert_eq!(
        set.get(tags::PRESCRIPTION_NOTES_SEQUENCE)
            .map(DataElement::value_len),
        Some(0)
    );

    // Left unread: removed without being read.
    let mut set = instance(uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE);
    set.insert(deferred(tags::REFERENCED_SERIES_SEQUENCE, Vr::Un));
    set.insert(deferred(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Un));
    set.insert(deferred(tags::CONTENT_SEQUENCE, Vr::Un));
    run(&mut set, &[]);
    for tag in [
        tags::REFERENCED_SERIES_SEQUENCE,
        tags::REFERENCED_IMAGE_SEQUENCE,
        tags::CONTENT_SEQUENCE,
    ] {
        assert!(set.get(tag).is_none(), "{tag}");
    }
}

/// A CT instance of a study and series, with a reference to another instance.
fn ct(sop_instance: &str, referenced: Option<&str>) -> DicomFile<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, sop_instance).unwrap();
    set.set_uid(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.100")
        .unwrap();
    set.set_uid(tags::SERIES_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.101")
        .unwrap();
    set.set_uid(
        tags::FRAME_OF_REFERENCE_UID,
        "1.2.826.0.1.3680043.2.1125.102",
    )
    .unwrap();
    set.set_str(tags::PATIENT_ID, "PAT-0001").unwrap();
    set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    if let Some(referenced) = referenced {
        let mut reference = Dataset::new();
        reference
            .set_uid(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
            .unwrap();
        reference
            .set_uid(tags::REFERENCED_SOP_INSTANCE_UID, referenced)
            .unwrap();
        set.set_sequence(tags::SOURCE_IMAGE_SEQUENCE, vec![reference])
            .unwrap();
    }
    let mut meta = Dataset::new();
    meta.set_uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    meta.set_uid(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, sop_instance)
        .unwrap();
    meta.set_uid(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN)
        .unwrap();
    DicomFile::new(FileMeta::new(meta), set)
}

fn uid_of(set: &Dataset<'_>, tag: Tag) -> String {
    strings(set, tag).concat()
}

// Covers: REQ-DEID-0003
#[test]
fn references_between_instances_survive_a_run() {
    let first = "1.2.826.0.1.3680043.2.1125.1";
    let second = "1.2.826.0.1.3680043.2.1125.2";
    let mut files = [ct(first, None), ct(second, Some(first))];
    let mut other_patient = ct("1.2.826.0.1.3680043.2.1125.3", None);
    other_patient
        .dataset
        .set_str(tags::PATIENT_ID, "PAT-0002")
        .unwrap();

    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    for file in &mut files {
        deidentifier.deidentify_file(file).unwrap();
    }
    deidentifier.deidentify_file(&mut other_patient).unwrap();

    let [a, b] = &files;
    for tag in [
        tags::STUDY_INSTANCE_UID,
        tags::SERIES_INSTANCE_UID,
        tags::FRAME_OF_REFERENCE_UID,
        tags::PATIENT_ID,
    ] {
        assert_eq!(uid_of(&a.dataset, tag), uid_of(&b.dataset, tag), "{tag}");
    }
    assert_ne!(
        uid_of(&a.dataset, tags::STUDY_INSTANCE_UID),
        "1.2.826.0.1.3680043.2.1125.100"
    );
    let a_uid = uid_of(&a.dataset, tags::SOP_INSTANCE_UID);
    assert_ne!(a_uid, first);
    assert_ne!(a_uid, uid_of(&b.dataset, tags::SOP_INSTANCE_UID));
    // Source Image Sequence is X/Z/U*, Type 3 in CT: X; the reference survives in the mapping.
    assert!(b.dataset.get(tags::SOURCE_IMAGE_SEQUENCE).is_none());
    assert_eq!(
        uid_of(a.meta.elements(), tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        a_uid
    );
    assert_eq!(
        uid_of(a.meta.elements(), tags::MEDIA_STORAGE_SOP_CLASS_UID),
        uids::CT_IMAGE_STORAGE
    );
    assert_ne!(
        uid_of(&other_patient.dataset, tags::PATIENT_ID),
        uid_of(&a.dataset, tags::PATIENT_ID),
        "another patient, another dummy"
    );
}

// Covers: REQ-DEID-0003
#[test]
fn a_reference_inside_a_kept_sequence_points_at_the_new_uid() {
    let first = "1.2.826.0.1.3680043.2.1125.1";
    // Source Image Sequence is Type 1 in Enhanced US Volume: kept, its references replaced.
    let mut a = ct(first, None);
    let mut b = ct("1.2.826.0.1.3680043.2.1125.2", Some(first));
    b.dataset
        .set_uid(tags::SOP_CLASS_UID, uids::ENHANCED_US_VOLUME_STORAGE)
        .unwrap();
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    deidentifier.deidentify_file(&mut a).unwrap();
    deidentifier.deidentify_file(&mut b).unwrap();
    let reference = &items(&b.dataset, tags::SOURCE_IMAGE_SEQUENCE)[0];
    assert_eq!(
        uid_of(reference, tags::REFERENCED_SOP_INSTANCE_UID),
        uid_of(&a.dataset, tags::SOP_INSTANCE_UID)
    );
    assert_eq!(
        uid_of(reference, tags::REFERENCED_SOP_CLASS_UID),
        uids::CT_IMAGE_STORAGE
    );
}

// Covers: REQ-DEID-0002
#[test]
fn retain_uids_keeps_the_media_storage_sop_instance_uid() {
    let uid = "1.2.826.0.1.3680043.2.1125.1";
    let mut file = ct(uid, None);
    Deidentifier::new(profile(&[ProfileOption::RetainUids]))
        .deidentify_file(&mut file)
        .unwrap();
    assert_eq!(
        uid_of(file.meta.elements(), tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        uid
    );
    assert_eq!(uid_of(&file.dataset, tags::SOP_INSTANCE_UID), uid);
}

#[test]
fn a_profile_is_validated_once() {
    let options = Options::NONE.with(ProfileOption::RetainSafePrivate);
    let deidentifier = Deidentifier::new(Profile::new(options).unwrap());
    assert_eq!(deidentifier.profile().options(), options);
}

#[test]
fn what_was_read_in_part_stays_marked() {
    // Covers: REQ-DEID-0002
    // Marked at each level: the data set, an item and the File Meta Information, which is built
    // anew. Taken for whole, a writer would write it as the whole.
    let mut item = Dataset::new();
    item.set_str(tags::CODE_VALUE, "69536005").unwrap();
    item.set_unread_from(Some(tags::CODE_MEANING));
    let mut set = instance(uids::CT_IMAGE_STORAGE);
    set.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![item],
    ));
    set.set_unread_from(Some(tags::ANATOMIC_REGION_SEQUENCE));
    let mut meta = Dataset::new();
    meta.set_uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    meta.set_unread_from(Some(tags::TRANSFER_SYNTAX_UID));
    let mut file = DicomFile::new(FileMeta::new(meta), set);

    Deidentifier::new(profile(&[]))
        .deidentify_file(&mut file)
        .unwrap();
    let from = file.meta.elements().unread_from();
    assert_eq!(from, Some(tags::TRANSFER_SYNTAX_UID));
    let from = file.dataset.unread_from();
    assert_eq!(from, Some(tags::ANATOMIC_REGION_SEQUENCE));
    let item = &items(&file.dataset, tags::ANATOMIC_REGION_SEQUENCE)[0];
    assert_eq!(item.unread_from(), Some(tags::CODE_MEANING));
}
