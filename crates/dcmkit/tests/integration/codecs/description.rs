//! The description of pixel data (REQ-CODEC-0001, PS3.3 §C.7.6.3): each attribute, each
//! contradiction, and what was not read.

use std::io::Cursor;

use dcmkit::codecs::{
    AttributeError, PhotometricInterpretation, PixelDescription, PixelDescriptionError,
    PlanarConfiguration, SampleType,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{self, tags, uids};
use dcmkit::encoding::{ByteOrder, TransferSyntax};
use dcmkit::iod::{ValueKind, module_by_section};
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredValue, DicomFile, EncapsulatedPixelData, FileMeta,
    TextError, Value, ValueError,
};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file_from, read_file_recovering, write_file};
use dcmkit_test_support::proptest_config;
use proptest::prelude::*;
use proptest::sample::select;

/// The attributes that must have a value for integer samples, by tag, but for Planar Configuration.
const TYPE_1: [Tag; 8] = [
    tags::SAMPLES_PER_PIXEL,
    tags::PHOTOMETRIC_INTERPRETATION,
    tags::ROWS,
    tags::COLUMNS,
    tags::BITS_ALLOCATED,
    tags::BITS_STORED,
    tags::HIGH_BIT,
    tags::PIXEL_REPRESENTATION,
];

/// The attributes of `TYPE_1` that floating-point samples do not have (PS3.5 §8.2).
const INTEGER_ONLY: [Tag; 3] = [
    tags::BITS_STORED,
    tags::HIGH_BIT,
    tags::PIXEL_REPRESENTATION,
];

const PIXEL_DATA: [Tag; 3] = [
    tags::FLOAT_PIXEL_DATA,
    tags::DOUBLE_FLOAT_PIXEL_DATA,
    tags::PIXEL_DATA,
];

fn us(set: &mut Dataset<'_>, tag: Tag, value: u16) {
    set.insert(DataElement::bytes(
        tag,
        Vr::Us,
        value.to_le_bytes().to_vec(),
    ));
}

fn put(set: &mut Dataset<'_>, tag: Tag, vr: Vr, value: &'static [u8]) {
    set.insert(DataElement::bytes(tag, vr, value));
}

/// A grayscale image of 5 rows and 3 columns, 12 bits in 16, without its pixel data.
fn grayscale() -> Dataset<'static> {
    let mut set = Dataset::new();
    us(&mut set, tags::SAMPLES_PER_PIXEL, 1);
    put(
        &mut set,
        tags::PHOTOMETRIC_INTERPRETATION,
        Vr::Cs,
        b"MONOCHROME2 ",
    );
    us(&mut set, tags::ROWS, 5);
    us(&mut set, tags::COLUMNS, 3);
    us(&mut set, tags::BITS_ALLOCATED, 16);
    us(&mut set, tags::BITS_STORED, 12);
    us(&mut set, tags::HIGH_BIT, 11);
    us(&mut set, tags::PIXEL_REPRESENTATION, 0);
    set
}

/// The same with three samples per pixel, by plane.
fn color() -> Dataset<'static> {
    let mut set = grayscale();
    us(&mut set, tags::SAMPLES_PER_PIXEL, 3);
    put(&mut set, tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, b"RGB ");
    us(&mut set, tags::PLANAR_CONFIGURATION, 1);
    set
}

/// A floating-point image: `pixel_data` with samples of `bits` bits, and nothing about them that
/// only integers have.
fn floating(pixel_data: Tag, vr: Vr, bits: u16) -> Dataset<'static> {
    let mut set = grayscale();
    for tag in INTEGER_ONLY {
        set.remove(tag);
    }
    us(&mut set, tags::BITS_ALLOCATED, bits);
    put(&mut set, pixel_data, vr, b"");
    set
}

fn deferred(tag: Tag, vr: Vr) -> DataElement<'static> {
    let range = ByteRange {
        offset: 0,
        length: 2,
    };
    let value = DeferredValue::new(range, ByteOrder::LittleEndian);
    DataElement::new(tag, vr, Value::Deferred(value))
}

fn error(set: &Dataset<'_>) -> PixelDescriptionError {
    PixelDescription::of(set).expect_err("no description")
}

fn describe(set: &Dataset<'_>) -> PixelDescription {
    PixelDescription::of(set).expect("a description")
}

// Covers: REQ-CODEC-0001
#[test]
fn each_attribute_is_given_as_the_data_set_has_it() {
    let pixels = describe(&grayscale());
    assert_eq!(pixels.rows(), 5);
    assert_eq!(pixels.columns(), 3);
    assert_eq!(pixels.samples_per_pixel(), 1);
    assert_eq!(
        *pixels.photometric_interpretation(),
        PhotometricInterpretation::Monochrome2
    );
    assert_eq!(pixels.planar_configuration(), None);
    assert_eq!(pixels.bits_allocated(), 16);
    assert_eq!(pixels.bits_stored(), 12);
    assert_eq!(pixels.high_bit(), 11);
    assert_eq!(pixels.sample_type(), SampleType::Unsigned);
    assert_eq!(pixels.number_of_frames(), 1);

    let mut set = color();
    us(&mut set, tags::PIXEL_REPRESENTATION, 1);
    put(&mut set, tags::NUMBER_OF_FRAMES, Vr::Is, b" +17");
    us(&mut set, tags::ROWS, u16::MAX);
    let pixels = describe(&set);
    assert_eq!((pixels.rows(), pixels.columns()), (u16::MAX, 3));
    assert_eq!(pixels.samples_per_pixel(), 3);
    assert_eq!(
        *pixels.photometric_interpretation(),
        PhotometricInterpretation::Rgb
    );
    assert_eq!(
        pixels.planar_configuration(),
        Some(PlanarConfiguration::ColorByPlane)
    );
    assert_eq!(pixels.sample_type(), SampleType::Signed);
    assert_eq!(pixels.number_of_frames(), 17);
    us(&mut set, tags::PLANAR_CONFIGURATION, 0);
    assert_eq!(
        describe(&set).planar_configuration(),
        Some(PlanarConfiguration::ColorByPixel)
    );
}

