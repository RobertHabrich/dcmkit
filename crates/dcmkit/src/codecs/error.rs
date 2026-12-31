//! Why the attributes of a data set describe no pixel data, why a frame of it cannot be had, and
//! what is wrong with a compressed one.

use std::error::Error;
use std::{fmt, io};

use crate::codecs::{PhotometricInterpretation, SampleType};
use crate::core::Tag;
use crate::dictionary::{self, tags};
use crate::object::{FrameError, OffsetTable, ValueError};

/// Why a data set has no [`PixelDescription`](crate::codecs::PixelDescription), or a frame of one
/// no native size: an attribute that is missing, unread or not valid, or attributes that contradict
/// each other. The text names each attribute with its tag, and its value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PixelDescriptionError {
    /// The attribute is absent or empty: one of Type 1 (PS3.3 §C.7.6.3), or Planar Configuration
    /// (0028,0006), which is required where there are several samples per pixel (PS3.3
    /// §C.7.6.3.1.3).
    #[error("{} is missing or empty", Named(*tag))]
    Missing {
        /// The attribute.
        tag: Tag,
    },

    /// What the attribute says is not known: its value was left unread
    /// ([`ReadOptions::defer_values_above`]), or the data set was read in part and the attribute,
    /// which it does not hold, may be in the rest ([`Dataset::unread_from`]).
    ///
    /// For Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009) it is not known
    /// whether the data set holds the element: reading stopped before it, and Bits Allocated
    /// (0028,0100) is that of its samples, which may be integers as well. Stop reading at Pixel
    /// Data (7FE0,0010) or later to tell.
    ///
    /// [`Dataset::unread_from`]: crate::object::Dataset::unread_from
    /// [`ReadOptions::defer_values_above`]: crate::parser::ReadOptions::defer_values_above
    #[error("{} was not read", Named(*tag))]
    Unread {
        /// The attribute, or the element of pixel data.
        tag: Tag,
    },

    /// The attribute has a value it cannot have by itself, whatever the others say.
    #[error("{} is not valid: {source}", Named(*tag))]
    Value {
        /// The attribute.
        tag: Tag,
        /// What is wrong with it.
        source: AttributeError,
    },

    /// The data set holds more than one of Float Pixel Data (7FE0,0008), Double Float Pixel Data
    /// (7FE0,0009) and Pixel Data (7FE0,0010), empty ones included. The standard allows a top level
    /// data set one of them (PS3.5 §8.2); that an item may hold only one as well is this library's
    /// choice. The Pixel Data Provider URL (0028,7FE0), which that rule names too, is not checked.
    #[error("the data set holds both {} and {}", Named(*first), Named(*second))]
    SeveralPixelData {
        /// The first of them, by tag.
        first: Tag,
        /// The next.
        second: Tag,
    },

    /// Bits Allocated (0028,0100) is neither 1 nor a multiple of 8 (PS3.5 §8.1.1), or not the size
    /// of the floating-point samples: 32 for Float Pixel Data (7FE0,0008), 64 for Double Float
    /// Pixel Data (7FE0,0009) (PS3.5 §8.2).
    #[error(
        "{} {bits_allocated} is not {} for {}",
        Named(tags::BITS_ALLOCATED),
        allowed_bits(*pixel_data),
        Named(*pixel_data)
    )]
    BitsAllocated {
        /// Bits Allocated.
        bits_allocated: u16,
        /// The element the samples are in: Pixel Data (7FE0,0010) if the data set holds none.
        pixel_data: Tag,
    },

    /// Bits Stored (0028,0101) is above Bits Allocated (0028,0100) (PS3.5 §8.1.1).
    #[error(
        "{} {bits_stored} is above {} {bits_allocated}",
        Named(tags::BITS_STORED),
        Named(tags::BITS_ALLOCATED)
    )]
    BitsStored {
        /// Bits Stored.
        bits_stored: u16,
        /// Bits Allocated.
        bits_allocated: u16,
    },

    /// The Bits Stored (0028,0101) that end at High Bit (0028,0102) do not lie in the Bits
    /// Allocated (0028,0100) of a cell, which are numbered from 0 (PS3.5 §8.1.1).
    #[error(
        "{} {high_bit} does not place {} {bits_stored} within {} {bits_allocated}",
        Named(tags::HIGH_BIT),
        Named(tags::BITS_STORED),
        Named(tags::BITS_ALLOCATED)
    )]
    HighBit {
        /// High Bit.
        high_bit: u16,
        /// Bits Stored.
        bits_stored: u16,
        /// Bits Allocated.
        bits_allocated: u16,
    },

    /// Samples per Pixel (0028,0002) is not the number the Photometric Interpretation (0028,0004)
    /// goes with (PS3.3 §C.7.6.3.1.1, §C.7.6.3.1.2).
    #[error(
        "{} {samples_per_pixel} contradicts {} {photometric_interpretation}",
        Named(tags::SAMPLES_PER_PIXEL),
        Named(tags::PHOTOMETRIC_INTERPRETATION)
    )]
    SamplesPerPixel {
        /// Samples per Pixel.
        samples_per_pixel: u16,
        /// Photometric Interpretation: never [`PhotometricInterpretation::Other`], which goes with
        /// any number.
        photometric_interpretation: PhotometricInterpretation,
    },

    /// The number of bits of all frames together, a cell of Bits Allocated for each sample of each
    /// pixel, is beyond a `u64`. One frame alone never is.
    #[error(
        "{} {rows}, {} {columns}, {} {samples_per_pixel}, {} {bits_allocated} and {} \
         {number_of_frames} make more than 2^64 - 1 bits",
        Named(tags::ROWS),
        Named(tags::COLUMNS),
        Named(tags::SAMPLES_PER_PIXEL),
        Named(tags::BITS_ALLOCATED),
        Named(tags::NUMBER_OF_FRAMES)
    )]
    TooLarge {
        /// Rows (0028,0010).
        rows: u16,
        /// Columns (0028,0011).
        columns: u16,
        /// Samples per Pixel (0028,0002).
        samples_per_pixel: u16,
        /// Bits Allocated (0028,0100).
        bits_allocated: u16,
        /// Number of Frames (0028,0008).
        number_of_frames: u32,
    },

    /// A frame has no size in native form, of
    /// [`PixelDescription::frame_len`](crate::codecs::PixelDescription::frame_len): the Photometric
    /// Interpretation (0028,0004) is `YBR_PARTIAL_420`, which native pixel data cannot have (PS3.5
    /// §8.2), or a 4:2:2 one, two pixels of a row sharing their chrominance samples, and Columns
    /// (0028,0011) is odd (PS3.3 §C.7.6.3).
    #[error(
        "a frame of {} {photometric_interpretation} and {} {columns} has no size in native form",
        Named(tags::PHOTOMETRIC_INTERPRETATION),
        Named(tags::COLUMNS)
    )]
    NoNativeSize {
        /// Photometric Interpretation.
        photometric_interpretation: PhotometricInterpretation,
        /// Columns.
        columns: u16,
    },

    /// The Photometric Interpretation (0028,0004) is `YBR_RCT`, `YBR_ICT` or `YBR_PARTIAL_420`,
    /// which only compressed pixel data can have (PS3.5 §8.2), and the frame is a native one: what
    /// a codec decoded, or is asked to encode ([`CodecError::Description`]).
    /// [`PixelDescription::of`](crate::codecs::PixelDescription::of), which does not tell native
    /// pixel data from compressed, never gives this.
    #[error(
        "native pixel data cannot have {} {photometric_interpretation}",
        Named(tags::PHOTOMETRIC_INTERPRETATION)
    )]
    NotNative {
        /// Photometric Interpretation.
        photometric_interpretation: PhotometricInterpretation,
    },
}

