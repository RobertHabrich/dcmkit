//! Pixel data, which de-identification does not examine (REQ-DEID-0004, ADR 0012): what a data set
//! declares of it.

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::PixelDataDeclaration;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::ByteOrder;
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, EncapsulatedPixelData, Value,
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