/// Whether the pixel data is there, and in which form, changes nothing.
// Covers: REQ-CODEC-0001
#[test]
fn the_pixel_data_is_not_needed_and_not_looked_at() {
    let without = describe(&grayscale());
    let mut set = grayscale();
    put(&mut set, tags::PIXEL_DATA, Vr::Ow, &[0; 2]);
    assert_eq!(describe(&set), without, "too short: not this check's");
    put(&mut set, tags::PIXEL_DATA, Vr::Ow, b"");
    assert_eq!(describe(&set), without);
    set.insert(deferred(tags::PIXEL_DATA, Vr::Ow));
    assert_eq!(describe(&set), without);
    let fragments = EncapsulatedPixelData::new(vec![], vec![vec![1, 2]]);
    set.insert(DataElement::encapsulated_pixel_data(fragments));
    assert_eq!(describe(&set), without);
}

// Covers: REQ-CODEC-0001
#[test]
fn a_type_1_attribute_absent_or_empty_is_missing() {
    for tag in TYPE_1 {
        let mut set = grayscale();
        set.remove(tag);
        assert_eq!(error(&set), PixelDescriptionError::Missing { tag });
        put(&mut set, tag, Vr::Us, b"");
        assert_eq!(error(&set), PixelDescriptionError::Missing { tag });
    }
    let tag = tags::PHOTOMETRIC_INTERPRETATION;
    let mut set = grayscale();
    put(&mut set, tag, Vr::Cs, b"  ");
    assert_eq!(
        error(&set),
        PixelDescriptionError::Missing { tag },
        "only padding"
    );
    // Of several, the first by tag.
    assert_eq!(
        error(&Dataset::new()),
        PixelDescriptionError::Missing {
            tag: tags::SAMPLES_PER_PIXEL
        }
    );
}

// Covers: REQ-CODEC-0001
#[test]
fn number_of_frames_is_one_without_a_value() {
    let mut set = grayscale();
    for value in [&b""[..], b"  "] {
        put(&mut set, tags::NUMBER_OF_FRAMES, Vr::Is, value);
        assert_eq!(describe(&set).number_of_frames(), 1);
    }
}

/// Planar Configuration is required for several samples per pixel and not consulted for one,
/// whatever it holds (PS3.3 §C.7.6.3.1.3).
// Covers: REQ-CODEC-0001
#[test]
fn planar_configuration_counts_with_several_samples_only() {
    let tag = tags::PLANAR_CONFIGURATION;
    let mut absent = color();
    absent.remove(tag);
    assert_eq!(error(&absent), PixelDescriptionError::Missing { tag });

    let elements = [
        (DataElement::bytes(tag, Vr::Us, &b""[..]), None),
        (DataElement::bytes(tag, Vr::Us, &[2, 0][..]), Some(())),
        (DataElement::bytes(tag, Vr::Cs, &b"1 "[..]), Some(())),
        (DataElement::bytes(tag, Vr::Us, &[0; 4][..]), Some(())),
    ];
    for (element, invalid) in elements {
        let (mut one, mut three) = (grayscale(), color());
        one.insert(element.clone());
        three.insert(element);
        assert_eq!(describe(&one).planar_configuration(), None);
        match invalid {
            Some(()) => assert!(
                matches!(error(&three), PixelDescriptionError::Value { tag: found, .. } if found == tag)
            ),
            None => assert_eq!(error(&three), PixelDescriptionError::Missing { tag }),
        }
    }
    let mut one = grayscale();
    one.insert(deferred(tag, Vr::Us));
    assert_eq!(describe(&one).planar_configuration(), None);
}

/// Not meaningful for compressed pixel data, so not held against the data set (PS3.3
/// §C.7.6.3.1.3).
// Covers: REQ-CODEC-0001
#[test]
fn planar_configuration_1_is_accepted_with_a_term_that_asks_for_0() {
    for term in ["YBR_FULL_422", "YBR_PARTIAL_420", "YBR_ICT", "YBR_RCT"] {
        let mut set = color();
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
        assert_eq!(
            describe(&set).planar_configuration(),
            Some(PlanarConfiguration::ColorByPlane)
        );
    }
}

// Covers: REQ-CODEC-0001
#[test]
fn a_value_left_unread_is_unread() {
    for tag in TYPE_1.into_iter().chain([tags::NUMBER_OF_FRAMES]) {
        let mut set = grayscale();
        set.insert(deferred(tag, Vr::Us));
        assert_eq!(error(&set), PixelDescriptionError::Unread { tag });
    }
    let tag = tags::PLANAR_CONFIGURATION;
    let mut set = color();
    set.insert(deferred(tag, Vr::Us));
    assert_eq!(error(&set), PixelDescriptionError::Unread { tag });
}

