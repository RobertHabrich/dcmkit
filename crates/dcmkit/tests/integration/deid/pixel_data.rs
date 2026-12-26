//! Pixel data, which de-identification does not examine (REQ-DEID-0004, ADR 0012): what a data set
//! declares of it, and what De-identification Method says of a copy that holds some.

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{Deidentifier, Options, PixelDataDeclaration, Profile, ProfileOption};
use dcmkit::dictionary::{EDITION, tags, uids};
use dcmkit::encoding::{ByteOrder, EncodeOptions, TransferSyntax};
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, DicomFile,
    EncapsulatedPixelData, FileMeta, Value,
};
use dcmkit::parser::{
    EditOptions, ReadOptions, WriteOptions, encode_dataset, read_file, read_file_recovering,
    read_file_with, write_file,
};

const RANGE: ByteRange = ByteRange {
    offset: 0,
    length: 8,
};

/// The three elements that hold pixel data.
const PIXEL_DATA: [(Tag, Vr); 3] = [
    (tags::PIXEL_DATA, Vr::Ow),
    (tags::FLOAT_PIXEL_DATA, Vr::Of),
    (tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od),
];

/// A sequence that neither table of the de-identification lists: its items stay.
const KEPT_SEQUENCE: Tag = tags::ANATOMIC_REGION_SEQUENCE;

fn deferred(tag: Tag, vr: Vr) -> DataElement<'static> {
    let value = DeferredValue::new(RANGE, ByteOrder::LittleEndian);
    DataElement::new(tag, vr, Value::Deferred(value))
}

/// Pixel data as each element, and in each form a value can have.
fn pixel_data() -> Vec<DataElement<'static>> {
    let mut elements = Vec::new();
    for (tag, vr) in PIXEL_DATA {
        elements.push(DataElement::bytes(tag, vr, vec![1; 8]));
        elements.push(DataElement::bytes(tag, vr, Vec::new()));
        elements.push(deferred(tag, vr));
    }
    elements.push(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(Vec::new(), vec![vec![0xA1; 8]]),
    ));
    elements.push(DataElement::new(
        tags::PIXEL_DATA,
        Vr::Ob,
        Value::DeferredEncapsulated(DeferredPixelData::new(RANGE, vec![RANGE])),
    ));
    elements
}

/// An instance without pixel data.
fn instance() -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1")
        .unwrap();
    set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    set
}

/// [`instance`] with `inner` in an item of an item.
fn nested(inner: Dataset<'static>) -> Dataset<'static> {
    let mut middle = Dataset::new();
    middle.insert(DataElement::sequence(
        KEPT_SEQUENCE,
        vec![Dataset::new(), inner],
    ));
    let mut set = instance();
    set.insert(DataElement::sequence(KEPT_SEQUENCE, vec![middle]));
    set
}

/// Every data set that holds pixel data, or may: each element and form, at the top level and
/// nested; and read in part, at the top level or in an item alone.
fn with_pixel_data() -> Vec<Dataset<'static>> {
    let mut sets = Vec::new();
    for element in pixel_data() {
        let mut top = instance();
        top.insert(element.clone());
        sets.push(top);
        let mut item = Dataset::new();
        item.insert(element);
        sets.push(nested(item));
    }
    let mut cut = instance();
    cut.set_unread_from(Some(tags::PIXEL_DATA));
    sets.push(cut);
    let mut item = Dataset::new();
    item.set_unread_from(Some(tags::PATIENT_ID));
    sets.push(nested(item));
    sets
}

// Covers: REQ-DEID-0004
#[test]
fn pixel_data_is_present_at_any_depth_and_in_any_form() {
    for set in with_pixel_data() {
        assert!(PixelDataDeclaration::of(&set).present, "{set:?}");
    }
    for set in [Dataset::new(), instance(), nested(instance())] {
        assert!(!PixelDataDeclaration::of(&set).present, "{set:?}");
    }
    // An icon is pixel data too.
    let mut icon = Dataset::new();
    icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 8]));
    let mut set = instance();
    set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    assert!(PixelDataDeclaration::of(&set).present);
}

