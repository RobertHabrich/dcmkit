//! The VR of an element the dictionary gives as `US or SS` where the encoding holds none
//! (REQ-PARSE-0019): which attributes select it, wherever they are, in the data set reader and in
//! `transcode` alike; and that nothing else of the data set changes.

use std::io::Cursor;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::encoding::{EncodeOptions, SequenceLength, TransferSyntax};
use dcmkit::object::json::Json;
use dcmkit::object::listing::Listing;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Value, ValueError};
use dcmkit::parser::{
    Edit, EditError, ReadOptions, TagPath, Token, TokenReader, WriteOptions, edit_file,
    encode_dataset, read_file, read_file_from, read_file_recovering, read_file_with, transcode,
    transcode_dataset, write_file,
};
use dcmkit::validate::{Rule, ValidateOptions, validate_with};
use proptest::prelude::*;

const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;

const PASS: WriteOptions = WriteOptions::pass_through();

/// A private tag, whose undefined-length sequence is a UN with items in Implicit VR.
const PRIVATE_SEQUENCE: Tag = Tag::new(0x0009, 0x1002);

/// -1 as a value of SS, 65535 as one of US.
const MINUS_ONE: [u8; 2] = [0xFF, 0xFF];

// ---- Fixtures ----

fn bytes(tag: Tag, vr: Vr, value: impl Into<Vec<u8>>) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.into())
}

fn us(tag: Tag, value: u16) -> DataElement<'static> {
    bytes(tag, Vr::Us, value.to_le_bytes())
}

fn ds(tag: Tag, value: &str) -> DataElement<'static> {
    bytes(tag, Vr::Ds, value)
}

fn sq(tag: Tag, item: Dataset<'static>) -> DataElement<'static> {
    DataElement::sequence(tag, vec![item])
}

fn set_of(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

fn representation(value: u16) -> DataElement<'static> {
    us(tags::PIXEL_REPRESENTATION, value)
}

/// An element of a `US or SS` entry, US as a reader that knows no better has it.
fn minus_one(tag: Tag) -> DataElement<'static> {
    bytes(tag, Vr::Us, MINUS_ONE)
}

/// A LUT's item: its descriptor, of 256 entries of 16 bits from -1 or 65535 on.
fn lut() -> Dataset<'static> {
    set_of([bytes(
        tags::LUT_DESCRIPTOR,
        Vr::Us,
        [0x00, 0x01, 0xFF, 0xFF, 0x10, 0x00],
    )])
}

