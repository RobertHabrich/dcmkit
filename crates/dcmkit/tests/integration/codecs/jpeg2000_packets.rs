//! How the decoder of JPEG 2000 finds the packets of a codestream and what counts for them (REQ-CODEC-0004):
//! their order (T.800 §A.6.6, §B.12), how long it may take to go through it, the parameters of a tile
//! before those of the main header, tile-parts that are not one tile after the other, and regions of
//! interest.

use dcmkit::codecs::Jpeg2000Error;
use dcmkit_test_support::proptest_config;
use openjp2::ProgressionOrder;
use proptest::prelude::*;

use super::jpeg::image;
use super::jpeg2000::{
    LOSSLESS, color, decode, encoded, find, frame_of, gray, image_of, malformed, unsupported,
    with_segment,
};
use super::jpeg2000_encoder::{Encoder, Progression, order_changes, with_segments};
use crate::common::jpeg2000::{Coding, Cut, segment, tile_part};

/// The segment of `marker` in the main header.
fn segment_of(stream: &[u8], marker: u8) -> Vec<u8> {
    let at = find(stream, marker);
    let length = u16::from_be_bytes([stream[at + 2], stream[at + 3]]);
    stream[at..at + 2 + usize::from(length)].to_vec()
}

/// `cut` with its packets in the order of this number.
fn in_order(cut: &Cut, order: u8) -> Vec<u8> {
    let mut stream = cut.codestream();
    let cod = find(&stream, 0x52);
    stream[cod + 5] = order;
    stream
}

/// All packets of an image of up to 3 resolution levels and 3 layers, in the order of this number.
const fn all(order: u8) -> Progression {
    (0, 0, 3, 3, 3, order)
}

/// Where the main header and a tile both have progressions, those of the tile are its order, and those of
/// the main header no part of it.
// Covers: REQ-CODEC-0004
#[test]
fn the_progressions_of_a_tile_replace_those_of_the_main_header() {
    if cfg!(miri) {
        return;
    }
    // Component by component from the last, which gives an image of the wrong colors in the other order.
    let encoder = color();
    let mut backwards = Encoder {
        order: ProgressionOrder::Cprl,
        ..color()
    };
    backwards.planes.reverse();
    let stream = backwards.encode();
    let (set, frame) = (image_of(&encoder), frame_of(&encoder));
    let from_last = order_changes(&[(0, 2, 1, 3, 3, 4), (0, 1, 1, 3, 2, 4), (0, 0, 1, 3, 1, 4)]);
    let from_first = order_changes(&[(0, 0, 1, 3, 3, 4)]);
    for (name, main, tile) in [
        ("of the main header", &from_last[..], &[][..]),
        ("of the tile", &[], &from_last),
        ("of both", &from_first, &from_last),
    ] {
        let stream = with_segments(&stream, main, |_, _| tile.to_vec());
        let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        assert!(data == frame, "{name}");
        assert_eq!(found, [], "{name}");
    }
    let swapped = with_segments(&stream, &from_last, |_, _| from_first.clone());
    let (data, _, _) = decode(LOSSLESS, &set, &swapped).unwrap();
    assert!(data == frame_of(&backwards));
}

