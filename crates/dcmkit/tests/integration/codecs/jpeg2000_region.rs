//! Regions of interest in JPEG 2000, whose coefficients are shifted above those of the background (T.800 §A.6.3,
//! Annex H; REQ-CODEC-0008). How the two are told apart within a code block is tested with the decoder of one.

use dcmkit::codecs::Jpeg2000Error;
use dcmkit::dictionary::uids;
use dcmkit_test_support::proptest_config;
use proptest::prelude::*;

use super::jpeg::image;
use super::jpeg2000::{
    LOSSLESS, color, decode, encoded, frame_of, image_of, malformed, unsupported,
};
use super::jpeg2000_coded::Coded;
use super::jpeg2000_encoder::{Encoder, with_segments};
use super::jpeg2000_peer::{apart, coded, image_of_coded, ours, peer, permitted};
use crate::common::jpeg2000::{Cut, segment, tile_part};

proptest! {
    #![proptest_config(proptest_config(512, 1))]

    /// A region of interest at any shift is the same coefficients without one, in the main header or that of a
    /// tile, which comes before it: also a shift by more bit planes than a coefficient has, or by fewer, and
    /// with coding passes left out in both the region and the background.
    // Covers: REQ-CODEC-0008
    #[test]
    fn a_region_at_any_shift_is_the_same_image(
        coded in coded(),
        regions in prop::array::uniform3(prop_oneof![Just(0_u8), 1..40_u8, any::<u8>()]),
        regions_in_tiles in any::<bool>(),
    ) {
        let encoder = image_of_coded(&coded);
        let shifted = Coded { regions, regions_in_tiles, ..coded.clone() };
        let expected = ours(&encoder, &coded.codestream());
        prop_assert!(ours(&encoder, &shifted.codestream()) == expected);
    }

    /// An image that is a region all over, encoded by `openjp2`, which decodes it as well.
    // Covers: REQ-CODEC-0008
    #[test]
    fn a_region_that_is_the_whole_image_is_what_was_encoded(
        (encoder, _) in encoded(),
        component in 0_usize..3,
        shift in 1_i32..=12,
        reversible in any::<bool>(),
    ) {
        if cfg!(miri) {
            return Ok(());
        }
        let component = i32::try_from(component % encoder.planes.len()).unwrap();
        let encoder = Encoder { region: Some((component, shift)), reversible, ..encoder };
        let Ok(stream) = encoder.try_encode() else {
            return Err(TestCaseError::reject("`openjp2` does not encode it"));
        };
        if reversible {
            let (data, _, found) = decode(LOSSLESS, &image_of(&encoder), &stream).unwrap();
            prop_assert!(data == frame_of(&encoder));
            prop_assert_eq!(found, []);
        }
        let samples = ours(&encoder, &stream);
        // With the bypass of the arithmetic coder, it does not (case 5 of ADR 0013). And it refuses some deep
        // images with coefficients that are not whole numbers, by the bit planes that these have once shifted.
        let is_deep = !reversible && encoder.precision + shift.unsigned_abs() >= 27;
        if encoder.modes & 1 == 0 && !is_deep {
            let most = apart(&samples, &peer(&stream));
            prop_assert!(most <= permitted(&encoder), "{} apart", most);
        }
    }
}

