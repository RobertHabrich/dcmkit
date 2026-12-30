//! The library's encoder of JPEG-LS (REQ-CODEC-0007, ITU-T T.87), by what the library's decoder makes
//! of its codestreams, by the example of T.87, and by the encoder that these tests have of their own
//! (`jpeg_ls_encoder`): two that follow the text give the same bytes.

use dcmkit::codecs::{CodecRegistry, Encoder as _, JpegLsDecoder, JpegLsEncoder, JpegLsError};
use dcmkit::dictionary::uids;
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::jpeg_encoder::segment;
use super::jpeg_ls::{EXAMPLE, EXAMPLE_IMAGE};
use super::jpeg_ls_encoder::Encoder;
use super::native_images::{
    self, Image, TERMS, at_the_limits, floating_point, hex, images, mono, not_native_is_refused,
    not_permitted, numbers, of_other_precisions, refusal, try_encode,
};

const SYNTAX: &str = uids::JPEGLS_LOSSLESS;

fn round_trip(image: &Image, frame: &[u8]) -> (Vec<i32>, Vec<u8>) {
    native_images::round_trip(SYNTAX, JpegLsDecoder::new(), image, frame)
}

/// The codestream of an image of these samples, color by pixel, which come back from it.
fn codestream(image: &Image, samples: &[u16]) -> Vec<u8> {
    let frame = image.frame(samples, 0);
    let (decoded, stream) = round_trip(image, &frame);
    assert_eq!(decoded, numbers(&frame, image));
    stream
}

/// MAXVAL and the default thresholds T1, T2 and T3 of the precisions from 2 to 7, by hand from T.87
/// §C.2.4.1.1.1: for a MAXVAL below 128, 3, 7 and 21 divided by 256 / (MAXVAL + 1), but at least 2, 3 and
/// 4; and one that is above MAXVAL is as the one before it.
const PRESETS: [[u16; 4]; 6] = [
    [3, 2, 3, 3],
    [7, 2, 3, 4],
    [15, 2, 3, 4],
    [31, 2, 3, 4],
    [63, 2, 3, 5],
    [127, 2, 3, 10],
];

/// The codestream of the tests' own encoder, as ours is to be. The samples are color by pixel.
fn expected(image: &Image, samples: &[u16]) -> Vec<u8> {
    let components = image.components();
    let mask = u16::MAX >> (16 - image.stored);
    let planes = (0..components)
        .map(|nth| {
            let plane = samples.iter().skip(nth).step_by(components);
            plane.map(|sample| sample & mask).collect()
        })
        .collect();
    let (height, width) = (image.size.0.into(), image.size.1.into());
    let precision = u8::try_from(image.stored).unwrap();
    let presets = PRESETS
        .get(usize::from(precision) - 2)
        .map(|[max, first, second, third]| [*max, *first, *second, *third, 64]);
    let encoder = Encoder {
        presets,
        ..Encoder::new(precision, width, height, planes)
    };
    let mut stream = encoder.encode();
    if image.term == "RGB" {
        // The identifiers, which are 1, 2 and 3 there: those of the frame header, which comes first, and
        // of the scan header after it and the presets.
        let scan = 21 + if presets.is_some() { 15 } else { 0 };
        assert_eq!(stream[scan..scan + 2], [0xFF, 0xDA]);
        for (nth, name) in b"RGB".iter().enumerate() {
            stream[12 + 3 * nth] = *name;
            stream[scan + 5 + 2 * nth] = *name;
        }
    }
    // A fragment has an even length.
    if stream.len() % 2 == 1 {
        stream.push(0);
    }
    stream
}

