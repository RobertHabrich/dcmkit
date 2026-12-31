//! The library's encoder of JPEG 2000 (REQ-CODEC-0008, ITU-T T.800), by what the library's decoder and
//! `openjp2` make of its codestreams, by headers written by hand, and by the size that `openjp2` comes to
//! with the same settings.

use dcmkit::codecs::{
    CodecRegistry, Encoder as _, Jpeg2000Decoder, Jpeg2000Encoder, Jpeg2000Error,
};
use dcmkit::dictionary::uids;
use dcmkit_test_support::proptest_config;
use proptest::prelude::*;
use proptest::sample::select;

use super::jpeg2000_encoder::{Encoder, planes};
use super::jpeg2000_peer::peer;
use super::native_images::{
    self, Image, TERMS, at_the_limits, content, floating_point, hex, mono, not_native_is_refused,
    not_permitted, numbers, refusal, try_encode,
};

const SYNTAX: &str = uids::JPEG2000_LOSSLESS;

/// The samples and the codestream of a frame. `openjp2` decodes the same ones.
fn round_trip(image: &Image, frame: &[u8]) -> (Vec<i32>, Vec<u8>) {
    let (decoded, stream) = native_images::round_trip(SYNTAX, Jpeg2000Decoder::new(), image, frame);
    // It takes too long under Miri.
    if !cfg!(miri) {
        assert_eq!(decoded, peer(&stream), "{image:?} by `openjp2`");
    }
    (decoded, stream)
}

/// The codestream of an image of these samples, color by pixel, which come back from it.
fn codestream(image: &Image, samples: &[u16]) -> Vec<u8> {
    let frame = image.frame(samples, 0);
    let (decoded, stream) = round_trip(image, &frame);
    assert_eq!(decoded, numbers(&frame, image), "{image:?}");
    stream
}

/// The Bits Allocated that PS3.5 Table 8.2.4-1 has for an interpretation.
fn cells(term: &str) -> &'static [u16] {
    match term {
        "MONOCHROME1" | "MONOCHROME2" => &[1, 8, 16, 24, 32, 40],
        "PALETTE COLOR" => &[8, 16],
        _ => &[8, 16, 24, 32, 40],
    }
}

/// Any image that the encoder takes, up to `most` a side.
fn images(most: u16) -> impl Strategy<Value = (Image, Vec<u16>, u16)> {
    let kinds = select(TERMS.to_vec())
        .prop_flat_map(|(term, may_be_signed)| (Just((term, may_be_signed)), select(cells(term))));
    let bits = (1_u16..=16, 0_u16..40, any::<bool>(), 0_u16..2);
    (kinds, bits, (1..=most, 1..=most)).prop_flat_map(
        |(((term, may_be_signed), allocated), (stored, above, signed, planar), size)| {
            let stored = stored.min(allocated);
            let image = Image {
                term,
                planar,
                size,
                allocated,
                stored,
                high_bit: (stored - 1 + above).min(allocated - 1),
                signed: signed && may_be_signed,
            };
            let len = usize::from(size.0) * usize::from(size.1) * image.components();
            (Just(image), content(len), any::<u16>())
        },
    )
}

const SMALL: u16 = 12;
/// More than one code block a side, in the highest resolution level.
const LARGE: u16 = if cfg!(miri) { 12 } else { 150 };

proptest! {
    #![proptest_config(proptest_config(512, 3))]

    /// Any frame that the encoder takes comes back with the same samples, whatever its cells, its High Bit,
    /// the other bits of its cells and its order of color.
    // Covers: REQ-CODEC-0008
    #[test]
    fn a_frame_is_decoded_to_its_samples((image, samples, filler) in images(SMALL)) {
        let frame = image.frame(&samples, filler);
        let (decoded, _) = round_trip(&image, &frame);
        prop_assert_eq!(decoded, numbers(&frame, &image));
    }
}

proptest! {
    #![proptest_config(proptest_config(48, 1))]

    // Covers: REQ-CODEC-0008
    #[test]
    fn a_frame_of_several_blocks_is_decoded_to_its_samples((image, samples, filler) in images(LARGE)) {
        let frame = image.frame(&samples, filler);
        let (decoded, _) = round_trip(&image, &frame);
        prop_assert_eq!(decoded, numbers(&frame, &image));
    }
}