/// What a data set read in part does not hold is absent before the mark, and not known after it
/// ([`Dataset::unread_from`]).
// Covers: REQ-CODEC-0001
#[test]
fn an_absent_attribute_after_the_end_of_the_read_is_unread() {
    let consulted = TYPE_1
        .into_iter()
        .chain([tags::PLANAR_CONFIGURATION, tags::NUMBER_OF_FRAMES]);
    for tag in consulted {
        let mut set = color();
        put(&mut set, tags::NUMBER_OF_FRAMES, Vr::Is, b"2 ");
        set.remove(tag);
        set.set_unread_from(Some(tag));
        assert_eq!(error(&set), PixelDescriptionError::Unread { tag });
        // Nothing is known of data elements that did not come by tag.
        set.set_unread_from(Some(Tag::new(0, 0)));
        assert_eq!(error(&set), PixelDescriptionError::Unread { tag });

        set.set_unread_from(Some(Tag::new(tag.group, tag.element + 1)));
        if tag == tags::NUMBER_OF_FRAMES {
            assert_eq!(describe(&set).number_of_frames(), 1);
        } else {
            assert_eq!(error(&set), PixelDescriptionError::Missing { tag });
        }
    }
    // One that is not consulted is not missed.
    let mut set = grayscale();
    put(&mut set, tags::NUMBER_OF_FRAMES, Vr::Is, b"2 ");
    set.set_unread_from(Some(Tag::new(0, 0)));
    assert_eq!(describe(&set).planar_configuration(), None);
    // Empty is known, wherever the read ended.
    put(&mut set, tags::ROWS, Vr::Us, b"");
    assert_eq!(
        error(&set),
        PixelDescriptionError::Missing { tag: tags::ROWS }
    );
}

/// A data set read up to before a floating-point element may hold it, if Bits Allocated is that of
/// its samples: they may be integers as well.
// Covers: REQ-CODEC-0001
#[test]
fn which_element_of_pixel_data_there_is_can_be_unread() {
    let (float, double) = (tags::FLOAT_PIXEL_DATA, tags::DOUBLE_FLOAT_PIXEL_DATA);
    let read_before = |bits: u16, from: Tag| {
        let mut set = grayscale();
        us(&mut set, tags::BITS_ALLOCATED, bits);
        set.set_unread_from(Some(from));
        PixelDescription::of(&set).map(|pixels| pixels.sample_type())
    };
    let unread = |tag| Err(PixelDescriptionError::Unread { tag });
    let integer = Ok(SampleType::Unsigned);
    assert_eq!(read_before(32, tags::LUT_DATA), unread(float));
    assert_eq!(read_before(32, float), unread(float));
    assert_eq!(read_before(32, double), integer, "the 32-bit one is absent");
    assert_eq!(read_before(64, float), unread(double));
    assert_eq!(read_before(64, double), unread(double));
    for bits in [16, 32, 64] {
        assert_eq!(read_before(bits, tags::PIXEL_DATA), integer);
    }
    // No other size can be of floating-point samples.
    assert_eq!(read_before(16, tags::LUT_DATA), integer);
    // Read, there is nothing left to tell.
    for (tag, vr, bits, sample) in [
        (float, Vr::Of, 32, SampleType::Float),
        (double, Vr::Od, 64, SampleType::Double),
        (tags::PIXEL_DATA, Vr::Ow, 32, SampleType::Unsigned),
    ] {
        let mut set = grayscale();
        us(&mut set, tags::BITS_ALLOCATED, bits);
        put(&mut set, tag, vr, b"");
        put(&mut set, tags::NUMBER_OF_FRAMES, Vr::Is, b"1 ");
        set.set_unread_from(Some(Tag::new(0, 0)));
        assert_eq!(describe(&set).sample_type(), sample);
    }
}

/// The marks as the reader sets them, not as a test does.
// Covers: REQ-CODEC-0001
#[test]
fn a_file_read_in_part_is_described_by_what_was_read() {
    let mut set = grayscale();
    set.set_uid(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.680")
        .unwrap();
    put(&mut set, tags::PIXEL_DATA, Vr::Ow, &[7; 30]);
    let whole = describe(&set);
    let file = DicomFile::new(FileMeta::default(), set);
    let syntax = TransferSyntax::ExplicitVrLittleEndian;
    let bytes = write_file(&file, syntax, WriteOptions::new())
        .unwrap()
        .bytes;
    let read = |options| read_file_from(&mut Cursor::new(&bytes), options).unwrap();
    let options = ReadOptions::new();

    let header = read(options.with_stop_before(tags::PIXEL_DATA)).dataset;
    assert!(header.get(tags::PIXEL_DATA).is_none());
    assert_eq!(describe(&header), whole);
    let deferred = read(options.with_defer_values_above(16)).dataset;
    assert!(deferred.get(tags::PIXEL_DATA).unwrap().is_deferred());
    assert_eq!(describe(&deferred), whole);

    let start = read(options.with_stop_before(tags::BITS_ALLOCATED)).dataset;
    let unread = |tag| PixelDescriptionError::Unread { tag };
    assert_eq!(error(&start), unread(tags::BITS_ALLOCATED));
    let nothing = read(options.with_defer_values_above(1)).dataset;
    assert_eq!(error(&nothing), unread(tags::SAMPLES_PER_PIXEL));

    // Cut inside the pixel data, which is then not there, but known to be no floating-point one.
    let cut = read_file_recovering(&bytes[..bytes.len() - 4], options).unwrap();
    assert!(cut.file.dataset.get(tags::PIXEL_DATA).is_none());
    assert_eq!(describe(&cut.file.dataset), whole);
}

/// Every attribute with another VR, a ragged length, several values, and a number it cannot have.
// Covers: REQ-CODEC-0001
#[test]
fn a_value_an_attribute_cannot_have_is_refused() {
    let refused = |tag, vr, value: &'static [u8]| {
        let mut set = color();
        put(&mut set, tag, vr, value);
        match error(&set) {
            PixelDescriptionError::Value { tag: found, source } => {
                assert_eq!(found, tag);
                source
            }
            other => panic!("{tag} {value:?}: {other}"),
        }
    };
    let mismatch =
        |expected, actual| AttributeError::Unreadable(ValueError::VrMismatch { expected, actual });
    let not_allowed = |value| AttributeError::NotAllowed { value };

    let numbers = TYPE_1
        .into_iter()
        .filter(|tag| *tag != tags::PHOTOMETRIC_INTERPRETATION)
        .chain([tags::PLANAR_CONFIGURATION]);
    for tag in numbers {
        for vr in [Vr::Un, Vr::Ow, Vr::Ss] {
            assert_eq!(refused(tag, vr, &[1, 0]), mismatch(&[Vr::Us], vr));
        }
        assert_eq!(
            refused(tag, Vr::Us, &[1, 0, 0]),
            AttributeError::Unreadable(ValueError::LengthNotMultiple {
                vr: Vr::Us,
                length: 3,
                size: 2
            })
        );
        assert_eq!(
            refused(tag, Vr::Us, &[1, 0, 1, 0]),
            AttributeError::SeveralValues { count: 2 }
        );
    }
    for tag in [
        tags::SAMPLES_PER_PIXEL,
        tags::ROWS,
        tags::COLUMNS,
        tags::BITS_STORED,
    ] {
        assert_eq!(refused(tag, Vr::Us, &[0, 0]), not_allowed(0));
    }
    for tag in [tags::PLANAR_CONFIGURATION, tags::PIXEL_REPRESENTATION] {
        assert_eq!(refused(tag, Vr::Us, &[2, 0]), not_allowed(2));
        assert_eq!(refused(tag, Vr::Us, &[0xFF, 0xFF]), not_allowed(65535));
    }

    let term = tags::PHOTOMETRIC_INTERPRETATION;
    assert_eq!(refused(term, Vr::Lo, b"RGB"), mismatch(&[Vr::Cs], Vr::Lo));
    assert_eq!(
        refused(term, Vr::Cs, b"RGB\\RGB\\"),
        AttributeError::SeveralValues { count: 3 }
    );
    assert!(matches!(
        refused(term, Vr::Cs, b"RGB\xFF"),
        AttributeError::Unreadable(ValueError::InvalidEncoding { offset: 3, .. })
    ));

    let frames = tags::NUMBER_OF_FRAMES;
    assert_eq!(
        refused(frames, Vr::Us, &[1, 0]),
        mismatch(&[Vr::Is], Vr::Us)
    );
    assert_eq!(
        refused(frames, Vr::Is, b"1\\2 "),
        AttributeError::SeveralValues { count: 2 }
    );
    assert_eq!(refused(frames, Vr::Is, b"0 "), not_allowed(0));
    assert_eq!(refused(frames, Vr::Is, b"-3"), not_allowed(-3));
    let parse = |source| {
        AttributeError::Unreadable(ValueError::Parse {
            index: 0,
            vr: Vr::Is,
            source,
        })
    };
    assert_eq!(
        refused(frames, Vr::Is, b"1A"),
        parse(TextError::InvalidCharacter { offset: 1 })
    );
    assert_eq!(
        refused(frames, Vr::Is, b"2147483648"),
        parse(TextError::OutOfRange)
    );

    let mut set = grayscale();
    set.insert(DataElement::sequence(tags::ROWS, vec![]));
    assert_eq!(
        error(&set),
        PixelDescriptionError::Value {
            tag: tags::ROWS,
            source: mismatch(&[Vr::Us], Vr::Sq)
        }
    );
}

