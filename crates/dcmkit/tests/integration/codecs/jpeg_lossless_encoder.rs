//! The encoder of JPEG Lossless, process 14 with selection value 1 (REQ-CODEC-0006, ITU-T T.81 Annex
//! H), by what the library's decoder and a reader of these tests make of its codestreams, and by
//! codestreams written down.

use std::fmt::Write as _;

use dcmkit::codecs::{
    CodecError, CodecRegistry, Compression, EncodedFrame, FrameSamples, JpegDecoder, JpegError,
    PixelDescription, PlanarConfiguration,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, Value};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::jpeg::decode_as;

const SYNTAXES: [&str; 2] = [uids::JPEG_LOSSLESS_SV1, uids::JPEG_LOSSLESS];

/// What a data set of the tests says about an image.
#[derive(Debug, Clone)]
struct Image {
    term: &'static str,
    /// 0 or 1 for color, the Planar Configuration.
    planar: u16,
    size: (u16, u16),
    allocated: u16,
    stored: u16,
    high_bit: u16,
    signed: bool,
}

impl Image {
    fn components(&self) -> usize {
        match self.term {
            "MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR" => 1,
            _ => 3,
        }
    }

    fn set(&self) -> Dataset<'static> {
        let mut set = Dataset::new();
        let components = u16::try_from(self.components()).unwrap();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, components),
            (tags::ROWS, self.size.0),
            (tags::COLUMNS, self.size.1),
            (tags::BITS_ALLOCATED, self.allocated),
            (tags::BITS_STORED, self.stored),
            (tags::HIGH_BIT, self.high_bit),
            (tags::PIXEL_REPRESENTATION, self.signed.into()),
        ] {
            set.set_u16s(tag, &[value]).unwrap();
        }
        if components > 1 {
            set.set_u16s(tags::PLANAR_CONFIGURATION, &[self.planar])
                .unwrap();
        }
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, self.term)
            .unwrap();
        set
    }

    /// The image of `description`, as the encoder says it has become.
    fn of(description: &PixelDescription) -> Self {
        let planar = description.planar_configuration();
        Self {
            term: match description.photometric_interpretation().as_str() {
                "MONOCHROME1" => "MONOCHROME1",
                "MONOCHROME2" => "MONOCHROME2",
                "PALETTE COLOR" => "PALETTE COLOR",
                "RGB" => "RGB",
                "YBR_FULL" => "YBR_FULL",
                other => panic!("{other}"),
            },
            planar: u16::from(planar == Some(PlanarConfiguration::ColorByPlane)),
            size: (description.rows(), description.columns()),
            allocated: description.bits_allocated(),
            stored: description.bits_stored(),
            high_bit: description.high_bit(),
            signed: description.sample_type() == dcmkit::codecs::SampleType::Signed,
        }
    }

    /// A native frame of these samples, color by pixel, in cells that have `filler` in the bits
    /// that are not stored.
    fn frame(&self, samples: &[u16], filler: u16) -> Vec<u8> {
        let components = self.components();
        let len = samples.len();
        let (rows, columns) = (usize::from(self.size.0), usize::from(self.size.1));
        let ordered: Vec<u16> = if self.planar == 1 {
            (0..len)
                .map(|at| {
                    let (plane, pixel) = (at / (rows * columns), at % (rows * columns));
                    samples[pixel * components + plane]
                })
                .collect()
        } else {
            samples.to_vec()
        };
        let shift = self.high_bit + 1 - self.stored;
        let field = (u16::MAX >> (16 - self.stored)) << shift;
        let cells = ordered
            .iter()
            .map(|sample| (sample << shift & field) | (filler & !field));
        if self.allocated == 8 {
            cells.map(|cell| cell.to_le_bytes()[0]).collect()
        } else {
            cells.flat_map(u16::to_le_bytes).collect()
        }
    }
}

/// The numbers of the samples of a frame, color by pixel.
fn numbers(frame: &[u8], image: &Image) -> Vec<i32> {
    let description = PixelDescription::of(&image.set()).unwrap();
    let samples = FrameSamples::of(frame, &description).unwrap();
    samples.to_vec(PlanarConfiguration::ColorByPixel).unwrap()
}

