//! Native images for the tests of the lossless encoders, JPEG Lossless, JPEG-LS and JPEG 2000. PS3.5 Table
//! 8.2.1-2 and Table 8.2.3-1 permit the same ones for the first two. Table 8.2.4-1 permits more for the third:
//! 1 bit stored, and other cells.

use std::error::Error;
use std::fmt::Write as _;

use dcmkit::codecs::{
    CodecError, CodecRegistry, Compression, Decoder, EncodedFrame, FrameSamples, PixelDescription,
    PlanarConfiguration, SampleType,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset, Value};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::jpeg::decode_as;

/// What a data set of the tests says about an image.
#[derive(Debug, Clone)]
pub(super) struct Image {
    pub(super) term: &'static str,
    /// 0 or 1 for color, the Planar Configuration.
    pub(super) planar: u16,
    pub(super) size: (u16, u16),
    pub(super) allocated: u16,
    pub(super) stored: u16,
    pub(super) high_bit: u16,
    pub(super) signed: bool,
}

impl Image {
    pub(super) fn components(&self) -> usize {
        match self.term {
            "MONOCHROME1" | "MONOCHROME2" | "PALETTE COLOR" => 1,
            _ => 3,
        }
    }

    pub(super) fn set(&self) -> Dataset<'static> {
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

    /// A frame whose cells are all 0.
    pub(super) fn zeros(&self) -> Vec<u8> {
        let of = PixelDescription::of(&self.set()).unwrap();
        vec![0; usize::try_from(of.frame_len().unwrap()).unwrap()]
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
                "YBR_RCT" => "YBR_RCT",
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
    pub(super) fn frame(&self, samples: &[u16], filler: u16) -> Vec<u8> {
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
        let field = u64::from(u16::MAX >> (16 - self.stored)) << shift;
        let filler = u64::from(filler) * 0x0001_0001_0001_0001;
        let cells = (ordered.iter())
            .map(|sample| (u64::from(*sample) << shift & field) | (filler & !field));
        if self.allocated == 1 {
            // The first sample is in the lowest bit (PS3.5 §8.1.1).
            let bits: Vec<u8> = cells.map(|cell| cell.to_le_bytes()[0]).collect();
            let bytes = bits.chunks(8);
            return bytes
                .map(|bits| bits.iter().rev().fold(0, |byte, bit| byte << 1 | bit))
                .collect();
        }
        let len = usize::from(self.allocated / 8);
        cells
            .flat_map(|cell| cell.to_le_bytes().into_iter().take(len))
            .collect()
    }
}

/// The numbers of the samples of a frame, color by pixel.
pub(super) fn numbers(frame: &[u8], image: &Image) -> Vec<i32> {
    let description = PixelDescription::of(&image.set()).unwrap();
    let samples = FrameSamples::of(frame, &description).unwrap();
    samples.to_vec(PlanarConfiguration::ColorByPixel).unwrap()
}

pub(super) fn try_encode(
    syntax: &str,
    set: &Dataset<'static>,
    frame: &[u8],
) -> Result<EncodedFrame, CodecError> {
    CodecRegistry::new().encode(syntax, frame, &PixelDescription::of(set).unwrap())
}

/// The frame encoded as `syntax` and decoded: the numbers of its samples, color by pixel, and the
/// codestream. Checks the description that the encoder gives, and that the decoder finds nothing
/// wrong with it, and returns the interpretation that the frame had.
pub(super) fn round_trip(
    syntax: &str,
    decoder: impl Decoder + 'static,
    image: &Image,
    frame: &[u8],
) -> (Vec<i32>, Vec<u8>) {
    let encoded = try_encode(syntax, &image.set(), frame).unwrap();
    assert_eq!(*encoded.compression(), Compression::Lossless);
    let of = encoded.description();
    let expected = Image {
        planar: 0,
        allocated: match (image.allocated, image.stored) {
            (1, _) => 1,
            (_, ..=8) => 8,
            _ => 16,
        },
        high_bit: image.stored - 1,
        ..image.clone()
    };
    // JPEG 2000 transforms the colors (PS3.5 §8.2.4).
    let transformed = Image {
        term: match image.term {
            "RGB" if syntax == uids::JPEG2000_LOSSLESS => "YBR_RCT",
            term => term,
        },
        ..expected.clone()
    };
    assert_eq!(Image::of(of).term, transformed.term);
    let described = transformed.set();
    assert_eq!(*of, PixelDescription::of(&described).unwrap());

    let stream = encoded.fragments().concat();
    let (data, returned, found) = decode_as(syntax, decoder, &described, &stream).unwrap();
    assert_eq!(found, []);
    let expected_set = expected.set();
    assert_eq!(returned, PixelDescription::of(&expected_set).unwrap());
    (numbers(&data, &expected), stream)
}

pub(super) const TERMS: [(&str, bool); 5] = [
    ("MONOCHROME1", true),
    ("MONOCHROME2", true),
    ("PALETTE COLOR", false),
    ("RGB", false),
    ("YBR_FULL", false),
];

/// Samples of up to 16 bits, with the extremes and the runs that make large and small differences
/// likelier than noise would.
pub(super) fn content(len: usize) -> impl Strategy<Value = Vec<u16>> {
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

pub(super) fn images() -> impl Strategy<Value = (Image, Vec<u16>, u16)> {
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

pub(super) fn mono(size: (u16, u16), stored: u16, signed: bool) -> Image {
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

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02X}").unwrap();
        text
    })
}