/// By hand, after T.800 Annex A. All samples are half the range, so no code block has data, and each packet
/// is one byte of 0.
// Covers: REQ-CODEC-0008
#[test]
fn the_codestream_of_a_flat_image_is_the_one_written_by_hand() {
    let gray = [
        "FF4F",
        // One component of 8 bits, 3 wide and 2 high, in one tile.
        "FF5100290000",
        "0000000300000002",
        "0000000000000000",
        "0000000300000002",
        "0000000000000000",
        "0001070101",
        // One layer, no color transformation, one decomposition level, code blocks of 64 by 64, the
        // reversible transformation.
        "FF52000C000000010001040400",
        "01",
        // Two guard bits, and the exponents 8, 9, 9 and 10 (T.800 Equation E-10).
        "FF5C00074040484850",
        // The tile-part: 12 and 2 bytes, and the packets of two resolution levels.
        "FF90000A0000000000100001",
        "FF93",
        "0000",
        "FFD9",
    ];
    let stream = codestream(&mono((2, 3), 8, false), &[128; 6]);
    assert_eq!(hex(&stream), gray.concat());

    // Signed, of 12 bits.
    let stream = codestream(&mono((2, 3), 12, true), &[0; 6]);
    let signed = gray
        .concat()
        .replace("0001070101", "00018B0101")
        .replace("4040484850", "4060686870");
    assert_eq!(hex(&stream), signed);

    let color = [
        "FF4F",
        "FF51002F0000",
        "0000000100000001",
        "0000000000000000",
        "0000000100000001",
        "0000000000000000",
        "0003070101070101070101",
        // With the color transformation, and so with an exponent of one more.
        "FF52000C00000001010004040001",
        "FF5C00044048",
        "FF90000A0000000000110001",
        "FF93",
        "000000",
        "FFD9",
    ];
    let image = Image {
        term: "RGB",
        ..mono((1, 1), 8, false)
    };
    // The fragment has an even length.
    let hex = hex(&codestream(&image, &[128; 3]));
    assert_eq!(hex.strip_suffix("00").unwrap_or(&hex), color.concat());

    // The components of YBR_FULL are encoded as they are.
    let image = Image {
        term: "YBR_FULL",
        ..image
    };
    let stream = codestream(&image, &[128; 3]);
    let apart = color
        .concat()
        .replace("0101000404", "0100000404")
        .replace("00000001010004", "00000001000004")
        .replace("4048", "4040");
    let hex = native_images::hex(&stream);
    assert_eq!(hex.strip_suffix("00").unwrap_or(&hex), apart);
}

/// The number of decomposition levels of a codestream (T.800 Table A.15), whose first segments are SIZ, of
/// one component, and COD.
fn levels(stream: &[u8]) -> u8 {
    let cod = 2 + 2 + 41;
    assert_eq!(stream[cod..cod + 2], [0xFF, 0x52]);
    stream[cod + 9]
}

/// 5 decomposition levels, or as many as leave at least one sample of the shorter side.
// Covers: REQ-CODEC-0008
#[test]
fn a_small_image_has_fewer_decomposition_levels() {
    for (size, expected) in [
        ((1, 1), 0),
        ((1, 200), 0),
        ((200, 1), 0),
        ((2, 2), 1),
        ((3, 90), 1),
        ((4, 4), 2),
        ((31, 40), 4),
        ((32, 32), 5),
        ((33, 32), 5),
        ((70, 65), 5),
    ] {
        let len = u16::try_from(usize::from(size.0) * usize::from(size.1)).unwrap();
        let samples: Vec<u16> = (0..len).map(|at| at.wrapping_mul(0x2C9)).collect();
        let stream = codestream(&mono(size, 12, false), &samples);
        assert_eq!(levels(&stream), expected, "{size:?}");
    }
}

/// Sides around the sizes of code blocks and of stripes, one sample wide or high among them.
// Covers: REQ-CODEC-0008
#[test]
fn sides_of_any_length_are_encoded() {
    let sides: &[u16] = if cfg!(miri) {
        &[1, 5]
    } else {
        &[1, 2, 3, 4, 5, 63, 64, 65, 127, 129]
    };
    for rows in sides {
        for columns in sides {
            for term in ["MONOCHROME2", "RGB"] {
                let image = Image {
                    term,
                    ..mono((*rows, *columns), 8, false)
                };
                let len = usize::from(*rows) * usize::from(*columns) * image.components();
                let samples: Vec<u16> = (0_u16..251).cycle().take(len).collect();
                codestream(&image, &samples);
            }
        }
    }
}