// Covers: REQ-CODEC-0001
#[test]
fn bits_allocated_is_one_or_a_multiple_of_8() {
    let step = if cfg!(miri) { 4095 } else { 1 };
    for bits_allocated in (0..=u16::MAX).step_by(step) {
        let mut set = grayscale();
        us(&mut set, tags::BITS_ALLOCATED, bits_allocated);
        us(&mut set, tags::BITS_STORED, 1);
        us(&mut set, tags::HIGH_BIT, 0);
        let found = PixelDescription::of(&set).map(|pixels| pixels.bits_allocated());
        if bits_allocated == 1 || (bits_allocated != 0 && bits_allocated % 8 == 0) {
            assert_eq!(found, Ok(bits_allocated));
        } else {
            assert_eq!(
                found,
                Err(PixelDescriptionError::BitsAllocated {
                    bits_allocated,
                    pixel_data: tags::PIXEL_DATA
                })
            );
        }
    }
}

/// Bits Stored ending at High Bit, in every place around the cell: the bits it takes are the
/// cell's or not (PS3.5 §8.1.1).
// Covers: REQ-CODEC-0001
#[test]
fn bits_stored_and_high_bit_lie_in_the_cell() {
    let cells: &[u16] = if cfg!(miri) { &[1, 8] } else { &[1, 8, 16, 24] };
    for &bits_allocated in cells {
        for bits_stored in 1..=bits_allocated + 2 {
            for high_bit in 0..=bits_allocated + 2 {
                let mut set = grayscale();
                us(&mut set, tags::BITS_ALLOCATED, bits_allocated);
                us(&mut set, tags::BITS_STORED, bits_stored);
                us(&mut set, tags::HIGH_BIT, high_bit);
                let lowest = i32::from(high_bit) - i32::from(bits_stored) + 1;
                let found = PixelDescription::of(&set)
                    .map(|pixels| (pixels.bits_stored(), pixels.high_bit()));
                if bits_stored > bits_allocated {
                    assert_eq!(
                        found,
                        Err(PixelDescriptionError::BitsStored {
                            bits_stored,
                            bits_allocated
                        })
                    );
                } else if lowest >= 0 && high_bit < bits_allocated {
                    assert_eq!(found, Ok((bits_stored, high_bit)));
                } else {
                    assert_eq!(
                        found,
                        Err(PixelDescriptionError::HighBit {
                            high_bit,
                            bits_stored,
                            bits_allocated
                        })
                    );
                }
            }
        }
    }
}

