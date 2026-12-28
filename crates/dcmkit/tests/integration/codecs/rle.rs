//! The codec of RLE Lossless (REQ-CODEC-0005, PS3.5 Annex G). The codestreams it reads here are
//! made by hand from the annex, not by its encoder, except in the round trip.

use dcmkit::codecs::{
    CodecError, CodecRegistry, Compression, Contradiction, DecodeLimits, DecodeRequest, Decoder,
    Encoder, ImageFrameError, ImageFrames, PhotometricInterpretation, PixelDescription,
    PixelDescriptionError, PlanarConfiguration, RleLossless, RleLosslessError, SampleType,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
use dcmkit_test_support::proptest_config;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

const GRAY: (&str, u16) = ("MONOCHROME2", 1);
const RGB: (&str, u16) = ("RGB", 3);

/// The attributes of an image of unsigned samples whose bits are all stored, color-by-pixel.
fn image((term, samples): (&str, u16), (rows, columns): (u16, u16), bits: u16) -> Dataset<'static> {
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, samples),
        (tags::PLANAR_CONFIGURATION, 0),
        (tags::ROWS, rows),
        (tags::COLUMNS, columns),
        (tags::BITS_ALLOCATED, bits),
        (tags::BITS_STORED, bits),
        (tags::HIGH_BIT, bits - 1),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set
}

fn description(shape: (&str, u16), size: (u16, u16), bits: u16) -> PixelDescription {
    PixelDescription::of(&image(shape, size, bits)).unwrap()
}

/// A decoded frame, its description, and what was found in decoding it.
type Outcome = Result<(Vec<u8>, PixelDescription, Vec<Contradiction>), CodecError>;

