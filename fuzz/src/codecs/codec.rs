//! What the target `codec` checks: a codestream decoded as the frame of an image, by the codec of any
//! transfer syntax the library has one for (REQ-CODEC-0004).
//!
//! # The input
//!
//! | Bytes | Meaning |
//! |---|---|
//! | 0 | the transfer syntax, by [`code_of`] |
//! | 1 | the most bytes the frame may have, by [`limit`] |
//! | 2 to 9 | the attributes, by [`Image`] |
//! | the rest | the codestream, as one fragment |

use std::sync::OnceLock;

use dcmkit::codecs::{
    CodecError, CodecRegistry, Contradiction, DecodeLimits, DeflatedImageFrame, ImageFrame,
    ImageFrameError, ImageFrames, JpegDecoder, JpegLsDecoder, PlanarConfiguration, RleLossless,
    SampleValues,
};
use dcmkit::dictionary::uids;
use dcmkit::object::{DataElement, EncapsulatedPixelData};

use super::{Header, Image, JPEG, JPEG_LS, code_of, decodable, limit, named, registry, show};

/// The bytes before the codestream.
pub const HEADER_LEN: usize = 2 + Image::LEN;

/// The longest frame whose samples are read one by one, to keep a run short.
const MAX_LEN_READ: usize = 64 * 1024;

/// An input, taken apart.
#[derive(Debug, Clone, Copy)]
pub struct Input<'i> {
    pub transfer_syntax_uid: &'static str,
    pub max_frame_len: u8,
    pub image: Image,
    pub codestream: &'i [u8],
}

impl<'i> Input<'i> {
    pub fn parse(input: &'i [u8]) -> Self {
        let (header, codestream) = Header::split(input, HEADER_LEN);
        Self {
            transfer_syntax_uid: named(decodable(), header.byte(0)),
            max_frame_len: header.byte(1),
            image: Image::read(&header, 2),
            codestream,
        }
    }

    /// The bytes of the input.
    pub fn to_bytes(self) -> Vec<u8> {
        let mut bytes = vec![code_of(self.transfer_syntax_uid), self.max_frame_len];
        bytes.extend(self.image.to_bytes());
        bytes.extend(self.codestream);
        bytes
    }
}

/// What became of the codestream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It decodes.
    Decoded,
    /// It decodes only with what is missing filled.
    Filled,
    /// There is a typed error.
    Refused,
}

/// Those of [`registry`], told to fill what is missing where they can do that.
fn lenient() -> &'static CodecRegistry {
    static LENIENT: OnceLock<CodecRegistry> = OnceLock::new();
    LENIENT.get_or_init(|| {
        let rle = RleLossless::new().with_missing_filled(true);
        let jpeg = JpegDecoder::new().with_missing_filled(true);
        let codecs = registry().clone().with_decoder(uids::RLE_LOSSLESS, rle);
        let deflated = DeflatedImageFrame::new().with_missing_filled(true);
        let codecs = codecs.with_decoder(uids::DEFLATED_IMAGE_FRAME_COMPRESSION, deflated);
        let codecs = JPEG
            .into_iter()
            .fold(codecs, |codecs, uid| codecs.with_decoder(uid, jpeg));
        let jpeg_ls = JpegLsDecoder::new().with_missing_filled(true);
        JPEG_LS
            .into_iter()
            .fold(codecs, |codecs, uid| codecs.with_decoder(uid, jpeg_ls))
    })
}

