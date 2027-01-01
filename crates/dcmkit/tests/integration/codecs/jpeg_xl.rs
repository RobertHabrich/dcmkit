//! The decoder of JPEG XL (REQ-CODEC-0009), on files that `cjxl` and `jxl_from_tree` of libjxl made from
//! images that `jpeg_xl_files/make.py` computes, and this computes again to compare with. What each file is
//! for is in `jpeg_xl_files/README.md`.
//!
//! Under Miri, `jxl` takes minutes, so only a few small images are decoded there.

use std::path::Path;

use dcmkit::codecs::{
    CodecError, CodecRegistry, Contradiction, DecodeLimits, DecodeRequest, Decoder, FrameSamples,
    ImageFrames, JpegDecoder, JpegXlDecoder, JpegXlError, PhotometricInterpretation,
    PixelDescription, PlanarConfiguration, SampleType, Transcoder, to_rgb,
};
use dcmkit::core::Tag;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
use dcmkit_test_support::proptest_config;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::jpeg::{Outcome, decode_as, image};

const LOSSLESS: &str = uids::JPEGXL_LOSSLESS;
const OF_JPEG: &str = uids::JPEGXLJPEG_RECOMPRESSION;
const ANY: &str = uids::JPEGXL;

/// The size of the images that are not said to have another.
const COLUMNS: u16 = 24;
const ROWS: u16 = 18;