/// A later tile-part continues the progressions that the first one started.
// Covers: REQ-CODEC-0004
#[test]
fn a_later_tile_part_has_more_progressions() {
    let encoder = Encoder {
        in_parts: true,
        order: ProgressionOrder::Rlcp,
        layers: 2,
        ..gray()
    };
    let set = image(1, (20, 24), 8, 8);
    let of_part = |part: u8| order_changes(&[(part, 0, 2, part + 1, 1, 1)]);
    let elsewhere = order_changes(&[(0, 0, 2, 3, 1, 4)]);
    if !cfg!(miri) {
        // Each resolution level in a tile-part, and each says that it comes.
        let stream = encoder.encode();
        for main in [&[][..], &elsewhere] {
            let stream = with_segments(&stream, main, |_, part| of_part(part));
            let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
            assert!(data == frame_of(&encoder));
            assert_eq!(found, []);
        }
        // Those of some packets are in none.
        let stream = with_segments(&stream, &[], |_, part| match part {
            2 => vec![],
            _ => of_part(part),
        });
        let error = malformed(&set, &stream);
        assert!(
            matches!(error, Jpeg2000Error::MissingPackets { tile: 0, .. }),
            "{error:?}"
        );
    }

    // Where the first one has none, it is not clear what the packets in it are.
    for main in [&[][..], &elsewhere] {
        let start = [&Cut::new(20, 24).main_header()[..], main].concat();
        let stream = [
            &start[..],
            &tile_part(0, (0, 2), &[], &[]),
            &tile_part(0, (1, 2), &of_part(0), &[0]),
        ]
        .concat();
        assert_eq!(
            malformed(&set, &stream),
            Jpeg2000Error::UnexpectedMarker {
                marker: 0x5F,
                offset: u64::try_from(start.len() + 14 + 12).unwrap(),
            }
        );
    }
}