/// `set` with the UIDs a file needs, as a Part-10 file in `syntax`.
fn file_in(syntax: TransferSyntax, set: &Dataset<'static>) -> Vec<u8> {
    let mut set = set.clone();
    set.insert(bytes(tags::SOP_CLASS_UID, Vr::Ui, *b"1.2.3\0"));
    set.insert(bytes(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3.4\0"));
    let file = DicomFile::new(FileMeta::default(), set);
    write_file(&file, syntax, PASS).expect("writes").bytes
}

fn read(file: &[u8]) -> Dataset<'_> {
    read_file(file).expect("reads").dataset
}

/// The VRs of the `US or SS` elements of `set`, in depth-first order.
fn selected(set: &Dataset<'_>) -> Vec<(Tag, Vr)> {
    let mut found = Vec::new();
    for element in set {
        if let Some(items) = element.items() {
            found.extend(items.iter().flat_map(selected));
        } else if dcmkit::dictionary::get(element.tag)
            .is_some_and(|entry| entry.vrs == [Vr::Us, Vr::Ss])
        {
            found.push((element.tag, element.vr));
        }
    }
    found
}

/// The value bytes of `set`, in depth-first order, without the VRs.
fn values(set: &Dataset<'_>) -> Vec<(Tag, Vec<u8>)> {
    set.iter()
        .flat_map(|element| match element.items() {
            Some(items) => items.iter().flat_map(values).collect(),
            None => vec![(
                element.tag,
                element.value_bytes().expect("a plain value").to_vec(),
            )],
        })
        .collect()
}

/// Checks that the `US or SS` elements of `set`, in Implicit VR, have the VRs `expected` once read,
/// and in the explicit VR data set `transcode` makes of what was read and of `set` itself, in which
/// they are US; and that no byte of a value changes.
fn check(set: &Dataset<'static>, expected: &[Vr], why: &str) {
    let vrs = |set: &Dataset<'_>| -> Vec<Vr> { selected(set).iter().map(|(_, vr)| *vr).collect() };
    let file = file_in(IMPLICIT, set);
    let read = read_file(&file).expect("reads");
    assert_eq!(vrs(&read.dataset), expected, "read: {why}");
    assert_eq!(values(&read.dataset), values(&self::read(&file)), "{why}");
    let again = write_file(&read, IMPLICIT, PASS).expect("writes").bytes;
    assert_eq!(again, file, "written back: {why}");

    let explicit = transcode(&read, EXPLICIT, PASS).expect("transcodes").bytes;
    assert_eq!(vrs(&self::read(&explicit)), expected, "transcoded: {why}");
    assert_eq!(
        values(&self::read(&explicit)),
        values(&read.dataset),
        "{why}"
    );

    let mut unrefined = read.clone();
    unrefined.dataset = {
        let mut set = set.clone();
        for tag in [tags::SOP_CLASS_UID, tags::SOP_INSTANCE_UID] {
            set.insert(read.dataset.get(tag).expect("present").clone().into_owned());
        }
        set
    };
    let from_us = transcode(&unrefined, EXPLICIT, PASS)
        .expect("transcodes")
        .bytes;
    assert_eq!(from_us, explicit, "transcoded from US: {why}");
}

// ---- Pixel Representation ----

#[test]
fn a_signed_value_set_under_implicit_vr_reads_back_equal() {
    // Covers: REQ-PARSE-0019, REQ-OBJ-0011
    let mut set = Dataset::new();
    set.set_u16s(tags::PIXEL_REPRESENTATION, &[1])
        .expect("sets");
    set.set_i16s(tags::SMALLEST_IMAGE_PIXEL_VALUE, &[-1])
        .expect("sets");
    for syntax in [IMPLICIT, EXPLICIT, BIG_ENDIAN, DEFLATED] {
        let file = file_in(syntax, &set);
        let read = read(&file);
        let element = read
            .get(tags::SMALLEST_IMAGE_PIXEL_VALUE)
            .expect("read back");
        assert_eq!(element.as_i16s().expect("SS").as_ref(), [-1], "{syntax:?}");
        assert!(
            matches!(element.as_u16s(), Err(ValueError::VrMismatch { .. })),
            "{syntax:?}"
        );
    }
}

#[test]
fn pixel_representation_selects_wherever_it_is_and_whatever_it_holds() {
    // Covers: REQ-PARSE-0019
    // Before the element that selects, (0028,0103), and after it.
    let either_side = [
        tags::ZERO_VELOCITY_PIXEL_VALUE,
        tags::PIXEL_PADDING_VALUE,
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
    ];
    let with = |value: Option<&[u8]>| {
        let mut set = set_of(either_side.map(minus_one));
        if let Some(value) = value {
            set.insert(bytes(tags::PIXEL_REPRESENTATION, Vr::Us, value));
        }
        set
    };
    for (value, expected) in [
        (Some(&[1, 0][..]), Vr::Ss),
        (Some(&[0, 0]), Vr::Us),
        (Some(&[2, 0]), Vr::Us),
        (Some(&[0, 1]), Vr::Us),
        (Some(&[]), Vr::Us),
        (None, Vr::Us),
        // Two values where there is to be one: the first.
        (Some(&[1, 0, 0, 0]), Vr::Ss),
        // Too long to be one at all.
        (Some(&[1, 0].repeat(33)), Vr::Us),
    ] {
        check(&with(value), &[expected; 3], &format!("{value:?}"));
    }
}

#[test]
fn an_item_goes_by_the_nearest_pixel_representation() {
    // Covers: REQ-PARSE-0019
    let smallest = tags::SMALLEST_IMAGE_PIXEL_VALUE;
    // The sequence, (0008,1140), comes before (0028,0103) of the data set.
    let nested = |outer: Option<u16>, middle: Option<u16>, inner: Option<u16>| {
        let with = |elements: Vec<DataElement<'static>>, value: Option<u16>| {
            set_of(elements.into_iter().chain(value.map(representation)))
        };
        let innermost = with(vec![minus_one(smallest)], inner);
        let item = with(
            vec![
                sq(tags::REFERENCED_IMAGE_SEQUENCE, innermost),
                minus_one(smallest),
            ],
            middle,
        );
        with(
            vec![
                sq(tags::REFERENCED_IMAGE_SEQUENCE, item),
                minus_one(smallest),
            ],
            outer,
        )
    };
    let (signed, unsigned) = (Vr::Ss, Vr::Us);
    // From the innermost out.
    for (outer, middle, inner, expected) in [
        (Some(1), None, None, [signed, signed, signed]),
        (Some(1), Some(0), None, [unsigned, unsigned, signed]),
        (Some(0), Some(1), None, [signed, signed, unsigned]),
        (Some(1), None, Some(0), [unsigned, signed, signed]),
        (None, None, Some(1), [signed, unsigned, unsigned]),
        (Some(0), Some(0), Some(1), [signed, unsigned, unsigned]),
        // One that says nothing valid is still the nearest.
        (Some(1), Some(7), None, [unsigned, unsigned, signed]),
    ] {
        check(
            &nested(outer, middle, inner),
            &expected,
            &format!("{outer:?}, {middle:?}, {inner:?}"),
        );
    }

    // What one item says is nothing to the next.
    let items = [Some(1), None, Some(0), None].map(|value| {
        set_of(
            [minus_one(smallest)]
                .into_iter()
                .chain(value.map(representation)),
        )
    });
    let set = set_of([DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        items.to_vec(),
    )]);
    check(&set, &[signed, unsigned, unsigned, unsigned], "siblings");
}

#[test]
fn every_us_or_ss_entry_is_selected_and_no_other() {
    // Covers: REQ-PARSE-0019
    let mut entries = 0;
    for entry in dcmkit::dictionary::entries() {
        if entry.vrs == [Vr::Us, Vr::Ss] {
            entries += 1;
            check(
                &set_of([minus_one(entry.tag), representation(1)]),
                &[Vr::Ss],
                entry.keyword,
            );
        }
    }
    assert!(entries > 20, "{entries}");

    // `US or SS or OW`, `US or OW` and US alone stay what the dictionary lists first.
    let others = [
        tags::GRAY_LOOKUP_TABLE_DATA,
        tags::LUT_DATA,
        tags::BITS_ALLOCATED,
    ];
    let set = set_of(others.map(minus_one).into_iter().chain([representation(1)]));
    let file = file_in(IMPLICIT, &set);
    for tag in others {
        assert_eq!(read(&file).get(tag).expect("present").vr, Vr::Us, "{tag}");
    }
}

// ---- The rules of PS3.3 for single attributes ----

#[test]
fn a_presentation_lut_descriptor_is_always_us() {
    // Covers: REQ-PARSE-0019
    for value in [0, 1] {
        let set = set_of([
            sq(tags::PRESENTATION_LUT_SEQUENCE, lut()),
            representation(value),
        ]);
        check(&set, &[Vr::Us], &format!("{value}"));
    }
}

#[test]
fn a_modality_lut_descriptor_goes_by_pixel_representation_alone() {
    // Covers: REQ-PARSE-0019
    for (value, expected) in [(0, Vr::Us), (1, Vr::Ss)] {
        let set = set_of([
            sq(tags::MODALITY_LUT_SEQUENCE, lut()),
            representation(value),
            us(tags::BITS_STORED, 12),
            ds(tags::RESCALE_INTERCEPT, "-1024 "),
            ds(tags::RESCALE_SLOPE, "1 "),
        ]);
        check(&set, &[expected], &format!("{value}"));
    }
}

