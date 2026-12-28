//! `to_rgb` (REQ-CODEC-0006, PS3.3 §C.7.6.3.1.2).

use std::borrow::Cow;

use dcmkit::codecs::{
    ColorError, PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleError,
    SampleType, to_rgb,
};
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;

/// Bits Allocated, Bits Stored and High Bit of whole bytes.
const BYTES: [u16; 3] = [8, 8, 7];

/// An image of one row of three samples per pixel, or one for grayscale.
fn image(
    term: &str,
    planar: u16,
    columns: usize,
    [allocated, stored, high]: [u16; 3],
) -> Dataset<'static> {
    let mut set = Dataset::new();
    let gray = term.starts_with("MONOCHROME") || term.starts_with("PALETTE");
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, if gray { 1 } else { 3 }),
        (tags::PLANAR_CONFIGURATION, planar),
        (tags::ROWS, 1),
        (tags::COLUMNS, u16::try_from(columns).unwrap()),
        (tags::BITS_ALLOCATED, allocated),
        (tags::BITS_STORED, stored),
        (tags::HIGH_BIT, high),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    set
}

fn describe(term: &str, planar: u16, columns: usize, bits: [u16; 3]) -> PixelDescription {
    PixelDescription::of(&image(term, planar, columns, bits)).unwrap()
}

/// The equations of PS3.3 §C.7.6.3.1.2 as they are printed, for samples of `stored` bits, rounded and
/// limited to the range.
fn ybr([red, green, blue]: [u32; 3], stored: u16) -> [u32; 3] {
    let [red, green, blue] = [red, green, blue].map(f64::from);
    let half = f64::from(1_u32 << (stored - 1));
    let exact = [
        0.2990 * red + 0.5870 * green + 0.1140 * blue,
        -0.1687 * red - 0.3313 * green + 0.5000 * blue + half,
        0.5000 * red - 0.4187 * green - 0.0813 * blue + half,
    ];
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "in the range of the samples"
    )]
    exact.map(|sample| sample.round().clamp(0.0, 2.0 * half - 1.0) as u32)
}

/// The colors at the corners of the cube, by the equations of the standard.
// Covers: REQ-CODEC-0006
#[test]
fn the_colors_of_the_standard_come_back() {
    let colors = [
        ([0, 0, 0], [0, 128, 128]),
        ([255, 255, 255], [255, 128, 128]),
        ([255, 0, 0], [76, 85, 255]),
        ([0, 255, 0], [150, 44, 21]),
        ([0, 0, 255], [29, 255, 107]),
        ([128, 128, 128], [128, 128, 128]),
    ];
    let description = describe("YBR_FULL", 0, colors.len(), BYTES);
    let mut frame = Vec::new();
    for (rgb, expected) in colors {
        assert_eq!(ybr(rgb, 8), expected);
        frame.extend(expected.map(|sample| u8::try_from(sample).unwrap()));
    }
    let (data, of_rgb) = to_rgb(&frame, &description).unwrap();
    for (rgb, (data, _)) in data.chunks(3).zip(colors) {
        for (is, color) in rgb.iter().zip(data) {
            assert!(u32::from(*is).abs_diff(color) <= 1, "{rgb:?} {data:?}");
        }
    }
    assert_eq!(of_rgb, describe("RGB", 0, colors.len(), BYTES));

    // Beyond the colors there are, each is limited.
    let (data, _) = to_rgb(
        &[255, 255, 255, 0, 0, 0],
        &describe("YBR_FULL", 0, 2, BYTES),
    )
    .unwrap();
    assert_eq!(*data, [255, 121, 255, 0, 135, 0]);
}

// Covers: REQ-CODEC-0006
#[test]
fn planes_and_shared_chrominance_are_read() {
    let by_pixel = [10, 90, 200, 20, 90, 200, 30, 140, 50, 40, 140, 50];
    let expected = to_rgb(&by_pixel, &describe("YBR_FULL", 0, 4, BYTES)).unwrap();
    let by_plane = [10, 20, 30, 40, 90, 90, 140, 140, 200, 200, 50, 50];
    let planes = to_rgb(&by_plane, &describe("YBR_FULL", 1, 4, BYTES)).unwrap();
    assert_eq!(planes, expected);
    let shared = [10, 20, 90, 200, 30, 40, 140, 50];
    let shared = to_rgb(&shared, &describe("YBR_FULL_422", 0, 4, BYTES)).unwrap();
    assert_eq!(shared, expected);
    let planar = expected.1.planar_configuration();
    assert_eq!(planar, Some(PlanarConfiguration::ColorByPixel));
}

