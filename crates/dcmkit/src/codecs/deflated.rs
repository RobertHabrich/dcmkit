//! Deflated Image Frame Compression (PS3.5 §8.2.16, Annex A.4.13).

use crate::codecs::decode::{allocatable, count, len};
use crate::codecs::{CodecError, CodestreamHeader, Contradiction, DecodeRequest, Decoded, Decoder};
use crate::encoding::{InflateEnd, inflate_part};

/// The codec of Deflated Image Frame Compression (`1.2.840.10008.1.2.8.1`), in which each frame is one
/// `deflate` stream (RFC 1951) in one fragment (PS3.5 Annex A.4.13). It decodes; the library has no
/// encoder for it.
///
/// Not to be confused with Deflated Explicit VR Little Endian (PS3.5 Annex A.5), in which the whole
/// data set is one such stream: that is read and written by [`parser`](crate::parser).
///
/// The stream holds the bytes of the native frame, whatever they are (PS3.5 §8.2.16): cells of any
/// size, colors by pixel or by plane as Planar Configuration (0028,0006) says, `YBR_FULL_422` with its
/// shared samples. A frame of 1-bit pixels ends with a whole byte, and the bits of it that no pixel is
/// in do not count. The transfer syntax is not for floating-point pixel data, which has attributes of
/// its own (PS3.5 §8.2.16); that is not checked.
///
/// # What is accepted
/// - A stream that inflates to one byte more than the frame, where the frame has an odd length: the
///   byte that pads native pixel data to an even one, deflated with the frame. It is ignored, whatever
///   its value, and not reported.
/// - Bytes after the end of the stream, beyond the one that pads a stream of odd length: they are
///   ignored and reported as [`Contradiction::Surplus`].
/// - A frame in several fragments, which the transfer syntax does not permit. It is put together where
///   an offset table says which they are, or the image has one frame only. Otherwise it is an error, as
///   nothing shows where a `deflate` stream starts.
///
/// # What is an error
/// Each of these is a [`DeflatedImageFrameError`]:
/// - A stream that inflates to anything more than that is
///   [`TooLong`](DeflatedImageFrameError::TooLong). Either the attributes describe another image, or
///   the stream is made to exhaust the memory.
/// - Bytes that are no `deflate` stream are [`Corrupt`](DeflatedImageFrameError::Corrupt). So is a
///   stream in a zlib or gzip wrapper, which the transfer syntax does not have.
/// - A codestream that ends before its stream does is
///   [`Truncated`](DeflatedImageFrameError::Truncated), an empty one too; and a stream that is complete
///   but has less than the frame is [`TooShort`](DeflatedImageFrameError::TooShort). For these two,
///   [`with_missing_filled`](Self::with_missing_filled) asks for what there is.
///
/// Not every damage shows, as a `deflate` stream has no checksum.
///
/// As in all native pixel data, there is no frame of `YBR_RCT`, `YBR_ICT` or `YBR_PARTIAL_420`: it is
/// [`PixelDescriptionError::NotNative`](crate::codecs::PixelDescriptionError::NotNative).
///
/// # Memory
/// Beside the frame it returns, decoding needs about 45 KiB. The memory for the frame grows with what
/// the stream gives, up to the length of the frame and at most two bytes more, however much the stream
/// could give; while it grows, nearly all of it can be there a second time. With
/// [`with_missing_filled`](Self::with_missing_filled), a codestream of any length takes the whole frame.
///
/// A small codestream can be a large image, as `deflate` makes up to about 1000 bytes of one. That is
/// what the limit of [`DecodeLimits`](crate::codecs::DecodeLimits) is for: a longer frame is refused
/// before anything is inflated. On a 32-bit target, one of 2 GiB or more is
/// [`CodecError::FrameTooLarge`] as well.
///
/// # Examples
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageFrames};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::encoding::deflate;
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[2])?;
/// image.set_u16s(tags::COLUMNS, &[100])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let pixels = EncapsulatedPixelData::new(vec![], vec![deflate(&[7; 200])]);
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
///
/// let codecs = CodecRegistry::new();
/// let frames = ImageFrames::of(&image, uids::DEFLATED_IMAGE_FRAME_COMPRESSION, &codecs)?;
/// assert_eq!(frames.get(0)?.data(), [7; 200]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeflatedImageFrame {
    missing_filled: bool,
}