#[test]
fn real_world_values_are_signed_for_floating_point_pixel_data() {
    // Covers: REQ-PARSE-0019
    let mapped = || {
        set_of([
            minus_one(tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED),
            minus_one(tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED),
            // By Pixel Representation all the same.
            minus_one(tags::PIXEL_PADDING_VALUE),
        ])
    };
    let float = |tag, vr| Some(bytes(tag, vr, vec![0; 8]));
    for (pixels, value, expected) in [
        (None, None, Vr::Us),
        (None, Some(0), Vr::Us),
        (None, Some(1), Vr::Ss),
        (float(tags::FLOAT_PIXEL_DATA, Vr::Of), None, Vr::Ss),
        (float(tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od), None, Vr::Ss),
        (
            float(tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od),
            Some(0),
            Vr::Ss,
        ),
        (float(tags::PIXEL_DATA, Vr::Ow), None, Vr::Us),
    ] {
        let why = format!("{pixels:?}, {value:?}");
        let set = set_of(
            [sq(
                tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
                set_of([sq(tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE, mapped())]),
            )]
            .into_iter()
            .chain(pixels)
            .chain(value.map(representation)),
        );
        let padding = if value == Some(1) { Vr::Ss } else { Vr::Us };
        check(&set, &[padding, expected, expected], &why);
    }
}

/// What comes before a VOI LUT, and the VR it gives the LUT's descriptor: the values of Pixel
/// Representation, Bits Stored, Rescale Slope, Rescale Intercept and Rescale Type, and the number
/// of items of the Modality LUT Sequence.
type VoiInput = (
    &'static str,
    Option<u16>,
    Option<u16>,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
    Option<usize>,
    Vr,
);

#[rustfmt::skip]
const VOI_INPUTS: [VoiInput; 31] = [
    // Nothing before it: the stored values.
    ("unsigned", Some(0), None, None, None, None, None, Vr::Us),
    ("signed", Some(1), None, None, None, None, None, Vr::Ss),
    ("nothing", None, None, None, None, None, None, Vr::Us),
    // A type of a rescaling that is not there.
    ("HU alone", Some(0), None, None, None, Some("HU"), None, Vr::Us),
    // A CT image with unsigned stored values, by type and by range.
    ("HU", Some(0), None, Some("1 "), Some("0 "), Some("HU"), None, Vr::Ss),
    ("HU, padded", Some(0), None, Some("1 "), Some("0 "), Some(" HU \0"), None, Vr::Ss),
    ("to -1024", Some(0), Some(12), Some("1 "), Some("-1024 "), None, None, Vr::Ss),
    ("to -1024, US", Some(0), Some(12), Some("1 "), Some("-1024 "), Some("US"), None, Vr::Ss),
    // No Pixel Representation is as one that is not 1.
    ("to -1024, only", None, Some(12), Some("1 "), Some("-1024 "), None, None, Vr::Ss),
    // Signed stored values, which rescaling can make positive: from -2048 with 12 bits.
    ("signed from 0", Some(1), Some(12), Some("1 "), Some("2048"), None, None, Vr::Us),
    ("signed from -1", Some(1), Some(12), Some("1 "), Some("2047"), None, None, Vr::Ss),
    ("signed, 16 bits", Some(1), Some(16), Some("1 "), Some("2048"), None, None, Vr::Ss),
    // A negative slope: the highest stored value gives the lowest.
    ("inverted to 0", Some(0), Some(8), Some("-1"), Some("255 "), None, None, Vr::Us),
    ("inverted to -1", Some(0), Some(8), Some("-1"), Some("254 "), None, None, Vr::Ss),
    // 0, but -4e-16 in binary floating point.
    ("rounded to 0", Some(0), Some(8), Some("-0.01 "), Some("2.55"), None, None, Vr::Us),
    // Products too large for a binary floating-point number.
    ("huge, unsigned", Some(0), Some(16), Some("-1e305"), Some("0 "), None, None, Vr::Ss),
    ("huge, signed", Some(1), Some(16), Some("1e305 "), Some("0 "), None, None, Vr::Ss),
    ("huge, 64 bits", Some(0), Some(64), Some("-1e300"), Some("0 "), None, None, Vr::Ss),
    ("huge, above 0", Some(0), Some(16), Some("1e305 "), Some("0 "), None, None, Vr::Us),
    // Without Bits Stored, 0 is a stored value there can be.
    ("no bits, to -1024", Some(0), None, Some("1 "), Some("-1024 "), None, None, Vr::Ss),
    ("no attributes, to -1", None, None, Some("1 "), Some("-1"), None, None, Vr::Ss),
    ("0 Bits Stored, to -1", Some(0), Some(0), Some("1 "), Some("-1"), None, None, Vr::Ss),
    // A range that cannot be told: by Pixel Representation.
    ("no Bits Stored", Some(1), None, Some("1 "), Some("9999"), None, None, Vr::Ss),
    ("no Bits Stored, unsigned", Some(0), None, Some("-1"), Some("0 "), None, None, Vr::Us),
    ("no slope", Some(0), Some(12), None, Some("-1024 "), None, None, Vr::Us),
    ("empty slope", Some(0), Some(12), Some(""), Some("-1024 "), None, None, Vr::Us),
    ("no number", Some(1), Some(12), Some("1 "), Some("much"), None, None, Vr::Ss),
    // After a Modality LUT; one without items is none.
    ("Modality LUT", Some(1), None, None, None, None, Some(1), Vr::Us),
    ("Modality LUT, HU", Some(1), None, Some("1 "), Some("-1"), Some("HU"), Some(1), Vr::Us),
    ("no Modality LUT", Some(1), None, None, None, None, Some(0), Vr::Ss),
    ("no Modality LUT, to -1", Some(0), Some(12), Some("1 "), Some("-1"), None, Some(0), Vr::Ss),
];

