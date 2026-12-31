//! The decoder of JPEG 2000 against that of `openjp2` (REQ-CODEC-0004, REQ-CODEC-0008): the same samples
//! where the transformation is reversible, and at most 1 apart where it is not, as T.800 leaves the
//! precision of its numbers open. Samples of 15 and 16 bits can be up to 4 apart, as `openjp2` is less
//! exact: `deep_images_are_nearer_to_the_original_than_those_of_the_peer`. Of the coded data that a decoder
//! can leave out, as a layer, both make the same.
//!
//! `openjp2` has the origin of the decoder that the corpus is compared with. That of `jpeg2000` has the
//! examples that are not from there.

use dcmkit_test_support::proptest_config;
use openjp2::{DecodeLimits, Decoder, J2KFormat, Stream};
use proptest::prelude::*;

use super::jpeg2000::{decode, encoded, find, image_of};
use super::jpeg2000_coded::Coded;
use super::jpeg2000_encoder::{Encoder, planes};
use dcmkit::dictionary::uids;

/// The samples that `openjp2` decodes, color by pixel.
pub(super) fn peer(stream: &[u8]) -> Vec<i32> {
    let mut decoder = Decoder::new(J2KFormat::J2K).unwrap();
    decoder.set_strict(true).unwrap();
    decoder.set_limits(DecodeLimits::new()).unwrap();
    let mut stream = Stream::from_bytes(stream.to_vec());
    decoder.read_header(&mut stream).unwrap();
    let image = decoder.decode(&mut stream).unwrap();
    let samples = image.comps[0].data.len();
    (0..samples)
        .flat_map(|at| image.comps.iter().map(move |component| component.data[at]))
        .collect()
}

/// Those of the library, for an image of up to 16 bits.
pub(super) fn ours(encoder: &Encoder, stream: &[u8]) -> Vec<i32> {
    let mut set = image_of(encoder);
    // Cells of 16 bits for all.
    for (tag, value) in [
        (dcmkit::dictionary::tags::BITS_ALLOCATED, 16),
        (dcmkit::dictionary::tags::BITS_STORED, 16),
        (dcmkit::dictionary::tags::HIGH_BIT, 15),
    ] {
        set.set_u16s(tag, &[value]).unwrap();
    }
    let (data, _, _) = decode(uids::JPEG2000, &set, stream).unwrap();
    let cells = data.as_chunks::<2>().0.iter().copied();
    if encoder.signed {
        cells.map(|cell| i16::from_le_bytes(cell).into()).collect()
    } else {
        cells.map(|cell| u16::from_le_bytes(cell).into()).collect()
    }
}

/// The greatest difference of two samples.
pub(super) fn apart(ours: &[i32], peer: &[i32]) -> u32 {
    assert_eq!(ours.len(), peer.len());
    let differences = ours
        .iter()
        .zip(peer)
        .map(|(one, other)| one.abs_diff(*other));
    differences.max().unwrap()
}

/// How far apart the samples may be, where the transformation is irreversible.
pub(super) const fn permitted(encoder: &Encoder) -> u32 {
    match (encoder.reversible, encoder.precision) {
        (true, _) => 0,
        (false, ..=14) => 1,
        (false, _) => 4,
    }
}

/// The sum of the squares of the differences between the samples and those of the image.
fn error(encoder: &Encoder, samples: &[i32]) -> u64 {
    let components = encoder.planes.len();
    let pixels = samples.chunks_exact(components).enumerate();
    let differences = pixels.flat_map(|(at, pixel)| {
        (pixel.iter().zip(&encoder.planes)).map(move |(one, plane)| one.abs_diff(plane[at]))
    });
    differences.map(|apart| u64::from(apart).pow(2)).sum()
}