/// Every Defined Term the standard's table has, with its number of samples.
const TERMS: [(&str, PhotometricInterpretation, u16); 14] = [
    ("MONOCHROME1", PhotometricInterpretation::Monochrome1, 1),
    ("MONOCHROME2", PhotometricInterpretation::Monochrome2, 1),
    ("PALETTE COLOR", PhotometricInterpretation::PaletteColor, 1),
    ("RGB", PhotometricInterpretation::Rgb, 3),
    ("HSV", PhotometricInterpretation::Hsv, 3),
    ("ARGB", PhotometricInterpretation::Argb, 4),
    ("CMYK", PhotometricInterpretation::Cmyk, 4),
    ("YBR_FULL", PhotometricInterpretation::YbrFull, 3),
    ("YBR_FULL_422", PhotometricInterpretation::YbrFull422, 3),
    (
        "YBR_PARTIAL_422",
        PhotometricInterpretation::YbrPartial422,
        3,
    ),
    (
        "YBR_PARTIAL_420",
        PhotometricInterpretation::YbrPartial420,
        3,
    ),
    ("YBR_ICT", PhotometricInterpretation::YbrIct, 3),
    ("YBR_RCT", PhotometricInterpretation::YbrRct, 3),
    ("XYB", PhotometricInterpretation::Xyb, 3),
];

/// The terms are those of the edition the library's tables are from, so a later one that defines
/// another fails here.
// Covers: REQ-CODEC-0001
#[test]
fn every_defined_term_has_a_variant() {
    let module = module_by_section("C.7.6.3").expect("the Image Pixel Module");
    let attribute = module
        .flatten()
        .find(|flat| flat.attribute.tag == tags::PHOTOMETRIC_INTERPRETATION)
        .expect("in the module")
        .attribute;
    let defined: Vec<&str> = attribute
        .values
        .iter()
        .filter(|values| values.kind == ValueKind::Defined)
        .flat_map(|values| values.terms.iter().copied())
        .collect();
    assert_eq!(defined, TERMS.map(|(term, ..)| term));

    for (term, variant, _) in TERMS {
        assert_eq!(PhotometricInterpretation::from_code(term), variant);
        assert_eq!(variant.as_str(), term);
        assert_eq!(variant.to_string(), term);
    }
}

// Covers: REQ-CODEC-0001
#[test]
fn a_photometric_interpretation_the_standard_does_not_define_is_kept() {
    for (value, kept) in [
        (&b"MONOCHROME"[..], "MONOCHROME"),
        (b" rgb  ", "rgb"),
        (b"YBR FULL", "YBR FULL"),
        // A NUL that does not end the value is part of it.
        (b"MONO\0CHROME2\0", "MONO\0CHROME2"),
        (b"\0MONOCHROME2", "\0MONOCHROME2"),
    ] {
        let mut set = grayscale();
        put(&mut set, tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, value);
        let pixels = describe(&set);
        let term = pixels.photometric_interpretation();
        assert_eq!(*term, PhotometricInterpretation::Other(kept.to_owned()));
        assert_eq!(term.as_str(), kept);
    }
}

/// NULs that end a text value are padding, with the spaces among them, as some writers have it
/// against PS3.5 §6.2.
// Covers: REQ-CODEC-0001
#[test]
fn nuls_that_end_a_text_value_are_padding() {
    let (term, frames) = (tags::PHOTOMETRIC_INTERPRETATION, tags::NUMBER_OF_FRAMES);
    for value in [
        &b"MONOCHROME2\0"[..],
        b" MONOCHROME2 \0 \0",
        b"MONOCHROME2\0\0 ",
    ] {
        let mut set = grayscale();
        put(&mut set, term, Vr::Cs, value);
        assert_eq!(describe(&set), describe(&grayscale()), "{value:?}");
    }
    for (value, number) in [(&b"1\0"[..], 1), (b"12 \0", 12), (b" 7\0 \0", 7)] {
        let mut set = grayscale();
        put(&mut set, frames, Vr::Is, value);
        assert_eq!(describe(&set).number_of_frames(), number, "{value:?}");
    }

    // The term counts as itself: for the number of samples, and for the size of a frame.
    let mut set = color();
    put(&mut set, term, Vr::Cs, b"YBR_FULL_422\0");
    us(&mut set, tags::COLUMNS, 4);
    assert_eq!(describe(&set).frame_len(), Ok(5 * 4 * 2 * 2));
    us(&mut set, tags::SAMPLES_PER_PIXEL, 1);
    assert_eq!(
        error(&set),
        PixelDescriptionError::SamplesPerPixel {
            samples_per_pixel: 1,
            photometric_interpretation: PhotometricInterpretation::YbrFull422,
        }
    );

    // Padding only is no value.
    for value in [&b"\0\0"[..], b" \0"] {
        let mut set = grayscale();
        put(&mut set, frames, Vr::Is, value);
        assert_eq!(describe(&set).number_of_frames(), 1);
        put(&mut set, term, Vr::Cs, value);
        assert_eq!(error(&set), PixelDescriptionError::Missing { tag: term });
    }

    // A NUL within the value, or before it, is none.
    for (value, offset) in [(&b"1\x002\0"[..], 1), (b"\x001", 0)] {
        let mut set = grayscale();
        put(&mut set, frames, Vr::Is, value);
        let source = TextError::InvalidCharacter { offset };
        assert_eq!(
            error(&set),
            PixelDescriptionError::Value {
                tag: frames,
                source: AttributeError::Unreadable(ValueError::Parse {
                    index: 0,
                    vr: Vr::Is,
                    source,
                }),
            }
        );
    }
}

// Covers: REQ-CODEC-0001
#[test]
fn samples_per_pixel_is_the_number_the_interpretation_goes_with() {
    let of = |term: &str, samples: u16| {
        let mut set = color();
        us(&mut set, tags::SAMPLES_PER_PIXEL, samples);
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
        PixelDescription::of(&set).map(|pixels| pixels.samples_per_pixel())
    };
    for samples_per_pixel in 1..=5 {
        for (term, photometric_interpretation, allowed) in TERMS {
            let expected = if samples_per_pixel == allowed {
                Ok(samples_per_pixel)
            } else {
                Err(PixelDescriptionError::SamplesPerPixel {
                    samples_per_pixel,
                    photometric_interpretation,
                })
            };
            assert_eq!(of(term, samples_per_pixel), expected, "{term}");
        }
        assert_eq!(
            of("MULTISPECTRAL", samples_per_pixel),
            Ok(samples_per_pixel)
        );
    }
}