/// The attributes of `input`.
fn voi_input(input: &VoiInput) -> Vec<DataElement<'static>> {
    let (_, representation, bits, slope, intercept, kind, modality, _) = *input;
    let items = modality.map(|count| vec![Dataset::new(); count]);
    [
        representation.map(self::representation),
        bits.map(|value| us(tags::BITS_STORED, value)),
        slope.map(|value| ds(tags::RESCALE_SLOPE, value)),
        intercept.map(|value| ds(tags::RESCALE_INTERCEPT, value)),
        kind.map(|value| bytes(tags::RESCALE_TYPE, Vr::Lo, value)),
        items.map(|items| DataElement::sequence(tags::MODALITY_LUT_SEQUENCE, items)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[test]
fn a_voi_lut_descriptor_goes_by_the_input_of_the_voi_lut() {
    // Covers: REQ-PARSE-0019
    for input in &VOI_INPUTS {
        let (why, elements, expected) = (input.0, voi_input(input), input.7);
        // In the data set, and deeper, in a presentation state's Softcopy VOI LUT Sequence.
        let mut set = set_of(elements.clone());
        set.insert(sq(tags::VOILUT_SEQUENCE, lut()));
        check(&set, &[expected], why);
        let mut set = set_of(elements);
        set.insert(sq(
            tags::SOFTCOPY_VOILUT_SEQUENCE,
            set_of([sq(tags::VOILUT_SEQUENCE, lut())]),
        ));
        check(&set, &[expected], &format!("{why}, within an item"));
    }
}

#[test]
fn a_voi_lut_goes_by_the_nearest_rescaling_or_modality_lut() {
    // Covers: REQ-PARSE-0019
    let rescaled = |slope, intercept| {
        [
            ds(tags::RESCALE_SLOPE, slope),
            ds(tags::RESCALE_INTERCEPT, intercept),
        ]
    };
    let modality = || sq(tags::MODALITY_LUT_SEQUENCE, Dataset::new());
    let of = |outer: &[DataElement<'static>], inner: &[DataElement<'static>]| {
        let mut item = set_of(inner.to_vec());
        item.insert(sq(tags::VOILUT_SEQUENCE, lut()));
        let mut set = set_of(outer.to_vec());
        set.insert(representation(0));
        set.insert(us(tags::BITS_STORED, 12));
        set.insert(sq(tags::SOFTCOPY_VOILUT_SEQUENCE, item));
        set
    };
    let below = rescaled("1 ", "-1024 ");
    let above = rescaled("1 ", "0 ");
    let none = rescaled("", "");
    for (why, outer, inner, expected) in [
        ("inner above", &below[..], &above[..], Vr::Us),
        ("inner below", &above, &below, Vr::Ss),
        ("inner Modality LUT", &below, &[modality()], Vr::Us),
        ("outer Modality LUT", &[modality()], &below, Vr::Ss),
        ("inner of no value", &below, &none, Vr::Ss),
    ] {
        check(&of(outer, inner), &[expected], why);
    }
}

/// A Rescale Slope of 1 and this Rescale Intercept.
fn rescaled(intercept: &str) -> Dataset<'static> {
    set_of([
        ds(tags::RESCALE_SLOPE, "1 "),
        ds(tags::RESCALE_INTERCEPT, intercept),
    ])
}

/// A functional group item with this Pixel Value Transformation, and a Frame VOI LUT Sequence if
/// `voi`.
fn group(transformation: Option<Dataset<'static>>, voi: bool) -> Dataset<'static> {
    let voi = voi.then(|| {
        let frame_voi = set_of([sq(tags::VOILUT_SEQUENCE, lut())]);
        sq(tags::FRAME_VOILUT_SEQUENCE, frame_voi)
    });
    let transformation =
        transformation.map(|item| sq(tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE, item));
    set_of(transformation.into_iter().chain(voi))
}

/// A multi-frame image of 12 bits stored, with these functional group items.
fn enhanced(
    representation: u16,
    shared: Dataset<'static>,
    frames: Vec<Dataset<'static>>,
) -> Dataset<'static> {
    set_of([
        us(tags::BITS_STORED, 12),
        self::representation(representation),
        sq(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, shared),
        DataElement::sequence(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames),
    ])
}

#[test]
fn a_voi_lut_of_a_frame_goes_by_the_pixel_value_transformation_of_the_frame() {
    // Covers: REQ-PARSE-0019
    let (below, above) = (|| Some(rescaled("-1024 ")), || Some(rescaled("0 ")));
    let from_0 = || Some(rescaled("2048"));
    let (signed, unsigned) = (Vr::Ss, Vr::Us);
    for (why, pixels, shared, frames, expected) in [
        ("unsigned CT", 0, None, [below(), below()], [signed; 2]),
        (
            "each its own",
            0,
            None,
            [below(), above()],
            [signed, unsigned],
        ),
        (
            "signed, from 0",
            1,
            None,
            [from_0(), None],
            [unsigned, signed],
        ),
        ("shared", 0, below(), [None, None], [signed; 2]),
        ("shared, from 0", 1, from_0(), [None, None], [unsigned; 2]),
        (
            "frame before shared",
            0,
            below(),
            [above(), None],
            [unsigned, signed],
        ),
        (
            "frame before shared",
            0,
            above(),
            [below(), None],
            [signed, unsigned],
        ),
        ("none", 0, None, [None, None], [unsigned; 2]),
        ("none, signed", 1, None, [None, None], [signed; 2]),
    ] {
        let frames = frames.map(|frame| group(frame, true)).to_vec();
        check(
            &enhanced(pixels, group(shared, false), frames),
            &expected,
            why,
        );
    }

    // What encloses the groups counts only where neither item has a transformation.
    for (frame, expected) in [(None, signed), (above(), unsigned)] {
        let mut set = enhanced(0, Dataset::new(), vec![group(frame, true)]);
        for element in &rescaled("-1024 ") {
            set.insert(element.clone());
        }
        check(&set, &[expected], "rescaling around the groups");
    }

    // By its type, which needs no range.
    let mut hounsfield = rescaled("0 ");
    hounsfield.insert(bytes(tags::RESCALE_TYPE, Vr::Lo, *b"HU"));
    let set = enhanced(0, Dataset::new(), vec![group(Some(hounsfield), true)]);
    check(&set, &[signed], "HU");
}

#[test]
fn a_voi_lut_all_frames_share_is_signed_if_the_input_of_any_frame_is() {
    // Covers: REQ-PARSE-0019
    let (below, above) = (|| Some(rescaled("-1024 ")), || Some(rescaled("0 ")));
    let from_0 = || Some(rescaled("2048"));
    for (why, pixels, shared, frames, expected) in [
        ("its own item's", 0, below(), vec![above()], Vr::Ss),
        ("its own item's", 0, above(), vec![below()], Vr::Us),
        ("no frame", 0, None, vec![above(), above()], Vr::Us),
        (
            "the last frame",
            0,
            None,
            vec![above(), above(), below()],
            Vr::Ss,
        ),
        ("the first frame", 0, None, vec![below(), above()], Vr::Ss),
        (
            "signed, none below 0",
            1,
            None,
            vec![from_0(), from_0()],
            Vr::Us,
        ),
        // A frame without a transformation has its stored values.
        (
            "signed, one as stored",
            1,
            None,
            vec![from_0(), None],
            Vr::Ss,
        ),
        (
            "unsigned, one as stored",
            0,
            None,
            vec![above(), None],
            Vr::Us,
        ),
        ("no transformation", 1, None, vec![None], Vr::Ss),
    ] {
        let frames = frames.into_iter().map(|frame| group(frame, false));
        let set = enhanced(pixels, group(shared, true), frames.collect());
        check(&set, &[expected], why);
    }
}

#[test]
fn a_pixel_value_transformation_is_nothing_to_what_is_not_in_its_groups() {
    // Covers: REQ-PARSE-0019
    let mut set = enhanced(
        0,
        group(Some(rescaled("-1024 ")), false),
        vec![group(Some(rescaled("-1024 ")), false)],
    );
    // The VOI LUT of the image itself, and of an item of another sequence.
    set.insert(sq(tags::VOILUT_SEQUENCE, lut()));
    set.insert(sq(tags::ICON_IMAGE_SEQUENCE, group(None, true)));
    check(&set, &[Vr::Us; 2], "outside the groups");
}

#[test]
fn a_voi_lut_goes_by_the_variable_modality_luts_beside_it() {
    // Covers: REQ-PARSE-0019
    let modality = || set_of([sq(tags::MODALITY_LUT_SEQUENCE, Dataset::new())]);
    let slope_only = || set_of([ds(tags::RESCALE_SLOPE, "1 ")]);
    let set = |own: Vec<DataElement<'static>>, items: Vec<Dataset<'static>>| {
        let mut set = set_of(own);
        set.insert(DataElement::sequence(
            tags::VARIABLE_MODALITY_LUT_SEQUENCE,
            items,
        ));
        let voi = set_of([sq(tags::VOILUT_SEQUENCE, lut())]);
        set.insert(sq(tags::SOFTCOPY_VOILUT_SEQUENCE, voi));
        set
    };
    let signed = || vec![representation(1)];
    let bits = || vec![representation(1), us(tags::BITS_STORED, 12)];
    for (why, own, items, expected) in [
        ("below 0", vec![], vec![rescaled("-1024 ")], Vr::Ss),
        (
            "any below 0",
            vec![],
            vec![modality(), rescaled("-1")],
            Vr::Ss,
        ),
        (
            "any below 0",
            vec![],
            vec![rescaled("-1"), modality()],
            Vr::Ss,
        ),
        (
            "Modality LUTs",
            signed(),
            vec![modality(), modality()],
            Vr::Us,
        ),
        (
            "Modality LUT, no range",
            signed(),
            vec![modality(), rescaled("0 ")],
            Vr::Us,
        ),
        ("from 0", bits(), vec![rescaled("2048")], Vr::Us),
        ("from -1", bits(), vec![rescaled("2047")], Vr::Ss),
        // None that tells: by Pixel Representation, or the rescaling of the data set itself.
        ("no range", signed(), vec![rescaled("0 ")], Vr::Ss),
        ("no range", vec![], vec![rescaled("0 ")], Vr::Us),
        ("no intercept", signed(), vec![slope_only()], Vr::Ss),
        ("no items", signed(), vec![], Vr::Ss),
        ("empty item", signed(), vec![Dataset::new()], Vr::Ss),
        (
            "empty item, below 0",
            rescaled("-1").iter().cloned().collect(),
            vec![Dataset::new()],
            Vr::Ss,
        ),
        // One that tells goes before the rescaling of the data set itself.
        (
            "Modality LUT, own below 0",
            rescaled("-1024 ").iter().cloned().collect(),
            vec![modality()],
            Vr::Us,
        ),
    ] {
        check(&set(own, items), &[expected], why);
    }
}

#[test]
fn many_frames_and_many_voi_luts_are_looked_at_once() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0006
    // Were each VOI LUT to look at every frame, this would take minutes.
    let count = if cfg!(miri) { 20 } else { 20_000 };
    let luts = || {
        let items = vec![set_of([sq(tags::VOILUT_SEQUENCE, lut())]); count];
        DataElement::sequence(tags::FRAME_VOILUT_SEQUENCE, items)
    };
    let mut frames = vec![group(Some(rescaled("0 ")), false); count];
    frames.push(group(Some(rescaled("-1024 ")), false));
    let set = enhanced(0, set_of([luts()]), frames);
    check(&set, &vec![Vr::Ss; count], "functional groups");

    let set = set_of([
        DataElement::sequence(
            tags::VARIABLE_MODALITY_LUT_SEQUENCE,
            vec![rescaled("0 "); count],
        ),
        us(tags::BITS_STORED, 12),
        luts(),
    ]);
    check(&set, &vec![Vr::Us; count], "Variable Modality LUTs");
}

