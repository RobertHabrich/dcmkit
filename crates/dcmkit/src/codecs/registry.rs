//! The codecs by transfer syntax, and encoding a frame with them.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::codecs::decode::{check_native, len};
use crate::codecs::native::clear_unused_bits;
use crate::codecs::start::STARTS;
use crate::codecs::{
    CodecError, Compression, Decoder, DeflatedImageFrame, EncapsulatedUncompressed, Encoder,
    Jpeg2000Decoder, Jpeg2000Encoder, JpegBaselineEncoder, JpegDecoder, JpegLosslessEncoder,
    JpegLsDecoder, JpegLsEncoder, PixelDescription, RleLossless,
};
use crate::dictionary::uids;

/// The codecs by the transfer syntax they are for: those of the library, and an application's own.
/// And how a codestream of the transfer syntax starts, which is known of some without a codec.
///
/// It is cheap to clone. The library has these:
///
/// | Transfer syntax | Decoder | Encoder | Start of a codestream |
/// |---|---|---|---|
/// | Encapsulated Uncompressed Explicit VR Little Endian, `1.2.840.10008.1.2.1.98` | [`EncapsulatedUncompressed`] | [`EncapsulatedUncompressed`] | not needed |
/// | Deflated Image Frame Compression, `1.2.840.10008.1.2.8.1` | [`DeflatedImageFrame`] | none | not needed |
/// | RLE Lossless, `1.2.840.10008.1.2.5` | [`RleLossless`] | [`RleLossless`] | not needed |
/// | JPEG Baseline (Process 1), `1.2.840.10008.1.2.4.50` | [`JpegDecoder`] | [`JpegBaselineEncoder`] | SOI (`FF D8`) and the `FF` of the next marker |
/// | JPEG Extended (Process 2 and 4), `1.2.840.10008.1.2.4.51` | [`JpegDecoder`] | none | SOI (`FF D8`) and the `FF` of the next marker |
/// | JPEG Lossless (Process 14), `1.2.840.10008.1.2.4.57` | [`JpegDecoder`] | [`JpegLosslessEncoder`], with selection value 1 | SOI (`FF D8`) and the `FF` of the next marker |
/// | JPEG Lossless SV1 (Process 14, Selection Value 1), `1.2.840.10008.1.2.4.70` | [`JpegDecoder`] | [`JpegLosslessEncoder`] | SOI (`FF D8`) and the `FF` of the next marker |
/// | JPEG-LS Lossless, `1.2.840.10008.1.2.4.80` | [`JpegLsDecoder`] | [`JpegLsEncoder`] | SOI (`FF D8`) and the `FF` of the next marker |
/// | JPEG-LS Near-Lossless, `1.2.840.10008.1.2.4.81` | [`JpegLsDecoder`] | none | SOI (`FF D8`) and the `FF` of the next marker |
/// | JPEG 2000 Lossless Only, `1.2.840.10008.1.2.4.90` | [`Jpeg2000Decoder`] | [`Jpeg2000Encoder`] | SOC and SIZ (`FF 4F FF 51`), or the signature of a JP2 file |
/// | JPEG 2000, `1.2.840.10008.1.2.4.91` | [`Jpeg2000Decoder`] | none | SOC and SIZ (`FF 4F FF 51`), or the signature of a JP2 file |
/// | JPEG XL Lossless, `1.2.840.10008.1.2.4.110` | `JpegXlDecoder`, with the feature `jpeg-xl` | none | not needed |
/// | JPEG XL JPEG Recompression, `1.2.840.10008.1.2.4.111` | `JpegXlDecoder`, with the feature `jpeg-xl` | none | not needed |
/// | JPEG XL, `1.2.840.10008.1.2.4.112` | `JpegXlDecoder`, with the feature `jpeg-xl` | none | not needed |
/// | HTJ2K Lossless Only, `1.2.840.10008.1.2.4.201` | none | none | SOC and SIZ (`FF 4F FF 51`), or the signature of a JP2 file |
/// | HTJ2K Lossless Only, RPCL, `1.2.840.10008.1.2.4.202` | none | none | SOC and SIZ (`FF 4F FF 51`), or the signature of a JP2 file |
/// | HTJ2K, `1.2.840.10008.1.2.4.203` | none | none | SOC and SIZ (`FF 4F FF 51`), or the signature of a JP2 file |
///
/// Without the feature `jpeg-xl` of `dcmkit`, a frame of JPEG XL is [`CodecError::NoDecoder`], which names
/// the feature.
///
/// The start tells the frames apart where neither an offset table nor the number of fragments does:
/// see [`ImageFrames`](crate::codecs::ImageFrames#where-the-compressed-frames-start). It is not
/// needed where the standard has one fragment for each frame. HTJ2K has that rule too (PS3.5 Annex
/// A.4.4); its frames are found in several fragments all the same. The standard does not permit a
/// JP2 file around a JPEG 2000 codestream either, but there are such images.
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

/// The transfer syntaxes of JPEG XL, whose decoder is behind a feature.
const JPEG_XL: [&str; 3] = [
    uids::JPEGXL_LOSSLESS,
    uids::JPEGXLJPEG_RECOMPRESSION,
    uids::JPEGXL,
];

