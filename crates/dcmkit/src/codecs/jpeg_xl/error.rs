//! What is wrong with a JPEG XL codestream.

use crate::codecs::CodecError;

/// What [`JpegXlDecoder`](crate::codecs::JpegXlDecoder) puts into a [`CodecError`]. An `offset` is that of
/// a byte of the compressed frame, counted from 0.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JpegXlError {
    /// The compressed frame starts neither as a codestream does, nor as a container of one: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream does not start with FF0A or the signature of a JPEG XL container")]
    NoStart,

    /// A box of the container has a length that it cannot have: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the box of the JPEG XL container at byte {offset} has a wrong length")]
    BoxLength {
        /// Where the box starts.
        offset: u64,
    },

    /// A box with a part of the codestream is not where it belongs, or there is one too many: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error(
        "the box at byte {offset} has a part of the codestream that does not follow the one before"
    )]
    BoxOrder {
        /// Where the box starts.
        offset: u64,
    },

    /// The container has no codestream, or not its last part: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the JPEG XL container has no complete codestream")]
    NoCodestream,

    /// The codestream ends before the image does: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream of {codestream_len} bytes ends before the image does")]
    Truncated {
        /// The bytes of the codestream, without those of a container.
        codestream_len: u64,
    },

    /// The codestream is not as it has to be: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("{detail}")]
    Damaged {
        /// What the crate `jxl` says of it.
        detail: String,
    },

    /// The crate `jxl`, which decodes, panicked, and the panic was caught: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed), as no valid codestream is known
    /// that does this. Please report it, if you can with the codestream.
    #[error("a panic in the JPEG XL decoder was caught")]
    Panicked,

    /// A frame of the codestream has more pixels than are decoded: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported). The limit is
    /// [`JpegXlDecoder::MAX_PIXELS`](crate::codecs::JpegXlDecoder::MAX_PIXELS); for a frame that is a part
    /// of an image of fewer pixels, it is 2^20 more than the image has.
    #[error(
        "the codestream has a frame of {pixels} pixels, over the {limit} that are decoded of JPEG XL here"
    )]
    TooManyPixels {
        /// The pixels of the frame.
        pixels: u64,
        /// How many it may have.
        limit: u64,
    },

    /// The image is put together from more frames than are decoded: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the image is put together from more than {limit} frames")]
    TooManyFrames {
        /// How many frames there may be, the image itself included.
        limit: u32,
    },

    /// The codestream is too complex for the limits that JPEG XL has for its Level 5: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the codestream is over a limit of JPEG XL Level 5: {detail}")]
    TooComplex {
        /// What the crate `jxl` says of it.
        detail: String,
    },

    /// There was no room in memory for what the crate `jxl` needed, where it asks for it in a way that can
    /// fail: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported), as it says nothing of
    /// the codestream.
    #[error("there is not enough memory to decode the codestream")]
    OutOfMemory,

    /// The codestream has several images, as an animation does, where it has to have one (PS3.5 Annex
    /// A.4.12): in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the codestream has more than one image")]
    SeveralImages,

    /// The codestream has another number of components than the data set declares, as one with an alpha
    /// channel does: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the codestream has {codestream} components, and Samples per Pixel (0028,0002) is {declared}"
    )]
    ComponentCount {
        /// Samples per Pixel (0028,0002).
        declared: u16,
        /// The number of components by the codestream, the extra channels included.
        codestream: u16,
    },

    /// The codestream has components that are no color, as an alpha channel, and the data set declares
    /// as many samples: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the codestream has {number} channels that are not of its color")]
    ExtraChannels {
        /// How many there are.
        number: u16,
    },

    /// The samples have more than 16 bits: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the samples have {precision} bits, over 16")]
    Precision {
        /// The bits of a sample.
        precision: u32,
    },

    /// The samples of the codestream, or those that the data set declares, are floating-point numbers: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("floating-point samples are not decoded of JPEG XL, as DICOM has integers there")]
    FloatingPoint,

    /// The data set declares signed samples, and the codestream is in the color space XYB with an ICC
    /// profile, where negative ones would be lost: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("signed samples are not decoded from a codestream in XYB with an ICC profile")]
    SignedWithProfile,

    /// The samples are whole numbers that the precision of the codestream cannot hold, neither as signed
    /// nor as unsigned ones, or negative in a color image. So it is not known what they mean: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the samples go from {least} to {most}, which {precision} bits cannot hold")]
    SampleRange {
        /// The least sample.
        least: i64,
        /// The greatest sample.
        most: i64,
        /// The bits of a sample by the codestream.
        precision: u32,
    },
}

/// An error of the codec as the one its variant says it is in.
impl From<JpegXlError> for CodecError {
    fn from(error: JpegXlError) -> Self {
        match error {
            JpegXlError::NoStart
            | JpegXlError::BoxLength { .. }
            | JpegXlError::BoxOrder { .. }
            | JpegXlError::NoCodestream
            | JpegXlError::Truncated { .. }
            | JpegXlError::Damaged { .. }
            | JpegXlError::Panicked => Self::malformed(error),
            _ => Self::unsupported(error),
        }
    }
}
