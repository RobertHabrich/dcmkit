//! The decoder of JPEG 2000 (REQ-CODEC-0004, ITU-T T.800), without a codestream of a real image: the
//! conformance corpus has those, and compares them with another decoder. Here they are encoded by
//! `jpeg2000_encoder`, or written by hand from T.800. How much memory decoding takes is in
//! `bounded_memory`.
//!
//! `openjp2` encodes in most of these tests, which takes minutes under Miri. There, the headers are read,
//! and the codestreams that are written by hand are decoded.

use dcmkit::codecs::{
    CodecError, CodestreamHeader, Contradiction, DecodeLimits, DecodeRequest, Decoder,
    Jpeg2000Decoder, Jpeg2000Error, PhotometricInterpretation, PixelDescription, SampleType,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::Dataset;
use dcmkit_test_support::proptest_config;
use openjp2::ProgressionOrder;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::jpeg::{Outcome, decode_as, image};
use super::jpeg2000_encoder::{Encoder, planes, seeds};
use crate::common::jpeg2000::{Cut, segment, tile_part};

pub(super) const LOSSLESS: &str = uids::JPEG2000_LOSSLESS;
const LOSSY: &str = uids::JPEG2000;

pub(super) fn decode(uid: &str, set: &Dataset<'static>, stream: &[u8]) -> Outcome {
    decode_as(uid, Jpeg2000Decoder::new(), set, stream)
}

/// The attributes of the image `encoder` has.
pub(super) fn image_of(encoder: &Encoder) -> Dataset<'static> {
    let number = |number: u32| u16::try_from(number).unwrap();
    let precision = number(encoder.precision);
    let allocated = if precision == 1 {
        1
    } else {
        precision.next_multiple_of(8)
    };
    let mut set = image(
        u16::try_from(encoder.planes.len()).unwrap(),
        (number(encoder.height), number(encoder.width)),
        allocated,
        precision,
    );
    if encoder.signed {
        set.set_u16s(tags::PIXEL_REPRESENTATION, &[1]).unwrap();
    }
    if encoder.transformed {
        let term = if encoder.reversible {
            "YBR_RCT"
        } else {
            "YBR_ICT"
        };
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    }
    set
}

/// The native frame of the image `encoder` has: cells of 1, 8 or 16 bits.
pub(super) fn frame_of(encoder: &Encoder) -> Vec<u8> {
    let samples = (0..encoder.planes[0].len())
        .flat_map(|at| encoder.planes.iter().map(move |plane| plane[at]));
    match encoder.precision {
        1 => {
            let bits: Vec<i32> = samples.collect();
            let byte = |bits: &[i32]| {
                let bits = bits.iter().zip(0..);
                bits.fold(0, |byte, (bit, at)| byte | u8::from(*bit != 0) << at)
            };
            bits.chunks(8).map(byte).collect()
        }
        2..=8 => samples.map(|sample| sample.to_le_bytes()[0]).collect(),
        _ => (samples.map(i32::to_le_bytes))
            .flat_map(|[low, high, _, _]| [low, high])
            .collect(),
    }
}

/// The error of the codec, and whether it is `Malformed`.
fn error(result: Outcome) -> (Jpeg2000Error, bool) {
    let (detail, malformed) = match result {
        Err(CodecError::Malformed(detail)) => (detail, true),
        Err(CodecError::Unsupported(detail)) => (detail, false),
        other => panic!("{other:?}"),
    };
    let detail = detail
        .downcast_ref::<Jpeg2000Error>()
        .expect("the codec's own");
    (detail.clone(), malformed)
}

pub(super) fn malformed(set: &Dataset<'static>, stream: &[u8]) -> Jpeg2000Error {
    let (error, malformed) = error(decode(LOSSLESS, set, stream));
    assert!(malformed, "{error:?}");
    error
}

pub(super) fn unsupported(set: &Dataset<'static>, stream: &[u8]) -> Jpeg2000Error {
    let (error, malformed) = error(decode(LOSSLESS, set, stream));
    assert!(!malformed, "{error:?}");
    error
}

/// A gray image of 8 bits with something of everything.
pub(super) fn gray() -> Encoder {
    Encoder::new(24, 20, 8, planes(1, 24, 20, 8))
}

pub(super) fn color() -> Encoder {
    Encoder::new(24, 20, 8, planes(3, 24, 20, 8))
}

/// `stream` with `bytes` at `at`.
fn with(stream: &[u8], at: usize, bytes: &[u8]) -> Vec<u8> {
    let mut stream = stream.to_vec();
    stream[at..at + bytes.len()].copy_from_slice(bytes);
    stream
}

/// Where the segment of `marker` starts.
pub(super) fn find(stream: &[u8], marker: u8) -> usize {
    let found = stream.windows(2).position(|two| two == [0xFF, marker]);
    found.unwrap()
}

/// `stream` with a segment in its main header, after SIZ.
pub(super) fn with_segment(stream: &[u8], segment: &[u8]) -> Vec<u8> {
    let at = find(stream, 0x52);
    [&stream[..at], segment, &stream[at..]].concat()
}

fn attributes(set: &mut Dataset<'static>, numbers: &[(dcmkit::core::Tag, u16)]) {
    for (tag, number) in numbers {
        set.set_u16s(*tag, &[*number]).unwrap();
    }
}

fn labelled(set: &Dataset<'static>, term: &'static str) -> Dataset<'static> {
    let mut set = set.clone();
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term).unwrap();
    set
}

/// Any image and way to encode it without a loss, and its codestream.
pub(super) fn encoded() -> impl Strategy<Value = (Encoder, Vec<u8>)> {
    encoders().prop_filter_map("`openjp2` does not encode it", |encoder| {
        // Nothing uses it under Miri.
        let stream = if cfg!(miri) {
            vec![]
        } else {
            encoder.try_encode().ok()?
        };
        Some((encoder, stream))
    })
}

