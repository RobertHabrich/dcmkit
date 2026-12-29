//! The encoder of JPEG Baseline (REQ-CODEC-0006, ITU-T T.81 process 1), by what the library's decoder
//! makes of its codestreams, and by codestreams written down.

use std::fmt::Write as _;

use dcmkit::codecs::{
    CodecError, CodecRegistry, Compression, EncodedFrame, JpegBaselineEncoder, JpegColor,
    JpegDecoder, JpegError, PixelDescription, SampleError,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, Value};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::jpeg::{decode_as, image};

const SYNTAX: &str = uids::JPEG_BASELINE8_BIT;
const COLORS: [JpegColor; 3] = [JpegColor::Ybr422, JpegColor::Ybr420, JpegColor::Rgb];

/// The attributes of an image of 8-bit samples, color-by-pixel.
fn image_as(term: &str, size: (u16, u16)) -> Dataset<'static> {
    let samples = match term {
        "MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR" => 1,
        _ => 3,
    };
    let mut set = image(samples, size, 8, 8);
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set
}

fn encoder(quality: u8, color: JpegColor) -> JpegBaselineEncoder {
    let encoder = JpegBaselineEncoder::new().with_quality(quality).unwrap();
    encoder.with_color(color)
}

fn try_encode(
    encoder: JpegBaselineEncoder,
    set: &Dataset<'static>,
    frame: &[u8],
) -> Result<EncodedFrame, CodecError> {
    let codecs = CodecRegistry::new().with_encoder(SYNTAX, encoder);
    codecs.encode(SYNTAX, frame, &PixelDescription::of(set).unwrap())
}

fn codestream(with: JpegBaselineEncoder, set: &Dataset<'static>, frame: &[u8]) -> Vec<u8> {
    let encoded = try_encode(with, set, frame).unwrap();
    encoded.fragments().concat()
}

/// The frame encoded and decoded, and the codestream. The data set of the encoded image is made from
/// the description that the encoder gives, and the decoder finds nothing wrong.
fn round_trip(
    with: JpegBaselineEncoder,
    set: &Dataset<'static>,
    frame: &[u8],
) -> (Vec<u8>, String, Vec<u8>) {
    let encoded = try_encode(with, set, frame).unwrap();
    let of = encoded.description();
    assert_eq!(
        (of.bits_allocated(), of.bits_stored(), of.high_bit()),
        (8, 8, 7)
    );
    let set = image_as(
        of.photometric_interpretation().as_str(),
        (of.rows(), of.columns()),
    );
    let stream = encoded.fragments().concat();
    let (data, of, found) = decode_as(SYNTAX, JpegDecoder::new(), &set, &stream).unwrap();
    assert_eq!(found, []);
    let term = of.photometric_interpretation().as_str().to_owned();
    (data, term, stream)
}

fn byte(sample: u32) -> u8 {
    u8::try_from(sample).unwrap()
}

/// The quantization table at the destination 0, which has the first segment.
fn first_table(stream: &[u8]) -> &[u8] {
    assert_eq!(stream[..7], [0xFF, 0xD8, 0xFF, 0xDB, 0, 67, 0]);
    &stream[7..71]
}

/// Checks each block of the components of `decoded`, all at full resolution, against `original`: the
/// transform is orthonormal, and quantization by Q changes a coefficient by Q / 2 at most, the decoder
/// a sample by about 1/2 more.
fn assert_within_bound(
    original: &[u8],
    decoded: &[u8],
    columns: usize,
    count: usize,
    table: &[u8],
) {
    assert_eq!(original.len(), decoded.len());
    let quantized: f64 = table.iter().map(|q| f64::from(*q).powi(2) / 4.0).sum();
    let bound = quantized.sqrt() + 0.502 * 8.0;
    let rows = original.len() / count / columns;
    for component in 0..count {
        for top in (0..rows).step_by(8) {
            for left in (0..columns).step_by(8) {
                let mut squares = 0.0;
                for row in top..(top + 8).min(rows) {
                    for column in left..(left + 8).min(columns) {
                        let at = (row * columns + column) * count + component;
                        squares += (f64::from(original[at]) - f64::from(decoded[at])).powi(2);
                    }
                }
                assert!(squares.sqrt() <= bound, "{} > {bound}", squares.sqrt());
            }
        }
    }
}

