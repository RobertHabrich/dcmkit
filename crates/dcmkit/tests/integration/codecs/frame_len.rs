//! The size of a native frame (REQ-CODEC-0001): against known sizes, and against a frame put
//! together bit by bit.

use dcmkit::codecs::{PhotometricInterpretation, PixelDescription, PixelDescriptionError};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;
use dcmkit_test_support::proptest_config;
use proptest::prelude::*;
use proptest::sample::select;

/// An image of `frames` frames, whose `bits` are all stored.
fn image(
    term: &str,
    samples: u16,
    (rows, columns): (u16, u16),
    bits: u16,
    frames: i32,
) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_u16s(tags::SAMPLES_PER_PIXEL, &[samples]).unwrap();
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set.set_u16s(tags::PLANAR_CONFIGURATION, &[0]).unwrap();
    set.set_integers(tags::NUMBER_OF_FRAMES, &[frames]).unwrap();
    set.set_u16s(tags::ROWS, &[rows]).unwrap();
    set.set_u16s(tags::COLUMNS, &[columns]).unwrap();
    set.set_u16s(tags::BITS_ALLOCATED, &[bits]).unwrap();
    set.set_u16s(tags::BITS_STORED, &[bits]).unwrap();
    set.set_u16s(tags::HIGH_BIT, &[bits - 1]).unwrap();
    set.set_u16s(tags::PIXEL_REPRESENTATION, &[0]).unwrap();
    set
}

fn frame_len(
    term: &str,
    samples: u16,
    size: (u16, u16),
    bits: u16,
) -> Result<u64, PixelDescriptionError> {
    PixelDescription::of(&image(term, samples, size, bits, 1))
        .expect("a description")
        .frame_len()
}

// Covers: REQ-CODEC-0001
#[test]
fn frames_of_known_size() {
    assert_eq!(frame_len("MONOCHROME2", 1, (512, 256), 16), Ok(262_144));
    assert_eq!(
        frame_len("PALETTE COLOR", 1, (3, 5), 8),
        Ok(15),
        "not padded"
    );
    assert_eq!(frame_len("RGB", 3, (3, 5), 8), Ok(45));
    assert_eq!(frame_len("CMYK", 4, (3, 5), 8), Ok(60));
    assert_eq!(frame_len("SPECTRUM", 7, (3, 5), 24), Ok(315));
    // 1 bit per pixel, eight to a byte, up to the next whole one (PS3.5 §8.1.1).
    assert_eq!(frame_len("MONOCHROME2", 1, (2, 8), 1), Ok(2));
    assert_eq!(frame_len("MONOCHROME2", 1, (3, 5), 1), Ok(2));
    assert_eq!(frame_len("MONOCHROME2", 1, (1, 1), 1), Ok(1));
}

/// The formula of PS3.3 §C.7.6.3.1.2, two samples per pixel, for the 4:2:2 interpretations; three
/// for the transformations of JPEG 2000.
// Covers: REQ-CODEC-0001
#[test]
fn shared_chrominance_samples_count_once() {
    let size = (480, 640);
    for (term, samples) in [
        ("YBR_FULL", 3),
        ("YBR_FULL_422", 2),
        ("YBR_PARTIAL_422", 2),
        ("YBR_ICT", 3),
        ("YBR_RCT", 3),
        ("XYB", 3),
    ] {
        assert_eq!(
            frame_len(term, 3, size, 8),
            Ok(480 * 640 * samples),
            "{term}"
        );
        assert_eq!(frame_len(term, 3, size, 16), Ok(480 * 640 * samples * 2));
    }
    // Rows of any number: the samples are shared within a row only.
    assert_eq!(frame_len("YBR_FULL_422", 3, (3, 4), 8), Ok(24));
}

/// A description a compressed image can have, and a native one cannot.
// Covers: REQ-CODEC-0001
#[test]
fn an_image_without_a_native_form_has_a_description_and_no_size() {
    for (term, columns, photometric_interpretation) in [
        ("YBR_FULL_422", 5, PhotometricInterpretation::YbrFull422),
        (
            "YBR_PARTIAL_422",
            5,
            PhotometricInterpretation::YbrPartial422,
        ),
        (
            "YBR_PARTIAL_420",
            5,
            PhotometricInterpretation::YbrPartial420,
        ),
        (
            "YBR_PARTIAL_420",
            6,
            PhotometricInterpretation::YbrPartial420,
        ),
    ] {
        assert_eq!(
            frame_len(term, 3, (4, columns), 8),
            Err(PixelDescriptionError::NoNativeSize {
                photometric_interpretation,
                columns
            })
        );
    }
}