fn encoders() -> impl Strategy<Value = Encoder> {
    let size = (
        1_u32..40,
        1_u32..40,
        1_u32..=16,
        any::<bool>(),
        any::<bool>(),
    );
    let cut = (
        prop::option::of(5_i32..30),
        0_i32..5,
        1_i32..4,
        select(vec![4, 8, 16, 64]),
        prop::option::of(select(vec![4, 16, 64])),
        0_i32..64,
        [0_u32..9, 0_u32..9],
    );
    let orders = vec![
        ProgressionOrder::Lrcp,
        ProgressionOrder::Rlcp,
        ProgressionOrder::Rpcl,
        ProgressionOrder::Pcrl,
        ProgressionOrder::Cprl,
    ];
    let packets = (select(orders), any::<bool>(), any::<bool>(), any::<bool>());
    (size, cut, packets).prop_map(|(size, cut, packets)| {
        let (width, height, precision, color, signed) = size;
        let (tile, levels, layers, block, precinct, modes, start) = cut;
        let (order, in_parts, marked, transformed) = packets;
        // Where a resolution level of a tile has no samples, the encoder writes a packet for it all the
        // same if it is in a tile-part of its own, which T.800 §B.6 does not have.
        let (tile, start) = if in_parts {
            (tile.map(|_| 16), [0; 2])
        } else {
            (tile, start)
        };
        // Up to a tile-part for each resolution level of each component of each precinct (PCRL, CPRL). A
        // tile can have 255 (T.800 Table A.6), which the encoder does not check: at most 240 in tiles of
        // 16, 135 with precincts of 16, but 1500 with precincts of 4 and no tiles.
        let precinct = if in_parts && tile.is_none() {
            precinct.map(|side| side.max(16))
        } else {
            precinct
        };
        // The encoder has no lowest resolution level without a sample.
        let shortest = width
            .min(height)
            .min(tile.map_or(u32::MAX, i32::unsigned_abs));
        let levels = levels.min(shortest.ilog2().cast_signed());
        let mut planes = planes(if color { 3 } else { 1 }, width, height, precision);
        let signed = signed && precision > 1;
        if signed {
            for sample in planes.iter_mut().flatten() {
                *sample -= 1 << (precision - 1);
            }
        }
        Encoder {
            signed,
            start,
            tile,
            levels,
            layers,
            block,
            precinct,
            modes,
            // The signs of the samples are apart from how the encoder transforms them.
            transformed: transformed && color && precision > 1,
            order,
            in_parts,
            marked,
            ..Encoder::new(width, height, precision, planes)
        }
    })
}

