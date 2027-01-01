//! The loss that the decoder of JPEG 2000 reports (REQ-CODEC-0004; ITU-T T.800 §A.6.1, §A.6.2, Annex F;
//! PS3.3 §C.7.6.1.1.5.1): the irreversible wavelet transformation of what a tile and a component use.

use dcmkit::codecs::{CodecRegistry, ImageFrames, Jpeg2000Decoder};
use dcmkit::dictionary::uids;
use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};

use super::jpeg2000::{color, find, gray, image_of};
use super::jpeg2000_encoder::{Encoder, planes, with_segments};

/// The method of the loss that the decoder reports of the one frame of `stream`, if it does.
pub(super) fn loss_of(uid: &str, set: &Dataset<'static>, stream: &[u8]) -> Option<String> {
    let mut set = set.clone();
    let pixels = EncapsulatedPixelData::new(vec![], vec![stream.to_vec()]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let codecs = CodecRegistry::new().with_decoder(uid, Jpeg2000Decoder::new());
    let frames = ImageFrames::of(&set, uid, &codecs).unwrap();
    frames.get(0).unwrap().loss().map(str::to_owned)
}

/// What is reported in the transfer syntax of a lossy codestream, and in that of a lossless one.
fn methods(set: &Dataset<'static>, stream: &[u8]) -> [Option<String>; 2] {
    [uids::JPEG2000, uids::JPEG2000_LOSSLESS].map(|uid| loss_of(uid, set, stream))
}

const METHOD: &str = "ISO_15444_1";

/// The segments COC and QCC that make `component` of `stream` as `donor` has all of its components: the
/// wavelet transformation, and the quantization that goes with it (T.800 §A.6.2, §A.6.5).
pub(super) fn own_style(donor: &[u8], component: u8) -> Vec<u8> {
    let (cod, qcd) = (find(donor, 0x52), find(donor, 0x5C));
    let mut segments = vec![0xFF, 0x53, 0, 9, component, donor[cod + 4] & 1];
    segments.extend(&donor[cod + 9..cod + 14]);
    let length = usize::from(u16::from_be_bytes([donor[qcd + 2], donor[qcd + 3]]));
    let quantization = &donor[qcd + 4..qcd + 2 + length];
    segments.extend([0xFF, 0x5D]);
    segments.extend(u16::try_from(length + 1).unwrap().to_be_bytes());
    segments.push(component);
    segments.extend(quantization);
    segments
}

/// An image of 8 by 4 samples in two tiles, of `components`, one way or the other.
fn tiled(components: usize, reversible: bool) -> Encoder {
    Encoder {
        levels: 1,
        tile: Some(4),
        reversible,
        ..Encoder::new(8, 4, 8, planes(components, 8, 4, 8))
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn an_irreversible_codestream_is_reported_and_a_reversible_one_is_not() {
    if cfg!(miri) {
        return;
    }
    let method = Some(METHOD.to_owned());
    for (encoder, transformed) in [(gray(), false), (color(), false), (color(), true)] {
        let encoder = Encoder {
            transformed,
            ..encoder
        };
        let set = image_of(&encoder);
        let reversible = encoder.encode();
        assert_eq!(methods(&set, &reversible), [None, None]);
        let irreversible = Encoder {
            reversible: false,
            ..encoder
        };
        let set = image_of(&irreversible);
        let stream = irreversible.encode();
        assert_eq!(methods(&set, &stream), [method.clone(), method.clone()]);
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn one_irreversible_component_among_reversible_ones_is_reported() {
    if cfg!(miri) {
        return;
    }
    let reversible = tiled(3, true);
    let set = image_of(&reversible);
    let (stream, donor) = (
        reversible.encode(),
        Encoder {
            reversible: false,
            ..reversible
        }
        .encode(),
    );
    assert_eq!(methods(&set, &stream), [None, None]);
    let method = Some(METHOD.to_owned());
    // In the main header, for a component.
    let own = own_style(&donor, 1);
    let of_main = with_segments(&stream, &own, |_, _| vec![]);
    assert_eq!(methods(&set, &of_main), [method.clone(), method.clone()]);
    // In the header of the second tile only.
    let own = own_style(&donor, 2);
    let of_tile = with_segments(&stream, &[], |tile, part| {
        if tile == 1 && part == 0 {
            own.clone()
        } else {
            vec![]
        }
    });
    assert_eq!(methods(&set, &of_tile), [method.clone(), method]);
}

/// The bytes of the segment of `marker` in the main header of `stream`.
fn segment_of(stream: &[u8], marker: u8) -> std::ops::Range<usize> {
    let at = find(stream, marker);
    let length = usize::from(u16::from_be_bytes([stream[at + 2], stream[at + 3]]));
    at..at + 2 + length
}

// Covers: REQ-CODEC-0004
#[test]
fn what_a_tile_overrides_is_not_what_is_used() {
    if cfg!(miri) {
        return;
    }
    // The packets are those of a reversible codestream, but its main header has the irreversible
    // transformation, and the quantization that goes with it.
    let reversible = tiled(1, true);
    let set = image_of(&reversible);
    let stream = reversible.encode();
    let donor = Encoder {
        reversible: false,
        ..reversible
    }
    .encode();
    let mut main = stream.clone();
    main.splice(
        segment_of(&stream, 0x5C),
        donor[segment_of(&donor, 0x5C)].to_vec(),
    );
    main.splice(
        segment_of(&stream, 0x52),
        donor[segment_of(&donor, 0x52)].to_vec(),
    );
    let own = own_style(&stream, 0);
    let one = |tile: u16| {
        let own = own.clone();
        move |number: u16, part: u8| {
            if number == tile && part == 0 {
                own.clone()
            } else {
                vec![]
            }
        }
    };
    // Each tile is decoded with the main header's if it has none of its own.
    let method = Some(METHOD.to_owned());
    let tile = with_segments(&main, &[], one(0));
    assert_eq!(methods(&set, &tile), [method.clone(), method]);
    let all = with_segments(
        &main,
        &[],
        |_, part| if part == 0 { own.clone() } else { vec![] },
    );
    assert_eq!(methods(&set, &all), [None, None]);
}