/// The sample keeps its place in the cell, and what else is in it does not count.
// Covers: REQ-CODEC-0006
#[test]
fn cells_stay_as_they_are() {
    let pixel = [1000_u32, 1500, 3000];
    let twelve = |bits: [u16; 3], noise: u32| {
        let shift = bits[2] + 1 - bits[1];
        let bytes = usize::from(bits[0] / 8);
        let cells = pixel.map(|sample| (sample << shift | noise).to_le_bytes());
        let frame: Vec<u8> = cells
            .iter()
            .flat_map(|cell| cell[..bytes].to_vec())
            .collect();
        let (data, description) = to_rgb(&frame, &describe("YBR_FULL", 0, 1, bits)).unwrap();
        assert_eq!(description, describe("RGB", 0, 1, bits));
        let cells = data.chunks(bytes).map(|cell| {
            let cell = cell.iter().rev();
            cell.fold(0, |all, byte| all << 8 | u32::from(*byte))
        });
        cells
            .map(|cell| cell >> shift | (cell & ((1 << shift) - 1)) << 20)
            .collect::<Vec<_>>()
    };
    // 1000 + 1.402 · 952, 1000 + 0.3441 · 548 - 0.7141 · 952, 1000 - 1.772 · 548 - 0.1.
    let expected = [2335, 509, 29];
    assert_eq!(twelve([16, 12, 11], 0xF000), expected);
    assert_eq!(twelve([16, 12, 15], 0x000F), expected);
    assert_eq!(twelve([16, 12, 13], 0xC003), expected);
    assert_eq!(twelve([24, 12, 11], 0x00F0_F000), expected);
    assert_eq!(twelve([32, 12, 31], 0x000F_FFFF), expected);
    assert_eq!(twelve([32, 12, 21], 0xFFC0_03FF), expected);
}

// Covers: REQ-CODEC-0006
#[test]
fn rgb_is_borrowed_and_checked() {
    let frame = [1, 2, 3, 4, 5, 6];
    for description in [describe("RGB", 0, 2, BYTES), describe("RGB", 1, 2, BYTES)] {
        let (data, same) = to_rgb(&frame, &description).unwrap();
        assert!(matches!(data, Cow::Borrowed(_)));
        assert_eq!((&*data, same), (&frame[..], description.clone()));
    }
    for term in ["RGB", "YBR_FULL"] {
        let expected = ColorError::Samples(SampleError::WrongLength {
            expected: 6,
            actual: 5,
        });
        let result = to_rgb(&frame[..5], &describe(term, 0, 2, BYTES));
        assert_eq!(result, Err(expected));
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn what_cannot_be_converted_is_an_error() {
    for term in [
        "MONOCHROME2",
        "PALETTE COLOR",
        "YBR_ICT",
        "YBR_RCT",
        "YBR_PARTIAL_422",
        "MINE",
    ] {
        let error = to_rgb(&[0; 6], &describe(term, 0, 2, BYTES)).unwrap_err();
        let expected = ColorError::PhotometricInterpretation {
            photometric_interpretation: PhotometricInterpretation::from_code(term),
        };
        assert_eq!(error, expected);
        let text = format!("Photometric Interpretation (0028,0004) {term} is not converted to RGB");
        assert_eq!(error.to_string(), text);
    }
    let planar = to_rgb(&[0; 4], &describe("YBR_FULL_422", 1, 2, BYTES));
    let expected = SampleError::SharedByPlane {
        photometric_interpretation: PhotometricInterpretation::YbrFull422,
    };
    assert_eq!(planar, Err(ColorError::Samples(expected)));

    let mut signed = image("YBR_FULL", 0, 2, BYTES);
    signed.set_u16s(tags::PIXEL_REPRESENTATION, &[1]).unwrap();
    let signed = PixelDescription::of(&signed).unwrap();
    let error = to_rgb(&[0; 6], &signed).unwrap_err();
    let expected = ColorError::Cell {
        sample_type: SampleType::Signed,
        bits_allocated: 8,
        bits_stored: 8,
    };
    assert_eq!(error, expected);
    let text = "YCbCr is converted to RGB for unsigned integers of up to 16 bits in cells of whole \
                bytes; here, a cell of 8 bits has one signed integer of 8 bits";
    assert_eq!(error.to_string(), text);
    for (bits, len) in [([32, 17, 16], 24), ([64, 64, 63], 48), ([1, 1, 0], 1)] {
        let frame = vec![0; len];
        let result = to_rgb(&frame, &describe("YBR_FULL", 0, 2, bits));
        let expected = ColorError::Cell {
            sample_type: SampleType::Unsigned,
            bits_allocated: bits[0],
            bits_stored: bits[1],
        };
        assert_eq!(result, Err(expected));
    }
}

proptest! {
    #![proptest_config(proptest_config(512, 8))]

    /// A sample of YCbCr is off by up to a half, which the inverse makes up to 0.5 · (1 + 1.772), and
    /// that is rounded: 1.886 at most, so 1.
    // Covers: REQ-CODEC-0006
    #[test]
    fn rgb_comes_back_from_ycbcr(
        pixels in vec(any::<[u16; 3]>(), 1..40),
        (stored, high) in (2_u16..=16).prop_flat_map(|stored| (Just(stored), stored - 1..16)),
    ) {
        let bits = [16, stored, high];
        let pixels: Vec<[u32; 3]> = pixels
            .iter()
            .map(|pixel| pixel.map(|sample| u32::from(sample >> (16 - stored))))
            .collect();
        let shift = high + 1 - stored;
        let cell = |sample: u32| u16::try_from(sample << shift).unwrap().to_le_bytes();
        let frame: Vec<u8> = pixels.iter().flat_map(|pixel| ybr(*pixel, stored)).flat_map(cell).collect();
        let (data, _) = to_rgb(&frame, &describe("YBR_FULL", 0, pixels.len(), bits)).unwrap();
        for (cell, expected) in data.as_chunks::<2>().0.iter().zip(pixels.iter().flatten()) {
            let cell = u16::from_le_bytes(*cell);
            prop_assert_eq!(cell & ((1 << shift) - 1), 0);
            prop_assert!(u32::from(cell >> shift).abs_diff(*expected) <= 1);
        }
    }
}