/// The longest sides that there are, over which an image has more than one precinct: these have at most
/// 32768 samples a side.
// Covers: REQ-CODEC-0008
#[test]
fn the_longest_sides_are_encoded() {
    let longest = if cfg!(miri) { 70 } else { u16::MAX };
    for size in [(1, longest), (longest, 1), (4, longest), (longest, 5)] {
        let image = mono(size, 16, false);
        let len = usize::from(size.0) * usize::from(size.1);
        let samples: Vec<u16> = (0..=u16::MAX)
            .cycle()
            .map(|at| at.wrapping_mul(0x3F1))
            .take(len)
            .collect();
        codestream(&image, &samples);
    }
}

/// The least and the greatest sample, in the patterns that make the largest coefficients: by turns across,
/// down and both, and with periods of the higher decomposition levels. Of the colors, green is at the other end
/// than red and blue are, or red than blue, so that the differences of the transformation are as large as can be.
// Covers: REQ-CODEC-0008
#[test]
fn the_extremes_of_every_precision_are_encoded() {
    let side: u16 = if cfg!(miri) { 8 } else { 70 };
    let step = if cfg!(miri) { 5 } else { 1 };
    for stored in (1..=16).step_by(step) {
        for (term, signed) in [
            ("MONOCHROME2", false),
            ("MONOCHROME2", true),
            ("RGB", false),
        ] {
            let image = Image {
                term,
                ..mono((side, side), stored, signed)
            };
            let (least, greatest) = if signed {
                (1 << (stored - 1), (1_u16 << (stored - 1)) - 1)
            } else {
                (0, u16::MAX >> (16 - stored))
            };
            for (period, across, down) in [
                (1, true, true),
                (1, true, false),
                (1, false, true),
                (2, true, true),
                (16, true, true),
                (3, true, false),
            ] {
                for others in [[true, false], [false, true]] {
                    let mut samples = vec![];
                    for row in 0..usize::from(side) {
                        for column in 0..usize::from(side) {
                            let turn = usize::from(across) * (column / period)
                                + usize::from(down) * (row / period);
                            let is_least = turn % 2 == 0;
                            let mut put = |is_least| {
                                samples.push(if is_least { least } else { greatest });
                            };
                            put(is_least);
                            if term == "RGB" {
                                for other in others {
                                    put(is_least != other);
                                }
                            }
                        }
                    }
                    codestream(&image, &samples);
                    if term != "RGB" {
                        break;
                    }
                }
            }
        }
    }
}

// Covers: REQ-CODEC-0008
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
        for (allocated, high_bit) in [(24, 23), (32, 9), (40, 30)] {
            let wide = Image {
                allocated,
                high_bit,
                ..by_plane.clone()
            };
            assert_eq!(of(&wide, 0xFFFF), one, "{allocated}");
        }
    }
}

/// A frame of single bits, as a segmentation has, is that of the same samples in bytes.
// Covers: REQ-CODEC-0008
#[test]
fn single_bits_are_encoded_as_in_bytes() {
    // 77 pixels, so that the last byte is not full.
    let bytes = mono((7, 11), 1, false);
    let bits = Image {
        allocated: 1,
        ..bytes.clone()
    };
    let samples: Vec<u16> = (0..77).map(|at| u16::from(at % 11 > at / 11)).collect();
    let frame = bits.frame(&samples, 0);
    assert_eq!(frame.len(), 10);
    let (decoded, stream) = round_trip(&bits, &frame);
    let expected: Vec<i32> = samples.iter().copied().map(i32::from).collect();
    assert_eq!(decoded, expected);
    assert_eq!(stream, codestream(&bytes, &samples));
}

// Covers: REQ-CODEC-0008
#[test]
fn a_signed_sample_is_its_bits_stored() {
    let image = mono((1, 4), 12, true);
    // -2048, -1, 0, 2047 in 12 bits.
    let samples = [0x800, 0xFFF, 0, 0x7FF];
    let (decoded, _) = round_trip(&image, &image.frame(&samples, 0xF000));
    assert_eq!(decoded, [-2048, -1, 0, 2047]);
}