// Covers: REQ-CODEC-0008
#[test]
fn deep_images_are_nearer_to_the_original_than_those_of_the_peer() {
    if cfg!(miri) {
        return;
    }
    // With how far a sample may be from the original at most.
    for (precision, components, transformed, most) in [
        (15, 1, false, 1),
        (16, 1, false, 1),
        (15, 3, false, 1),
        (16, 3, false, 1),
        (15, 3, true, 2),
        (16, 3, true, 2),
    ] {
        let encoder = Encoder {
            reversible: false,
            transformed,
            levels: 4,
            ..Encoder::new(100, 90, precision, planes(components, 100, 90, precision))
        };
        let stream = encoder.encode();
        let (ours, peer) = (ours(&encoder, &stream), peer(&stream));
        let name = format!("{precision} bits, {components} components, transformed {transformed}");
        let pixels = 0..encoder.planes[0].len();
        let original: Vec<i32> = pixels
            .flat_map(|at| encoder.planes.iter().map(move |plane| plane[at]))
            .collect();
        let far = apart(&ours, &original);
        assert!(far <= most, "{name}: {far} from the original");
        let (ours, peer) = (error(&encoder, &ours), error(&encoder, &peer));
        assert!(ours < peer, "{name}: {ours} against {peer}");
    }
}

proptest! {
    #![proptest_config(proptest_config(256, 1))]

    // Covers: REQ-CODEC-0004, REQ-CODEC-0008
    #[test]
    fn images_are_what_the_peer_makes_of_them(
        (encoder, _) in encoded(),
        reversible in any::<bool>(),
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let encoder = Encoder { reversible, ..encoder };
        let Ok(stream) = encoder.try_encode() else {
            return Err(TestCaseError::reject("`openjp2` does not encode it"));
        };
        let most = apart(&ours(&encoder, &stream), &peer(&stream));
        prop_assert!(most <= permitted(&encoder), "{} apart", most);
    }

    /// An image of several layers whose header says that there are fewer: the coefficients then have bit
    /// planes that are not known.
    // Covers: REQ-CODEC-0004, REQ-CODEC-0008
    #[test]
    fn images_without_their_last_layers_are_what_the_peer_makes_of_them(
        (width, height, precision) in (16_u32..50, 16_u32..50, 2_u32..=16),
        (reversible, transformed) in any::<(bool, bool)>(),
        modes in 0_i32..64,
        (layers, left) in (2_i32..6).prop_flat_map(|layers| (Just(layers), 1..layers)),
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let encoder = Encoder {
            layers,
            modes,
            reversible,
            transformed,
            block: 16,
            ..Encoder::new(width, height, precision, planes(3, width, height, precision))
        };
        let mut stream = encoder.encode();
        let cod = find(&stream, 0x52);
        stream[cod + 7] = u8::try_from(left).unwrap();
        let most = apart(&ours(&encoder, &stream), &peer(&stream));
        prop_assert!(most <= permitted(&encoder), "{} apart", most);
    }

    /// Images whose tiles have resolution levels without a sample, or lines of one sample, on any place of
    /// the reference grid, and whose code blocks have data that no encoder made.
    // Covers: REQ-CODEC-0004, REQ-CODEC-0008
    #[test]
    fn small_tiles_on_any_place_are_what_the_peer_makes_of_them(coded in coded()) {
        // `openjp2` takes too long there.
        if cfg!(miri) {
            return Ok(());
        }
        compare(&coded);
    }
}

/// Any codestream of random coded data, of an image of up to 30 a side.
pub(super) fn coded() -> impl Strategy<Value = Coded> {
    let place = || (0_u32..20, 1_u32..=30);
    let tiles = prop::option::of(([1_u32..25, 1_u32..25], [0_u32..4, 0_u32..4]));
    (
        ([place(), place()], tiles),
        (any::<bool>(), any::<(bool, bool)>(), 0_u8..6),
        (0_u8..16, prop_oneof![Just(8_u8), Just(12)], 0_u8..5),
        any::<u64>(),
    )
        .prop_map(
            |(
                (sides, tiles),
                (color, (transformed, reversible), levels),
                (modes, precision, order),
                seed,
            )| {
                let start = sides.map(|(start, _)| start);
                let (tile, before) = tiles.unwrap_or(([64; 2], start));
                Coded {
                    start,
                    size: sides.map(|(_, len)| len),
                    // The first tile has a part of the image.
                    first_tile: [0, 1].map(|side| {
                        start[side] - before[side].min(start[side]).min(tile[side] - 1)
                    }),
                    tile,
                    components: if color { 3 } else { 1 },
                    transformed: color && transformed,
                    reversible,
                    levels,
                    modes,
                    precision,
                    order,
                    regions: [0; 3],
                    regions_in_tiles: false,
                    seed,
                }
            },
        )
}