// Covers: REQ-CODEC-0001
#[test]
fn floating_point_samples_take_the_whole_cell() {
    for (tag, vr, bits, sample) in [
        (tags::FLOAT_PIXEL_DATA, Vr::Of, 32, SampleType::Float),
        (
            tags::DOUBLE_FLOAT_PIXEL_DATA,
            Vr::Od,
            64,
            SampleType::Double,
        ),
    ] {
        let set = floating(tag, vr, bits);
        let pixels = describe(&set);
        assert_eq!(pixels.sample_type(), sample);
        assert_eq!(
            (
                pixels.bits_allocated(),
                pixels.bits_stored(),
                pixels.high_bit()
            ),
            (bits, bits, bits - 1)
        );
        assert_eq!(pixels.frame_len(), Ok(5 * 3 * u64::from(bits / 8)));

        // The attributes of integers are not consulted, whatever they hold.
        let mut with = set.clone();
        us(&mut with, tags::BITS_STORED, 999);
        put(&mut with, tags::HIGH_BIT, Vr::Lo, b"x ");
        with.insert(deferred(tags::PIXEL_REPRESENTATION, Vr::Us));
        assert_eq!(describe(&with), pixels);

        for bits_allocated in [0, 1, 16, 32, 64, 128] {
            let mut other = set.clone();
            us(&mut other, tags::BITS_ALLOCATED, bits_allocated);
            let refused = PixelDescriptionError::BitsAllocated {
                bits_allocated,
                pixel_data: tag,
            };
            match PixelDescription::of(&other) {
                Ok(_) => assert_eq!(bits_allocated, bits),
                Err(error) => assert_eq!(error, refused),
            }
        }
    }
}

/// The standard has only MONOCHROME2 there (PS3.3 §C.7.6.24), which the validator checks; the
/// layout is clear.
// Covers: REQ-CODEC-0001
#[test]
fn floating_point_samples_can_be_of_a_color_image() {
    let mut set = floating(tags::FLOAT_PIXEL_DATA, Vr::Of, 32);
    us(&mut set, tags::SAMPLES_PER_PIXEL, 3);
    put(&mut set, tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, b"RGB ");
    us(&mut set, tags::PLANAR_CONFIGURATION, 0);
    let pixels = describe(&set);
    assert_eq!(pixels.sample_type(), SampleType::Float);
    assert_eq!(pixels.samples_per_pixel(), 3);
    assert_eq!(
        *pixels.photometric_interpretation(),
        PhotometricInterpretation::Rgb
    );
    assert_eq!(pixels.frame_len(), Ok(5 * 3 * 3 * 4));
}

// Covers: REQ-CODEC-0001
#[test]
fn a_data_set_holds_one_element_of_pixel_data() {
    for (i, first) in PIXEL_DATA.into_iter().enumerate() {
        for second in &PIXEL_DATA[i + 1..] {
            // Whatever else is wrong with it.
            for mut set in [grayscale(), Dataset::new()] {
                put(&mut set, first, Vr::Ow, b"");
                put(&mut set, *second, Vr::Ow, &[0; 4]);
                assert_eq!(
                    error(&set),
                    PixelDescriptionError::SeveralPixelData {
                        first,
                        second: *second
                    }
                );
            }
        }
    }
}

/// An item is described by its own attributes, and the data set around it by its own.
// Covers: REQ-CODEC-0001
#[test]
fn an_item_is_described_by_its_own_attributes() {
    let mut icon = color();
    us(&mut icon, tags::ROWS, 64);
    us(&mut icon, tags::COLUMNS, 48);
    us(&mut icon, tags::BITS_ALLOCATED, 8);
    us(&mut icon, tags::BITS_STORED, 8);
    us(&mut icon, tags::HIGH_BIT, 7);
    put(&mut icon, tags::PIXEL_DATA, Vr::Ow, b"");
    let mut set = grayscale();
    put(&mut set, tags::NUMBER_OF_FRAMES, Vr::Is, b"9 ");
    put(&mut set, tags::PIXEL_DATA, Vr::Ow, b"");
    let alone = describe(&set);
    set.set_sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon])
        .unwrap();

    assert_eq!(describe(&set), alone);
    let item = set.item(tags::ICON_IMAGE_SEQUENCE, 0).unwrap();
    let pixels = describe(item);
    assert_eq!(
        (pixels.rows(), pixels.columns(), pixels.samples_per_pixel()),
        (64, 48, 3)
    );
    assert_eq!(pixels.number_of_frames(), 1, "not the 9 around it");
    assert_eq!(pixels.frame_len(), Ok(64 * 48 * 3));

    // Nothing it lacks is taken from around it.
    let tag = tags::HIGH_BIT;
    set.item_mut(tags::ICON_IMAGE_SEQUENCE, 0)
        .unwrap()
        .remove(tag);
    let item = set.item(tags::ICON_IMAGE_SEQUENCE, 0).unwrap();
    assert_eq!(error(item), PixelDescriptionError::Missing { tag });
    assert_eq!(describe(&set), alone);
}