/// Images of long lines, which have runs of any length and samples that end them, and samples of all
/// sizes for contexts that are halved.
fn long_images() -> impl Strategy<Value = (Image, Vec<u16>)> {
    let most: u16 = if cfg!(miri) { 40 } else { 400 };
    (select(TERMS.to_vec()), 2_u16..=16, 1_u16..=6, 1..=most).prop_flat_map(
        |((term, _), stored, rows, columns)| {
            let image = Image {
                term,
                ..mono((rows, columns), stored, false)
            };
            let len = usize::from(rows) * usize::from(columns) * image.components();
            // Noise of a few bits around the sample before, or of all.
            let part = (any::<u16>(), 0_u32..=16, 1_usize..200);
            let samples = vec(part, 1..20).prop_flat_map(move |parts| {
                let noise = vec(any::<u16>(), len);
                noise.prop_map(move |noise| {
                    let mut all = Vec::with_capacity(len);
                    for (level, bits, run) in parts.iter().cycle() {
                        let next = noise[all.len()..].iter().take(*run);
                        all.extend(next.map(|number| {
                            let number = number.checked_shr(16 - bits).unwrap_or(0);
                            level.wrapping_add(number)
                        }));
                        if all.len() == len {
                            break;
                        }
                    }
                    all
                })
            });
            (Just(image), samples)
        },
    )
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    /// Any frame that the encoder takes comes back with the same samples, whatever its High Bit,
    /// the other bits of its cells and its order of color, and its codestream is the one of the tests'
    /// encoder.
    // Covers: REQ-CODEC-0007
    #[test]
    fn a_frame_is_decoded_to_its_samples((image, samples, filler) in images()) {
        let frame = image.frame(&samples, filler);
        let (decoded, stream) = round_trip(&image, &frame);
        prop_assert_eq!(decoded, numbers(&frame, &image));
        prop_assert_eq!(stream, expected(&image, &samples));
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn long_lines_are_encoded_as_by_the_encoder_of_the_tests((image, samples) in long_images()) {
        prop_assert_eq!(codestream(&image, &samples), expected(&image, &samples));
    }
}

/// T.87 §H.3, byte for byte.
// Covers: REQ-CODEC-0007
#[test]
fn the_example_of_the_standard_is_encoded() {
    let image = mono((4, 4), 8, false);
    let mut example = EXAMPLE.to_vec();
    // The fragment has an even length.
    example.push(0);
    assert_eq!(codestream(&image, &EXAMPLE_IMAGE.map(u16::from)), example);
}

/// By hand. The sample 32768 has only neighbours of 0, so it ends a run of the length 0: a bit 0. A is
/// 65536 / 64 = 1024, so k is 10. The error, -32768 modulo 65536, is mapped to 2 * 32768 - 1 - 1 = 65534,
/// of which 63 are to be zeros. The limit of 64 less the bit before, and 1, and 16, and 1 are 46: the escape
/// code of 46 zeros, a 1, and 65533 in 16 bits. The 64 bits have a byte `FF`, and a stuffed one after it.
// Covers: REQ-CODEC-0007
#[test]
fn the_longest_code_is_the_one_written_by_hand() {
    let expected = [
        "FFD8",
        "FFF7000B100001000101011100",
        "FFDA0008010100000000",
        "000000000001FF7E80",
        "FFD9",
    ];
    let stream = codestream(&mono((1, 1), 16, false), &[0x8000]);
    assert_eq!(hex(&stream), expected.concat());
}

/// The segment LSE is there for precisions below 8 bits, and for no other.
// Covers: REQ-CODEC-0007
#[test]
fn the_thresholds_are_stated_below_8_bits() {
    for stored in 2..=16 {
        let stream = codestream(&mono((1, 1), stored, false), &[1]);
        assert_eq!(stream[2..4], [0xFF, 0xF7]);
        assert_eq!(u16::from(stream[6]), stored);
        let after_frame = &stream[15..];
        match PRESETS.get(usize::from(stored) - 2) {
            Some(presets) => {
                let numbers = presets.iter().copied().chain([64]);
                let numbers = numbers.flat_map(u16::to_be_bytes);
                let stated: Vec<u8> = std::iter::once(1).chain(numbers).collect();
                assert!(after_frame.starts_with(&segment(0xF8, &stated)), "{stored}");
            }
            None => assert_eq!(after_frame[..2], [0xFF, 0xDA], "{stored}"),
        }
    }
}

/// The scan of a color frame is line-interleaved, and has the names of its components.
// Covers: REQ-CODEC-0007
#[test]
fn a_color_frame_is_in_one_line_interleaved_scan() {
    for (term, names) in [("RGB", *b"RGB"), ("YBR_FULL", [1, 2, 3])] {
        let image = Image {
            term,
            ..mono((2, 2), 8, false)
        };
        let samples = [10, 20, 30, 11, 22, 33, 15, 25, 35, 16, 20, 40];
        let stream = codestream(&image, &samples);
        let [first, second, third] = names;
        let scan = [3, first, 0, second, 0, third, 0, 0, 1, 0];
        assert!(stream[21..].starts_with(&segment(0xDA, &scan)), "{term}");
        assert_eq!([stream[12], stream[15], stream[18]], names);
        assert_eq!(stream, expected(&image, &samples), "{term}");
    }
}

/// A run in lines of the longest size there is: over them the index into the table J gets to its last
/// entry, whose bit stands for 32768 samples, and back down.
// Covers: REQ-CODEC-0007
#[test]
fn the_longest_runs_are_encoded() {
    let columns: u16 = if cfg!(miri) { 300 } else { u16::MAX };
    let width = usize::from(columns);
    for term in ["MONOCHROME2", "RGB"] {
        let image = Image {
            term,
            ..mono((5, columns), 8, false)
        };
        let components = image.components();
        let sample = |at: usize| {
            let (row, column) = (at / components / width, at / components % width);
            match (row, column) {
                // Two lines without another sample, then a run that ends near the end of the line, and
                // samples that differ, each of which ends a run of its own.
                (2, column) if column == width - 7 => 9,
                (4, column) if column % 3 == 0 && column < 150 => 200,
                (4, column) if column == width / 2 => 11,
                _ => 10,
            }
        };
        let samples: Vec<u16> = (0..5 * width * components).map(sample).collect();
        assert_eq!(
            codestream(&image, &samples),
            expected(&image, &samples),
            "{term}"
        );
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn the_longest_sides_are_encoded() {
    let longest = if cfg!(miri) { 300 } else { u16::MAX };
    for size in [(1, longest), (longest, 1)] {
        let image = mono(size, 16, false);
        let samples: Vec<u16> = (0..longest).map(|at| at.wrapping_mul(0x3F1)).collect();
        assert_eq!(codestream(&image, &samples), expected(&image, &samples));
    }
}

/// The least and the greatest sample in turn, and one of them now and then: errors of half the range, codes
/// that escape and contexts whose sums are at their limits, in every precision.
// Covers: REQ-CODEC-0007
#[test]
fn the_extremes_of_every_precision_are_encoded() {
    let side: u16 = if cfg!(miri) { 7 } else { 40 };
    // Miri has no need of every precision, each of which takes it seconds.
    let step = if cfg!(miri) { 7 } else { 1 };
    for stored in (2..=16).step_by(step) {
        for every in [2_usize, 3, 7, 41] {
            let samples: Vec<u16> = (0..usize::from(side) * usize::from(side))
                .map(|at| if at % every == 0 { u16::MAX } else { 0 })
                .collect();
            let image = mono((side, side), stored, false);
            assert_eq!(
                codestream(&image, &samples),
                expected(&image, &samples),
                "{stored}, {every}"
            );
        }
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn how_the_samples_lie_changes_nothing() {
    let samples: Vec<u16> = (0_u16..9 * 11 * 3).map(|at| at * 7 % 1000).collect();
    let of = |image: &Image, filler: u16| round_trip(image, &image.frame(&samples, filler)).1;
    for term in ["RGB", "YBR_FULL"] {
        let by_pixel = Image {
            term,
            ..mono((9, 11), 10, false)
        };
        let by_plane = Image {
            planar: 1,
            ..by_pixel.clone()
        };
        let high = Image {
            high_bit: 15,
            ..by_pixel.clone()
        };
        let one = of(&by_pixel, 0);
        assert_eq!(of(&by_plane, 0), one);
        assert_eq!(of(&high, 0xFFFF), one);
    }
}

/// A signed sample is the bits stored of its cell, whose codestream is that of the unsigned one with the
/// same bits.
// Covers: REQ-CODEC-0007
#[test]
fn a_signed_sample_is_its_bits_stored() {
    let image = mono((1, 4), 12, true);
    // -2048, -1, 0, 2047 in 12 bits.
    let samples = [0x800, 0xFFF, 0, 0x7FF];
    let (decoded, stream) = round_trip(&image, &image.frame(&samples, 0xF000));
    assert_eq!(decoded, [-2048, -1, 0, 2047]);
    assert_eq!(stream, codestream(&mono((1, 4), 12, false), &samples));
}

// Covers: REQ-CODEC-0007
#[test]
fn what_jpeg_ls_may_not_hold_is_refused() {
    for image in not_permitted() {
        let error = refusal::<JpegLsError>(SYNTAX, &image.set());
        let JpegLsError::NotPermitted {
            photometric_interpretation,
            bits_stored: 8,
            sample_type: _,
        } = &error
        else {
            panic!("{image:?}: {error:?}")
        };
        assert_eq!(photometric_interpretation.as_str(), image.term);
        assert!(error.to_string().contains(image.term), "{error}");
    }
    for image in of_other_precisions() {
        assert_eq!(
            refusal::<JpegLsError>(SYNTAX, &image.set()),
            JpegLsError::Precision {
                bits_allocated: image.allocated,
                bits_stored: image.stored,
            }
        );
    }
    assert_eq!(
        refusal::<JpegLsError>(SYNTAX, &floating_point()),
        JpegLsError::FloatingPoint
    );
    not_native_is_refused(SYNTAX);
}

// Covers: REQ-CODEC-0007
#[test]
fn the_frames_at_the_limits_are_taken() {
    for image in at_the_limits() {
        assert!(
            try_encode(SYNTAX, &image.set(), &image.zeros()).is_ok(),
            "{image:?}"
        );
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn a_frame_of_another_length_is_an_error() {
    let image = mono((4, 4), 8, false);
    for len in [0, 15, 17] {
        assert!(
            try_encode(SYNTAX, &image.set(), &vec![0; len]).is_err(),
            "{len}"
        );
    }
}

/// The registry has it for the lossless transfer syntax, and nothing for the near-lossless one.
// Covers: REQ-CODEC-0007
#[test]
fn the_registry_has_the_encoder() {
    let codecs = CodecRegistry::new();
    assert_eq!(codecs.is_lossy(uids::JPEGLS_LOSSLESS), Some(false));
    assert_eq!(codecs.is_lossy(uids::JPEGLS_NEAR_LOSSLESS), None);
    assert!(!JpegLsEncoder::new().is_lossy());
}

// Covers: REQ-CODEC-0007
#[test]
fn the_ratio_of_a_flat_image_is_high() {
    let image = mono((64, 64), 12, false);
    let frame = image.frame(&[1234; 64 * 64], 0);
    let encoded = try_encode(SYNTAX, &image.set(), &frame).unwrap();
    assert!(encoded.ratio() > 100.0, "{}", encoded.ratio());
}