/// The one frame of `set` in one fragment, decoded through the reader of any image.
fn decode_with(codec: RleLossless, set: &Dataset<'static>, fragment: &[u8]) -> Outcome {
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![fragment.to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new().with_decoder(uids::RLE_LOSSLESS, codec);
    let frames = ImageFrames::of(&set, uids::RLE_LOSSLESS, &codecs).unwrap();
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

fn decode(set: &Dataset<'static>, fragment: &[u8]) -> Outcome {
    decode_with(RleLossless::new(), set, fragment)
}

/// The frame of a codestream in which nothing is wrong.
fn decoded(set: &Dataset<'static>, fragment: &[u8]) -> Vec<u8> {
    let (data, description, found) = decode(set, fragment).unwrap();
    assert_eq!(description, PixelDescription::of(set).unwrap());
    assert_eq!(found, []);
    data
}

/// What the codec says is wrong with the codestream.
fn malformed(set: &Dataset<'static>, fragment: &[u8]) -> RleLosslessError {
    match decode(set, fragment) {
        Err(CodecError::Malformed(detail)) => detail
            .downcast_ref::<RleLosslessError>()
            .expect("the codec's own")
            .clone(),
        other => panic!("{other:?}"),
    }
}

/// What the codec says it does not take.
fn unsupported<T: std::fmt::Debug>(result: Result<T, CodecError>) -> RleLosslessError {
    match result {
        Err(CodecError::Unsupported(detail)) => detail
            .downcast_ref::<RleLosslessError>()
            .expect("the codec's own")
            .clone(),
        other => panic!("{other:?}"),
    }
}

/// A header with this number of segments and these offsets, the rest 0 (PS3.5 Annex G.5).
fn header(number: u32, offsets: &[u32]) -> Vec<u8> {
    let mut header = [0; 16];
    header[0] = number;
    header[1..=offsets.len()].copy_from_slice(offsets);
    header.into_iter().flat_map(u32::to_le_bytes).collect()
}

/// A codestream of these segments, right after each other (PS3.5 Annex G.4).
fn codestream(segments: &[&[u8]]) -> Vec<u8> {
    let mut offsets = Vec::new();
    let mut offset = 64;
    for segment in segments {
        offsets.push(offset);
        offset += u32::try_from(segment.len()).unwrap();
    }
    let mut codestream = header(segments.len().try_into().unwrap(), &offsets);
    codestream.extend(segments.concat());
    codestream
}

/// Checks that `codestream`, that of a frame with `rows` rows and `segments` segments, is as PS3.5
/// Annex G asks of an encoder, by a reading of the annex apart from the library's.
fn check_conformance(codestream: &[u8], (rows, columns): (usize, usize), segments: usize) {
    let numbers: Vec<usize> = codestream[..64]
        .chunks(4)
        .map(|number| u32::from_le_bytes(number.try_into().unwrap()) as usize)
        .collect();
    assert_eq!(numbers[0], segments);
    assert_eq!(numbers[1], 64, "the first follows the header");
    assert!(numbers[segments + 1..].iter().all(|offset| *offset == 0));
    for segment in 1..=segments {
        let start = numbers[segment];
        let end = *numbers[..=segments]
            .get(segment + 1)
            .unwrap_or(&codestream.len());
        assert!((end - start).is_multiple_of(2), "an even length");
        let bytes = &codestream[start..end];
        let mut at = 0;
        for _ in 0..rows {
            let mut in_row = 0;
            // The end of the run before, if it was literal, to find equal bytes across runs.
            let mut literal: Vec<u8> = Vec::new();
            while in_row < columns {
                let code = i8::from_le_bytes([bytes[at]]);
                assert_ne!(code, -128);
                let len = usize::from(code.unsigned_abs()) + 1;
                in_row += len;
                if code >= 0 {
                    literal.extend(&bytes[at + 1..=at + len]);
                    at += len + 1;
                } else {
                    literal.clear();
                    at += 2;
                }
                assert!(
                    literal.windows(3).all(|w| w[0] != w[1] || w[1] != w[2]),
                    "three equal bytes are a replicate run"
                );
            }
            assert_eq!(in_row, columns, "a run ends with its row");
        }
        assert!(
            bytes[at..].is_empty() || bytes[at..] == [0],
            "padded with one 0"
        );
    }
}

/// `len` bytes of runs, some long, some of one byte, and some that differ from byte to byte.
fn runs(len: usize, runs: &[(u8, usize, bool)]) -> Vec<u8> {
    runs.iter()
        .cycle()
        .flat_map(|(value, count, noise)| {
            (0..*count).map(move |at| {
                let step = if *noise { at * 7 % 251 } else { 0 };
                value.wrapping_add(u8::try_from(step).unwrap())
            })
        })
        .take(len)
        .collect()
}

/// What an image can be so that the encoder takes it, in up to 15 segments.
fn encodable() -> impl Strategy<Value = PixelDescription> {
    let shape = prop_oneof![
        (
            select(vec![GRAY, ("MONOCHROME1", 1)]),
            select(vec![1_u16, 8, 16]),
            any::<bool>()
        ),
        (
            select(vec![RGB, ("YBR_FULL", 3), ("PALETTE COLOR", 1)]),
            select(vec![8_u16, 16]),
            Just(false)
        ),
        (
            select(vec![("SPECTRUM", 1), ("SPECTRUM", 2), ("SPECTRUM", 3)]),
            select(vec![8_u16, 24, 32, 40]),
            any::<bool>()
        ),
    ];
    let size = prop_oneof![(1_u16..12, 1_u16..12), (1_u16..4, 1_u16..400)];
    (shape, size, any::<bool>()).prop_map(|((shape, bits, signed), size, by_plane)| {
        let planar = if by_plane {
            PlanarConfiguration::ColorByPlane
        } else {
            PlanarConfiguration::ColorByPixel
        };
        let sample_type = if signed {
            SampleType::Signed
        } else {
            SampleType::Unsigned
        };
        let (term, samples) = shape;
        description(shape, size, bits)
            .with_samples(
                samples,
                PhotometricInterpretation::from_code(term),
                Some(planar),
            )
            .unwrap()
            .with_cell(bits, bits, bits - 1, sample_type)
            .unwrap()
    })
}

/// The attributes of `description`, for a data set.
fn attributes(description: &PixelDescription) -> Dataset<'static> {
    let term = description.photometric_interpretation().as_str();
    let mut set = image(
        (term, description.samples_per_pixel()),
        (description.rows(), description.columns()),
        description.bits_allocated(),
    );
    let by_plane = description.planar_configuration() == Some(PlanarConfiguration::ColorByPlane);
    let signed = description.sample_type() == SampleType::Signed;
    for (tag, value) in [
        (tags::PLANAR_CONFIGURATION, by_plane),
        (tags::PIXEL_REPRESENTATION, signed),
    ] {
        set.set_u16s(tag, &[value.into()]).unwrap();
    }
    set
}

fn segments(description: &PixelDescription) -> usize {
    usize::from(description.samples_per_pixel() * description.bits_allocated().div_ceil(8))
}

/// The most bytes the codec documents for the codestream of a frame.
fn longest(description: &PixelDescription) -> usize {
    let columns = usize::from(description.columns());
    let row = columns + columns.div_ceil(128);
    64 + segments(description) * (usize::from(description.rows()) * row + 1)
}

/// A frame the encoder takes, with its description.
fn frame() -> impl Strategy<Value = (PixelDescription, Vec<u8>)> {
    let run = (
        any::<u8>(),
        prop_oneof![1_usize..5, 120_usize..300],
        any::<bool>(),
    );
    (encodable(), vec(run, 1..12)).prop_map(|(description, seed)| {
        let len = usize::try_from(description.frame_len().unwrap()).unwrap();
        let mut frame = runs(len, &seed);
        let pixels = u32::from(description.rows()) * u32::from(description.columns());
        if description.bits_allocated() == 1 && !pixels.is_multiple_of(8) {
            *frame.last_mut().unwrap() &= u8::MAX >> (8 - pixels % 8);
        }
        (description, frame)
    })
}

proptest! {
    #![proptest_config(proptest_config(1024, 8))]

    // Covers: REQ-CODEC-0005
    #[test]
    fn a_frame_encoded_and_decoded_is_the_same((description, frame) in frame()) {
        let encoded = CodecRegistry::new()
            .encode(uids::RLE_LOSSLESS, &frame, &description)
            .unwrap();
        prop_assert_eq!(encoded.description(), &description);
        prop_assert_eq!(encoded.compression(), &Compression::Lossless);
        let [fragment] = encoded.fragments() else { panic!("one fragment for each frame") };
        prop_assert_eq!(encoded.codestream_len(), u64::try_from(fragment.len()).unwrap());
        let size = (description.rows().into(), description.columns().into());
        check_conformance(fragment, size, segments(&description));
        prop_assert!(fragment.len() <= longest(&description), "{}", fragment.len());

        let (data, found_description, found) = decode(&attributes(&description), fragment).unwrap();
        prop_assert_eq!(data, frame);
        prop_assert_eq!(found_description, description);
        prop_assert_eq!(found, []);
    }

    /// Whatever the codestream: a frame of the right length, or an error; and none of the lenient
    /// codec's for a segment that is too short.
    // Covers: REQ-CODEC-0005
    #[test]
    fn a_damaged_codestream_is_a_frame_or_an_error(
        (description, frame) in frame(),
        changes in vec((any::<prop::sample::Index>(), any::<u8>()), 0..6),
        header_too in any::<bool>(),
        keep in prop::option::of(any::<prop::sample::Index>()),
        noise in prop::option::of(vec(any::<u8>(), 0..200)),
    ) {
        let codec = RleLossless::new();
        let mut fragment = codec.encode(&frame, &description).unwrap().codestream().to_vec();
        if let Some(noise) = noise {
            // Behind the header, or in place of it.
            fragment.truncate(if header_too { 0 } else { 64 });
            fragment.extend(noise);
        }
        for (at, value) in changes {
            let from = if header_too { 0 } else { 64 };
            if fragment.len() > from {
                let at = from + at.index(fragment.len() - from);
                fragment[at] = value;
            }
        }
        if let Some(keep) = keep {
            fragment.truncate(keep.index(fragment.len() + 1));
        }
        let set = attributes(&description);
        let len = usize::try_from(description.frame_len().unwrap()).unwrap();
        let strict = decode(&set, &fragment);
        let lenient = decode_with(codec.with_missing_filled(true), &set, &fragment);
        match (strict, lenient) {
            (Ok((data, found, contradictions)), lenient) => {
                prop_assert_eq!(data.len(), len);
                prop_assert_eq!(&found, &description);
                prop_assert_eq!(lenient.unwrap(), (data, found, contradictions));
            }
            (Err(CodecError::Malformed(detail)), Ok((data, found, contradictions))) => {
                let too_short =
                    matches!(detail.downcast_ref(), Some(RleLosslessError::TooShort { .. }));
                prop_assert!(too_short, "{}", detail);
                prop_assert_eq!(data.len(), len);
                prop_assert_eq!(&found, &description);
                let missing = contradictions.iter().any(|found| {
                    matches!(found, Contradiction::Missing { len: 1.. })
                });
                prop_assert!(missing);
            }
            (Err(CodecError::Malformed(strict)), Err(CodecError::Malformed(lenient))) => {
                prop_assert_eq!(strict.to_string(), lenient.to_string());
            }
            other => panic!("{other:?}"),
        }
    }
}

/// The runs of PS3.5 Annex G.3.2: literal for 0 to 127, replicate for -1 to -127, none for -128.
// Covers: REQ-CODEC-0005
#[test]
fn the_runs_of_a_segment() {
    let gray = image(GRAY, (2, 5), 8);
    // 3 literal bytes, 4 times a 9 across the end of the row, nothing, 1 literal byte, 2 times a 7.
    let segment = [2, 1, 2, 3, 0xFD, 9, 0x80, 0, 5, 0xFF, 7, 0];
    let frame = decoded(&gray, &codestream(&[&segment]));
    assert_eq!(frame, [1, 2, 3, 9, 9, 9, 9, 5, 7, 7]);

    // The longest of each.
    let wide = image(GRAY, (1, 256), 8);
    let mut segment = vec![127];
    segment.extend(0..128);
    segment.extend([0x81, 200, 0]);
    let frame = decoded(&wide, &codestream(&[&segment]));
    let expected: Vec<u8> = (0..128).chain([200; 128]).collect();
    assert_eq!(frame, expected);
}

/// PS3.5 Annex G.2: a segment for each byte of each sample, the most significant first, whatever
/// the Planar Configuration.
// Covers: REQ-CODEC-0005
#[test]
fn the_order_of_the_segments() {
    // The samples 0x0102 and 0x0304, little-endian in the frame.
    let gray = image(GRAY, (1, 2), 16);
    let stream = codestream(&[&[1, 1, 3, 0], &[1, 2, 4, 0]]);
    assert_eq!(decoded(&gray, &stream), [2, 1, 4, 3]);

    // 0x01020304 and 0x05060708.
    let deep = image(GRAY, (1, 2), 32);
    let stream = codestream(&[&[1, 1, 5, 0], &[1, 2, 6, 0], &[1, 3, 7, 0], &[1, 4, 8, 0]]);
    assert_eq!(decoded(&deep, &stream), [4, 3, 2, 1, 8, 7, 6, 5]);

    // Red 1 and 2, green 3 and 4, blue 5 and 6.
    let stream = codestream(&[&[1, 1, 2, 0], &[1, 3, 4, 0], &[1, 5, 6, 0]]);
    let mut color = image(RGB, (1, 2), 8);
    assert_eq!(decoded(&color, &stream), [1, 3, 5, 2, 4, 6]);
    color.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
    assert_eq!(decoded(&color, &stream), [1, 2, 3, 4, 5, 6]);

    // The same with 0x10 in the upper byte of each red sample, 0x20 of green, 0x30 of blue.
    let stream = codestream(&[
        &[0xFF, 0x10],
        &[1, 1, 2, 0],
        &[0xFF, 0x20],
        &[1, 3, 4, 0],
        &[0xFF, 0x30],
        &[1, 5, 6, 0],
    ]);
    let mut color = image(RGB, (1, 2), 16);
    let by_pixel = [1, 0x10, 3, 0x20, 5, 0x30, 2, 0x10, 4, 0x20, 6, 0x30];
    assert_eq!(decoded(&color, &stream), by_pixel);
    color.set_u16s(tags::PLANAR_CONFIGURATION, &[1]).unwrap();
    let by_plane = [1, 0x10, 2, 0x10, 3, 0x20, 4, 0x20, 5, 0x30, 6, 0x30];
    assert_eq!(decoded(&color, &stream), by_plane);

    // 15 segments, the most there can be.
    let spectrum = image(("SPECTRUM", 5), (1, 1), 24);
    let segments: Vec<[u8; 2]> = (1..=15).map(|value| [0, value]).collect();
    let segments: Vec<&[u8]> = segments.iter().map(<[u8; 2]>::as_slice).collect();
    let expected = [3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10, 15, 14, 13];
    assert_eq!(decoded(&spectrum, &codestream(&segments)), expected);
}

/// A pixel of 1 bit is padded to a byte (PS3.5 Annex G.2), and packed in the frame, the first pixel
/// in the least significant bit (PS3.5 §8.1.1).
// Covers: REQ-CODEC-0005
#[test]
fn pixels_of_one_bit() {
    let mask = image(GRAY, (3, 9), 1);
    // 1 0 1, then 21 times a 1, 0 0, 1.
    let stream = codestream(&[&[2, 1, 0, 1, 0xEC, 1, 2, 0, 0, 1]]);
    let frame = [0b1111_1101, 0xFF, 0xFF, 0b0000_0100];
    assert_eq!(decoded(&mask, &stream), frame);

    let mask = description(GRAY, (3, 9), 1);
    let encoded = RleLossless::new().encode(&frame, &mask).unwrap();
    // Each row by itself: 1 0 and 7 times a 1; 9 times a 1; 6 times a 1, 0 0, 1.
    let expected = codestream(&[&[1, 1, 0, 0xFA, 1, 0xF8, 1, 0xFB, 1, 0xFF, 0, 0, 1, 0]]);
    assert_eq!(encoded.codestream(), expected);

    // The least significant bit is the pixel; that the others are 0 is reported if it is not so.
    let mask = image(GRAY, (1, 8), 1);
    for stream in [[3, 0xFF, 0x80, 1, 0, 0xFD, 1], [3, 1, 0, 1, 0, 0xFD, 0x81]] {
        let (data, _, found) = decode(&mask, &codestream(&[&stream])).unwrap();
        assert_eq!(data, [0b1111_0101]);
        let text = "a pixel of 1 bit is not padded to its byte with 0";
        assert_eq!(found, [Contradiction::Other(text.to_owned())]);
    }
}

/// A byte in RLE for each pixel can be over the limit for the codestream, where the frame is not
/// over its own.
// Covers: REQ-CODEC-0005
#[test]
fn a_large_frame_of_one_bit_that_does_not_compress() {
    // The limit for a codestream has 1 MiB on top, so a small one is never over it.
    let side = if cfg!(miri) { 16 } else { 1200 };
    let set = image(GRAY, (side, side), 1);
    let description = PixelDescription::of(&set).unwrap();
    let frame_len = usize::try_from(description.frame_len().unwrap()).unwrap();
    // Every other pixel: no two in a row are equal.
    let frame = vec![0b1010_1010; frame_len];
    let codecs = CodecRegistry::new();
    let encoded = codecs
        .encode(uids::RLE_LOSSLESS, &frame, &description)
        .unwrap();
    let codestream_len = encoded.codestream_len();
    assert!(codestream_len > 8 * u64::try_from(frame_len).unwrap());

    let mut set = set;
    let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let frames = ImageFrames::of(&set, uids::RLE_LOSSLESS, &codecs).unwrap();
    let within = |max| {
        let limits = DecodeLimits::new().with_max_frame_len(max);
        frames.clone().with_limits(limits).get(0)
    };
    if !cfg!(miri) {
        let Err(ImageFrameError::Codec { source, .. }) = within(frame_len) else {
            panic!("decoded")
        };
        assert!(
            matches!(source, CodecError::FrameTooLarge { needed, .. } if needed == codestream_len),
            "{source}"
        );
    }
    assert_eq!(within(5 * frame_len).unwrap().data(), frame);
}

/// A frame in two fragments, against PS3.5 Annex A.4.2.
// Covers: REQ-CODEC-0005
#[test]
fn a_frame_in_several_fragments_is_put_together() {
    let mut set = image(GRAY, (1, 4), 8);
    let stream = codestream(&[&[3, 1, 2, 3, 4, 0]]);
    let fragments = vec![stream[..66].to_vec(), stream[66..].to_vec()];
    let pixels = EncapsulatedPixelData::new(vec![], fragments);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let frames = ImageFrames::of(&set, uids::RLE_LOSSLESS, &CodecRegistry::new()).unwrap();
    assert_eq!(frames.get(0).unwrap().data(), [1, 2, 3, 4]);
}

/// The codestreams of PS3.5 Annex G.3.1, byte for byte.
// Covers: REQ-CODEC-0005
#[test]
fn what_the_encoder_writes() {
    let encode = |frame: &[u8], size| {
        let encoded = RleLossless::new()
            .encode(frame, &description(GRAY, size, 8))
            .unwrap();
        encoded.codestream().to_vec()
    };
    // The smallest there is: the header, a run of one byte.
    assert_eq!(encode(&[7], (1, 1)), codestream(&[&[0, 7]]));
    // The same bytes across the end of a row are two runs.
    assert_eq!(encode(&[7; 6], (2, 3)), codestream(&[&[0xFE, 7, 0xFE, 7]]));
    // Two equal bytes between literal runs are in one with them; three are not. Padded.
    assert_eq!(
        encode(&[1, 2, 2, 3, 4, 4, 4, 5], (1, 8)),
        codestream(&[&[3, 1, 2, 2, 3, 0xFE, 4, 0, 5, 0]])
    );
    // A run of 130, and one of 129, are more than one.
    assert_eq!(
        encode(&[7; 130], (1, 130)),
        codestream(&[&[0x81, 7, 0xFF, 7]])
    );
    assert_eq!(encode(&[7; 129], (1, 129)), codestream(&[&[0x81, 7, 0, 7]]));
    // So is a literal run of 129.
    let different: Vec<u8> = (0..129).collect();
    let mut segment = vec![127];
    segment.extend(0..128);
    segment.extend([0, 128, 0]);
    assert_eq!(encode(&different, (1, 129)), codestream(&[&segment]));
}

// Covers: REQ-CODEC-0005
#[test]
fn a_header_that_does_not_hold_is_an_error() {
    let gray = image(GRAY, (1, 2), 16);
    let data = [1, 1, 3, 0, 1, 2, 4, 0];
    let stream = |number, offsets: &[u32]| [header(number, offsets), data.to_vec()].concat();
    assert_eq!(decoded(&gray, &stream(2, &[64, 68])), [2, 1, 4, 3]);

    for actual in [0, 63] {
        let error = malformed(&gray, &stream(2, &[64, 68])[..actual]);
        let actual = u64::try_from(actual).unwrap();
        assert_eq!(error, RleLosslessError::Header { actual });
    }
    for actual in [0, 1, 3, 15, 16, u32::MAX] {
        let expected = 2;
        assert_eq!(
            malformed(&gray, &stream(actual, &[64, 68])),
            RleLosslessError::SegmentCount { expected, actual }
        );
    }
    for (offsets, segment, offset) in [([0, 68], 1, 0), ([63, 68], 1, 63), ([64, 0], 2, 0)] {
        assert_eq!(
            malformed(&gray, &stream(2, &offsets)),
            RleLosslessError::OffsetInHeader { segment, offset }
        );
    }
    assert_eq!(
        malformed(&gray, &stream(2, &[68, 64])),
        RleLosslessError::OffsetOrder {
            segment: 2,
            offset: 64,
            previous: 68
        }
    );
    for (offsets, segment, offset) in [
        ([73, 74], 1, 73),
        ([64, 73], 2, 73),
        ([64, u32::MAX], 2, u32::MAX),
    ] {
        let codestream_len = 72;
        assert_eq!(
            malformed(&gray, &stream(2, &offsets)),
            RleLosslessError::OffsetPastEnd {
                segment,
                offset,
                codestream_len
            }
        );
    }

    // What does not matter: a gap before the first segment, and offsets that are not used.
    let gap = [header(2, &[66, 70, 9]), vec![0xAB; 2], data.to_vec()].concat();
    assert_eq!(decoded(&gray, &gap), [2, 1, 4, 3]);
}

// Covers: REQ-CODEC-0005
#[test]
fn a_segment_that_is_too_short_is_an_error_or_filled() {
    let lenient = RleLossless::new().with_missing_filled(true);
    let gray = image(GRAY, (2, 2), 16);
    let whole: &[u8] = &[0xFD, 1];
    for (short, bytes) in [
        (&[][..], &[][..]),
        (&[0x80, 0x80], &[]),
        (&[0xFF, 9], &[9, 9]),
        // Runs the segment ends in: a literal one, and one without its byte.
        (&[3, 7, 8], &[7, 8]),
        (&[1, 7, 8, 0xFF], &[7, 8]),
        (&[1, 7, 8, 1], &[7, 8]),
    ] {
        let (actual, needed) = (u64::try_from(bytes.len()).unwrap(), 4);
        for (segments, segment) in [([short, whole], 1), ([whole, short], 2)] {
            let stream = codestream(&segments);
            assert_eq!(
                malformed(&gray, &stream),
                RleLosslessError::TooShort {
                    segment,
                    needed,
                    actual
                }
            );
            let (data, _, found) = decode_with(lenient, &gray, &stream).unwrap();
            let mut filled = bytes.to_vec();
            filled.resize(4, 0);
            // The upper bytes are the first segment, and are the second ones of the cells.
            for (cell, byte) in data.chunks(2).zip(filled) {
                assert_eq!(cell[usize::from(segment == 1)], byte);
                assert_eq!(cell[usize::from(segment == 2)], 1);
            }
            assert_eq!(found, [Contradiction::Missing { len: 4 - actual }]);
        }
    }
    let missing = Contradiction::Missing { len: 3 };
    assert_eq!(
        missing.to_string(),
        "3 bytes of the frame are missing, and 0 in it"
    );

    // 12 pixels of 1 bit, of which 10 are there: the second byte is not complete.
    let mask = image(GRAY, (3, 4), 1);
    let (data, _, found) = decode_with(lenient, &mask, &codestream(&[&[0xF7, 1]])).unwrap();
    assert_eq!(data, [0xFF, 0b11]);
    assert_eq!(found, [Contradiction::Missing { len: 1 }]);

    // A codestream that is too small for its frame by far: nothing is allocated for that.
    let huge = description(GRAY, (u16::MAX, u16::MAX), 8);
    let limits = DecodeLimits::new().with_max_frame_len(usize::MAX);
    let request = DecodeRequest::new(&huge, uids::RLE_LOSSLESS).with_limits(limits);
    let error = RleLossless::new()
        .decode(&codestream(&[&[0x81, 1]]), &request)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "the codestream is damaged: segment 1 decodes to 128 bytes, not 4294836225"
    );
}

