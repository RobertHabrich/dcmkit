//! Packet headers apart from their packets, in segments PPM of the main header and PPT of the tile-parts
//! (T.800 §A.7.4, §A.7.5; REQ-CODEC-0008).

use dcmkit::codecs::{Contradiction, Jpeg2000Error};
use dcmkit::dictionary::uids;
use dcmkit_test_support::proptest_config;
use proptest::prelude::*;
use proptest::sample::Index;

use super::jpeg::image;
use super::jpeg2000::{
    LOSSLESS, cut_everywhere, decode, encoded, frame_of, image_of, malformed, open, small,
};
use super::jpeg2000_encoder::{Encoder, Headers, repacked};
use super::jpeg2000_peer::{ours, peer};
use crate::common::jpeg2000::{Coding, Cut, segment, tile_part};

const PPM: u8 = 0x60;
const PPT: u8 = 0x61;

/// Bytes of packet headers that are more than an image of the tests has.
const WHOLE: usize = 60_000;

proptest! {
    #![proptest_config(proptest_config(256, 1))]

    /// The same packets are the same image, wherever their headers are, in as many segments as there can be,
    /// and with or without the markers around them.
    // Covers: REQ-CODEC-0008
    #[test]
    fn packets_with_their_headers_apart_are_the_same_image(
        (encoder, _) in encoded(),
        reversible in any::<bool>(),
        in_main in any::<bool>(),
        len in prop_oneof![1_usize..20, 1_usize..3000, Just(WHOLE)],
        markers_stay in any::<bool>(),
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let encoder = Encoder { marked: true, reversible, ..encoder };
        let Ok(stream) = encoder.try_encode() else {
            return Err(TestCaseError::reject("`openjp2` does not encode it"));
        };
        let to = if in_main { Headers::Main } else { Headers::Tile };
        // At most 256 segments.
        let packed = repacked(&stream, to, len.max(stream.len() / 200), markers_stay);
        let set = image_of(&encoder);
        let (expected, _, _) = decode(uids::JPEG2000, &set, &stream).unwrap();
        let (data, _, found) = decode(uids::JPEG2000, &set, &packed).unwrap();
        prop_assert!(data == expected);
        prop_assert_eq!(found, []);
        prop_assert!(!reversible || data == frame_of(&encoder));
        // `openjp2` refuses segments that go over the end of a tile-part, and those of a second tile-part if
        // they count from 0 again, as those of a header do; and a tile-part without any data, which has none
        // where the marker SOP is with each packet.
        if reversible && len == WHOLE && markers_stay && (in_main || !encoder.in_parts) {
            prop_assert_eq!(ours(&encoder, &packed), peer(&packed));
        }
    }
}

proptest! {
    #![proptest_config(proptest_config(256, 1))]

    /// With the packet headers apart, a codestream whose last tile-part does not state its length can end with
    /// the segments SOP of packets without data. The image is whole without them. Whatever else is missing is
    /// an error, and never an image with a part invented.
    // Covers: REQ-CODEC-0004
    #[test]
    fn a_codestream_with_its_headers_apart_that_is_cut_short_is_an_error(
        (encoder, _) in encoded(),
        in_main in any::<bool>(),
        markers_stay in any::<bool>(),
        cut in any::<Index>(),
        // Rather often within the last bytes.
        near in prop::option::of(1_usize..16),
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let encoder = Encoder { marked: true, ..encoder };
        let Ok(stream) = encoder.try_encode() else {
            return Err(TestCaseError::reject("`openjp2` does not encode it"));
        };
        let to = if in_main { Headers::Main } else { Headers::Tile };
        let stream = open(&repacked(&stream, to, WHOLE, markers_stay), true, true);
        let end = stream.len() - 2;
        let mut needed = end;
        while stream[..needed - 2].ends_with(&[0xFF, 0x91, 0, 4]) {
            needed -= 6;
        }
        let set = image_of(&encoder);
        let kept = near.map_or_else(|| cut.index(end), |near| end - near);
        for kept in [needed, end, kept] {
            // A 0 at the end may be padding.
            if kept < needed || stream[kept - 1] == 0 {
                if let Ok((frame, _, _)) = decode(LOSSLESS, &set, &stream[..kept]) {
                    prop_assert!(kept >= needed && frame == frame_of(&encoder));
                }
            } else {
                let (frame, _, _) = decode(LOSSLESS, &set, &stream[..kept]).unwrap();
                prop_assert!(frame == frame_of(&encoder));
            }
        }
    }
}

