//! Encapsulated Uncompressed Explicit VR Little Endian (PS3.5 Annex A.4.11).

use crate::codecs::decode::len;
use crate::codecs::{
    CodecError, CodestreamHeader, Compression, Contradiction, DecodeRequest, Decoded, Decoder,
    Encoded, Encoder, PixelDescription, SampleType,
};

/// The codec of Encapsulated Uncompressed Explicit VR Little Endian (`1.2.840.10008.1.2.1.98`), in
/// which each frame is one fragment that holds the bytes of the native frame (PS3.5 Annex A.4.11).
///
/// It reads what native pixel data may be (PS3.5 §8.1.1):
/// - a frame that is too short is [`EncapsulatedUncompressedError::TooShort`];
/// - bytes after the frame, more than one of padding, are ignored and reported as
///   [`Contradiction::Surplus`];
/// - a frame in several fragments, which the transfer syntax does not permit, is put together.
///
/// It writes exactly the frame. The transfer syntax is not for floating-point pixel data (PS3.5
/// Annex A.4), so that is not encoded ([`EncapsulatedUncompressedError::FloatingPoint`]).
///
/// Neither way is there a frame of `YBR_RCT`, `YBR_ICT` or `YBR_PARTIAL_420`, which native pixel
/// data cannot have (PS3.5 §8.2): it is
/// [`PixelDescriptionError::NotNative`](crate::codecs::PixelDescriptionError::NotNative). In this
/// it is stricter than [`NativeFrames`](crate::codecs::NativeFrames), which gives native pixel data
/// labelled `YBR_RCT` or `YBR_ICT` as it is.
///
/// It needs no memory beside the frame it returns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EncapsulatedUncompressed;

/// What [`EncapsulatedUncompressed`] puts into a [`CodecError`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EncapsulatedUncompressedError {
    /// The fragments of the frame hold less than the frame: in [`CodecError::Malformed`].
    #[error("the frame has {actual} bytes, not {needed}")]
    TooShort {
        /// The bytes of a frame, by the attributes of the data set.
        needed: u64,
        /// The bytes there are.
        actual: u64,
    },

    /// The frame to encode has floating-point samples: in [`CodecError::Unsupported`].
    #[error("floating-point pixel data cannot be encapsulated (PS3.5 Annex A.4)")]
    FloatingPoint,
}

impl EncapsulatedUncompressed {
    /// The codec. It has no settings.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Decoder for EncapsulatedUncompressed {
    /// Nothing: a native frame says nothing about itself.
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(CodestreamHeader::new())
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let description = request.description();
        let needed = description.native_frame_len()?;
        request.limits().check_frame(needed)?;
        let frame = usize::try_from(needed)
            .ok()
            .and_then(|needed| codestream.get(..needed))
            .ok_or_else(|| {
                CodecError::malformed(EncapsulatedUncompressedError::TooShort {
                    needed,
                    actual: len(codestream),
                })
            })?;
        let decoded = Decoded::new(frame.to_vec(), description.clone());
        Ok(
            match len(codestream).saturating_sub(needed.next_multiple_of(2)) {
                0 => decoded,
                len => decoded.with_contradiction(Contradiction::Surplus { len }),
            },
        )
    }
}

impl Encoder for EncapsulatedUncompressed {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        if let SampleType::Float | SampleType::Double = description.sample_type() {
            return Err(CodecError::unsupported(
                EncapsulatedUncompressedError::FloatingPoint,
            ));
        }
        Ok(Encoded::new(
            frame.to_vec(),
            description.clone(),
            Compression::Lossless,
        ))
    }

    /// The fragment holds the native frame as it is.
    fn keeps_unused_bits(&self) -> bool {
        true
    }

    fn is_lossy(&self) -> bool {
        false
    }
}