// Covers: REQ-DEID-0004
#[test]
fn each_declaration_is_yes_no_or_nothing() {
    let burned = tags::BURNED_IN_ANNOTATION;
    let features = tags::RECOGNIZABLE_VISUAL_FEATURES;
    let bytes = |vr: Vr, value: &'static [u8]| move |tag| DataElement::bytes(tag, vr, value);
    let check = |element: &dyn Fn(Tag) -> DataElement<'static>, expected: Option<bool>| {
        for tag in [burned, features] {
            let mut set = instance();
            set.insert(element(tag));
            let declared = PixelDataDeclaration::of(&set);
            let answers = [
                declared.burned_in_annotation,
                declared.recognizable_visual_features,
            ];
            // The other says nothing, whatever this one says.
            let of_tag = if tag == burned {
                [expected, None]
            } else {
                [None, expected]
            };
            assert_eq!(answers, of_tag, "{:?}", element(tag));
            assert!(!declared.present, "a declaration is no pixel data");
        }
    };
    check(&bytes(Vr::Cs, b"YES "), Some(true));
    check(&bytes(Vr::Cs, b"NO"), Some(false));
    check(&bytes(Vr::Cs, b" NO "), Some(false));
    check(&bytes(Vr::Lo, b"NO"), Some(false));
    for value in [
        &b""[..],
        b"  ",
        b"NO\\NO ",
        b"YES\\NO",
        b"NO\\ ",
        b"no",
        b"Y ",
        b"UNKNOWN ",
        b"N\xD6",
    ] {
        check(&bytes(Vr::Cs, value), None);
    }
    // Not text, and left unread.
    check(&bytes(Vr::Un, b"NO"), None);
    check(&bytes(Vr::Us, b"NO"), None);
    check(
        &|tag| DataElement::sequence(tag, vec![Dataset::new()]),
        None,
    );
    check(&|tag| deferred(tag, Vr::Cs), None);
}

// Covers: REQ-DEID-0004
#[test]
fn declarations_are_those_of_the_top_level() {
    let mut item = Dataset::new();
    item.set_str(tags::BURNED_IN_ANNOTATION, "NO").unwrap();
    item.set_str(tags::RECOGNIZABLE_VISUAL_FEATURES, "NO")
        .unwrap();
    let mut set = nested(item);
    let nothing = PixelDataDeclaration::of(&set);
    assert_eq!(nothing.burned_in_annotation, None);
    assert_eq!(nothing.recognizable_visual_features, None);

    set.set_str(tags::BURNED_IN_ANNOTATION, "YES").unwrap();
    set.set_str(tags::RECOGNIZABLE_VISUAL_FEATURES, "NO")
        .unwrap();
    let both = PixelDataDeclaration::of(&set);
    assert_eq!(both.burned_in_annotation, Some(true));
    assert_eq!(both.recognizable_visual_features, Some(false));
}

/// The value of De-identification Method for a copy that holds pixel data.
const NOT_EXAMINED: &str = "dcmkit: pixel data not examined";
const BASIC: &str = "Basic Application Confidentiality Profile";

fn additional() -> String {
    format!("dcmkit additional attributes, DICOM {EDITION}")
}

fn method(set: &Dataset<'_>) -> Vec<String> {
    let element = set.get(tags::DEIDENTIFICATION_METHOD).expect("recorded");
    let values = element.strings().unwrap();
    values.iter().map(ToString::to_string).collect()
}

/// The De-identification Method of `set` de-identified by `profile` in memory.
fn method_by(profile: Profile, mut set: Dataset<'_>) -> Vec<String> {
    Deidentifier::new(profile).deidentify(&mut set).unwrap();
    let codes = set
        .get(tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("recorded");
    let options = profile.options().iter().count();
    assert_eq!(codes.len(), 1 + options, "no code for the pixel data");
    let yes = set.get(tags::PATIENT_IDENTITY_REMOVED).unwrap();
    assert_eq!(yes.strings().unwrap(), ["YES"]);
    method(&set)
}

// Covers: REQ-DEID-0004
#[test]
fn a_copy_with_pixel_data_says_that_it_was_not_examined() {
    for set in with_pixel_data() {
        assert_eq!(
            method_by(Profile::BASIC, set.clone()),
            [BASIC, &additional(), NOT_EXAMINED],
            "{set:?}"
        );
        assert_eq!(
            method_by(Profile::BASIC.table_only(), set.clone()),
            [BASIC, NOT_EXAMINED],
            "{set:?}"
        );
    }
    let option = Options::NONE.with(ProfileOption::RetainUids);
    let mut set = instance();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 8]));
    assert_eq!(
        method_by(Profile::new(option).unwrap(), set),
        [BASIC, "Retain UIDs Option", &additional(), NOT_EXAMINED]
    );
}