/// The ends that are stated can be beyond those of the image, and 0 is one for the components.
// Covers: REQ-CODEC-0004
#[test]
fn a_progression_can_end_beyond_the_image() {
    if cfg!(miri) {
        return;
    }
    let encoder = Encoder {
        order: ProgressionOrder::Rpcl,
        layers: 2,
        ..color()
    };
    let (set, stream) = (image_of(&encoder), encoder.encode());
    for progressions in [
        &[(0, 0, 2, 3, 0, 2)][..],
        &[(0, 0, 65535, 255, 255, 2)],
        // Some of which the image has nothing.
        &[(9, 0, 2, 33, 3, 0), (0, 0, 2, 33, 0, 2), (0, 3, 2, 3, 0, 1)],
    ] {
        let of_tile = order_changes(progressions);
        for (main, tile) in [(&of_tile[..], &[][..]), (&[], &of_tile)] {
            let stream = with_segments(&stream, main, |_, _| tile.to_vec());
            let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
            assert!(data == frame_of(&encoder), "{progressions:?}");
            assert_eq!(found, []);
        }
    }
    // Two bytes for a component, of which the first is not 0 where 256 is the end.
    let many = Cut {
        components: 300,
        data_len: 300,
        ..Cut::new(4, 4)
    };
    let set = image(300, (4, 4), 8, 8);
    let entry = |first: u16, end: u16| {
        let [first, end] = [first, end].map(u16::to_be_bytes);
        [&[0][..], &first, &[0, 1, 1], &end, &[0]].concat()
    };
    for entries in [entry(0, 0), [entry(256, 0), entry(0, 256)].concat()] {
        let stream = with_segments(&many.codestream(), &segment(0x5F, &entries), |_, _| vec![]);
        let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        assert_eq!((data, found), (vec![128; 4 * 4 * 300], vec![]));
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn a_progression_that_cannot_be_is_an_error_with_its_place() {
    let stream = Cut::new(8, 8).codestream();
    let set = image(1, (8, 8), 8, 8);
    let at = u64::try_from(find(&stream, 0x52)).unwrap();
    let invalid = |parameter, value, after| Jpeg2000Error::InvalidParameter {
        parameter,
        value,
        offset: at + after,
    };
    let length = Jpeg2000Error::SegmentLength {
        marker: 0x5F,
        offset: at,
    };
    let changes = |progression| order_changes(&[progression]);
    for (segment, expected) in [
        (segment(0x5F, &[]), length.clone()),
        (segment(0x5F, &[0; 8]), length),
        (changes((0, 0, 0, 1, 1, 0)), invalid("LYEpoc", 0, 6)),
        (changes((1, 0, 1, 1, 1, 0)), invalid("REpoc", 1, 8)),
        (changes((0, 0, 1, 0, 1, 0)), invalid("REpoc", 0, 8)),
        (changes((0, 1, 1, 1, 1, 0)), invalid("CEpoc", 1, 9)),
        (
            changes((0, 0, 1, 1, 1, 5)),
            invalid("the progression order", 5, 10),
        ),
        (
            order_changes(&[all(0)]).repeat(2),
            Jpeg2000Error::UnexpectedMarker {
                marker: 0x5F,
                offset: at + 11,
            },
        ),
        // It leaves out what there is.
        (
            changes((1, 0, 1, 2, 1, 0)),
            Jpeg2000Error::MissingPackets {
                tile: 0,
                packets: 1,
                len: 1,
            },
        ),
    ] {
        assert_eq!(malformed(&set, &with_segment(&stream, &segment)), expected);
    }

    // What `openjp2` cannot read.
    let not_read = Jpeg2000Error::Progressions { tile: 0 };
    let many = with_segment(&stream, &order_changes(&[(0, 0, 1, 1, 1, 0); 32]));
    assert_eq!(unsupported(&set, &many), not_read);
    let components = Cut {
        components: 256,
        data_len: 256,
        ..Cut::new(2, 2)
    };
    let set_256 = image(256, (2, 2), 8, 8);
    let stream_256 = with_segment(&components.codestream(), &changes((0, 0, 1, 1, 0, 0)));
    assert_eq!(unsupported(&set_256, &stream_256), not_read);
    if !cfg!(miri) {
        let most = with_segment(&stream, &order_changes(&[(0, 0, 1, 1, 1, 0); 31]));
        decode(LOSSLESS, &set, &most).unwrap();
    }
}

proptest! {
    #![proptest_config(proptest_config(128, 1))]

    /// The order of the packets is that of the progressions, whatever COD says, and it does not matter
    /// into how many of them it is divided.
    // Covers: REQ-CODEC-0004
    #[test]
    fn progressions_give_the_order_wherever_they_are(
        (encoder, mut stream) in encoded(),
        other in 0_u8..5,
        divided in any::<bool>(),
        (in_main, in_tiles) in prop_oneof![Just((true, false)), Just((false, true)), Just((true, true))],
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let order = match encoder.order {
            ProgressionOrder::Lrcp => 0,
            ProgressionOrder::Rlcp => 1,
            ProgressionOrder::Rpcl => 2,
            ProgressionOrder::Pcrl => 3,
            ProgressionOrder::Cprl => 4,
        };
        let right: Vec<Progression> = match order {
            _ if !divided => vec![all(order)],
            // By what comes first in the order: the layers, the resolution levels, or the components.
            0 => (1..=3).map(|layers| (0, 0, layers, 33, 0, order)).collect(),
            1 | 2 => (0..5).map(|level| (level, 0, 3, level + 1, 0, order)).collect(),
            3 => vec![all(order); 2],
            _ => (0..3).map(|component| (0, component, 3, 33, component + 1, order)).collect(),
        };
        let right = right.into_iter().map(|(level, component, layers, levels, components, order)| {
            // As many levels as the image has are more than `all` says.
            let levels = if levels == 3 { 33 } else { levels };
            (level, component, layers, levels, components, order)
        });
        let right = order_changes(&right.collect::<Vec<_>>());
        let wrong = order_changes(&[(0, 0, 3, 33, 0, other)]);
        let cod = find(&stream, 0x52);
        stream[cod + 5] = other;
        let main = match (in_main, in_tiles) {
            (true, false) => right.clone(),
            (true, true) => wrong,
            _ => vec![],
        };
        let stream = with_segments(&stream, &main, |_, part| {
            if in_tiles && part == 0 { right.clone() } else { vec![] }
        });
        let set = image_of(&encoder);
        let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        prop_assert_eq!(found, []);
        prop_assert_eq!(data, frame_of(&encoder));
    }
}

/// Codestreams of up to a few thousand bytes, and one with a byte for each packet, that would have
/// `openjp2` look for packets for seconds to minutes.
// Covers: REQ-CODEC-0004
#[test]
fn a_codestream_that_takes_too_long_to_find_its_packets_is_refused() {
    let own = |component: u8, precincts: &[u8]| {
        let levels = u8::try_from(precincts.len() - 1).unwrap();
        let style = [&[component, 1, levels, 4, 4, 0, 1], precincts].concat();
        segment(0x53, &style)
    };
    // One component has the narrowest precincts and one the lowest: the grid has every pixel.
    let (narrow, low) = (own(0, &[0xF0]), own(1, &[0x0F]));
    let two = |progressions: usize, order| Cut {
        components: 2,
        more: vec![
            narrow.clone(),
            low.clone(),
            order_changes(&vec![(0, 0, 1, 255, 2, order); progressions]),
        ],
        data_len: 2 * 1024,
        ..Cut::new(1024, 1024)
    };
    let levels = |order| {
        let cut = Cut {
            components: 3,
            more: vec![narrow.clone(), low.clone(), own(2, &[0xFF; 33])],
            data_len: 2 * 4096 + 33,
            ..Cut::new(4096, 4096)
        };
        in_order(&cut, order)
    };
    let coding = Cut::new(1, 1).coding;
    let blocks = Cut {
        coding: Coding {
            block: 0,
            layers: 900,
            ..coding
        },
        data_len: 900,
        ..Cut::new(1024, 1024)
    };
    let tiles = Cut {
        tile: [2; 2],
        components: 4,
        coding: Coding {
            levels: 32,
            ..coding
        },
        more: vec![order_changes(&[(0, 0, 1, 33, 4, 0); 31])],
        data_len: 4 * 33,
        ..Cut::new(400, 400)
    };
    let mut cases = vec![
        ("31 progressions, RPCL", 2, 1024, two(31, 2).codestream()),
        ("31 progressions, PCRL", 2, 1024, two(31, 3).codestream()),
        ("31 progressions, CPRL", 2, 1024, two(31, 4).codestream()),
        ("no progressions, RPCL", 3, 4096, levels(2)),
        ("no progressions, PCRL", 3, 4096, levels(3)),
        ("code blocks in many layers", 1, 1024, blocks.codestream()),
    ];
    // Miri takes minutes for so many tiles.
    if !cfg!(miri) {
        let tiles = tiles.codestream();
        cases.push(("resolution levels in many tiles", 4, 400, tiles));
    }
    for (name, components, side, stream) in cases {
        let error = unsupported(&image(components, (side, side), 8, 8), &stream);
        let Jpeg2000Error::TooManySteps { steps, limit } = error else {
            panic!("{name}: {error:?}");
        };
        let samples = u64::from(components) * u64::from(side).pow(2);
        assert_eq!(limit, 16 * samples + 1024 * 1024, "{name}");
        assert!(steps > limit, "{name}");
    }
}

/// An image can be cut as finely as T.800 permits, and into tiles of a few samples, and its packets be in
/// any order.
// Covers: REQ-CODEC-0004
#[test]
fn an_image_cut_finely_is_decoded_in_every_order() {
    if cfg!(miri) {
        return;
    }
    let coding = |levels, precinct, layers| Coding {
        layers,
        levels,
        precinct,
        ..Cut::new(1, 1).coding
    };
    // The precincts of 2 by 2 samples of six resolution levels, down to one of 8 by 8.
    let precincts = [256, 128, 64, 32, 16, 8_u32].map(|side| side.div_ceil(2).pow(2));
    let precincts = usize::try_from(precincts.iter().sum::<u32>()).unwrap();
    for (name, cut) in [
        (
            "small precincts",
            Cut {
                coding: coding(5, Some(1), 2),
                components: 3,
                data_len: 3 * 2 * precincts,
                ..Cut::new(256, 256)
            },
        ),
        (
            "small tiles",
            Cut {
                coding: coding(3, None, 2),
                components: 3,
                tile: [8; 2],
                data_len: 3 * 4 * 2,
                ..Cut::new(512, 512)
            },
        ),
        (
            "the smallest tiles",
            Cut {
                tile: [1; 2],
                components: 3,
                data_len: 3,
                ..Cut::new(200, 200)
            },
        ),
        (
            "small blocks in layers",
            Cut {
                coding: Coding {
                    block: 0,
                    ..coding(5, None, 20)
                },
                data_len: 6 * 20,
                ..Cut::new(512, 512)
            },
        ),
    ] {
        let side = u16::try_from(cut.size[0]).unwrap();
        let set = image(cut.components, (side, side), 8, 8);
        for order in 0..5 {
            let (data, _, found) = decode(LOSSLESS, &set, &in_order(&cut, order)).unwrap();
            assert_eq!(found, [], "{name}, order {order}");
            assert!(
                data.iter().all(|sample| *sample == 128),
                "{name}, order {order}"
            );
        }
    }
}

/// The tile-parts of a tile are in their order, but those of others can be between them (T.800 §A.4.2).
// Covers: REQ-CODEC-0004
#[test]
fn tile_parts_of_several_tiles_can_be_interleaved() {
    if cfg!(miri) {
        return;
    }
    let encoder = Encoder {
        in_parts: true,
        tile: Some(16),
        levels: 3,
        ..color()
    };
    let stream = encoder.encode();
    let starts: Vec<usize> = (stream.windows(4).enumerate())
        .filter(|(_, four)| *four == [0xFF, 0x90, 0, 10])
        .map(|(at, _)| at)
        .collect();
    let ends = starts[1..].iter().copied().chain([stream.len() - 2]);
    let mut parts: Vec<&[u8]> = (starts.iter().zip(ends))
        .map(|(start, end)| &stream[*start..end])
        .collect();
    assert_eq!(parts.len(), 4 * 4);
    // The first tile-part of each tile, then the second, the tiles from the last to the first.
    parts.sort_by_key(|part| (part[10], std::cmp::Reverse(part[5])));
    let interleaved = [&stream[..starts[0]], &parts.concat(), &[0xFF, 0xD9]].concat();
    let (data, _, found) = decode(LOSSLESS, &image_of(&encoder), &interleaved).unwrap();
    assert!(data == frame_of(&encoder));
    assert_eq!(found, []);
}

/// A region of interest is refused wherever a header states it, whatever its shift. One that is shifted by
/// nothing is none.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn a_region_of_interest_is_unsupported() {
    let region = |component, shift| segment(0x5E, &[component, 0, shift]);
    let cut = Cut {
        components: 3,
        data_len: 3,
        ..Cut::new(8, 8)
    };
    let (set, stream) = (image(3, (8, 8), 8, 8), cut.codestream());
    let start = find(&stream, 0x90);
    let refused = |component, offset| Jpeg2000Error::Region {
        component,
        offset: u64::try_from(offset).unwrap(),
    };
    for component in 0..3 {
        for shift in [1, 9, 31, 255] {
            let region = region(component, shift);
            let in_main = with_segments(&stream, &region, |_, _| vec![]);
            let component = u16::from(component);
            assert_eq!(unsupported(&set, &in_main), refused(component, start));
            let in_tile = with_segments(&stream, &[], |_, _| region.clone());
            assert_eq!(unsupported(&set, &in_tile), refused(component, start + 12));
        }
    }
    let later = [
        cut.main_header(),
        tile_part(0, (0, 2), &[], &[0]),
        tile_part(0, (1, 2), &region(2, 5), &[0; 2]),
    ]
    .concat();
    assert_eq!(unsupported(&set, &later), refused(2, start + 15 + 12));

    if cfg!(miri) {
        return;
    }
    let encoder = color();
    let (set, stream) = (image_of(&encoder), encoder.encode());
    for (main, of_tile) in [(region(1, 0), vec![]), (vec![], region(0, 0))] {
        let stream = with_segments(&stream, &main, |_, _| of_tile.clone());
        let (data, _, found) = decode(LOSSLESS, &set, &stream).unwrap();
        assert!(data == frame_of(&encoder));
        assert_eq!(found, []);
    }
}

/// `openjp2` can take a time for each code block that a few bytes of data ask for. So an image of many
/// samples cannot be cut into the smallest ones, and a small one can.
// Covers: REQ-CODEC-0004
#[test]
fn an_image_of_too_many_code_blocks_is_refused() {
    let cut = |side, block| Cut {
        coding: Coding {
            block,
            levels: 5,
            ..Cut::new(1, 1).coding
        },
        data_len: 6,
        ..Cut::new(side, side)
    };
    let found = |cut: &Cut| {
        let side = u16::try_from(cut.size[0]).unwrap();
        decode(LOSSLESS, &image(1, (side, side), 8, 8), &cut.codestream())
    };
    // Blocks of 4 by 4 samples, and of 8 by 8.
    for (side, block, blocks) in [
        (4096_u32, 0, 1 << 20),
        (8192, 0, 1 << 22),
        (8192, 1, 1 << 20),
    ] {
        let image = image(
            1,
            (side.try_into().unwrap(), side.try_into().unwrap()),
            8,
            8,
        );
        let limit = u64::from(side).pow(2) / 256 + (1 << 18);
        let expected = Jpeg2000Error::TooManyBlocks { blocks, limit };
        assert_eq!(
            unsupported(&image, &cut(side, block).codestream()),
            expected
        );
    }
    if cfg!(miri) {
        return;
    }
    // In tiles, whose blocks count together.
    let tiled = Cut {
        tile: [64; 2],
        ..cut(8192, 0)
    };
    let image = image(1, (8192, 8192), 8, 8);
    let error = unsupported(&image, &tiled.codestream());
    assert!(
        matches!(error, Jpeg2000Error::TooManyBlocks { .. }),
        "{error:?}"
    );
    // Of 64 by 64, 32 by 32 and 16 by 16 on a large image, and the smallest on one of 4 million samples.
    for (side, block) in [(4096, 4), (4096, 3), (4096, 2), (2048, 0)] {
        let (data, _, contradictions) = found(&cut(side, block)).unwrap();
        assert!(data.iter().all(|sample| *sample == 128), "{side} {block}");
        assert_eq!(contradictions, []);
    }
}

/// What a tile says for all components comes before what the main header says for one (T.800 §A.6.1,
/// §A.6.4).
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn the_defaults_of_a_tile_come_before_those_of_a_component_in_the_main_header() {
    if cfg!(miri) {
        return;
    }
    let encoder = Encoder {
        reversible: false,
        ..gray()
    };
    let (set, stream) = (image_of(&encoder), encoder.encode());
    let (expected, _, _) = decode(LOSSLESS, &set, &stream).unwrap();
    let (cod, qcd) = (segment_of(&stream, 0x52), segment_of(&stream, 0x5C));
    // Of another transformation and with other code blocks, and with steps of another mantissa.
    let own_style = segment(0x53, &[0, 0, 2, 3, 3, 0, 1]);
    let mut steps = qcd[4..].to_vec();
    for step in steps.iter_mut().skip(1).step_by(2) {
        *step ^= 4;
    }
    let own_steps = segment(0x5D, &[&[0], &steps[..]].concat());
    for (name, in_main, of_tile) in [("COD", &own_style, &cod), ("QCD", &own_steps, &qcd)] {
        let stream_with = |of_tile: &[u8]| with_segments(&stream, in_main, |_, _| of_tile.to_vec());
        let (data, _, _) = decode(LOSSLESS, &set, &stream_with(of_tile)).unwrap();
        assert!(data == expected, "{name}");
        // Without it, what the main header says for the component counts.
        let other = decode(LOSSLESS, &set, &stream_with(&[]));
        assert!(other.is_err() || other.unwrap().0 != expected, "{name}");
    }
}