#[derive(Debug, Clone, Default)]
struct Codecs {
    decoders: HashMap<String, Arc<dyn Decoder>>,
    encoders: HashMap<String, Arc<dyn Encoder>>,
    starts: HashMap<String, CodestreamStart>,
}

/// Whether a codestream starts with these bytes, the first ones of a fragment.
#[derive(Clone)]
struct CodestreamStart(Arc<IsStart>);

pub(super) type IsStart = dyn Fn(&[u8]) -> bool + Send + Sync;

impl fmt::Debug for CodestreamStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodestreamStart").finish_non_exhaustive()
    }
}

/// `uid` without the padding of its value, as [`TransferSyntax::from_uid`] takes it.
///
/// [`TransferSyntax::from_uid`]: crate::encoding::TransferSyntax::from_uid
pub(super) fn unpadded(uid: &str) -> &str {
    uid.trim_end_matches(['\0', ' '])
}

impl CodecRegistry {
    /// How many bytes of a fragment the function given to
    /// [`with_codestream_start`](Self::with_codestream_start) gets, if there are as many.
    pub const CODESTREAM_START_LEN: usize = 32;

    /// The codecs of the library, and the starts of codestreams it knows.
    #[must_use]
    pub fn new() -> Self {
        let none = Self {
            codecs: Arc::default(),
        };
        let none = STARTS.into_iter().fold(none, |codecs, (uid, is_start)| {
            codecs.with_codestream_start(uid, is_start)
        });
        let uncompressed = uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
        let codecs = none
            .with_decoder(uncompressed, EncapsulatedUncompressed::new())
            .with_encoder(uncompressed, EncapsulatedUncompressed::new())
            .with_decoder(
                uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
                DeflatedImageFrame::new(),
            )
            .with_decoder(uids::RLE_LOSSLESS, RleLossless::new())
            .with_encoder(uids::RLE_LOSSLESS, RleLossless::new())
            .with_decoder(uids::JPEG_BASELINE8_BIT, JpegDecoder::new())
            .with_encoder(uids::JPEG_BASELINE8_BIT, JpegBaselineEncoder::new())
            .with_decoder(uids::JPEG_EXTENDED12_BIT, JpegDecoder::new())
            .with_decoder(uids::JPEG_LOSSLESS, JpegDecoder::new())
            .with_encoder(uids::JPEG_LOSSLESS, JpegLosslessEncoder::new())
            .with_decoder(uids::JPEG_LOSSLESS_SV1, JpegDecoder::new())
            .with_encoder(uids::JPEG_LOSSLESS_SV1, JpegLosslessEncoder::new())
            .with_decoder(uids::JPEGLS_LOSSLESS, JpegLsDecoder::new())
            .with_encoder(uids::JPEGLS_LOSSLESS, JpegLsEncoder::new())
            .with_decoder(uids::JPEGLS_NEAR_LOSSLESS, JpegLsDecoder::new())
            .with_decoder(uids::JPEG2000_LOSSLESS, Jpeg2000Decoder::new())
            .with_encoder(uids::JPEG2000_LOSSLESS, Jpeg2000Encoder::new())
            .with_decoder(uids::JPEG2000, Jpeg2000Decoder::new());
        #[cfg(feature = "jpeg-xl")]
        let codecs = JPEG_XL.into_iter().fold(codecs, |codecs, uid| {
            codecs.with_decoder(uid, crate::codecs::JpegXlDecoder::new())
        });
        codecs
    }

    /// These codecs with `decoder` for the transfer syntax `uid`, in place of the one there is. `uid` is a UID as text or a
    /// [`TransferSyntax`](crate::encoding::TransferSyntax), as [`ImageFrames::of`](crate::codecs::ImageFrames::of)
    /// takes it.
    #[must_use]
    pub fn with_decoder(self, uid: impl AsRef<str>, decoder: impl Decoder + 'static) -> Self {
        self.decoder_for(uid.as_ref(), Arc::new(decoder))
    }

    fn decoder_for(mut self, uid: &str, decoder: Arc<dyn Decoder>) -> Self {
        Arc::make_mut(&mut self.codecs)
            .decoders
            .insert(unpadded(uid).to_owned(), decoder);
        self
    }

    /// These codecs with `encoder` for the transfer syntax `uid`, in place of the one there is. `uid` is a UID as text or a
    /// [`TransferSyntax`](crate::encoding::TransferSyntax), as [`ImageFrames::of`](crate::codecs::ImageFrames::of)
    /// takes it.
    #[must_use]
    pub fn with_encoder(self, uid: impl AsRef<str>, encoder: impl Encoder + 'static) -> Self {
        self.encoder_for(uid.as_ref(), Arc::new(encoder))
    }

    fn encoder_for(mut self, uid: &str, encoder: Arc<dyn Encoder>) -> Self {
        Arc::make_mut(&mut self.codecs)
            .encoders
            .insert(unpadded(uid).to_owned(), encoder);
        self
    }