/// The text of every error names each attribute it is about, with its tag, and the values.
// Covers: REQ-CODEC-0001
#[test]
fn an_error_names_the_attributes_and_their_values() {
    let text = |error: PixelDescriptionError| error.to_string();
    assert_eq!(
        text(PixelDescriptionError::Missing {
            tag: tags::SAMPLES_PER_PIXEL
        }),
        "Samples per Pixel (0028,0002) is missing or empty"
    );
    assert_eq!(
        text(PixelDescriptionError::Unread {
            tag: tags::FLOAT_PIXEL_DATA
        }),
        "Float Pixel Data (7FE0,0008) was not read"
    );
    let value = |tag, source| text(PixelDescriptionError::Value { tag, source });
    assert_eq!(
        value(tags::ROWS, AttributeError::NotAllowed { value: 0 }),
        "Rows (0028,0010) is not valid: 0 is not a value it can have"
    );
    assert_eq!(
        value(tags::COLUMNS, AttributeError::SeveralValues { count: 2 }),
        "Columns (0028,0011) is not valid: it has 2 values, not one"
    );
    assert_eq!(
        value(
            tags::ROWS,
            AttributeError::Unreadable(ValueError::VrMismatch {
                expected: &[Vr::Us],
                actual: Vr::Un
            })
        ),
        "Rows (0028,0010) is not valid: expected VR US, found UN"
    );
    assert_eq!(
        text(PixelDescriptionError::SeveralPixelData {
            first: tags::FLOAT_PIXEL_DATA,
            second: tags::PIXEL_DATA
        }),
        "the data set holds both Float Pixel Data (7FE0,0008) and Pixel Data (7FE0,0010)"
    );
    let bits_allocated = |bits_allocated, pixel_data| {
        text(PixelDescriptionError::BitsAllocated {
            bits_allocated,
            pixel_data,
        })
    };
    assert_eq!(
        bits_allocated(12, tags::PIXEL_DATA),
        "Bits Allocated (0028,0100) 12 is not 1 or a multiple of 8 for Pixel Data (7FE0,0010)"
    );
    assert_eq!(
        bits_allocated(16, tags::FLOAT_PIXEL_DATA),
        "Bits Allocated (0028,0100) 16 is not 32 for Float Pixel Data (7FE0,0008)"
    );
    assert_eq!(
        bits_allocated(16, tags::DOUBLE_FLOAT_PIXEL_DATA),
        "Bits Allocated (0028,0100) 16 is not 64 for Double Float Pixel Data (7FE0,0009)"
    );
    assert_eq!(
        text(PixelDescriptionError::BitsStored {
            bits_stored: 12,
            bits_allocated: 8
        }),
        "Bits Stored (0028,0101) 12 is above Bits Allocated (0028,0100) 8"
    );
    assert_eq!(
        text(PixelDescriptionError::HighBit {
            high_bit: 3,
            bits_stored: 12,
            bits_allocated: 16
        }),
        "High Bit (0028,0102) 3 does not place Bits Stored (0028,0101) 12 within Bits Allocated \
         (0028,0100) 16"
    );
    assert_eq!(
        text(PixelDescriptionError::SamplesPerPixel {
            samples_per_pixel: 3,
            photometric_interpretation: PhotometricInterpretation::Monochrome2
        }),
        "Samples per Pixel (0028,0002) 3 contradicts Photometric Interpretation (0028,0004) \
         MONOCHROME2"
    );
    assert_eq!(
        text(PixelDescriptionError::TooLarge {
            rows: 1,
            columns: 2,
            samples_per_pixel: 3,
            bits_allocated: 8,
            number_of_frames: 4
        }),
        "Rows (0028,0010) 1, Columns (0028,0011) 2, Samples per Pixel (0028,0002) 3, Bits \
         Allocated (0028,0100) 8 and Number of Frames (0028,0008) 4 make more than 2^64 - 1 bits"
    );
    assert_eq!(
        text(PixelDescriptionError::NoNativeSize {
            photometric_interpretation: PhotometricInterpretation::YbrFull422,
            columns: 5
        }),
        "a frame of Photometric Interpretation (0028,0004) YBR_FULL_422 and Columns (0028,0011) 5 \
         has no size in native form"
    );
}

/// The attributes the description consults, the pixel data, and some other tag of the dictionary.
fn any_tag() -> impl Strategy<Value = Tag> {
    let mut consulted: Vec<Tag> = TYPE_1.to_vec();
    consulted.extend([tags::PLANAR_CONFIGURATION, tags::NUMBER_OF_FRAMES]);
    consulted.extend(PIXEL_DATA);
    let others: Vec<Tag> = dictionary::entries()
        .iter()
        .filter(|entry| entry.tag.group == 0x0028)
        .map(|entry| entry.tag)
        .collect();
    prop_oneof![9 => select(consulted), 1 => select(others)]
}

/// An element with any value: mostly a small number of the attribute's own VR, so that some data
/// sets have a description; else any bytes under any of a few VRs, a value left unread, or one of
/// another kind.
fn any_element() -> impl Strategy<Value = DataElement<'static>> {
    let vr = |tag| match tag {
        tags::PHOTOMETRIC_INTERPRETATION => Vr::Cs,
        tags::NUMBER_OF_FRAMES => Vr::Is,
        _ => Vr::Us,
    };
    let any_vr = select(vec![Vr::Us, Vr::Cs, Vr::Is, Vr::Un, Vr::Ow, Vr::Ss, Vr::Lo]);
    let kind = prop_oneof![
        6 => any::<u16>().prop_map(|n| Value::Bytes(n.to_le_bytes().to_vec().into())),
        3 => proptest::collection::vec(any::<u8>(), 0..9).prop_map(|b| Value::Bytes(b.into())),
        1 => Just(Value::Sequence(vec![Dataset::new()])),
        1 => Just(Value::Encapsulated(EncapsulatedPixelData::default())),
        1 => Just(deferred(tags::ROWS, Vr::Us).value),
    ];
    (any_tag(), any_vr, any::<bool>(), kind).prop_map(move |(tag, other, own, value)| {
        DataElement::new(tag, if own { vr(tag) } else { other }, value)
    })
}