// Covers: REQ-CODEC-0005
#[test]
fn what_follows_a_segment_is_reported() {
    let gray = image(GRAY, (1, 4), 8);
    for (segment, len) in [
        (&[3, 1, 1, 1, 1][..], 0),
        (&[3, 1, 1, 1, 1, 0], 0),
        (&[0xFD, 1, 0], 0),
        (&[0xFD, 1, 0, 0], 1),
        (&[0xFD, 1, 0xFD, 1, 0, 0], 3),
        // Runs that go over the end, by 2.
        (&[0xFB, 1], 2),
        (&[5, 1, 1, 1, 1, 9, 9], 2),
        (&[0, 1, 0xFC, 1, 9, 9], 3),
    ] {
        let (data, _, found) = decode(&gray, &codestream(&[segment])).unwrap();
        assert_eq!(data, [1; 4], "{segment:?}");
        let expected: Vec<_> = (len > 0)
            .then_some(Contradiction::Surplus { len })
            .into_iter()
            .collect();
        assert_eq!(found, expected, "{segment:?}");
    }
    // Of all segments together. A run that goes over does not reach the bytes of another.
    let color = image(RGB, (1, 2), 8);
    let stream = codestream(&[&[0xFD, 1], &[0xFF, 2, 0, 0], &[0x81, 3]]);
    let (data, _, found) = decode(&color, &stream).unwrap();
    assert_eq!(data, [1, 2, 3, 1, 2, 3]);
    assert_eq!(found, [Contradiction::Surplus { len: 2 + 1 + 126 }]);
}