fn try_encode(
    syntax: &str,
    set: &Dataset<'static>,
    frame: &[u8],
) -> Result<EncodedFrame, CodecError> {
    CodecRegistry::new().encode(syntax, frame, &PixelDescription::of(set).unwrap())
}

/// The frame encoded as `syntax` and decoded: the numbers of its samples, color by pixel, and the
/// codestream. Checks the description that the encoder gives, and that the decoder finds nothing
/// wrong with it.
fn round_trip(syntax: &str, image: &Image, frame: &[u8]) -> (Vec<i32>, Vec<u8>) {
    let encoded = try_encode(syntax, &image.set(), frame).unwrap();
    assert_eq!(*encoded.compression(), Compression::Lossless);
    let of = encoded.description();
    let expected = Image {
        planar: 0,
        allocated: if image.stored <= 8 { 8 } else { 16 },
        high_bit: image.stored - 1,
        ..image.clone()
    };
    assert_eq!(Image::of(of).term, image.term);
    assert_eq!(*of, PixelDescription::of(&expected.set()).unwrap());

    let stream = encoded.fragments().concat();
    let (data, decoded, found) =
        decode_as(syntax, JpegDecoder::new(), &expected.set(), &stream).unwrap();
    assert_eq!(found, []);
    assert_eq!(decoded, *of, "the decoder returns the frame as described");
    (numbers(&data, &expected), stream)
}

fn codestream(set: &Image, frame: &[u8]) -> Vec<u8> {
    round_trip(SYNTAXES[0], set, frame).1
}

const TERMS: [(&str, bool); 5] = [
    ("MONOCHROME1", true),
    ("MONOCHROME2", true),
    ("PALETTE COLOR", false),
    ("RGB", false),
    ("YBR_FULL", false),
];

/// Samples of up to 16 bits, with the extremes and the runs that make large and small differences
/// likelier than noise would.
fn content(len: usize) -> impl Strategy<Value = Vec<u16>> {
    let sample = prop_oneof![
        3 => any::<u16>(),
        1 => Just(0),
        1 => Just(u16::MAX),
        1 => Just(0x8000),
        1 => Just(0x7FFF),
    ];
    let runs = vec((sample, 1_usize..9), 1..=len).prop_map(move |runs| {
        let all: Vec<u16> = runs
            .iter()
            .flat_map(|(sample, run)| std::iter::repeat_n(*sample, *run))
            .collect();
        all.into_iter().cycle().take(len).collect::<Vec<u16>>()
    });
    prop_oneof![vec(any::<u16>(), len), runs]
}

fn images() -> impl Strategy<Value = (Image, Vec<u16>, u16)> {
    (
        select(TERMS.to_vec()),
        2_u16..=16,
        any::<bool>(),
        (1_u16..=12, 1_u16..=12),
        any::<bool>(),
        any::<bool>(),
        0_u16..=8,
    )
        .prop_flat_map(|(term, stored, wide, size, signed, plane, extra)| {
            let (term, may_be_signed) = term;
            let allocated = if stored > 8 || wide { 16 } else { 8 };
            let high_bit = (stored - 1 + extra).min(allocated - 1);
            let image = Image {
                term,
                planar: u16::from(plane),
                size,
                allocated,
                stored,
                high_bit,
                signed: signed && may_be_signed,
            };
            let len = usize::from(size.0) * usize::from(size.1) * image.components();
            (Just(image), content(len), any::<u16>())
        })
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    /// Any frame that the encoder takes comes back with the same samples, whatever its High Bit,
    /// the other bits of its cells and its order of color.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_frame_is_decoded_to_its_samples((image, samples, filler) in images()) {
        let frame = image.frame(&samples, filler);
        let expected = numbers(&frame, &image);
        for syntax in SYNTAXES {
            let (decoded, _) = round_trip(syntax, &image, &frame);
            prop_assert_eq!(&decoded, &expected);
        }
    }
}