/// What is wrong with the value of one attribute ([`PixelDescriptionError::Value`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AttributeError {
    /// The value does not read as one of the attribute's VR: the element has another VR, a length
    /// that is no whole number of values, or text that is no value of the VR.
    #[error(transparent)]
    Unreadable(#[from] ValueError),

    /// The attribute has more than one value.
    #[error("it has {count} values, not one")]
    SeveralValues {
        /// How many.
        count: usize,
    },

    /// The number is not one the attribute can have: 0 or less for Rows, Columns, Samples per
    /// Pixel, Bits Stored and Number of Frames, or not one of the Enumerated Values 0 and 1 of
    /// Pixel Representation and Planar Configuration (PS3.3 §C.7.6.3).
    #[error("{value} is not a value it can have")]
    NotAllowed {
        /// The number.
        value: i32,
    },
}

/// Why a data set has no [`NativeFrames`](crate::codecs::NativeFrames), or a frame of them cannot
/// be had.
///
/// It holds the error of a source that failed, so it cannot be cloned or compared.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NativeFrameError {
    /// The attributes do not say what the pixel data is, the data set holds more than one element
    /// of it, or a frame has no size in native form
    /// ([`PixelDescriptionError::NoNativeSize`]).
    #[error(transparent)]
    Description(#[from] PixelDescriptionError),

    /// The data set holds no pixel data. An item may: this is about the data set itself.
    #[error("the data set holds no pixel data")]
    NoPixelData,

    /// The data set was read in part, up to before where its pixel data would be
    /// ([`Dataset::unread_from`](crate::object::Dataset::unread_from)), so whether it has any is
    /// not known.
    #[error("the data set was not read up to its pixel data")]
    Unread,

    /// The pixel data is encapsulated (PS3.5 Annex A.4), in memory or left unread: its frames are
    /// compressed, in fragments, which
    /// [`EncapsulatedPixelData::frames`](crate::object::EncapsulatedPixelData::frames) and
    /// [`DeferredPixelData::frames`](crate::object::DeferredPixelData::frames) give.
    /// [`ImageFrames`](crate::codecs::ImageFrames) decodes them.
    #[error("the pixel data is encapsulated, not native")]
    Encapsulated,

    /// The element of pixel data holds the items of a sequence, which it never should.
    #[error("the element of pixel data holds a sequence of items")]
    Sequence,

    /// The value was left unread
    /// ([`ReadOptions::defer_values_above`](crate::parser::ReadOptions::defer_values_above)), and
    /// [`NativeFrames::get`](crate::codecs::NativeFrames::get) does not read it:
    /// [`NativeFrames::load`](crate::codecs::NativeFrames::load) does.
    #[error("the pixel data was left unread; use `load`")]
    Deferred,

    /// There is no frame of this index.
    #[error("there is no frame {index}, counted from 0, among {number_of_frames}")]
    NoSuchFrame {
        /// The index asked for, counted from 0.
        index: usize,
        /// Number of Frames (0028,0008), 1 where the attribute is absent.
        number_of_frames: usize,
    },

    /// The value is too short: it ends before this frame does. Frames before it can be complete.
    #[error(
        "frame {index}, counted from 0, ends {needed} bytes into the pixel data, which has only \
         {value_len}"
    )]
    Truncated {
        /// The index of the frame, counted from 0.
        index: usize,
        /// How many bytes, from the start of the value, it takes to hold the frame and those
        /// before it.
        needed: u64,
        /// The length of the value in bytes.
        value_len: u64,
    },

    /// The source of a value left unread failed, or ended before the frame did, as a file that
    /// changed since it was read may.
    #[error("the frame cannot be read from its source: {0}")]
    Read(#[source] io::Error),
}