/// The size is that of the encoder that is known to be good, with the same settings: more would come from
/// coding passes or contexts that are not as the standard has them for the decoder, but tell it so.
// Covers: REQ-CODEC-0008
#[test]
fn a_codestream_is_as_small_as_that_of_the_peer() {
    if cfg!(miri) {
        return;
    }
    for (term, components, precision) in [
        ("MONOCHROME2", 1_usize, 8_u16),
        ("MONOCHROME2", 1, 12),
        ("MONOCHROME2", 1, 16),
        ("RGB", 3, 8),
    ] {
        let planes = planes(components, 200, 180, precision.into());
        let image = Image {
            term,
            ..mono((180, 200), precision, false)
        };
        let samples: Vec<u16> = (0..200 * 180)
            .flat_map(|at| planes.iter().map(move |plane| plane[at]))
            .map(|sample| u16::try_from(sample).unwrap())
            .collect();
        let ours = codestream(&image, &samples).len();
        let encoder = Encoder {
            levels: 5,
            transformed: components == 3,
            ..Encoder::new(200, 180, precision.into(), planes)
        };
        let theirs = encoder.encode().len();
        assert!(
            ours * 100 <= theirs * 101,
            "{term}: {ours} against {theirs}"
        );
        assert!(ours * 2 > theirs, "the same image: {ours} against {theirs}");
    }
}

/// Images whose samples are in cells that the table does not have for them, or have over 16 bits, which the
/// table has up to 38 of.
fn of_other_sizes() -> Vec<Image> {
    [
        ("MONOCHROME2", 32, 17),
        ("MONOCHROME1", 40, 38),
        ("MONOCHROME2", 32, 32),
        ("MONOCHROME2", 64, 64),
        ("MONOCHROME2", 64, 12),
        ("PALETTE COLOR", 1, 1),
        ("PALETTE COLOR", 24, 16),
        ("PALETTE COLOR", 32, 8),
        ("RGB", 24, 17),
        ("RGB", 1, 1),
        ("YBR_FULL", 32, 20),
    ]
    .map(|(term, allocated, stored)| Image {
        term,
        allocated,
        stored,
        high_bit: stored - 1,
        ..mono((2, 2), 8, false)
    })
    .to_vec()
}

// Covers: REQ-CODEC-0008
#[test]
fn what_jpeg_2000_may_not_hold_is_refused() {
    for image in not_permitted() {
        let error = refusal::<Jpeg2000Error>(SYNTAX, &image.set());
        let Jpeg2000Error::NotPermitted {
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
    for image in of_other_sizes() {
        let error = refusal::<Jpeg2000Error>(SYNTAX, &image.set());
        let Jpeg2000Error::SampleSize {
            photometric_interpretation,
            bits_allocated,
            bits_stored,
        } = &error
        else {
            panic!("{image:?}: {error:?}")
        };
        assert_eq!(photometric_interpretation.as_str(), image.term);
        assert_eq!(
            (*bits_allocated, *bits_stored),
            (image.allocated, image.stored)
        );
    }
    assert_eq!(
        refusal::<Jpeg2000Error>(SYNTAX, &floating_point()),
        Jpeg2000Error::FloatingPoint
    );
    not_native_is_refused(SYNTAX);
}

// Covers: REQ-CODEC-0008
#[test]
fn the_frames_at_the_limits_are_taken() {
    let one_bit = [
        "MONOCHROME1",
        "MONOCHROME2",
        "PALETTE COLOR",
        "RGB",
        "YBR_FULL",
    ]
    .into_iter()
    .flat_map(|term| cells(term).iter().map(move |cell| (term, *cell)))
    .flat_map(|(term, allocated)| {
        [1, allocated.min(16)].map(|stored| Image {
            term,
            allocated,
            ..mono((2, 2), stored, false)
        })
    });
    for image in at_the_limits().into_iter().chain(one_bit) {
        let result = try_encode(SYNTAX, &image.set(), &image.zeros());
        assert!(result.is_ok(), "{image:?}");
    }
}

// Covers: REQ-CODEC-0008
#[test]
fn a_frame_of_another_length_is_an_error() {
    let image = mono((4, 4), 8, false);
    for len in [0, 15, 17] {
        let result = try_encode(SYNTAX, &image.set(), &vec![0; len]);
        assert!(result.is_err(), "{len}");
    }
}

/// The registry has it for the lossless transfer syntax, and nothing for the other one.
// Covers: REQ-CODEC-0008
#[test]
fn the_registry_has_the_encoder() {
    let codecs = CodecRegistry::new();
    assert_eq!(codecs.is_lossy(uids::JPEG2000_LOSSLESS), Some(false));
    assert_eq!(codecs.is_lossy(uids::JPEG2000), None);
    assert!(!Jpeg2000Encoder::new().is_lossy());
}

// Covers: REQ-CODEC-0008
#[test]
fn the_ratio_of_a_flat_image_is_high() {
    let image = mono((64, 64), 12, false);
    let frame = image.frame(&[1234; 64 * 64], 0);
    let encoded = try_encode(SYNTAX, &image.set(), &frame).unwrap();
    assert!(encoded.ratio() > 50.0, "{}", encoded.ratio());
}