/// The reader of the entropy-coded data of a lossless scan of one Huffman table, made from T.81
/// §F.2.2, Annex C and §H.1.2.2, apart from the library's decoder. It returns the differences.
fn differences(stream: &[u8], samples: usize) -> (Vec<i32>, Vec<(u8, u8)>) {
    let mut rest = &stream[2..];
    let mut counts = [0_u8; 16];
    let mut values = Vec::new();
    loop {
        let [0xFF, marker, high, low, after @ ..] = rest else {
            panic!("a marker")
        };
        let len = usize::from(u16::from_be_bytes([*high, *low])) - 2;
        let (parameters, after) = after.split_at(len);
        rest = after;
        match marker {
            0xC4 => {
                counts.copy_from_slice(&parameters[1..17]);
                values = parameters[17..].to_vec();
            }
            0xDA => break,
            _ => {}
        }
    }
    // The codes of Annex C: the lengths in order, and each next code one more than the last, then a
    // bit longer.
    let mut codes = Vec::new();
    let (mut code, mut at) = (0_u32, 0);
    for (length, count) in (1..).zip(counts) {
        for _ in 0..count {
            codes.push((length, code, values[at]));
            code += 1;
            at += 1;
        }
        code <<= 1;
    }
    // No code is of 1-bits only (T.81 Annex C).
    for (length, code, _) in &codes {
        assert_ne!(*code, (1 << length) - 1);
    }
    // The marker EOI, and perhaps a byte after it that makes the fragment even.
    let end = rest
        .windows(2)
        .rposition(|pair| pair == [0xFF, 0xD9])
        .unwrap();
    let data = &rest[..end];
    let mut bits = Vec::new();
    let mut bytes = data.iter().peekable();
    while let Some(byte) = bytes.next() {
        if *byte == 0xFF {
            assert_eq!(bytes.next(), Some(&0), "a 0 follows FF");
        }
        bits.extend((0..8).rev().map(|shift| byte >> shift & 1 == 1));
    }
    let mut bits = bits.into_iter();
    let mut found = Vec::new();
    let mut categories = Vec::new();
    for _ in 0..samples {
        let (mut length, mut code) = (0, 0_u32);
        let category = loop {
            code = code << 1 | u32::from(bits.next().expect("bits"));
            length += 1;
            if let Some((_, _, value)) = codes.iter().find(|c| c.0 == length && c.1 == code) {
                break *value;
            }
        };
        // T.81 Table H.2: 16 has the difference 32768 and no extra bits; else F.2.2.1's EXTEND.
        let difference = match category {
            0 => 0,
            16 => 32768,
            _ => {
                let extra = (0..category).fold(0_i32, |all, _| {
                    all << 1 | i32::from(bits.next().expect("bits"))
                });
                if extra >> (category - 1) == 1 {
                    extra
                } else {
                    extra - (1 << category) + 1
                }
            }
        };
        categories.push((category, 0));
        found.push(difference);
    }
    assert!(bits.all(|bit| bit), "the padding is 1-bits");
    (found, categories)
}