// ---- Which frames ----

#[test]
fn a_voi_lut_of_explicit_functional_groups_is_selected_only_within_a_un() {
    // Covers: REQ-PARSE-0019
    let frame = || group(Some(rescaled("-1024 ")), true);
    let groups = || enhanced(0, Dataset::new(), vec![frame()]);
    // The groups as a UN, and a data set of groups within one.
    let un = |tag, item| DataElement::new(tag, Vr::Un, Value::Sequence(vec![item]));
    let set = set_of([
        us(tags::BITS_STORED, 12),
        sq(tags::ICON_IMAGE_SEQUENCE, groups()),
        un(PRIVATE_SEQUENCE, groups()),
        un(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frame()),
    ]);
    let file = file_in(EXPLICIT, &set);
    let vrs: Vec<Vr> = selected(&read(&file)).iter().map(|(_, vr)| *vr).collect();
    assert_eq!(vrs, [Vr::Ss, Vr::Us, Vr::Ss], "private, explicit, groups");
}

#[test]
fn an_explicit_us_stays_and_the_items_of_a_un_beside_it_are_selected() {
    // Covers: REQ-PARSE-0019
    let smallest = tags::SMALLEST_IMAGE_PIXEL_VALUE;
    let item = || {
        set_of([
            minus_one(smallest),
            // Within the UN, a sequence of the dictionary's is in Implicit VR too.
            sq(
                tags::REFERENCED_IMAGE_SEQUENCE,
                set_of([minus_one(smallest)]),
            ),
        ])
    };
    let set = set_of([
        sq(tags::REFERENCED_IMAGE_SEQUENCE, item()),
        DataElement::new(PRIVATE_SEQUENCE, Vr::Un, Value::Sequence(vec![item()])),
        representation(1),
        minus_one(smallest),
    ]);
    for syntax in [EXPLICIT, BIG_ENDIAN, DEFLATED] {
        let file = file_in(syntax, &set);
        let vrs: Vec<Vr> = selected(&read(&file)).iter().map(|(_, vr)| *vr).collect();
        assert_eq!(
            vrs,
            [Vr::Us, Vr::Us, Vr::Ss, Vr::Ss, Vr::Us],
            "{syntax:?}: the explicit items, the UN's, the data set"
        );
        let again = write_file(&read_file(&file).expect("reads"), syntax, PASS).expect("writes");
        assert_eq!(again.bytes, file, "{syntax:?}");
    }
}