/// The file `name`.jxl.
pub(super) fn file(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/integration/codecs/jpeg_xl_files")
        .join(format!("{name}.jxl"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn decode(uid: &str, set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    decode_as(uid, JpegXlDecoder::new(), set, stream)
}

/// The frame of a file, and that nothing is wrong with it.
fn decoded(uid: &str, set: &Dataset<'static>, name: &str) -> (Vec<u8>, PixelDescription) {
    let (data, description, found) =
        decode(uid, set, &file(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(found, [], "{name}");
    (data, description)
}

/// The error of the codec, and whether it is `Malformed`.
fn error(result: Outcome) -> (JpegXlError, bool) {
    let (detail, malformed) = match result {
        Err(CodecError::Malformed(detail)) => (detail, true),
        Err(CodecError::Unsupported(detail)) => (detail, false),
        other => panic!("{other:?}"),
    };
    let detail = detail.downcast_ref::<JpegXlError>();
    (detail.expect("the codec's own").clone(), malformed)
}

fn unsupported(set: &Dataset<'static>, name: &str) -> JpegXlError {
    let (error, malformed) = error(decode(LOSSLESS, set, &file(name)));
    assert!(!malformed, "{name}: {error:?}");
    error
}

/// The attributes of an image of `bits` bits a sample, in the smallest cells of 1 bit or whole bytes.
fn of_bits(samples: u16, size: (u16, u16), bits: u16) -> Dataset<'static> {
    let allocated = if bits == 1 {
        1
    } else {
        bits.next_multiple_of(8)
    };
    image(samples, size, allocated, bits)
}

fn with(mut set: Dataset<'static>, numbers: &[(Tag, u16)]) -> Dataset<'static> {
    for (tag, number) in numbers {
        set.set_u16s(*tag, &[*number]).unwrap();
    }
    set
}

fn signed(set: Dataset<'static>) -> Dataset<'static> {
    with(set, &[(tags::PIXEL_REPRESENTATION, 1)])
}

fn labelled(mut set: Dataset<'static>, term: &'static str) -> Dataset<'static> {
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set
}

/// As `make.py` has it.
fn rough([x, y, c]: [u32; 3], bits: u16) -> i64 {
    i64::from((x * x * 2311 + y * y * 1409 + x * y * 977 + c * 12289 + 77) % (1 << bits))
}

/// As `make.py` has it.
fn smooth([x, y, c]: [u32; 3], bits: u16) -> i64 {
    i64::from((40 + x * 5 + y * 3 + c * 20) * ((1 << bits) - 1) / 255)
}

/// The samples of the image that `sample` computes, color by pixel.
fn samples_of(sample: fn([u32; 3], u16) -> i64, colors: u32, bits: u16) -> Vec<i64> {
    let pixels = (0..ROWS.into()).flat_map(|y| (0..COLUMNS.into()).map(move |x| (x, y)));
    pixels
        .flat_map(|(x, y)| (0..colors).map(move |c| sample([x, y, c], bits)))
        .collect()
}

fn read(data: &[u8], description: &PixelDescription) -> Vec<i64> {
    let samples = FrameSamples::of(data, description).unwrap();
    samples.to_vec(PlanarConfiguration::ColorByPixel).unwrap()
}

/// Of an image of 600 by 600 pixels, which is decoded in several groups: how many there are is no matter to
/// the limit on frames, in one pass or in several.
// Covers: REQ-CODEC-0009
#[test]
fn an_image_of_several_groups_is_one_frame() {
    if cfg!(miri) {
        return;
    }
    let pixels = (0..600_i64).flat_map(|y| (0..600_i64).map(move |x| (x, y)));
    let expected: Vec<i64> = pixels
        .flat_map(|(x, y)| (0..3).map(move |c| 20 + (x + 2 * y) / 9 + c * 10))
        .collect();
    let set = of_bits(3, (600, 600), 8);
    let (data, description) = decoded(LOSSLESS, &set, "rgb-8-600");
    assert_eq!(read(&data, &description), expected);
    let set = labelled(set, "XYB");
    let (data, description) = decoded(ANY, &set, "rgb-8-600-xyb-progressive");
    let off = distance(&read(&data, &description), &expected);
    assert!(off <= 6, "{off}");
}

/// How far the samples are from `expected` at most.
fn distance(samples: &[i64], expected: &[i64]) -> i64 {
    assert_eq!(samples.len(), expected.len());
    let both = samples.iter().zip(expected);
    both.map(|(one, other)| (one - other).abs()).max().unwrap()
}

/// How far they are from it on average.
fn mean_distance(samples: &[i64], expected: &[i64]) -> i64 {
    assert_eq!(samples.len(), expected.len());
    let both = samples.iter().zip(expected);
    let sum: i64 = both.map(|(one, other)| (one - other).abs()).sum();
    sum / i64::try_from(samples.len()).unwrap()
}

// Covers: REQ-CODEC-0009
#[test]
fn a_lossless_image_has_the_samples_it_was_made_from() {
    for (name, colors, bits) in [
        ("gray-1", 1, 1),
        ("gray-2", 1, 2),
        ("gray-5", 1, 5),
        ("gray-8", 1, 8),
        ("gray-8-in-container", 1, 8),
        ("gray-10", 1, 10),
        ("gray-12", 1, 12),
        ("gray-16", 1, 16),
        ("gray-16-responsive", 1, 16),
        ("rgb-8", 3, 8),
        ("rgb-12", 3, 12),
        ("rgb-16", 3, 16),
        ("rgb-8-profile", 3, 8),
    ] {
        if cfg!(miri) && name != "gray-2" {
            continue;
        }
        let set = of_bits(colors, (ROWS, COLUMNS), bits);
        for uid in [LOSSLESS, ANY] {
            let (data, description) = decoded(uid, &set, name);
            assert_eq!(description, PixelDescription::of(&set).unwrap(), "{name}");
            let expected = samples_of(rough, colors.into(), bits);
            assert_eq!(read(&data, &description), expected, "{name}");
        }
    }
}

/// The size of the images with every number of `bits` bits, and the first of them if they are signed.
fn all_of(bits: u16) -> ((u16, u16), i64) {
    let columns = 1 << bits.min(8);
    ((1 << (bits - bits.min(8)), columns), -(1 << (bits - 1)))
}

/// Every number of 1 to 16 bits, signed and unsigned, in a codestream that has them as they are, for a data
/// set that says so and for one that says otherwise.
// Covers: REQ-CODEC-0009
#[test]
fn every_number_of_up_to_16_bits_is_exact() {
    for bits in 1..=16 {
        if cfg!(miri) && bits != 3 {
            continue;
        }
        let (size, least) = all_of(bits);
        let unsigned_set = of_bits(1, size, bits);
        let signed_set = signed(unsigned_set.clone());
        let count = 1_i64 << bits;
        let as_signed = |number: i64| {
            if number < -least {
                number
            } else {
                number - count
            }
        };
        let (by_bits, negative): (Vec<i64>, Vec<i64>) = (
            (0..count).map(as_signed).collect(),
            (least..-least).collect(),
        );
        let of_signed = |declared, codestream| {
            vec![Contradiction::Signed {
                declared,
                codestream,
            }]
        };
        for (name, set, expected, sample_type, expected_found) in [
            (
                format!("all-unsigned-{bits}"),
                &unsigned_set,
                (0..count).collect(),
                SampleType::Unsigned,
                vec![],
            ),
            (
                format!("all-unsigned-{bits}"),
                &signed_set,
                by_bits,
                SampleType::Signed,
                of_signed(SampleType::Signed, false),
            ),
            (
                format!("all-signed-{bits}"),
                &signed_set,
                negative.clone(),
                SampleType::Signed,
                vec![],
            ),
            (
                format!("all-signed-{bits}"),
                &unsigned_set,
                negative,
                SampleType::Signed,
                of_signed(SampleType::Unsigned, true),
            ),
        ] {
            let (data, description, found) = decode(LOSSLESS, set, &file(&name)).unwrap();
            assert_eq!(description.sample_type(), sample_type, "{name}");
            assert_eq!(read(&data, &description), expected, "{name}");
            assert_eq!(found, expected_found, "{name}");
        }
    }
}

/// The transfer syntax says that there was a loss, and the samples that there was none.
// Covers: REQ-CODEC-0009
#[test]
fn a_lossless_codestream_under_jpeg_recompression_keeps_its_samples() {
    if cfg!(miri) {
        return;
    }
    let (size, least) = all_of(8);
    let set = of_bits(1, size, 8);
    let stream = file("all-signed-8");
    for (set, expected_found) in [
        (signed(set.clone()), vec![]),
        (
            set,
            vec![Contradiction::Signed {
                declared: SampleType::Unsigned,
                codestream: true,
            }],
        ),
    ] {
        let (data, description, found) = decode(OF_JPEG, &set, &stream).unwrap();
        let expected: Vec<i64> = (least..-least).collect();
        assert_eq!(read(&data, &description), expected);
        assert_eq!(found, expected_found);
        let loss = loss_of(OF_JPEG, &set, &stream);
        assert_eq!(loss.as_deref(), Some("ISO_10918_1"));
    }
    // What a loss would explain is none here: -1 of 1 bit is no 0, and no sample is cut.
    let set = of_bits(1, all_of(1).0, 1);
    let (data, description, _) = decode(OF_JPEG, &set, &file("all-signed-1")).unwrap();
    assert_eq!(read(&data, &description), [-1, 0]);
    for (name, set) in [
        ("negative-rgb", signed(of_bits(3, (2, 3), 8))),
        ("range-below", of_bits(1, (1, 2), 8)),
        ("range-both", signed(of_bits(1, (1, 2), 8))),
    ] {
        let (error, _) = error(decode(OF_JPEG, &set, &file(name)));
        assert!(matches!(error, JpegXlError::SampleRange { .. }), "{error}");
    }
}

/// Images of 64 by 64 pixels and 12 bits, at several distances of `cjxl`, each against its source, so that
/// a pixel that is wrapped to the other end fails.
// Covers: REQ-CODEC-0009
#[test]
fn lossy_signed_samples_are_near_what_they_were_made_from() {
    if cfg!(miri) {
        return;
    }
    let pixels = || (0..64_i64).flat_map(|y| (0..64_i64).map(move |x| (x, y)));
    // As `make.py` has it, in halves of a pixel.
    let disc = |inside, outside| -> Vec<i64> {
        let within = |(x, y)| {
            let (x, y): (i64, i64) = (2 * x - 63, 2 * y - 63);
            9 * (x * x + y * y) < 128 * 128
        };
        let pixels = pixels().map(|pixel| if within(pixel) { inside } else { outside });
        pixels.collect()
    };
    let slope: Vec<i64> = pixels().map(|(x, y)| -150 + 20 * x + 12 * y).collect();
    let unsigned_set = of_bits(1, (64, 64), 12);
    let cut = "the codestream has samples far above 2047, which were set to 2047";
    let signed_set = signed(unsigned_set.clone());
    for (quality, most) in [("0.1", 8), ("0.5", 32), ("1", 64), ("2", 128)] {
        for (name, set, expected, expected_found) in [
            (
                "disc",
                &signed_set,
                disc(2047, 0),
                // Where the loss goes past the margin of 64, that is told.
                Vec::from_iter((quality == "2").then(|| Contradiction::Other(cut.to_owned()))),
            ),
            (
                "by-bits",
                &signed_set,
                disc(-900, 700),
                vec![Contradiction::Signed {
                    declared: SampleType::Signed,
                    codestream: false,
                }],
            ),
            ("slope", &signed_set, slope.clone(), vec![]),
        ] {
            let name = format!("signed-{name}-{quality}");
            let (data, description, found) = decode(ANY, set, &file(&name)).unwrap();
            assert_eq!(description.sample_type(), SampleType::Signed, "{name}");
            let off = distance(&read(&data, &description), &expected);
            assert!(off <= most, "{name}: {off}");
            assert_eq!(found, expected_found, "{name}");
        }
        // Declared unsigned, what is below 0 is taken for the loss, and is gone.
        let (data, description) = decoded(ANY, &unsigned_set, &format!("signed-slope-{quality}"));
        assert_eq!(description, PixelDescription::of(&unsigned_set).unwrap());
        let cut: Vec<i64> = slope.iter().map(|sample| (*sample).max(0)).collect();
        assert!(distance(&read(&data, &description), &cut) <= most);
    }
}

/// The samples of 64 by 64 pixels that `sample` computes, color by pixel.
fn squares(colors: i64, sample: impl Fn(i64, i64, i64) -> i64) -> Vec<i64> {
    let at = |at: i64| sample(at / colors % 64, at / colors / 64, at % colors);
    (0..64 * 64 * colors).map(at).collect()
}

/// As `make.py` has it.
fn dark(x: i64, y: i64, _: i64) -> i64 {
    let noise = ((x * 73_856_093) ^ (y * 19_349_663)) % 1009 % 40;
    if (x + y) % 16 < 2 {
        noise + 1200
    } else {
        noise
    }
}

/// Where the loss goes below 0 by 72 to 132 of 4095, as dark images have it at usual distances.
// Covers: REQ-CODEC-0009
#[test]
fn a_dark_lossy_image_stays_unsigned() {
    if cfg!(miri) {
        return;
    }
    let set = of_bits(1, (64, 64), 12);
    let declared = PixelDescription::of(&set).unwrap();
    for (quality, most) in [("1", 15), ("2", 18), ("3", 32)] {
        let (data, description) = decoded(ANY, &set, &format!("dark-12-{quality}"));
        assert_eq!(description, declared);
        let off = mean_distance(&read(&data, &description), &squares(1, dark));
        assert!(off <= most, "{quality}: {off}");
    }
}

/// Of gray on black, below 0 by 22 of 255.
// Covers: REQ-CODEC-0009
#[test]
fn a_dark_recompressed_jpeg_image_stays_unsigned() {
    if cfg!(miri) {
        return;
    }
    let set = of_bits(1, (64, 64), 8);
    let text = |x, y, _| {
        if (x / 2 * 5 + y / 3 * 3) % 7 < 2 {
            90
        } else {
            0
        }
    };
    for (uid, name) in [
        (OF_JPEG, "jpeg-text"),
        (ANY, "jpeg-text"),
        (OF_JPEG, "jpeg-text-no-way-back"),
        (ANY, "jpeg-text-no-way-back"),
    ] {
        let (data, description) = decoded(uid, &set, name);
        assert_eq!(description, PixelDescription::of(&set).unwrap());
        let off = mean_distance(&read(&data, &description), &squares(1, text));
        assert!(off <= 5, "{name}: {off}");
    }
}

/// Of which the decoder gives one as 256 for each pixel, a whole number.
// Covers: REQ-CODEC-0009
#[test]
fn a_white_jpeg_image_is_white_without_its_jpeg_file() {
    if cfg!(miri) {
        return;
    }
    let set = of_bits(1, (64, 64), 8);
    for name in ["jpeg-white", "jpeg-white-no-way-back"] {
        let (data, description) = decoded(OF_JPEG, &set, name);
        assert_eq!(description, PixelDescription::of(&set).unwrap());
        assert!(data.iter().all(|sample| *sample == 255), "{name}");
    }
}

/// The loss goes below 0 by 85 of 255.
// Covers: REQ-CODEC-0009
#[test]
fn saturated_colors_contradict_nothing() {
    if cfg!(miri) {
        return;
    }
    let set = labelled(of_bits(3, (64, 64), 8), "XYB");
    let (data, description) = decoded(ANY, &set, "saturated");
    let expected = squares(3, |x, y, c| 255 * (((x / 8 + y / 8 * 3) >> c) & 1));
    let off = mean_distance(&read(&data, &description), &expected);
    assert!(off <= 5, "{off}");
}

/// Whose frames have one description, though the loss goes below 0 in some only.
// Covers: REQ-CODEC-0009, REQ-CODEC-0011
#[test]
fn frames_of_which_some_go_below_0_are_converted() {
    if cfg!(miri) {
        return;
    }
    let mut set = of_bits(1, (64, 64), 12);
    set.set_str(tags::NUMBER_OF_FRAMES, "3").unwrap();
    let frames = ["dark-12-even", "dark-12-3", "dark-12-even"].map(file);
    let even = |mut stream: Vec<u8>| {
        stream.resize(stream.len().next_multiple_of(2), 0);
        stream
    };
    let pixels = EncapsulatedPixelData::new(vec![], frames.map(even).to_vec());
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let from = TransferSyntax::from_uid(ANY).unwrap();
    let to = TransferSyntax::ExplicitVrLittleEndian;
    let result = Transcoder::default().transcode_dataset(&set, from, to);
    let bytes = result.unwrap().bytes;
    let unsigned = [0x28, 0, 0x03, 0x01, b'U', b'S', 2, 0, 0, 0];
    assert!(bytes.windows(10).any(|element| element == unsigned));
    let (_, pixels) = bytes.split_at(bytes.len() - 3 * 64 * 64 * 2);
    let frames: Vec<&[u8]> = pixels.chunks_exact(64 * 64 * 2).collect();
    assert_eq!(frames[0], frames[2]);
    assert_ne!(frames[0], frames[1]);
}

// Covers: REQ-CODEC-0009
#[test]
fn samples_that_the_precision_cannot_hold_are_an_error() {
    if cfg!(miri) {
        return;
    }
    let of_range = |least, most| JpegXlError::SampleRange {
        least,
        most,
        precision: 8,
    };
    for (name, least, most) in [
        ("range-below", -129, 0),
        ("range-above", 0, 256),
        ("range-both", -1, 128),
    ] {
        let set = of_bits(1, (1, 2), 8);
        for set in [set.clone(), signed(set)] {
            assert_eq!(unsupported(&set, name), of_range(least, most), "{name}");
        }
    }
    let set = of_bits(3, (2, 3), 8);
    for set in [set.clone(), signed(set)] {
        assert_eq!(unsupported(&set, "negative-rgb"), of_range(-5, -5));
    }
}

/// The attributes of the data set do not have to be right about the cells.
// Covers: REQ-CODEC-0009
#[test]
fn the_cells_follow_the_precision_of_the_codestream() {
    if cfg!(miri) {
        return;
    }
    let size = (ROWS, COLUMNS);
    let expected = samples_of(rough, 1, 12);
    for (allocated, stored, high_bit, cell) in [
        // Cells that are larger than they need to be, and one that is too small.
        (16, 16, 15, (16, 12, 11)),
        (32, 12, 11, (32, 12, 11)),
        (8, 8, 7, (16, 12, 11)),
    ] {
        let set = with(
            image(1, size, allocated, stored),
            &[(tags::HIGH_BIT, high_bit)],
        );
        let (data, description, found) = decode(LOSSLESS, &set, &file("gray-12")).unwrap();
        let bits = (
            description.bits_allocated(),
            description.bits_stored(),
            description.high_bit(),
        );
        assert_eq!(bits, cell);
        assert_eq!(read(&data, &description), expected);
        let of_bits = Contradiction::BitsStored {
            declared: stored,
            codestream: 12,
        };
        assert_eq!(found, if stored == 12 { vec![] } else { vec![of_bits] });
    }
    // Single bits in cells of a byte.
    let set = image(1, size, 8, 1);
    let (data, description) = decoded(LOSSLESS, &set, "gray-1");
    assert_eq!(description.bits_allocated(), 8);
    assert_eq!(read(&data, &description), samples_of(rough, 1, 1));
}

fn loss_of(uid: &str, set: &Dataset<'static>, stream: &[u8]) -> Option<String> {
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![stream.to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
    frames.get(0).unwrap().loss().map(str::to_owned)
}

/// Within 4 of 255, at the distance 0.5 of `cjxl`.
// Covers: REQ-CODEC-0009
#[test]
fn a_lossy_image_in_xyb_is_near_what_it_was_made_from_and_says_so() {
    if cfg!(miri) {
        return;
    }
    for (name, colors, bits) in [
        ("gray-8-xyb", 1, 8),
        ("gray-12-xyb", 1, 12),
        ("rgb-8-xyb", 3, 8),
        ("rgb-16-xyb", 3, 16),
        ("rgb-8-xyb-hidden-frames", 3, 8),
    ] {
        let mut set = of_bits(colors, (ROWS, COLUMNS), bits);
        if colors == 3 {
            set = labelled(set, "XYB");
        }
        let (data, description) = decoded(ANY, &set, name);
        let interpretation = match colors {
            1 => PhotometricInterpretation::Monochrome2,
            _ => PhotometricInterpretation::Rgb,
        };
        assert_eq!(*description.photometric_interpretation(), interpretation);
        let expected = samples_of(smooth, colors.into(), bits);
        let off = distance(&read(&data, &description), &expected);
        let unit = ((1 << bits) - 1) / 255;
        assert!(off <= 4 * unit, "{name}: {off}");
        assert!(off > 0, "{name}: there should be a loss");

        let stream = file(name);
        assert_eq!(loss_of(ANY, &set, &stream).as_deref(), Some("ISO_18181_1"));
        assert_eq!(
            loss_of(LOSSLESS, &set, &stream),
            loss_of(ANY, &set, &stream)
        );
        let (_, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        let expected = "the image was compressed with a loss, and its transfer syntax is lossless";
        assert_eq!(found, [Contradiction::Other(expected.to_owned())]);
    }
}

/// `sample` of 8 bits by the curve that `make.py` has in its profile, in sRGB.
fn by_profile(sample: i64) -> i64 {
    #[expect(clippy::cast_precision_loss, reason = "of 8 bits")]
    let sample = sample as f64 / 255.0;
    let middle = f64::from(0x3000) / f64::from(0xFFFF);
    let light = if sample < 0.5 {
        2.0 * sample * middle
    } else {
        middle + (2.0 * sample - 1.0) * (1.0 - middle)
    };
    // IEC 61966-2-1, for what is not nearly black.
    let shown = 255.0 * (1.055 * light.powf(1.0 / 2.4) - 0.055);
    #[expect(clippy::cast_possible_truncation, reason = "of 8 bits")]
    let shown = shown.round() as i64;
    shown
}

/// Whose color space is none that JPEG XL can name.
// Covers: REQ-CODEC-0009
#[test]
fn an_image_in_xyb_with_an_icc_profile_is_in_srgb_and_says_so() {
    if cfg!(miri) {
        return;
    }
    let set = labelled(of_bits(3, (ROWS, COLUMNS), 8), "XYB");
    let (data, description, found) = decode(ANY, &set, &file("rgb-8-xyb-profile")).unwrap();
    let expected: Vec<i64> = samples_of(smooth, 3, 8)
        .into_iter()
        .map(by_profile)
        .collect();
    let off = distance(&read(&data, &description), &expected);
    assert!(off <= 8, "{off}");
    assert!(
        matches!(&found[..], [Contradiction::Other(text)] if text.contains("sRGB")),
        "{found:?}"
    );
}

/// Lossy ones too, where negative samples are kept if there is no ICC profile.
// Covers: REQ-CODEC-0009
#[test]
fn signed_samples_in_xyb_are_taken_by_their_bits_or_refused() {
    if cfg!(miri) {
        return;
    }
    let set = signed(of_bits(1, (ROWS, COLUMNS), 8));
    let (data, description, found) = decode(ANY, &set, &file("gray-8-xyb")).unwrap();
    assert_eq!(description.sample_type(), SampleType::Signed);
    let expected: Vec<i64> = samples_of(smooth, 1, 8);
    let by_bits = read(&data, &description).into_iter();
    let by_bits: Vec<i64> = by_bits.map(|sample| sample & 0xFF).collect();
    assert!(distance(&by_bits, &expected) <= 4);
    assert_eq!(
        found,
        [Contradiction::Signed {
            declared: SampleType::Signed,
            codestream: false
        }]
    );
    let set = signed(of_bits(3, (ROWS, COLUMNS), 8));
    let error = unsupported(&set, "rgb-8-xyb-profile");
    assert_eq!(error, JpegXlError::SignedWithProfile);
}

/// The JPEG file `name` of the fuzzers' seeds, decoded by the library's own decoder to gray or RGB.
fn jpeg(name: &str, samples: u16) -> (Dataset<'static>, Vec<i64>) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds-jpeg");
    let stream = std::fs::read(path.join(format!("dct-{name}.jpg"))).unwrap();
    let header = JpegDecoder::new().header(&stream).unwrap();
    let side = |side: Option<u32>| u16::try_from(side.unwrap()).unwrap();
    let mut set = of_bits(samples, (side(header.rows), side(header.columns)), 8);
    if samples == 3 {
        set = labelled(set, "YBR_FULL_422");
    }
    let uid = uids::JPEG_BASELINE8_BIT;
    let (data, description, _) = decode_as(uid, JpegDecoder::new(), &set, &stream).unwrap();
    if samples == 1 {
        return (set, read(&data, &description));
    }
    let (data, description) = to_rgb(&data, &description).unwrap();
    (set, read(&data, &description))
}

/// As the library's own decoder of JPEG has them. The colors that pixels share are spread otherwise there, so
/// they differ more.
// Covers: REQ-CODEC-0009
#[test]
fn a_recompressed_jpeg_image_is_as_its_jpeg_file_decodes_and_lossy() {
    if cfg!(miri) {
        return;
    }
    for (name, samples, most) in [
        ("gray-8", 1, 1),
        ("color-4-4-4-adobe", 3, 2),
        ("color-4-2-2", 3, 24),
        ("color-4-2-0-restarts", 3, 24),
    ] {
        let (set, expected) = jpeg(name, samples);
        let name = format!("jpeg-{name}");
        for uid in [OF_JPEG, ANY] {
            let (data, description) = decoded(uid, &set, &name);
            let rgb = *description.photometric_interpretation() == PhotometricInterpretation::Rgb;
            assert_eq!(rgb, samples == 3);
            let off = distance(&read(&data, &description), &expected);
            assert!(off <= most, "{name}: {off}");
            let loss = loss_of(uid, &set, &file(&name));
            assert_eq!(loss.as_deref(), Some("ISO_10918_1"));
        }
        let (_, _, found) = decode(LOSSLESS, &set, &file(&name)).unwrap();
        assert!(matches!(&found[..], [Contradiction::Other(text)] if text.contains("loss")));
    }
}

/// A loss that only the JPEG file showed. The transfer syntax says it all the same.
// Covers: REQ-CODEC-0009
#[test]
fn a_loss_that_does_not_show_is_not_reported() {
    if cfg!(miri) {
        return;
    }
    let (set, _) = jpeg("gray-8", 1);
    let stream = file("jpeg-gray-8-no-way-back");
    for (uid, loss) in [
        (OF_JPEG, Some("ISO_10918_1")),
        (ANY, None),
        (LOSSLESS, None),
    ] {
        assert_eq!(loss_of(uid, &set, &stream).as_deref(), loss, "{uid}");
    }
}

// Covers: REQ-CODEC-0009
#[test]
fn a_label_that_the_codestream_is_not_is_reported_and_color_is_rgb() {
    if cfg!(miri) {
        return;
    }
    let (lossless, lossy) = ("rgb-8", "rgb-8-xyb");
    let set = of_bits(3, (ROWS, COLUMNS), 8);
    for (name, term, reported) in [
        (lossless, "RGB", None),
        (lossless, "YBR_RCT", None),
        (lossless, "YBR_FULL_422", None),
        (lossless, "SPECTRUM", None),
        (
            lossless,
            "XYB",
            Some("the codestream of JPEG XL is not XYB"),
        ),
        (
            lossless,
            "YBR_FULL",
            Some("the codestream of JPEG XL is not YBR_FULL"),
        ),
        (lossy, "XYB", None),
        (lossy, "RGB", Some("the codestream is XYB")),
        (lossy, "YBR_FULL", Some("the codestream is XYB")),
    ] {
        let set = labelled(set.clone(), term);
        let (_, description, found) = decode(ANY, &set, &file(name)).unwrap();
        let label = description.photometric_interpretation();
        assert_eq!(*label, PhotometricInterpretation::Rgb, "{name} {term}");
        let found: Vec<String> = found.iter().map(Contradiction::to_string).collect();
        match reported {
            None => assert_eq!(found, [""; 0], "{name} {term}"),
            Some(reported) => assert!(
                matches!(&found[..], [only] if only.starts_with(reported)),
                "{name} {term}: {found:?}"
            ),
        }
    }
    let set = labelled(of_bits(1, (ROWS, COLUMNS), 8), "MONOCHROME1");
    let (_, description) = decoded(LOSSLESS, &set, "gray-8");
    let label = description.photometric_interpretation();
    assert_eq!(*label, PhotometricInterpretation::Monochrome1);
    let set = labelled(set, "PALETTE COLOR");
    let (_, _, found) = decode(LOSSLESS, &set, &file("gray-8")).unwrap();
    assert!(matches!(&found[..], [Contradiction::Other(text)] if text.contains("PALETTE")));
}

/// As `djxl` turns them.
// Covers: REQ-CODEC-0009
#[test]
fn an_image_is_turned_as_the_codestream_says() {
    for (orientation, rows, expected) in [
        (2, 2, [3, 2, 1, 6, 5, 4]),
        (3, 2, [6, 5, 4, 3, 2, 1]),
        (4, 2, [4, 5, 6, 1, 2, 3]),
        (5, 3, [1, 4, 2, 5, 3, 6]),
        (6, 3, [4, 1, 5, 2, 6, 3]),
        (7, 3, [6, 3, 5, 2, 4, 1]),
        (8, 3, [3, 6, 2, 5, 1, 4]),
    ] {
        if cfg!(miri) && orientation != 6 {
            continue;
        }
        let set = of_bits(3, (rows, 6 / rows), 8);
        let stream = file(&format!("orientation-{orientation}"));
        let (data, description, found) = decode(LOSSLESS, &set, &stream).unwrap();
        assert_eq!(
            (description.rows(), description.columns()),
            (rows, 6 / rows)
        );
        let of_red: Vec<u8> = data.iter().step_by(3).copied().collect();
        assert_eq!(of_red, expected, "{orientation}");
        assert!(
            matches!(&found[..], [Contradiction::Other(text)] if text.contains("is to be")),
            "{orientation}: {found:?}"
        );
    }
}

// Covers: REQ-CODEC-0009
#[test]
fn what_is_not_decoded_is_an_error_of_its_own() {
    if cfg!(miri) {
        return;
    }
    let gray = of_bits(1, (ROWS, COLUMNS), 8);
    assert_eq!(
        unsupported(&gray, "floating-point"),
        JpegXlError::FloatingPoint
    );
    let rgb = of_bits(3, (2, 3), 8);
    assert_eq!(
        unsupported(&of_bits(3, (2, 3), 17), "bits-17"),
        JpegXlError::Precision { precision: 17 }
    );
    assert_eq!(
        unsupported(&rgb, "gray-8"),
        JpegXlError::ComponentCount {
            declared: 3,
            codestream: 1
        }
    );
    assert_eq!(
        unsupported(&rgb, "alpha"),
        JpegXlError::ComponentCount {
            declared: 3,
            codestream: 4
        }
    );
    assert_eq!(
        unsupported(&of_bits(4, (1, 2), 8), "alpha"),
        JpegXlError::ExtraChannels { number: 1 }
    );
    let small = of_bits(1, (2, 3), 8);
    assert_eq!(
        unsupported(&small, "two-images"),
        JpegXlError::SeveralImages
    );

    // Floating-point samples by the data set.
    let mut floats = image(1, (ROWS, COLUMNS), 32, 32);
    let pixels = EncapsulatedPixelData::new(vec![], vec![file("gray-8")]);
    floats.insert(DataElement::encapsulated_pixel_data(pixels));
    let description = PixelDescription::of(&floats).unwrap();
    let description = description
        .with_cell(32, 32, 31, SampleType::Float)
        .unwrap();
    let request = DecodeRequest::new(&description, LOSSLESS);
    let found = JpegXlDecoder::new().decode(&file("gray-8"), &request);
    let Err(CodecError::Unsupported(detail)) = found else {
        panic!("{found:?}");
    };
    assert_eq!(detail.downcast_ref(), Some(&JpegXlError::FloatingPoint));
}

/// What the decoder says of `stream` without the checks of the library before it.
fn refused(stream: &[u8], size: (u16, u16)) -> JpegXlError {
    let description = PixelDescription::of(&of_bits(3, size, 8)).unwrap();
    let request = DecodeRequest::new(&description, LOSSLESS);
    match JpegXlDecoder::new().decode(stream, &request) {
        Err(CodecError::Unsupported(detail) | CodecError::Malformed(detail)) => {
            detail.downcast_ref::<JpegXlError>().unwrap().clone()
        }
        other => panic!("{other:?}"),
    }
}

/// By the header only: the codestream of the allowed size is cut, and nothing of it is decoded.
// Covers: REQ-CODEC-0009
#[test]
fn a_frame_of_more_than_29_million_pixels_is_refused_before_it_is_decoded() {
    assert_eq!(JpegXlDecoder::MAX_PIXELS, 29_000_000);
    let header = &file("pixels-29000000")[..16];
    assert_eq!(
        refused(header, (5800, 5000)),
        JpegXlError::Truncated { codestream_len: 16 }
    );
    let over = JpegXlError::TooManyPixels {
        pixels: 29_005_000,
        limit: 29_000_000,
    };
    let stream = file("pixels-29005000");
    assert_eq!(refused(&stream[..16], (5801, 5000)), over);
    assert_eq!(refused(&stream, (5801, 5000)), over);
    // Whatever limit the caller sets.
    let set = of_bits(3, (5801, 5000), 8);
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![stream]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(&set, LOSSLESS, &codecs).unwrap();
    let limits = DecodeLimits::new().with_max_frame_len(usize::MAX);
    let error = frames.with_limits(limits).get(0).unwrap_err();
    assert!(error.to_string().contains("29005000"), "{error}");
}

/// Of which the header of the image says nothing.
// Covers: REQ-CODEC-0009
#[test]
fn a_frame_that_is_not_shown_has_the_same_limit() {
    if cfg!(miri) {
        return;
    }
    assert_eq!(
        refused(&file("frame-over-29000000"), (5800, 5000)),
        JpegXlError::TooManyPixels {
            pixels: 29_005_000,
            limit: 29_000_000,
        }
    );
    // And a lower one in a small image.
    assert_eq!(
        refused(&file("frame-larger-than-image"), (2, 3)),
        JpegXlError::TooManyPixels {
            pixels: 1_210_000,
            limit: 6 + (1 << 20),
        }
    );
}

// Covers: REQ-CODEC-0009
#[test]
fn an_image_is_put_together_from_8_frames_at_most() {
    if cfg!(miri) {
        return;
    }
    let set = of_bits(3, (2, 3), 8);
    let (data, _) = decoded(LOSSLESS, &set, "hidden-frames-7");
    let of_red: Vec<u8> = data.iter().step_by(3).copied().collect();
    assert_eq!(of_red, [1, 2, 3, 4, 5, 6]);
    assert_eq!(
        unsupported(&set, "hidden-frames-8"),
        JpegXlError::TooManyFrames { limit: 8 }
    );
}

// Covers: REQ-CODEC-0009
#[test]
fn a_frame_over_the_limit_of_the_caller_is_refused() {
    let description = PixelDescription::of(&of_bits(1, (ROWS, COLUMNS), 16)).unwrap();
    let len = usize::from(ROWS) * usize::from(COLUMNS) * 2;
    let limits = DecodeLimits::new().with_max_frame_len(len - 1);
    let request = DecodeRequest::new(&description, LOSSLESS).with_limits(limits);
    let found = JpegXlDecoder::new().decode(&file("gray-16"), &request);
    assert!(
        matches!(found, Err(CodecError::FrameTooLarge { needed, .. }) if needed == len as u64),
        "{found:?}"
    );
}

/// `data` in a box of this type.
fn boxed(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
    let length = u32::try_from(data.len() + 8).unwrap().to_be_bytes();
    [&length[..], &kind, data].concat()
}

/// A codestream in parts, in a container that is said to be of Level 10.
fn in_parts(stream: &[u8]) -> Vec<u8> {
    let mut file = b"\0\0\0\x0CJXL \r\n\x87\n".to_vec();
    file.extend(boxed(*b"ftyp", b"jxl \0\0\0\0jxl "));
    file.extend(boxed(*b"jxll", &[10]));
    let parts: Vec<&[u8]> = stream.chunks(stream.len().div_ceil(3)).collect();
    for (number, part) in (0_u32..).zip(&parts) {
        let last = u32::from(usize::try_from(number).unwrap() + 1 == parts.len()) << 31;
        file.extend(boxed(
            *b"jxlp",
            &[&(number | last).to_be_bytes()[..], part].concat(),
        ));
    }
    file
}

// Covers: REQ-CODEC-0009
#[test]
fn a_container_changes_nothing() {
    if cfg!(miri) {
        return;
    }
    let set = of_bits(1, (ROWS, COLUMNS), 16);
    let stream = file("gray-16");
    let (expected, _, _) = decode(LOSSLESS, &set, &stream).unwrap();
    let (data, _, found) = decode(LOSSLESS, &set, &in_parts(&stream)).unwrap();
    assert_eq!((data, found), (expected, vec![]));
}

// Covers: REQ-CODEC-0009
#[test]
fn bytes_after_the_codestream_are_reported_but_for_one_of_padding() {
    let set = of_bits(1, (ROWS, COLUMNS), 2);
    let bare = file("gray-2");
    for stream in [bare.clone(), in_parts(&bare)] {
        if cfg!(miri) && stream != bare {
            continue;
        }
        for (after, len) in [(0, 0), (1, 0), (2, 1), (5, 4)] {
            let stream = [&stream[..], &vec![0; after]].concat();
            let (_, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
            let expected = (len > 0).then_some(Contradiction::Surplus { len });
            assert_eq!(found, Vec::from_iter(expected), "{after}");
        }
    }
}

// Covers: REQ-CODEC-0009
#[test]
fn a_codestream_that_is_cut_is_an_error_wherever_it_is() {
    for name in ["gray-8", "rgb-8-xyb", "jpeg-gray-8-no-way-back"] {
        let stream = file(name);
        let header = JpegXlDecoder::new().header(&stream).unwrap();
        let number = |side: Option<u32>| u16::try_from(side.unwrap()).unwrap();
        let size = (number(header.rows), number(header.columns));
        let set = of_bits(header.samples_per_pixel.unwrap(), size, 8);
        let step = if cfg!(miri) { stream.len() / 2 } else { 1 };
        for len in (0..stream.len()).step_by(step) {
            let (error, malformed) = error(decode(ANY, &set, &stream[..len]));
            assert!(malformed, "{name} {len}: {error:?}");
            let expected = if len < 2 {
                JpegXlError::NoStart
            } else {
                JpegXlError::Truncated {
                    codestream_len: len as u64,
                }
            };
            assert_eq!(error, expected, "{name} {len}");
        }
    }
}

// Covers: REQ-CODEC-0009
#[test]
fn a_damaged_codestream_says_what_is_wrong() {
    let set = of_bits(1, (ROWS, COLUMNS), 8);
    let mut stream = file("gray-8");
    let middle = stream.len() / 2;
    stream[middle..].fill(0xFF);
    let (error, malformed) = error(decode(LOSSLESS, &set, &stream));
    assert!(malformed);
    assert!(matches!(&error, JpegXlError::Damaged { detail } if !detail.is_empty()));
}

/// What [`Decoder::header`] states, which is enough to see what the data set says otherwise.
// Covers: REQ-CODEC-0009
#[test]
fn the_header_states_the_image_as_it_is_returned() {
    let header = |name: &str| JpegXlDecoder::new().header(&file(name)).unwrap();
    let gray = header("gray-12");
    assert_eq!((gray.rows, gray.columns), (Some(18), Some(24)));
    assert_eq!(gray.samples_per_pixel, Some(1));
    assert_eq!(gray.bits_per_sample, Some(12));
    assert_eq!((gray.signed, gray.photometric_interpretation), (None, None));
    let turned = header("orientation-6");
    assert_eq!((turned.rows, turned.columns), (Some(3), Some(2)));
    assert_eq!(header("gray-8-xyb").photometric_interpretation, None);
    let xyb = header("rgb-8-xyb").photometric_interpretation;
    assert_eq!(xyb, Some(PhotometricInterpretation::Xyb));
    assert_eq!(header("alpha").samples_per_pixel, Some(4));
}

proptest! {
    #![proptest_config(proptest_config(512, 1))]

    /// Whatever is changed in a codestream or its container, there is a frame or an error.
    // Covers: REQ-CODEC-0009
    #[test]
    fn a_changed_codestream_does_not_panic(
        name in select(vec![
            "gray-2", "gray-8", "gray-8-in-container", "gray-16-responsive", "rgb-8", "rgb-8-xyb",
            "rgb-8-xyb-hidden-frames", "jpeg-color-4-2-2", "orientation-6", "hidden-frames-7",
        ]),
        damage in proptest::collection::vec((any::<Index>(), any::<u8>()), 1..4),
        in_container in any::<bool>(),
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let mut stream = file(name);
        let header = JpegXlDecoder::new().header(&stream).unwrap();
        if in_container && stream.starts_with(&[0xFF, 0x0A]) {
            stream = in_parts(&stream);
        }
        for (at, byte) in damage {
            let at = at.index(stream.len());
            stream[at] = byte;
        }
        let set = of_bits(header.samples_per_pixel.unwrap(), (ROWS, COLUMNS), 8);
        let description = PixelDescription::of(&set).unwrap();
        // Of a size that is decoded in no time.
        let limits = DecodeLimits::new().with_max_frame_len(1 << 16);
        let request = DecodeRequest::new(&description, ANY).with_limits(limits);
        match JpegXlDecoder::new().decode(&stream, &request) {
            Ok(frame) => prop_assert_eq!(
                frame.data().len() as u64,
                frame.description().frame_len().unwrap()
            ),
            Err(CodecError::Malformed(detail)) => {
                prop_assert_ne!(detail.downcast_ref(), Some(&JpegXlError::Panicked));
            }
            Err(_) => {}
        }
    }
}
