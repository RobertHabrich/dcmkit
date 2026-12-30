//! The decoder of JPEG-LS (REQ-CODEC-0007, ITU-T T.87). The codestreams are the examples of T.87, or
//! written by an encoder for these tests that is apart from the library (`jpeg_ls_encoder`).

use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, Contradiction, DecodeLimits, Decoder,
    ImageFrameError, ImageFrames, JpegLsDecoder, JpegLsError, PhotometricInterpretation,
    PixelDescription, PlanarConfiguration, SampleType,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::jpeg::{NO_END, Outcome, decode_as, image, other, stream};
use super::jpeg_encoder::{identifier, segment};
use super::jpeg_ls_encoder::{Encoder, Scan, Stated, seeds};

/// Figure H.2 of T.87, the example of §H.3.
pub(super) const EXAMPLE: [u8; 57] = [
    0xFF, 0xD8, 0xFF, 0xF7, 0x00, 0x0B, 0x08, 0x00, 0x04, 0x00, 0x04, 0x01, 0x01, 0x11, 0x00, 0xFF,
    0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x6C, 0x80, 0x20, 0x8E,
    0x01, 0xC0, 0x00, 0x00, 0x57, 0x40, 0x00, 0x00, 0x6E, 0xE6, 0x00, 0x00, 0x01, 0xBC, 0x18, 0x00,
    0x00, 0x05, 0xD8, 0x00, 0x00, 0x91, 0x60, 0xFF, 0xD9,
];
pub(super) const EXAMPLE_IMAGE: [u8; 16] = [
    0, 0, 90, 74, 68, 50, 43, 205, 64, 145, 145, 145, 100, 145, 145, 145,
];

fn image_of(encoder: &Encoder) -> Dataset<'static> {
    let number = |number: usize| u16::try_from(number).unwrap();
    let precision = u16::from(encoder.precision);
    image(
        number(encoder.planes.len()),
        (number(encoder.height), number(encoder.width)),
        precision.next_multiple_of(8),
        precision,
    )
}

/// The native frame of these components, in cells of `cell` bytes.
fn frame_of(planes: &[Vec<u16>], cell: usize) -> Vec<u8> {
    (0..planes[0].len())
        .flat_map(|at| planes.iter().map(move |plane| plane[at]))
        .flat_map(|sample| u64::from(sample).to_le_bytes().into_iter().take(cell))
        .collect()
}

fn decode(set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    decode_as(
        uids::JPEGLS_NEAR_LOSSLESS,
        JpegLsDecoder::new(),
        set,
        stream,
    )
}

fn decode_filled(set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    let decoder = JpegLsDecoder::new().with_missing_filled(true);
    decode_as(uids::JPEGLS_NEAR_LOSSLESS, decoder, set, stream)
}

/// The frame of a codestream in which nothing is wrong.
fn decoded(set: &Dataset<'static>, stream: &[u8]) -> Vec<u8> {
    let (data, description, found) = decode(set, stream).unwrap();
    assert_eq!(description, PixelDescription::of(set).unwrap());
    assert_eq!(found, []);
    data
}

/// The error of the codec, and whether it is `Malformed`.
fn error(result: Outcome) -> (JpegLsError, bool) {
    let (detail, malformed) = match result {
        Err(CodecError::Malformed(detail)) => (detail, true),
        Err(CodecError::Unsupported(detail)) => (detail, false),
        other => panic!("{other:?}"),
    };
    let detail = detail
        .downcast_ref::<JpegLsError>()
        .expect("the codec's own");
    (detail.clone(), malformed)
}

/// What the codec says is wrong with the codestream, however lenient it is.
fn malformed(set: &Dataset<'static>, stream: &[u8]) -> JpegLsError {
    let (strict, malformed) = error(decode(set, stream));
    assert!(malformed, "{strict:?}");
    assert_eq!(error(decode_filled(set, stream)), (strict.clone(), true));
    strict
}

/// What the codec says is missing, which it fills if asked to.
fn incomplete(set: &Dataset<'static>, stream: &[u8]) -> (JpegLsError, Vec<u8>, Vec<Contradiction>) {
    let (strict, malformed) = error(decode(set, stream));
    assert!(malformed, "{strict:?}");
    let (data, _, found) = decode_filled(set, stream).unwrap();
    (strict, data, found)
}

/// What the codec does not take, however lenient it is.
fn unsupported(set: &Dataset<'static>, stream: &[u8]) -> JpegLsError {
    let (strict, malformed) = error(decode(set, stream));
    assert!(!malformed, "{strict:?}");
    assert_eq!(error(decode_filled(set, stream)), (strict.clone(), false));
    strict
}

/// A frame header with components of these identifiers and sampling factors.
fn sof55(precision: u8, lines: u16, columns: u16, components: &[(u8, u8)]) -> Vec<u8> {
    let mut parameters = vec![precision];
    parameters.extend(lines.to_be_bytes());
    parameters.extend(columns.to_be_bytes());
    parameters.push(u8::try_from(components.len()).unwrap());
    for (id, sampling) in components {
        parameters.extend([*id, *sampling, 0]);
    }
    segment(0xF7, &parameters)
}

/// A scan header with these components, without mapping tables, and NEAR, ILV and Al.
fn sos(components: &[u8], last: [u8; 3]) -> Vec<u8> {
    let mut parameters = vec![u8::try_from(components.len()).unwrap()];
    for id in components {
        parameters.extend([*id, 0]);
    }
    parameters.extend(last);
    segment(0xDA, &parameters)
}

/// A segment with preset coding parameters.
fn presets(parameters: [u16; 5]) -> Vec<u8> {
    let parameters = parameters.into_iter().flat_map(u16::to_be_bytes);
    segment(
        0xF8,
        &std::iter::once(1).chain(parameters).collect::<Vec<_>>(),
    )
}

/// A segment with the size of an image, each number in two bytes.
fn size(lines: u16, columns: u16) -> Vec<u8> {
    let [lines, columns] = [lines, columns].map(u16::to_be_bytes);
    segment(0xF8, &[&[4, 2][..], &lines, &columns].concat())
}

const ONE: &[(u8, u8)] = &[(1, 0x11)];
const THREE: &[(u8, u8)] = &[(1, 0x11), (2, 0x11), (3, 0x11)];
const SCAN: [u8; 3] = [0; 3];

/// An image of 1 line of 2 pixels that are 0: a run to the end of the line, after which 6 bits pad.
const ZEROS: &[u8] = &[0b1100_0000];

/// The place of `bytes` in `stream`.
fn find(stream: &[u8], bytes: &[u8]) -> usize {
    let mut windows = stream.windows(bytes.len());
    windows.position(|window| window == bytes).unwrap()
}

/// Samples of every size, few of them alike, all but the first ones above 255.
fn rough(precision: u8, width: usize, height: usize, components: usize) -> Encoder {
    let most = (1_usize << precision) - 1;
    let plane = |component: usize| {
        let sample = |at: usize| most - (at * at * 37 + at * component * 5) % (most / 2);
        (0..width * height)
            .map(|at| u16::try_from(sample(at)).unwrap())
            .collect()
    };
    Encoder::new(
        precision,
        width,
        height,
        (0..components).map(plane).collect(),
    )
}

// Covers: REQ-CODEC-0007
#[test]
fn the_example_of_the_standard_is_decoded_and_encoded() {
    let example = &EXAMPLE;
    assert_eq!(decoded(&image(1, (4, 4), 8, 8), example), EXAMPLE_IMAGE);
    let plane = EXAMPLE_IMAGE.map(u16::from).to_vec();
    assert_eq!(Encoder::new(8, 4, 4, vec![plane]).encode(), example);
}

// Three codestreams of a second encoder, which the reviewer of the decoder wrote from the text of T.87.
// It shares no code with the decoder or `jpeg_ls_encoder`, which its author had read. Other decoders
// do not confirm these cases: they refuse them, or decode them otherwise than T.87 has it, so that two
// readings of the text are all there is.