/// The largest frame the attributes can describe fits; the frames together have to as well.
// Covers: REQ-CODEC-0001
#[test]
fn frames_too_large_together_are_an_error() {
    let max = u16::MAX;
    let largest = |frames| PixelDescription::of(&image("SPECTRUM", max, (max, max), 65528, frames));
    let bits = u128::from(max).pow(3) * 65528;
    assert!(bits < 1 << 64 && 2 * bits > 1 << 64);
    assert_eq!(
        largest(1).unwrap().frame_len(),
        Ok(u64::try_from(bits / 8).unwrap())
    );
    assert_eq!(
        largest(2),
        Err(PixelDescriptionError::TooLarge {
            rows: max,
            columns: max,
            samples_per_pixel: max,
            bits_allocated: 65528,
            number_of_frames: 2,
        })
    );

    // 2^64 bits, one more than fits: 2^15 by 2^15 pixels of 2^9 samples of 2^5 bits, 2^20 times.
    let columns =
        |columns| PixelDescription::of(&image("SPECTRUM", 1 << 9, (1 << 15, columns), 32, 1 << 20));
    assert!(columns((1 << 15) - 1).is_ok());
    assert!(matches!(
        columns(1 << 15),
        Err(PixelDescriptionError::TooLarge { .. })
    ));
}

/// The bytes of native pixel data, put together as PS3.5 §8.2 says: the bits of each cell, the
/// least significant first, into the lowest free bit of the last byte.
#[derive(Default)]
struct Native {
    bytes: Vec<u8>,
    bits: usize,
}

impl Native {
    fn cell(&mut self, bits_allocated: u16) {
        for _ in 0..bits_allocated {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().expect("pushed") |= 1 << (self.bits % 8);
            self.bits += 1;
        }
    }

    /// One frame: Y, Y, CB, CR for two pixels of a row where they share, else every sample of
    /// every pixel (PS3.3 §C.7.6.3.1.2).
    fn frame(&mut self, term: &str, samples: u16, (rows, columns): (u16, u16), bits: u16) {
        for _ in 0..rows {
            let mut column = 0;
            while column < columns {
                let (cells, pixels) = if term.ends_with("_422") {
                    (4, 2)
                } else {
                    (samples, 1)
                };
                for _ in 0..cells {
                    self.cell(bits);
                }
                column += pixels;
            }
        }
    }
}

proptest! {
    #![proptest_config(proptest_config(500, 4))]

    // Covers: REQ-CODEC-0001
    #[test]
    fn a_frame_has_the_size_of_its_cells_put_together(
        (term, samples) in select(vec![
            ("MONOCHROME1", 1),
            ("MONOCHROME2", 1),
            ("PALETTE COLOR", 1),
            ("RGB", 3),
            ("HSV", 3),
            ("ARGB", 4),
            ("CMYK", 4),
            ("YBR_FULL", 3),
            ("YBR_FULL_422", 3),
            ("YBR_PARTIAL_422", 3),
            ("YBR_ICT", 3),
            ("YBR_RCT", 3),
            ("XYB", 3),
            ("SPECTRUM", 1),
            ("SPECTRUM", 2),
            ("SPECTRUM", 6),
        ]),
        rows in 1_u16..14,
        columns in 1_u16..14,
        bits in select(vec![1_u16, 1, 8, 16, 24, 32, 40, 64]),
        frames in 1_u16..5,
    ) {
        let columns = if term.ends_with("_422") { columns * 2 } else { columns };
        let size = (rows, columns);
        let pixels = PixelDescription::of(&image(term, samples, size, bits, i32::from(frames)))
            .expect("a description");
        let length = usize::try_from(pixels.frame_len().expect("a size")).expect("small");

        let mut native = Native::default();
        native.frame(term, samples, size, bits);
        prop_assert_eq!(length, native.bytes.len());

        // Several frames follow each other without a gap: at whole frames only if one fills its
        // last byte (PS3.5 §8.1.1).
        let one = native.bits;
        for _ in 1..frames {
            native.frame(term, samples, size, bits);
        }
        let together = length * usize::from(frames);
        prop_assert!(native.bytes.len() <= together);
        if one.is_multiple_of(8) {
            prop_assert_eq!(native.bytes.len(), together);
        }
    }
}