/// Why a [`Decoder`](crate::codecs::Decoder) or an [`Encoder`](crate::codecs::Encoder), or the
/// library around it, gives no frame.
///
/// A codec says which of two things is wrong with a codestream, [`Malformed`](Self::Malformed) or
/// [`Unsupported`](Self::Unsupported), and puts an error of its own in there, which tells more.
/// Those of the library's codecs are public types.
///
/// # Examples
/// ```
/// use dcmkit::codecs::{CodecError, EncapsulatedUncompressedError};
///
/// fn too_short(error: &CodecError) -> bool {
///     let CodecError::Malformed(detail) = error else {
///         return false;
///     };
///     matches!(
///         detail.downcast_ref(),
///         Some(EncapsulatedUncompressedError::TooShort { .. })
///     )
/// }
///
/// assert!(!too_short(&CodecError::malformed("no end of image")));
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CodecError {
    /// The registry has no decoder for the transfer syntax.
    #[error("there is no decoder for the transfer syntax {uid}{}", in_feature(*feature))]
    NoDecoder {
        /// The transfer syntax UID, without padding.
        uid: String,
        /// The Cargo feature of `dcmkit` that has one, if there is one and it is off.
        feature: Option<&'static str>,
    },

    /// The registry has no encoder for the transfer syntax.
    #[error("there is no encoder for the transfer syntax {uid}{}", in_feature(*feature))]
    NoEncoder {
        /// The transfer syntax UID, without padding.
        uid: String,
        /// The Cargo feature of `dcmkit` that has one, if there is one and it is off.
        feature: Option<&'static str>,
    },

    /// The frame is over the limit
    /// ([`DecodeLimits::max_frame_len`](crate::codecs::DecodeLimits::max_frame_len)): decoded, or
    /// already compressed, for which the limit is a higher one that follows from it. Also where a
    /// codec finds no room in memory for it, as for more than 2 GiB on a 32-bit target. If that is
    /// an encoder, `needed` is what the codestream had come to, with what was to be added next, and
    /// `limit` the room there was for it. Raising `max_frame_len` does not help then.
    #[error("the frame takes {needed} bytes, over the limit of {limit}")]
    FrameTooLarge {
        /// The bytes of the frame.
        needed: u64,
        /// The most it may have.
        limit: u64,
    },

    /// The codestream says that the image has more rows or columns than Rows (0028,0010) and
    /// Columns (0028,0011) can say, 65535 each, so no description could go with the frame.
    #[error("the codestream is an image of {rows} rows by {columns} columns, over 65535")]
    ImageSize {
        /// The number of rows.
        rows: u32,
        /// The number of columns.
        columns: u32,
    },

    /// The frame a decoder returned is not of the size its
    /// [`header`](crate::codecs::Decoder::header) stated for the same codestream: the decoder is at
    /// fault. What the header did not state is not compared.
    #[error(
        "the decoder states {} for the codestream, and returned a frame of {rows} rows by \
         {columns} columns",
        stated_size(*stated_rows, *stated_columns)
    )]
    SizeMismatch {
        /// The number of rows by the header, if it states one.
        stated_rows: Option<u32>,
        /// The number of columns by the header, if it states one.
        stated_columns: Option<u32>,
        /// Rows by the description of the frame returned.
        rows: u16,
        /// Columns by the description of the frame returned.
        columns: u16,
    },

    /// The codestream breaks the rules of its format, or ends too early. The error is the codec's.
    #[error("the codestream is damaged: {0}")]
    Malformed(#[source] Box<dyn Error + Send + Sync>),

    /// The codec does not do this: a codestream that may well be valid uses a part of its format
    /// that the codec does not have, or a frame to encode is of a kind the format or the codec does
    /// not take. The error is the codec's.
    #[error("the codec does not support this: {0}")]
    Unsupported(#[source] Box<dyn Error + Send + Sync>),

    /// The native frame does not have the length its description asks for
    /// ([`PixelDescription::frame_len`](crate::codecs::PixelDescription::frame_len)): one to
    /// encode, or one that a decoder returned, which is then at fault.
    #[error("the native frame has {actual} bytes, and its description asks for {expected}")]
    WrongLength {
        /// The bytes the description asks for.
        expected: u64,
        /// The bytes there are.
        actual: u64,
    },

    /// What an encoder returned does not fit a fragment, which has from 2 bytes to 2 less than
    /// 2^32, an even number (PS3.5 Annex A.4).
    #[error("an encoded frame of {len} bytes does not fit a fragment")]
    FragmentLength {
        /// The length of the encoded frame, without padding: 0, or too many.
        len: u64,
    },

    /// The encoder says that it is lossless ([`Encoder::is_lossy`](crate::codecs::Encoder::is_lossy)),
    /// and returned a frame compressed with a loss: the encoder is at fault. The frame is not given,
    /// as whoever asked beforehand was told that nothing would be lost.
    #[error(
        "the encoder says it is lossless, and returned a frame compressed with a loss, by {method}"
    )]
    UndeclaredLoss {
        /// The method the encoder names, as in
        /// [`Compression::Lossy`](crate::codecs::Compression::Lossy).
        method: String,
    },

    /// What the codestream says is no description, or the description of the frame is not one
    /// native pixel data can have.
    #[error(transparent)]
    Description(#[from] PixelDescriptionError),
}