proptest! {
    #![proptest_config(proptest_config(256, 1))]

    // Covers: REQ-CODEC-0004, REQ-CODEC-0008
    #[test]
    fn a_reversible_codestream_gives_back_every_sample((encoder, stream) in encoded()) {
        if cfg!(miri) {
            return Ok(());
        }
        let set = image_of(&encoder);
        let (data, description, found) = decode(LOSSLESS, &set, &stream).unwrap();
        prop_assert_eq!(found, []);
        prop_assert_eq!(data, frame_of(&encoder));
        let declared = PixelDescription::of(&set).unwrap();
        prop_assert_eq!(description.bits_stored(), declared.bits_stored());
        prop_assert_eq!(description.high_bit(), declared.high_bit());
        prop_assert_eq!(description.sample_type(), declared.sample_type());
    }

    /// Whatever is missing at the end of a codestream, it is an error and never an image with a part
    /// invented; only the marker at the end can be left out. Also where the length of the last
    /// tile-part is not stated, so that nothing in the headers says that something is missing. There an
    /// EPH at the end of the data can be left out as well.
    // Covers: REQ-CODEC-0004
    #[test]
    fn a_codestream_that_is_cut_short_is_an_error(
        (encoder, mut stream) in encoded(),
        cut in any::<Index>(),
        open in any::<bool>(),
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let set = image_of(&encoder);
        if open {
            let mut parts = stream.windows(4).enumerate();
            let (last, _) = parts.rfind(|(_, four)| *four == [0xFF, 0x90, 0, 10]).unwrap();
            stream[last + 6..last + 10].fill(0);
            let (_, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
            prop_assert_eq!(found, []);
        }
        let end = stream.len() - 2;
        whole_or_padded(&encoder, &stream[..end], open);
        // A last packet without data ends with its marker EPH, if it has one. That may be missing, as all
        // of the image is there without it. In the data of a code block no byte after FF is as high.
        let mut needed = end;
        if open && stream[..end].ends_with(&[0xFF, 0x92]) {
            needed -= 2;
            for kept in [needed, needed + 1] {
                whole_or_padded(&encoder, &stream[..kept], open);
            }
        }
        stream.truncate(cut.index(needed));
        let (error, malformed) = error(decode(LOSSLESS, &set, &stream));
        prop_assert!(malformed, "{:?}", error);
    }
}

/// `stream`, whose packets have the markers SOP and EPH, with both, one or none of them, and without the length
/// of its last tile-part.
pub(super) fn open(stream: &[u8], has_sop: bool, has_eph: bool) -> Vec<u8> {
    let find = |from: usize, bytes: &[u8]| {
        let mut rest = stream[from..].windows(bytes.len());
        from + rest.position(|some| some == bytes).unwrap()
    };
    let mut at = find(0, &[0xFF, 0x90, 0, 10]);
    let mut all = stream[..at].to_vec();
    let mut last = at;
    while stream[at + 1] == 0x90 {
        let length: [u8; 4] = stream[at + 6..at + 10].try_into().unwrap();
        let end = at + usize::try_from(u32::from_be_bytes(length)).unwrap();
        let start = find(at, &[0xFF, 0x93]) + 2;
        let mut data = vec![];
        let mut from = start;
        // Neither a packet header nor the data of a code block has a marker in it.
        while from < end {
            let rest = &stream[from..end];
            if !has_sop && rest.starts_with(&[0xFF, 0x91, 0, 4]) {
                from += 6;
            } else if !has_eph && rest.starts_with(&[0xFF, 0x92]) {
                from += 2;
            } else {
                data.push(rest[0]);
                from += 1;
            }
        }
        last = all.len();
        all.extend(&stream[at..at + 6]);
        all.extend(
            u32::try_from(start - at + data.len())
                .unwrap()
                .to_be_bytes(),
        );
        all.extend(&stream[at + 10..start]);
        all.extend(data);
        at = end;
    }
    all[last + 6..last + 10].fill(0);
    [all, stream[at..].to_vec()].concat()
}

/// Small images of few samples and bits, whose packets often have one byte of data or none.
pub(super) fn small() -> impl Iterator<Item = Encoder> {
    let sizes = [(1, 1), (3, 2), (6, 5), (9, 8)];
    let ways = [(1, 0), (1, 5), (2, 0), (3, 0), (3, 4), (3, 9)];
    sizes.into_iter().flat_map(move |(width, height)| {
        [1, 3, 8].into_iter().flat_map(move |precision| {
            ways.into_iter().map(move |(layers, modes)| Encoder {
                layers,
                modes,
                levels: i32::from(width > 3),
                block: 4,
                tile: (width > 8).then_some(6),
                marked: true,
                ..Encoder::new(
                    width,
                    height,
                    precision,
                    planes(1, width, height, precision),
                )
            })
        })
    })
}

/// `stream` has all of the image of `encoder`, but no EOC, and its last byte is needed. So it is the whole image,
/// unless that byte could be padding: a 0 where the last tile-part is `open`, without its length.
fn whole_or_padded(encoder: &Encoder, stream: &[u8], open: bool) {
    let set = image_of(encoder);
    if open && stream.last() == Some(&0) {
        let error = malformed(&set, stream);
        assert!(
            matches!(error, Jpeg2000Error::MissingPackets { .. }),
            "{error:?}"
        );
    } else {
        let (frame, _, _) = decode(LOSSLESS, &set, stream).unwrap();
        assert!(frame == frame_of(encoder), "{encoder:?}");
    }
}

/// Cuts a codestream of the image of `encoder` at each byte: what is left is an error or the whole image, also
/// with the 0 that makes its length even.
pub(super) fn cut_everywhere(encoder: &Encoder, stream: &[u8]) {
    let (set, whole) = (image_of(encoder), frame_of(encoder));
    let (frame, _, found) = decode(LOSSLESS, &set, stream).unwrap();
    assert!(frame == whole && found.is_empty(), "{encoder:?}");
    for len in 0..stream.len() {
        let padding: &[&[u8]] = if len % 2 == 0 { &[&[]] } else { &[&[], &[0]] };
        for padding in padding {
            let rest = [&stream[..len], padding].concat();
            if let Ok((frame, _, _)) = decode(LOSSLESS, &set, &rest) {
                let tail = &rest[rest.len().saturating_sub(8)..];
                assert!(frame == whole, "{len}, {tail:02X?} left, of {encoder:?}");
            }
        }
    }
}

/// Where the last tile-part does not state its length, only its packets show that some of it is missing: also
/// where a part of a marker is left, which could be a packet header or data.
// Covers: REQ-CODEC-0004
#[test]
fn a_small_codestream_that_is_cut_anywhere_is_an_error_or_the_whole_image() {
    if cfg!(miri) {
        return;
    }
    for encoder in small() {
        let stream = encoder.encode();
        for (has_sop, has_eph) in [(false, false), (false, true), (true, false), (true, true)] {
            cut_everywhere(&encoder, &open(&stream, has_sop, has_eph));
        }
    }
}

/// A codestream of one tile with these data, which states their length or does not, and ends with EOC or not.
fn one_tile(data: &[u8], is_stated: bool, has_end: bool) -> Vec<u8> {
    let mut part = tile_part(0, (0, 1), &[], data);
    if !is_stated {
        part[6..10].fill(0);
    }
    let end: &[u8] = if has_end { &[0xFF, 0xD9] } else { &[] };
    [&Cut::new(4, 4).main_header(), &part[..], end].concat()
}

/// A 0 at the end can be there for an even length, so it is not taken for the last byte of a packet if
/// nothing says that the codestream ends there.
// Covers: REQ-CODEC-0004
#[test]
fn a_0_that_may_be_padding_is_no_part_of_a_packet() {
    let set = image(1, (4, 4), 8, 8);
    // The header of a packet without data; and one that has a code block, one coding pass, and a length.
    let used: [&[u8]; 3] = [&[0], &[0b1110_0001, 0], &[0b1110_0010, 0x42, 0]];
    for data in used {
        let expected = Jpeg2000Error::MissingPackets {
            tile: 0,
            packets: 1,
            len: u64::try_from(data.len()).unwrap() - 1,
        };
        assert_eq!(malformed(&set, &one_tile(data, false, false)), expected);
        for (is_stated, has_end) in [(false, true), (true, false), (true, true)] {
            decode(LOSSLESS, &set, &one_tile(data, is_stated, has_end)).unwrap();
        }
    }
    // A last byte that is no 0, and a 0 that no packet needs.
    let no_end = Contradiction::Other("the codestream has no end (EOC)".into());
    for (data, unread) in [
        (&[0b1110_0001, 0x42][..], 0),
        (&[0b1110_0001, 0x42, 0], 1),
        (&[0b1110_0001, 0, 0], 1),
        (&[0, 0], 1),
    ] {
        let (_, _, found) = decode(LOSSLESS, &set, &one_tile(data, false, false)).unwrap();
        let mut expected = vec![no_end.clone()];
        if unread > 0 {
            expected.push(Contradiction::Surplus { len: unread });
        }
        assert_eq!(found, expected);
    }
    // Only the last tile ends with the codestream.
    let mut cut = Cut::new(4, 4);
    cut.tile = [2, 4];
    let mut last = tile_part(1, (0, 1), &[], &[0b1110_0001, 0x42]);
    last[6..10].fill(0);
    let first = tile_part(0, (0, 1), &[], &[0]);
    decode(LOSSLESS, &set, &[cut.main_header(), first, last].concat()).unwrap();
}

/// What a packet has of a code block never ends in `FF` (T.800 §B.10.7). At the end of the data, that is what is
/// left of the marker EPH.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn data_of_a_code_block_that_end_in_ff_are_an_error() {
    let cut = Cut::new(4, 4);
    let set = image(1, (4, 4), 8, 8);
    // The header has the code block, one coding pass, and a length of one byte or two.
    let codestream = |len: u8, after: &[u8]| {
        let packet = [&[0b1110_0000 | len], after].concat();
        let part = tile_part(0, (0, 1), &[], &packet);
        [cut.main_header(), part, vec![0xFF, 0xD9]].concat()
    };
    for (len, right) in [(1, &[0x42][..]), (2, &[0xFF, 0x42])] {
        decode(LOSSLESS, &set, &codestream(len, right)).unwrap();
        decode(
            LOSSLESS,
            &set,
            &codestream(len, &[&[0xFF, 0x92], right].concat()),
        )
        .unwrap();
    }
    for (len, wrong) in [(1, &[0xFF][..]), (2, &[0x42, 0xFF])] {
        let error = malformed(&set, &codestream(len, wrong));
        let damage = "what a packet has of a code block ends in FF";
        let expected = Jpeg2000Error::DamagedData {
            tile: 0,
            component: 0,
            resolution: 0,
            damage,
        };
        assert_eq!(error, expected);
    }
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn an_irreversible_codestream_is_decoded_and_reported_where_none_may_be() {
    if cfg!(miri) {
        return;
    }
    for transformed in [false, true] {
        let encoder = Encoder {
            reversible: false,
            transformed,
            ..color()
        };
        let set = image_of(&encoder);
        let stream = encoder.encode();
        let (data, description, found) = decode(LOSSY, &set, &stream).unwrap();
        assert_eq!(found, []);
        assert_eq!(
            *description.photometric_interpretation(),
            PhotometricInterpretation::Rgb
        );
        let original = frame_of(&encoder);
        let most = data
            .iter()
            .zip(&original)
            .map(|(one, other)| one.abs_diff(*other))
            .max();
        assert!(most <= Some(3), "{most:?}");

        let (same, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        assert_eq!(same, data);
        let texts: Vec<String> = found.iter().map(ToString::to_string).collect();
        assert_eq!(
            texts,
            ["the codestream is irreversible, and its transfer syntax is lossless"]
        );
    }
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn the_header_states_what_the_main_header_does() {
    let gray = Cut {
        start: [3, 5],
        ..Cut::new(70, 60)
    };
    let stream = gray.codestream();
    let expected = CodestreamHeader::new()
        .with_rows(60)
        .with_columns(70)
        .with_samples_per_pixel(1)
        .with_bits_per_sample(8)
        .with_signed(false);
    let decoder = Jpeg2000Decoder::new();
    assert_eq!(decoder.header(&stream).unwrap(), expected);
    // Without the tile-parts, which it does not look at.
    let header = &stream[..find(&stream, 0x90) + 2];
    assert_eq!(decoder.header(header).unwrap(), expected);
    assert!(decoder.header(&header[..header.len() - 2]).is_err());

    let color = Cut {
        components: 3,
        ..Cut::new(2, 2)
    };
    let cod = find(&color.codestream(), 0x52);
    let mut stream = color.codestream();
    stream[cod + 8] = 1;
    stream[42] = 0x8B;
    for (reversible, expected) in [
        (1, PhotometricInterpretation::YbrRct),
        (0, PhotometricInterpretation::YbrIct),
    ] {
        stream[cod + 13] = reversible;
        let header = decoder.header(&stream).unwrap();
        assert_eq!(header.photometric_interpretation, Some(expected));
        assert_eq!(
            (header.bits_per_sample, header.signed),
            (Some(12), Some(true))
        );
    }
}

/// The codestream decides what is there, and the sign is where either says that it is.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn samples_are_signed_if_the_codestream_or_the_data_set_says_so() {
    if cfg!(miri) {
        return;
    }
    let bits = |sample: i32| sample.to_le_bytes()[..2].to_vec();
    for (in_codestream, declared) in [(false, false), (false, true), (true, false), (true, true)] {
        let sample = if in_codestream { -5 } else { 0x0FFB };
        let encoder = Encoder {
            signed: in_codestream,
            levels: 0,
            ..Encoder::new(1, 1, 12, vec![vec![sample]])
        };
        let mut set = image(1, (1, 1), 16, 12);
        attributes(&mut set, &[(tags::PIXEL_REPRESENTATION, declared.into())]);
        let (data, description, found) = decode(LOSSLESS, &set, &encoder.encode()).unwrap();
        assert_eq!(data, bits(sample));
        let signed = in_codestream || declared;
        let sample_type = |signed| {
            if signed {
                SampleType::Signed
            } else {
                SampleType::Unsigned
            }
        };
        assert_eq!(description.sample_type(), sample_type(signed));
        assert_eq!(
            (description.bits_stored(), description.high_bit()),
            (12, 11)
        );
        let expected = Contradiction::Signed {
            declared: sample_type(declared),
            codestream: in_codestream,
        };
        let expected = (in_codestream != declared).then_some(expected);
        assert_eq!(found, Vec::from_iter(expected));
    }
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn bits_stored_follows_the_precision() {
    if cfg!(miri) {
        return;
    }
    let gray = |precision, signed| {
        let mut encoder = Encoder::new(6, 4, precision, planes(1, 6, 4, precision));
        encoder.signed = signed;
        for sample in encoder.planes[0].iter_mut().filter(|_| signed) {
            *sample -= 1 << (precision - 1);
        }
        encoder.encode()
    };
    let lossy = {
        let encoder = Encoder {
            reversible: false,
            ..Encoder::new(6, 4, 16, planes(1, 6, 4, 16))
        };
        encoder.encode()
    };
    // The transfer syntax, the codestream, Bits Allocated and Stored and whether they are signed, and
    // Bits Allocated and Stored and High Bit of the frame.
    let cases = [
        (LOSSLESS, gray(10, false), (16, 16, 0), (16, 10, 9)),
        (LOSSLESS, gray(16, false), (16, 12, 0), (16, 12, 11)),
        // They count where a loss can have carried one past 12 bits, which its transfer syntax may
        // have to say.
        (LOSSLESS, lossy, (16, 12, 0), (16, 16, 15)),
        (LOSSY, gray(16, false), (16, 12, 0), (16, 16, 15)),
        (LOSSY, gray(16, false), (16, 12, 1), (16, 12, 11)),
        // The sign of the codestream is in its highest bit.
        (LOSSLESS, gray(16, true), (16, 12, 0), (16, 16, 15)),
        (LOSSLESS, gray(16, true), (16, 12, 1), (16, 12, 11)),
        (LOSSLESS, gray(12, false), (8, 8, 0), (16, 12, 11)),
        (LOSSLESS, gray(8, true), (32, 32, 1), (32, 8, 7)),
    ];
    for (uid, stream, (allocated, stored, signed), expected) in cases {
        let mut set = image(1, (4, 6), allocated, stored);
        attributes(&mut set, &[(tags::PIXEL_REPRESENTATION, signed)]);
        let (data, description, _) = decode(uid, &set, &stream).unwrap();
        let cell = (
            description.bits_allocated(),
            description.bits_stored(),
            description.high_bit(),
        );
        assert_eq!(cell, expected, "{uid} {allocated} {stored} {signed}");
        assert_eq!(data.len(), 24 * usize::from(cell.0) / 8);
        if allocated == 32 {
            // The sign goes on through the cell.
            assert_eq!(data[..4], [0x80, 0xFF, 0xFF, 0xFF]);
        }
    }
}

/// With the multiple component transformation the frame is RGB. Without it, the label holds, but for one
/// that says that it is there.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn the_codestream_decides_whether_colors_were_transformed() {
    if cfg!(miri) {
        return;
    }
    let of = |term: &str| match term {
        "RGB" => PhotometricInterpretation::Rgb,
        "YBR_FULL" => PhotometricInterpretation::YbrFull,
        "YBR_FULL_422" => PhotometricInterpretation::YbrFull422,
        "YBR_RCT" => PhotometricInterpretation::YbrRct,
        _ => PhotometricInterpretation::YbrIct,
    };
    for (transformed, term, frame, codestream) in [
        (true, "YBR_RCT", "RGB", None),
        (true, "YBR_ICT", "RGB", Some("YBR_RCT")),
        (true, "RGB", "RGB", Some("YBR_RCT")),
        (true, "YBR_FULL", "RGB", Some("YBR_RCT")),
        (true, "YBR_FULL_422", "RGB", Some("YBR_RCT")),
        (false, "RGB", "RGB", None),
        (false, "YBR_FULL", "YBR_FULL", None),
        (false, "YBR_RCT", "RGB", Some("RGB")),
        (false, "YBR_ICT", "RGB", Some("RGB")),
        (false, "YBR_FULL_422", "YBR_FULL", Some("YBR_FULL")),
    ] {
        let encoder = Encoder {
            transformed,
            ..color()
        };
        let set = labelled(&image_of(&color()), term);
        let (data, description, found) = decode(LOSSLESS, &set, &encoder.encode()).unwrap();
        assert_eq!(data, frame_of(&encoder), "{transformed} {term}");
        assert_eq!(*description.photometric_interpretation(), of(frame));
        let expected = codestream.map(|codestream| Contradiction::PhotometricInterpretation {
            declared: of(term),
            codestream: of(codestream),
        });
        assert_eq!(found, Vec::from_iter(expected), "{transformed} {term}");
    }
}

/// A tile can say of itself whether its colors were transformed.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn a_transformation_that_only_a_tile_has_is_undone_and_reported() {
    if cfg!(miri) {
        return;
    }
    let encoder = Encoder {
        transformed: true,
        ..color()
    };
    let stream = encoder.encode();
    let (cod, sot) = (find(&stream, 0x52), find(&stream, 0x90));
    let own = &stream[cod..cod + 14];
    let without = with(&stream, cod + 8, &[0]);
    let length = u32::try_from(stream.len() - sot - 2 + own.len()).unwrap();
    let moved = [
        &without[..sot + 6],
        &length.to_be_bytes(),
        &without[sot + 10..sot + 12],
        own,
        &without[sot + 12..],
    ]
    .concat();
    let set = labelled(&image_of(&encoder), "RGB");
    let (data, _, found) = decode(LOSSLESS, &set, &moved).unwrap();
    assert_eq!(data, frame_of(&encoder));
    let expected = Contradiction::PhotometricInterpretation {
        declared: PhotometricInterpretation::Rgb,
        codestream: PhotometricInterpretation::YbrRct,
    };
    assert_eq!(found, [expected]);
    let (_, _, found) = decode(LOSSLESS, &image_of(&encoder), &moved).unwrap();
    assert_eq!(found, []);
}

// Covers: REQ-CODEC-0004
#[test]
fn what_is_wrong_around_a_complete_image_is_reported() {
    if cfg!(miri) {
        return;
    }
    let encoder = gray();
    let (set, stream) = (image_of(&encoder), encoder.encode());
    let end = stream.len() - 2;
    let no_end = Contradiction::Other("the codestream has no end (EOC)".into());
    let in_file = Contradiction::Other(
        "the codestream is in a JP2 file, of which the rest is ignored".into(),
    );
    let surplus = |len| Contradiction::Surplus { len };
    let file = |after: &[u8], length: u32| {
        [
            &b"\0\0\0\x0CjP  \r\n\x87\n"[..],
            &length.to_be_bytes(),
            b"jp2c",
            &stream,
            after,
        ]
        .concat()
    };
    let len = u32::try_from(stream.len() + 8).unwrap();
    for (stream, expected) in [
        ([&stream[..], &[0]].concat(), vec![]),
        ([&stream[..], &[0xFF]].concat(), vec![]),
        ([&stream[..], b"seven by"].concat(), vec![surplus(7)]),
        (stream[..end].to_vec(), vec![no_end.clone()]),
        ([&stream[..end], &[0]].concat(), vec![no_end.clone()]),
        ([&stream[..end], &[0; 4]].concat(), vec![no_end, surplus(3)]),
        (file(b"", 0), vec![in_file.clone()]),
        (file(b"\0\0\0\x0Afree", len), vec![in_file.clone()]),
        (file(b"abc", 0), vec![in_file, surplus(2)]),
    ] {
        let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        assert_eq!(data, frame_of(&encoder));
        assert_eq!(found, expected);
    }
}

/// Data after the last packet of a tile can show that a packet before was not where it should be.
// Covers: REQ-CODEC-0004
#[test]
fn data_that_no_packet_takes_is_reported() {
    if cfg!(miri) {
        return;
    }
    let cut = Cut {
        data_len: 4,
        ..Cut::new(8, 8)
    };
    let stream = [&cut.codestream()[..], &[0; 3]].concat();
    let set = image(1, (8, 8), 8, 8);
    let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
    assert_eq!(data, [128; 64]);
    assert_eq!(found, [Contradiction::Surplus { len: 3 + 2 }]);
}

/// The trap of `openjp2` and others (case 1 of ADR 0013): where the tile-parts state that there are fewer
/// of them than there are, the rest is dropped without a word. And no tile-part is missing
/// where they state more, if each packet is there.
// Covers: REQ-CODEC-0004
#[test]
fn a_wrong_number_of_tile_parts_does_not_lose_one() {
    if cfg!(miri) {
        return;
    }
    let encoder = Encoder {
        in_parts: true,
        tile: Some(16),
        levels: 3,
        ..gray()
    };
    let set = image_of(&encoder);
    let stream = encoder.encode();
    let parts: Vec<usize> = (stream.windows(4).enumerate())
        .filter(|(_, four)| *four == [0xFF, 0x90, 0, 10])
        .map(|(at, _)| at)
        .collect();
    assert_eq!(parts.len(), 4 * 4, "tiles by resolution levels");
    let stating = |number: &dyn Fn(usize) -> u8| {
        let mut stream = stream.clone();
        for (part, at) in parts.iter().enumerate() {
            stream[at + 11] = number(part);
        }
        stream
    };
    for (number, miscounted) in [
        (&(|_| 0_u8) as &dyn Fn(usize) -> u8, 0),
        (&|part| if part % 4 == 3 { 4 } else { 0 }, 0),
        (&|_| 3, 4),
        (&|_| 1, 4),
        (&|part| if part == 0 { 1 } else { 4 }, 1),
        (&|_| 5, 4),
        (&|part| if part / 4 == 2 { 255 } else { 4 }, 1),
        (&|part| if part % 4 == 0 { 3 } else { 5 }, 4),
    ] {
        let (data, _, found) = decode(LOSSLESS, &set, &stating(number)).unwrap();
        assert_eq!(data, frame_of(&encoder));
        let expected = (miscounted > 0).then(|| {
            Contradiction::Other(format!(
                "tiles with another number of tile-parts than the codestream states: {miscounted}; \
                 all that are there are decoded"
            ))
        });
        assert_eq!(found, Vec::from_iter(expected));
    }
    // The last one gone, of a tile that says how many it has, one that states the wrong number of them,
    // which is that of those left, and one that does not say.
    let last = parts[15];
    let without = |mut stream: Vec<u8>| {
        stream.drain(last..stream.len() - 2);
        stream
    };
    for stated in [4, 3, 0] {
        let error = malformed(&set, &without(stating(&|_| stated)));
        assert!(
            matches!(error, Jpeg2000Error::MissingPackets { tile: 3, .. }),
            "{stated}: {error:?}"
        );
    }
    // A tile gone.
    let mut stream = stream;
    stream.drain(parts[12]..stream.len() - 2);
    assert_eq!(
        malformed(&set, &stream),
        Jpeg2000Error::MissingTile { tile: 3, tiles: 4 }
    );
}

/// The headers of a codestream of 8 by 8 pixels in tiles of 4 by 4, with one thing wrong in each.
// Covers: REQ-CODEC-0004
#[test]
#[expect(clippy::too_many_lines, reason = "a table of headers")]
fn a_header_that_cannot_be_is_an_error_with_its_place() {
    let cut = Cut {
        tile: [4, 4],
        ..Cut::new(8, 8)
    };
    let set = image(1, (8, 8), 8, 8);
    let stream = cut.codestream();
    let (cod, qcd, sot) = (
        find(&stream, 0x52),
        find(&stream, 0x5C),
        find(&stream, 0x90),
    );
    let at = |at: usize| u64::try_from(at).unwrap();
    let invalid = |parameter, value, offset| Jpeg2000Error::InvalidParameter {
        parameter,
        value,
        offset: at(offset),
    };
    let unexpected = |marker, offset| Jpeg2000Error::UnexpectedMarker {
        marker,
        offset: at(offset),
    };
    let length = |marker, offset| Jpeg2000Error::SegmentLength {
        marker,
        offset: at(offset),
    };
    let own = Cut::new(1, 1).coding.of_component(0);
    let twice = [own.clone(), own.clone()].concat();
    let cases = [
        (with(&stream, 1, &[0xD8]), Jpeg2000Error::NoStart),
        (with(&stream, 3, &[0x52]), unexpected(0x52, 2)),
        (with(&stream, 4, &[0, 40]), length(0x51, 2)),
        (with(&stream, 8, &[0; 4]), invalid("Xsiz", 0, 8)),
        (with(&stream, 28, &[0; 4]), invalid("YTsiz", 0, 28)),
        (with(&stream, 32, &[0, 0, 0, 1]), invalid("XTOsiz", 1, 32)),
        (with(&stream, 40, &[0, 0]), invalid("Csiz", 0, 40)),
        (with(&stream, 40, &[0, 2]), length(0x51, 2)),
        (with(&stream, 42, &[38]), invalid("Ssiz", 38, 42)),
        (with(&stream, 43, &[0]), invalid("XRsiz", 0, 43)),
        (with(&stream, cod + 4, &[8]), invalid("Scod", 8, cod + 4)),
        (
            with(&stream, cod + 5, &[5]),
            invalid("the progression order", 5, cod + 5),
        ),
        (
            with(&stream, cod + 6, &[0, 0]),
            invalid("the number of layers", 0, cod + 6),
        ),
        (
            with(&stream, cod + 8, &[1]),
            invalid("the multiple component transformation", 1, cod + 8),
        ),
        (
            with(&stream, cod + 9, &[33]),
            invalid("the number of decomposition levels", 33, cod + 9),
        ),
        (
            with(&stream, cod + 10, &[5]),
            invalid("the code-block width", 5, cod + 10),
        ),
        (with(&stream, cod + 4, &[1]), length(0x52, cod)),
        (
            with(&stream, cod, &[0]),
            Jpeg2000Error::NoMarker { offset: at(cod) },
        ),
        (
            with(&stream, cod + 1, &[0x64]),
            Jpeg2000Error::MissingSegment { marker: 0x52 },
        ),
        (
            with(&stream, qcd + 1, &[0x64]),
            Jpeg2000Error::MissingSegment { marker: 0x5C },
        ),
        (with(&stream, qcd + 1, &[0x93]), unexpected(0x93, qcd)),
        (with(&stream, sot + 3, &[9]), length(0x90, sot)),
        (with(&stream, sot + 4, &[0, 4]), invalid("Isot", 4, sot + 4)),
        (
            with(&stream, sot + 6, &[0, 0, 0, 13]),
            invalid("Psot", 13, sot + 6),
        ),
        (with(&stream, sot + 10, &[1]), invalid("TPsot", 1, sot + 10)),
        (with(&stream, sot + 13, &[0xD9]), unexpected(0xD9, sot + 12)),
        (
            [&stream[..sot], &twice, &stream[sot..]].concat(),
            unexpected(0x53, sot + own.len()),
        ),
        (
            with(&stream, sot + 6, &[0, 0, 0x10, 0]),
            Jpeg2000Error::Truncated {
                codestream_len: at(stream.len()),
            },
        ),
        (
            [cut.main_header(), vec![0xFF, 0xD9]].concat(),
            unexpected(0xD9, cut.main_header().len()),
        ),
        (
            {
                let empty: Vec<u8> = (0..4)
                    .flat_map(|tile| tile_part(tile, (0, 1), &[], &[]))
                    .collect();
                [cut.main_header(), empty].concat()
            },
            Jpeg2000Error::MissingPackets {
                tile: 0,
                packets: 1,
                len: 0,
            },
        ),
    ];
    for (stream, expected) in cases {
        assert_eq!(malformed(&set, &stream), expected);
    }

    // The parameters of the samples cannot change after the first tile-part, and only once in it.
    let coding = cut.coding.segment();
    let parts = |first: &[u8], second: &[u8]| {
        let mut stream = Cut::new(8, 8).main_header();
        let start = stream.len();
        stream.extend(tile_part(0, (0, 2), first, &[]));
        stream.extend(tile_part(0, (1, 2), second, &[0]));
        (stream, start)
    };
    let (stream, start) = parts(&[], &coding);
    assert_eq!(malformed(&set, &stream), unexpected(0x52, start + 26));
    let (stream, start) = parts(&coding.repeat(2), &[]);
    assert_eq!(malformed(&set, &stream), unexpected(0x52, start + 26));
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn what_is_not_decoded_is_unsupported() {
    let cut = Cut::new(8, 8);
    let set = image(1, (8, 8), 8, 8);
    let stream = cut.codestream();
    let (cod, qcd) = (find(&stream, 0x52), find(&stream, 0x5C));
    let offset = u64::try_from(cod).unwrap();
    let high_throughput = Jpeg2000Error::HighThroughput { offset };
    let extension = Jpeg2000Error::Extension { offset };
    let packed = Jpeg2000Error::PackedHeaders { offset };
    let own = cut.coding.of_component(0);
    let late = Jpeg2000Error::LateDefault {
        marker: 0x52,
        offset: offset + u64::try_from(own.len()).unwrap(),
    };
    for (stream, expected) in [
        (
            with(&stream, 43, &[2]),
            Jpeg2000Error::Subsampled { component: 0 },
        ),
        (
            with(&stream, 42, &[16]),
            Jpeg2000Error::Precision { precision: 17 },
        ),
        (with(&stream, cod + 12, &[0x40]), high_throughput.clone()),
        // CAP with the bit of Part 15.
        (
            with_segment(&stream, &segment(0x50, &[0, 2, 0, 0, 0, 0])),
            high_throughput,
        ),
        (with(&stream, cod + 8, &[2]), extension.clone()),
        (with(&stream, cod + 13, &[2]), extension.clone()),
        (
            with_segment(&stream, &segment(0x74, &[0; 8])),
            extension.clone(),
        ),
        (with_segment(&stream, &segment(0x5E, &[0, 1, 3])), extension),
        (
            with(&stream, qcd + 4, &[3]),
            Jpeg2000Error::Extension {
                offset: u64::try_from(qcd).unwrap(),
            },
        ),
        (
            with_segment(&stream, &segment(0x60, &[0; 8])),
            packed.clone(),
        ),
        (with_segment(&stream, &segment(0x61, &[0; 8])), packed),
        (with_segment(&stream, &own), late),
    ] {
        assert_eq!(unsupported(&set, &stream), expected);
    }

    let color = Cut {
        components: 3,
        ..Cut::new(8, 8)
    };
    let stream = color.codestream();
    assert_eq!(
        unsupported(&set, &stream),
        Jpeg2000Error::ComponentCount {
            declared: 1,
            codestream: 3,
        }
    );
    let set = image(3, (8, 8), 8, 8);
    for component in [[8, 1, 1], [0x87, 1, 1]] {
        assert_eq!(
            unsupported(&set, &with(&stream, 48, &component)),
            Jpeg2000Error::DifferingComponents { component: 2 }
        );
    }
    let shared = unsupported(&labelled(&set, "YBR_PARTIAL_422"), &stream);
    assert!(matches!(shared, Jpeg2000Error::SharedSamples { .. }));

    let four = Cut {
        components: 4,
        ..Cut::new(8, 8)
    };
    let stream = four.codestream();
    let stream = with(&stream, find(&stream, 0x52) + 8, &[1]);
    assert_eq!(
        unsupported(&image(4, (8, 8), 8, 8), &stream),
        Jpeg2000Error::ColorTransform { components: 4 }
    );

    let mut float = image(1, (8, 8), 32, 32);
    float.remove(tags::HIGH_BIT);
    let description = PixelDescription::of(&image(1, (8, 8), 32, 32)).unwrap();
    let description = description
        .with_cell(32, 32, 31, SampleType::Float)
        .unwrap();
    let request = DecodeRequest::new(&description, LOSSLESS);
    let found = Jpeg2000Decoder::new().decode(&cut.codestream(), &request);
    let found = found.map(|_| unreachable!("it is refused"));
    assert_eq!(error(found), (Jpeg2000Error::FloatingPoint, false));
}

/// Segments that mean nothing to decoding are not read, wrong as they may be.
// Covers: REQ-CODEC-0004
#[test]
fn a_segment_that_decoding_does_not_need_is_skipped() {
    if cfg!(miri) {
        return;
    }
    let encoder = gray();
    let (set, stream) = (image_of(&encoder), encoder.encode());
    for (marker, content) in [
        (0x64, &b"\0\x01a comment"[..]),
        (0x55, b"\0\x50\0\0\0\0\0\x01"),
        (0x57, b"\0"),
        (0x63, b"\0"),
        (0x50, &[0, 0, 0, 0]),
        (0x6F, b"of no standard"),
    ] {
        let stream = with_segment(&stream, &segment(marker, content));
        let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        assert_eq!((data, found), (frame_of(&encoder), vec![]), "{marker:X}");
    }
    let (data, _, _) = decode(LOSSLESS, &set, &with_segment(&stream, &[0xFF, 0x30])).unwrap();
    assert_eq!(data, frame_of(&encoder));
}

/// The size is the codestream's, and the limit is on the frame it gives.
// Covers: REQ-CODEC-0004
#[test]
fn a_frame_of_another_size_is_decoded_within_the_limit() {
    let stream = Cut::new(8, 8).codestream();
    let set = image(1, (4, 4), 8, 8);
    let description = PixelDescription::of(&set).unwrap();
    let request = |most| {
        let limits = DecodeLimits::new().with_max_frame_len(most);
        DecodeRequest::new(&description, LOSSLESS).with_limits(limits)
    };
    let decoder = Jpeg2000Decoder::new();
    assert!(matches!(
        decoder.decode(&stream, &request(63)),
        Err(CodecError::FrameTooLarge {
            needed: 64,
            limit: 63,
        })
    ));
    let wide = Cut {
        tile: [70_000, 1],
        ..Cut::new(70_000, 1)
    };
    assert!(matches!(
        decode(LOSSLESS, &set, &wide.codestream()),
        Err(CodecError::ImageSize {
            rows: 1,
            columns: 70_000,
        })
    ));
    if cfg!(miri) {
        return;
    }
    let whole = decoder.decode(&stream, &request(64)).unwrap();
    assert_eq!(whole.data(), [128; 64]);
    let (_, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
    assert_eq!(
        found,
        [
            Contradiction::Rows {
                declared: 4,
                codestream: 8,
            },
            Contradiction::Columns {
                declared: 4,
                codestream: 8,
            },
        ]
    );
}

/// Damage never makes more than an error or another image.
// Covers: REQ-CODEC-0004
#[test]
fn every_damaged_byte_of_the_seeds_is_an_error_or_an_image() {
    if cfg!(miri) {
        return;
    }
    for (name, _, stream) in seeds() {
        let header = Jpeg2000Decoder::new().header(&stream).unwrap();
        let samples = header.samples_per_pixel.unwrap();
        let set = image(samples, (4, 6), 16, 16);
        for at in 0..stream.len() {
            for byte in [0, 1, 0x7F, 0xFF, stream[at] ^ 0x10] {
                if let Ok((data, description, _)) = decode(LOSSY, &set, &with(&stream, at, &[byte]))
                {
                    let len = u64::try_from(data.len()).ok();
                    assert_eq!(len, description.frame_len().ok(), "{name}, byte {at}");
                }
            }
        }
    }
}

/// The example of T.800 §J.10, whose text has the samples that it decodes to: an image of one column, with
/// a wavelet transformation, and its code blocks in two packets.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn the_example_of_the_standard_is_decoded() {
    let mut size = vec![0, 0];
    for number in [1_u32, 9, 0, 0, 1, 9, 0, 0] {
        size.extend(number.to_be_bytes());
    }
    size.extend([0, 1, 7, 1, 1]);
    let data = [
        0xC7, 0xD4, 0x0C, 0x01, 0x8F, 0x0D, 0xC8, 0x75, 0x5D, 0xC0, 0x7C, 0x21, 0x80, 0x0F, 0xB1,
        0x76,
    ];
    let stream = [
        &[0xFF, 0x4F][..],
        &segment(0x51, &size),
        &segment(0x5C, &[0x40, 0x40, 0x48, 0x48, 0x50]),
        &segment(0x52, &[0, 0, 0, 1, 0, 1, 4, 4, 0, 1]),
        &tile_part(0, (0, 1), &[], &data),
        &[0xFF, 0xD9],
    ]
    .concat();
    let (samples, _, found) = decode(LOSSLESS, &image(1, (9, 1), 8, 8), &stream).unwrap();
    assert_eq!(samples, [101, 103, 104, 105, 96, 97, 96, 102, 109]);
    assert_eq!(found, []);
}

/// What shows by itself that the coded data are damaged is an error with its place, as the samples would
/// be wrong.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn damage_that_shows_is_an_error_with_its_place() {
    // 11 bits for the header: 1, 1, 1, 0, two bits more for the length, and that.
    const DAMAGED: [u8; 33] = {
        let mut data = [0x5A; 33];
        (data[0], data[1]) = (0b1110_1101, 0b1111_0000);
        data
    };
    let cut = |modes, components| {
        let cut = Cut::new(8, 8);
        Cut {
            components,
            coding: crate::common::jpeg2000::Coding {
                modes,
                ..cut.coding
            },
            ..cut
        }
    };
    // One code block, with at most 9 bit planes. A packet has: 1 as it has anything, 1 as it has the block,
    // the planes that are 0 up to a 1, the number of coding passes, and the length of the data.
    for (name, modes, data, damage) in [
        (
            "nine planes of 0, up to 1100 0000 000",
            0,
            &[0xC0, 0x00][..],
            "a code block has as many bit planes of 0 as its subband can have",
        ),
        (
            "FF and then a byte of more than 7 bits",
            0,
            &[0xFF, 0x90],
            "a packet header has a marker in it",
        ),
        (
            "32 coding passes, 1111 11010, where nine planes have 25",
            0,
            &[0xFF, 0b0101_0000, 0, 0],
            "a code block has more coding passes than its bit planes can have",
        ),
        (
            "a length of ever more bits",
            0,
            &[0xEF, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F],
            "a code block has a length of more than 32 bits",
        ),
        (
            "one coding pass of 31 bytes, of which not all are read, which does not end with 1010",
            0x20,
            &DAMAGED,
            "a code block has a wrong segmentation symbol",
        ),
        (
            "one coding pass, which ends in the predictable way, of far more bytes than it takes",
            0x14,
            &DAMAGED,
            "a code block has data that do not end in the predictable way",
        ),
    ] {
        for before in [0_u16, 2] {
            // The components before have nothing.
            let stream = [
                &cut(modes, before + 1).main_header()[..],
                &tile_part(0, (0, 1), &[], &[&vec![0; before.into()], data].concat()),
                &[0xFF, 0xD9],
            ]
            .concat();
            let expected = Jpeg2000Error::DamagedData {
                tile: 0,
                component: before,
                resolution: 0,
                damage,
            };
            let set = image(before + 1, (8, 8), 8, 8);
            assert_eq!(malformed(&set, &stream), expected, "{name}");
        }
    }
    let error = Jpeg2000Error::DamagedData {
        tile: 3,
        component: 1,
        resolution: 2,
        damage: "a packet header has a marker in it",
    };
    assert_eq!(
        error.to_string(),
        "the coded data of the tile 3, component 1, resolution level 2, are damaged: a packet header has \
         a marker in it"
    );
}

/// Where every segment ends in the predictable way, one changed bit in the data of a tile shows there, but for
/// those of a pass whose bits are as they are and not arithmetic coded. An error is never for another tile.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn a_changed_bit_shows_by_the_predictable_termination() {
    if cfg!(miri) {
        return;
    }
    // The code-block style, and how many of ten changes show at least.
    for (modes, least) in [(0x10, 9), (0x14, 8), (0x34, 8), (0x11, 1), (0x15, 1)] {
        let mut encoder = Encoder {
            tile: Some(32),
            // One packet for each tile, whose header is far before the bytes that are changed.
            levels: 0,
            modes,
            ..Encoder::new(64, 32, 12, planes(1, 64, 32, 12))
        };
        // Noise, whose lowest bit planes take most of the data.
        for (at, sample) in (1_i32..).zip(&mut encoder.planes[0]) {
            *sample = at.wrapping_mul(0x2545_F491) >> 16 & 0xFFF;
        }
        let stream = encoder.encode();
        let set = image_of(&encoder);
        assert_eq!(
            decode(LOSSLESS, &set, &stream).unwrap().0,
            frame_of(&encoder)
        );

        let second = stream
            .windows(6)
            .rposition(|six| six == [0xFF, 0x90, 0, 10, 0, 1])
            .unwrap();
        let (mut found, mut all) = (0, 0);
        for (tile, data) in [(0, 400..second), (1, second + 400..stream.len() - 2)] {
            for at in data.step_by(17) {
                all += 1;
                let changed = with(&stream, at, &[stream[at] ^ 1 << (at % 7)]);
                let Err(CodecError::Malformed(error)) = decode(LOSSLESS, &set, &changed) else {
                    continue;
                };
                let Some(Jpeg2000Error::DamagedData {
                    tile: of, damage, ..
                }) = error.downcast_ref()
                else {
                    panic!("{error}");
                };
                assert_eq!(*of, tile, "{error}");
                found += u32::from(damage.contains("predictable"));
            }
        }
        assert!(
            all > 50 && 10 * found >= least * all,
            "{modes:#x}: {found} of {all}"
        );
    }
}