/// Decodes the frame of `input` and checks what the library promises of it
/// ([`Decoder`](dcmkit::codecs::Decoder), [`DecodeLimits`], [`ImageFrame`]): that nothing panics; that
/// a frame is within the limit, and is refused with a limit of one byte less; that it is as long as
/// its description says, and its samples can be read; and that a decoder told to fill what is missing
/// gives the same frame, or says what is missing.
///
/// # Panics
/// When a promise is broken: that is the finding.
pub fn check(input: &[u8]) -> Outcome {
    let input = Input::parse(input);
    let mut set = input.image.attributes();
    let pixels = EncapsulatedPixelData::new(vec![], [input.codestream]);
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    let max_frame_len = limit(input.max_frame_len);
    let decode = |codecs: &CodecRegistry, max_frame_len: usize| {
        let frames = ImageFrames::of(&set, input.transfer_syntax_uid, codecs)?;
        assert_eq!(frames.len(), 1);
        frames
            .with_limits(DecodeLimits::new().with_max_frame_len(max_frame_len))
            .get(0)
    };

    let strict = decode(registry(), max_frame_len);
    let filled = decode(lenient(), max_frame_len);
    for result in [&strict, &filled] {
        match result {
            Ok(frame) => check_frame(frame, max_frame_len),
            Err(error) => show(error),
        }
    }
    match (strict, filled) {
        (Ok(frame), filled) => {
            assert_eq!(filled.ok().as_ref(), Some(&frame), "nothing is missing");
            // One byte less is refused, whatever else there is to say.
            let len = frame.data().len();
            match decode(registry(), len - 1) {
                Err(ImageFrameError::Codec {
                    index: 0,
                    source: CodecError::FrameTooLarge { needed, limit },
                }) => assert!(needed > limit, "{needed} bytes are within {limit}"),
                other => panic!("a frame of {len} bytes passes a limit of one less: {other:?}"),
            }
            Outcome::Decoded
        }
        (Err(_), Ok(frame)) => {
            let len = u64::try_from(frame.data().len()).expect("64 bits");
            let missing = |found: &Contradiction| matches!(found, Contradiction::Missing { len: missing } if (1..=len).contains(missing));
            // Of a deflated frame the stream can be cut after the last byte of the frame: that is said in
            // words, as nothing is missing.
            let cut_after = |found: &Contradiction| {
                input.transfer_syntax_uid == uids::DEFLATED_IMAGE_FRAME_COMPRESSION
                    && matches!(found, Contradiction::Other(_))
            };
            let says_it = |found: &Contradiction| missing(found) || cut_after(found);
            assert!(
                frame.contradictions().iter().any(says_it),
                "it does not say what it filled: {:?}",
                frame.contradictions()
            );
            Outcome::Filled
        }
        (Err(_), Err(_)) => Outcome::Refused,
    }
}

fn check_frame(frame: &ImageFrame<'_>, max_frame_len: usize) {
    let len = frame.data().len();
    assert!(len <= max_frame_len, "{len} bytes, over {max_frame_len}");
    let description = frame.description();
    assert_eq!(
        description.frame_len().ok(),
        u64::try_from(len).ok(),
        "the frame is not as long as {description:?} says"
    );
    frame.contradictions().iter().for_each(show);
    match frame.samples() {
        Ok(samples) => {
            let pixels = usize::from(description.rows()) * usize::from(description.columns());
            let count = pixels * usize::from(description.samples_per_pixel());
            assert_eq!(samples.sample_count(), count);
            if len <= MAX_LEN_READ {
                for order in [
                    PlanarConfiguration::ColorByPixel,
                    PlanarConfiguration::ColorByPlane,
                ] {
                    assert_eq!(number_of(&samples.values(order)), Some(count));
                }
            }
        }
        Err(error) => show(&error),
    }
}

/// How many values there are, `None` for a type this does not know.
fn number_of(values: &SampleValues<'_>) -> Option<usize> {
    Some(match values {
        SampleValues::U8(values) => values.len(),
        SampleValues::I8(values) => values.len(),
        SampleValues::U16(values) => values.len(),
        SampleValues::I16(values) => values.len(),
        SampleValues::U32(values) => values.len(),
        SampleValues::I32(values) => values.len(),
        SampleValues::U64(values) => values.len(),
        SampleValues::I64(values) => values.len(),
        SampleValues::F32(values) => values.len(),
        SampleValues::F64(values) => values.len(),
        _ => return None,
    })
}
