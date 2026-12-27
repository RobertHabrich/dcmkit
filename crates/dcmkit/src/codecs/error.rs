//! Why the attributes of a data set describe no pixel data, and why a frame of it cannot be had.

use std::{fmt, io};

use crate::codecs::PhotometricInterpretation;
use crate::core::Tag;
use crate::dictionary::{self, tags};
use crate::object::ValueError;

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

/// The values of Bits Allocated the samples of the element `pixel_data` can have.
fn allowed_bits(pixel_data: Tag) -> &'static str {
    match pixel_data {
        tags::FLOAT_PIXEL_DATA => "32",
        tags::DOUBLE_FLOAT_PIXEL_DATA => "64",
        _ => "1 or a multiple of 8",
    }
}

/// An attribute as messages name it: `Bits Stored (0028,0101)`.
struct Named(Tag);

impl fmt::Display for Named {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(entry) = dictionary::get(self.0) {
            write!(f, "{} ", entry.name)?;
        }
        write!(f, "{}", self.0)
    }
}