/// A subband can have up to 37 bit planes, whatever the samples have. Coefficients of a reversible
/// transformation that take more than 32 bits are damage, and those of an irreversible one are not: by the
/// step, they can be of any size.
// Covers: REQ-CODEC-0008
#[test]
fn coefficients_can_have_as_many_bit_planes_as_the_headers_can_say() {
    let decoded = |guard: u8, exponent: u8, reversible: u8, data: &[u8]| {
        let mut header = Cut::new(8, 8).main_header();
        let (cod, qcd) = (find(&header, 0x52), find(&header, 0x5C));
        header[cod + 13] = reversible;
        header[qcd + 4] = guard << 5;
        header[qcd + 5] = exponent << 3;
        let part = tile_part(0, (0, 1), &[], data);
        let stream = [&header[..], &part, &[0xFF, 0xD9]].concat();
        decode(LOSSY, &image(1, (8, 8), 8, 8), &stream)
    };
    // One coding pass of two bytes on the highest bit plane there can be.
    let highest = [0b1110_0010, 0x12, 0x34];
    let (error, is_malformed) = error(decoded(7, 31, 1, &highest));
    assert!(is_malformed);
    assert_eq!(
        error,
        Jpeg2000Error::DamagedData {
            tile: 0,
            component: 0,
            resolution: 0,
            damage: "a coefficient has more than 31 bits",
        }
    );
    // By the step, that is about 2 to the power of 13 there, so that the samples are at an end of their
    // range or in the middle of it. With an exponent of 8 and 14 planes, the values are the same.
    let (deep, _, _) = decoded(7, 31, 0, &highest).unwrap();
    assert!(deep.iter().all(|sample| [0, 128, 255].contains(sample)));
    assert!(deep.iter().any(|sample| *sample != 128));
    assert_eq!(decoded(7, 8, 0, &highest).unwrap().0, deep);
    assert_eq!(decoded(7, 8, 1, &highest).unwrap().0, deep);
}