#[test]
fn the_token_reader_gives_us() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0005
    let set = set_of([representation(1), minus_one(tags::PIXEL_PADDING_VALUE)]);
    let mut encoded = Vec::new();
    encode_dataset(&set, IMPLICIT, EncodeOptions::new(), &mut encoded).expect("encodes");
    let mut tokens = TokenReader::new(&encoded, IMPLICIT);
    let mut last = None;
    while let Some(Token::Element { header, .. }) = tokens.next_token().expect("reads") {
        last = Some((header.tag, header.vr));
    }
    assert_eq!(last, Some((tags::PIXEL_PADDING_VALUE, Vr::Us)));
}

#[test]
fn the_deepest_item_is_selected() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0006
    let mut set = set_of([minus_one(tags::PIXEL_PADDING_VALUE)]);
    for _ in 0..TokenReader::MAX_DEPTH / 2 {
        set = set_of([sq(tags::REFERENCED_IMAGE_SEQUENCE, set)]);
    }
    set.insert(representation(1));
    let file = file_in(IMPLICIT, &set);
    assert_eq!(
        selected(&read(&file)),
        [(tags::PIXEL_PADDING_VALUE, Vr::Ss)]
    );
}

// ---- Data sets read in part ----

#[test]
fn a_read_that_stops_selects_by_what_it_read() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0013
    let set = set_of([
        minus_one(tags::ZERO_VELOCITY_PIXEL_VALUE),
        representation(1),
        minus_one(tags::PIXEL_PADDING_VALUE),
        bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 16]),
    ]);
    let file = file_in(IMPLICIT, &set);
    let vrs = |stop_before| {
        let options = ReadOptions::new().with_stop_before(stop_before);
        selected(&read_file_with(&file, options).expect("reads").dataset)
    };
    assert_eq!(
        vrs(tags::PIXEL_REPRESENTATION),
        [(tags::ZERO_VELOCITY_PIXEL_VALUE, Vr::Us)]
    );
    assert_eq!(
        vrs(tags::PIXEL_DATA),
        [
            (tags::ZERO_VELOCITY_PIXEL_VALUE, Vr::Ss),
            (tags::PIXEL_PADDING_VALUE, Vr::Ss)
        ]
    );
}

#[test]
fn a_recovering_read_selects_in_what_is_left_of_a_damaged_file() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0012
    let item = set_of([
        minus_one(tags::SMALLEST_IMAGE_PIXEL_VALUE),
        bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 64]),
    ]);
    let set = set_of([
        minus_one(tags::ZERO_VELOCITY_PIXEL_VALUE),
        representation(1),
        // Of undefined length, or it would not fit what is left and not be read at all.
        sq(tags::ICON_IMAGE_SEQUENCE, item).with_sequence_length(Some(SequenceLength::Undefined)),
    ]);
    let mut file = file_in(IMPLICIT, &set);
    // Within the item's Pixel Data.
    file.truncate(file.len() - 32);
    assert!(read_file(&file).is_err());
    let recovered = read_file_recovering(&file, ReadOptions::new()).expect("recovers");
    assert!(recovered.stopped_at.is_some());
    assert_eq!(
        selected(&recovered.file.dataset),
        [
            (tags::ZERO_VELOCITY_PIXEL_VALUE, Vr::Ss),
            (tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Ss)
        ]
    );
}

