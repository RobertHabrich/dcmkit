//! Why a data set cannot be transcoded, and what there is to know of one that was.

use std::{fmt, io};

use crate::codecs::{CodecError, Contradiction, ImageFrameError};
use crate::core::{Tag, UidGenError};
use crate::dictionary::tags;
use crate::object::Named;
use crate::object::TagPath;
use crate::parser::TranscodeError;

/// Why [`Transcoder`](crate::codecs::Transcoder) gives no result. Where frames are counted, it is
/// from 0.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ImageTranscodeError {
    /// What the parser's own transcoding refuses ([`transcode`](crate::parser::transcode)): no known
    /// source transfer syntax, fragments under an uncompressed one, a value left unread, a data set
    /// read in part, a Media Storage Directory for another transfer syntax than Explicit VR Little
    /// Endian, a missing SOP UID, and what the target cannot encode.
    #[error(transparent)]
    Write(#[from] TranscodeError),

    /// A value left unread cannot be read from the source.
    #[error("a value cannot be read from its source: {0}")]
    Read(#[source] io::Error),

    /// The target is a compressed transfer syntax without an encoder in the registry.
    #[error("there is no encoder for the transfer syntax {uid}")]
    NoEncoder {
        /// The UID of the target.
        uid: &'static str,
    },

    /// The conversion would compress the image with a loss
    /// ([`Transcoder::adds_loss`](crate::codecs::Transcoder::adds_loss)), and
    /// [`Transcoder::with_lossy`](crate::codecs::Transcoder::with_lossy) does not allow that. It comes
    /// before every other error, whatever else is wrong, as it is told by the two transfer syntaxes
    /// alone: nothing was read from a source, decoded or encoded.
    #[error("the transfer syntax {uid} compresses with a loss, which is not allowed")]
    LossyNotAllowed {
        /// The UID of the target.
        uid: &'static str,
    },

    /// The source is a compressed transfer syntax, and the Pixel Data (7FE0,0010) of the data set is
    /// one run of bytes instead of fragments. A data set in such a transfer syntax holds its Pixel
    /// Data in fragments (PS3.5 Annex A.4), so there is no telling what the bytes are.
    #[error(
        "{} is one run of bytes under the compressed transfer syntax {uid}",
        Named(tags::PIXEL_DATA)
    )]
    NotEncapsulated {
        /// The UID of the source.
        uid: &'static str,
    },

    /// The target is a compressed transfer syntax, and the data set has no Pixel Data (7FE0,0010) at
    /// its top level, which such a transfer syntax is for (PS3.5 Annex A.4).
    #[error("the data set has no {} to compress", Named(tags::PIXEL_DATA))]
    NoPixelData,

    /// The target is a compressed transfer syntax, and the data set has floating-point pixel data,
    /// which is never compressed (PS3.5 §8.2).
    #[error("{} cannot be compressed", Named(*tag))]
    FloatingPoint {
        /// Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009).
        tag: Tag,
    },

    /// A frame of the image cannot be had: its attributes do not describe it, there is no telling
    /// where it starts, there is no decoder for it, or it cannot be decoded.
    #[error("{path}: {source}")]
    Image {
        /// The Pixel Data, at the top level or in an item.
        path: TagPath,
        /// Why.
        source: ImageFrameError,
    },

    /// The target cannot hold the image, or encoding it failed.
    #[error("frame {frame}, counted from 0, cannot be encoded: {source}")]
    Encode {
        /// The frame.
        frame: usize,
        /// Why.
        source: CodecError,
    },

    /// An overlay lies in the bits of the pixel data that are not part of the samples, as the
    /// standard once permitted (PS3.3 §C.9.2), and the target cannot keep it there: its encoder drops
    /// those bits or moves the samples.
    #[error(
        "the overlay of group {:04X} is in bit {bit} of the pixel data, where the target cannot \
         keep it",
        position.group
    )]
    Overlay {
        /// The Overlay Bit Position (60xx,0102) of the overlay.
        position: Tag,
        /// Its value.
        bit: u16,
    },

    /// A frame is not like the first: its size, its samples or their meaning, or the way it was
    /// compressed. One data set can only describe frames that are alike.
    #[error("{path}: frame {frame}, counted from 0, has another description than the first")]
    FramesDiffer {
        /// The Pixel Data, at the top level or in an item.
        path: TagPath,
        /// The first frame that differs.
        frame: usize,
    },

    /// The Pixel Data to make is larger than
    /// [`Transcoder::with_max_pixel_data_len`](crate::codecs::Transcoder::with_max_pixel_data_len)
    /// permits, or than an element can hold.
    #[error("{path}: the pixel data takes {needed} bytes or more, over the limit of {limit}")]
    TooLarge {
        /// The Pixel Data, at the top level or in an item.
        path: TagPath,
        /// How many bytes that far, with all Pixel Data that was made before, as
        /// [`Transcoder`](crate::codecs::Transcoder#memory) counts them.
        needed: u64,
        /// How many are permitted.
        limit: u64,
    },

    /// There is no memory for the Pixel Data to make.
    #[error("{path}: there is no memory for pixel data of {needed} bytes")]
    OutOfMemory {
        /// The Pixel Data, at the top level or in an item.
        path: TagPath,
        /// How many bytes it takes.
        needed: u64,
    },

    /// The samples are signed after the conversion and were not before, or the other way round, which
    /// no codec of the library does; and the data set has an attribute whose values are signed if the
    /// samples are, so that they would have another meaning.
    #[error("{path} would have another meaning, as the conversion changes the sign of the samples")]
    SampleSign {
        /// The attribute.
        path: TagPath,
    },

    /// The encoder gave a name for its method that cannot be a value of Lossy Image Compression Method
    /// (0028,2114): of VR CS, at most 16 capital letters, digits, spaces and underscores.
    #[error(
        "the encoder names its method {method:?}, which cannot be a value of {}",
        Named(tags::LOSSY_IMAGE_COMPRESSION_METHOD)
    )]
    LossyMethod {
        /// The name.
        method: String,
    },

    /// There is no new SOP Instance UID for a lossy result.
    #[error(transparent)]
    Uid(#[from] UidGenError),
}

