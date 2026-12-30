//! The decoder of JPEG: the lossless process 14, and what is the same for every process
//! (REQ-CODEC-0006, ITU-T T.81). The codestreams are written by hand from T.81, or by an encoder for
//! these tests that is apart from the library (`jpeg_encoder`). The DCT processes are in `jpeg_dct`.

use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, Contradiction, DecodeLimits, DecodeRequest,
    Decoder, ImageFrameError, ImageFrames, JpegDecoder, JpegError, PhotometricInterpretation,
    PixelDescription, PlanarConfiguration, SampleType,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::jpeg_dct_encoder::seeds as dct_seeds;
use super::jpeg_encoder::{Codes, Encoder, entropy_coded, identifier, seeds, segment};

/// The attributes of an image of unsigned samples, whose bits all count.
pub(super) fn image(
    samples: u16,
    (rows, columns): (u16, u16),
    allocated: u16,
    stored: u16,
) -> Dataset<'static> {
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::PLANAR_CONFIGURATION, 0),
        (tags::ROWS, rows),
        (tags::COLUMNS, columns),
        (tags::BITS_ALLOCATED, allocated),
        (tags::BITS_STORED, stored),
        (tags::HIGH_BIT, stored - 1),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    let term = match samples {
        1 => "MONOCHROME2",
        3 => "RGB",
        _ => "SPECTRUM",
    };
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set
}

/// The attributes of the image `encoder` has.
fn image_of(encoder: &Encoder) -> Dataset<'static> {
    let number = |number: usize| u16::try_from(number).unwrap();
    let precision = u16::try_from(encoder.precision).unwrap();
    image(
        number(encoder.planes.len()),
        (number(encoder.height), number(encoder.width)),
        precision.next_multiple_of(8),
        precision,
    )
}

/// The native frame of the image `encoder` has, in cells of `cell` bytes.
fn frame_of(encoder: &Encoder, cell: usize) -> Vec<u8> {
    let transform = encoder.point_transform;
    (0..encoder.width * encoder.height)
        .flat_map(|at| encoder.planes.iter().map(move |plane| plane[at]))
        .flat_map(|sample| {
            let sample = u64::from(sample >> transform << transform).to_le_bytes();
            sample.into_iter().take(cell)
        })
        .collect()
}

/// A decoded frame, its description, and what was found in decoding it.
pub(super) type Outcome = Result<(Vec<u8>, PixelDescription, Vec<Contradiction>), CodecError>;