impl CodecError {
    /// [`Malformed`](Self::Malformed) with this detail: an error, or a text.
    #[must_use]
    pub fn malformed(detail: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self::Malformed(detail.into())
    }

    /// [`Unsupported`](Self::Unsupported) with this detail: an error, or a text.
    #[must_use]
    pub fn unsupported(detail: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self::Unsupported(detail.into())
    }
}

/// The size a header states, as far as it does.
fn stated_size(rows: Option<u32>, columns: Option<u32>) -> String {
    match (rows, columns) {
        (Some(rows), Some(columns)) => format!("{rows} rows by {columns} columns"),
        (Some(rows), None) => format!("{rows} rows"),
        (None, Some(columns)) => format!("{columns} columns"),
        (None, None) => "no size".to_owned(),
    }
}

/// How the error of a missing codec names the feature that has it.
fn in_feature(feature: Option<&'static str>) -> String {
    feature.map_or_else(String::new, |feature| {
        format!("; the Cargo feature `{feature}` of dcmkit has one")
    })
}

/// Why a data set has no [`ImageFrames`](crate::codecs::ImageFrames), or a frame of them cannot be
/// had.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ImageFrameError {
    /// The attributes do not say what the pixel data is, the data set holds more than one element
    /// of it, or native pixel data has frames of no native size.
    #[error(transparent)]
    Description(PixelDescriptionError),

    /// There is no native pixel data to give frames of, or it is too short for the frame. Never one
    /// of the errors that have a variant here.
    #[error(transparent)]
    Native(NativeFrameError),

    /// The transfer syntax is an encapsulated one, which requires the Pixel Data (7FE0,0010) of the
    /// data set itself to be in Encapsulated Format (PS3.5 Annex A.4), and it was read as one run of
    /// bytes, loaded or left unread. Such bytes are not given as native frames, since they may be
    /// compressed. [`ImageFrames::of_item`](crate::codecs::ImageFrames::of_item) does not refuse
    /// them, for the image in an item.
    #[error(
        "the transfer syntax {uid} is an encapsulated one, but the Pixel Data is not \
         encapsulated (PS3.5 Annex A.4)"
    )]
    NotEncapsulated {
        /// The transfer syntax UID, without padding.
        uid: String,
    },

    /// The fragments of compressed pixel data do not tell the frames apart.
    #[error(transparent)]
    Frames(#[from] FrameError),

    /// The table that tells where the frames start was left unread, and
    /// [`ImageFrames::of`](crate::codecs::ImageFrames::of) does not read:
    /// [`ImageFrames::open`](crate::codecs::ImageFrames::open) does.
    #[error("the {table} was left unread; use `ImageFrames::open`, which reads it")]
    OffsetTableUnread {
        /// The table.
        table: OffsetTable,
    },

    /// Only the starts of the fragments tell where the frames start
    /// ([`ImageFrames`](crate::codecs::ImageFrames#where-the-compressed-frames-start)), and they
    /// were left unread. [`ImageFrames::of`](crate::codecs::ImageFrames::of) does not read:
    /// [`ImageFrames::open`](crate::codecs::ImageFrames::open) does.
    #[error(
        "only the starts of the fragments tell the frames apart, and they were left unread; use \
         `ImageFrames::open`, which reads them"
    )]
    FragmentStartsUnread,

    /// The pixel data was left unread, and [`ImageFrames::get`](crate::codecs::ImageFrames::get)
    /// and [`compressed`](crate::codecs::ImageFrames::compressed) do not read it:
    /// [`load`](crate::codecs::ImageFrames::load) and
    /// [`load_compressed`](crate::codecs::ImageFrames::load_compressed) do.
    #[error("the pixel data was left unread; use `load`, or `load_compressed`")]
    Deferred,

    /// The pixel data is native, so no frame of it is there compressed. For
    /// [`ImageFrames::compressed`](crate::codecs::ImageFrames::compressed) and
    /// [`load_compressed`](crate::codecs::ImageFrames::load_compressed) alone.
    #[error("the pixel data is native, not compressed; `get` and `load` give its frames")]
    NotCompressed,

    /// There is no frame of this index.
    #[error("there is no frame {index}, counted from 0, among {number_of_frames}")]
    NoSuchFrame {
        /// The index asked for, counted from 0.
        index: usize,
        /// How many there are.
        number_of_frames: usize,
    },

    /// The source of pixel data left unread failed, or ended too early, as a file that changed
    /// since it was read may.
    #[error("the pixel data cannot be read from its source: {0}")]
    Read(#[source] io::Error),

    /// The compressed frame was not decoded, or is over the limit for compressed ones, which holds
    /// where it is given as stored too.
    #[error("frame {index}, counted from 0, cannot be given: {source}")]
    Codec {
        /// The index of the frame, counted from 0.
        index: usize,
        /// Why.
        source: CodecError,
    },
}