fn mono(size: (u16, u16), stored: u16, signed: bool) -> Image {
    Image {
        term: "MONOCHROME2",
        planar: 0,
        size,
        allocated: if stored > 8 { 16 } else { 8 },
        stored,
        high_bit: stored - 1,
        signed,
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_first_sample_of_a_line_is_predicted_by_the_one_above_it() {
    // T.81 §H.1.2.1: half the range for the very first, the sample to the left for the rest of the
    // first line, and for the first of each other line the one above it.
    let image = mono((3, 2), 8, false);
    let frame = image.frame(&[130, 131, 100, 140, 120, 90], 0);
    let stream = codestream(&image, &frame);
    let (found, _) = differences(&stream, 6);
    // Of 3 lines of 2: 130 - 128 and 131 - 130; then 100 - 130, the first of the line before, and
    // not the 131 to the left of it that would be -31; 140 - 100; 120 - 100, the sample above, and
    // 90 - 120.
    assert_eq!(found, [2, 1, -30, 40, 20, -30]);

    // Color, three components: each is predicted by its own.
    let image = Image {
        term: "RGB",
        size: (2, 2),
        ..mono((2, 2), 8, false)
    };
    let frame = image.frame(&[10, 20, 30, 11, 22, 33, 15, 25, 35, 16, 20, 40], 0);
    let (found, _) = differences(&codestream(&image, &frame), 12);
    assert_eq!(
        found,
        [
            10 - 128,
            20 - 128,
            30 - 128,
            1,
            2,
            3,
            15 - 10,
            25 - 20,
            35 - 30,
            1,
            -5,
            5
        ]
    );
}

// Covers: REQ-CODEC-0006
#[test]
fn the_difference_of_32768_is_of_category_16_without_bits_after_it() {
    // 0 after the first prediction 32768, then 32768 after 0: both -32768 in 16 bits, and +32768
    // as T.81 §H.1.2.2 has it.
    let image = mono((1, 2), 16, false);
    let stream = codestream(&image, &image.frame(&[0, 0x8000], 0));
    let (found, categories) = differences(&stream, 2);
    assert_eq!(found, [32768, 32768]);
    assert_eq!(categories, [(16, 0), (16, 0)]);
    // By hand: SOI, SOF3 of precision 16 and 1 line of 2 samples, one Huffman table with one code
    // of 1 bit, 0, for the value 16, the scan header, the two codes 0 and 1-bits that pad, EOI.
    let expected = [
        "FFD8",
        "FFC3000B100001000201011100",
        "FFC400140001000000000000000000000000000000",
        "10",
        "FFDA0008010100010000",
        "3F",
        "FFD9",
    ];
    assert_eq!(hex(&stream), expected.concat());

    // And the difference of -32767, which is of category 15, next to it, and signed samples.
    let image = mono((1, 4), 16, true);
    let frame = image.frame(&[0x8000, 0x7FFF, 0xFFFF, 0], 0);
    let (decoded, stream) = round_trip(SYNTAXES[0], &image, &frame);
    assert_eq!(decoded, [-32768, 32767, -1, 0]);
    let (found, categories) = differences(&stream, 4);
    // 0x8000 - 0x8000, 0x7FFF - 0x8000, 0xFFFF - 0x7FFF = 32768, 0 - 0xFFFF = 1.
    assert_eq!(found, [0, -1, 32768, 1]);
    assert_eq!(
        categories.iter().map(|c| c.0).collect::<Vec<_>>(),
        [0, 1, 16, 1]
    );
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02X}").unwrap();
        text
    })
}

// Covers: REQ-CODEC-0006
#[test]
fn the_table_has_a_code_for_each_of_the_17_categories() {
    // A difference of each category from 0 to 16, in a row of 16-bit samples that wraps.
    let mut samples = vec![0x8000_u16];
    for category in 1..=16_u32 {
        let difference = 1_u32 << (category - 1);
        let next = (u32::from(*samples.last().unwrap()) + difference) % 65536;
        samples.push(u16::try_from(next).unwrap());
    }
    let image = mono((1, 17), 16, false);
    let frame = image.frame(&samples, 0);
    let (decoded, stream) = round_trip(SYNTAXES[0], &image, &frame);
    assert_eq!(
        decoded,
        samples.iter().map(|s| i32::from(*s)).collect::<Vec<_>>()
    );
    let (found, categories) = differences(&stream, 17);
    assert_eq!(found[0], 0);
    let all: Vec<u8> = categories.iter().map(|c| c.0).collect();
    assert_eq!(all, (0..=16).collect::<Vec<u8>>());
}