// Covers: REQ-DEID-0004
#[test]
fn a_copy_without_pixel_data_does_not() {
    let mut report = instance();
    report
        .set_uid(tags::SOP_CLASS_UID, uids::BASIC_TEXT_SR_STORAGE)
        .unwrap();
    let mut item = Dataset::new();
    item.set_str(tags::VALUE_TYPE, "TEXT").unwrap();
    item.set_str(tags::TEXT_VALUE, "no finding").unwrap();
    report
        .set_sequence(tags::CONTENT_SEQUENCE, vec![item])
        .unwrap();
    // It declares something of pixel data, and has none.
    let mut declaring = instance();
    declaring
        .set_str(tags::BURNED_IN_ANNOTATION, "YES")
        .unwrap();
    for set in [instance(), nested(instance()), report, declaring] {
        assert_eq!(
            method_by(Profile::BASIC, set.clone()),
            [BASIC, &additional()]
        );
        assert_eq!(method_by(Profile::BASIC.table_only(), set), [BASIC]);
    }
}

// Covers: REQ-DEID-0004
#[test]
fn an_icon_removed_is_no_pixel_data_of_the_copy() {
    let mut icon = Dataset::new();
    icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 8]));
    let mut set = instance();
    set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    assert!(PixelDataDeclaration::of(&set).present);
    assert_eq!(
        method_by(Profile::BASIC, set.clone()),
        [BASIC, &additional()]
    );
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 8]));
    assert_eq!(
        method_by(Profile::BASIC, set),
        [BASIC, &additional(), NOT_EXAMINED],
        "the image itself stays"
    );
}

/// The limits the documentation states: image data outside the three elements is kept where it says
/// so, and neither reported nor recorded.
// Covers: REQ-DEID-0004
#[test]
fn image_data_in_other_elements_is_not_reported() {
    let kept = |profile: Profile, elements: Vec<DataElement<'static>>, tag: Tag| {
        let mut set = instance();
        for element in elements {
            set.insert(element);
        }
        assert!(!PixelDataDeclaration::of(&set).present, "{tag}");
        let value = set.get(tag).unwrap().value.clone();
        Deidentifier::new(profile).deidentify(&mut set).unwrap();
        assert!(!method(&set).contains(&NOT_EXAMINED.to_owned()), "{tag}");
        set.get(tag).is_some_and(|element| element.value == value)
    };
    let with = |option| Profile::new(Options::NONE.with(option)).unwrap();

    for (creator, group, element, vr) in [
        ("Philips Imaging DD 001", 0x2001, 0x107D, Vr::Ow),
        ("SIEMENS Ultrasound SC2000", 0x7FD1, 0x1001, Vr::Ob),
    ] {
        let tag = Tag::new(group, element);
        let block = Tag::new(group, 0x0010);
        let private = vec![
            DataElement::bytes(block, Vr::Lo, creator.as_bytes().to_vec()),
            DataElement::bytes(tag, vr, vec![1; 8]),
        ];
        let safe = with(ProfileOption::RetainSafePrivate);
        assert!(kept(safe, private.clone(), tag), "{creator}");
        assert!(!kept(Profile::BASIC, private, tag), "{creator}");
    }

    let variable = tags::VARIABLE_PIXEL_DATA;
    let element = DataElement::bytes(variable, Vr::Ow, vec![1; 8]);
    let profiles = Options::ALL.iter().map(with);
    for profile in profiles.chain([Profile::BASIC]) {
        for profile in [profile, profile.table_only()] {
            assert!(kept(profile, vec![element.clone()], variable));
        }
    }

    // An icon as UN bytes: removed as a sequence; under a tag the dictionary does not know, kept
    // by Table E.1-1 alone.
    let icon = tags::ICON_IMAGE_SEQUENCE;
    let unknown = Tag::new(0x0062, 0xFFF0);
    let un = |tag| vec![DataElement::bytes(tag, Vr::Un, vec![1; 8])];
    assert!(!kept(Profile::BASIC, un(icon), icon));
    assert!(!kept(Profile::BASIC, un(unknown), unknown));
    assert!(kept(Profile::BASIC.table_only(), un(unknown), unknown));
}

// Covers: REQ-DEID-0004
#[test]
fn what_the_file_declares_does_not_matter_and_stays() {
    for (declared, answer) in [("YES", true), ("NO", false)] {
        let mut set = instance();
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 8]));
        set.set_str(tags::BURNED_IN_ANNOTATION, declared).unwrap();
        set.set_str(tags::RECOGNIZABLE_VISUAL_FEATURES, declared)
            .unwrap();
        let before = PixelDataDeclaration::of(&set);
        assert_eq!(before.burned_in_annotation, Some(answer));
        Deidentifier::new(Profile::BASIC)
            .deidentify(&mut set)
            .unwrap();
        assert_eq!(method(&set), [BASIC, &additional(), NOT_EXAMINED]);
        assert_eq!(PixelDataDeclaration::of(&set), before);
    }
}