/// What native and compressed pixel data have in common gets the same variant for both.
impl From<NativeFrameError> for ImageFrameError {
    fn from(error: NativeFrameError) -> Self {
        match error {
            NativeFrameError::Description(error) => Self::Description(error),
            NativeFrameError::Deferred => Self::Deferred,
            NativeFrameError::NoSuchFrame {
                index,
                number_of_frames,
            } => Self::NoSuchFrame {
                index,
                number_of_frames,
            },
            NativeFrameError::Read(error) => Self::Read(error),
            error => Self::Native(error),
        }
    }
}

/// Why a native frame has no [`FrameSamples`](crate::codecs::FrameSamples), or they cannot be given
/// as asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SampleError {
    /// There is no native frame of this description ([`PixelDescriptionError::NoNativeSize`]).
    #[error(transparent)]
    Description(#[from] PixelDescriptionError),

    /// Two pixels share their chrominance samples by the Photometric Interpretation (0028,0004),
    /// `YBR_FULL_422` or `YBR_PARTIAL_422`, and Planar Configuration (0028,0006) is 1. It shall be 0
    /// there (PS3.3 §C.7.6.3.1.2), so where the samples would be with 1 is not defined. The bytes
    /// of the frame can be had all the same.
    #[error(
        "where the samples of {} {photometric_interpretation} are is not defined for {} 1",
        Named(tags::PHOTOMETRIC_INTERPRETATION),
        Named(tags::PLANAR_CONFIGURATION)
    )]
    SharedByPlane {
        /// Photometric Interpretation.
        photometric_interpretation: PhotometricInterpretation,
    },

    /// Bits Stored (0028,0101) is above 64, more than any [`Sample`](crate::codecs::Sample) has.
    #[error(
        "{} {bits_stored} is above 64, the most a sample is read of",
        Named(tags::BITS_STORED)
    )]
    BitsStored {
        /// Bits Stored.
        bits_stored: u16,
    },

    /// The frame does not have the length its description asks for
    /// ([`PixelDescription::frame_len`](crate::codecs::PixelDescription::frame_len)).
    #[error("the native frame has {actual} bytes, and its description asks for {expected}")]
    WrongLength {
        /// The bytes the description asks for.
        expected: u64,
        /// The bytes there are.
        actual: u64,
    },

    /// The samples would take more bytes than one allocation can have on this target, which is
    /// about 2 GiB where it has 32 bits. That there is not enough memory for fewer is not known
    /// before, and no error.
    #[error("{samples} samples of {sample_size} bytes each are more than fit into memory")]
    TooLarge {
        /// How many samples there are.
        samples: u64,
        /// The bytes of each, in the type asked for, or the narrowest that holds them.
        sample_size: usize,
    },

    /// The type asked for does not hold every value that such a sample can have. Whether this
    /// frame has one of those it does not hold is not looked at.
    #[error("not every {} fits `{name}`", sample_kind(*sample_type, *bits_stored))]
    Type {
        /// The name of the type asked for, such as `i16`.
        name: &'static str,
        /// What the samples are.
        sample_type: SampleType,
        /// Bits Stored (0028,0101).
        bits_stored: u16,
    },

    /// The buffer does not have a place for each sample, and no more
    /// ([`FrameSamples::sample_count`](crate::codecs::FrameSamples::sample_count)).
    #[error("the buffer has {actual} places, and there are {expected} samples")]
    BufferLength {
        /// How many samples there are.
        expected: usize,
        /// The length of the buffer.
        actual: usize,
    },
}