/// The same as with the headers in place: where a part of a marker SOP is left, that is no data.
// Covers: REQ-CODEC-0004
#[test]
fn a_small_codestream_with_its_headers_apart_that_is_cut_anywhere_is_an_error_or_the_whole_image() {
    if cfg!(miri) {
        return;
    }
    for encoder in small() {
        let stream = encoder.encode();
        for to in [Headers::Main, Headers::Tile] {
            for markers_stay in [false, true] {
                let packed = repacked(&stream, to, WHOLE, markers_stay);
                cut_everywhere(&encoder, &open(&packed, true, true));
            }
        }
    }
}

/// A segment PPM or PPT of this number.
fn headers(marker: u8, index: u8, content: &[u8]) -> Vec<u8> {
    segment(marker, &[&[index], content].concat())
}

/// An image of two tiles of two resolution levels: two packets each, whose headers are a byte 0.
fn cut() -> Cut {
    let cut = Cut::new(16, 8);
    Cut {
        tile: [8; 2],
        coding: Coding {
            levels: 1,
            ..cut.coding
        },
        ..cut
    }
}

/// The number of the tile of a tile-part, its segments and its data.
type Part<'d> = (u16, Vec<Vec<u8>>, &'d [u8]);

/// The codestream of [`cut`] with these segments in its main header, and tile-parts of the tiles of these
/// numbers, each with its segments and its data.
fn stream(main: &[Vec<u8>], parts: &[Part<'_>]) -> Vec<u8> {
    let mut stream = [cut().main_header(), main.concat()].concat();
    let mut count = [0; 2];
    for (tile, segments, data) in parts {
        let index = &mut count[usize::from(*tile)];
        stream.extend(tile_part(*tile, (*index, 0), &segments.concat(), data));
        *index += 1;
    }
    stream.extend([0xFF, 0xD9]);
    stream
}

/// How the headers of the packets can be cut into segments.
// Covers: REQ-CODEC-0008
#[test]
fn packet_headers_can_be_in_any_segments() {
    let set = image(1, (8, 16), 8, 8);
    let none = |tile| (tile, vec![], &[][..]);
    let whole = [&[0, 0, 0, 2, 0, 0][..]; 2].concat();
    let bytewise: Vec<_> = (0..)
        .zip(whole.chunks(1))
        .map(|(at, byte)| headers(PPM, at, byte))
        .collect();
    let backwards = bytewise.iter().rev().cloned().collect::<Vec<_>>();
    let ppt = |index, content| headers(PPT, index, content);
    for (name, main, parts) in [
        (
            "one segment",
            vec![headers(PPM, 0, &whole)],
            vec![none(0), none(1)],
        ),
        (
            "a segment for each byte, the last one first",
            backwards,
            vec![none(0), none(1)],
        ),
        (
            "the headers of a packet in each tile-part, of tiles in turn",
            vec![headers(PPM, 0, &[[0, 0, 0, 1, 0]; 4].concat())],
            vec![none(1), none(0), none(0), none(1)],
        ),
        (
            "a tile-part without a packet",
            vec![headers(PPM, 0, &[&[0; 4], &whole[..]].concat())],
            vec![none(0), none(0), none(1)],
        ),
        (
            "tile-parts with their own, and one tile with its headers in place",
            vec![],
            vec![
                (0, vec![ppt(1, &[0]), ppt(0, &[0])], &[]),
                (1, vec![], &[0; 2]),
            ],
        ),
        (
            "the headers before the tile-part of the packets, and after an empty one",
            vec![],
            vec![
                none(0),
                (0, vec![ppt(0, &[0; 2])], &[]),
                none(0),
                (1, vec![], &[0; 2]),
            ],
        ),
    ] {
        let (data, _, found) = decode(LOSSLESS, &set, &stream(&main, &parts)).expect(name);
        assert!(data.iter().all(|sample| *sample == 128), "{name}");
        assert_eq!(found, [], "{name}");
    }
}

/// What cannot be is an error where it is.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
#[expect(clippy::too_many_lines, reason = "a table of codestreams")]
fn packet_headers_that_cannot_be_are_an_error_with_their_place() {
    let set = image(1, (8, 16), 8, 8);
    let start = cut().main_header().len();
    let at = |offset: usize| u64::try_from(start + offset).unwrap();
    let none = |tile| (tile, vec![], &[][..]);
    let length = |marker, offset| Jpeg2000Error::SegmentLength {
        marker,
        offset: at(offset),
    };
    let index = |parameter, value, offset| Jpeg2000Error::InvalidParameter {
        parameter,
        value,
        offset: at(offset),
    };
    let unexpected = |marker, offset| Jpeg2000Error::UnexpectedMarker {
        marker,
        offset: at(offset),
    };
    let ppt = |index, content| headers(PPT, index, content);
    let tile = |segments| vec![(0, segments, &[][..]), (1, vec![], &[0; 2])];
    let entry = [0, 0, 0, 2, 0, 0];
    let whole = [entry; 2].concat();
    let main = |parts: &[&[u8]]| {
        let segments = (0..).zip(parts).map(|(at, bytes)| headers(PPM, at, bytes));
        (segments.collect::<Vec<_>>(), vec![none(0), none(1)])
    };
    // Of a segment, the marker and the length are 4 bytes. Before those of the first tile-part are 12, and
    // it has 14 without any.
    for (name, (segments, parts), expected) in [
        ("no content", main(&[&whole, &[]]), None),
        (
            "not even a number",
            (vec![segment(PPM, &[])], vec![none(0), none(1)]),
            Some(length(PPM, 0)),
        ),
        (
            "PPT without a number",
            (vec![], tile(vec![segment(PPT, &[])])),
            Some(length(PPT, 12)),
        ),
        (
            "PPM not from 0",
            (vec![headers(PPM, 1, &whole)], vec![none(0), none(1)]),
            Some(index("Zppm", 1, 4)),
        ),
        (
            "PPM with a gap",
            (
                vec![headers(PPM, 2, &entry), headers(PPM, 0, &entry)],
                vec![none(0), none(1)],
            ),
            Some(index("Zppm", 2, 4)),
        ),
        (
            "PPM twice",
            (vec![headers(PPM, 0, &entry); 2], vec![none(0), none(1)]),
            Some(index("Zppm", 0, 11 + 4)),
        ),
        (
            "PPT with a gap",
            (vec![], tile(vec![ppt(0, &[0]), ppt(3, &[0])])),
            Some(index("Zppt", 3, 12 + 6 + 4)),
        ),
        (
            "PPT twice",
            (vec![], tile(vec![ppt(0, &[0]); 2])),
            Some(index("Zppt", 0, 12 + 6 + 4)),
        ),
        (
            "both",
            (vec![headers(PPM, 0, &whole)], tile(vec![ppt(0, &[0; 2])])),
            Some(unexpected(PPT, 17 + 12)),
        ),
        (
            "PPT in the main header",
            (vec![ppt(0, &[0; 2])], vec![none(0), none(1)]),
            Some(unexpected(PPT, 0)),
        ),
        (
            "PPM in a tile-part",
            (vec![], tile(vec![headers(PPM, 0, &whole)])),
            Some(unexpected(PPM, 12)),
        ),
        (
            "PPM ends in a length",
            main(&[&entry, &[0, 0]]),
            Some(length(PPM, 11)),
        ),
        (
            "PPM ends in the headers",
            main(&[&entry, &entry[..5]]),
            Some(length(PPM, 11)),
        ),
        (
            "PPM ends before a tile-part",
            main(&[&entry]),
            Some(length(PPM, 0)),
        ),
        (
            "PPM for more tile-parts",
            main(&[&whole, &entry]),
            Some(length(PPM, 17)),
        ),
        (
            "PPM with a length beyond all",
            main(&[&[0xFF; 9]]),
            Some(length(PPM, 0)),
        ),
        (
            "a header too few",
            main(&[&entry, &[0, 0, 0, 1, 0]]),
            Some(length(PPM, 11)),
        ),
        (
            "none of a tile",
            main(&[&entry, &[0; 4]]),
            Some(length(PPM, 11)),
        ),
        (
            "a header too many, in a segment after",
            main(&[&entry, &[0, 0, 0, 3, 0, 0], &[0]]),
            Some(length(PPM, 22)),
        ),
        (
            "PPT with a header too few",
            (vec![], tile(vec![ppt(0, &[0])])),
            Some(length(PPT, 12)),
        ),
        (
            "PPT with a header too many",
            (vec![], tile(vec![ppt(0, &[0; 2]), ppt(1, &[0])])),
            Some(length(PPT, 12 + 7)),
        ),
        (
            "PPT with a header that goes on",
            (vec![], tile(vec![ppt(0, &[0, 0xC0])])),
            Some(length(PPT, 12)),
        ),
        (
            "one packet with its header in place, and one without",
            (
                vec![],
                vec![
                    (0, vec![], &[0]),
                    (0, vec![ppt(0, &[0])], &[]),
                    (1, vec![], &[0; 2]),
                ],
            ),
            Some(length(PPT, 15 + 12)),
        ),
    ] {
        let stream = stream(&segments, &parts);
        if let Some(expected) = expected {
            assert_eq!(malformed(&set, &stream), expected, "{name}");
        } else {
            decode(LOSSLESS, &set, &stream).expect(name);
        }
    }
    // The headers are there, and not the data of a code block, one of one byte or of two: what is left of a
    // segment SOP is none. Where the packets have no data, it is only too much.
    let sop = [0xFF, 0x91, 0, 4, 0, 0];
    let one = |header: &[u8], data: &[u8]| {
        let first = (0, vec![headers(PPT, 0, header)], data);
        stream(&[], &[first, (1, vec![], &[0; 2])])
    };
    let padded = [0xFF, 0x91, 0, 0];
    for data in (0..sop.len()).map(|len| &sop[..len]).chain([&padded[..]]) {
        let len = data.len();
        for header in [&[0b1110_0001, 0][..], &[0b1110_0010, 0]] {
            let missing = Jpeg2000Error::MissingPackets {
                tile: 0,
                packets: 2,
                len: len.try_into().unwrap(),
            };
            assert_eq!(malformed(&set, &one(header, data)), missing);
        }
        for before in [&[][..], &sop] {
            let data = [before, data].concat();
            let stream = one(&[0; 2], &data);
            let (whole, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
            assert!(whole.iter().all(|sample| *sample == 128));
            let surplus = (len > 0).then(|| Contradiction::Surplus {
                len: len.try_into().unwrap(),
            });
            assert_eq!(found, Vec::from_iter(surplus));
        }
    }
}

/// A 0 at the end that may be padding is no data of a packet, also if the header is apart from them.
// Covers: REQ-CODEC-0004
#[test]
fn a_0_that_may_be_padding_is_no_data_of_a_packet_whose_header_is_apart() {
    let set = image(1, (8, 16), 8, 8);
    // The headers of the last tile: a code block with one byte of data, or none, and a packet without any.
    let ends_with = |header: u8, data: &[u8], is_open: bool| {
        let of = |header| vec![headers(PPT, 0, &[header, 0])];
        let mut stream = stream(&[], &[(0, of(0), &[]), (1, of(header), data)]);
        if is_open {
            stream.truncate(stream.len() - 2);
            let last = (stream.windows(4))
                .rposition(|four| four == [0xFF, 0x90, 0, 10])
                .unwrap();
            stream[last + 6..last + 10].fill(0);
        }
        stream
    };
    let one_byte = 0b1110_0001;
    let missing = Jpeg2000Error::MissingPackets {
        tile: 1,
        packets: 2,
        len: 0,
    };
    assert_eq!(malformed(&set, &ends_with(one_byte, &[0], true)), missing);
    for (header, data, is_open) in [
        (one_byte, &[0][..], false),
        (one_byte, &[0x42], true),
        (one_byte, &[0x42, 0], true),
        (0, &[0], true),
        (0, &[], true),
    ] {
        decode(LOSSLESS, &set, &ends_with(header, data, is_open)).unwrap();
    }
}