/// 8 bits, 3 components, sample-interleaved, 10 by 9 pixels, lossless, with a RESET of 4: the counts of the
/// contexts are halved over and over, in regular mode and where a run is interrupted.
const SHORT_RESET: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xF7, 0x00, 0x11, 0x08, 0x00, 0x09, 0x00, 0x0A, 0x03, 0x01, 0x11, 0x00, 0x02,
    0x11, 0x00, 0x03, 0x11, 0x00, 0xFF, 0xF8, 0x00, 0x0D, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x04, 0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x00,
    0x02, 0x00, 0x44, 0x52, 0x55, 0xB2, 0xBC, 0xEE, 0xE0, 0x08, 0xC0, 0x17, 0xF9, 0x5E, 0x52, 0x31,
    0x3C, 0x03, 0x1C, 0x2C, 0xAC, 0x92, 0x45, 0x42, 0x16, 0x24, 0x00, 0x00, 0x03, 0xF8, 0xF9, 0x7A,
    0xF3, 0x80, 0x00, 0x00, 0xF9, 0x00, 0x00, 0x00, 0xFE, 0x00, 0x00, 0x00, 0xFF, 0x15, 0x29, 0x2F,
    0x00, 0x00, 0x01, 0xFD, 0x01, 0xD8, 0xF3, 0xC0, 0x00, 0x00, 0x7F, 0x40, 0x74, 0x3B, 0x48, 0x92,
    0x28, 0x9E, 0x2C, 0x55, 0x81, 0x0C, 0xB3, 0x98, 0x00, 0x00, 0x0F, 0xE0, 0x0E, 0x47, 0x59, 0x63,
    0x44, 0x93, 0x97, 0x7B, 0xB5, 0xDE, 0x77, 0xC2, 0xBC, 0x00, 0x02, 0x1C, 0x14, 0xF5, 0x47, 0xED,
    0x64, 0xDA, 0x40, 0x00, 0x00, 0x3E, 0x40, 0x00, 0x00, 0x3F, 0x0F, 0x18, 0x2A, 0x00, 0x00, 0x03,
    0xC4, 0x30, 0xB7, 0xC0, 0x39, 0x17, 0xE5, 0xC4, 0x92, 0x95, 0x28, 0x00, 0x07, 0x40, 0x00, 0x00,
    0x7F, 0x07, 0xB8, 0xB0, 0x00, 0x00, 0x0E, 0xE8, 0xB8, 0xDA, 0x95, 0x22, 0x6A, 0x73, 0x9C, 0x00,
    0x00, 0x07, 0xE5, 0xF0, 0xF6, 0x5E, 0xC0, 0xFF, 0xD9,
];
/// What it decodes to.
const SHORT_RESET_IMAGE: &[u8] = &[
    0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 1, 2, 3, 1, 2, 3, 1, 2, 3, 1, 2, 3, 1, 2, 3, 6, 7, 8, 255,
    255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1, 2, 3, 1, 2, 3, 1, 2, 3, 1, 2, 3, 1,
    2, 3, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1, 2, 3, 1, 2,
    3, 4, 2, 3, 1, 0, 3, 1, 2, 3, 128, 129, 130, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 1, 2, 3, 126, 129, 130, 126, 129, 130, 128, 129, 130, 128, 129, 130,
    128, 129, 130, 128, 129, 130, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 254, 255, 255,
    255, 255, 255, 255, 255, 252, 253, 254, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    246, 247, 248, 248, 249, 250, 247, 248, 249, 238, 239, 240, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 246, 247, 248, 243, 244, 245, 242, 243, 244, 114, 118, 116, 114, 115,
    116, 0, 1, 2, 255, 255, 255, 255, 255, 255, 255, 255, 255, 253, 255, 255, 246, 247, 248, 243,
    244, 245, 242, 243, 244, 244, 245, 246, 244, 245, 246, 241, 242, 243, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 255, 255, 252, 253, 254, 124, 125, 126, 124, 125, 126,
];

/// 8 bits, 12 by 9 pixels, lossless, with a MAXVAL of 100 and the default thresholds.
const LOW_MAXVAL: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xF7, 0x00, 0x0B, 0x08, 0x00, 0x09, 0x00, 0x0C, 0x01, 0x01, 0x11, 0x00, 0xFF,
    0xF8, 0x00, 0x0D, 0x01, 0x00, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA,
    0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x66, 0x00, 0x00, 0x03, 0x62,
    0x10, 0x85, 0x55, 0x4C, 0x70, 0x00, 0x00, 0x1A, 0x65, 0x0A, 0xA0, 0xFA, 0x00, 0x00, 0x03, 0x8C,
    0x00, 0x00, 0x0D, 0xC0, 0x00, 0x00, 0x38, 0xAB, 0x5E, 0x00, 0x3F, 0xC0, 0x00, 0x00, 0xD7, 0xA8,
    0x00, 0x00, 0x0D, 0x3E, 0x00, 0x00, 0x03, 0x82, 0x18, 0x26, 0xAE, 0x01, 0x00, 0x60, 0x02, 0x90,
    0xA0, 0x00, 0x00, 0x71, 0xC4, 0x00, 0x00, 0x07, 0x08, 0x00, 0x00, 0x1C, 0x66, 0x05, 0x0F, 0x18,
    0x00, 0x00, 0x00, 0xE1, 0x44, 0x03, 0x06, 0x70, 0x00, 0x00, 0x1C, 0x51, 0x60, 0x01, 0x60, 0x03,
    0x00, 0x00, 0x03, 0x8E, 0x40, 0x00, 0x00, 0x6F, 0xCA, 0xC0, 0x20, 0x00, 0x00, 0x34, 0x00, 0x00,
    0x00, 0xD1, 0xCE, 0x00, 0x00, 0x06, 0x90, 0x00, 0x00, 0x19, 0x90, 0xD0, 0x00, 0x40, 0x00, 0x00,
    0x6E, 0x00, 0x00, 0x01, 0xB8, 0x00, 0x00, 0x06, 0xE4, 0x00, 0xFF, 0xD9,
];
/// What it decodes to.
const LOW_MAXVAL_IMAGE: &[u8] = &[
    55, 55, 100, 100, 100, 100, 99, 99, 99, 100, 100, 97, 97, 99, 99, 100, 100, 99, 100, 100, 100,
    100, 50, 97, 47, 49, 49, 49, 48, 47, 47, 100, 100, 100, 100, 100, 91, 91, 91, 49, 49, 48, 100,
    100, 100, 100, 100, 100, 50, 54, 54, 49, 46, 37, 100, 100, 100, 99, 100, 100, 100, 100, 51,
    100, 100, 97, 100, 100, 100, 100, 100, 100, 99, 100, 100, 91, 100, 91, 91, 91, 41, 40, 37, 87,
    87, 37, 37, 38, 100, 91, 91, 91, 41, 41, 46, 46, 46, 43, 42, 0, 0, 2, 2, 91, 88, 41, 100, 100,
];

/// 12 bits, 12 by 9 pixels, with a MAXVAL of 1500, a NEAR of 3 and the default thresholds.
const LOW_MAXVAL_NEAR: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xF7, 0x00, 0x0B, 0x0C, 0x00, 0x09, 0x00, 0x0C, 0x01, 0x01, 0x11, 0x00, 0xFF,
    0xF8, 0x00, 0x0D, 0x01, 0x05, 0xDC, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA,
    0x00, 0x08, 0x01, 0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1D, 0x58, 0x00, 0x00,
    0x00, 0x00, 0x3A, 0x50, 0x20, 0x82, 0x08, 0x42, 0x10, 0x80, 0x00, 0x00, 0x00, 0x00, 0xE9, 0xC8,
    0x1F, 0x45, 0x40, 0x00, 0x58, 0x55, 0x82, 0x10, 0x84, 0x60, 0x00, 0x0B, 0xE2, 0x9C, 0x10, 0x00,
    0x05, 0xA5, 0x00, 0x00, 0x00, 0x00, 0x1D, 0x58, 0x0C, 0x53, 0x89, 0x40, 0x9D, 0x30, 0x00, 0x00,
    0x00, 0x01, 0xD5, 0x80, 0x00, 0x00, 0x00, 0x03, 0xA6, 0x1A, 0xB3, 0x40, 0xE0, 0x50, 0x00, 0x00,
    0x00, 0x01, 0xD5, 0x83, 0xE9, 0x00, 0x00, 0x00, 0x00, 0x0E, 0xA4, 0x10, 0x81, 0xB6, 0x00, 0x00,
    0x00, 0x00, 0x3A, 0xD2, 0x00, 0x00, 0x00, 0x00, 0x1D, 0x69, 0x4B, 0x00, 0x00, 0x00, 0x00, 0x0E,
    0x90, 0x00, 0x00, 0x00, 0x00, 0xE9, 0xC0, 0x2D, 0x20, 0x00, 0x00, 0x00, 0x01, 0xD4, 0x90, 0x08,
    0x00, 0x00, 0x00, 0x00, 0x74, 0x80, 0xD0, 0x6B, 0x42, 0xFF, 0xD9,
];
/// What it decodes to.
const LOW_MAXVAL_NEAR_IMAGE: &[u16] = &[
    756, 756, 1498, 1499, 1500, 1500, 1500, 1500, 1500, 1500, 1500, 1500, 1498, 1498, 1499, 1499,
    1499, 1499, 1499, 1499, 1499, 1499, 750, 1498, 750, 750, 751, 751, 751, 744, 744, 1500, 1500,
    1500, 1500, 1500, 1492, 1493, 1494, 746, 746, 751, 1500, 1499, 1499, 1499, 1499, 1499, 749,
    757, 751, 748, 748, 737, 1500, 1500, 1500, 1500, 1500, 1500, 1498, 1498, 750, 1499, 1499, 1495,
    1498, 1498, 1498, 1498, 1498, 1498, 1496, 1500, 1500, 1491, 1498, 1488, 1491, 1491, 742, 743,
    737, 1487, 1489, 737, 737, 737, 1500, 1489, 1489, 1489, 742, 744, 745, 745, 747, 740, 740, 0,
    0, 0, 2, 1492, 1487, 743, 1499, 1500,
];