/// Something about a transcoded image that whoever converts it may want to know. The result is right
/// all the same.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TranscodeIssue {
    /// A compressed frame says something else than the attributes of its data set. The frame is
    /// right, and the attributes of the result are corrected to it.
    ///
    /// One stands for all of its kind in the image, with the values of the first frame that has it.
    Contradiction {
        /// The Pixel Data, at the top level or in an item.
        path: TagPath,
        /// The contradiction in the first frame that has one of the kind.
        contradiction: Contradiction,
        /// That frame, counted from 0.
        first_frame: usize,
        /// How many frames have one of the kind.
        frames: usize,
    },

    /// There were more contradictions than are listed one by one.
    MoreContradictions {
        /// How many were not listed.
        count: usize,
    },

    /// Bits of the cells that are not part of the samples held something else than 0 or the repeated
    /// sign, and the encoder dropped them. They mean nothing (PS3.5 §8.1.1), and no overlay of the
    /// data set is in them.
    UnusedBitsDropped {
        /// The first frame that has such bits, counted from 0.
        first_frame: usize,
        /// How many frames have some.
        frames: usize,
    },

    /// Native Pixel Data was longer than its frames, and what follows them was left out.
    SurplusDropped {
        /// How many bytes, without the one that pads the frames.
        len: u64,
    },

    /// The native image was `YBR_FULL_422`, which the target cannot hold, and is `YBR_FULL` now: each
    /// chrominance value is stored for both pixels it belongs to. No value is lost or changed.
    ChrominanceRepeated,

    /// The source is in a transfer syntax that is always lossy, and did not say so. Lossy Image
    /// Compression (0028,2110) is 01 now, with the method and the measured ratio where the data set
    /// had none (PS3.3 §C.7.6.1.1.5).
    LossNotStated,

    /// An attribute that describes a derivation could not take what a lossy result adds to it, and
    /// is as it was: Derivation Description (0008,2111) where it would exceed its 1024 characters or
    /// its text cannot be read, or a sequence whose value is not one of items.
    DerivationNotAdded {
        /// The attribute.
        tag: Tag,
    },
}

impl fmt::Display for TranscodeIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Contradiction {
                path,
                contradiction,
                first_frame,
                frames,
            } => {
                write!(f, "{path}: frame {first_frame}, counted from 0")?;
                if *frames > 1 {
                    write!(f, ", and others, {frames} in all")?;
                }
                write!(f, ": {contradiction}")
            }
            Self::MoreContradictions { count } => {
                write!(f, "{count} more contradictions are not listed")
            }
            Self::UnusedBitsDropped {
                first_frame,
                frames,
            } => write!(
                f,
                "bits outside {} were not 0 in {frames} frame(s), the first of them {first_frame}, \
                 counted from 0, and are dropped",
                Named(tags::BITS_STORED)
            ),
            Self::SurplusDropped { len } => write!(
                f,
                "{len} bytes after the last frame of {} are dropped",
                Named(tags::PIXEL_DATA)
            ),
            Self::ChrominanceRepeated => f.write_str(
                "YBR_FULL_422 is written as YBR_FULL, each chrominance value for both of its pixels",
            ),
            Self::LossNotStated => write!(
                f,
                "the source was compressed with a loss and did not say so; {} is 01 now",
                Named(tags::LOSSY_IMAGE_COMPRESSION)
            ),
            Self::DerivationNotAdded { tag } => write!(
                f,
                "{} is as it was, as the lossy compression cannot be added to it",
                Named(*tag)
            ),
        }
    }
}