// Covers: REQ-CODEC-0006
#[test]
fn both_transfer_syntaxes_have_the_same_codestream() {
    let image = mono((5, 7), 12, false);
    let samples: Vec<u16> = (0..35).map(|at| (at * at * 37) % 4096).collect();
    let frame = image.frame(&samples, 0);
    let one = try_encode(SYNTAXES[0], &image.set(), &frame).unwrap();
    let other = try_encode(SYNTAXES[1], &image.set(), &frame).unwrap();
    assert_eq!(one.fragments(), other.fragments());
    // The scan header says the selection value 1, and the frame header SOF3 and the precision 12.
    let stream = one.fragments().concat();
    assert_eq!(stream[2..6], [0xFF, 0xC3, 0, 11]);
    assert_eq!(stream[6], 12);
    let scan = stream
        .windows(2)
        .position(|pair| pair == [0xFF, 0xDA])
        .unwrap();
    assert_eq!(stream[scan + 2..scan + 4], [0, 8]);
    assert_eq!(stream[scan + 7..scan + 10], [1, 0, 0]);
    // Nothing else: no JFIF, no Adobe, no restart interval.
    for marker in [0xE0, 0xEE, 0xDD] {
        assert!(
            !stream.windows(2).any(|pair| pair == [0xFF, marker]),
            "{marker:X}"
        );
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn how_the_samples_lie_changes_nothing() {
    let samples: Vec<u16> = (0_u16..9 * 11 * 3).map(|at| at * 7 % 1000).collect();
    for term in ["RGB", "YBR_FULL"] {
        let by_pixel = Image {
            term,
            planar: 0,
            size: (9, 11),
            allocated: 16,
            stored: 10,
            high_bit: 9,
            signed: false,
        };
        let by_plane = Image {
            planar: 1,
            ..by_pixel.clone()
        };
        let wide = Image {
            high_bit: 15,
            ..by_pixel.clone()
        };
        let one = codestream(&by_pixel, &by_pixel.frame(&samples, 0));
        assert_eq!(codestream(&by_plane, &by_plane.frame(&samples, 0)), one);
        assert_eq!(codestream(&wide, &wide.frame(&samples, 0xFFFF)), one);
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_signed_sample_is_its_bits_stored() {
    let image = mono((1, 4), 12, true);
    // -2048, -1, 0, 2047 in 12 bits.
    let frame = image.frame(&[0x800, 0xFFF, 0, 0x7FF], 0xF000);
    let (decoded, _) = round_trip(SYNTAXES[0], &image, &frame);
    assert_eq!(decoded, [-2048, -1, 0, 2047]);
}

/// The difference of two samples is that of their bits stored, whatever the sign: a signed image and
/// an unsigned one with the same bits have the same codestream.
// Covers: REQ-CODEC-0006
#[test]
fn the_sign_does_not_change_the_codestream() {
    let samples: Vec<u16> = (0..40).map(|at| (at * 811) % 4096).collect();
    let (signed, unsigned) = (mono((5, 8), 12, true), mono((5, 8), 12, false));
    assert_eq!(
        codestream(&signed, &signed.frame(&samples, 0)),
        codestream(&unsigned, &unsigned.frame(&samples, 0))
    );
}

// Covers: REQ-CODEC-0006
#[test]
fn the_longest_sides_are_encoded() {
    let longest = if cfg!(miri) { 300 } else { u16::MAX };
    for size in [(1, longest), (longest, 1)] {
        let image = mono(size, 16, false);
        let samples: Vec<u16> = (0..longest).map(|at| at.wrapping_mul(0x3F1)).collect();
        let (decoded, _) = round_trip(SYNTAXES[0], &image, &image.frame(&samples, 0));
        assert_eq!(
            decoded,
            samples.iter().map(|s| i32::from(*s)).collect::<Vec<_>>()
        );
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_codestream_of_one_pixel_is_the_one_written_by_hand() {
    // T.81 Annex B and H. The sample 128 is half the range of 8 bits, so its difference is 0: one
    // code of one bit, 0, in the table; then bits of 1.
    let image = mono((1, 1), 8, false);
    let expected = [
        "FFD8",
        "FFC3000B080001000101011100",
        "FFC400140001000000000000000000000000000000",
        "00",
        "FFDA0008010100010000",
        "7F",
        "FFD9",
    ];
    assert_eq!(hex(&codestream(&image, &[128])), expected.concat());
}

// Covers: REQ-CODEC-0006
#[test]
fn what_jpeg_lossless_may_not_hold_is_refused() {
    let refused = |image: &Image| {
        let set = image.set();
        let of = PixelDescription::of(&set).unwrap();
        let frame = vec![0; usize::try_from(of.frame_len().unwrap()).unwrap()];
        // The same for both transfer syntaxes.
        let errors = SYNTAXES.map(|syntax| match try_encode(syntax, &set, &frame) {
            Err(CodecError::Unsupported(detail)) => detail
                .downcast_ref::<JpegError>()
                .cloned()
                .expect("a JpegError"),
            other => panic!("{other:?}"),
        });
        assert_eq!(errors[0], errors[1]);
        errors[0].clone()
    };
    let not_permitted = |image: Image| {
        let error = refused(&image);
        assert!(
            matches!(error, JpegError::NotPermitted { .. }),
            "{image:?}: {error:?}"
        );
    };
    let precision = |image: Image| {
        let error = refused(&image);
        assert!(
            matches!(error, JpegError::Precision { .. }),
            "{image:?}: {error:?}"
        );
    };
    for term in ["RGB", "YBR_FULL", "PALETTE COLOR"] {
        let one = Image {
            term,
            ..mono((2, 2), 8, false)
        };
        // Signed color and indices.
        not_permitted(Image {
            signed: true,
            ..one
        });
    }
    for term in ["YBR_FULL_422", "HSV", "MADE UP"] {
        not_permitted(Image {
            term,
            ..mono((2, 2), 8, false)
        });
    }
    // Those that only a compressed frame has are not even native.
    for term in ["YBR_PARTIAL_420", "YBR_ICT", "YBR_RCT"] {
        let set = Image {
            term,
            ..mono((2, 2), 8, false)
        }
        .set();
        let described = PixelDescription::of(&set).unwrap();
        assert!(
            try_encode(SYNTAXES[0], &set, &[0; 12]).is_err(),
            "{described:?}"
        );
    }
    // Bits Stored and Bits Allocated beyond those of JPEG Lossless, 1 bit stored among them.
    for (allocated, stored) in [
        (8, 1),
        (16, 1),
        (32, 12),
        (32, 16),
        (32, 20),
        (32, 32),
        (64, 64),
    ] {
        precision(Image {
            allocated,
            stored,
            high_bit: stored - 1,
            ..mono((2, 2), 8, false)
        });
    }

    let mut floats = mono((2, 2), 8, false).set();
    floats.set_u16s(tags::BITS_ALLOCATED, &[32]).unwrap();
    floats.set_u16s(tags::BITS_STORED, &[32]).unwrap();
    floats.set_u16s(tags::HIGH_BIT, &[31]).unwrap();
    floats.insert(DataElement::new(
        tags::FLOAT_PIXEL_DATA,
        Vr::Of,
        Value::Bytes(vec![0; 16].into()),
    ));
    let of = PixelDescription::of(&floats).unwrap();
    assert_eq!(of.sample_type(), dcmkit::codecs::SampleType::Float);
    match try_encode(SYNTAXES[0], &floats, &[0; 16]) {
        Err(CodecError::Unsupported(detail)) => {
            assert_eq!(detail.downcast_ref(), Some(&JpegError::FloatingPoint));
        }
        other => panic!("{other:?}"),
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_frames_at_the_limits_are_taken() {
    for (term, stored, signed) in [
        ("MONOCHROME1", 2, true),
        ("MONOCHROME2", 16, true),
        ("PALETTE COLOR", 16, false),
        ("RGB", 2, false),
        ("YBR_FULL", 16, false),
    ] {
        let image = Image {
            term,
            ..mono((2, 2), stored, signed)
        };
        let len = 4 * image.components() * if stored > 8 { 2 } else { 1 };
        assert!(
            try_encode(SYNTAXES[0], &image.set(), &vec![0; len]).is_ok(),
            "{term}"
        );
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_frame_of_another_length_is_an_error() {
    let image = mono((4, 4), 8, false);
    for len in [0, 15, 17] {
        assert!(
            try_encode(SYNTAXES[0], &image.set(), &vec![0; len]).is_err(),
            "{len}"
        );
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_ratio_of_a_flat_image_is_high() {
    let image = mono((64, 64), 12, false);
    let frame = image.frame(&[1234; 64 * 64], 0);
    let encoded = try_encode(SYNTAXES[0], &image.set(), &frame).unwrap();
    assert!(encoded.ratio() > 14.0, "{}", encoded.ratio());
}
