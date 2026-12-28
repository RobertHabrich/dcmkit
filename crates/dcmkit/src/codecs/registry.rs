//! The codecs by transfer syntax, and encoding a frame with them.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use crate::codecs::decode::{check_native, len};
use crate::codecs::native::clear_unused_bits;
use crate::codecs::{
    CodecError, Compression, Decoder, EncapsulatedUncompressed, Encoder, PixelDescription,
    RleLossless,
};
use crate::dictionary::uids;

/// The codecs by the transfer syntax they are for: those of the library, and an application's own.
///
/// It is cheap to clone. The library has these; the features are those of the crate `dcmkit`:
///
/// | Transfer syntax | Decoder | Encoder | Feature |
/// |---|---|---|---|
/// | Encapsulated Uncompressed Explicit VR Little Endian, `1.2.840.10008.1.2.1.98` | [`EncapsulatedUncompressed`] | [`EncapsulatedUncompressed`] | none |
/// | RLE Lossless, `1.2.840.10008.1.2.5` | [`RleLossless`] | [`RleLossless`] | none |
///
/// A transfer syntax UID is taken without the NULs and spaces that pad it. Any is accepted, a
/// private one too.
///
/// # Examples
/// ```
/// use dcmkit::codecs::{CodecError, CodecRegistry, EncapsulatedUncompressed};
/// use dcmkit::dictionary::uids;
/// # use dcmkit::codecs::PixelDescription;
/// # use dcmkit::dictionary::tags;
/// # use dcmkit::object::Dataset;
/// # let mut image = Dataset::new();
/// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// # image.set_u16s(tags::ROWS, &[1])?;
/// # image.set_u16s(tags::COLUMNS, &[3])?;
/// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// # image.set_u16s(tags::BITS_STORED, &[8])?;
/// # image.set_u16s(tags::HIGH_BIT, &[7])?;
/// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
///
/// let codecs = CodecRegistry::new();
/// // `image` is a data set with an image of 3 pixels of 8 bits.
/// let description = PixelDescription::of(&image)?;
/// let syntax = uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
/// let encoded = codecs.encode(syntax, &[1, 2, 3], &description)?;
/// assert_eq!(encoded.fragments(), [[1, 2, 3, 0]], "padded to an even length");
/// assert_eq!(encoded.codestream_len(), 3);
///
/// let private = "1.2.826.0.1.3680043.9.9999.5";
/// let missing = codecs.encode(private, &[1, 2, 3], &description);
/// assert!(matches!(missing, Err(CodecError::NoEncoder { .. })));
/// let codecs = codecs.with_encoder(private, EncapsulatedUncompressed::new());
/// assert!(codecs.encode(private, &[1, 2, 3], &description).is_ok());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct CodecRegistry {
    codecs: Arc<Codecs>,
}

#[derive(Debug, Clone, Default)]
struct Codecs {
    decoders: HashMap<String, Arc<dyn Decoder>>,
    encoders: HashMap<String, Arc<dyn Encoder>>,
}

/// `uid` without the padding of its value, as [`TransferSyntax::from_uid`] takes it.
///
/// [`TransferSyntax::from_uid`]: crate::encoding::TransferSyntax::from_uid
pub(super) fn unpadded(uid: &str) -> &str {
    uid.trim_end_matches(['\0', ' '])
}

impl CodecRegistry {
    /// The codecs of the library.
    #[must_use]
    pub fn new() -> Self {
        let none = Self {
            codecs: Arc::default(),
        };
        let uncompressed = uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
        none.with_decoder(uncompressed, EncapsulatedUncompressed::new())
            .with_encoder(uncompressed, EncapsulatedUncompressed::new())
            .with_decoder(uids::RLE_LOSSLESS, RleLossless::new())
            .with_encoder(uids::RLE_LOSSLESS, RleLossless::new())
    }

    /// These codecs with `decoder` for the transfer syntax `uid`, in place of the one there is.
    #[must_use]
    pub fn with_decoder(mut self, uid: &str, decoder: impl Decoder + 'static) -> Self {
        Arc::make_mut(&mut self.codecs)
            .decoders
            .insert(unpadded(uid).to_owned(), Arc::new(decoder));
        self
    }

    /// These codecs with `encoder` for the transfer syntax `uid`, in place of the one there is.
    #[must_use]
    pub fn with_encoder(mut self, uid: &str, encoder: impl Encoder + 'static) -> Self {
        Arc::make_mut(&mut self.codecs)
            .encoders
            .insert(unpadded(uid).to_owned(), Arc::new(encoder));
        self
    }

    /// The decoder for the transfer syntax `uid`.
    pub(super) fn decoder(&self, uid: &str) -> Option<Arc<dyn Decoder>> {
        self.codecs.decoders.get(unpadded(uid)).cloned()
    }