/// The image as the encoder would have it.
pub(super) fn image_of_coded(coded: &Coded) -> Encoder {
    Encoder {
        reversible: coded.reversible,
        transformed: coded.transformed,
        ..Encoder::new(
            coded.size[0],
            coded.size[1],
            coded.precision.into(),
            vec![vec![]; coded.components.into()],
        )
    }
}

fn compare(coded: &Coded) {
    let encoder = image_of_coded(coded);
    let stream = coded.codestream();
    let (ours, peer) = (ours(&encoder, &stream), peer(&stream));
    assert_eq!(ours.len(), peer.len());
    let components = usize::from(coded.components);
    let width = coded.size[0] as usize;
    for tile in coded.tiles() {
        let [columns, rows] =
            [0, 1].map(|side| tile[side].map(|end| (end - coded.start[side]) as usize));
        let permitted = if coded.reversible && coded.halves(&tile) {
            // The color transformation adds two components up (T.800 Equation G-7).
            if coded.transformed {
                2 * HALVED
            } else {
                HALVED
            }
        } else {
            permitted(&encoder)
        };
        for row in rows[0]..rows[1] {
            let row =
                (row * width + columns[0]) * components..(row * width + columns[1]) * components;
            let most = apart(&ours[row.clone()], &peer[row]);
            assert!(most <= permitted, "{most} apart in {tile:?}: {coded:?}");
        }
    }
}

/// How far apart the samples of a component of a tile may be whose reversible transformation halves a sample,
/// the only one of its line and at an odd place. In data that no encoder made it can be odd, as in those cut
/// to fewer layers, and T.800 does not say how to round it: this library rounds down, and `openjp2` toward 0.
/// The steps after that carry it on, and add to it: this is the most that 240000 images came to. Random data
/// decoded in the wrong way is apart by far more.
const HALVED: u32 = 2;

/// The cases that the property above is for, whatever it comes to.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn empty_levels_and_lines_of_one_sample_are_what_the_peer_makes_of_them() {
    if cfg!(miri) {
        return;
    }
    let cases = [
        // One sample, at an odd or an even place: all levels but one, or two, have none.
        ([1, 1], [1, 1], [64; 2]),
        ([2, 1], [1, 1], [64; 2]),
        ([5, 6], [1, 9], [64; 2]),
        ([6, 5], [9, 1], [64; 2]),
        ([3, 7], [30, 1], [64; 2]),
        // Tiles of one sample, of one row and of one column.
        ([3, 2], [6, 5], [1; 2]),
        ([1, 0], [13, 4], [5, 1]),
        ([0, 1], [4, 13], [1, 5]),
    ];
    let (mut empty, mut halves) = (0, 0);
    for (start, size, tile) in cases {
        for (seed, levels) in (1..).zip(0..6) {
            for (components, reversible) in [(1, true), (3, true), (1, false), (3, false)] {
                let coded = Coded {
                    start,
                    size,
                    tile,
                    first_tile: if tile == [64; 2] { [0; 2] } else { start },
                    components,
                    transformed: false,
                    reversible,
                    levels,
                    modes: 0,
                    precision: 8,
                    order: 0,
                    regions: [0; 3],
                    regions_in_tiles: false,
                    seed,
                };
                empty += usize::from(coded.has_empty_levels());
                halves += usize::from(coded.tiles().iter().any(|tile| coded.halves(tile)));
                compare(&coded);
            }
        }
    }
    assert!(empty > 100 && halves > 100, "{empty} and {halves}");
}