/// The one frame of `set`, decoded through the reader of any image.
pub(super) fn decode_as(
    uid: &str,
    decoder: impl Decoder + 'static,
    set: &Dataset<'static>,
    stream: &[u8],
) -> Outcome {
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![stream.to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new().with_decoder(uid, decoder);
    let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
    match frames.get(0) {
        Ok(frame) => Ok((
            frame.data().to_vec(),
            frame.description().clone(),
            frame.contradictions().to_vec(),
        )),
        Err(ImageFrameError::Codec { index: 0, source }) => Err(source),
        Err(error) => panic!("{error}"),
    }
}

fn decode(set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    decode_as(uids::JPEG_LOSSLESS, JpegDecoder::new(), set, stream)
}

fn decode_filled(set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    let decoder = JpegDecoder::new().with_missing_filled(true);
    decode_as(uids::JPEG_LOSSLESS, decoder, set, stream)
}

/// The frame of a codestream in which nothing is wrong.
fn decoded(set: &Dataset<'static>, stream: &[u8]) -> Vec<u8> {
    let (data, description, found) = decode(set, stream).unwrap();
    assert_eq!(description, PixelDescription::of(set).unwrap());
    assert_eq!(found, []);
    data
}

/// The error of the codec, and whether it is `Malformed`.
pub(super) fn error(result: Outcome) -> (JpegError, bool) {
    let (detail, malformed) = match result {
        Err(CodecError::Malformed(detail)) => (detail, true),
        Err(CodecError::Unsupported(detail)) => (detail, false),
        other => panic!("{other:?}"),
    };
    let detail = detail.downcast_ref::<JpegError>().expect("the codec's own");
    (detail.clone(), malformed)
}

/// What the codec says is wrong with the codestream, however lenient it is.
fn malformed(set: &Dataset<'static>, stream: &[u8]) -> JpegError {
    let (strict, malformed) = error(decode(set, stream));
    assert!(malformed, "{strict:?}");
    assert_eq!(error(decode_filled(set, stream)), (strict.clone(), true));
    strict
}

/// What the codec says is missing, which it fills if asked to.
fn incomplete(set: &Dataset<'static>, stream: &[u8]) -> (JpegError, Vec<u8>, Vec<Contradiction>) {
    let (strict, malformed) = error(decode(set, stream));
    assert!(malformed, "{strict:?}");
    let (data, _, found) = decode_filled(set, stream).unwrap();
    (strict, data, found)
}

/// What the codec does not take, however lenient it is.
fn unsupported(set: &Dataset<'static>, stream: &[u8]) -> JpegError {
    let (strict, malformed) = error(decode(set, stream));
    assert!(!malformed, "{strict:?}");
    assert_eq!(error(decode_filled(set, stream)), (strict.clone(), false));
    strict
}

pub(super) fn other(text: &str) -> Contradiction {
    Contradiction::Other(text.to_owned())
}

const EXTRA_BITS: &str = "16 bits follow the code for a difference of 32768, which T.81 does not \
                          have; they are left out";
const EITHER_WAY: &str = "the codestream can also be read with 16 bits left out after the code for a \
                          difference of 32768; it is read by T.81";
pub(super) const NO_END: &str = "the codestream has no end of image (EOI)";

/// A codestream of these parts between SOI and EOI.
pub(super) fn stream(parts: &[&[u8]]) -> Vec<u8> {
    [&[0xFF, 0xD8], &parts.concat()[..], &[0xFF, 0xD9]].concat()
}

/// A frame header with components of these identifiers and sampling factors.
fn sof3(precision: u8, lines: u16, columns: u16, components: &[(u8, u8)]) -> Vec<u8> {
    let mut parameters = vec![precision];
    parameters.extend(lines.to_be_bytes());
    parameters.extend(columns.to_be_bytes());
    parameters.push(u8::try_from(components.len()).unwrap());
    for (id, sampling) in components {
        parameters.extend([*id, *sampling, 0]);
    }
    segment(0xC3, &parameters)
}

/// The table `destination` with a code of each of these lengths, ascending, for these categories.
pub(super) fn dht(destination: u8, codes: &[(usize, u8)]) -> Vec<u8> {
    let mut parameters = vec![destination];
    let counts = (1..=16).map(|length| codes.iter().filter(|code| code.0 == length).count());
    parameters.extend(counts.map(|count| u8::try_from(count).unwrap()));
    parameters.extend(codes.iter().map(|code| code.1));
    segment(0xC4, &parameters)
}

/// A scan header with these components and tables.
fn sos(components: &[(u8, u8)], selection_value: u8, point_transform: u8) -> Vec<u8> {
    let mut parameters = vec![u8::try_from(components.len()).unwrap()];
    for (id, table) in components {
        parameters.extend([*id, table << 4]);
    }
    parameters.extend([selection_value, 0, point_transform]);
    segment(0xDA, &parameters)
}

const ONE: &[(u8, u8)] = &[(1, 0x11)];

/// The codes 00, 01, 10 and 110 for the categories 0, 1, 2 and 5.
fn small_table() -> Vec<u8> {
    dht(0, &[(2, 0), (2, 1), (2, 2), (3, 5)])
}

/// By hand, for each selection value: two lines of three samples with the differences 2, -1, 3 and
/// -30, 0, 0. The codes and extra bits are 10 10, 01 0, 10 11 and 110 00001, 00, 00.
// Covers: REQ-CODEC-0006
#[test]
fn each_selection_value_predicts_as_table_h_1_says() {
    let set = image(1, (2, 3), 8, 8);
    let data = [0b1010_0101, 0b0111_1000, 0b0010_0001];
    for (selection_value, last) in [
        // The left sample.
        (1, [100, 100]),
        // The one above.
        (2, [129, 132]),
        // The one above the left one.
        (3, [130, 129]),
        // 100 + 129 - 130, then 99 + 132 - 129.
        (4, [99, 102]),
        // 100 + (129 - 130) / 2 rounded down, then 99 + 3 / 2.
        (5, [99, 100]),
        // 129 + (100 - 130) / 2, then 132 + (114 - 129) / 2 rounded down.
        (6, [114, 124]),
        // (100 + 129) / 2, then (114 + 132) / 2.
        (7, [114, 123]),
    ] {
        let stream = stream(&[
            &small_table(),
            &sof3(8, 2, 3, ONE),
            &sos(&[(1, 0)], selection_value, 0),
            &data,
        ]);
        // The first line is predicted from the left, from 128 on, and the second from above first.
        let expected = [130, 129, 132, 100, last[0], last[1]];
        assert_eq!(decoded(&set, &stream), expected, "{selection_value}");
    }
}

/// By hand: 32768 - 32768, then 0 - 1 modulo 2^16, then 65535 + 32768 modulo 2^16. The category 16
/// has no extra bits (T.81 §H.1.2.2).
// Covers: REQ-CODEC-0006
#[test]
fn differences_are_modulo_2_to_the_16() {
    let set = image(1, (1, 3), 16, 16);
    let stream = stream(&[
        &dht(0, &[(2, 0), (2, 1), (2, 16)]),
        &sof3(16, 1, 3, ONE),
        &sos(&[(1, 0)], 1, 0),
        // 10, 01 0, 10
        &[0b1001_0101],
    ]);
    assert_eq!(decoded(&set, &stream), [0, 0, 0xFF, 0xFF, 0xFF, 0x7F]);
}

/// By hand: the first prediction is 2^(8 - 2 - 1), and the output is multiplied by 2^2 (T.81
/// §H.1.2.1, §A.4).
// Covers: REQ-CODEC-0006
#[test]
fn a_point_transform_is_undone() {
    let set = image(1, (1, 2), 8, 8);
    let stream = stream(&[
        &small_table(),
        &sof3(8, 1, 2, ONE),
        &sos(&[(1, 0)], 1, 2),
        // 00, 01 1
        &[0b0001_1111],
    ]);
    assert_eq!(decoded(&set, &stream), [32 * 4, 33 * 4]);
}

/// By hand: each MCU has four samples of a component, line by line, before those of the next one
/// (T.81 §A.2.3). With codes of 0 and 10 for the categories 0 and 1: 0, 10 1, 10 1, 10 1 of the
/// first, and 0, 0, 0, 10 0 of the second.
// Covers: REQ-CODEC-0006
#[test]
fn the_units_of_an_mcu_are_blocks_of_the_sampling_factors() {
    let set = image(2, (2, 2), 8, 8);
    let stream = stream(&[
        &dht(0, &[(1, 0), (2, 1)]),
        &sof3(8, 2, 2, &[(1, 0x22), (2, 0x22)]),
        &sos(&[(1, 0), (2, 0)], 1, 0),
        &[0b0101_1011, 0b0100_0100],
    ]);
    let expected = [128, 128, 129, 128, 129, 128, 130, 127];
    assert_eq!(decoded(&set, &stream), expected);
}

/// By hand: two restart intervals of a line each. Both start with the prediction 128 and predict
/// from the left, whatever the selection value (T.81 §H.1.2.1).
// Covers: REQ-CODEC-0006
#[test]
fn a_restart_interval_starts_anew() {
    let set = image(1, (2, 2), 8, 8);
    let stream = stream(&[
        &small_table(),
        &sof3(8, 2, 2, ONE),
        &segment(0xDD, &[0, 2]),
        &sos(&[(1, 0)], 2, 0),
        // 01 1, 01 1, then 10 10, 00
        &[0b0110_1111, 0xFF, 0xD0, 0b1010_0011],
    ]);
    assert_eq!(decoded(&set, &stream), [129, 130, 130, 130]);
}

/// How the scans divide `count` components, by bits: one after component `n` if bit `n` is set.
fn scans(count: usize, bits: u8) -> Vec<Vec<usize>> {
    let mut scans = vec![vec![]];
    for component in 0..count {
        let last: &mut Vec<usize> = scans.last_mut().unwrap();
        last.push(component);
        if component + 1 < count && (bits >> (component % 8) & 1 == 1 || last.len() == 4) {
            scans.push(vec![]);
        }
    }
    scans
}

fn codes() -> impl Strategy<Value = Codes> {
    prop_oneof![Just(Codes::Flat), (0_u8..17).prop_map(Codes::From)]
}

/// Any image and way to compress it.
fn encoder() -> impl Strategy<Value = Encoder> {
    let size = prop_oneof![
        (1_usize..10, 1_usize..10),
        (1_usize..80, 1_usize..4),
        // Up to more than 8 restart markers.
        (1_usize..4, 1_usize..40),
    ];
    let components = prop_oneof![4 => 1_usize..=4, 1 => 5_usize..=6];
    (2_u32..=16, size, components).prop_flat_map(|(precision, (width, height), count)| {
        let top = u16::MAX >> (16 - precision);
        let sample = prop_oneof![
            4 => 0..=top,
            2 => (0..=top).prop_map(move |sample| sample / 16 + top / 2),
            1 => select(vec![0, top / 2, top / 2 + 1, top]),
        ];
        (
            (
                vec(vec(sample, width * height), count),
                (1_usize..=4, 1_usize..=4),
                any::<bool>(),
                any::<u8>(),
                1_usize..=7,
            ),
            (
                prop_oneof![2 => Just(0), 1 => 0..precision],
                0_usize..=3,
                any::<bool>(),
                vec(codes(), count),
                any::<bool>(),
            ),
        )
            .prop_map(move |(image, coding)| {
                let (planes, sampling, sampled, scan_bits, selection_value) = image;
                let (point_transform, restart_rows, lines_after_scan, codes, in_scans) = coding;
                Encoder {
                    sampling: if sampled { sampling } else { (1, 1) },
                    scans: scans(count, scan_bits),
                    selection_value,
                    point_transform,
                    restart_rows,
                    lines_after_scan,
                    codes,
                    tables_in_scans: in_scans || count > 4,
                    ..Encoder::new(precision, width, height, planes)
                }
            })
    })
}

proptest! {
    #![proptest_config(proptest_config(1024, 8))]

    // Covers: REQ-CODEC-0006
    #[test]
    fn what_was_encoded_is_decoded(
        encoder in encoder(),
        signed in any::<bool>(),
        more_bytes in 0_u16..3,
    ) {
        let mut set = image_of(&encoder);
        let precision = u16::try_from(encoder.precision).unwrap();
        let allocated = precision.next_multiple_of(8) + 8 * more_bytes;
        set.set_u16s(tags::BITS_ALLOCATED, &[allocated]).unwrap();
        set.set_u16s(tags::PIXEL_REPRESENTATION, &[signed.into()]).unwrap();
        let expected = frame_of(&encoder, usize::from(allocated / 8));
        let (data, description, found) = decode(&set, &encoder.encode()).unwrap();
        prop_assert_eq!(data, expected);
        prop_assert_eq!(description, PixelDescription::of(&set).unwrap());
        // That it could be read otherwise can be by chance.
        prop_assert!(found.is_empty() || found == [other(EITHER_WAY)], "{:?}", found);
    }

    /// Whatever the codestream: a frame of the length its description asks for, or an error of the
    /// codec's own; and where the strict decoder gives a frame, the lenient one gives the same.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_damaged_codestream_is_a_frame_or_an_error(
        encoder in encoder(),
        extra_bits in any::<bool>(),
        changes in vec((any::<Index>(), any::<u8>()), 0..6),
        markers in vec((any::<Index>(), 0xC0_u8..), 0..2),
        removed in prop::option::of((any::<Index>(), 1_usize..9)),
        keep in prop::option::of(any::<Index>()),
    ) {
        let mut stream = Encoder { extra_bits, ..encoder.clone() }.encode();
        for (at, value) in changes {
            let at = at.index(stream.len());
            stream[at] = value;
        }
        for (at, marker) in markers {
            let at = at.index(stream.len());
            stream.splice(at..at, [0xFF, marker]);
        }
        if let Some((at, count)) = removed {
            let at = at.index(stream.len());
            stream.drain(at..stream.len().min(at + count));
        }
        if let Some(keep) = keep {
            stream.truncate(keep.index(stream.len() + 1));
        }
        let set = image_of(&encoder);
        check_any(&set, &stream)?;
    }

    /// The difference 32768 is where the second reading could take an image that was cut off for one
    /// of an encoder that writes 16 bits after it, the more so where the data has those bits by
    /// chance. Of a cut-off image, only all samples are a frame, and nothing is ever left out.
    // Covers: REQ-CODEC-0006
    #[test]
    fn an_image_with_an_edge_of_32768_is_no_frame_if_cut_off(
        (width, samples) in (2_usize..7).prop_flat_map(|width| {
            let sample = prop_oneof![
                2 => any::<u16>(),
                3 => select(vec![0, 0x7FFF, 0x8000, 0xFFFF]),
            ];
            (Just(width), vec(sample, width..5 * width))
        }),
        codes in codes(),
        selection_value in 1_usize..=7,
        edge in any::<Index>(),
        restart_rows in 0_usize..3,
        two_scans in any::<bool>(),
    ) {
        let height = samples.len() / width;
        let mut samples = samples[..width * height].to_vec();
        // The sample to the left predicts one in the first line.
        let edge = edge.index(width - 1);
        samples[edge + 1] = samples[edge].wrapping_add(0x8000);
        let mut planes = vec![samples.clone()];
        if two_scans {
            samples.reverse();
            planes.push(samples);
        }
        let encoder = Encoder {
            codes: vec![codes; planes.len()],
            scans: (0..planes.len()).map(|component| vec![component]).collect(),
            selection_value,
            restart_rows,
            ..Encoder::new(16, width, height, planes)
        };
        let set = image_of(&encoder);
        let expected = frame_of(&encoder, 2);
        let stream = encoder.encode();
        // Under Miri every 3rd length and the last three, which include the whole stream: each is several decodes.
        let stride = if cfg!(miri) { 3 } else { 1 };
        for len in (0..=stream.len()).filter(|len| len % stride == 0 || *len + 3 > stream.len()) {
            let cut = &stream[..len];
            let strict = decode(&set, cut);
            let complete = strict.is_ok();
            prop_assert!(len < stream.len() || complete);
            if strict.is_err() {
                let error = error(strict).0;
                prop_assert!(!matches!(error, JpegError::InvalidCode { .. }), "{:?}", error);
            } else if let Ok((data, _, found)) = strict {
                prop_assert_eq!(&data, &expected, "{} of {}", len, stream.len());
                // That it could be read otherwise can be by chance.
                let known = [other(NO_END), other(EITHER_WAY)];
                prop_assert!(found.iter().all(|found| known.contains(found)), "{:?}", found);
            }
            if let Ok((data, _, found)) = decode_filled(&set, cut) {
                prop_assert!(!found.contains(&other(EXTRA_BITS)));
                let missing = |found: &Contradiction| matches!(found, Contradiction::Missing { .. });
                prop_assert!(data == expected || found.iter().any(missing));
            }

            // As a fragment is, if its length is odd. The padding can be taken for a last byte of
            // data that was lost, but never for bits too many.
            for padding in [0x00, 0xFF].into_iter().filter(|_| len % 2 == 1) {
                let padded = [cut, &[padding]].concat();
                match decode(&set, &padded) {
                    Ok((data, _, found)) => {
                        prop_assert!(!found.contains(&other(EXTRA_BITS)));
                        prop_assert!(data == expected || !complete, "{} of {}", len, stream.len());
                    }
                    failed => {
                        prop_assert!(!complete);
                        let error = error(failed).0;
                        prop_assert!(!matches!(error, JpegError::InvalidCode { .. }), "{:?}", error);
                    }
                }
                if let Ok((_, _, found)) = decode_filled(&set, &padded) {
                    prop_assert!(!found.contains(&other(EXTRA_BITS)));
                }
            }
        }
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn arbitrary_bytes_are_a_frame_or_an_error(
        noise in vec(any::<u8>(), 0..300),
        headers in 0_usize..4,
        precision in 2_u8..=16,
        restart_interval in 0_u8..5,
        selection_value in 1_u8..=7,
    ) {
        // Behind some of the headers of an image of 8 by 4 pixels, or none.
        let codes: Vec<(usize, u8)> = (0..=16).map(|category| (5, category)).collect();
        let parts = [
            vec![0xFF, 0xD8],
            sof3(precision, 8, 4, ONE),
            [dht(0, &codes), segment(0xDD, &[0, restart_interval])].concat(),
            sos(&[(1, 0)], selection_value, 0),
        ];
        let headers = parts.iter().take(headers + 1).flatten().copied();
        let stream: Vec<u8> = headers.chain(noise).collect();
        check_any(&image(1, (8, 4), 16, 16), &stream)?;
    }
}

/// Checks what holds of any codestream, by either decoder.
pub(super) fn check_any(set: &Dataset<'static>, stream: &[u8]) -> Result<(), TestCaseError> {
    // The damage may have made the image larger.
    let limits = DecodeLimits::new().with_max_frame_len(100_000);
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![stream.to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let [strict, lenient] = [false, true].map(|filled| {
        let decoder = JpegDecoder::new().with_missing_filled(filled);
        let codecs = CodecRegistry::new().with_decoder(uids::JPEG_LOSSLESS_SV1, decoder);
        let frames = ImageFrames::of(&set, uids::JPEG_LOSSLESS_SV1, &codecs).unwrap();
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
                } if detail.downcast_ref::<JpegError>().is_some()
            );
            let large = matches!(
                error,
                ImageFrameError::Codec {
                    source: CodecError::FrameTooLarge { .. },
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

/// Noise of 16 bits in three components, too rough to be predicted.
fn rough(width: usize, height: usize, components: usize) -> Encoder {
    let mut state = 1_u32;
    let mut sample = |_| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        u16::try_from(state >> 16).unwrap()
    };
    let planes = (0..components).map(|_| (0..width * height).map(&mut sample).collect());
    let planes = planes.collect();
    Encoder::new(16, width, height, planes)
}

/// Cut off after any byte, the samples whose bits are there are right, in the order of the data, and
/// the rest is 0.
// Covers: REQ-CODEC-0006
#[test]
fn a_codestream_cut_off_anywhere_has_the_samples_up_to_there() {
    let size = if cfg!(miri) { (3, 2) } else { (9, 7) };
    let interleaved = rough(size.0, size.1, 2);
    let apart = Encoder {
        scans: vec![vec![0], vec![1]],
        ..interleaved.clone()
    };
    let units = Encoder {
        sampling: (2, 2),
        ..interleaved.clone()
    };
    for encoder in [rough(size.0, size.1, 1), interleaved, apart, units] {
        let set = image_of(&encoder);
        let expected = frame_of(&encoder, 2);
        let stream = encoder.encode();
        let headers = stream
            .windows(2)
            .position(|two| two == [0xFF, 0xDA])
            .unwrap();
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
            // The last samples of a unit of 2 by 2 are beyond the image of an odd size.
            if encoder.sampling == (2, 2)
                && let Ok((data, _, found)) = decode(&set, cut)
            {
                assert_eq!((data, found), (expected.clone(), vec![other(NO_END)]));
                assert!(
                    len >= stream.len() - 14,
                    "of 3 samples, up to 21 bits each, and EOI"
                );
                continue;
            }
            let (strict, malformed) = error(decode(&set, cut));
            assert!(malformed);
            if len < headers {
                // Without tables and frame header, nothing is there; with them, all is missing.
                if let Ok((data, _, _)) = decode_filled(&set, cut) {
                    assert_eq!(data, vec![0; expected.len()]);
                }
                continue;
            }
            assert!(
                matches!(
                    strict,
                    JpegError::TooShort { .. }
                        | JpegError::Truncated { .. }
                        | JpegError::CannotHold { .. }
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
            // A sample is never both bytes 0 here but in what is missing.
            let there = data.chunks(2).zip(expected.chunks(2));
            let wrong = there.clone().filter(|(data, expected)| data != expected);
            assert!(wrong.clone().all(|(data, _)| data == [0, 0]));
            assert_eq!(wrong.count() * 2, missing);
        }
    }
}

/// What an interval lacks is 0, and those after it are there.
// Covers: REQ-CODEC-0006
#[test]
fn the_restart_intervals_after_an_incomplete_one_are_decoded() {
    let encoder = Encoder {
        restart_rows: 2,
        ..rough(5, 6, 1)
    };
    let set = image_of(&encoder);
    let mut expected = frame_of(&encoder, 2);
    let mut stream = encoder.encode();
    let second = stream
        .windows(2)
        .position(|two| two == [0xFF, 0xD1])
        .unwrap();
    stream.drain(second - 4..second);
    let (error, data, found) = incomplete(&set, &stream);
    let JpegError::TooShort {
        offset,
        needed: 30,
        actual,
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(offset, u64::try_from(second - 4).unwrap());
    // The last ones of lines 2 and 3.
    let missing = usize::try_from(20 - actual).unwrap() * 2;
    assert!((2..=6).contains(&missing), "{missing}");
    expected[40 - missing..40].fill(0);
    assert_eq!(data, expected);
    let len = u64::try_from(missing).unwrap();
    assert_eq!(found, [Contradiction::Missing { len }]);

    // Without the marker before the last interval, both are one, and the rest is missing.
    let mut stream = encoder.encode();
    stream.drain(second..second + 2);
    let (error, data, found) = incomplete(&set, &stream);
    assert!(
        matches!(
            error,
            JpegError::TooShort {
                needed: 30,
                actual: 20,
                ..
            }
        ),
        "{error:?}"
    );
    let mut expected = frame_of(&encoder, 2);
    expected[40..].fill(0);
    assert_eq!(data, expected);
    assert!(
        matches!(
            found[..],
            [
                Contradiction::Missing { len: 20 },
                Contradiction::Surplus { .. }
            ]
        ),
        "{found:?}"
    );

    // The marker of an interval that is not there.
    let mut stream = encoder.encode();
    stream[second + 1] = 0xD2;
    assert_eq!(
        malformed(&set, &stream),
        JpegError::RestartOrder {
            expected: 1,
            found: 2,
            offset: second.try_into().unwrap()
        }
    );
}

/// A component without a scan is missing as a whole, and the image ends without it.
// Covers: REQ-CODEC-0006
#[test]
fn a_scan_that_is_missing_is_an_error_or_0() {
    let encoder = Encoder {
        scans: vec![vec![0], vec![1]],
        ..rough(4, 3, 3)
    };
    let set = image_of(&encoder);
    let (error, data, found) = incomplete(&set, &encoder.encode());
    let expected = JpegError::MissingComponent {
        component: 3,
        offset: u64::try_from(encoder.encode().len() - 2).unwrap(),
    };
    assert_eq!(error, expected);
    assert_eq!(found, [Contradiction::Missing { len: 24 }]);
    let mut expected = frame_of(&encoder, 2);
    expected.chunks_mut(6).for_each(|pixel| pixel[4..].fill(0));
    assert_eq!(data, expected);
}

/// Some encoders write 16 bits after the code for a difference of 32768 (T.81 §H.1.2.2 has none).
/// The image is an own one, made as two of the corpus are.
// Covers: REQ-CODEC-0006
#[test]
fn extra_bits_after_the_difference_32768_are_left_out_if_that_uses_all_data() {
    let mut encoder = rough(6, 6, 1);
    encoder.planes[0][..4].copy_from_slice(&[0, 0x8000, 0, 40]);
    encoder.restart_rows = 2;
    let set = image_of(&encoder);
    let expected = frame_of(&encoder, 2);
    assert_eq!(decoded(&set, &encoder.encode()), expected);

    encoder.extra_bits = true;
    let stream = encoder.encode();
    let (data, description, found) = decode(&set, &stream).unwrap();
    assert_eq!(data, expected);
    assert_eq!(description, PixelDescription::of(&set).unwrap());
    assert_eq!(found, [other(EXTRA_BITS)]);

    // Not where that does not use the data exactly: the first reading stands, also filled.
    let scan = stream
        .windows(2)
        .position(|two| two == [0xFF, 0xDA])
        .unwrap();
    let mut long = stream.clone();
    let end = long.len() - 2;
    long.splice(end..end, [0x55, 0x55]);
    let first = error(decode(&set, &long)).0;
    assert!(
        matches!(first, JpegError::InvalidCode { offset } if offset < u64::try_from(scan + 20).unwrap()),
        "{first:?}"
    );
    assert_eq!(malformed(&set, &long), first);
    assert_eq!(malformed(&set, &stream[..end - 3]), first);
}

/// The bits of `text`, which can have spaces.
fn bits(text: &str) -> Vec<bool> {
    let bits = text.chars().filter(|bit| *bit != ' ');
    bits.map(|bit| bit == '1').collect()
}

/// An image of one line of 16-bit samples with these `codes`, and the entropy-coded `data`.
fn line(codes: &[(usize, u8)], columns: u16, data: &[u8]) -> (Dataset<'static>, Vec<u8>) {
    let headers = [
        dht(0, codes),
        sof3(16, 1, columns, ONE),
        sos(&[(1, 0)], 1, 0),
    ];
    let stream = stream(&[&headers.concat(), data]);
    (image(1, (1, columns), 16, 16), stream)
}

/// Little-endian.
fn cells(samples: &[u16]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect()
}

/// The codes 00, 01, 10 and 11. By T.81, 0x7FFF after 10 is 01 and 13 bits of 1, and what follows is
/// read from a bit before on.
const TWO_BITS: [(usize, u8); 4] = [(2, 0), (2, 13), (2, 16), (2, 4)];

/// Data of an encoder with the fault is read again for each way in which reading it by T.81 can
/// fail but for an early end: there is no code for some bits, or bytes are left.
// Covers: REQ-CODEC-0006
#[test]
fn each_failure_of_the_first_reading_leads_to_the_second() {
    for (codes, columns, data, samples) in [
        // 10, 01 1..., and 11, for which there is no code without the last one.
        (
            &TWO_BITS[..3],
            3,
            "10 0111111111111111 10 0111111111111111 00",
            &[0, 0x8000, 0x8000][..],
        ),
        // 10, 01 1..., and two bytes are left.
        (
            &TWO_BITS[..],
            2,
            "10 0111111111111111 01 1111111111111",
            &[0, 8191],
        ),
    ] {
        let (set, stream) = line(codes, columns, &entropy_coded(&bits(data)));
        let (frame, _, found) = decode(&set, &stream).unwrap();
        assert_eq!((frame, found), (cells(samples), vec![other(EXTRA_BITS)]));

        // Other bits are not left out.
        let others = data.replacen("0111111111111111", "0111111111111110", 1);
        let (set, stream) = line(codes, columns, &entropy_coded(&bits(&others)));
        if let Ok((_, _, found)) = decode(&set, &stream) {
            assert!(!found.contains(&other(EXTRA_BITS)), "{found:?}");
        }
    }

    // Nor if they follow only the first of two such codes.
    let data = entropy_coded(&bits("10 0111111111111111 10 0111111111111110 00"));
    let (set, stream) = line(&TWO_BITS[..3], 3, &data);
    let error = malformed(&set, &stream);
    assert!(matches!(error, JpegError::InvalidCode { .. }), "{error:?}");
}

/// Where the data ends too early by T.81, nothing tells an image with the fault from a right one that
/// was cut off, so it is an error, although all samples would be there without the 16 bits.
// Covers: REQ-CODEC-0006
#[test]
fn data_that_ends_early_is_not_read_without_the_extra_bits() {
    // By T.81: 10, 01 1..., 10, and 01 with 10 bits after it instead of 13.
    let data = entropy_coded(&bits("10 0111111111111111 00 11 1111 00"));
    let (set, stream) = line(&TWO_BITS, 4, &data);
    let (early, frame, found) = incomplete(&set, &stream);
    let expected = JpegError::TooShort {
        offset: u64::try_from(stream.len() - 2).unwrap(),
        needed: 4,
        actual: 3,
    };
    assert_eq!(early, expected);
    assert_eq!(frame, cells(&[0, 8191, 40959, 0]));
    assert_eq!(found, [Contradiction::Missing { len: 2 }]);

    // Nor if a later restart interval, which is only reached to fill what is missing, has bits for
    // which there is no code: here 111.
    let codes = [(2, 0), (2, 13), (2, 16), (3, 4)];
    let intervals = [
        "10 0111111111111111 00 110 1111 00",
        "10 0111111111111111 110 1111 00 00",
    ]
    .map(|data| entropy_coded(&bits(data)));
    let headers = [
        dht(0, &codes),
        sof3(16, 2, 4, ONE),
        segment(0xDD, &[0, 4]),
        sos(&[(1, 0)], 1, 0),
    ];
    let set = image(1, (2, 4), 16, 16);
    let both = [&intervals[0][..], &[0xFF, 0xD0], &intervals[1]].concat();
    let stream = super::jpeg::stream(&[&headers.concat(), &both]);
    let early = error(decode(&set, &stream)).0;
    assert!(matches!(early, JpegError::TooShort { .. }), "{early:?}");
    let filled = error(decode_filled(&set, &stream)).0;
    assert!(
        matches!(filled, JpegError::InvalidCode { .. }),
        "{filled:?}"
    );
}

/// An image that was cut off after the `FF` of EOI, in a fragment that was padded with 0: the two are
/// a byte of data then, but not one that shows the fault. Without the 16 bits, that byte would be
/// used, and the samples 0, 65522 and 1.
// Covers: REQ-CODEC-0006
#[test]
fn a_cut_off_marker_and_padding_are_no_data_left_over() {
    let (set, stream) = line(&TWO_BITS, 3, &[0x9F, 0xFF, 0x00, 0xF1]);
    let expected = cells(&[0, 8191, 8199]);
    assert_eq!(decoded(&set, &stream), expected);
    let cut = &stream[..stream.len() - 1];
    assert_eq!(decode(&set, cut).unwrap().0, expected);
    let padded = [cut, &[0]].concat();
    for result in [decode(&set, &padded), decode_filled(&set, &padded)] {
        let (frame, _, found) = result.unwrap();
        assert_eq!(frame, expected);
        let surplus = Contradiction::Surplus { len: 1 };
        assert_eq!(found, [other(EITHER_WAY), other(NO_END), surplus]);
    }

    // The same with the marker of a second scan.
    let first = [
        dht(0, &TWO_BITS),
        sof3(16, 1, 3, &[(1, 0x11), (2, 0x11)]),
        sos(&[(1, 0)], 1, 0),
        vec![0x9F, 0xFF, 0x00, 0xF1],
    ];
    let padded = [&[0xFF, 0xD8], &first.concat()[..], &[0xFF, 0]].concat();
    let (error, frame, found) = incomplete(&image(2, (1, 3), 16, 16), &padded);
    let codestream_len = u64::try_from(padded.len()).unwrap();
    assert_eq!(error, JpegError::Truncated { codestream_len });
    assert_eq!(frame, cells(&[0, 0, 8191, 0, 8199, 0]));
    assert!(!found.contains(&other(EXTRA_BITS)), "{found:?}");
}

/// With the codes 0, 10 and 110, six samples of seven are there: 10, 110 and 15 bits, and four of 0.
/// Without the 16 bits after 10, there would be seven.
// Covers: REQ-CODEC-0006
#[test]
fn only_the_bits_that_encoders_write_are_left_out() {
    let (set, stream) = line(&[(1, 0), (2, 16), (3, 15)], 7, &[0xB4, 0, 0]);
    let (error, _, found) = incomplete(&set, &stream);
    let expected = JpegError::TooShort {
        offset: u64::try_from(stream.len() - 2).unwrap(),
        needed: 7,
        actual: 6,
    };
    assert_eq!(error, expected);
    assert_eq!(found, [Contradiction::Missing { len: 2 }]);
}

/// The data has the samples of the image and no byte more both by T.81 and without the 16 bits. The
/// frame is that by T.81, and the doubt is reported.
// Covers: REQ-CODEC-0006
#[test]
fn a_scan_that_can_be_read_both_ways_is_read_by_t_81_and_reported() {
    for (columns, data, samples) in [
        // By T.81: 10, 01 1..., 10, 00. Otherwise: 10, 00, 00, 00.
        (
            4,
            "10 0111111111111111 00 00 00",
            &[0, 8191, 40959, 40959][..],
        ),
        // By T.81: 10, 01 1..., 10, 01 1000000000011, 00, 00, 00.
        // Otherwise: 10, 00, 11 0000, 00, 00, 00, 11 0000.
        (
            7,
            "10 0111111111111111 00 11 0000 00 00 00 11 000000",
            &[0, 8191, 40959, 45058, 45058, 45058, 45058],
        ),
    ] {
        let (set, stream) = line(&TWO_BITS, columns, &entropy_coded(&bits(data)));
        for result in [decode(&set, &stream), decode_filled(&set, &stream)] {
            let (frame, _, found) = result.unwrap();
            assert_eq!((frame, found), (cells(samples), vec![other(EITHER_WAY)]));
        }
    }
}

/// The 16 bits after the code of 32768 are 0x7FFF here as well, but they are a code of 0 and the
/// extra bits of 32767, and without them a sample would be missing: there is no doubt.
// Covers: REQ-CODEC-0006
#[test]
fn a_right_codestream_with_the_difference_32768_is_read_as_it_is() {
    let headers = [
        dht(0, &[(1, 15), (2, 16)]),
        sof3(16, 1, 2, ONE),
        sos(&[(1, 0)], 1, 0),
    ]
    .concat();
    let set = image(1, (1, 2), 16, 16);
    let bits: Vec<bool> = [true, false, false].into_iter().chain([true; 15]).collect();
    let stream = stream(&[&headers, &entropy_coded(&bits)]);
    assert_eq!(decoded(&set, &stream), [0, 0, 0xFF, 0x7F]);
}

/// After RST7 comes RST0.
// Covers: REQ-CODEC-0006
#[test]
fn restart_markers_are_counted_modulo_8() {
    let encoder = Encoder {
        restart_rows: 1,
        ..rough(2, 20, 1)
    };
    let set = image_of(&encoder);
    let mut stream = encoder.encode();
    assert_eq!(decoded(&set, &stream), frame_of(&encoder, 2));
    let markers: Vec<usize> = (0..stream.len() - 1)
        .filter(|at| stream[*at] == 0xFF && (0xD0..=0xD7).contains(&stream[*at + 1]))
        .collect();
    assert_eq!(markers.len(), 19);
    stream[markers[8] + 1] = 0xD1;
    let expected = JpegError::RestartOrder {
        expected: 0,
        found: 1,
        offset: u64::try_from(markers[8]).unwrap(),
    };
    assert_eq!(malformed(&set, &stream), expected);
}

/// With the difference 32768 and data that is left over, a second reading that is no better changes
/// nothing: neither the samples nor what is reported.
// Covers: REQ-CODEC-0006
#[test]
fn a_second_reading_that_is_no_better_leaves_the_first() {
    let mut encoder = rough(6, 6, 1);
    encoder.planes[0][..4].copy_from_slice(&[0, 0x8000, 0, 40]);
    let set = image_of(&encoder);
    let expected = frame_of(&encoder, 2);
    let mut stream = encoder.encode();
    let end = stream.len() - 2;
    stream.splice(end..end, [0x55, 0x55, 0x55]);
    let (data, _, found) = decode(&set, &stream).unwrap();
    assert_eq!(data, expected);
    assert_eq!(found, [Contradiction::Surplus { len: 3 }]);

    let (error, data, found) = incomplete(&set, &encoder.encode()[..end - 9]);
    assert!(matches!(error, JpegError::TooShort { .. }), "{error:?}");
    let [Contradiction::Missing { len }] = found[..] else {
        panic!("{found:?}");
    };
    let there = expected.len() - usize::try_from(len).unwrap();
    assert_eq!(data[..there], expected[..there]);
    assert!(data[there..].iter().all(|byte| *byte == 0));
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0006
#[test]
fn the_header_states_what_the_frame_header_does() {
    let encoder = rough(5, 3, 3);
    let decoder = JpegDecoder::new();
    let header = CodestreamHeader::new()
        .with_columns(5)
        .with_samples_per_pixel(3)
        .with_bits_per_sample(16);
    let stream = encoder.encode();
    let complete = header.clone().with_rows(3);
    assert_eq!(decoder.header(&stream).unwrap(), complete);
    // No more is read than that.
    let scan = stream
        .windows(2)
        .position(|two| two == [0xFF, 0xDA])
        .unwrap();
    assert_eq!(decoder.header(&stream[..scan]).unwrap(), complete);
    let later = Encoder {
        lines_after_scan: true,
        ..encoder
    }
    .encode();
    assert_eq!(decoder.header(&later).unwrap(), header);

    let ends = decoder.header(&stream[..scan - 1]).unwrap_err();
    assert!(matches!(ends, CodecError::Malformed(_)), "{ends}");
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0006
#[test]
fn the_size_is_the_codestreams() {
    let encoder = rough(5, 3, 1);
    let mut set = image_of(&encoder);
    set.set_u16s(tags::ROWS, &[7]).unwrap();
    set.set_u16s(tags::COLUMNS, &[4]).unwrap();
    let rows = Contradiction::Rows {
        declared: 7,
        codestream: 3,
    };
    let columns = Contradiction::Columns {
        declared: 4,
        codestream: 5,
    };
    let (data, description, found) = decode(&set, &encoder.encode()).unwrap();
    assert_eq!(data, frame_of(&encoder, 2));
    assert_eq!((description.rows(), description.columns()), (3, 5));
    assert_eq!(found, [rows.clone(), columns.clone()]);
    // The rows of a DNL segment are found in decoding only.
    let later = Encoder {
        lines_after_scan: true,
        ..encoder.clone()
    }
    .encode();
    let (data, description, found) = decode(&set, &later).unwrap();
    assert_eq!(data, frame_of(&encoder, 2));
    assert_eq!((description.rows(), description.columns()), (3, 5));
    assert_eq!(found, [columns, rows]);
}

/// A description with these bits allocated, stored and High Bit, and what of a precision the frame
/// has.
// Covers: REQ-CODEC-0006
#[test]
fn the_description_is_the_data_sets_as_far_as_the_precision_fits() {
    for (precision, cell, expected) in [
        // As many images are: the data set says which bits of a sample count.
        (16, (16, 12, 11), (16, 12, 11)),
        (12, (16, 12, 11), (16, 12, 11)),
        (16, (16, 10, 13), (16, 10, 13)),
        // The sample ends at the precision.
        (8, (16, 16, 15), (16, 8, 7)),
        (12, (16, 10, 13), (16, 10, 11)),
        (12, (32, 32, 31), (32, 12, 11)),
        (2, (8, 1, 7), (8, 1, 1)),
        // More bits than allocated.
        (12, (8, 8, 7), (16, 12, 11)),
        (16, (8, 6, 5), (16, 16, 15)),
        (9, (1, 1, 0), (16, 9, 8)),
        (7, (1, 1, 0), (8, 7, 6)),
    ] {
        let top = u16::MAX >> (16 - precision);
        let samples = vec![0, 1, top / 3, top];
        let encoder = Encoder::new(precision, 2, 2, vec![samples]);
        for signed in [0, 1] {
            let mut set = image_of(&encoder);
            for (tag, value) in [
                (tags::BITS_ALLOCATED, cell.0),
                (tags::BITS_STORED, cell.1),
                (tags::HIGH_BIT, cell.2),
                (tags::PIXEL_REPRESENTATION, signed),
            ] {
                set.set_u16s(tag, &[value]).unwrap();
            }
            let (data, description, found) = decode(&set, &encoder.encode()).unwrap();
            assert_eq!(data, frame_of(&encoder, usize::from(expected.0) / 8));
            let is = (
                description.bits_allocated(),
                description.bits_stored(),
                description.high_bit(),
            );
            assert_eq!(is, expected, "{precision} {cell:?}");
            let sample_type = if signed == 1 {
                SampleType::Signed
            } else {
                SampleType::Unsigned
            };
            assert_eq!(description.sample_type(), sample_type);
            let codestream = u16::try_from(precision).unwrap();
            let bits_stored = Contradiction::BitsStored {
                declared: cell.1,
                codestream,
            };
            let differs = cell.1 != codestream;
            assert_eq!(found, Vec::from_iter(differs.then_some(bits_stored)));
        }
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_color_frame_is_color_by_pixel() {
    let encoder = rough(4, 3, 3);
    let mut set = image_of(&encoder);
    set.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
    for term in ["RGB", "YBR_FULL"] {
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
        let (data, description, found) = decode(&set, &encoder.encode()).unwrap();
        assert_eq!(data, frame_of(&encoder, 2));
        let planar = description.planar_configuration();
        assert_eq!(planar, Some(PlanarConfiguration::ColorByPixel));
        assert_eq!(description.photometric_interpretation().as_str(), term);
        assert_eq!(found, []);
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_frame_labelled_with_shared_samples_is_ybr_full_if_complete() {
    let encoder = rough(4, 3, 3);
    let mut set = image_of(&encoder);
    let (full, shared) = (
        PhotometricInterpretation::YbrFull,
        PhotometricInterpretation::YbrFull422,
    );
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, shared.as_str())
        .unwrap();
    let stream = encoder.encode();
    for result in [decode(&set, &stream), decode_filled(&set, &stream)] {
        let (data, description, found) = result.unwrap();
        assert_eq!(data, frame_of(&encoder, 2));
        assert_eq!(*description.photometric_interpretation(), full);
        let contradiction = Contradiction::PhotometricInterpretation {
            declared: shared.clone(),
            codestream: full.clone(),
        };
        assert_eq!(found, [contradiction]);
    }
    // Not filled.
    let short = &stream[..stream.len() - 10];
    assert!(matches!(malformed(&set, short), JpegError::TooShort { .. }));

    let partial = PhotometricInterpretation::YbrPartial422;
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, partial.as_str())
        .unwrap();
    assert_eq!(
        unsupported(&set, &stream),
        JpegError::SharedSamples {
            photometric_interpretation: partial
        }
    );
    // One that native pixel data cannot have.
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "YBR_RCT")
        .unwrap();
    assert!(matches!(
        decode(&set, &stream),
        Err(CodecError::Description(_))
    ));
}

/// The library works the length out from the frame header, and the codec where that does not tell.
// Covers: REQ-CODEC-0004, REQ-CODEC-0006
#[test]
fn a_frame_over_the_limit_is_refused() {
    let encoder = rough(4, 3, 3);
    let set = image_of(&encoder);
    let mut fewer_rows = set.clone();
    fewer_rows.set_u16s(tags::ROWS, &[1]).unwrap();
    let mut shared = set.clone();
    shared
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, "YBR_FULL_422")
        .unwrap();
    let later = Encoder {
        lines_after_scan: true,
        ..encoder.clone()
    };
    for (set, encoder) in [(set, &encoder), (fewer_rows, &later), (shared, &encoder)] {
        let stream = encoder.encode();
        let description = PixelDescription::of(&set).unwrap();
        for (limit, fits) in [(72, true), (71, false)] {
            let limits = DecodeLimits::new().with_max_frame_len(limit);
            let request = DecodeRequest::new(&description, uids::JPEG_LOSSLESS).with_limits(limits);
            match JpegDecoder::new().decode(&stream, &request) {
                Ok(frame) if fits => assert_eq!(frame.data().len(), 72),
                Err(CodecError::FrameTooLarge {
                    needed: 72,
                    limit: 71,
                }) if !fits => {}
                other => panic!("{other:?}"),
            }
        }
    }
}

/// Before anything is allocated.
// Covers: REQ-CODEC-0004, REQ-CODEC-0006
#[test]
fn an_image_that_the_codestream_cannot_hold_is_refused() {
    let codes = dht(0, &[(1, 0)]);
    let stream = stream(&[
        &sof3(16, 65535, 65535, ONE),
        &codes,
        &sos(&[(1, 0)], 1, 0),
        &[0; 9],
    ]);
    let set = image(1, (65535, 65535), 16, 16);
    let description = PixelDescription::of(&set).unwrap();
    let limits = DecodeLimits::new().with_max_frame_len(usize::MAX);
    let request = DecodeRequest::new(&description, uids::JPEG_LOSSLESS).with_limits(limits);
    let refused = JpegDecoder::new().decode(&stream, &request).unwrap_err();
    let CodecError::Malformed(detail) = refused else {
        panic!("{refused:?}");
    };
    let expected = JpegError::CannotHold {
        samples: 65535 * 65535,
        codestream_len: stream.len().try_into().unwrap(),
    };
    assert_eq!(detail.downcast_ref(), Some(&expected));

    // A bit for each sample is enough.
    let headers = [sof3(16, 8, 8, ONE), codes, sos(&[(1, 0)], 1, 0)].concat();
    let set = image(1, (8, 8), 16, 16);
    let stream = super::jpeg::stream(&[&headers, &[0; 8]]);
    assert_eq!(decoded(&set, &stream), [0, 0x80].repeat(64));
}

// Covers: REQ-CODEC-0006
#[test]
fn what_does_not_follow_the_standard_but_is_clear_is_read_and_reported() {
    let encoder = Encoder {
        selection_value: 6,
        ..rough(4, 3, 1)
    };
    let set = image_of(&encoder);
    let expected = frame_of(&encoder, 2);
    let right = encoder.encode();
    let with = |stream: &[u8], uid: &str| {
        let (data, description, found) = decode_as(uid, JpegDecoder::new(), &set, stream).unwrap();
        assert_eq!(data, expected);
        assert_eq!(description, PixelDescription::of(&set).unwrap());
        found
    };
    let of = |stream: &[u8]| with(stream, uids::JPEG_LOSSLESS);
    assert_eq!(of(&right), []);

    let text = "the codestream has the selection value 6, and its transfer syntax is for 1";
    assert_eq!(with(&right, uids::JPEG_LOSSLESS_SV1), [other(text)]);

    let mut parameters = right.clone();
    let scan = right
        .windows(2)
        .position(|two| two == [0xFF, 0xDA])
        .unwrap();
    parameters[scan + 8] = 63;
    parameters[scan + 9] = 0x10;
    let text = "the parameters Se and Ah of a lossless scan are 63 and 1, not 0";
    assert_eq!(of(&parameters), [other(text)]);

    // After EOI, one byte of any value may be padding.
    assert_eq!(of(&[&right[..], &[0xAB]].concat()), []);
    let surplus = of(&[&right[..], &[0, 0, 0, 0]].concat());
    assert_eq!(surplus, [Contradiction::Surplus { len: 3 }]);
    // In the entropy-coded data none is.
    let (before, end) = right.split_at(right.len() - 2);
    let surplus = of(&[before, &[0x12, 0xFF, 0x00], end, &[0, 0]].concat());
    assert_eq!(surplus, [Contradiction::Surplus { len: 4 }]);
    // Nor are restart intervals after the last sample.
    let surplus = of(&[before, &[0xFF, 0xD0, 0x12, 0xFF, 0xD1], end].concat());
    assert_eq!(surplus, [Contradiction::Surplus { len: 5 }]);

    assert_eq!(of(before), [other(NO_END)]);
    assert_eq!(
        of(&[before, &[0]].concat()),
        [other(NO_END)],
        "the padding of a fragment"
    );
    let found = of(&[before, &[0, 0, 0]].concat());
    assert_eq!(found, [other(NO_END), Contradiction::Surplus { len: 2 }]);
}

/// Bytes `FF` before a marker, and segments that say nothing of the samples.
// Covers: REQ-CODEC-0006
#[test]
fn what_may_be_between_the_segments_is_skipped() {
    let encoder = Encoder {
        restart_rows: 1,
        ..rough(4, 3, 1)
    };
    let set = image_of(&encoder);
    let mut stream = encoder.encode();
    let filled: Vec<usize> = (0..stream.len() - 1)
        .filter(|at| stream[*at] == 0xFF && stream[*at + 1] != 0)
        .collect();
    let mut segments = segment(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    segments.extend(segment(0xFE, &[0xFF, 0xD9]));
    segments.extend(segment(0xDB, &[0; 65]));
    // A table for AC coefficients, in which 0xF0 is no category, and the marker TEM.
    segments.extend(segment(0xC4, &[&[0x10, 1], &[0; 15][..], &[0xF0]].concat()));
    segments.extend([0xFF, 0x01]);
    for (nth, at) in filled.into_iter().enumerate().rev() {
        let fill = vec![0xFF; nth % 3];
        // Not before SOI, nor in a scan.
        let marker = stream[at + 1];
        let segments = if (0xD0..=0xD8).contains(&marker) {
            &[][..]
        } else {
            &segments
        };
        stream.splice(at..at, [segments, &fill].concat());
    }
    assert_eq!(decoded(&set, &stream), frame_of(&encoder, 2));
}

/// Tables are redefined between scans, and one can be longer than the lookup of the decoder.
// Covers: REQ-CODEC-0006
#[test]
fn a_table_of_two_scans_is_the_last_one_before_each() {
    let encoder = Encoder {
        scans: vec![vec![1], vec![2], vec![0]],
        codes: vec![Codes::From(3), Codes::From(9), Codes::Flat],
        tables_in_scans: true,
        ..rough(9, 9, 3)
    };
    assert_eq!(
        decoded(&image_of(&encoder), &encoder.encode()),
        frame_of(&encoder, 2)
    );
}

/// A restart interval has to be of whole rows, unless no restart follows.
// Covers: REQ-CODEC-0006
#[test]
fn a_restart_interval_is_of_whole_rows() {
    let encoder = rough(4, 3, 1);
    let set = image_of(&encoder);
    let stream = encoder.encode();
    let with = |interval: u8| [&stream[..2], &segment(0xDD, &[0, interval]), &stream[2..]].concat();
    for interval in [0, 12, 13, 255] {
        assert_eq!(decoded(&set, &with(interval)), frame_of(&encoder, 2));
    }
    let scan = stream
        .windows(2)
        .position(|two| two == [0xFF, 0xDA])
        .unwrap();
    // The DRI segment is before the scan.
    for interval in [1, 6, 11] {
        let expected = JpegError::RestartInterval {
            interval: interval.into(),
            row: 4,
            offset: u64::try_from(scan + 6).unwrap(),
        };
        assert_eq!(malformed(&set, &with(interval)), expected);
    }
}

/// Samples whose sign an encoder extended over the precision: they are as they were compressed, and
/// their lowest bits where the cell has no more.
// Covers: REQ-CODEC-0006
#[test]
fn samples_over_the_precision_are_kept_and_reported() {
    // 2048 - 2049, or 8 less of 128 - 129, is -1.
    let codes: Vec<(usize, u8)> = (0..=16).map(|category| (5, category)).collect();
    for (precision, category, extra) in [(12, 12, 2046_u16), (8, 8, 126)] {
        let mut bits: Vec<bool> = (0..5).rev().map(|bit| category >> bit & 1 == 1).collect();
        // The difference minus 1, in as many bits as the category.
        bits.extend((0..category).rev().map(|bit| extra >> bit & 1 == 1));
        let stream = stream(&[
            &sof3(precision, 1, 1, ONE),
            &dht(0, &codes),
            &sos(&[(1, 0)], 1, 0),
            &entropy_coded(&bits),
        ]);
        let allocated = u16::from(precision).next_multiple_of(8);
        let set = image(1, (1, 1), allocated, precision.into());
        let (data, _, found) = decode(&set, &stream).unwrap();
        assert_eq!(data, vec![0xFF; usize::from(allocated / 8)]);
        let text = format!("samples have more bits than the precision of {precision}");
        assert_eq!(found, [other(&text)]);
    }

    // A point transform of 2 leaves 6 bits: 32 + 31 has them, 32 + 32 one more.
    for (data, sample, over) in [("00101 11111", 63 << 2, false), ("00110 100000", 0, true)] {
        let stream = stream(&[
            &sof3(8, 1, 1, ONE),
            &dht(0, &codes),
            &sos(&[(1, 0)], 1, 2),
            &entropy_coded(&bits(data)),
        ]);
        let (data, _, found) = decode(&image(1, (1, 1), 8, 8), &stream).unwrap();
        assert_eq!(data, [sample]);
        let text = "samples have more bits than the precision of 8";
        assert_eq!(found, Vec::from_iter(over.then(|| other(text))));
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_header_with_a_value_it_cannot_have_is_an_error() {
    let set = image(1, (2, 3), 8, 8);
    let table = small_table();
    let frame = sof3(8, 2, 3, ONE);
    let scan = sos(&[(1, 0)], 1, 0);
    let data = [0; 8];
    let table_at = 2;
    let frame_at = 2 + table.len();
    let scan_at = frame_at + frame.len();
    let right = stream(&[&table, &frame, &scan, &data]);
    decode(&set, &right).unwrap();

    for (at, value, parameter) in [
        (table_at + 4, 0x04, "the Huffman table destination Th"),
        (table_at + 4, 0x20, "the Huffman table class Tc"),
        (table_at + 21, 17, "the difference category SSSS"),
        (frame_at + 4, 1, "the precision P"),
        (frame_at + 4, 17, "the precision P"),
        (frame_at + 9, 0, "the number of components Nf"),
        (frame_at + 11, 0x01, "the sampling factor H"),
        (frame_at + 11, 0x51, "the sampling factor H"),
        (frame_at + 11, 0x10, "the sampling factor V"),
        (scan_at + 4, 0, "the number of components in a scan Ns"),
        (scan_at + 4, 5, "the number of components in a scan Ns"),
        (scan_at + 6, 0x40, "the Huffman table destination Td"),
        (scan_at + 7, 0, "the selection value Ss"),
        (scan_at + 7, 8, "the selection value Ss"),
        (scan_at + 9, 8, "the point transform Al"),
    ] {
        let mut stream = right.clone();
        stream[at] = value;
        let JpegError::InvalidParameter {
            parameter: is,
            value: named,
            offset,
        } = malformed(&set, &stream)
        else {
            panic!("{parameter}");
        };
        assert_eq!((is, offset), (parameter, u64::try_from(at).unwrap()));
        let nibble =
            matches!(at, _ if at == table_at + 4 || at == frame_at + 11 || at == scan_at + 6);
        let nibbles = [value >> 4, value & 0xF].map(u16::from);
        assert!(if nibble {
            nibbles.contains(&named)
        } else {
            named == u16::from(value)
        });
    }
    let columns = stream(&[&table, &sof3(8, 2, 0, ONE), &scan, &data]);
    let expected = JpegError::InvalidParameter {
        parameter: "the number of samples per line X",
        value: 0,
        offset: u64::try_from(frame_at + 7).unwrap(),
    };
    assert_eq!(malformed(&set, &columns), expected);
}

// Covers: REQ-CODEC-0006
#[test]
fn a_segment_of_a_wrong_length_is_an_error() {
    let set = image(1, (2, 3), 8, 8);
    let parts = [
        small_table(),
        segment(0xDD, &[0, 0]),
        sof3(8, 2, 3, ONE),
        sos(&[(1, 0)], 1, 0),
    ];
    for wrong in 0..parts.len() {
        let offset = 2 + parts[..wrong].iter().map(Vec::len).sum::<usize>();
        let part = &parts[wrong];
        let expected = JpegError::SegmentLength {
            marker: part[1],
            offset: offset.try_into().unwrap(),
        };
        let short = segment(part[1], &part[4..part.len() - 1]);
        // One more byte of a DHT segment starts another table.
        let long = segment(part[1], &[&part[4..], &[0]].concat());
        let none = vec![0xFF, part[1], 0, 1];
        for changed in [short, long, none] {
            let mut parts = parts.clone();
            parts[wrong] = changed;
            let stream = stream(&[&parts.concat(), &[0; 8]]);
            assert_eq!(malformed(&set, &stream), expected);
        }
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn a_marker_or_segment_out_of_place_is_an_error() {
    let set = image(1, (2, 3), 8, 8);
    let table = small_table();
    let frame = sof3(8, 2, 3, ONE);
    let scan = [sos(&[(1, 0)], 1, 0), vec![0; 2]].concat();
    let codestream = |parts: &[&[u8]]| stream(parts);
    let offset = |parts: &[&[u8]]| u64::try_from(2 + parts.concat().len()).unwrap();

    for start in [
        &[][..],
        &[0xFF],
        &[0xD8, 0xFF],
        &[0, 0, 0xFF, 0xD8],
        &[0xFF, 0xD9],
    ] {
        assert_eq!(malformed(&set, start), JpegError::NoStart);
    }
    for (stream, codestream_len) in [
        (&codestream(&[&table])[..24], 24),
        (&codestream(&[])[..2], 2),
    ] {
        assert_eq!(
            malformed(&set, stream),
            JpegError::NoFrameHeader { codestream_len }
        );
    }
    assert_eq!(
        malformed(&set, &codestream(&[&table, &[0x12], &frame, &scan])),
        JpegError::NoMarker {
            offset: offset(&[&table])
        }
    );
    for (marker, stream, before) in [
        // A scan before the frame header, the end, another start, a second frame.
        (0xDA, codestream(&[&table, &scan]), &[&table[..]][..]),
        (0xD9, codestream(&[]), &[]),
        (0xD8, codestream(&[&[0xFF, 0xD8]]), &[]),
        (
            0xC3,
            codestream(&[&table, &frame, &frame, &scan]),
            &[&table, &frame],
        ),
        // A restart marker, a number of lines and a reserved marker outside a scan.
        (0xD0, codestream(&[&[0xFF, 0xD0], &table]), &[]),
        (
            0xDC,
            codestream(&[&table, &frame, &segment(0xDC, &[0, 2]), &scan]),
            &[&table, &frame],
        ),
        (0x02, codestream(&[&[0xFF, 0x02]]), &[]),
        (0xF0, codestream(&[&[0xFF, 0xF0]]), &[]),
    ] {
        let expected = JpegError::UnexpectedMarker {
            marker,
            offset: offset(before),
        };
        assert_eq!(malformed(&set, &stream), expected);
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn tables_and_components_that_do_not_fit_are_errors() {
    let set = image(1, (2, 3), 8, 8);
    let frame = sof3(8, 2, 3, ONE);
    let scan = [sos(&[(1, 0)], 1, 0), vec![0; 2]].concat();
    // Three codes of 1 bit.
    let table = dht(0, &[(1, 0), (1, 1), (1, 2)]);
    let stream_of = |parts: &[&[u8]]| stream(parts);
    assert_eq!(
        malformed(&set, &stream_of(&[&table, &frame, &scan])),
        JpegError::HuffmanTable { offset: 6 }
    );
    let table = small_table();
    let other = dht(1, &[(1, 0)]);
    let at = u64::try_from(2 + other.len() + frame.len()).unwrap();
    assert_eq!(
        malformed(&set, &stream_of(&[&other, &frame, &scan, &table])),
        JpegError::NoHuffmanTable {
            class: 0,
            destination: 0,
            offset: at
        }
    );

    let at = |parts: &[&[u8]], more: usize| u64::try_from(2 + parts.concat().len() + more).unwrap();
    let twice = sof3(8, 2, 3, &[(7, 0x11), (7, 0x11)]);
    assert_eq!(
        malformed(
            &image(2, (2, 3), 8, 8),
            &stream_of(&[&table, &twice, &scan])
        ),
        JpegError::RepeatedComponent {
            component: 7,
            offset: at(&[&table], 13)
        }
    );
    let unknown = sos(&[(2, 0)], 1, 0);
    assert_eq!(
        malformed(&set, &stream_of(&[&table, &frame, &unknown, &[0; 2]])),
        JpegError::UnknownComponent {
            component: 2,
            offset: at(&[&table, &frame], 5)
        }
    );
    let twice = sos(&[(1, 0), (1, 0)], 1, 0);
    assert_eq!(
        malformed(&set, &stream_of(&[&table, &frame, &twice, &[0; 2]])),
        JpegError::RepeatedComponent {
            component: 1,
            offset: at(&[&table, &frame], 7)
        }
    );
    assert_eq!(
        malformed(&set, &stream_of(&[&table, &frame, &scan, &scan])),
        JpegError::RepeatedComponent {
            component: 1,
            offset: at(&[&table, &frame, &scan], 0)
        }
    );
}

/// The bits 111 are no code of the table, wherever they are but in the padding.
// Covers: REQ-CODEC-0006
#[test]
fn bits_that_are_no_code_are_an_error_at_their_byte() {
    let set = image(1, (1, 40), 8, 8);
    let headers = [small_table(), sof3(8, 1, 40, ONE), sos(&[(1, 0)], 1, 0)].concat();
    let start = 2 + headers.len();
    for (data, at) in [
        (&[0xEF, 0, 0, 0, 0, 0, 0, 0, 0, 0][..], 0),
        (&[0, 0xE0, 0, 0, 0, 0, 0, 0, 0, 0], 1),
        (&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0xE0], 9),
        // More of them than can pad a byte.
        (&[0, 0b0000_0011, 0xFF, 0x00], 1),
        // As few as can pad one, but not all of them 1.
        (&[0, 0b0000_1110], 1),
    ] {
        let expected = JpegError::InvalidCode {
            offset: u64::try_from(start + at).unwrap(),
        };
        assert_eq!(
            malformed(&set, &stream(&[&headers, data])),
            expected,
            "{data:?}"
        );
    }
    // A stuffed 0 is no byte of the data, but one of the codestream: 01 and eight extra bits, then
    // 11, with codes of 00 and 01 only.
    let headers = [
        dht(0, &[(2, 0), (2, 8)]),
        sof3(8, 1, 40, ONE),
        sos(&[(1, 0)], 1, 0),
    ]
    .concat();
    let expected = JpegError::InvalidCode {
        offset: u64::try_from(2 + headers.len() + 3).unwrap(),
    };
    let data = [&[0x01, 0xFF, 0, 0xC0][..], &[0; 9]].concat();
    assert_eq!(malformed(&set, &stream(&[&headers, &data])), expected);
}

/// Up to 7 bits of 1 are the padding of data that ends early.
// Covers: REQ-CODEC-0006
#[test]
fn padding_is_no_invalid_code() {
    let set = image(1, (1, 40), 8, 8);
    let headers = [small_table(), sof3(8, 1, 40, ONE), sos(&[(1, 0)], 1, 0)].concat();
    let start = 2 + headers.len();
    // 00 four times, then 00, 01 1 and three bits of padding, or 01 1 and five.
    for (data, actual) in [([0, 0b0001_1111], 6), ([0, 0b0111_1111], 5)] {
        let stream = stream(&[&headers, &data]);
        let expected = JpegError::TooShort {
            offset: u64::try_from(start + 2).unwrap(),
            needed: 40,
            actual,
        };
        assert_eq!(incomplete(&set, &stream).0, expected);
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn the_number_of_lines_is_stated_once() {
    let encoder = Encoder {
        lines_after_scan: true,
        scans: vec![vec![0], vec![1]],
        ..rough(4, 3, 2)
    };
    let set = image_of(&encoder);
    let stream = encoder.encode();
    let dnl = stream
        .windows(2)
        .position(|two| two == [0xFF, 0xDC])
        .unwrap();
    let without = [&stream[..dnl], &stream[dnl + 6..]].concat();
    for stream in [&without, &stream[..dnl], &stream[..dnl + 5]] {
        assert_eq!(malformed(&set, stream), JpegError::NoNumberOfLines);
    }
    let mut none = stream.clone();
    none[dnl + 5] = 0;
    assert_eq!(
        malformed(&set, &none),
        JpegError::InvalidParameter {
            parameter: "the number of lines NL",
            value: 0,
            offset: u64::try_from(dnl + 4).unwrap()
        }
    );

    // It can only follow the first scan.
    let end = stream.len() - 2;
    let after_second = [&stream[..end], &stream[dnl..dnl + 6], &stream[end..]].concat();
    let expected = JpegError::UnexpectedMarker {
        marker: 0xDC,
        offset: u64::try_from(end).unwrap(),
    };
    assert_eq!(malformed(&set, &after_second), expected);

    // Stated in both places, it has to be the same.
    let frame = stream
        .windows(2)
        .position(|two| two == [0xFF, 0xC3])
        .unwrap();
    for (lines, right) in [(3, true), (2, false), (4, false)] {
        let mut stream = stream.clone();
        stream[frame + 6] = lines;
        if right {
            assert_eq!(decoded(&set, &stream), frame_of(&encoder, 2));
        } else {
            let mut set = set.clone();
            set.set_u16s(tags::ROWS, &[lines.into()]).unwrap();
            let expected = JpegError::LinesRedefined {
                lines: lines.into(),
                redefined: 3,
                offset: u64::try_from(dnl).unwrap(),
            };
            assert_eq!(unsupported(&set, &stream), expected);
        }
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn another_process_is_not_supported_and_named() {
    let set = image(1, (2, 3), 8, 8);
    let frame = sof3(8, 2, 3, ONE);
    for (marker, name) in [
        (0xC2, "progressive JPEG"),
        (0xC5, "hierarchical JPEG"),
        (0xC6, "hierarchical JPEG"),
        (0xC7, "hierarchical JPEG"),
        (0xC9, "extended sequential JPEG with arithmetic coding"),
        (0xCA, "progressive JPEG with arithmetic coding"),
        (0xCB, "lossless JPEG with arithmetic coding"),
        (0xCC, "JPEG with arithmetic coding"),
        (0xCD, "hierarchical JPEG with arithmetic coding"),
        (0xCF, "hierarchical JPEG with arithmetic coding"),
        (0xDE, "hierarchical JPEG"),
        (0xDF, "hierarchical JPEG"),
        (0xF7, "JPEG-LS"),
    ] {
        let mut frame = frame.clone();
        frame[1] = marker;
        let error = unsupported(&set, &stream(&[&small_table(), &frame]));
        let offset = u64::try_from(2 + small_table().len()).unwrap();
        assert_eq!(error, JpegError::Process { marker, offset });
        let text =
            format!("{name}, by its marker FF{marker:02X} at byte {offset}, is not supported");
        assert_eq!(error.to_string(), text);
    }
}

// Covers: REQ-CODEC-0006
#[test]
fn an_image_the_description_does_not_fit_is_not_supported() {
    let encoder = rough(4, 3, 3);
    let stream = encoder.encode();
    assert_eq!(
        unsupported(&image(1, (3, 4), 16, 16), &stream),
        JpegError::ComponentCount {
            declared: 1,
            codestream: 3
        }
    );

    let set = image_of(&encoder);
    let mut subsampled = stream.clone();
    let frame = stream
        .windows(2)
        .position(|two| two == [0xFF, 0xC3])
        .unwrap();
    // The factors of the second component.
    subsampled[frame + 14] = 0x21;
    let offset = u64::try_from(frame + 14).unwrap();
    assert_eq!(
        unsupported(&set, &subsampled),
        JpegError::Subsampled { offset }
    );
    // Of one component, the factors say nothing.
    let mut gray = rough(4, 3, 1);
    gray.sampling = (2, 3);
    assert_eq!(
        decoded(&image_of(&gray), &gray.encode()),
        frame_of(&gray, 2)
    );

    let float = PixelDescription::of(&image_of(&gray)).unwrap();
    let float = float.with_cell(32, 32, 31, SampleType::Float).unwrap();
    let request = DecodeRequest::new(&float, uids::JPEG_LOSSLESS);
    let refused = JpegDecoder::new()
        .decode(&gray.encode(), &request)
        .unwrap_err();
    let CodecError::Unsupported(detail) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(detail.downcast_ref(), Some(&JpegError::FloatingPoint));
}

/// Every JPEG transfer syntax that is decoded has it, and it goes by the codestream.
// Covers: REQ-CODEC-0006
#[test]
fn the_registry_has_the_decoder() {
    let encoder = rough(4, 3, 1);
    let mut set = image_of(&encoder);
    let pixels = EncapsulatedPixelData::new(vec![], vec![encoder.encode()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new();
    for uid in [
        uids::JPEG_LOSSLESS,
        uids::JPEG_LOSSLESS_SV1,
        uids::JPEG_BASELINE8_BIT,
        uids::JPEG_EXTENDED12_BIT,
    ] {
        let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
        assert_eq!(
            *frames.get(0).unwrap().data(),
            frame_of(&encoder, 2),
            "{uid}"
        );
    }
}

/// The committed seeds of the fuzz target of the codecs are those `cargo xtask fuzz-seeds` writes,
/// and each is what its name says.
// Covers: REQ-CODEC-0004, REQ-CODEC-0006
#[test]
fn the_fuzz_seeds_are_up_to_date_and_decode() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds-jpeg");
    let mut committed: Vec<String> = std::fs::read_dir(dir)
        .expect("fuzz/seeds-jpeg")
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    committed.sort();
    let all = [seeds(), dct_seeds()].concat();
    let mut names: Vec<&str> = all.iter().map(|(name, _)| *name).collect();
    names.sort_unstable();
    assert_eq!(committed, names, "run `cargo xtask fuzz-seeds`");

    for (name, stream) in all {
        let bytes = std::fs::read(format!("{dir}/{name}")).unwrap();
        assert_eq!(bytes, stream, "{name}: run `cargo xtask fuzz-seeds`");
        let header = JpegDecoder::new().header(&stream).unwrap();
        let bits = header.bits_per_sample.unwrap();
        let dct = name.starts_with("dct-");
        // Of those with the number of lines after the scan.
        let lines = if dct { 11 } else { 4 };
        let rows = u16::try_from(header.rows.unwrap_or(lines)).unwrap();
        let columns = u16::try_from(header.columns.unwrap()).unwrap();
        let samples = header.samples_per_pixel.unwrap();
        let set = image(samples, (rows, columns), bits.next_multiple_of(8), bits);
        if name.ends_with("ends-early.jpg") {
            incomplete(&set, &stream);
            continue;
        }
        let uid = if dct {
            uids::JPEG_EXTENDED12_BIT
        } else {
            uids::JPEG_LOSSLESS
        };
        let (_, _, found) = decode_as(uid, JpegDecoder::new(), &set, &stream).unwrap();
        let expected = match name {
            "difference-32768-extra-bits.jpg" => vec![other(EXTRA_BITS)],
            "dct-spectral-selection.jpg" => vec![other(
                "the parameters Ss, Se, Ah and Al of a sequential DCT scan are 0, 0, 0 and 0, not \
                 0, 63, 0 and 0",
            )],
            "dct-color-4-4-4-adobe.jpg" => vec![Contradiction::ColorSpace {
                declared: PhotometricInterpretation::Rgb,
                marked: PhotometricInterpretation::YbrFull,
            }],
            _ => vec![],
        };
        assert_eq!(found, expected, "{name}");
    }
    assert_eq!(identifier(0), 1);
}