    /// Encodes `frame`, a native one as `description` says, for the transfer syntax `uid`, to what
    /// its fragments hold.
    ///
    /// `frame` is in the form [`NativeFrames`](crate::codecs::NativeFrames) gives. The bits of its
    /// last byte that no pixel is in are encoded as 0, whatever they are.
    ///
    /// # Errors
    /// - [`CodecError::NoEncoder`] if there is no encoder for the transfer syntax;
    /// - [`CodecError::Description`] if native pixel data cannot be as `description` says;
    /// - [`CodecError::WrongLength`] if `frame` has not the length `description` asks for;
    /// - those of the encoder ([`Encoder::encode`]);
    /// - [`CodecError::FragmentLength`] if what the encoder returned does not fit a fragment.
    pub fn encode(
        &self,
        uid: &str,
        frame: &[u8],
        description: &PixelDescription,
    ) -> Result<EncodedFrame, CodecError> {
        let uid = unpadded(uid);
        let encoder = self
            .codecs
            .encoders
            .get(uid)
            .ok_or_else(|| CodecError::NoEncoder {
                uid: uid.to_owned(),
                feature: None,
            })?;
        check_native(frame, description)?;
        let native = clear_unused_bits(Cow::Borrowed(frame), description.native_frame_bits()?);

        let (mut codestream, description, compression) =
            encoder.encode(&native, description)?.into_parts();
        let codestream_len = fragment_len(len(&codestream))?;
        if !codestream.len().is_multiple_of(2) {
            codestream.push(0);
        }
        Ok(EncodedFrame {
            fragments: vec![codestream],
            native_len: len(frame),
            codestream_len,
            description,
            compression,
        })
    }
}

/// Those of the library, as [`new`](CodecRegistry::new) gives.
impl Default for CodecRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// `len`, that of a codestream, if one fragment can hold it with its padding: at least 2 bytes, and
/// an even number that fits 32 bits and is not the undefined length (PS3.5 Annex A.4, §7.5).
fn fragment_len(len: u64) -> Result<u64, CodecError> {
    if (1..=u64::from(u32::MAX) - 1).contains(&len) {
        Ok(len)
    } else {
        Err(CodecError::FragmentLength { len })
    }
}

/// A frame encoded for a transfer syntax ([`CodecRegistry::encode`]): what its fragments hold, and
/// what a data set has to say of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame {
    fragments: Vec<Vec<u8>>,
    native_len: u64,
    codestream_len: u64,
    description: PixelDescription,
    compression: Compression,
}

impl EncodedFrame {
    /// The fragments of the frame, in order, each of an even length. The library makes one for each
    /// frame, which every transfer syntax permits and the Extended Offset Table (7FE0,0001) asks
    /// for (PS3.3 §C.7.6.3.1.8).
    #[must_use]
    pub fn fragments(&self) -> &[Vec<u8>] {
        &self.fragments
    }

    /// The fragments, to put into an
    /// [`EncapsulatedPixelData`](crate::object::EncapsulatedPixelData).
    #[must_use]
    pub fn into_fragments(self) -> Vec<Vec<u8>> {
        self.fragments
    }

    /// The length of the encoded frame in bytes without the one that may pad it: what Extended
    /// Offset Table Lengths (7FE0,0002) has for the frame (PS3.3 §C.7.6.3).
    #[must_use]
    pub const fn codestream_len(&self) -> u64 {
        self.codestream_len
    }

    /// The description of the image as it is encoded, which the attributes of the data set have to
    /// match.
    #[must_use]
    pub const fn description(&self) -> &PixelDescription {
        &self.description
    }

    /// Whether the samples were kept, and by which method they were not.
    #[must_use]
    pub const fn compression(&self) -> &Compression {
        &self.compression
    }

    /// How many times longer the native frame is than the encoded one, without padding: the value
    /// for Lossy Image Compression Ratio (0028,2112) (PS3.3 §C.7.6.1.1.5.2). Below 1 if encoding
    /// made it longer.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "exact below 2^53 bytes, and a ratio is an estimate"
    )]
    pub fn ratio(&self) -> f64 {
        self.native_len as f64 / self.codestream_len as f64
    }
}

#[cfg(test)]
mod tests {
    use super::fragment_len;
    use crate::codecs::CodecError;

    /// Without the 4 GiB it takes to get there.
    // Covers: REQ-CODEC-0004
    #[test]
    fn a_fragment_holds_from_two_bytes_to_two_less_than_2_pow_32() {
        for len in [1, 2, 0xFFFF_FFFD, 0xFFFF_FFFE] {
            assert_eq!(fragment_len(len).unwrap(), len);
        }
        for len in [0, 0xFFFF_FFFF, 0x1_0000_0000, u64::MAX] {
            let error = fragment_len(len).unwrap_err();
            assert!(matches!(error, CodecError::FragmentLength { len: named } if named == len));
        }
    }
}