/// Why [`to_rgb`](crate::codecs::to_rgb) gives no RGB for a frame.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ColorError {
    /// The samples of the frame cannot be read by its description, as when it has the wrong length.
    #[error(transparent)]
    Samples(#[from] SampleError),

    /// The frame is not `RGB`, `YBR_FULL` or `YBR_FULL_422`. For a `PALETTE COLOR` one, the lookup
    /// tables of the data set would be needed, a grayscale one has no color, and of the others, some
    /// are never native (PS3.5 §8.2) and some are retired or not defined.
    #[error(
        "{} {photometric_interpretation} is not converted to RGB",
        Named(tags::PHOTOMETRIC_INTERPRETATION)
    )]
    PhotometricInterpretation {
        /// Photometric Interpretation.
        photometric_interpretation: PhotometricInterpretation,
    },

    /// The samples of a frame in YCbCr are not unsigned integers of up to 16 bits in cells of whole
    /// bytes. PS3.3 §C.7.6.3.1.2 defines the conversion for unsigned samples only, of 8 bits; for
    /// others up to 16 bits the value without color, half the range, is clear by analogy.
    #[error(
        "YCbCr is converted to RGB for unsigned integers of up to 16 bits in cells of whole bytes; \
         here, a cell of {bits_allocated} bits has one {}",
        sample_kind(*sample_type, *bits_stored)
    )]
    Cell {
        /// What the samples are.
        sample_type: SampleType,
        /// Bits Allocated (0028,0100).
        bits_allocated: u16,
        /// Bits Stored (0028,0101).
        bits_stored: u16,
    },
}

/// A kind of sample, for a message.
pub(super) fn sample_kind(sample_type: SampleType, bits_stored: u16) -> String {
    match sample_type {
        SampleType::Unsigned => format!("unsigned integer of {bits_stored} bits"),
        SampleType::Signed => format!("signed integer of {bits_stored} bits"),
        SampleType::Float | SampleType::Double => {
            format!("floating-point number of {bits_stored} bits")
        }
    }
}

/// The values of Bits Allocated the samples of the element `pixel_data` can have.
fn allowed_bits(pixel_data: Tag) -> &'static str {
    match pixel_data {
        tags::FLOAT_PIXEL_DATA => "32",
        tags::DOUBLE_FLOAT_PIXEL_DATA => "64",
        _ => "1 or a multiple of 8",
    }
}

/// An attribute as messages name it: `Bits Stored (0028,0101)`.
pub(super) struct Named(pub(super) Tag);

impl fmt::Display for Named {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(entry) = dictionary::get(self.0) {
            write!(f, "{} ", entry.name)?;
        }
        write!(f, "{}", self.0)
    }
}