/// The error `E` of the codec that says why it does not take an image of zeros of `set`.
pub(super) fn refusal<E: Error + Clone + 'static>(syntax: &str, set: &Dataset<'static>) -> E {
    let of = PixelDescription::of(set).unwrap();
    let frame = vec![0; usize::try_from(of.frame_len().unwrap()).unwrap()];
    match try_encode(syntax, set, &frame) {
        Err(CodecError::Unsupported(detail)) => detail
            .downcast_ref::<E>()
            .cloned()
            .expect("the codec's own"),
        other => panic!("{other:?}"),
    }
}

/// Images whose interpretation the tables do not permit, or not with samples of their type.
pub(super) fn not_permitted() -> Vec<Image> {
    let signed = ["RGB", "YBR_FULL", "PALETTE COLOR"].map(|term| (term, true));
    let unknown = ["YBR_FULL_422", "HSV", "MADE UP"].map(|term| (term, false));
    signed
        .into_iter()
        .chain(unknown)
        .map(|(term, signed)| Image {
            term,
            signed,
            ..mono((2, 2), 8, false)
        })
        .collect()
}

/// Checks that images of the interpretations that only a compressed frame has are refused: they are
/// not even native.
pub(super) fn not_native_is_refused(syntax: &str) {
    for term in ["YBR_PARTIAL_420", "YBR_ICT", "YBR_RCT"] {
        let set = Image {
            term,
            ..mono((2, 2), 8, false)
        }
        .set();
        assert!(try_encode(syntax, &set, &[0; 12]).is_err(), "{term}");
    }
}

/// Images with Bits Stored and Bits Allocated beyond those of both codecs, 1 bit stored among them.
pub(super) fn of_other_precisions() -> Vec<Image> {
    [
        (8, 1),
        (16, 1),
        (32, 12),
        (32, 16),
        (32, 20),
        (32, 32),
        (64, 64),
    ]
    .map(|(allocated, stored)| Image {
        allocated,
        stored,
        high_bit: stored - 1,
        ..mono((2, 2), 8, false)
    })
    .to_vec()
}

/// An image of 2 by 2 floating-point samples.
pub(super) fn floating_point() -> Dataset<'static> {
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
    assert_eq!(of.sample_type(), SampleType::Float);
    floats
}

/// Images that are permitted, of the least and the most bits.
pub(super) fn at_the_limits() -> Vec<Image> {
    [
        ("MONOCHROME1", 2, true),
        ("MONOCHROME2", 16, true),
        ("PALETTE COLOR", 16, false),
        ("RGB", 2, false),
        ("YBR_FULL", 16, false),
    ]
    .map(|(term, stored, signed)| Image {
        term,
        ..mono((2, 2), stored, signed)
    })
    .to_vec()
}