/// Data that end where a packet does show no less than others that something is missing (case 2 of
/// ADR 0013).
// Covers: REQ-CODEC-0004
#[test]
fn data_that_end_at_a_packet_are_not_complete() {
    if cfg!(miri) {
        return;
    }
    for order in [ProgressionOrder::Lrcp, ProgressionOrder::Rpcl] {
        let encoder = Encoder {
            order,
            layers: 3,
            ..gray()
        };
        let mut stream = encoder.encode();
        // The length of the one tile-part is not stated.
        let part = find(&stream, 0x90);
        stream[part + 6..part + 10].fill(0);
        let data = find(&stream, 0x93) + 2;
        let set = image_of(&encoder);
        for end in data..stream.len() - 2 {
            let error = malformed(&set, &stream[..end]);
            assert!(
                matches!(error, Jpeg2000Error::MissingPackets { tile: 0, .. }),
                "{end}: {error:?}"
            );
        }
    }
}

/// Nothing is shared between frames: several threads decode the same and different ones at once, each to
/// what one thread alone gets.
// Covers: REQ-CODEC-0004
#[test]
fn frames_decode_on_several_threads_at_once() {
    if cfg!(miri) {
        return;
    }
    let encoder = |width, reversible| Encoder {
        reversible,
        tile: Some(64),
        ..Encoder::new(width, 90, 12, planes(1, width, 90, 12))
    };
    let frames: Vec<_> = (0..8_u32)
        .map(|at| {
            let encoder = encoder(100 + 10 * (at % 4), at % 2 == 0);
            let (set, stream) = (image_of(&encoder), encoder.encode());
            let (alone, _, _) = decode(LOSSY, &set, &stream).unwrap();
            (set, stream, alone)
        })
        .collect();
    let barrier = std::sync::Barrier::new(frames.len());
    std::thread::scope(|scope| {
        for (set, stream, alone) in &frames {
            scope.spawn(|| {
                barrier.wait();
                for _ in 0..10 {
                    let (data, _, _) = decode(LOSSY, set, stream).unwrap();
                    assert!(data == *alone);
                }
            });
        }
    });
}