/// The labels RLE cannot have (PS3.5 Table 8.2.2-1) whose pixels share samples, or that only a
/// compressed image can have.
// Covers: REQ-CODEC-0005
#[test]
fn a_frame_with_a_label_rle_cannot_have() {
    let stream = codestream(&[&[0, 1], &[0, 2], &[0, 3]]);
    // Not even: 4:2:2 is not what is in there.
    let shared = image(("YBR_FULL_422", 3), (1, 1), 8);
    let (data, found, contradictions) = decode(&shared, &stream).unwrap();
    assert_eq!(data, [1, 2, 3]);
    assert_eq!(found, description(("YBR_FULL", 3), (1, 1), 8));
    assert_eq!(
        contradictions,
        [Contradiction::PhotometricInterpretation {
            declared: PhotometricInterpretation::YbrFull422,
            codestream: PhotometricInterpretation::YbrFull,
        }]
    );

    // Chrominance that is shared after all is too short, and never filled.
    let shared = image(("YBR_FULL_422", 3), (1, 2), 8);
    let stream = codestream(&[&[0xFF, 1], &[0, 2], &[0, 3]]);
    let lenient = RleLossless::new().with_missing_filled(true);
    for codec in [RleLossless::new(), lenient] {
        let error = decode_with(codec, &shared, &stream).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the codestream is damaged: segment 2 decodes to 1 bytes, not 2"
        );
    }

    // The library counts two samples for each pixel of 4:2:2, and the frame has three.
    let stream = codestream(&[&[0xFF, 1], &[0xFF, 2], &[0xFF, 3]]);
    let shared = PixelDescription::of(&shared).unwrap();
    let request = |max| {
        DecodeRequest::new(&shared, uids::RLE_LOSSLESS)
            .with_limits(DecodeLimits::new().with_max_frame_len(max))
    };
    assert!(RleLossless::new().decode(&stream, &request(6)).is_ok());
    assert!(matches!(
        RleLossless::new().decode(&stream, &request(5)),
        Err(CodecError::FrameTooLarge {
            needed: 6,
            limit: 5
        })
    ));

    let partial = image(("YBR_PARTIAL_422", 3), (1, 2), 8);
    assert_eq!(
        unsupported(decode(&partial, &stream)),
        RleLosslessError::SharedSamples {
            photometric_interpretation: PhotometricInterpretation::YbrPartial422
        }
    );
    for term in ["YBR_RCT", "YBR_ICT", "YBR_PARTIAL_420"] {
        let set = image((term, 3), (1, 2), 8);
        assert!(matches!(
            decode(&set, &stream),
            Err(CodecError::Description(
                PixelDescriptionError::NotNative { .. }
            ))
        ));
    }
}