proptest! {
    #![proptest_config(proptest_config(192, 2))]

    // Covers: REQ-CODEC-0006
    #[test]
    fn the_loss_is_what_the_quality_permits(
        (rows, columns, noise) in (1_u16..=33, 1_u16..=33).prop_flat_map(|(rows, columns)| {
            let len = usize::from(rows) * usize::from(columns) * 3;
            (Just(rows), Just(columns), vec(any::<u8>(), len))
        }),
        quality in 1_u8..=100,
        gray in select(vec!["MONOCHROME1", "MONOCHROME2"]),
    ) {
        let size = (rows, columns);
        let one = &noise[..noise.len() / 3];
        let (decoded, term, stream) =
            round_trip(encoder(quality, JpegColor::Ybr422), &image_as(gray, size), one);
        prop_assert_eq!(term, gray);
        assert_within_bound(one, &decoded, columns.into(), 1, first_table(&stream));

        let (decoded, term, stream) =
            round_trip(encoder(quality, JpegColor::Rgb), &image_as("RGB", size), &noise);
        prop_assert_eq!(term, "RGB");
        assert_within_bound(&noise, &decoded, columns.into(), 3, first_table(&stream));
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_frame_of_one_color_keeps_it_at_any_size(
        size in (1_u16..=35, 1_u16..=35),
        pixel in any::<[u8; 3]>(),
        color in select(COLORS.to_vec()),
    ) {
        let frame = pixel.repeat(usize::from(size.0) * usize::from(size.1));
        let (decoded, term, _) =
            round_trip(encoder(100, color), &image_as("YBR_FULL", size), &frame);
        prop_assert_eq!(decoded.len(), frame.len());
        if color == JpegColor::Rgb {
            prop_assert_eq!(term, "RGB");
        } else {
            prop_assert_eq!(term, "YBR_FULL");
            for (ours, sample) in decoded.iter().zip(&frame) {
                prop_assert!(ours.abs_diff(*sample) <= 1);
            }
        }
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_shared_chrominance_is_the_mean_of_its_pixels() {
    // CB is 100 and 140 in turn, so 120 for any two of a row; CR changes by row.
    let frame: Vec<u8> = (0..16 * 16)
        .flat_map(|at| [90, [100, 140][at % 2], [60, 80][at / 16 % 2]])
        .collect();
    let set = image_as("YBR_FULL", (16, 16));
    let (decoded, ..) = round_trip(encoder(100, JpegColor::Ybr420), &set, &frame);
    assert!(
        decoded
            .as_chunks::<3>()
            .0
            .iter()
            .all(|p| *p == [90, 120, 70])
    );
    let (decoded, ..) = round_trip(encoder(100, JpegColor::Ybr422), &set, &frame);
    for (at, [_, cb, cr]) in decoded.as_chunks::<3>().0.iter().enumerate() {
        assert_eq!(*cb, 120);
        assert!(cr.abs_diff([60, 80][at / 16 % 2]) <= 1);
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn rgb_becomes_ycbcr_by_the_equations_of_the_standard() {
    // PS3.3 §C.7.6.3.1.2, worked out by hand.
    for (rgb, ybr) in [
        ([255, 0, 0], [76_u8, 85, 255]),
        ([0, 255, 0], [150, 44, 21]),
        ([0, 0, 255], [29, 255, 107]),
        ([255, 255, 255], [255, 128, 128]),
    ] {
        let set = image_as("RGB", (8, 16));
        let (decoded, ..) = round_trip(encoder(100, JpegColor::Ybr422), &set, &rgb.repeat(128));
        for (ours, expected) in decoded.iter().zip(ybr.iter().cycle()) {
            assert!(
                ours.abs_diff(*expected) <= 1,
                "{rgb:?}: {ours}, not {expected}"
            );
        }
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_native_frame_of_4_2_2_is_encoded_as_it_is() {
    // Two pixels are Y1 Y2 CB CR.
    let shared: Vec<u8> = (0..64).flat_map(|at| [at, at + 40, 100, 150]).collect();
    let whole: Vec<u8> = (0..64)
        .flat_map(|at| [at, 100, 150, at + 40, 100, 150])
        .collect();
    let size = (8, 16);
    for color in COLORS {
        let one = codestream(encoder(90, color), &image_as("YBR_FULL_422", size), &shared);
        let other = codestream(encoder(90, color), &image_as("YBR_FULL", size), &whole);
        assert_eq!(one, other, "{color:?}");
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn how_the_samples_lie_changes_nothing() {
    let size = (9, 11);
    let gray: Vec<u8> = (0..99).map(|at| at * 2).collect();
    let expected = codestream(
        JpegBaselineEncoder::new(),
        &image_as("MONOCHROME2", size),
        &gray,
    );
    for high_bit in [7_u16, 10, 15] {
        let mut set = image(1, size, 16, 8);
        set.set_u16s(tags::HIGH_BIT, &[high_bit]).unwrap();
        let cells: Vec<u8> = gray
            .iter()
            .flat_map(|sample| (u16::from(*sample) << (high_bit - 7)).to_le_bytes())
            .collect();
        let encoded = try_encode(JpegBaselineEncoder::new(), &set, &cells).unwrap();
        assert_eq!(encoded.fragments().concat(), expected, "{high_bit}");
    }

    let pixels: Vec<[u8; 3]> = gray.iter().map(|at| [*at, 255 - at, at / 2]).collect();
    let planes: Vec<u8> = (0..3)
        .flat_map(|component| pixels.iter().map(move |pixel| pixel[component]))
        .collect();
    for (term, color) in ["RGB", "YBR_FULL"]
        .into_iter()
        .flat_map(|t| COLORS.map(|c| (t, c)))
    {
        let mut set = image_as(term, size);
        let by_pixel = codestream(encoder(90, color), &set, pixels.as_flattened());
        set.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
        assert_eq!(
            codestream(encoder(90, color), &set, &planes),
            by_pixel,
            "{term} {color:?}"
        );
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_largest_coefficients_have_codes() {
    // At quality 100: DC differences between black and white blocks, and the patterns whose AC
    // coefficients are largest.
    let patterns: [fn(usize, usize) -> bool; 5] = [
        |_, column| column / 8 % 2 == 0,
        |row, column| (row + column) % 2 == 0,
        |_, column| column % 8 < 4,
        |row, _| row % 8 < 4,
        |row, column| (row % 8 < 4) == (column % 8 < 4),
    ];
    for pattern in patterns {
        let frame: Vec<u8> = (0..16 * 32)
            .map(|at| if pattern(at / 32, at % 32) { 255 } else { 0 })
            .collect();
        let set = image_as("MONOCHROME2", (16, 32));
        let (decoded, _, stream) = round_trip(encoder(100, JpegColor::Ybr422), &set, &frame);
        assert_eq!(first_table(&stream), [1; 64]);
        assert_within_bound(&frame, &decoded, 32, 1, &[1; 64]);
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_longest_sides_are_encoded() {
    let longest = if cfg!(miri) { 300 } else { u16::MAX };
    for size in [(1, longest), (longest, 1)] {
        let frame: Vec<u8> = (0..longest)
            .flat_map(|at| [byte((at / 300).into()); 3])
            .collect();
        for color in COLORS {
            let (decoded, ..) = round_trip(encoder(90, color), &image_as("RGB", size), &frame);
            assert_eq!(decoded.len(), frame.len());
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02X}").unwrap();
        text
    })
}

// Covers: REQ-CODEC-0006
#[test]
fn the_codestream_of_one_pixel_is_the_one_written_by_hand() {
    // T.81 Annex B. The sample 128 is 0 after the level shift: the DC difference 0 and the end of the
    // block, for which one code of one bit, 0, is enough in each table; then bits of 1.
    let expected = [
        "FFD8",
        "FFDB004300",
        &"01".repeat(64),
        "FFC0000B080001000101011100",
        "FFC400140001000000000000000000000000000000",
        "00",
        "FFC400141001000000000000000000000000000000",
        "00",
        "FFDA0008010100003F00",
        "3F",
        "FFD9",
        // The fragment is of even length.
        "00",
    ];
    let stream = codestream(
        encoder(100, JpegColor::Ybr422),
        &image_as("MONOCHROME2", (1, 1)),
        &[128],
    );
    assert_eq!(hex(&stream), expected.concat());
}

/// What a color image gives, so that a change of any rounding or table shows.
// Covers: REQ-CODEC-0006
#[test]
fn the_codestream_of_an_image_stays_the_same() {
    let frame: Vec<u8> = (0_u32..18 * 19)
        .flat_map(|at| [at * 7 % 256, at * at % 251, at / 2])
        .map(byte)
        .collect();
    let set = image_as("RGB", (18, 19));
    let digests = COLORS.map(|color| {
        let stream = codestream(encoder(50, color), &set, &frame);
        // FNV-1a.
        let digest = stream.iter().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3)
        });
        (stream.len(), digest)
    });
    assert_eq!(
        digests,
        [
            (570, 8_748_502_101_768_669_191),
            (552, 7_736_690_517_809_580_670),
            (564, 3_997_324_834_223_214_448)
        ]
    );
}

// Covers: REQ-CODEC-0006
#[test]
fn every_registry_encodes_and_tells_the_ratio() {
    let set = image_as("RGB", (40, 40));
    let of = PixelDescription::of(&set).unwrap();
    let frame = [10, 200, 90].repeat(1600);
    let encoded = CodecRegistry::new().encode(SYNTAX, &frame, &of).unwrap();
    let [fragment] = encoded.fragments() else {
        panic!("one fragment")
    };
    // The ratio does not count a byte that makes the length even.
    let len = codestream(JpegBaselineEncoder::default(), &set, &frame).len();
    assert_eq!(fragment.len(), len);
    assert!(
        (encoded.ratio() - 4800.0 / f64::from(u32::try_from(len).unwrap())).abs() < 0.1,
        "{}",
        encoded.ratio()
    );
    assert_eq!(
        *encoded.compression(),
        Compression::Lossy {
            method: "ISO_10918_1".into()
        }
    );
    assert_eq!(
        encoded.description().photometric_interpretation().as_str(),
        "YBR_FULL_422"
    );
}

// Covers: REQ-CODEC-0006
#[test]
fn a_better_quality_is_nearer_and_longer() {
    let frame: Vec<u8> = (0_u32..64 * 64)
        .map(|at| byte(at * at / 77 % 256))
        .collect();
    let set = image_as("MONOCHROME2", (64, 64));
    let mut last = (f64::MAX, 0);
    for quality in [1, 25, 50, 75, 90, 100] {
        let (decoded, _, stream) = round_trip(encoder(quality, JpegColor::Ybr422), &set, &frame);
        let pairs = frame.iter().zip(&decoded);
        let squares: f64 = pairs.map(|(a, b)| f64::from(a.abs_diff(*b)).powi(2)).sum();
        assert!(squares < last.0 && stream.len() > last.1, "{quality}");
        last = (squares, stream.len());
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_quality_outside_1_to_100_is_an_error() {
    for quality in [0, 101, 255] {
        assert_eq!(
            JpegBaselineEncoder::new().with_quality(quality),
            Err(JpegError::Quality { quality })
        );
    }
    // As the error of a codec, it does not say that a codestream is damaged.
    let error = CodecError::from(JpegError::Quality { quality: 0 });
    assert!(matches!(error, CodecError::Unsupported(_)), "{error:?}");
    assert!(JpegBaselineEncoder::new().with_quality(1).is_ok());
    assert_eq!(
        JpegBaselineEncoder::new().with_quality(90),
        Ok(JpegBaselineEncoder::default())
    );
}

// Covers: REQ-CODEC-0006
#[test]
fn what_jpeg_baseline_may_not_hold_is_refused() {
    let refused = |set: &Dataset<'static>| {
        let of = PixelDescription::of(set).unwrap();
        let frame = vec![0; usize::try_from(of.frame_len().unwrap()).unwrap()];
        match try_encode(JpegBaselineEncoder::new(), set, &frame) {
            Err(CodecError::Unsupported(detail)) => detail,
            other => panic!("{other:?}"),
        }
    };
    let not_permitted = |set: &Dataset<'static>| {
        let detail = refused(set);
        let error = detail.downcast_ref::<JpegError>();
        assert!(
            matches!(error, Some(JpegError::NotPermitted { .. })),
            "{detail:?}"
        );
    };
    for term in ["PALETTE COLOR", "HSV", "MADE UP"] {
        not_permitted(&image_as(term, (2, 2)));
    }
    // Those that only a compressed frame has are not even native.
    for term in ["YBR_PARTIAL_422", "YBR_ICT", "YBR_RCT"] {
        let set = image_as(term, (2, 2));
        assert!(try_encode(JpegBaselineEncoder::new(), &set, &[0; 12]).is_err());
    }
    for (allocated, stored) in [(8, 1), (8, 7), (16, 9), (16, 12), (16, 16), (32, 32)] {
        not_permitted(&image(1, (2, 2), allocated, stored));
    }
    let mut signed = image(1, (2, 2), 8, 8);
    signed.set_u16s(tags::PIXEL_REPRESENTATION, &[1]).unwrap();
    not_permitted(&signed);

    let mut floats = image(1, (2, 2), 32, 32);
    floats.insert(DataElement::new(
        tags::FLOAT_PIXEL_DATA,
        Vr::Of,
        Value::Bytes(vec![0; 16].into()),
    ));
    let detail = refused(&floats);
    assert_eq!(detail.downcast_ref(), Some(&JpegError::FloatingPoint));

    let mut by_plane = image_as("YBR_FULL_422", (2, 2));
    by_plane.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
    assert!(matches!(
        refused(&by_plane).downcast_ref::<SampleError>(),
        Some(SampleError::SharedByPlane { .. })
    ));
}

// Covers: REQ-CODEC-0006
#[test]
fn a_frame_of_another_length_is_an_error() {
    let set = image_as("RGB", (4, 4));
    for len in [0, 47, 50] {
        assert!(
            try_encode(JpegBaselineEncoder::new(), &set, &vec![0; len]).is_err(),
            "{len}"
        );
    }
}