// Covers: REQ-CODEC-0007
#[test]
fn codestreams_of_a_second_encoder_are_decoded() {
    let set = image(3, (9, 10), 8, 8);
    assert_eq!(decoded(&set, SHORT_RESET), SHORT_RESET_IMAGE);
    let set = image(1, (9, 12), 8, 8);
    assert_eq!(decoded(&set, LOW_MAXVAL), LOW_MAXVAL_IMAGE);
    let set = image(1, (9, 12), 16, 12);
    let expected = frame_of(&[LOW_MAXVAL_NEAR_IMAGE.to_vec()], 2);
    assert_eq!(decoded(&set, LOW_MAXVAL_NEAR), expected);
}

/// T.87 §H.4.5, an image of indices to a mapping table, whose meaning is not defined. Without the
/// table, the indices are decoded.
// Covers: REQ-CODEC-0007
#[test]
fn the_example_with_a_mapping_table_is_not_supported() {
    let table = [5, 3, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0xFF];
    let lse = segment(0xF8, &[&[2][..], &table].concat());
    let of = |table: u8| {
        stream(&[
            &sof55(2, 4, 3, ONE),
            &lse,
            &segment(0xDA, &[1, 1, table, 0, 0, 0]),
            &[0xDB, 0x95, 0xF0],
        ])
    };
    let set = image(1, (4, 3), 8, 2);
    assert_eq!(
        unsupported(&set, &of(5)),
        JpegLsError::MappingTable {
            component: 1,
            table: 5,
            offset: 40
        }
    );
    assert_eq!(decoded(&set, &of(0)), [0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 3, 3]);
}

/// The ways to put `count` components into scans, and how those of a scan are interleaved.
fn scans(count: usize, bits: [u8; 2], nears: [i32; 4]) -> Vec<Scan> {
    let mut scans: Vec<Scan> = Vec::new();
    for component in 0..count {
        let joined = bits[0] >> component & 1 == 1;
        match scans.last_mut() {
            Some(scan) if joined && scan.components.len() < 4 => scan.components.push(component),
            _ => scans.push(Scan::of([component])),
        }
    }
    for (nth, scan) in scans.iter_mut().enumerate() {
        scan.near = nears[nth % 4];
        if scan.components.len() > 1 {
            scan.interleave = 1 + (bits[1] >> nth & 1);
        }
    }
    scans
}

/// Any image the encoder can write, and any way it can write it.
fn encoder() -> impl Strategy<Value = Encoder> {
    let shape = (2_u8..=16, 1_usize..=5, 1_usize..=14, 1_usize..=6);
    shape
        .prop_flat_map(|(precision, components, width, height)| {
            let most = u16::MAX >> (16 - precision);
            // A sample that differs much, or little, or not at all from the last one.
            let sample = (0_u8..8, any::<u16>());
            let planes = vec(vec(sample, width * height), components);
            let max = prop_oneof![Just(0), 1..=most];
            let how = (
                any::<[u8; 2]>(),
                any::<[u8; 4]>(),
                0_u8..=3,
                (1_u8..=4, 1_u8..=4),
            );
            let presets = (any::<bool>(), max, any::<[Index; 3]>(), any::<Index>());
            let size = select(vec![
                Stated::Frame,
                Stated::BeforeFrame(2),
                Stated::BeforeFrame(3),
                Stated::BeforeScan(4),
                Stated::LinesAfterScan(2),
                Stated::LinesInDnl(2),
                Stated::LinesInDnl(3),
            ]);
            let intervals = (0_usize..=4, 2_usize..=4);
            (
                Just((precision, width, height)),
                planes,
                how,
                presets,
                (size, intervals),
            )
        })
        .prop_map(|(shape, planes, how, presets, (size, intervals))| {
            let (precision, width, height) = shape;
            let (bits, nears, point_transform, sampling) = how;
            let (explicit, max, thresholds, reset) = presets;
            let largest = match max {
                0 => u16::MAX >> (16 - precision),
                max => max,
            };
            let near = |near: u8| i32::from(near) % (i32::from(largest / 2).min(255) + 1);
            // Lossless every other time.
            let nears = nears.map(|bits| if bits < 128 { 0 } else { near(bits) });
            let mut scans = scans(planes.len(), bits, nears);
            let point_transform = if bits[0] < 200 { 0 } else { point_transform };
            // With a loss as well, a sample can come out above the precision.
            for scan in scans.iter_mut().filter(|scan| scan.near == 0) {
                scan.point_transform = point_transform.min(precision - 1);
            }
            let least = usize::try_from(nears.into_iter().max().unwrap()).unwrap() + 1;
            let mut thresholds = thresholds.map(|index| least + index.index(256));
            thresholds.sort_unstable();
            let thresholds = thresholds.map(|value| u16::try_from(value).unwrap().min(largest));
            let reset = 3 + u16::try_from(reset.index(usize::from(largest.max(255)) - 2)).unwrap();
            let [t1, t2, t3] = if usize::from(largest) < least {
                [0; 3]
            } else {
                thresholds
            };
            let planes = planes.into_iter().map(|plane| {
                let mut previous = 0_u16;
                let next = |(kind, sample): (u8, u16)| {
                    previous = match kind {
                        0..=4 => previous,
                        5 => previous.wrapping_add(1),
                        _ => sample,
                    };
                    previous =
                        u16::try_from(u32::from(previous) % (u32::from(largest) + 1)).unwrap();
                    previous
                };
                plane.into_iter().map(next).collect()
            });
            Encoder {
                sampling,
                scans,
                presets: match explicit {
                    true => Some([max, t1, t2, t3, reset]),
                    false if max != 0 => Some([max, 0, 0, 0, 0]),
                    false => None,
                },
                size,
                restart_interval: intervals.0,
                restart_bytes: intervals.1,
                ..Encoder::new(precision, width, height, planes.collect())
            }
        })
}