// Covers: REQ-DEID-0004
#[test]
fn an_earlier_method_stays_in_front() {
    let additional = additional();
    let mut set = instance();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 8]));
    set.set_str(tags::DEIDENTIFICATION_METHOD, "earlier tool")
        .unwrap();
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    deidentifier.deidentify(&mut set).unwrap();
    let first = ["earlier tool", BASIC, &additional, NOT_EXAMINED];
    assert_eq!(method(&set), first);
    // Each de-identification records its own.
    deidentifier.deidentify(&mut set).unwrap();
    let again = [&first[..], &[BASIC, &additional, NOT_EXAMINED]].concat();
    assert_eq!(method(&set), again);
    // What an earlier one said of pixel data stays, too, where there is none any more.
    set.remove(tags::PIXEL_DATA);
    deidentifier.deidentify(&mut set).unwrap();
    assert_eq!(method(&set), [&again[..], &[BASIC, &additional]].concat());
}

/// `set` as a file in `ts`.
fn file(set: Dataset<'static>, ts: TransferSyntax) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set);
    write_file(&file, ts, WriteOptions::new()).unwrap().bytes
}

// Covers: REQ-DEID-0004
#[test]
fn a_file_and_its_bytes_say_the_same() {
    let explicit = TransferSyntax::ExplicitVrLittleEndian;
    let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered");
    let mut native = instance();
    native.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 8]));
    let mut float = Dataset::new();
    float.insert(DataElement::bytes(
        tags::FLOAT_PIXEL_DATA,
        Vr::Of,
        vec![0; 8],
    ));
    let mut encapsulated = instance();
    encapsulated.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(Vec::new(), vec![vec![0xA1; 8]]),
    ));
    let read = ReadOptions::new();
    let edit = EditOptions::new();
    for (set, ts, holds) in [
        (native.clone(), explicit, true),
        (
            native.clone(),
            TransferSyntax::DeflatedExplicitVrLittleEndian,
            true,
        ),
        (nested(float), explicit, true),
        (encapsulated, jpeg, true),
        (instance(), explicit, false),
    ] {
        let additional = additional();
        let mut expected = vec![BASIC, &additional];
        if holds {
            expected.push(NOT_EXAMINED);
        }
        let bytes = file(set, ts);
        let mut in_memory = read_file(&bytes).unwrap();
        Deidentifier::new(Profile::BASIC)
            .deidentify_file(&mut in_memory)
            .unwrap();
        assert_eq!(method(&in_memory.dataset), expected);
        let out = Deidentifier::new(Profile::BASIC)
            .deidentify_bytes(&bytes, &read, &edit)
            .unwrap();
        assert_eq!(method(&read_file(&out).unwrap().dataset), expected);
    }

    // A bare data set.
    let mut bytes = Vec::new();
    let implicit = TransferSyntax::ImplicitVrLittleEndian;
    encode_dataset(&native, implicit, EncodeOptions::new(), &mut bytes).unwrap();
    let raw = read.with_allow_raw(true);
    let out = Deidentifier::new(Profile::BASIC)
        .deidentify_bytes(&bytes, &raw, &edit)
        .unwrap();
    let out = read_file_with(&out, raw).unwrap();
    assert_eq!(
        method(&out.dataset),
        [BASIC, &additional(), NOT_EXAMINED],
        "bare"
    );
}

// Covers: REQ-DEID-0004
#[test]
fn a_file_read_in_part_says_so() {
    let mut set = instance();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1; 64]));
    let bytes = file(set, TransferSyntax::ExplicitVrLittleEndian);
    // Up to its Pixel Data, and cut short in it.
    let header = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
    let cut = &bytes[..bytes.len() - 10];
    for mut file in [
        read_file_with(&bytes, header).unwrap(),
        read_file_recovering(cut, ReadOptions::new()).unwrap().file,
    ] {
        assert!(file.dataset.get(tags::PIXEL_DATA).is_none());
        assert!(PixelDataDeclaration::of(&file.dataset).present);
        Deidentifier::new(Profile::BASIC)
            .deidentify_file(&mut file)
            .unwrap();
        assert_eq!(method(&file.dataset), [BASIC, &additional(), NOT_EXAMINED]);
    }
}