#[test]
fn a_deferred_read_selects_as_an_eager_one() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0013
    let mapping = set_of([minus_one(tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED)]);
    let common = [
        minus_one(tags::PIXEL_PADDING_VALUE),
        sq(tags::VOILUT_SEQUENCE, lut()),
        sq(tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE, mapping),
    ];
    let float = bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, vec![0; 16]);
    for input in &VOI_INPUTS {
        let (why, elements) = (input.0, voi_input(input));
        for pixels in [None, Some(float.clone())] {
            let set = set_of(elements.iter().chain(&common).cloned().chain(pixels));
            let file = file_in(IMPLICIT, &set);
            let eager = read(&file);
            let mut source = Cursor::new(&file);
            for above in [0, 4] {
                let options = ReadOptions::new().with_defer_values_above(above);
                let deferred = read_file_from(&mut source, options).expect("reads").dataset;
                assert_eq!(selected(&deferred), selected(&eager), "{why}, {above}");
                let loaded = deferred.load_deferred(&mut source).expect("loads");
                assert_eq!(loaded, eager, "{why}, {above}");
            }
        }
    }

    let set = set_of([representation(1), minus_one(tags::PIXEL_PADDING_VALUE)]);
    let mut source = Cursor::new(file_in(IMPLICIT, &set));
    let options = ReadOptions::new().with_defer_values_above(0);
    let read = read_file_from(&mut source, options).expect("reads").dataset;
    let padding = read.get(tags::PIXEL_PADDING_VALUE).expect("present");
    assert!(padding.is_deferred());
    let loaded = padding.load(&mut source).expect("loads");
    assert_eq!(loaded.as_i16s().expect("SS").as_ref(), [-1]);

    // A value too long to select anything is left unread like any other, and selects nothing.
    let long = bytes(tags::PIXEL_REPRESENTATION, Vr::Us, [1, 0].repeat(33));
    let set = set_of([long, minus_one(tags::PIXEL_PADDING_VALUE)]);
    let mut source = Cursor::new(file_in(IMPLICIT, &set));
    let read = read_file_from(&mut source, options).expect("reads").dataset;
    let representation = read.get(tags::PIXEL_REPRESENTATION).expect("present");
    assert!(representation.is_deferred());
    assert_eq!(selected(&read), [(tags::PIXEL_PADDING_VALUE, Vr::Us)]);
}

// ---- What is made of it ----

#[test]
fn the_listing_gives_ss_and_json_the_signed_value() {
    // Covers: REQ-PARSE-0019
    let set = set_of([representation(1), minus_one(tags::PIXEL_PADDING_VALUE)]);
    let file = file_in(IMPLICIT, &set);
    let read = read_file(&file).expect("reads");
    let listing = Listing::file(&read).to_string();
    let line = listing
        .lines()
        .find(|line| line.starts_with("(0028,0120)"))
        .expect("listed");
    assert!(line.starts_with("(0028,0120) SS "), "{line}");
    let json = Json::dataset(&read.dataset).to_json().expect("encodes");
    assert!(
        json.contains(r#""00280120":{"vr":"SS","Value":[-1]}"#),
        "{json}"
    );
}

#[test]
fn a_trip_through_implicit_vr_keeps_what_the_standard_selects() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0010
    // Conformant: SS where the data set selects it, so nothing is lost on the way.
    let ss = |mut element: DataElement<'static>| {
        element.vr = Vr::Ss;
        element
    };
    let padding = ss(minus_one(tags::PIXEL_PADDING_VALUE));
    let descriptor = lut().remove(tags::LUT_DESCRIPTOR).expect("there");
    let signed_lut = set_of([ss(descriptor)]);
    let set = set_of([
        representation(1),
        us(tags::BITS_STORED, 12),
        padding,
        ds(tags::RESCALE_INTERCEPT, "-1024 "),
        ds(tags::RESCALE_SLOPE, "1 "),
        sq(tags::VOILUT_SEQUENCE, signed_lut),
        sq(tags::PRESENTATION_LUT_SEQUENCE, lut()),
    ]);
    for syntax in [EXPLICIT, BIG_ENDIAN] {
        let file = file_in(syntax, &set);
        let there = transcode(&read_file(&file).expect("reads"), IMPLICIT, PASS)
            .expect("transcodes")
            .bytes;
        let back = transcode(&read_file(&there).expect("reads"), syntax, PASS)
            .expect("transcodes")
            .bytes;
        assert_eq!(back, file, "{syntax:?}");
    }
}

#[test]
fn a_file_transcoded_to_explicit_vr_has_the_vrs_the_validator_expects() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0010, REQ-VAL-0004
    let explicit = ValidateOptions::new().with_transfer_syntax(EXPLICIT);
    let not_selected = |set: &Dataset<'_>| {
        validate_with(set, &explicit)
            .findings
            .iter()
            .filter(|finding| finding.rule == Rule::VrNotSelected)
            .count()
    };
    for value in [0, 1] {
        let set = set_of([
            representation(value),
            minus_one(tags::PIXEL_PADDING_VALUE),
            minus_one(tags::PIXEL_PADDING_RANGE_LIMIT),
            sq(tags::MODALITY_LUT_SEQUENCE, lut()),
            sq(tags::PRESENTATION_LUT_SEQUENCE, lut()),
            sq(
                tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE,
                set_of([minus_one(tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED)]),
            ),
        ]);
        let file = file_in(IMPLICIT, &set);
        let file = transcode(&read_file(&file).expect("reads"), EXPLICIT, PASS)
            .expect("transcodes")
            .bytes;
        assert_eq!(not_selected(&read(&file)), 0, "{value}");
        // The check does look: with every one of them US, it finds those that are to be SS.
        let plain = file_in(EXPLICIT, &set);
        assert_eq!(not_selected(&read(&plain)) > 0, value == 1, "{value}");
    }
}

