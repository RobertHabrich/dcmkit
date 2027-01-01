use crate::codecs::{AttributeError, PixelDescription, PixelDescriptionError};
use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::encoding::ByteOrder;
use crate::object::{ByteRange, DataElement, Dataset, DeferredValue, Value, ValueError};

const NUMBER_OF_FRAMES: Tag = tags::NUMBER_OF_FRAMES;

/// A data set of a 4 by 4 gray image, without a Number of Frames.
fn image() -> Dataset<'static> {
    let mut dataset = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1u16),
        (tags::ROWS, 4),
        (tags::COLUMNS, 4),
        (tags::BITS_ALLOCATED, 16),
        (tags::BITS_STORED, 16),
        (tags::HIGH_BIT, 15),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        dataset.insert(DataElement::bytes(
            tag,
            Vr::Us,
            value.to_le_bytes().to_vec(),
        ));
    }
    dataset.insert(DataElement::bytes(
        tags::PHOTOMETRIC_INTERPRETATION,
        Vr::Cs,
        &b"MONOCHROME2 "[..],
    ));
    dataset
}

/// The Number of Frames of the image with this element alone, 1 without one.
fn frames(element: DataElement<'static>) -> Result<u32, PixelDescriptionError> {
    let mut dataset = image();
    dataset.insert(element);
    PixelDescription::of(&dataset).map(|description| description.number_of_frames())
}

fn with(vr: Vr, value: &[u8]) -> Result<u32, PixelDescriptionError> {
    frames(DataElement::bytes(NUMBER_OF_FRAMES, vr, value.to_vec()))
}

fn unreadable(source: ValueError) -> PixelDescriptionError {
    PixelDescriptionError::Value {
        tag: NUMBER_OF_FRAMES,
        source: AttributeError::Unreadable(source),
    }
}

fn not_is(actual: Vr) -> PixelDescriptionError {
    unreadable(ValueError::VrMismatch {
        expected: &[Vr::Is],
        actual,
    })
}

#[test]
fn a_number_of_frames_is_read_or_one() {
    // Covers: REQ-CODEC-0001
    assert_eq!(
        PixelDescription::of(&image()).map(|d| d.number_of_frames()),
        Ok(1)
    );
    for (value, expected) in [
        (&b"3 "[..], 3),
        (b" +3 ", 3),
        (b"12\0", 12),
        (b"2147483647", i32::MAX as u32),
    ] {
        assert_eq!(with(Vr::Is, value), Ok(expected), "{value:?}");
    }
}

#[test]
fn a_number_of_frames_without_a_value_is_one() {
    // Covers: REQ-CODEC-0001
    for vr in [
        Vr::Is,
        Vr::Un,
        Vr::Us,
        Vr::Ob,
        Vr::Ui,
        Vr::Lo,
        Vr::Ds,
        Vr::Ul,
    ] {
        assert_eq!(with(vr, b""), Ok(1), "{vr:?}");
    }
    for value in [&b" "[..], b"\0", b"\0\0", b" \0", b"\0 "] {
        // Padding only is no value where the VR is padded, or lenient about it.
        for vr in [Vr::Is, Vr::Lo, Vr::Ds, Vr::Ui] {
            assert_eq!(with(vr, value), Ok(1), "{vr:?} {value:?}");
        }
        // Where the field is no character string the library pads, it is a value of the wrong VR.
        for vr in [Vr::Un, Vr::Us, Vr::Ob, Vr::Ul] {
            assert_eq!(with(vr, value), Err(not_is(vr)), "{vr:?} {value:?}");
        }
    }
}

#[test]
fn a_damaged_number_of_frames_is_an_error() {
    // Covers: REQ-CODEC-0001
    let parse = |source| {
        unreadable(ValueError::Parse {
            index: 0,
            vr: Vr::Is,
            source,
        })
    };
    let not_allowed = |value| PixelDescriptionError::Value {
        tag: NUMBER_OF_FRAMES,
        source: AttributeError::NotAllowed { value },
    };
    let several = |count| PixelDescriptionError::Value {
        tag: NUMBER_OF_FRAMES,
        source: AttributeError::SeveralValues { count },
    };
    for (value, number) in [(&b"0 "[..], 0), (b"-1", -1), (b"-2147483648", i32::MIN)] {
        assert_eq!(with(Vr::Is, value), Err(not_allowed(number)), "{value:?}");
    }
    for (value, count) in [(&b"3\\4 "[..], 2), (b"3\\", 2), (b"\\2", 2), (b"\\\\", 3)] {
        assert_eq!(with(Vr::Is, value), Err(several(count)), "{value:?}");
    }
    assert_eq!(
        with(Vr::Is, b"3.0 "),
        Err(parse(crate::object::TextError::InvalidCharacter {
            offset: 1
        }))
    );
    assert_eq!(
        with(Vr::Is, b"2147483648"),
        Err(parse(crate::object::TextError::OutOfRange))
    );
    assert_eq!(
        with(Vr::Is, b"\xFF "),
        Err(unreadable(ValueError::InvalidEncoding {
            index: 0,
            offset: 0
        }))
    );
    assert_eq!(with(Vr::Us, b"\x03\0"), Err(not_is(Vr::Us)));
    assert_eq!(with(Vr::Un, b"3 "), Err(not_is(Vr::Un)));
    assert_eq!(
        with(Vr::Is, b"0 ").unwrap_err().to_string(),
        "Number of Frames (0028,0008) is not valid: 0 is not a value it can have"
    );
    assert_eq!(
        with(Vr::Is, b"3\\4").unwrap_err().to_string(),
        "Number of Frames (0028,0008) is not valid: it has 2 values, not one"
    );
}

#[test]
fn what_was_not_read_is_not_one() {
    // Covers: REQ-CODEC-0001
    let range = ByteRange {
        offset: 0,
        length: 8,
    };
    let deferred = Value::Deferred(DeferredValue::new(range, ByteOrder::LittleEndian));
    let element = DataElement::new(NUMBER_OF_FRAMES, Vr::Is, deferred);
    let unread = PixelDescriptionError::Unread {
        tag: NUMBER_OF_FRAMES,
    };
    assert_eq!(frames(element), Err(unread.clone()));
    assert_eq!(
        unread.to_string(),
        "Number of Frames (0028,0008) was not read"
    );

    let mut dataset = image();
    dataset.set_unread_from(Some(NUMBER_OF_FRAMES));
    assert_eq!(
        PixelDescription::of(&dataset).map(|d| d.number_of_frames()),
        Err(unread)
    );
    dataset.set_unread_from(Some(tags::PIXEL_DATA));
    assert_eq!(
        PixelDescription::of(&dataset).map(|d| d.number_of_frames()),
        Ok(1)
    );
}
