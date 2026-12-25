//! The Clean Structured Content Option (PS3.15 §E.3.4): the Content Items of an SR Content
//! Sequence, an Acquisition Context Sequence and a Specimen Preparation Sequence de-identified by
//! the concept names of Table E.3.4-1, the other attributes by their rows of Table E.1-1.

use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::deid::{
    DeidError, Deidentifier, Mapping, MappingError, MemoryMapping, Profile, ProfileOption,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::ByteOrder;
use dcmkit::object::{ByteRange, DataElement, Dataset, DeferredValue, DicomFile, FileMeta, Value};
use dcmkit::parser::{EditOptions, ReadOptions, WriteOptions, read_file, write_file};

const STRUCTURED: ProfileOption = ProfileOption::CleanStructuredContent;
const PATIENT: &str = "PAT-0001";
/// The SOP Instance UID of an image the report refers to, and of the report itself.
const IMAGE: &str = "1.2.826.0.1.3680043.2.1125.7";
const REPORT: &str = "1.2.826.0.1.3680043.2.1125.1";

/// A Comprehensive SR of a patient, holding `content` in its Content Sequence.
fn report(content: Vec<Dataset<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::COMPREHENSIVE_SR_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, REPORT).unwrap();
    set.set_str(tags::PATIENT_ID, PATIENT).unwrap();
    set.set_str(tags::VALUE_TYPE, "CONTAINER").unwrap();
    set.set_sequence(tags::CONTENT_SEQUENCE, content).unwrap();
    set
}

/// A code item of the Code Sequence Macro.
fn code(scheme: &str, value: &str, meaning: &str) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_str(tags::CODE_VALUE, value).unwrap();
    item.set_str(tags::CODING_SCHEME_DESIGNATOR, scheme)
        .unwrap();
    item.set_str(tags::CODE_MEANING, meaning).unwrap();
    item
}

/// A Content Item of `value_type` named by the concept `(scheme, value)`, without its value.
fn item(value_type: &str, scheme: &str, value: &str) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_str(tags::RELATIONSHIP_TYPE, "CONTAINS").unwrap();
    item.set_str(tags::VALUE_TYPE, value_type).unwrap();
    item.set_sequence(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        vec![code(scheme, value, "a concept")],
    )
    .unwrap();
    item
}

/// A TEXT Content Item.
fn text(scheme: &str, value: &str, text: &str) -> Dataset<'static> {
    let mut item = item("TEXT", scheme, value);
    item.set_str(tags::TEXT_VALUE, text).unwrap();
    item
}

/// A Content Item whose value is the string `value` in the attribute `tag`.
fn valued(value_type: &str, concept: (&str, &str), tag: Tag, value: &str) -> Dataset<'static> {
    let mut item = item(value_type, concept.0, concept.1);
    item.set_str(tag, value).unwrap();
    item
}

/// A UIDREF Content Item.
fn uidref(scheme: &str, value: &str, uid: &str) -> Dataset<'static> {
    let mut item = item("UIDREF", scheme, value);
    item.set_uid(tags::UID, uid).unwrap();
    item
}

/// A COMPOSITE, IMAGE or WAVEFORM Content Item referring to `instance` of `class`.
fn reference(
    value_type: &str,
    scheme: &str,
    value: &str,
    class: &str,
    instance: &str,
) -> Dataset<'static> {
    let mut item = item(value_type, scheme, value);
    let mut referenced = Dataset::new();
    referenced
        .set_uid(tags::REFERENCED_SOP_CLASS_UID, class)
        .unwrap();
    referenced
        .set_uid(tags::REFERENCED_SOP_INSTANCE_UID, instance)
        .unwrap();
    item.set_sequence(tags::REFERENCED_SOP_SEQUENCE, vec![referenced])
        .unwrap();
    item
}

/// A NUM Content Item of the SR, its value in a Measured Value Sequence.
fn num(scheme: &str, value: &str, number: &str) -> Dataset<'static> {
    let mut item = item("NUM", scheme, value);
    let mut measured = Dataset::new();
    measured.set_str(tags::NUMERIC_VALUE, number).unwrap();
    measured
        .set_sequence(
            tags::MEASUREMENT_UNITS_CODE_SEQUENCE,
            vec![code("UCUM", "a", "year")],
        )
        .unwrap();
    item.set_sequence(tags::MEASURED_VALUE_SEQUENCE, vec![measured])
        .unwrap();
    item
}