proptest! {
    #![proptest_config(proptest_config(512, 4))]

    /// Without a loss, or within NEAR of each scan.
    // Covers: REQ-CODEC-0007
    #[test]
    fn what_was_encoded_is_decoded(encoder in encoder()) {
        let (stream, reconstructed) = encoder.encode_with_reconstructed();
        for scan in &encoder.scans {
            // Of what the point transform leaves.
            let shift = scan.point_transform;
            for component in &scan.components {
                let samples = encoder.planes[*component].iter().zip(&reconstructed[*component]);
                for (was, is) in samples {
                    prop_assert!((was >> shift).abs_diff(is >> shift) <= u16::try_from(scan.near).unwrap());
                }
            }
        }
        let cell = if encoder.precision <= 8 { 1 } else { 2 };
        let set = image_of(&encoder);
        prop_assert_eq!(decoded(&set, &stream), frame_of(&reconstructed, cell));
        prop_assert_eq!(decode_filled(&set, &stream).unwrap().2, []);
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn a_damaged_codestream_is_a_frame_or_an_error(
        encoder in encoder(),
        changes in vec((any::<Index>(), any::<u8>()), 0..4),
        cut in proptest::option::of(any::<Index>()),
    ) {
        let mut stream = encoder.encode();
        for (at, byte) in changes {
            let at = at.index(stream.len());
            stream[at] = byte;
        }
        if let Some(cut) = cut {
            stream.truncate(cut.index(stream.len()));
        }
        check_any(&image_of(&encoder), &stream)?;
    }

    // Covers: REQ-CODEC-0007
    #[test]
    fn arbitrary_bytes_are_a_frame_or_an_error(
        noise in vec(any::<u8>(), 0..300),
        headers in 0_usize..5,
        precision in 2_u8..=16,
        near in 0_u8..3,
        restart_interval in 0_u8..5,
    ) {
        // Behind some of the headers of an image of 8 by 4 pixels, or none.
        let parts = [
            vec![0xFF, 0xD8],
            sof55(precision, 8, 4, ONE),
            segment(0xDD, &[0, restart_interval]),
            sos(&[1], [near.min(1), 0, 0]),
        ];
        let headers = parts.iter().take(headers).flatten().copied();
        let stream: Vec<u8> = headers.chain(noise).collect();
        check_any(&image(1, (8, 4), 16, 16), &stream)?;
    }
}

/// Checks what holds of any codestream, by either decoder.
fn check_any(set: &Dataset<'static>, stream: &[u8]) -> Result<(), TestCaseError> {
    // The damage may have made the image larger.
    let limits = DecodeLimits::new().with_max_frame_len(100_000);
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![stream.to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let [strict, lenient] = [false, true].map(|filled| {
        let decoder = JpegLsDecoder::new().with_missing_filled(filled);
        let codecs = CodecRegistry::new().with_decoder(uids::JPEGLS_LOSSLESS, decoder);
        let frames = ImageFrames::of(&set, uids::JPEGLS_LOSSLESS, &codecs).unwrap();
        frames.with_limits(limits).get(0).map(|frame| {
            assert_eq!(
                u64::try_from(frame.data().len()),
                Ok(frame.description().frame_len().unwrap())
            );
            let missing = |found: &Contradiction| matches!(found, Contradiction::Missing { .. });
            assert!(filled || !frame.contradictions().iter().any(missing));
            frame.into_data().into_owned()
        })
    });
    for result in [&strict, &lenient] {
        if let Err(error) = result {
            let own = matches!(
                error,
                ImageFrameError::Codec {
                    source: CodecError::Malformed(detail) | CodecError::Unsupported(detail),
                    ..
                } if detail.downcast_ref::<JpegLsError>().is_some()
            );
            let large = matches!(
                error,
                ImageFrameError::Codec {
                    source: CodecError::FrameTooLarge { .. } | CodecError::ImageSize { .. },
                    ..
                }
            );
            prop_assert!(own || large, "{:?}", error);
        }
    }
    if let Ok(strict) = strict {
        prop_assert_eq!(lenient.unwrap(), strict);
    }
    Ok(())
}

/// Every kind of sample next to each other: runs of all lengths up to the end of the line, which end in
/// small and large differences, in one component and in several.
// Covers: REQ-CODEC-0007
#[test]
fn a_run_of_any_length_is_decoded() {
    // The longest that a bit stands for takes a line of 65535 pixels, of which Miri has no need.
    let widths: &[usize] = if cfg!(miri) { &[40] } else { &[1, 300, 65_535] };
    for &width in widths {
        for components in [1, 3] {
            let sample = |at: usize| match at % width {
                x if x == width / 3 || x == width - 2 => 200,
                x if x == width / 2 => 11,
                _ => 10,
            };
            let plane: Vec<u16> = (0..3 * width).map(sample).collect();
            let all = Scan::of(0..components);
            let samples = Scan {
                interleave: 2 * all.interleave,
                near: 1,
                ..all.clone()
            };
            for scan in [all, samples] {
                let encoder = Encoder {
                    scans: vec![scan],
                    ..Encoder::new(8, width, 3, vec![plane.clone(); components])
                };
                let (stream, planes) = encoder.encode_with_reconstructed();
                assert_eq!(decoded(&image_of(&encoder), &stream), frame_of(&planes, 1));
            }
        }
    }
}

/// Cut off after any byte, the samples whose bits are there are right, in the order of the data, and
/// the rest is 0.
// Covers: REQ-CODEC-0007
#[test]
fn a_codestream_cut_off_anywhere_has_the_samples_up_to_there() {
    let (width, height) = if cfg!(miri) { (3, 2) } else { (9, 7) };
    let together = rough(16, width, height, 3);
    let samples = Encoder {
        scans: vec![Scan {
            interleave: 2,
            ..Scan::of(0..3)
        }],
        ..together.clone()
    };
    let apart = Encoder {
        scans: vec![Scan::of([0, 2]), Scan::of([1])],
        ..together.clone()
    };
    for encoder in [rough(16, width, height, 1), together, samples, apart] {
        let set = image_of(&encoder);
        let expected = frame_of(&encoder.planes, 2);
        let stream = encoder.encode();
        let headers = find(&stream, &[0xFF, 0xDA]);
        let mut last = expected.len();
        // Under Miri every 3rd length, and the last three: each is several decodes.
        let stride = if cfg!(miri) { 3 } else { 1 };
        for len in (0..stream.len()).filter(|len| len % stride == 0 || *len + 3 > stream.len()) {
            let cut = &stream[..len];
            if len >= stream.len() - 2 {
                // Only the marker EOI is missing.
                assert_eq!(decode(&set, cut).unwrap().0, expected);
                assert_eq!(decode_filled(&set, cut).unwrap().2, [other(NO_END)]);
                continue;
            }
            let (strict, malformed) = error(decode(&set, cut));
            assert!(malformed);
            if len < headers {
                // Without a frame header, nothing is there; with it, all is missing.
                if let Ok((data, _, _)) = decode_filled(&set, cut) {
                    assert_eq!(data, vec![0; expected.len()]);
                }
                continue;
            }
            assert!(
                matches!(
                    strict,
                    JpegLsError::TooShort { .. }
                        | JpegLsError::Truncated { .. }
                        | JpegLsError::CannotHold { .. }
                ),
                "{strict:?}"
            );
            let (data, _, found) = decode_filled(&set, cut).unwrap();
            let missing = match found[..] {
                [Contradiction::Missing { len }] => usize::try_from(len).unwrap(),
                _ => panic!("{found:?}"),
            };
            assert!(missing <= last && missing > 0, "never fewer with more data");
            last = missing;
            // No sample is 0 but one that is missing.
            let there = data.chunks(2).zip(expected.chunks(2));
            let wrong = there.clone().filter(|(data, expected)| data != expected);
            assert!(wrong.clone().all(|(data, _)| data == [0, 0]));
            assert_eq!(wrong.count() * 2, missing);
        }
    }
}

/// What an interval lacks is 0, and those after it are there, as long as the markers count on.
// Covers: REQ-CODEC-0007
#[test]
fn the_restart_intervals_after_an_incomplete_one_are_decoded() {
    let encoder = Encoder {
        restart_interval: 2,
        ..rough(16, 5, 6, 1)
    };
    let set = image_of(&encoder);
    let stream = encoder.encode();
    let expected = frame_of(&encoder.planes, 2);
    assert_eq!(decoded(&set, &stream), expected);

    let [first, second] = [[0xFF, 0xD0], [0xFF, 0xD1]].map(|marker| find(&stream, &marker));
    let start = find(&stream, &[0xFF, 0xDA]) + 10;
    let shorter = [&stream[..first + 4], &stream[second..]].concat();
    let (strict, data, found) = incomplete(&set, &shorter);
    let JpegLsError::TooShort {
        offset,
        needed: 30,
        actual,
    } = strict
    else {
        panic!("{strict:?}")
    };
    assert_eq!(offset, u64::try_from(first + 4).unwrap());
    // Two bytes are at most a sample or two.
    assert!((10..=12).contains(&actual), "{actual}");
    let there = usize::try_from(actual).unwrap() * 2;
    assert_eq!(data[..there], expected[..there]);
    assert_eq!(data[there..40], vec![0; 40 - there]);
    assert_eq!(data[40..], expected[40..]);
    assert_eq!(
        found,
        [Contradiction::Missing {
            len: u64::try_from(40 - there).unwrap()
        }]
    );

    // Without the second interval and its marker, the next marker is not the one that is due.
    let without = [&stream[..first], &stream[second..]].concat();
    assert_eq!(
        malformed(&set, &without),
        JpegLsError::RestartOrder {
            expected: 0,
            found: 1,
            offset: u64::try_from(first).unwrap()
        }
    );
    // With no marker at all, what follows the first interval is not needed.
    let one = [&stream[..first], &[0xFF, 0xD9]].concat();
    let (strict, data, _) = incomplete(&set, &one);
    assert_eq!(
        strict,
        JpegLsError::TooShort {
            offset: u64::try_from(first).unwrap(),
            needed: 30,
            actual: 10
        }
    );
    assert_eq!(data[..20], expected[..20]);
    assert!(start < first);
}

/// Of the components of a pixel whose colors are transformed, none is there without the others.
// Covers: REQ-CODEC-0007
#[test]
fn a_transformed_pixel_is_missing_as_a_whole() {
    for interleave in [1, 2] {
        let encoder = transformed(1, interleave, 16);
        let set = image_of(&encoder);
        let stream = encoder.encode();
        let expected = decode(&set, &stream).unwrap().0;
        for len in (find(&stream, &[0xFF, 0xDA]) + 14..stream.len() - 2).step_by(3) {
            let (_, data, found) = incomplete(&set, &stream[..len]);
            let pixels = data.chunks(6).zip(expected.chunks(6));
            let there = pixels.take_while(|(data, expected)| data == expected);
            let there = 6 * there.count();
            assert!(data[there..].iter().all(|byte| *byte == 0));
            let missing = u64::try_from(data.len() - there).unwrap();
            assert!(
                found.contains(&Contradiction::Missing { len: missing }),
                "{found:?}"
            );
        }
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn a_scan_that_is_missing_is_an_error_or_0() {
    let mut encoder = rough(8, 4, 3, 3);
    encoder.scans = vec![Scan::of([0, 2])];
    let stream = encoder.encode();
    let (strict, data, found) = incomplete(&image_of(&encoder), &stream);
    assert_eq!(
        strict,
        JpegLsError::MissingComponent {
            component: identifier(1),
            offset: u64::try_from(stream.len() - 2).unwrap()
        }
    );
    encoder.planes[1].fill(0);
    assert_eq!(data, frame_of(&encoder.planes, 1));
    assert_eq!(found, [Contradiction::Missing { len: 12 }]);
}

/// The number of the transform of Hewlett-Packard, on an image of three components.
fn transformed(number: u8, interleave: u8, precision: u8) -> Encoder {
    Encoder {
        scans: vec![Scan {
            interleave,
            ..Scan::of(0..3)
        }],
        segments: vec![(0xE8, [&b"mrfx"[..], &[number]].concat())],
        ..rough(precision, 5, 4, 3)
    }
}

/// The transforms, by their formulas, the other way round.
fn transform(number: u8, precision: u8, [red, green, blue]: [i32; 3]) -> [u16; 3] {
    let all = 1 << precision;
    let half = all / 2;
    let of = match number {
        1 => [red - green + half, green, blue - green + half],
        2 => [
            red - green + half,
            green,
            blue - ((red + green) >> 1) - half,
        ],
        _ => {
            let [v2, v3] = [blue - green + half, red - green + half].map(|v| v.rem_euclid(all));
            [green + (v2 + v3) / 4 - all / 4, v2, v3]
        }
    };
    of.map(|value| u16::try_from(value.rem_euclid(all)).unwrap())
}

// Covers: REQ-CODEC-0007
#[test]
fn a_color_transform_of_hewlett_packard_is_undone_and_reported() {
    for (number, interleave, precision) in [
        (1, 1, 8),
        (1, 2, 16),
        (2, 1, 16),
        (2, 2, 8),
        (3, 1, 8),
        (3, 2, 16),
        (3, 1, 16),
    ] {
        let mut encoder = transformed(number, interleave, precision);
        let cell = usize::from(precision / 8);
        let expected = frame_of(&encoder.planes, cell);
        for at in 0..encoder.planes[0].len() {
            let pixel = std::array::from_fn(|n| i32::from(encoder.planes[n][at]));
            for (plane, value) in encoder
                .planes
                .iter_mut()
                .zip(transform(number, precision, pixel))
            {
                plane[at] = value;
            }
        }
        let (data, description, found) = decode(&image_of(&encoder), &encoder.encode()).unwrap();
        assert_eq!(data, expected, "{number} {interleave} {precision}");
        assert_eq!(
            *description.photometric_interpretation(),
            PhotometricInterpretation::Rgb
        );
        let text = format!(
            "the codestream has the color transform {number} of Hewlett-Packard, which T.87 does \
             not have; it is undone"
        );
        assert_eq!(found, [other(&text)]);
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn a_color_transform_that_is_not_sure_is_not_supported() {
    let known = transformed(2, 1, 8);
    // None, a segment of something else, and that of a SPIFF header (T.87 Table H.1).
    let not = [&b"mrfx\0"[..], b"mrf", b"other", b"SPIFF\0\x02\0"];
    for parameters in not {
        let encoder = Encoder {
            segments: vec![(0xE8, parameters.to_vec())],
            ..known.clone()
        };
        let expected = frame_of(&encoder.planes, 1);
        assert_eq!(decoded(&image_of(&encoder), &encoder.encode()), expected);
    }

    let refused = |encoder: &Encoder, set: &Dataset<'static>| {
        assert_eq!(
            unsupported(set, &encoder.encode()),
            JpegLsError::ColorTransform { offset: 2 },
            "{encoder:?}"
        );
    };
    let segments = |bytes: &[u8]| vec![(0xE8, bytes.to_vec())];
    let scan = known.scans[0].clone();
    for encoder in [
        Encoder {
            segments: segments(b"mrfx\x04"),
            ..known.clone()
        },
        Encoder {
            segments: segments(b"mrfx"),
            ..known.clone()
        },
        Encoder {
            segments: segments(b"mrfx\x01\0"),
            ..known.clone()
        },
        Encoder {
            scans: (0..3).map(|component| Scan::of([component])).collect(),
            ..known.clone()
        },
        Encoder {
            scans: vec![Scan::of([0, 1]), Scan::of([2])],
            ..known.clone()
        },
        Encoder {
            scans: vec![Scan {
                point_transform: 1,
                ..scan
            }],
            ..known.clone()
        },
        Encoder {
            presets: Some([254, 0, 0, 0, 0]),
            ..Encoder::new(8, 1, 1, vec![vec![9]; 3])
        },
        transformed(1, 1, 12),
    ] {
        let encoder = Encoder {
            segments: if encoder.segments.is_empty() {
                known.segments.clone()
            } else {
                encoder.segments.clone()
            },
            ..encoder
        };
        refused(&encoder, &image_of(&encoder));
    }
    let one = Encoder {
        segments: known.segments.clone(),
        ..rough(8, 3, 3, 1)
    };
    refused(&one, &image_of(&one));
    // It is one of red, green and blue, which another label contradicts.
    let mut set = image_of(&known);
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "YBR_FULL")
        .unwrap();
    refused(&known, &set);
}

/// Such a segment comes too late for the samples: only what they were decoded with can be repeated.
// Covers: REQ-CODEC-0007
#[test]
fn a_color_transform_after_the_scan_is_not_skipped() {
    let plain = Encoder {
        segments: vec![],
        ..transformed(0, 1, 8)
    };
    let set = image_of(&plain);
    // The segments before EOI, the last two bytes.
    let after = |encoder: &Encoder, numbers: &[u8]| {
        let mut stream = encoder.encode();
        let end = stream.len() - 2;
        let segments = numbers
            .iter()
            .flat_map(|number| segment(0xE8, &[&b"mrfx"[..], &[*number]].concat()));
        stream.splice(end..end, segments);
        (stream, u64::try_from(end).unwrap())
    };
    let refused = |encoder: &Encoder, numbers: &[u8], skipped: u64| {
        let (stream, at) = after(encoder, numbers);
        let offset = at + 9 * skipped;
        assert_eq!(
            unsupported(&set, &stream),
            JpegLsError::ColorTransform { offset },
            "{numbers:?}"
        );
    };

    for number in [1, 2, 3, 4, 9] {
        refused(&plain, &[number], 0);
    }
    // One that a later segment takes back is one all the same.
    refused(&plain, &[0, 1, 0], 1);
    let (stream, _) = after(&plain, &[0]);
    assert_eq!(decoded(&set, &stream), frame_of(&plain.planes, 1));

    let used = transformed(2, 1, 8);
    for number in [1, 3, 9] {
        refused(&used, &[number], 0);
    }
    let expected = decode(&set, &used.encode()).unwrap();
    let (stream, _) = after(&used, &[2, 0, 2]);
    assert_eq!(decode(&set, &stream).unwrap(), expected);

    // Between the scans of components on their own.
    let apart = Encoder {
        scans: (0..3).map(|component| Scan::of([component])).collect(),
        ..plain.clone()
    };
    let mut stream = apart.encode();
    let second = find(&stream, &sos(&[2], SCAN));
    stream.splice(second..second, segment(0xE8, b"mrfx\x01"));
    let offset = u64::try_from(second).unwrap();
    assert_eq!(
        unsupported(&set, &stream),
        JpegLsError::ColorTransform { offset }
    );
}

// Covers: REQ-CODEC-0007
#[test]
fn the_header_states_what_the_frame_header_does() {
    let header = |encoder: &Encoder| JpegLsDecoder::new().header(&encoder.encode()).unwrap();
    let encoder = rough(12, 5, 7, 3);
    let expected = CodestreamHeader::new()
        .with_rows(7)
        .with_columns(5)
        .with_samples_per_pixel(3)
        .with_bits_per_sample(12);
    let sized = |size| Encoder {
        size,
        ..encoder.clone()
    };
    for size in [Stated::Frame, Stated::BeforeFrame(3), Stated::BeforeScan(2)] {
        assert_eq!(header(&sized(size)), expected);
    }
    for size in [Stated::LinesAfterScan(2), Stated::LinesInDnl(2)] {
        let header = header(&sized(size));
        assert_eq!(header.rows, None, "it is after the first scan");
        assert_eq!(header.columns, Some(5));
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn the_size_is_the_codestreams() {
    for stated in [
        Stated::Frame,
        Stated::LinesInDnl(2),
        Stated::LinesAfterScan(4),
    ] {
        let encoder = Encoder {
            size: stated,
            ..rough(8, 5, 7, 1)
        };
        let (data, description, found) =
            decode(&image(1, (6, 4), 8, 8), &encoder.encode()).unwrap();
        assert_eq!(data, frame_of(&encoder.planes, 1));
        assert_eq!((description.rows(), description.columns()), (7, 5));
        assert!(found.contains(&Contradiction::Rows {
            declared: 6,
            codestream: 7
        }));
        assert!(found.contains(&Contradiction::Columns {
            declared: 4,
            codestream: 5
        }));
        assert_eq!(found.len(), 2);
    }
}

/// No scan says which bits of a sample count, so the data set does, as far as it fits.
// Covers: REQ-CODEC-0007
#[test]
fn the_description_is_the_data_sets_as_far_as_the_precision_fits() {
    let near = |encoder: Encoder, near: i32| Encoder {
        scans: vec![Scan {
            near,
            ..Scan::of([0])
        }],
        ..encoder
    };
    // Bits Allocated, Bits Stored, High Bit and Pixel Representation, and what they become.
    for (precision, loss, declared, expected) in [
        (16, 0, [16, 12, 11, 0], [16, 12, 11]),
        (16, 1, [16, 12, 11, 0], [16, 16, 15]),
        (16, 1, [16, 12, 11, 1], [16, 12, 11]),
        (10, 0, [16, 12, 11, 0], [16, 10, 9]),
        (12, 0, [8, 8, 7, 0], [16, 12, 11]),
        (8, 0, [16, 8, 7, 0], [16, 8, 7]),
    ] {
        let encoder = near(rough(precision, 4, 3, 1), loss);
        let mut set = image(1, (3, 4), declared[0], declared[1]);
        set.set_u16s(tags::HIGH_BIT, &[declared[2]]).unwrap();
        set.set_u16s(tags::PIXEL_REPRESENTATION, &[declared[3]])
            .unwrap();
        let (stream, planes) = encoder.encode_with_reconstructed();
        let (data, description, _) = decode(&set, &stream).unwrap();
        let is = [
            description.bits_allocated(),
            description.bits_stored(),
            description.high_bit(),
        ];
        assert_eq!(is, expected, "{precision} {loss} {declared:?}");
        assert_eq!(
            description.sample_type() == SampleType::Signed,
            declared[3] == 1
        );
        assert_eq!(data, frame_of(&planes, usize::from(expected[0] / 8)));
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn a_color_frame_is_color_by_pixel_and_as_labelled() {
    let encoder = rough(8, 4, 3, 3);
    let mut set = image_of(&encoder);
    set.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
    for (label, expected) in [
        ("RGB", PhotometricInterpretation::Rgb),
        ("YBR_FULL", PhotometricInterpretation::YbrFull),
        ("YBR_FULL_422", PhotometricInterpretation::YbrFull),
    ] {
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, label)
            .unwrap();
        let (data, description, found) = decode(&set, &encoder.encode()).unwrap();
        assert_eq!(data, frame_of(&encoder.planes, 1));
        assert_eq!(
            description.planar_configuration(),
            Some(PlanarConfiguration::ColorByPixel)
        );
        assert_eq!(*description.photometric_interpretation(), expected);
        assert_eq!(found.len(), usize::from(label == "YBR_FULL_422"));
    }
    // Only a complete frame shows that no samples are shared.
    let stream = encoder.encode();
    let cut = &stream[..stream.len() - 8];
    assert!(matches!(malformed(&set, cut), JpegLsError::TooShort { .. }));
}

// Covers: REQ-CODEC-0007
#[test]
fn a_frame_over_the_limit_is_refused() {
    for size in [Stated::Frame, Stated::LinesInDnl(2)] {
        let encoder = Encoder {
            size,
            ..rough(16, 10, 10, 1)
        };
        let mut set = image_of(&encoder);
        let pixels = EncapsulatedPixelData::new(vec![], vec![encoder.encode()]);
        set.insert(DataElement::encapsulated_pixel_data(pixels));
        let codecs = CodecRegistry::new();
        let frames = |most| {
            let limits = DecodeLimits::new().with_max_frame_len(most);
            let frames = ImageFrames::of(&set, uids::JPEGLS_LOSSLESS, &codecs).unwrap();
            frames.with_limits(limits).get(0).map(|_| ())
        };
        assert!(frames(200).is_ok());
        assert!(matches!(
            frames(199),
            Err(ImageFrameError::Codec {
                source: CodecError::FrameTooLarge { .. },
                ..
            })
        ));
    }
}

/// An image of 0 takes a bit for up to 32768 samples of a line, and no fewer.
// Covers: REQ-CODEC-0007
#[test]
fn an_image_that_the_codestream_cannot_hold_is_refused() {
    let headers =
        |lines: u16, columns: u16| [sof55(8, lines, columns, ONE), sos(&[1], SCAN)].concat();
    let set = |lines: u16, columns: u16| image(1, (lines, columns), 8, 8);
    // Of 800 lines of a pixel, a line takes a bit: 99 bytes and EOI are too few, and not 100.
    let enough = stream(&[&headers(800, 1), &[0xFF, 0x7F].repeat(54)]);
    assert_eq!(decode(&set(800, 1), &enough).unwrap().0, [0; 800]);
    let short = stream(&[&headers(800, 1), &[0; 60]]);
    assert_eq!(
        error(decode(&set(800, 1), &short)),
        (
            JpegLsError::CannotHold {
                samples: 800,
                codestream_len: u64::try_from(short.len()).unwrap()
            },
            true
        )
    );
    // A line of more than 32768 takes two.
    let short = stream(&[&headers(800, 32769), &[0; 150]]);
    assert!(matches!(
        error(decode(&set(800, 32769), &short)),
        (JpegLsError::CannotHold { .. }, true)
    ));
}

/// Whatever is reported does not change the samples.
// Covers: REQ-CODEC-0007
#[test]
fn what_does_not_follow_the_standard_but_is_clear_is_read_and_reported() {
    let encoder = rough(8, 4, 3, 1);
    let set = image_of(&encoder);
    let expected = frame_of(&encoder.planes, 1);
    let stream = encoder.encode();
    let (data, end) = stream.split_at(stream.len() - 2);
    let check = |stream: &[u8], found: &[Contradiction]| {
        let (data, _, reported) = decode(&set, stream).unwrap();
        assert_eq!((data, &reported[..]), (expected.clone(), found));
    };
    check(data, &[other(NO_END)]);
    check(&[&stream[..], &[0]].concat(), &[]);
    check(
        &[&stream[..], &[0; 5]].concat(),
        &[Contradiction::Surplus { len: 4 }],
    );
    check(
        &[data, &[1, 2, 3], end].concat(),
        &[Contradiction::Surplus { len: 3 }],
    );
    check(&[data, &[0xFF, 0xFF], end].concat(), &[]);

    let mut high = stream.clone();
    let at = find(&stream, &[0xFF, 0xDA]) + 9;
    high[at] = 0x30;
    check(&high, &[other("the parameter Ah of a scan is 3, not 0")]);
}

/// The code of the last sample ends in the bits of a byte `FF`, after which a byte has to follow.
// Covers: REQ-CODEC-0007
#[test]
fn a_last_byte_ff_without_the_one_after_it_is_reported() {
    let columns = 1 + 1 + 1 + 1 + 2 + 2 + 2 + 2;
    let headers = [sof55(8, 1, columns, ONE), sos(&[1], SCAN)].concat();
    let set = image(1, (1, columns), 8, 8);
    // A run of 12 samples of 0: eight bits of 1.
    let right = stream(&[&headers, &[0xFF, 0]]);
    assert_eq!(decoded(&set, &right), [0; 12]);
    let without = stream(&[&headers, &[0xFF]]);
    let (data, _, found) = decode(&set, &without).unwrap();
    assert_eq!(data, [0; 12]);
    let text = "coded data ends with the byte FF without the one that T.87 has after it";
    assert_eq!(found, [other(text)]);
}

/// The other way round is what PS3.5 Annex A.4.3 permits.
// Covers: REQ-CODEC-0007
#[test]
fn a_loss_in_the_lossless_transfer_syntax_is_reported() {
    let mut encoder = rough(8, 4, 3, 3);
    let near = |component, near| Scan {
        near,
        ..Scan::of([component])
    };
    encoder.scans = vec![near(0, 0), near(1, 4), near(2, 2)];
    let (stream, planes) = encoder.encode_with_reconstructed();
    let set = image_of(&encoder);
    assert_eq!(decoded(&set, &stream), frame_of(&planes, 1));
    let lossless = |stream: &[u8]| {
        decode_as(uids::JPEGLS_LOSSLESS, JpegLsDecoder::new(), &set, stream).unwrap()
    };
    let (data, _, found) = lossless(&stream);
    assert_eq!(data, frame_of(&planes, 1));
    let text = "the codestream is near-lossless, its samples up to 4 off, and its transfer syntax \
                is lossless";
    assert_eq!(found, [other(text)]);
    encoder.scans = vec![Scan::of(0..3)];
    assert_eq!(lossless(&encoder.encode()).2, []);
}

/// The method of the loss the decoder reports of the one frame of `stream`, if it does.
fn loss_of(uid: &str, set: &Dataset<'static>, stream: &[u8]) -> Option<String> {
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![stream.to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new().with_decoder(uid, JpegLsDecoder::new());
    let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
    frames.get(0).unwrap().loss().map(str::to_owned)
}

/// A scan with a NEAR above 0 is a loss, in either transfer syntax; one of NEAR 0 is none.
// Covers: REQ-CODEC-0007
#[test]
fn a_near_lossless_scan_is_reported_as_a_loss() {
    let mut encoder = rough(8, 4, 3, 3);
    let set = image_of(&encoder);
    let near = |component, near| Scan {
        near,
        ..Scan::of([component])
    };
    let methods = |encoder: &Encoder| {
        let stream = encoder.encode();
        [uids::JPEGLS_NEAR_LOSSLESS, uids::JPEGLS_LOSSLESS].map(|uid| loss_of(uid, &set, &stream))
    };
    assert_eq!(methods(&encoder), [None, None]);
    // One of the scans is enough.
    encoder.scans = vec![near(0, 0), near(1, 0), near(2, 1)];
    let method = Some("ISO_14495_1".to_owned());
    assert_eq!(methods(&encoder), [method.clone(), method.clone()]);
    encoder.scans = vec![Scan::of(0..3)];
    assert_eq!(methods(&encoder), [None, None]);
    encoder.scans = vec![Scan {
        near: 3,
        ..Scan::of(0..3)
    }];
    assert_eq!(methods(&encoder), [method.clone(), method]);
}

/// What a point transform gives above the precision is kept, or cut to the cell.
// Covers: REQ-CODEC-0007
#[test]
fn samples_over_the_precision_are_kept_and_reported() {
    // The encoder writes samples of 8 bits, and the header is made to say they were shifted.
    let encoder = Encoder::new(8, 2, 1, vec![vec![200, 3]]);
    let mut stream = encoder.encode();
    let at = find(&stream, &[0xFF, 0xDA]) + 9;
    stream[at] = 1;
    let found = vec![other("samples have more bits than the precision of 8")];
    let wide = decode(&image(1, (1, 2), 16, 8), &stream).unwrap();
    assert_eq!((wide.0, wide.2), (vec![0x90, 1, 6, 0], found.clone()));
    let narrow = decode(&image(1, (1, 2), 8, 8), &stream).unwrap();
    assert_eq!((narrow.0, narrow.2), (vec![0x90, 6], found));
}

// Covers: REQ-CODEC-0007
#[test]
fn what_may_be_between_the_segments_is_skipped() {
    let set = image(1, (1, 2), 8, 8);
    let between = [
        segment(0xE0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0"),
        segment(0xFE, &[0xFF, 0xD9]),
        vec![0xFF, 0x01],
        vec![0xFF, 0xFF, 0xFF],
        segment(0xDB, &[0]),
        segment(0xF8, &[2, 1, 1, 9, 9]),
    ]
    .concat();
    let parts = [
        &between[..],
        &sof55(8, 1, 2, ONE),
        &between,
        &presets([1, 1, 1, 1, 3]),
        // The last ones before a scan are those that count.
        &presets([0; 5]),
        &sos(&[1], SCAN),
        ZEROS,
        &between,
    ];
    assert_eq!(decoded(&set, &stream(&parts)), [0, 0]);
}

/// The presets of a scan are the last ones before it, and the defaults follow its own NEAR.
// Covers: REQ-CODEC-0007
#[test]
fn the_presets_can_change_between_scans() {
    let first = Encoder {
        presets: Some([0, 5, 9, 40, 7]),
        scans: vec![Scan::of([0])],
        ..rough(8, 7, 5, 2)
    };
    let second = Encoder {
        presets: None,
        scans: vec![Scan {
            near: 2,
            ..Scan::of([1])
        }],
        ..first.clone()
    };
    let (one, (two, planes)) = (first.encode(), second.encode_with_reconstructed());
    let scan = find(&two, &[0xFF, 0xDA]);
    let all = [&one[..one.len() - 2], &presets([0; 5]), &two[scan..]].concat();
    let expected = [first.planes[0].clone(), planes[1].clone()];
    assert_eq!(decoded(&image_of(&first), &all), frame_of(&expected, 1));
}

// Covers: REQ-CODEC-0007
#[test]
fn a_header_with_a_value_it_cannot_have_is_an_error() {
    let set = image(1, (1, 2), 8, 8);
    let check = |parts: &[&[u8]], parameter: &'static str, value: u32, offset: u64| {
        assert_eq!(
            malformed(&set, &stream(parts)),
            JpegLsError::InvalidParameter {
                parameter,
                value,
                offset
            }
        );
    };
    let frame = sof55(8, 1, 2, ONE);
    let scan = sos(&[1], SCAN);
    let after = u64::try_from(2 + frame.len()).unwrap();
    for precision in [0, 1, 17] {
        let frame = sof55(precision, 1, 2, ONE);
        check(&[&frame], "the precision P", precision.into(), 6);
    }
    check(
        &[&sof55(8, 1, 2, &[])],
        "the number of components Nf",
        0,
        11,
    );
    let sampling = |sampling| sof55(8, 1, 2, &[(1, sampling)]);
    check(&[&sampling(0x10)], "the sampling factor V", 0, 13);
    check(&[&sampling(0x51)], "the sampling factor H", 5, 13);

    let scans: [(&[u8], &'static str, u32, u64); 6] = [
        (
            &segment(0xDA, &[0, 0, 0, 0]),
            "the number of components in a scan Ns",
            0,
            4,
        ),
        (&sos(&[1], [128, 0, 0]), "the parameter NEAR", 128, 7),
        (&sos(&[1], [0, 1, 0]), "the interleave mode ILV", 1, 8),
        (&sos(&[1], [0, 3, 0]), "the interleave mode ILV", 3, 8),
        (&sos(&[1], [0, 0, 8]), "the point transform Al", 8, 9),
        (
            &segment(0xF8, &[5]),
            "the parameter ID of a segment LSE",
            5,
            4,
        ),
    ];
    for (part, parameter, value, at) in scans {
        check(&[&frame, part, ZEROS], parameter, value, after + at);
    }
    let two = sof55(8, 1, 2, &THREE[..2]);
    let (interleaved, two_set) = (sos(&[1, 2], SCAN), image(2, (1, 2), 8, 8));
    assert_eq!(
        malformed(&two_set, &stream(&[&two, &interleaved, ZEROS])),
        JpegLsError::InvalidParameter {
            parameter: "the interleave mode ILV",
            value: 0,
            offset: u64::try_from(2 + two.len() + 10).unwrap()
        }
    );

    // Table C.1 of T.87.
    for (values, near, parameter, value, place) in [
        ([256, 0, 0, 0, 0], 0, "the parameter MAXVAL", 256, 0),
        ([0, 2, 0, 0, 0], 2, "the threshold T1", 2, 1),
        ([9, 10, 0, 0, 0], 0, "the threshold T1", 10, 1),
        ([0, 5, 4, 0, 0], 0, "the threshold T2", 4, 2),
        ([0, 5, 9, 8, 0], 0, "the threshold T3", 8, 3),
        ([0, 0, 0, 256, 0], 0, "the threshold T3", 256, 3),
        ([0, 0, 0, 0, 2], 0, "the parameter RESET", 2, 4),
        ([0, 0, 0, 0, 256], 0, "the parameter RESET", 256, 4),
    ] {
        let parts = [
            &frame[..],
            &presets(values),
            &sos(&[1], [near, 0, 0]),
            ZEROS,
        ];
        check(&parts, parameter, value, after + 5 + 2 * place);
    }
    // At most half of MAXVAL.
    let parts = [
        &frame[..],
        &presets([9, 0, 0, 0, 0]),
        &sos(&[1], [5, 0, 0]),
        ZEROS,
    ];
    check(&parts, "the parameter NEAR", 5, after + 15 + 7);

    let parts = [&frame[..], &segment(0xF8, &[4, 1, 1, 2]), &scan, ZEROS];
    check(&parts, "the bytes of a dimension Wxy", 1, after + 5);
    let parts = [&frame[..], &size(1, 0), &scan, ZEROS];
    check(&parts, "the number of samples per line Xe", 0, after + 8);
}

// Covers: REQ-CODEC-0007
#[test]
fn a_segment_of_a_wrong_length_is_an_error() {
    let set = image(1, (1, 2), 8, 8);
    let frame = sof55(8, 1, 2, ONE);
    let after = u64::try_from(2 + frame.len()).unwrap();
    let cut = |segment: &[u8]| {
        let len = segment.len() - 3;
        self::segment(segment[1], &segment[4..=len])
    };
    let longer = |segment: &[u8]| self::segment(segment[1], &[&segment[4..], &[0][..]].concat());
    let segments = [
        presets([0; 5]),
        size(1, 2),
        sos(&[1], SCAN),
        segment(0xDD, &[0, 0, 0, 0, 1]),
    ];
    let mut wrong: Vec<Vec<u8>> = segments[..3].iter().map(|segment| cut(segment)).collect();
    wrong.extend(segments.iter().map(|segment| longer(segment)));
    wrong.push(segment(0xDD, &[1]));
    wrong.push(vec![0xFF, 0xDD, 0, 1]);
    for segment in wrong {
        assert_eq!(
            malformed(&set, &stream(&[&frame, &segment, ZEROS])),
            JpegLsError::SegmentLength {
                marker: segment[1],
                offset: after
            },
            "{segment:?}"
        );
    }
    for frame in [cut(&frame), longer(&frame)] {
        assert_eq!(
            malformed(&set, &stream(&[&frame])),
            JpegLsError::SegmentLength {
                marker: 0xF7,
                offset: 2
            }
        );
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn a_marker_or_component_out_of_place_is_an_error() {
    let set = image(1, (1, 2), 8, 8);
    let frame = sof55(8, 1, 2, ONE);
    let scan = sos(&[1], SCAN);
    let after = u64::try_from(2 + frame.len()).unwrap();
    assert_eq!(malformed(&set, &[0; 8]), JpegLsError::NoStart);
    assert_eq!(malformed(&set, &[]), JpegLsError::NoStart);
    assert_eq!(
        malformed(&set, &[0xFF, 0xD8]),
        JpegLsError::NoFrameHeader { codestream_len: 2 }
    );
    assert_eq!(
        malformed(&set, &stream(&[&[7]])),
        JpegLsError::NoMarker { offset: 2 }
    );
    let unexpected = |marker, offset| JpegLsError::UnexpectedMarker { marker, offset };
    // A scan before the frame, another frame, and a marker without any meaning.
    assert_eq!(malformed(&set, &stream(&[&scan])), unexpected(0xDA, 2));
    assert_eq!(
        malformed(&set, &stream(&[&frame, &frame, &scan, ZEROS])),
        unexpected(0xF7, after)
    );
    assert_eq!(
        malformed(&set, &stream(&[&frame, &[0xFF, 0x02]])),
        unexpected(0x02, after)
    );

    let (strict, data, _) = incomplete(&set, &stream(&[&frame]));
    assert_eq!(
        strict,
        JpegLsError::MissingComponent {
            component: 1,
            offset: after
        }
    );
    assert_eq!(data, [0, 0]);
    let cut = [&[0xFF, 0xD8], &frame[..], &scan[..6]].concat();
    assert_eq!(
        incomplete(&set, &cut).0,
        JpegLsError::Truncated {
            codestream_len: u64::try_from(cut.len()).unwrap()
        }
    );

    assert_eq!(
        malformed(&set, &stream(&[&frame, &sos(&[9], SCAN), ZEROS])),
        JpegLsError::UnknownComponent {
            component: 9,
            offset: after + 5
        }
    );
    let repeated = |offset| JpegLsError::RepeatedComponent {
        component: 1,
        offset,
    };
    // In the frame, in a scan, and in a second scan.
    let twice = sof55(8, 1, 2, &[(1, 0x11), (1, 0x11)]);
    assert_eq!(malformed(&set, &stream(&[&twice])), repeated(15));
    let in_scan = sos(&[1, 1], [0, 1, 0]);
    assert_eq!(
        malformed(&set, &stream(&[&frame, &in_scan, ZEROS])),
        repeated(after + 7)
    );
    let again = stream(&[&frame, &scan, ZEROS, &scan, ZEROS]);
    assert_eq!(malformed(&set, &again), repeated(after + 11));
}

// Covers: REQ-CODEC-0007
#[test]
fn bits_that_are_no_code_are_an_error_at_their_byte() {
    let set = image(1, (1, 2), 8, 8);
    let headers = [sof55(8, 1, 2, ONE), sos(&[1], SCAN)].concat();
    let start = u64::try_from(2 + headers.len()).unwrap();
    let check = |data: &[u8]| malformed(&set, &stream(&[&headers, data]));
    // A run of no sample, and 23 zeros at the most before the bits of the one after it.
    assert_eq!(check(&[0; 8]), JpegLsError::InvalidCode { offset: start });
    // A run of a sample, and one of no more; then 22 zeros, and an error of 256, but for 255.
    let last = |low: u8| [0b1000_0000, 0, 0b0000_0001, low, 0, 0, 0];
    assert!(decode(&set, &stream(&[&headers, &last(0x10)])).is_ok());
    assert!(matches!(
        check(&[0b1000_0000, 0, 0, 0, 0, 0, 0]),
        JpegLsError::InvalidCode { .. }
    ));

    // Once the index is up to 4, a bit stands for 2 samples, and a 0 has the rest after it.
    let set = image(1, (1, 5), 8, 8);
    let headers = [sof55(8, 1, 5, ONE), sos(&[1], SCAN)].concat();
    assert_eq!(
        malformed(&set, &stream(&[&headers, &[0b1111_0100, 0, 0, 0]])),
        JpegLsError::RunTooLong { offset: start }
    );
}

// Covers: REQ-CODEC-0007
#[test]
fn the_size_is_stated_once() {
    let set = image(1, (1, 2), 8, 8);
    let scan = sos(&[1], SCAN);
    let of = |lines, columns| sof55(8, lines, columns, ONE);
    let dnl = |lines: u16| segment(0xDC, &lines.to_be_bytes());
    // Stated again, but the same.
    for parts in [
        [&of(1, 2)[..], &size(1, 2), &scan, ZEROS, &dnl(1)],
        [&of(0, 0), &size(0, 2), &scan, ZEROS, &size(1, 2)],
        [&of(0, 2), &scan, ZEROS, &dnl(1), &[]],
    ] {
        assert_eq!(decoded(&set, &stream(&parts)), [0, 0]);
    }
    let after = 15;
    let redefined = |dimension, stated, redefined, offset| JpegLsError::SizeRedefined {
        dimension,
        stated,
        redefined,
        offset,
    };
    let (lines, columns) = ("the number of lines Y", "the number of samples per line X");
    assert_eq!(
        malformed(&set, &stream(&[&of(1, 2), &size(2, 2), &scan, ZEROS])),
        redefined(lines, 1, 2, after)
    );
    assert_eq!(
        malformed(&set, &stream(&[&of(1, 2), &size(0, 3), &scan, ZEROS])),
        redefined(columns, 2, 3, after)
    );
    assert_eq!(
        malformed(&set, &stream(&[&of(1, 2), &scan, ZEROS, &dnl(2)])),
        redefined(lines, 1, 2, after + 11)
    );
    let zero = malformed(&set, &stream(&[&of(0, 2), &scan, ZEROS, &dnl(0)]));
    assert_eq!(
        zero,
        JpegLsError::InvalidParameter {
            parameter: "the number of lines NL",
            value: 0,
            offset: after + 15
        }
    );
    assert_eq!(
        malformed(&set, &stream(&[&of(0, 2), &scan, ZEROS])),
        JpegLsError::NoNumberOfLines
    );
    // The samples per line are needed before the first scan.
    assert_eq!(
        malformed(&set, &stream(&[&of(1, 0), &scan, ZEROS, &size(1, 2)])),
        JpegLsError::NoNumberOfColumns
    );
}

// Covers: REQ-CODEC-0007
#[test]
fn a_size_beyond_that_of_dicom_is_refused() {
    let set = image(1, (1, 2), 8, 8);
    let wide = segment(0xF8, &[4, 3, 0, 0, 1, 1, 0, 0]);
    let parts = [&sof55(8, 0, 0, ONE)[..], &wide, &sos(&[1], SCAN), ZEROS];
    assert!(matches!(
        decode(&set, &stream(&parts)),
        Err(CodecError::ImageSize {
            rows: 1,
            columns: 65_536
        })
    ));
    let lines = segment(0xDC, &[1, 0, 0]);
    let parts = [&sof55(8, 0, 2, ONE)[..], &sos(&[1], SCAN), ZEROS, &lines];
    assert!(matches!(
        decode(&set, &stream(&parts)),
        Err(CodecError::ImageSize {
            rows: 65_536,
            columns: 2
        })
    ));
}

/// The frame headers of JPEG, that of the lossless process among them.
// Covers: REQ-CODEC-0007
#[test]
fn another_codec_is_not_supported_and_named() {
    let set = image(1, (1, 2), 8, 8);
    let parameters = &sof55(8, 1, 2, ONE)[4..];
    for marker in [0xC0, 0xC1, 0xC2, 0xC3, 0xC9, 0xCF, 0xDE] {
        assert_eq!(
            unsupported(&set, &stream(&[&segment(marker, parameters)])),
            JpegLsError::NotJpegLs { marker, offset: 2 }
        );
    }
}

// Covers: REQ-CODEC-0007
#[test]
fn an_image_the_description_does_not_fit_is_not_supported() {
    let encoder = rough(8, 4, 2, 3);
    let stream = encoder.encode();
    assert_eq!(
        unsupported(&image(1, (2, 4), 8, 8), &stream),
        JpegLsError::ComponentCount {
            declared: 1,
            codestream: 3
        }
    );
    let mut set = image_of(&encoder);
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "YBR_PARTIAL_422")
        .unwrap();
    assert_eq!(
        unsupported(&set, &stream),
        JpegLsError::SharedSamples {
            photometric_interpretation: PhotometricInterpretation::YbrPartial422
        }
    );
    let subsampled = [
        &sof55(8, 2, 4, &[(1, 0x21), (2, 0x11), (3, 0x11)])[..],
        &sos(&[1, 2, 3], [0, 1, 0]),
        ZEROS,
    ];
    assert_eq!(
        unsupported(&image_of(&encoder), &self::stream(&subsampled)),
        JpegLsError::Subsampled { offset: 16 }
    );
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0007
#[test]
fn the_registry_has_the_decoder() {
    let encoder = rough(16, 4, 3, 1);
    let mut set = image_of(&encoder);
    let pixels = EncapsulatedPixelData::new(vec![], vec![encoder.encode()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new();
    for uid in [uids::JPEGLS_LOSSLESS, uids::JPEGLS_NEAR_LOSSLESS] {
        let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
        let frame = frames.get(0).unwrap();
        assert_eq!(*frame.data(), frame_of(&encoder.planes, 2), "{uid}");
    }
}

/// Those of the fuzz targets, each what its name says. That the committed files are these,
/// `fuzz_inputs` checks.
// Covers: REQ-CODEC-0007
#[test]
fn the_seeds_are_what_they_are_for() {
    for (name, stream) in seeds() {
        let header = JpegLsDecoder::new().header(&stream).unwrap();
        let bits = header.bits_per_sample.unwrap();
        let samples = header.samples_per_pixel.unwrap();
        let set = image(samples, (4, 6), bits.next_multiple_of(8), bits);
        let found = if name == "ends-early" {
            incomplete(&set, &stream).2
        } else {
            decode(&set, &stream).unwrap().2
        };
        let reported = usize::from(["ends-early", "color-transform"].contains(&name));
        assert_eq!(found.len(), reported, "{name}: {found:?}");
    }
}