// Covers: REQ-CODEC-0005
#[test]
fn a_pixel_that_does_not_fit_the_segments() {
    let stream = codestream(&[&[0, 1]]);
    let wide = (("SPECTRUM", 4), (1, 1), 32);
    let bits = (("SPECTRUM", 3), (1, 1), 1);
    let too_many = RleLosslessError::TooManySegments { needed: 16 };
    let several = RleLosslessError::SeveralBits {
        samples_per_pixel: 3,
    };
    for ((shape, size, allocated), error) in [(wide, too_many), (bits, several)] {
        let set = image(shape, size, allocated);
        assert_eq!(unsupported(decode(&set, &stream)), error);
        let description = description(shape, size, allocated);
        let frame = vec![0; usize::try_from(description.frame_len().unwrap()).unwrap()];
        assert_eq!(
            unsupported(RleLossless::new().encode(&frame, &description)),
            error
        );
    }
}

/// PS3.5 Table 8.2.2-1, for the interpretations of PS3.3 §C.7.6.3.1.2 that native pixel data can
/// have.
// Covers: REQ-CODEC-0005
#[test]
fn the_encoder_keeps_to_what_the_standard_permits() {
    let codecs = CodecRegistry::new();
    let encode = |description: &PixelDescription| {
        let frame = vec![0; usize::try_from(description.frame_len().unwrap()).unwrap()];
        codecs.encode(uids::RLE_LOSSLESS, &frame, description)
    };
    for (term, samples, unsigned, signed) in [
        ("MONOCHROME1", 1, &[1, 8, 16][..], &[1, 8, 16][..]),
        ("MONOCHROME2", 1, &[1, 8, 16], &[1, 8, 16]),
        ("PALETTE COLOR", 1, &[8, 16], &[]),
        ("YBR_FULL", 3, &[8, 16], &[]),
        ("RGB", 3, &[8, 16], &[]),
        ("YBR_FULL_422", 3, &[], &[]),
        ("YBR_PARTIAL_422", 3, &[], &[]),
        ("HSV", 3, &[], &[]),
        ("ARGB", 4, &[], &[]),
        ("CMYK", 4, &[], &[]),
        ("XYB", 3, &[], &[]),
        // Not one of the standard's, so not in its table.
        ("SPECTRUM", 1, &[1, 8, 16, 24, 32], &[1, 8, 16, 24, 32]),
    ] {
        for bits in [1, 8, 16, 24, 32] {
            for (sample_type, permitted) in [
                (SampleType::Unsigned, unsigned),
                (SampleType::Signed, signed),
            ] {
                let description = description((term, samples), (2, 2), bits)
                    .with_cell(bits, bits, bits - 1, sample_type)
                    .unwrap();
                let encoded = encode(&description);
                if permitted.contains(&bits) {
                    assert!(encoded.is_ok(), "{term} {bits} {sample_type:?}");
                    continue;
                }
                assert_eq!(
                    unsupported(encoded),
                    RleLosslessError::NotPermitted {
                        photometric_interpretation: PhotometricInterpretation::from_code(term),
                        bits_allocated: bits,
                        sample_type,
                    }
                );
            }
        }
    }
    let signed = description(RGB, (2, 2), 16)
        .with_cell(16, 12, 11, SampleType::Signed)
        .unwrap();
    assert_eq!(
        encode(&signed).unwrap_err().to_string(),
        "the codec does not support this: RLE is not permitted for RGB with 16 bits allocated and \
         signed samples (PS3.5 Table 8.2.2-1)"
    );
    let floats = description(GRAY, (2, 2), 8)
        .with_cell(32, 0, 0, SampleType::Float)
        .unwrap();
    assert_eq!(
        unsupported(encode(&floats)),
        RleLosslessError::FloatingPoint
    );

    // Used by itself, it checks the length of the frame too.
    let gray = description(GRAY, (2, 2), 8);
    assert!(matches!(
        RleLossless::new().encode(&[0; 3], &gray),
        Err(CodecError::WrongLength {
            expected: 4,
            actual: 3
        })
    ));
}