/// A CODE Content Item.
fn coded(scheme: &str, value: &str, concept: Dataset<'static>) -> Dataset<'static> {
    let mut item = item("CODE", scheme, value);
    item.set_sequence(tags::CONCEPT_CODE_SEQUENCE, vec![concept])
        .unwrap();
    item
}

/// A CONTAINER Content Item holding `children`.
fn container(scheme: &str, value: &str, children: Vec<Dataset<'static>>) -> Dataset<'static> {
    let mut item = item("CONTAINER", scheme, value);
    item.set_str(tags::CONTINUITY_OF_CONTENT, "SEPARATE")
        .unwrap();
    item.set_sequence(tags::CONTENT_SEQUENCE, children).unwrap();
    item
}

/// A mapping with a fixed date shift, which cleans Text Values to `CLEANED` if `cleans`.
struct Fixed {
    inner: MemoryMapping,
    shift: i32,
    cleans: bool,
    asked: Vec<Vec<u8>>,
}

impl Fixed {
    fn new(cleans: bool) -> Fixed {
        Fixed {
            inner: MemoryMapping::new(),
            shift: -2,
            cleans,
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
    fn clean(&mut self, tag: Tag, vr: Vr, _: &[u8]) -> Result<Option<String>, MappingError> {
        assert_eq!(
            (tag, vr),
            (tags::TEXT_VALUE, Vr::Ut),
            "only Text Values here"
        );
        Ok(self.cleans.then(|| "CLEANED".to_owned()))
    }
}

/// De-identifies `set` by `options` through `mapping`, which it returns.
fn run_with<M: Mapping>(set: &mut Dataset<'_>, options: &[ProfileOption], mapping: M) -> M {
    let profile = Profile::new(options.iter().copied().collect()).unwrap();
    let mut deidentifier = Deidentifier::with_mapping(profile, mapping);
    deidentifier.deidentify(set).unwrap();
    deidentifier.into_mapping()
}

fn run(set: &mut Dataset<'_>, options: &[ProfileOption]) -> MemoryMapping {
    run_with(set, options, MemoryMapping::new())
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

fn content<'s, 'a>(set: &'s Dataset<'a>) -> &'s [Dataset<'a>] {
    items(set, tags::CONTENT_SEQUENCE)
}

/// The value of `tag` in `set`, as one string with its padding removed.
fn string(set: &Dataset<'_>, tag: Tag) -> String {
    let bytes = set
        .get(tag)
        .unwrap_or_else(|| panic!("{tag} is there"))
        .value_bytes()
        .expect("bytes");
    String::from_utf8_lossy(bytes)
        .trim_end_matches([' ', '\0'])
        .to_owned()
}

/// The Code Value of the concept name of the Content Item `item`.
fn concept(item: &Dataset<'_>) -> String {
    string(
        &items(item, tags::CONCEPT_NAME_CODE_SEQUENCE)[0],
        tags::CODE_VALUE,
    )
}

/// The Code Values of the concept names of the Content Items in `items`.
fn concepts(items: &[Dataset<'_>]) -> Vec<String> {
    items.iter().map(concept).collect()
}

/// The Referenced SOP Instance UID of a COMPOSITE, IMAGE or WAVEFORM Content Item.
fn referenced(item: &Dataset<'_>) -> String {
    string(
        &items(item, tags::REFERENCED_SOP_SEQUENCE)[0],
        tags::REFERENCED_SOP_INSTANCE_UID,
    )
}

/// The Referenced SOP Class UID of a COMPOSITE, IMAGE or WAVEFORM Content Item.
fn referenced_class(item: &Dataset<'_>) -> String {
    string(
        &items(item, tags::REFERENCED_SOP_SEQUENCE)[0],
        tags::REFERENCED_SOP_CLASS_UID,
    )
}

// Covers: REQ-DEID-0002
#[test]
fn listed_items_go_by_the_table_unlisted_ones_by_table_e_1_1() {
    let mut set = report(vec![
        // Accession Number: X.
        text("DCM", "121022", "ACC-17"),
        // Component ID: D.
        text("DCM", "112347", "COMP-3"),
        // Not listed: the text stays, the person name, date and UID go by their rows of E.1-1.
        text("99ACME", "FALL-1", "John Doe fell"),
        valued("PNAME", ("99ACME", "WHO"), tags::PERSON_NAME, "Doe^John"),
        valued("DATE", ("99ACME", "WHEN"), tags::DATE, "20240301"),
        valued("TIME", ("99ACME", "AT"), tags::TIME, "101010"),
        valued(
            "DATETIME",
            ("99ACME", "THEN"),
            tags::DATE_TIME,
            "20240301101010",
        ),
        uidref("99ACME", "WHICH", "1.2.826.0.1.3680043.2.1125.9"),
        num("99ACME", "SIZE", "42"),
        coded("99ACME", "KIND", code("99ACME", "BIKE", "Bike of John Doe")),
        reference("IMAGE", "99ACME", "SEEN", uids::CT_IMAGE_STORAGE, IMAGE),
    ]);
    let original = set.clone();
    let mut mapping = run(&mut set, &[STRUCTURED]);

    let items = content(&set);
    assert_eq!(
        concepts(items),
        [
            "112347", "FALL-1", "WHO", "WHEN", "AT", "THEN", "WHICH", "SIZE", "KIND", "SEEN"
        ],
        "Accession Number removed"
    );
    assert!(string(&items[0], tags::TEXT_VALUE).starts_with("DEID"), "D");
    let unlisted = &content(&original)[2..];
    assert_eq!(items[1], unlisted[0], "an unlisted TEXT is unchanged");
    assert!(string(&items[2], tags::PERSON_NAME).starts_with("DEID^"));
    assert_eq!(string(&items[3], tags::DATE), "19000101");
    assert_eq!(string(&items[4], tags::TIME), "000000");
    assert_eq!(string(&items[5], tags::DATE_TIME), "19000101000000");
    let uid = mapping.uid("1.2.826.0.1.3680043.2.1125.9").unwrap();
    assert_eq!(string(&items[6], tags::UID), uid.as_str(), "U");
    for (got, was) in items[7..].iter().zip(&unlisted[6..]) {
        if concept(got) == "SEEN" {
            assert_eq!(referenced(got), mapping.uid(IMAGE).unwrap().as_str(), "U");
            assert_eq!(referenced_class(got), uids::CT_IMAGE_STORAGE);
        } else {
            assert_eq!(got, was, "NUM and CODE are unchanged");
        }
    }
    assert_eq!(
        string(&items[1], tags::RELATIONSHIP_TYPE),
        "CONTAINS",
        "the structure stays"
    );
}

// Covers: REQ-DEID-0002
#[test]
fn every_value_type_the_table_uses() {
    let ecg = uids::TWELVE_LEAD_ECG_WAVEFORM_STORAGE;
    let mut implant = reference("COMPOSITE", "DCM", "112371", uids::CT_IMAGE_STORAGE, IMAGE);
    // A class UID and a frame of the reference stay.
    implant
        .item_mut(tags::REFERENCED_SOP_SEQUENCE, 0)
        .unwrap()
        .set_str(tags::REFERENCED_FRAME_NUMBER, "3")
        .unwrap();
    let mut set = report(vec![
        // D, by Value Type.
        text("DCM", "112347", "COMP-3"),
        valued("PNAME", ("NCDR", "76"), tags::PERSON_NAME, "Doe^Jane"),
        valued("DATE", ("DCM", "127857"), tags::DATE, "20240301"),
        valued("TIME", ("DCM", "127858"), tags::TIME, "101010"),
        valued(
            "DATETIME",
            ("DCM", "113723"),
            tags::DATE_TIME,
            "20240301101010",
        ),
        uidref("DCM", "112357", "1.2.826.0.1.3680043.2.1125.9"),
        implant,
        reference("IMAGE", "DCM", "113795", uids::CT_IMAGE_STORAGE, IMAGE),
        reference(
            "WAVEFORM",
            "DCM",
            "121143",
            ecg,
            "1.2.826.0.1.3680043.2.1125.8",
        ),
        // X.
        num("NCIt", "C54627", "12"),
        coded("DCM", "121032", code("SCT", "248153007", "Male")),
        container("DCM", "121000", vec![text("99ACME", "UDI", "(01)123")]),
        reference("COMPOSITE", "DCM", "121120", uids::CT_IMAGE_STORAGE, IMAGE),
        reference("IMAGE", "DCM", "121080", uids::CT_IMAGE_STORAGE, IMAGE),
        reference("WAVEFORM", "DCM", "121080", ecg, IMAGE),
    ]);
    // The instance referred to, de-identified in the same run: its new UID is the reference's.
    let mut image = Dataset::new();
    image
        .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    image.set_uid(tags::SOP_INSTANCE_UID, IMAGE).unwrap();
    image.set_str(tags::PATIENT_ID, PATIENT).unwrap();
    let profile = Profile::new([STRUCTURED].into_iter().collect()).unwrap();
    let mut deidentifier = Deidentifier::new(profile);
    deidentifier.deidentify(&mut set).unwrap();
    deidentifier.deidentify(&mut image).unwrap();
    let new_image = string(&image, tags::SOP_INSTANCE_UID);
    assert_ne!(new_image, IMAGE);

    let items = content(&set);
    assert_eq!(
        concepts(items),
        [
            "112347", "76", "127857", "127858", "113723", "112357", "112371", "113795", "121143"
        ],
        "every X removed: NUM, CODE, CONTAINER, COMPOSITE, IMAGE, WAVEFORM"
    );
    assert!(string(&items[0], tags::TEXT_VALUE).starts_with("DEID"));
    assert_eq!(items[0].get(tags::TEXT_VALUE).unwrap().vr, Vr::Ut);
    assert!(string(&items[1], tags::PERSON_NAME).starts_with("DEID^"));
    assert_eq!(string(&items[2], tags::DATE), "19000101");
    assert_eq!(string(&items[3], tags::TIME), "000000");
    assert_eq!(string(&items[4], tags::DATE_TIME), "19000101000000");
    let uid = string(&items[5], tags::UID);
    assert!(uid.starts_with("2.25."), "{uid}");
    for item in &items[6..8] {
        assert_eq!(referenced(item), new_image, "consistent with the run");
        assert_eq!(referenced_class(item), uids::CT_IMAGE_STORAGE, "kept");
    }
    let frame = &self::items(&items[6], tags::REFERENCED_SOP_SEQUENCE)[0];
    assert_eq!(string(frame, tags::REFERENCED_FRAME_NUMBER), "3");
    assert!(referenced(&items[8]).starts_with("2.25."));
    assert_eq!(referenced_class(&items[8]), ecg);
}

// Covers: REQ-DEID-0002
#[test]
fn x_removes_the_item_with_its_children_and_keeps_its_siblings() {
    let udi = container(
        "DCM",
        "121000",
        vec![container(
            "99ACME",
            "PART",
            vec![text("99ACME", "SERIAL", "SN-0042")],
        )],
    );
    let mut set = report(vec![
        text("99ACME", "BEFORE", "one"),
        udi,
        text("99ACME", "AFTER", "two"),
    ]);
    run(&mut set, &[STRUCTURED]);
    assert_eq!(concepts(content(&set)), ["BEFORE", "AFTER"]);
    assert_eq!(string(&content(&set)[1], tags::TEXT_VALUE), "two");
}

// Covers: REQ-DEID-0002
#[test]
fn x_or_d_on_a_content_item_is_always_d() {
    // Without the option's table, Table E.1-1a would remove them where the type is unknown.
    let mut set = report(vec![
        // Content Date, Content Time, DateTime Started.
        valued("DATE", ("DCM", "111018"), tags::DATE, "20240301"),
        valued("TIME", ("DCM", "111019"), tags::TIME, "101010"),
        valued(
            "DATETIME",
            ("DCM", "111526"),
            tags::DATE_TIME,
            "20240301101010",
        ),
        // Procedure Action ID, Frame of Reference UID, Referenced Segment.
        text("DCM", "121124", "ACT-9"),
        uidref("DCM", "112227", "1.2.826.0.1.3680043.2.1125.9"),
        reference("IMAGE", "DCM", "121191", uids::CT_IMAGE_STORAGE, IMAGE),
    ]);
    let mut mapping = run(&mut set, &[STRUCTURED]);
    let items = content(&set);
    assert_eq!(items.len(), 6, "none removed");
    assert_eq!(string(&items[0], tags::DATE), "19000101");
    assert_eq!(string(&items[1], tags::TIME), "000000");
    assert_eq!(string(&items[2], tags::DATE_TIME), "19000101000000");
    assert!(string(&items[3], tags::TEXT_VALUE).starts_with("DEID"));
    let uid = mapping.uid("1.2.826.0.1.3680043.2.1125.9").unwrap();
    assert_eq!(string(&items[4], tags::UID), uid.as_str());
    assert_eq!(referenced(&items[5]), mapping.uid(IMAGE).unwrap().as_str());
}

// Covers: REQ-DEID-0002
#[test]
fn k_keeps_the_value_under_its_option() {
    let make = || {
        report(vec![
            // Subject Age, Subject Sex: Retain Patient Characteristics.
            num("DCM", "121033", "42"),
            coded("DCM", "121032", code("SCT", "248153007", "Male")),
            // Unique Device Identifiers, Device Observer UID: Retain Device Identity.
            container(
                "DCM",
                "121000",
                vec![
                    text("DCM", "121022", "ACC-17"),
                    text("99ACME", "UDI", "(01)123"),
                ],
            ),
            uidref("DCM", "121012", "1.2.826.0.1.3680043.2.1125.9"),
            // Derived Fiducial, Acquired Image: Retain UIDs.
            uidref("DCM", "112357", "1.2.826.0.1.3680043.2.1125.10"),
            reference("IMAGE", "DCM", "113795", uids::CT_IMAGE_STORAGE, IMAGE),
            // Acquisition Date: Retain Longitudinal Temporal Information With Full Dates.
            valued("DATE", ("DCM", "126201"), tags::DATE, "20240301"),
        ])
    };
    let original = make();
    let deidentified = |options: &[ProfileOption]| {
        let mut set = make();
        run(&mut set, options);
        set
    };

    let set = deidentified(&[STRUCTURED, ProfileOption::RetainPatientCharacteristics]);
    let items = content(&set);
    assert_eq!(
        concepts(items),
        ["121033", "121032", "121012", "112357", "113795"],
        "Unique Device Identifiers and Acquisition Date: X; Device Observer UID: X/D, so D"
    );
    assert_eq!(items[0], content(&original)[0], "NUM kept");
    assert_eq!(items[1], content(&original)[1], "CODE kept");

    let set = deidentified(&[STRUCTURED, ProfileOption::RetainDeviceIdentity]);
    let items = content(&set);
    assert_eq!(concepts(items), ["121000", "121012", "112357", "113795"]);
    assert_eq!(
        concepts(content(&items[0])),
        ["UDI"],
        "a CONTAINER kept has its children de-identified"
    );
    assert_eq!(
        string(&items[1], tags::UID),
        "1.2.826.0.1.3680043.2.1125.9",
        "UID kept, though its row of Table E.1-1 is U"
    );
    assert_ne!(
        string(&items[2], tags::UID),
        "1.2.826.0.1.3680043.2.1125.10",
        "Derived Fiducial: D without Retain UIDs"
    );

    let set = deidentified(&[STRUCTURED, ProfileOption::RetainUids]);
    let items = content(&set);
    assert_eq!(concepts(items), ["121012", "112357", "113795"]);
    for (item, original) in items.iter().zip(&content(&original)[3..6]) {
        assert_eq!(item, original, "{}", concept(item));
    }

    let set = deidentified(&[STRUCTURED, ProfileOption::RetainLongitudinalFullDates]);
    let items = content(&set);
    assert_eq!(concept(items.last().unwrap()), "126201");
    assert_eq!(string(items.last().unwrap(), tags::DATE), "20240301");
}

// Covers: REQ-DEID-0002, REQ-DEID-0003
#[test]
fn c_with_modified_dates_shifts_dates_and_keeps_times() {
    let modified = ProfileOption::RetainLongitudinalModifiedDates;
    let mut set = report(vec![
        // Acquisition Date, DateTime and Time: X, or C with Modified Dates.
        valued("DATE", ("DCM", "126201"), tags::DATE, "20240301"),
        valued(
            "DATETIME",
            ("DCM", "130884"),
            tags::DATE_TIME,
            "20240301101010.5",
        ),
        valued("TIME", ("DCM", "126202"), tags::TIME, "101010"),
        // Unparsable: the row's Basic Profile action, X; X/D (Content Date): D.
        item("DATE", "DCM", "126201"),
        item("DATETIME", "DCM", "130884"),
        item("DATE", "DCM", "111018"),
        // Not listed: the row of Date (0040,A121) in Table E.1-1 cleans it alike.
        valued("DATE", ("99ACME", "WHEN"), tags::DATE, "20240301"),
    ]);
    let set_bytes = |set: &mut Dataset<'_>, index: usize, tag: Tag, vr: Vr, value: &[u8]| {
        set.item_mut(tags::CONTENT_SEQUENCE, index)
            .unwrap()
            .insert(DataElement::bytes(tag, vr, value.to_vec()));
    };
    set_bytes(&mut set, 3, tags::DATE, Vr::Da, b"2024");
    set_bytes(&mut set, 4, tags::DATE_TIME, Vr::Dt, b"202403");
    set_bytes(&mut set, 5, tags::DATE, Vr::Da, b"20240231");
    let mapping = run_with(&mut set, &[STRUCTURED, modified], Fixed::new(false));
    assert!(mapping.asked.iter().all(|id| id == PATIENT.as_bytes()));
    assert!(!mapping.asked.is_empty());

    let items = content(&set);
    assert_eq!(
        concepts(items),
        ["126201", "130884", "126202", "111018", "WHEN"],
        "the unparsable X ones removed"
    );
    assert_eq!(string(&items[0], tags::DATE), "20240228");
    assert_eq!(string(&items[1], tags::DATE_TIME), "20240228101010.5");
    assert_eq!(string(&items[2], tags::TIME), "101010", "kept");
    assert_eq!(string(&items[3], tags::DATE), "19000101", "X/D: D");
    assert_eq!(string(&items[4], tags::DATE), "20240228");
}

// Covers: REQ-DEID-0002
#[test]
fn c_with_clean_descriptors_cleans_a_text_through_the_mapping() {
    let descriptors = ProfileOption::CleanDescriptors;
    let make = || {
        report(vec![
            // Acquisition Protocol: X, C. Drug administered: X/D, C.
            // Administration of radiopharmaceutical: D, C.
            text("DCM", "125203", "Protocol of Dr. Doe"),
            text("DCM", "122083", "Drug for John Doe"),
            text("SCT", "440252007", "Given to John Doe"),
        ])
    };
    let mut set = make();
    run_with(&mut set, &[STRUCTURED, descriptors], Fixed::new(true));
    let items = content(&set);
    assert_eq!(items.len(), 3);
    for item in items {
        assert_eq!(
            string(item, tags::TEXT_VALUE),
            "CLEANED",
            "{}",
            concept(item)
        );
    }

    // Without a cleaned value, the Basic Profile's action: X, X/D as D, D.
    let mut set = make();
    run_with(&mut set, &[STRUCTURED, descriptors], Fixed::new(false));
    let items = content(&set);
    assert_eq!(concepts(items), ["122083", "440252007"]);
    for item in items {
        assert!(string(item, tags::TEXT_VALUE).starts_with("DEID"));
    }

    // Without Clean Descriptors, the Basic Profile's action too, the mapping not asked.
    let mut set = make();
    run_with(&mut set, &[STRUCTURED], Fixed::new(true));
    assert_eq!(concepts(content(&set)), ["122083", "440252007"]);
}

/// Equipment Identification (DCM 121122) is `K` under Retain Device Identity and `C` under Clean
/// Descriptors: with both, column order gives `K`.
// Covers: REQ-DEID-0002
#[test]
fn of_two_options_that_disagree_the_earlier_column_wins() {
    let device = ProfileOption::RetainDeviceIdentity;
    let descriptors = ProfileOption::CleanDescriptors;
    let make = || report(vec![text("DCM", "121122", "Scanner 7 of St. Elsewhere")]);
    for (options, expected) in [
        (
            &[STRUCTURED, device, descriptors][..],
            Some("Scanner 7 of St. Elsewhere"),
        ),
        (&[STRUCTURED, descriptors][..], Some("CLEANED")),
        (
            &[STRUCTURED, device][..],
            Some("Scanner 7 of St. Elsewhere"),
        ),
        (&[STRUCTURED][..], None),
    ] {
        let mut set = make();
        run_with(&mut set, options, Fixed::new(true));
        let got = content(&set)
            .first()
            .map(|item| string(item, tags::TEXT_VALUE));
        assert_eq!(got.as_deref(), expected, "{options:?}");
    }
}

// Covers: REQ-DEID-0002
#[test]
fn a_concept_is_matched_by_designator_and_value_whatever_its_version() {
    // Catheterization Operator, which the table writes `NCDR [2.0b]`.
    let operator = |version: Option<&str>| {
        let mut item = valued("PNAME", ("NCDR", "76"), tags::PERSON_NAME, "Doe^Jane");
        if let Some(version) = version {
            item.item_mut(tags::CONCEPT_NAME_CODE_SEQUENCE, 0)
                .unwrap()
                .set_str(tags::CODING_SCHEME_VERSION, version)
                .unwrap();
        }
        item
    };
    // Accession Number with a version the table does not give, and padded values.
    let mut padded = text("DCM", "121022", "ACC-17");
    let name = padded
        .item_mut(tags::CONCEPT_NAME_CODE_SEQUENCE, 0)
        .unwrap();
    name.insert(DataElement::bytes(
        tags::CODE_VALUE,
        Vr::Sh,
        b" 121022 ".to_vec(),
    ));
    name.insert(DataElement::bytes(
        tags::CODING_SCHEME_DESIGNATOR,
        Vr::Sh,
        b"DCM ".to_vec(),
    ));
    name.set_str(tags::CODING_SCHEME_VERSION, "01").unwrap();
    let mut set = report(vec![
        operator(None),
        operator(Some("2.0b")),
        operator(Some("3.1")),
        padded,
    ]);
    run(&mut set, &[STRUCTURED]);
    let items = content(&set);
    assert_eq!(items.len(), 3, "Accession Number removed");
    for item in items {
        assert!(string(item, tags::PERSON_NAME).starts_with("DEID^"));
    }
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

/// A concept name that is absent is not listed; one that cannot be read fails closed.
// Covers: REQ-DEID-0002
#[test]
fn an_item_whose_concept_name_cannot_be_read_fails_closed() {
    // Accession Number (X) as an item would have it, but each with its concept name absent.
    let mut long = text("DCM", "121022", "ACC-1");
    let name = long.item_mut(tags::CONCEPT_NAME_CODE_SEQUENCE, 0).unwrap();
    name.remove(tags::CODE_VALUE);
    name.set_str(tags::LONG_CODE_VALUE, "121022").unwrap();
    let mut nameless = text("DCM", "121022", "ACC-2");
    nameless.remove(tags::CONCEPT_NAME_CODE_SEQUENCE);
    let mut empty = text("DCM", "121022", "ACC-3");
    empty
        .set_sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, Vec::new())
        .unwrap();
    let unlisted = vec![long, nameless, empty];
    let mut set = report(unlisted.clone());
    run(&mut set, &[STRUCTURED]);
    assert_eq!(content(&set), &unlisted[..], "kept as they are");

    // Listed, but for another Value Type: not cleaned as listed. Its Text Value is no value of a
    // CODE, and goes by the library's own table; by Table E.1-1 alone it stays.
    let mut other = text("DCM", "121022", "ACC-6");
    other.set_str(tags::VALUE_TYPE, "CODE").unwrap();
    let mut set = report(vec![other.clone()]);
    let mut by_table_only = set.clone();
    run(&mut set, &[STRUCTURED]);
    assert_eq!(content(&set).len(), 1);
    assert!(string(&content(&set)[0], tags::TEXT_VALUE).starts_with("DEID"));
    let profile = Profile::new(STRUCTURED.into()).unwrap().table_only();
    Deidentifier::new(profile)
        .deidentify(&mut by_table_only)
        .unwrap();
    assert_eq!(content(&by_table_only), [other]);

    // Listed, with a Value Type that cannot be read; a concept name not read as items, or not
    // text: dummies, as in a sequence that is `D`.
    let mut untyped = text("DCM", "121022", "ACC-4");
    untyped.remove(tags::VALUE_TYPE);
    let mut unknown = text("DCM", "121022", "ACC-5");
    unknown.set_str(tags::VALUE_TYPE, "PROSE").unwrap();
    let mut lower = text("DCM", "121022", "ACC-7");
    lower.insert(DataElement::bytes(
        tags::VALUE_TYPE,
        Vr::Cs,
        b"text".to_vec(),
    ));
    let mut binary = text("DCM", "121022", "ACC-8");
    binary.insert(DataElement::bytes(
        tags::VALUE_TYPE,
        Vr::Cs,
        b"\xFF\xFE".to_vec(),
    ));
    let mut undecoded = text("99ACME", "ANY", "ACC-9");
    undecoded.insert(DataElement::bytes(
        tags::CONCEPT_NAME_CODE_SEQUENCE,
        Vr::Un,
        b"\xFE\xFF\x00\xE0\x08\x00\x00\x00Doe^John".to_vec(),
    ));
    let mut garbled = text("DCM", "121022", "ACC-10");
    garbled
        .item_mut(tags::CONCEPT_NAME_CODE_SEQUENCE, 0)
        .unwrap()
        .insert(DataElement::bytes(
            tags::CODE_VALUE,
            Vr::Sh,
            b"\xFF\xFE".to_vec(),
        ));
    let mut set = report(vec![untyped, unknown, lower, binary, undecoded, garbled]);
    run(&mut set, &[STRUCTURED]);
    let items = content(&set);
    assert_eq!(items.len(), 6);
    for item in items {
        let value = string(item, tags::TEXT_VALUE);
        assert!(value.starts_with("DEID"), "{value}");
    }
    assert!(
        items[4].get(tags::CONCEPT_NAME_CODE_SEQUENCE).is_none(),
        "not read as items: removed"
    );

    // Left unread: the de-identifier cannot tell, and says so.
    let in_name = |tag: Tag| {
        let mut item = text("DCM", "121022", "ACC-11");
        item.item_mut(tags::CONCEPT_NAME_CODE_SEQUENCE, 0)
            .unwrap()
            .insert(deferred(tag, Vr::Sh));
        item
    };
    let mut typeless = text("DCM", "121022", "ACC-12");
    typeless.insert(deferred(tags::VALUE_TYPE, Vr::Cs));
    for (item, tag) in [
        (typeless, tags::VALUE_TYPE),
        (in_name(tags::CODE_VALUE), tags::CODE_VALUE),
        (
            in_name(tags::CODING_SCHEME_DESIGNATOR),
            tags::CODING_SCHEME_DESIGNATOR,
        ),
    ] {
        let mut set = report(vec![item]);
        let profile = Profile::new([STRUCTURED].into_iter().collect()).unwrap();
        let error = Deidentifier::new(profile).deidentify(&mut set).unwrap_err();
        assert!(
            matches!(error, DeidError::Deferred { tag: t } if t == tag),
            "{tag}: {error}"
        );
    }
}

/// A Text Value on an item that is no TEXT is not its value, and no row of Table E.3.4-1 is about
/// it: the library's own table acts on it, whether the table lists the item or not.
// Covers: REQ-DEID-0002
#[test]
fn a_text_value_on_an_item_of_another_value_type_goes() {
    let stray = |mut item: Dataset<'static>| {
        item.set_str(tags::TEXT_VALUE, "Mr. Doe is allergic")
            .unwrap();
        item
    };
    let mut untyped = text("99ACME", "NOTE", "Mr. Doe is allergic");
    untyped.remove(tags::VALUE_TYPE);
    let mut binary = untyped.clone();
    binary.insert(DataElement::bytes(
        tags::VALUE_TYPE,
        Vr::Cs,
        &b"\xFF\xFE"[..],
    ));
    let tree = || {
        report(vec![
            stray(num("99ACME", "SIZE", "12")),
            stray(coded("99ACME", "KIND", code("99ACME", "A", "a kind"))),
            stray(valued(
                "PNAME",
                ("DCM", "121008"),
                tags::PERSON_NAME,
                "Doe^John",
            )),
            stray(uidref("99ACME", "UID", IMAGE)),
            untyped.clone(),
            binary.clone(),
            text("99ACME", "NOTE", "kept"),
        ])
    };
    let left = |options: &[ProfileOption]| {
        let mut set = tree();
        run_with(&mut set, options, Fixed::new(true));
        let texts: Vec<String> = content(&set)
            .iter()
            .map(|item| string(item, tags::TEXT_VALUE))
            .collect();
        texts
    };
    let texts = left(&[STRUCTURED]);
    assert_eq!(texts.len(), 7);
    assert_eq!(texts[6], "kept");
    for text in &texts[..6] {
        assert!(text.starts_with("DEID"), "{texts:?}");
    }
    let texts = left(&[STRUCTURED, ProfileOption::CleanDescriptors]);
    assert_eq!(texts[..6], ["CLEANED"; 6]);
    assert_eq!(texts[6], "kept");

    // A Value Type left unread is an error, and nothing is guessed.
    let mut unread = text("99ACME", "NOTE", "Mr. Doe is allergic");
    unread.insert(deferred(tags::VALUE_TYPE, Vr::Cs));
    let mut set = report(vec![unread]);
    let result = Deidentifier::new(Profile::new(STRUCTURED.into()).unwrap()).deidentify(&mut set);
    assert!(
        matches!(result, Err(DeidError::Deferred { tag }) if tag == tags::VALUE_TYPE),
        "{result:?}"
    );
}

// Covers: REQ-DEID-0002
#[test]
fn nested_content_trees_are_cleaned_at_every_depth() {
    let mut set = report(vec![container(
        "99ACME",
        "FINDINGS",
        vec![container(
            "99ACME",
            "FINDING",
            vec![
                text("DCM", "121022", "ACC-17"),
                text("DCM", "112347", "COMP-3"),
                text("99ACME", "NOTE", "seen"),
                valued("PNAME", ("DCM", "121088"), tags::PERSON_NAME, "Doe^Jane"),
            ],
        )],
    )]);
    run(&mut set, &[STRUCTURED]);
    let outer = &content(&set)[0];
    let inner = &content(outer)[0];
    assert_eq!(concept(inner), "FINDING");
    let leaves = content(inner);
    assert_eq!(
        concepts(leaves),
        ["112347", "NOTE"],
        "Accession Number, Fellow: X"
    );
    assert!(string(&leaves[0], tags::TEXT_VALUE).starts_with("DEID"));
    assert_eq!(string(&leaves[1], tags::TEXT_VALUE), "seen");
}

// Covers: REQ-DEID-0002
#[test]
fn acquisition_context_and_specimen_preparation_are_cleaned_alike() {
    // The Content Item Macro's NUMERIC is NUM: Subject Age (X).
    let mut age = item("NUMERIC", "DCM", "121033");
    age.set_str(tags::NUMERIC_VALUE, "42").unwrap();
    let mut weight = item("NUMERIC", "99ACME", "LOAD");
    weight.set_str(tags::NUMERIC_VALUE, "7").unwrap();
    let context = vec![
        age,
        weight.clone(),
        text("DCM", "112347", "COMP-3"),
        valued("PNAME", ("99ACME", "BY"), tags::PERSON_NAME, "Doe^Jane"),
    ];

    // A step of a specimen's preparation, with a modifier.
    let mut step = text("99ACME", "STAIN", "H&E");
    step.set_sequence(
        tags::CONTENT_ITEM_MODIFIER_SEQUENCE,
        vec![
            text("DCM", "121022", "ACC-17"),
            text("99ACME", "HOW", "long"),
        ],
    )
    .unwrap();
    let mut preparation = Dataset::new();
    preparation
        .set_sequence(
            tags::SPECIMEN_PREPARATION_STEP_CONTENT_ITEM_SEQUENCE,
            vec![
                text("DCM", "121022", "ACC-18"),
                step,
                valued("PNAME", ("DCM", "121088"), tags::PERSON_NAME, "Doe^Jane"),
            ],
        )
        .unwrap();
    let mut specimen = Dataset::new();
    specimen
        .set_sequence(tags::SPECIMEN_PREPARATION_SEQUENCE, vec![preparation])
        .unwrap();

    let mut set = Dataset::new();
    set.set_uid(
        tags::SOP_CLASS_UID,
        uids::VL_WHOLE_SLIDE_MICROSCOPY_IMAGE_STORAGE,
    )
    .unwrap();
    set.set_str(tags::PATIENT_ID, PATIENT).unwrap();
    set.set_sequence(tags::ACQUISITION_CONTEXT_SEQUENCE, context)
        .unwrap();
    set.set_sequence(tags::SPECIMEN_DESCRIPTION_SEQUENCE, vec![specimen])
        .unwrap();
    let mut basic = set.clone();
    run(&mut set, &[STRUCTURED]);

    let context = items(&set, tags::ACQUISITION_CONTEXT_SEQUENCE);
    assert_eq!(concepts(context), ["LOAD", "112347", "BY"]);
    assert_eq!(context[0], weight, "unlisted: unchanged");
    assert!(string(&context[1], tags::TEXT_VALUE).starts_with("DEID"));
    assert!(string(&context[2], tags::PERSON_NAME).starts_with("DEID^"));

    let specimen = &items(&set, tags::SPECIMEN_DESCRIPTION_SEQUENCE)[0];
    let preparation = &items(specimen, tags::SPECIMEN_PREPARATION_SEQUENCE)[0];
    let steps = items(
        preparation,
        tags::SPECIMEN_PREPARATION_STEP_CONTENT_ITEM_SEQUENCE,
    );
    assert_eq!(concepts(steps), ["STAIN"], "Accession Number and Fellow: X");
    assert_eq!(string(&steps[0], tags::TEXT_VALUE), "H&E");
    let modifiers = items(&steps[0], tags::CONTENT_ITEM_MODIFIER_SEQUENCE);
    assert_eq!(concepts(modifiers), ["HOW"]);

    // Without the option: X/Z and Z, by the IOD's types.
    run(&mut basic, &[]);
    let emptied = |set: &Dataset<'_>, tag| set.get(tag).is_none_or(|e| e.value_len() == 0);
    assert!(emptied(&basic, tags::ACQUISITION_CONTEXT_SEQUENCE));
    let specimen = &items(&basic, tags::SPECIMEN_DESCRIPTION_SEQUENCE)[0];
    assert!(
        items(specimen, tags::SPECIMEN_PREPARATION_SEQUENCE).is_empty(),
        "Z"
    );
}

// Covers: REQ-DEID-0002
#[test]
fn waveform_annotations_and_the_basic_profile_are_unchanged() {
    let tree = || {
        vec![
            text("DCM", "121022", "ACC-17"),
            text("99ACME", "NOTE", "John Doe fell"),
        ]
    };
    // Waveform Annotation Sequence: `C` under the option, the Basic Profile's X/D.
    let mut set = report(tree());
    set.set_uid(tags::SOP_CLASS_UID, uids::TWELVE_LEAD_ECG_WAVEFORM_STORAGE)
        .unwrap();
    set.set_sequence(tags::WAVEFORM_ANNOTATION_SEQUENCE, tree())
        .unwrap();
    let mut basic = set.clone();
    run(&mut set, &[STRUCTURED]);
    run(&mut basic, &[]);
    assert_eq!(
        set.get(tags::WAVEFORM_ANNOTATION_SEQUENCE),
        basic.get(tags::WAVEFORM_ANNOTATION_SEQUENCE)
    );
    assert_eq!(
        concepts(content(&set)),
        ["NOTE"],
        "Content Sequence cleaned"
    );

    // Without the option, Content Sequence is D: every item stays, its free text a dummy.
    let items = content(&basic);
    assert_eq!(items.len(), 2);
    for item in items {
        assert!(string(item, tags::TEXT_VALUE).starts_with("DEID"));
    }
}

// Covers: REQ-DEID-0004
#[test]
fn records_the_option() {
    let mut set = report(vec![text("DCM", "121022", "ACC-17")]);
    run(&mut set, &[STRUCTURED]);
    let methods = items(&set, tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE);
    let codes: Vec<(String, String)> = methods
        .iter()
        .map(|m| {
            (
                string(m, tags::CODING_SCHEME_DESIGNATOR),
                string(m, tags::CODE_VALUE),
            )
        })
        .collect();
    assert_eq!(
        codes,
        [
            ("DCM".to_owned(), "113100".to_owned()),
            ("DCM".to_owned(), "113104".to_owned())
        ]
    );
    assert!(
        string(&set, tags::DEIDENTIFICATION_METHOD).contains("Clean Structured Content Option")
    );
}

// Covers: REQ-DEID-0002, REQ-DEID-0005
#[test]
fn through_the_edit_the_same_result() {
    let mut set = report(vec![
        text("DCM", "121022", "ACC-17"),
        container(
            "99ACME",
            "FINDING",
            vec![
                text("DCM", "112347", "COMP-3"),
                valued("DATE", ("DCM", "126201"), tags::DATE, "20240301"),
                reference("IMAGE", "DCM", "113795", uids::CT_IMAGE_STORAGE, IMAGE),
            ],
        ),
        text("99ACME", "NOTE", "seen"),
    ]);
    set.set_sequence(
        tags::ACQUISITION_CONTEXT_SEQUENCE,
        vec![text("DCM", "112347", "COMP-4")],
    )
    .unwrap();
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    let explicit = dcmkit::encoding::TransferSyntax::ExplicitVrLittleEndian;
    let bytes = write_file(&file, explicit, WriteOptions::new())
        .unwrap()
        .bytes;

    let options = [STRUCTURED, ProfileOption::RetainLongitudinalModifiedDates];
    let profile = Profile::new(options.into_iter().collect()).unwrap();
    let mut deidentifier = Deidentifier::new(profile);
    let out = deidentifier
        .deidentify_bytes(&bytes, &ReadOptions::new(), &EditOptions::new())
        .unwrap();
    let mut memory = read_file(&bytes).unwrap();
    deidentifier.deidentify_file(&mut memory).unwrap();
    let edited = read_file(&out).unwrap();

    assert_eq!(edited.dataset, memory.dataset);
    let items = content(&edited.dataset);
    assert_eq!(concepts(items), ["FINDING", "NOTE"]);
    let finding = content(&items[0]);
    assert_eq!(concepts(finding), ["112347", "126201", "113795"]);
    assert_ne!(string(&finding[1], tags::DATE), "20240301", "shifted");
}

/// A mapping that cleans every Text Value to a value of its own, or to nothing.
struct Cleaning {
    inner: MemoryMapping,
    cleans: bool,
}

impl Mapping for Cleaning {
    fn uid(&mut self, original: &str) -> Result<Uid, MappingError> {
        self.inner.uid(original)
    }
    fn dummy(&mut self, vr: Vr, original: &[u8]) -> Result<String, MappingError> {
        self.inner.dummy(vr, original)
    }
    fn date_shift(&mut self, _: &[u8]) -> Result<i32, MappingError> {
        Ok(-400)
    }
    fn clean(&mut self, _: Tag, _: Vr, _: &[u8]) -> Result<Option<String>, MappingError> {
        Ok(self.cleans.then(|| "SCRUBBED".to_owned()))
    }
}

/// The markers of [`marked`]: a text, a person name, a date, a time, a date time, and a UID.
const MARK_TEXT: &str = "QZXMARKQ";
const MARK_NAME: &str = "QZX^MARK";
const MARK_DATE: &str = "19870615";
const MARK_TIME: &str = "134217";
const MARK_DATE_TIME: &str = "19870615134217";
const MARK_UID: &str = "1.2.826.0.1.3680043.2.1125.615987";

/// A Content Item of `rule`'s concept and Value Type with a marker value of that type, and the
/// marker, and whether it is a UID.
fn marked(rule: &dcmkit::deid::ContentRule) -> (Dataset<'static>, &'static str, bool) {
    use dcmkit::dictionary::sr::ValueType;
    let (scheme, value) = (rule.code.scheme, rule.code.value);
    match rule.value_type {
        ValueType::Text => (text(scheme, value, MARK_TEXT), MARK_TEXT, false),
        ValueType::PName => {
            let item = valued("PNAME", (scheme, value), tags::PERSON_NAME, MARK_NAME);
            (item, MARK_NAME, false)
        }
        ValueType::Date => {
            let item = valued("DATE", (scheme, value), tags::DATE, MARK_DATE);
            (item, MARK_DATE, false)
        }
        ValueType::Time => {
            let item = valued("TIME", (scheme, value), tags::TIME, MARK_TIME);
            (item, MARK_TIME, false)
        }
        ValueType::DateTime => {
            let item = valued("DATETIME", (scheme, value), tags::DATE_TIME, MARK_DATE_TIME);
            (item, MARK_DATE_TIME, false)
        }
        ValueType::UidRef => (uidref(scheme, value, MARK_UID), MARK_UID, true),
        ValueType::Num => (num(scheme, value, MARK_TIME), MARK_TIME, false),
        ValueType::Code => {
            let item = coded(scheme, value, code("99ACME", MARK_TEXT, "a value"));
            (item, MARK_TEXT, false)
        }
        ValueType::Container => {
            let child = text("99ACME", "NOTE", MARK_TEXT);
            (container(scheme, value, vec![child]), MARK_TEXT, false)
        }
        other => {
            let class = uids::CT_IMAGE_STORAGE;
            let item = reference(other.as_str(), scheme, value, class, MARK_UID);
            (item, MARK_UID, true)
        }
    }
}

/// Every string value of `set` at any depth, each followed by `|`; UIDs only if `uids`, since a
/// new UID's digits can hold anything.
fn all_text(set: &Dataset<'_>, uids: bool, out: &mut Vec<u8>) {
    for element in set {
        match &element.value {
            Value::Bytes(bytes) if uids || element.vr != Vr::Ui => {
                out.extend_from_slice(bytes);
                out.push(b'|');
            }
            Value::Sequence(items) => {
                for item in items {
                    all_text(item, uids, out);
                }
            }
            _ => {}
        }
    }
}

proptest::proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// The value of a Content Item the table lists survives only where its row keeps it (`K`),
    /// or where `C` keeps a time (Modified Dates moves whole days); every other action removes
    /// it, gives it a dummy, or cleans it to the mapping's value.
    // Covers: REQ-DEID-0002
    #[test]
    fn a_listed_value_survives_only_where_its_row_keeps_it(
        index in 0..dcmkit::deid::content_rules().len(),
        option_bits in 0u16..1024,
        cleans in proptest::prelude::any::<bool>(),
        nested in proptest::prelude::any::<bool>(),
    ) {
        let rule = &dcmkit::deid::content_rules()[index];
        let mut options: dcmkit::deid::Options = dcmkit::deid::Options::ALL
            .iter()
            .enumerate()
            .filter(|(bit, _)| option_bits & (1 << bit) != 0)
            .map(|(_, option)| option)
            .collect();
        options = options.with(STRUCTURED);
        if options.contains(ProfileOption::RetainLongitudinalFullDates) {
            options = options.without(ProfileOption::RetainLongitudinalModifiedDates);
        }
        let profile = Profile::new(options).unwrap();

        let (item, marker, uid) = marked(rule);
        let tree = if nested {
            vec![container("99ACME", "SECTION", vec![item])]
        } else {
            vec![item]
        };
        let mut set = report(tree);
        let mapping = Cleaning { inner: MemoryMapping::new(), cleans };
        Deidentifier::with_mapping(profile, mapping).deidentify(&mut set).unwrap();

        let action = rule.action(options);
        let by_dates = rule
            .options
            .iter()
            .find(|(option, _)| options.contains(*option))
            .is_some_and(|&(option, _)| option == ProfileOption::RetainLongitudinalModifiedDates);
        let kept = action == dcmkit::deid::Action::Keep
            || (action == dcmkit::deid::Action::Clean
                && by_dates
                && rule.value_type == dcmkit::dictionary::sr::ValueType::Time);
        let mut out = Vec::new();
        all_text(&set, uid, &mut out);
        let found = out.windows(marker.len()).any(|w| w == marker.as_bytes());
        proptest::prop_assert_eq!(
            found,
            kept,
            "{} {:?} {:?}: {}",
            rule.code.meaning,
            rule.value_type,
            options,
            action
        );
    }
}