#[test]
fn an_edit_in_implicit_vr_takes_either_vr() {
    // Covers: REQ-PARSE-0019, REQ-PARSE-0014
    let padding = tags::PIXEL_PADDING_VALUE;
    let set = set_of([
        representation(1),
        minus_one(padding),
        us(tags::BITS_STORED, 12),
    ]);
    let file = file_in(IMPLICIT, &set);
    let options = ReadOptions::new();
    let edit = |file: &[u8], element: DataElement<'static>| {
        edit_file(
            file,
            &[Edit::replace(TagPath::element(element.tag), element)],
            &options,
        )
        .map(|written| written.bytes)
    };

    // The value read, put back; and another.
    let as_read = read(&file).get(padding).expect("present").clone();
    assert_eq!(as_read.vr, Vr::Ss);
    assert_eq!(edit(&file, as_read.into_owned()), Ok(file.clone()));
    let minus_two = (-2_i16).to_le_bytes();
    let edited = edit(&file, bytes(padding, Vr::Ss, minus_two)).expect("edits");
    assert_eq!(
        edit(&file, bytes(padding, Vr::Us, minus_two)),
        Ok(edited.clone())
    );
    let element = read(&edited).get(padding).expect("present").clone();
    assert_eq!(element.as_i16s().expect("SS").as_ref(), [-2]);

    // Only of these two VRs, and only where the dictionary gives both.
    assert_eq!(
        edit(&file, bytes(padding, Vr::Sl, vec![0; 4])),
        Err(EditError::VrMismatch {
            path: TagPath::element(padding),
            read: Vr::Us,
            given: Vr::Sl
        })
    );
    assert_eq!(
        edit(&file, bytes(tags::BITS_STORED, Vr::Ss, vec![12, 0])),
        Err(EditError::VrMismatch {
            path: TagPath::element(tags::BITS_STORED),
            read: Vr::Us,
            given: Vr::Ss
        })
    );

    // In the items of a UN too, whatever the file is in.
    let item = set_of([representation(1), minus_one(padding)]);
    let un = DataElement::new(PRIVATE_SEQUENCE, Vr::Un, Value::Sequence(vec![item]));
    let path = TagPath::from_element_path(&[(PRIVATE_SEQUENCE, 0)], padding);
    let within = file_in(EXPLICIT, &set_of([un]));
    let replace = |vr| {
        let element = bytes(padding, vr, minus_two);
        edit_file(&within, &[Edit::replace(path.clone(), element)], &options)
            .map(|written| written.bytes)
    };
    let edited = replace(Vr::Ss).expect("edits");
    assert_eq!(replace(Vr::Us), Ok(edited.clone()));
    assert_eq!(edited.len(), within.len());
    let edited = read(&edited);
    let items = edited.get(PRIVATE_SEQUENCE).and_then(DataElement::items);
    let element = items.expect("items")[0].get(padding).expect("present");
    assert_eq!(element.as_i16s().expect("SS").as_ref(), [-2]);
    assert!(matches!(
        replace(Vr::Ul),
        Err(EditError::VrMismatch {
            read: Vr::Us,
            given: Vr::Ul,
            ..
        })
    ));

    // Under Explicit VR the header holds the VR, so another one is written.
    let file = file_in(EXPLICIT, &set);
    let edited = edit(&file, bytes(padding, Vr::Ss, minus_two)).expect("edits");
    assert_eq!(read(&edited).get(padding).expect("present").vr, Vr::Ss);
}

// ---- Properties ----

/// An element that selects, valid or not, or one that is selected.
fn relevant() -> impl Strategy<Value = DataElement<'static>> {
    let us_or_ss: Vec<Tag> = dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| entry.vrs == [Vr::Us, Vr::Ss])
        .map(|entry| entry.tag)
        .collect();
    let decimal = prop::sample::select(&["1 ", "-1", "0.5 ", "-1024 ", "2048", "", "x "][..]);
    prop_oneof![
        4 => (prop::sample::select(us_or_ss), any::<[u8; 2]>())
            .prop_map(|(tag, value)| bytes(tag, Vr::Us, value)),
        2 => (0_u16..3).prop_map(representation),
        1 => (0_u16..20).prop_map(|bits| us(tags::BITS_STORED, bits)),
        1 => decimal.clone().prop_map(|value| ds(tags::RESCALE_SLOPE, value)),
        1 => decimal.prop_map(|value| ds(tags::RESCALE_INTERCEPT, value)),
        1 => prop::sample::select(&["HU", "US"][..])
            .prop_map(|value| bytes(tags::RESCALE_TYPE, Vr::Lo, value)),
        1 => Just(bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, vec![0; 4])),
    ]
}

fn relevant_set() -> impl Strategy<Value = Dataset<'static>> {
    let leaf = prop::collection::vec(relevant(), 0..6).prop_map(set_of);
    leaf.prop_recursive(3, 24, 3, |inner| {
        let sequence = prop::sample::select(vec![
            tags::MODALITY_LUT_SEQUENCE,
            tags::VOILUT_SEQUENCE,
            tags::SOFTCOPY_VOILUT_SEQUENCE,
            tags::PRESENTATION_LUT_SEQUENCE,
            tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE,
            tags::REFERENCED_IMAGE_SEQUENCE,
            tags::VARIABLE_MODALITY_LUT_SEQUENCE,
            tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
            tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE,
        ]);
        let nested = (sequence, prop::collection::vec(inner, 0..3))
            .prop_map(|(tag, items)| DataElement::sequence(tag, items));
        (
            prop::collection::vec(relevant(), 0..6),
            prop::collection::vec(nested, 0..3),
        )
            .prop_map(|(elements, nested)| set_of(elements.into_iter().chain(nested)))
    })
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(128, 2))]

    #[test]
    fn the_reader_and_transcode_agree_and_no_byte_changes(
        // Covers: REQ-PARSE-0019, REQ-PARSE-0010
        set in relevant_set(),
    ) {
        let file = file_in(IMPLICIT, &set);
        let read = read_file(&file).expect("reads");
        prop_assert_eq!(&write_file(&read, IMPLICIT, PASS).expect("writes").bytes, &file);

        // Out of Implicit VR: the VRs the reader gave, and the values it read.
        let explicit = transcode(&read, EXPLICIT, PASS).expect("transcodes").bytes;
        prop_assert_eq!(&self::read(&explicit), &read.dataset);
        // The same from the data set with every one of them US.
        let mut unrefined = set.clone();
        for tag in [tags::SOP_CLASS_UID, tags::SOP_INSTANCE_UID] {
            unrefined.insert(read.dataset.get(tag).expect("present").clone().into_owned());
        }
        prop_assert_eq!(values(&unrefined), values(&read.dataset));
        prop_assert_eq!(
            transcode_dataset(&unrefined, IMPLICIT, EXPLICIT, PASS).expect("transcodes").bytes,
            transcode_dataset(&read.dataset, IMPLICIT, EXPLICIT, PASS).expect("transcodes").bytes
        );

        // An explicit US is what the file says.
        let plain = file_in(EXPLICIT, &set);
        prop_assert!(selected(&self::read(&plain)).iter().all(|(_, vr)| *vr == Vr::Us));
    }
}