/// The cases that `openjp2` decodes wrongly (4 to 6 of ADR 0013) are the images they are without a region: a
/// background whose highest bit is right below the region, one with the bypass of the arithmetic coder, and
/// shifts of 31 and more.
// Covers: REQ-CODEC-0008
#[test]
fn what_the_peer_gets_wrong_is_right() {
    for (name, modes, shifts) in [
        // Up to 11 bit planes: some code blocks of the background have as many as the shift.
        ("right below the region", 0, 5..=11),
        ("bypass", 1, 11..=14),
        ("a shift beyond 30", 0, 31..=34),
        ("both, by the most there can be", 1, 253..=255),
    ] {
        // Of each, one of the smallest there.
        let (most, seeds) = if cfg!(miri) { (1, 1) } else { (usize::MAX, 20) };
        for shift in shifts.take(most) {
            for seed in 1..=seeds {
                let coded = Coded {
                    start: [0; 2],
                    size: [if cfg!(miri) { 8 } else { 16 }; 2],
                    tile: [16; 2],
                    first_tile: [0; 2],
                    components: 1,
                    transformed: false,
                    reversible: true,
                    levels: 2,
                    modes,
                    precision: 8,
                    order: 0,
                    regions: [0; 3],
                    regions_in_tiles: false,
                    seed: seed * 0x9E37_79B9,
                };
                let encoder = image_of_coded(&coded);
                let expected = ours(&encoder, &coded.codestream());
                let regions = [shift, 0, 0];
                let shifted = Coded { regions, ..coded };
                let found = ours(&encoder, &shifted.codestream());
                assert!(found == expected, "{name}, by {shift}, seed {seed}");
            }
        }
    }
}

/// A component has one region at most in a header, and only the first tile-part of a tile says of any.
/// One that is shifted by nothing is none, and T.801 has other styles.
// Covers: REQ-CODEC-0004, REQ-CODEC-0008
#[test]
fn a_region_that_cannot_be_is_an_error_with_its_place() {
    let region = |component, shift| segment(0x5E, &[component, 0, shift]);
    let cut = Cut {
        components: 3,
        data_len: 3,
        ..Cut::new(8, 8)
    };
    let (set, stream) = (image(3, (8, 8), 8, 8), cut.codestream());
    let at = |offset: usize| u64::try_from(cut.main_header().len() + offset).unwrap();
    let again = |offset| Jpeg2000Error::UnexpectedMarker {
        marker: 0x5E,
        offset: at(offset),
    };
    let twice = [region(2, 5), region(0, 0), region(2, 5)].concat();
    let in_main = with_segments(&stream, &twice, |_, _| vec![]);
    assert_eq!(malformed(&set, &in_main), again(14));
    let in_tile = with_segments(&stream, &[], |_, _| twice.clone());
    assert_eq!(malformed(&set, &in_tile), again(12 + 14));
    let later = [
        cut.main_header(),
        tile_part(0, (0, 2), &[], &[0]),
        tile_part(0, (1, 2), &region(2, 5), &[0; 2]),
    ]
    .concat();
    assert_eq!(malformed(&set, &later), again(15 + 12));
    for (content, expected) in [
        (
            &[1, 0][..],
            Jpeg2000Error::SegmentLength {
                marker: 0x5E,
                offset: at(0),
            },
        ),
        (
            &[1, 0, 3, 0],
            Jpeg2000Error::SegmentLength {
                marker: 0x5E,
                offset: at(0),
            },
        ),
    ] {
        let stream = with_segments(&stream, &segment(0x5E, content), |_, _| vec![]);
        assert_eq!(malformed(&set, &stream), expected);
    }
    let other = with_segments(&stream, &segment(0x5E, &[1, 1, 3]), |_, _| vec![]);
    let extension = Jpeg2000Error::Extension { offset: at(0) };
    assert_eq!(unsupported(&set, &other), extension);

    if cfg!(miri) {
        return;
    }
    // The tile has none, whatever the main header says.
    let encoder = color();
    let (set, stream) = (image_of(&encoder), encoder.encode());
    let none = [region(0, 0), region(1, 0), region(2, 0)].concat();
    let others = [region(0, 1), region(1, 9), region(2, 255)].concat();
    for (main, of_tile) in [(&none, &vec![]), (&vec![], &none), (&others, &none)] {
        let stream = with_segments(&stream, main, |_, _| of_tile.clone());
        let (data, _, found) = decode(uids::JPEG2000, &set, &stream).unwrap();
        assert!(data == frame_of(&encoder));
        assert_eq!(found, []);
    }
}