/// What [`DeflatedImageFrame`] puts into a [`CodecError`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DeflatedImageFrameError {
    /// The codestream ends before its `deflate` stream does, or is empty: in
    /// [`CodecError::Malformed`].
    #[error("the codestream ends before its deflate stream does")]
    Truncated,

    /// The codestream is no `deflate` stream, or stops being one: in [`CodecError::Malformed`].
    #[error("the codestream is not a valid deflate stream (RFC 1951)")]
    Corrupt,

    /// The `deflate` stream is complete, and inflates to less than the frame: in
    /// [`CodecError::Malformed`].
    #[error("the deflate stream inflates to {actual} bytes, not {needed}")]
    TooShort {
        /// The bytes of a frame, by the attributes of the data set.
        needed: u64,
        /// The bytes it inflates to.
        actual: u64,
    },

    /// The `deflate` stream inflates to more than the frame and the byte that can pad it to an even
    /// length: in [`CodecError::Malformed`]. How much more is not known, as it is not inflated.
    #[error("the deflate stream inflates to more than the {needed} bytes of the frame")]
    TooLong {
        /// The bytes of a frame, by the attributes of the data set.
        needed: u64,
    },
}

impl DeflatedImageFrame {
    /// The codec, for which a frame that is not complete is an error.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            missing_filled: false,
        }
    }

    /// This codec, but a frame that is not complete is decoded if `filled`: the bytes that its stream
    /// lacks are 0, and reported as [`Contradiction::Missing`]. Look at the
    /// [`contradictions`](crate::codecs::ImageFrame::contradictions) of a frame then, as a frame
    /// that is lost for the most part, or all of it, is returned as well.
    ///
    /// Where the codestream ends too early but after the last byte of the frame, nothing is missing.
    /// That is reported as [`Contradiction::Other`].
    ///
    /// It does not apply to a stream that is [`Corrupt`](DeflatedImageFrameError::Corrupt): what
    /// comes before the damage can be wrong too, and nothing says where it starts.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, DeflatedImageFrame};
    /// use dcmkit::dictionary::uids;
    ///
    /// let lenient = DeflatedImageFrame::new().with_missing_filled(true);
    /// let codecs =
    ///     CodecRegistry::new().with_decoder(uids::DEFLATED_IMAGE_FRAME_COMPRESSION, lenient);
    /// ```
    #[must_use]
    pub const fn with_missing_filled(mut self, filled: bool) -> Self {
        self.missing_filled = filled;
        self
    }
}

impl Decoder for DeflatedImageFrame {
    /// Nothing: a `deflate` stream says nothing about the bytes in it.
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(CodestreamHeader::new())
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        // The most a vector can have, less the two bytes that may be inflated beside the frame.
        const MOST: usize = isize::MAX.unsigned_abs() - 2;

        let description = request.description();
        let needed = description.native_frame_len()?;
        request.limits().check_frame(needed)?;
        let frame_len = allocatable(needed, MOST)?;

        let inflated = inflate_part(codestream, frame_len.next_multiple_of(2));
        let mut frame = inflated.bytes;
        let missing = frame_len.saturating_sub(frame.len());
        let mut found = Vec::new();
        let error = match inflated.end {
            InflateEnd::Complete { stream_len } => {
                let padded = stream_len.next_multiple_of(2);
                let surplus = len(codestream).saturating_sub(count(padded));
                if surplus > 0 {
                    found.push(Contradiction::Surplus { len: surplus });
                }
                (missing > 0).then(|| DeflatedImageFrameError::TooShort {
                    needed,
                    actual: count(frame.len()),
                })
            }
            InflateEnd::Truncated => Some(DeflatedImageFrameError::Truncated),
            InflateEnd::Corrupt => {
                return Err(CodecError::malformed(DeflatedImageFrameError::Corrupt));
            }
            InflateEnd::TooLong => {
                let error = DeflatedImageFrameError::TooLong { needed };
                return Err(CodecError::malformed(error));
            }
        };
        if let Some(error) = error {
            if !self.missing_filled {
                return Err(CodecError::malformed(error));
            }
            let lack = if missing > 0 {
                Contradiction::Missing {
                    len: count(missing),
                }
            } else {
                let text = "the codestream ends before its deflate stream does, and after the \
                            last byte of the frame";
                Contradiction::Other(text.to_owned())
            };
            found.insert(0, lack);
        }

        // To the byte: growing by itself, a vector can take twice what it has.
        frame.reserve_exact(missing);
        frame.resize(frame_len, 0);
        Ok(found.into_iter().fold(
            Decoded::new(frame, description.clone()),
            Decoded::with_contradiction,
        ))
    }
}