    /// These codecs with `is_start` to tell where a codestream of the transfer syntax `uid` starts,
    /// in place of what there is. A decoder for `uid` is not needed, and replacing one leaves this
    /// as it is.
    ///
    /// `is_start` gets the first [`CODESTREAM_START_LEN`](Self::CODESTREAM_START_LEN) bytes of a
    /// fragment, all of a shorter one, and says whether a codestream starts with them.
    /// [`ImageFrames`](crate::codecs::ImageFrames#where-the-compressed-frames-start) asks it about
    /// each fragment where nothing else tells the frames apart. The bytes are untrusted. What it
    /// looks for should be long enough that a fragment within a frame does not begin with it by
    /// chance, as one yes too many makes the frames an error.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, ImageFrames};
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{DataElement, EncapsulatedPixelData};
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
    /// // A UID of your own, for a transfer syntax whose codestreams all start with "RUNS".
    /// let syntax = "1.2.826.0.1.3680043.9.9999.7";
    /// let codecs = CodecRegistry::new()
    ///     .with_codestream_start(syntax, |start: &[u8]| start.starts_with(b"RUNS"));
    ///
    /// // `image` is a data set with the attributes of an image. Two frames in three fragments:
    /// image.set_integers(tags::NUMBER_OF_FRAMES, &[2])?;
    /// let fragments = [&b"RUNS12"[..], b"3456", b"RUNS78"];
    /// let pixels = EncapsulatedPixelData::new(vec![], fragments);
    /// image.insert(DataElement::encapsulated_pixel_data(pixels));
    ///
    /// let frames = ImageFrames::of(&image, syntax, &codecs)?;
    /// assert_eq!(*frames.compressed(0)?, *b"RUNS123456");
    /// assert_eq!(*frames.compressed(1)?, *b"RUNS78");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn with_codestream_start(
        self,
        uid: impl AsRef<str>,
        is_start: impl Fn(&[u8]) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.start_for(uid.as_ref(), CodestreamStart(Arc::new(is_start)))
    }

    fn start_for(mut self, uid: &str, start: CodestreamStart) -> Self {
        Arc::make_mut(&mut self.codecs)
            .starts
            .insert(unpadded(uid).to_owned(), start);
        self
    }

    /// What tells whether a codestream of the transfer syntax `uid` starts with some bytes, if
    /// anything does.
    pub(super) fn codestream_start(&self, uid: &str) -> Option<&IsStart> {
        self.codecs.starts.get(unpadded(uid)).map(|start| &*start.0)
    }

    /// The decoder for the transfer syntax `uid`.
    pub(super) fn decoder(&self, uid: &str) -> Option<Arc<dyn Decoder>> {
        self.codecs.decoders.get(unpadded(uid)).cloned()
    }

    /// The error for a transfer syntax `uid` that has no decoder here.
    pub(super) fn no_decoder(uid: &str) -> CodecError {
        let uid = unpadded(uid);
        let is_off = cfg!(not(feature = "jpeg-xl")) && JPEG_XL.contains(&uid);
        CodecError::NoDecoder {
            uid: uid.to_owned(),
            feature: is_off.then_some("jpeg-xl"),
        }
    }

    /// The encoder for the transfer syntax `uid`.
    pub(super) fn encoder(&self, uid: &str) -> Option<Arc<dyn Encoder>> {
        self.codecs.encoders.get(unpadded(uid)).cloned()
    }

    /// Whether the encoder for the transfer syntax `uid` is lossy ([`Encoder::is_lossy`]), so that
    /// converting an image to it can change samples: `Some(true)` for JPEG Baseline, `Some(false)`
    /// for RLE Lossless. `None` where there is no encoder, and so no conversion to it.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::CodecRegistry;
    /// use dcmkit::dictionary::uids;
    ///
    /// let codecs = CodecRegistry::new();
    /// assert_eq!(codecs.is_lossy(uids::JPEG_BASELINE8_BIT), Some(true));
    /// assert_eq!(codecs.is_lossy(uids::RLE_LOSSLESS), Some(false));
    /// assert_eq!(codecs.is_lossy(uids::JPEG2000), None, "no encoder");
    /// ```
    #[must_use]
    pub fn is_lossy(&self, uid: impl AsRef<str>) -> Option<bool> {
        self.is_lossy_uid(uid.as_ref())
    }

    fn is_lossy_uid(&self, uid: &str) -> Option<bool> {
        self.codecs
            .encoders
            .get(unpadded(uid))
            .map(|encoder| encoder.is_lossy())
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
    /// - [`CodecError::UndeclaredLoss`] if the encoder returned a frame compressed with a loss, and
    ///   says that it is lossless ([`Encoder::is_lossy`]);
    /// - [`CodecError::FragmentLength`] if what the encoder returned does not fit a fragment.
    pub fn encode(
        &self,
        uid: impl AsRef<str>,
        frame: &[u8],
        description: &PixelDescription,
    ) -> Result<EncodedFrame, CodecError> {
        self.encode_for(uid.as_ref(), frame, description)
    }

    fn encode_for(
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
        if let Compression::Lossy { method } = &compression
            && !encoder.is_lossy()
        {
            return Err(CodecError::UndeclaredLoss {
                method: method.clone().into_owned(),
            });
        }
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