proptest! {
    #![proptest_config(proptest_config(2000, 8))]

    /// Whatever some attributes of an image are, there is a description that holds together, whose
    /// numbers can be calculated with, or an error; never a panic.
    // Covers: REQ-CODEC-0001
    #[test]
    fn any_attributes_give_a_description_that_holds_together_or_an_error(
        color_image in any::<bool>(),
        elements in proptest::collection::vec(any_element(), 0..5),
        unread_from in proptest::option::weighted(0.2, any_tag()),
    ) {
        let mut set = if color_image { color() } else { grayscale() };
        for element in elements {
            set.insert(element);
        }
        set.set_unread_from(unread_from);
        match PixelDescription::of(&set) {
            Err(error) => prop_assert!(!error.to_string().is_empty()),
            Ok(pixels) => {
                let bits = pixels.bits_allocated();
                prop_assert!(pixels.rows() > 0 && pixels.columns() > 0);
                prop_assert!(pixels.samples_per_pixel() > 0 && pixels.number_of_frames() > 0);
                prop_assert!(bits == 1 || (bits > 0 && bits % 8 == 0));
                prop_assert!(pixels.high_bit() < bits);
                prop_assert!((1..=pixels.high_bit() + 1).contains(&pixels.bits_stored()));
                prop_assert_eq!(
                    pixels.planar_configuration().is_some(),
                    pixels.samples_per_pixel() > 1
                );
                if let Ok(length) = pixels.frame_len() {
                    prop_assert!(length > 0);
                    let frames = u64::from(pixels.number_of_frames());
                    prop_assert!((length - 1).checked_mul(frames).is_some());
                }
            }
        }
    }

    /// Alone, or in a file of nothing else, arbitrary elements are no panic either.
    // Covers: REQ-CODEC-0001
    #[test]
    fn arbitrary_elements_alone_never_panic(
        elements in proptest::collection::vec(any_element(), 0..14),
    ) {
        let mut set = Dataset::new();
        for element in elements {
            set.insert(element);
        }
        let _ = PixelDescription::of(&set).map(|pixels| pixels.frame_len());
    }
}

/// An attribute's number: mostly one that others can go with.
fn any_number() -> impl Strategy<Value = u16> {
    prop_oneof![4 => 0_u16..5, 4 => select(vec![7, 8, 11, 12, 15, 16, 24, 31, 32, 64]), 1 => any::<u16>()]
}

fn any_interpretation() -> impl Strategy<Value = PhotometricInterpretation> {
    select(vec![
        "MONOCHROME2",
        "RGB",
        "YBR_PARTIAL_420",
        "CMYK",
        "SPECTRUM",
    ])
    .prop_map(PhotometricInterpretation::from_code)
}

proptest! {
    #![proptest_config(proptest_config(2000, 8))]

    /// The `with_*` functions give what the data set with these values gives, or its error.
    // Covers: REQ-CODEC-0001, REQ-CODEC-0004
    #[test]
    fn a_description_built_is_the_one_read(
        start_with_color in any::<bool>(),
        (rows, columns) in (any_number(), any_number()),
        (samples, term) in (any_number(), any_interpretation()),
        planar in proptest::option::of(any::<bool>()),
        (allocated, stored, high_bit) in (any_number(), any_number(), any_number()),
        sample_type in select(vec![
            SampleType::Unsigned,
            SampleType::Signed,
            SampleType::Float,
            SampleType::Double,
        ]),
    ) {
        let mut set = grayscale();
        us(&mut set, tags::ROWS, rows);
        us(&mut set, tags::COLUMNS, columns);
        us(&mut set, tags::SAMPLES_PER_PIXEL, samples);
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term.as_str()).unwrap();
        if let Some(by_plane) = planar {
            us(&mut set, tags::PLANAR_CONFIGURATION, by_plane.into());
        }
        us(&mut set, tags::BITS_ALLOCATED, allocated);
        us(&mut set, tags::BITS_STORED, stored);
        us(&mut set, tags::HIGH_BIT, high_bit);
        us(&mut set, tags::PIXEL_REPRESENTATION, (sample_type == SampleType::Signed).into());
        match sample_type {
            SampleType::Float => put(&mut set, tags::FLOAT_PIXEL_DATA, Vr::Of, b""),
            SampleType::Double => put(&mut set, tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od, b""),
            _ => {}
        }

        let planar = planar.map(|by_plane| if by_plane {
            PlanarConfiguration::ColorByPlane
        } else {
            PlanarConfiguration::ColorByPixel
        });
        let start = describe(&if start_with_color { color() } else { grayscale() });
        // In the order the attributes are read in, for the first error to be the same.
        let built = start
            .with_samples(samples, term, planar)
            .and_then(|pixels| pixels.with_size(rows, columns))
            .and_then(|pixels| pixels.with_cell(allocated, stored, high_bit, sample_type));
        prop_assert_eq!(built, PixelDescription::of(&set));
    }
}

/// The number of frames is kept, so each function can make all of them together too large.
// Covers: REQ-CODEC-0001, REQ-CODEC-0004
#[test]
fn a_description_built_is_not_too_large() {
    let mut set = grayscale();
    put(&mut set, tags::NUMBER_OF_FRAMES, Vr::Is, b"2147483647");
    let many = describe(&set);
    let too_large = |result: Result<PixelDescription, PixelDescriptionError>| {
        matches!(result, Err(PixelDescriptionError::TooLarge { number_of_frames, .. })
            if number_of_frames == 2_147_483_647)
    };
    assert!(too_large(many.clone().with_size(u16::MAX, u16::MAX)));
    let large = many.with_size(20_000, 20_000).unwrap();
    let other = PhotometricInterpretation::Other("SPECTRUM".to_owned());
    let by_pixel = Some(PlanarConfiguration::ColorByPixel);
    assert!(too_large(large.clone().with_samples(3, other, by_pixel)));
    assert!(too_large(large.clone().with_cell(
        32,
        32,
        31,
        SampleType::Unsigned
    )));
    assert_eq!(large.number_of_frames(), 2_147_483_647);
}
