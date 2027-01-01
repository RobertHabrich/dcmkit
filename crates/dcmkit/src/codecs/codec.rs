//! The interface of a codec: what a decoder and an encoder are given, and what they give back.

use std::borrow::Cow;
use std::fmt::Debug;

use crate::codecs::{CodecError, Contradiction, PhotometricInterpretation, PixelDescription};

/// Decodes the frames of one compressed transfer syntax, or of several. An application implements
/// it for a codec of its own and registers it
/// ([`CodecRegistry::with_decoder`](crate::codecs::CodecRegistry::with_decoder)).
///
/// The library does what is the same for every codec. For each frame it
/// 1. puts the fragments together to one codestream;
/// 2. calls [`header`](Self::header), compares what it states with the description of the data set,
///    and keeps each [`Contradiction`];
/// 3. works out how long the decoded frame will be, by the header where that states something and
///    by the data set otherwise, and refuses one over [`DecodeLimits::max_frame_len`];
/// 4. calls [`decode`](Self::decode);
/// 5. checks what comes back: that the frame has the Rows and Columns the header stated
///    ([`CodecError::SizeMismatch`]), that its description is one of native pixel data, and that the
///    bytes are as many as that asks for and within the limit;
/// 6. clears the bits of the last byte that no pixel is in.
///
/// A decoder of a format that can be lossless or lossy by its parameters says when a codestream was
/// lossy, with [`Decoded::with_loss`]; the library passes it on to
/// [`ImageFrame::loss`](crate::codecs::ImageFrame::loss) and the
/// [`Transcoder`](crate::codecs::Transcoder).
///
/// Decoding can change the samples, so what else the header stated is not compared with the frame.
/// Where the header states no size, that of the frame is taken as it is, also if it is not the data
/// set's: a format whose header does not tell the size cheaply may state none, and the codestream is
/// right then too. Only the codec can report that they differ then, with
/// [`Decoded::with_contradiction`].
///
/// # What a codec has to do
/// A codestream comes from a file or the network and can hold anything. A decoder never panics,
/// whatever it is given; it checks each length and count of the codestream before it allocates for
/// it. The limit is on the decoded frame. Memory that a decoder needs beside that is not counted, so
/// its documentation says how much it is at most, as a multiple of the decoded frame.
///
/// A codestream can end with a byte of padding, 0 in most formats, as a fragment has an even length
/// (PS3.5 Annex A.4).
///
/// The module documentation has an [example](crate::codecs#a-codec-of-your-own).
pub trait Decoder: Debug + Send + Sync {
    /// What `codestream`, that of one frame, says of the image in it. Read no more of it than that
    /// takes. A format without such a header gives [`CodestreamHeader::new`], which states nothing.
    ///
    /// # Errors
    /// [`CodecError::Malformed`] and [`CodecError::Unsupported`], if that shows already.
    fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError>;

    /// Decodes `codestream`, that of one frame, to a native one and the description that holds for
    /// it. Where the codestream and the description in `request` contradict each other, the
    /// codestream is right (PS3.5 §8.2.1); what it does not say is taken from the description.
    ///
    /// The bytes are those of a frame in native Pixel Data (PS3.5 §8.2): one cell of Bits
    /// Allocated after the other, in little-endian byte order.
    ///
    /// # Errors
    /// [`CodecError::Malformed`] and [`CodecError::Unsupported`], with an error of the codec's own
    /// in it, and [`CodecError::FrameTooLarge`] where the limit in `request` would be passed after
    /// all.
    fn decode(&self, codestream: &[u8], request: &DecodeRequest<'_>)
    -> Result<Decoded, CodecError>;
}

/// Encodes native frames for a compressed transfer syntax. An application implements it for a codec
/// of its own and registers it
/// ([`CodecRegistry::with_encoder`](crate::codecs::CodecRegistry::with_encoder)).
///
/// Settings, such as a quality, are fields of the type that implements this: register one with
/// other settings to encode with those.
///
/// The library checks the frame before and makes the fragment after
/// ([`CodecRegistry::encode`](crate::codecs::CodecRegistry::encode)).
pub trait Encoder: Debug + Send + Sync {
    /// Encodes `frame`, a native one as `description` says, to one codestream.
    ///
    /// `frame` has the [`frame_len`](PixelDescription::frame_len) of `description`, which is one
    /// native pixel data can have, and the bits of its last byte that no pixel is in are 0.
    ///
    /// # Errors
    /// [`CodecError::Unsupported`] for a frame the codec or its format cannot encode.
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError>;

    /// Whether the codestream keeps the bits of a cell that are not part of its sample: those of
    /// Bits Allocated (0028,0100) outside the Bits Stored (0028,0101) below and at High Bit
    /// (0028,0102). `false` unless an encoder says otherwise.
    ///
    /// They mean nothing (PS3.5 §8.1.1), but for an overlay that an old image has in them. So
    /// [`Transcoder`](crate::codecs::Transcoder) looks at them where they are dropped, to refuse an
    /// overlay and to report anything else.
    fn keeps_unused_bits(&self) -> bool {
        false
    }

    /// Whether this encoder changes samples, so that decoding what it makes gives another image than
    /// the one it was given (PS3.3 §C.7.6.1.1.5). Every encoder has to say it.
    ///
    /// It lets a caller ask before encoding anything whether a transfer syntax is a lossy target
    /// ([`CodecRegistry::is_lossy`](crate::codecs::CodecRegistry::is_lossy),
    /// [`Transcoder::adds_loss`](crate::codecs::Transcoder::adds_loss)), for instance to ask a user's
    /// consent. [`Transcoder`](crate::codecs::Transcoder) refuses such a target by it unless the caller
    /// allows a loss ([`with_lossy`](crate::codecs::Transcoder::with_lossy)). What an encoder returns
    /// with a frame ([`Encoded`]'s compression) stays what it goes by to mark a result as lossy. An
    /// encoder that says `false` here and returns a lossy frame all the same is at fault, and the frame
    /// is refused ([`CodecError::UndeclaredLoss`]). One that says `true` may return a lossless frame.
    fn is_lossy(&self) -> bool;
}

/// What the header of a codestream states of the image in it. `None` is what the codestream does
/// not say, by its format or in this case: the data set's attributes tell it then.
///
/// The library compares each with the attribute named here, and gives a [`Contradiction`] where
/// they differ. What the format implies without saying it, as that samples are unsigned in JPEG
/// (PS3.5 §8.2.1), is not stated here either.
///
/// # Examples
/// ```
/// use dcmkit::codecs::CodestreamHeader;
///
/// let header = CodestreamHeader::new().with_rows(480).with_columns(640);
/// assert_eq!((header.rows, header.columns), (Some(480), Some(640)));
/// assert_eq!(header.signed, None);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CodestreamHeader {
    /// The height of the image in pixels: Rows (0028,0010).
    pub rows: Option<u32>,
    /// The width of the image in pixels: Columns (0028,0011).
    pub columns: Option<u32>,
    /// The number of components: Samples per Pixel (0028,0002).
    pub samples_per_pixel: Option<u16>,
    /// The precision of the samples: Bits Stored (0028,0101).
    pub bits_per_sample: Option<u16>,
    /// Whether the samples are two's complement integers: Pixel Representation (0028,0103).
    pub signed: Option<bool>,
    /// What the samples mean: Photometric Interpretation (0028,0004), of the compressed image.
    pub photometric_interpretation: Option<PhotometricInterpretation>,
}

impl CodestreamHeader {
    /// A header that states nothing.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rows: None,
            columns: None,
            samples_per_pixel: None,
            bits_per_sample: None,
            signed: None,
            photometric_interpretation: None,
        }
    }

    /// This header stating the height of the image.
    #[must_use]
    pub const fn with_rows(mut self, rows: u32) -> Self {
        self.rows = Some(rows);
        self
    }

    /// This header stating the width of the image.
    #[must_use]
    pub const fn with_columns(mut self, columns: u32) -> Self {
        self.columns = Some(columns);
        self
    }

    /// This header stating the number of components.
    #[must_use]
    pub const fn with_samples_per_pixel(mut self, samples_per_pixel: u16) -> Self {
        self.samples_per_pixel = Some(samples_per_pixel);
        self
    }

    /// This header stating the precision of the samples.
    #[must_use]
    pub const fn with_bits_per_sample(mut self, bits_per_sample: u16) -> Self {
        self.bits_per_sample = Some(bits_per_sample);
        self
    }

    /// This header stating whether the samples are signed.
    #[must_use]
    pub const fn with_signed(mut self, signed: bool) -> Self {
        self.signed = Some(signed);
        self
    }

    /// This header stating what the samples mean.
    #[must_use]
    pub fn with_photometric_interpretation(
        mut self,
        photometric_interpretation: PhotometricInterpretation,
    ) -> Self {
        self.photometric_interpretation = Some(photometric_interpretation);
        self
    }
}

/// What a [`Decoder`] is given beside the codestream. The library makes one for each frame; make
/// one yourself to test a decoder.
#[derive(Debug, Clone, Copy)]
pub struct DecodeRequest<'r> {
    description: &'r PixelDescription,
    transfer_syntax_uid: &'r str,
    limits: DecodeLimits,
}

impl<'r> DecodeRequest<'r> {
    /// A request for a frame that the data set describes as `description`, in the transfer syntax
    /// `transfer_syntax_uid`, with the default limits.
    #[must_use]
    pub const fn new(description: &'r PixelDescription, transfer_syntax_uid: &'r str) -> Self {
        Self {
            description,
            transfer_syntax_uid,
            limits: DecodeLimits::new(),
        }
    }

    /// This request with other limits.
    #[must_use]
    pub const fn with_limits(mut self, limits: DecodeLimits) -> Self {
        self.limits = limits;
        self
    }

    /// The description of the image by the attributes of its data set.
    #[must_use]
    pub const fn description(&self) -> &'r PixelDescription {
        self.description
    }

    /// The transfer syntax UID, without padding, for a codec registered for several.
    #[must_use]
    pub const fn transfer_syntax_uid(&self) -> &'r str {
        self.transfer_syntax_uid
    }

    /// What decoding may take.
    #[must_use]
    pub const fn limits(&self) -> DecodeLimits {
        self.limits
    }
}

/// Bounds on what decoding a frame may take, so that a small hostile codestream that claims a huge
/// image fails with a typed error instead of exhausting memory.
///
/// They are about decoding: native pixel data, of which a frame is never larger than the value it
/// is in, is not subject to them.
///
/// # Examples
/// ```
/// use dcmkit::codecs::DecodeLimits;
///
/// // A service that shows small images only.
/// let limits = DecodeLimits::new().with_max_frame_len(16 * 1024 * 1024);
/// assert_eq!(limits.max_frame_len, 16 * 1024 * 1024);
/// assert_eq!(DecodeLimits::default().max_frame_len, DecodeLimits::DEFAULT_MAX_FRAME_LEN);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DecodeLimits {
    /// The most bytes one decoded frame may have; past it, decoding fails with
    /// [`CodecError::FrameTooLarge`]. The library works out the length from the header of the
    /// codestream and the data set, and refuses the frame before anything is allocated for it. A
    /// codec whose frame turns out longer than that has to check the limit itself before it
    /// allocates; if it does not, the library refuses the frame afterwards. Memory a codec needs
    /// beside the frame is not counted; its documentation says how much that is.
    ///
    /// It bounds the compressed frame too, which can be somewhat larger than the decoded one: at
    /// twice this and 1 MiB more, its fragments are neither read nor put together.
    ///
    /// Default: [`DecodeLimits::DEFAULT_MAX_FRAME_LEN`].
    pub max_frame_len: usize,
}

impl DecodeLimits {
    /// The default [`max_frame_len`](DecodeLimits::max_frame_len): 256 MiB, enough for a color
    /// image of 9000 by 9000 pixels, 8 bits each sample.
    pub const DEFAULT_MAX_FRAME_LEN: usize = 256 * 1024 * 1024;

    /// The defaults, usable in a `const` context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_frame_len: Self::DEFAULT_MAX_FRAME_LEN,
        }
    }

    /// These limits with `max_frame_len` bytes as the most a decoded frame may have.
    #[must_use]
    pub const fn with_max_frame_len(mut self, max_frame_len: usize) -> Self {
        self.max_frame_len = max_frame_len;
        self
    }

    /// Checks the length of a decoded frame.
    pub(super) fn check_frame(self, needed: u64) -> Result<(), CodecError> {
        // `usize` is at most 64 bits on every target Rust supports.
        check(
            needed,
            u64::try_from(self.max_frame_len).unwrap_or(u64::MAX),
        )
    }

    /// Checks the length of a compressed frame. Samples that do not compress take more than they
    /// did, in a poorly chosen Huffman code up to about twice as much, and metadata such as an ICC
    /// profile comes on top.
    pub(super) fn check_codestream(self, needed: u64) -> Result<(), CodecError> {
        const METADATA: u64 = 1024 * 1024;
        let frame = u64::try_from(self.max_frame_len).unwrap_or(u64::MAX);
        check(needed, frame.saturating_mul(2).saturating_add(METADATA))
    }
}

fn check(needed: u64, limit: u64) -> Result<(), CodecError> {
    if needed > limit {
        return Err(CodecError::FrameTooLarge { needed, limit });
    }
    Ok(())
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self::new()
    }
}

/// A frame as a [`Decoder`] returns it: its native bytes, and the description that holds for them.
///
/// Where decoding changes nothing about the image, the description is that of the
/// [`DecodeRequest`]. Otherwise it is made from that with the `with_*` functions of
/// [`PixelDescription`], as for a codestream of another size, or one whose color transformation was
/// undone.
///
/// # A loss
/// A codestream can be compressed with a loss, as one of a format that is lossless or lossy by its
/// parameters, such as JPEG-LS with a NEAR above 0. The transfer syntax does not say it then, and the
/// data set may not either. A decoder that sees it says so with [`with_loss`](Self::with_loss). The
/// [`Transcoder`](crate::codecs::Transcoder) treats the image as it does one of JPEG Baseline: it
/// says in the result that it was compressed with a loss, if it does not (PS3.3 §C.7.6.1.1.5).
///
/// ```
/// use dcmkit::codecs::{Decoded, PixelDescription};
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::Dataset;
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[1])?;
/// image.set_u16s(tags::COLUMNS, &[2])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let description = PixelDescription::of(&image)?;
///
/// let frame = Decoded::new(vec![1, 2], description);
/// assert_eq!(frame.loss(), None);
/// let frame = frame.with_loss("ISO_14495_1");
/// assert_eq!(frame.loss(), Some("ISO_14495_1"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    data: Vec<u8>,
    description: PixelDescription,
    contradictions: Vec<Contradiction>,
    loss: Option<Cow<'static, str>>,
}

impl Decoded {
    /// The frame `data`, a native one as `description` says.
    #[must_use]
    pub const fn new(data: Vec<u8>, description: PixelDescription) -> Self {
        Self {
            data,
            description,
            contradictions: Vec::new(),
            loss: None,
        }
    }

    /// This frame, said to be decoded from a codestream that was compressed with a loss, by
    /// `method`: a Defined Term of Lossy Image Compression Method (0028,2114) (PS3.3
    /// §C.7.6.1.1.5.1), such as `ISO_14495_1`, or a term of the codec's own. A term is of at most 16
    /// characters of the Code String repertoire: upper case letters, digits, space and `_` (PS3.5
    /// Table 6.2-1); a longer one, or one with others, is an error of the
    /// [`Transcoder`](crate::codecs::Transcoder) where it needs to write it
    /// ([`ImageTranscodeError::LossyMethod`](crate::codecs::ImageTranscodeError::LossyMethod)).
    ///
    /// Without it, the decoder says nothing of a loss, and the transfer syntax alone tells whether
    /// there was one.
    #[must_use]
    pub fn with_loss(mut self, method: impl Into<Cow<'static, str>>) -> Self {
        self.loss = Some(method.into());
        self
    }

    /// This frame with a contradiction that the codec found while decoding. Those between the
    /// [`CodestreamHeader`] and the data set are found by the library and not repeated here.
    #[must_use]
    pub fn with_contradiction(mut self, contradiction: Contradiction) -> Self {
        self.contradictions.push(contradiction);
        self
    }

    /// The native bytes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The description that holds for them.
    #[must_use]
    pub const fn description(&self) -> &PixelDescription {
        &self.description
    }

    /// What the codec found while decoding.
    #[must_use]
    pub fn contradictions(&self) -> &[Contradiction] {
        &self.contradictions
    }

    /// The method of the loss that the codestream was compressed with, if the decoder said that it
    /// was ([`with_loss`](Self::with_loss)).
    #[must_use]
    pub fn loss(&self) -> Option<&str> {
        self.loss.as_deref()
    }

    /// The method of the loss, which is left to the caller.
    pub(super) fn take_loss(&mut self) -> Option<Cow<'static, str>> {
        self.loss.take()
    }

    /// The bytes, the description and the contradictions.
    pub(super) fn into_parts(self) -> (Vec<u8>, PixelDescription, Vec<Contradiction>) {
        (self.data, self.description, self.contradictions)
    }
}

/// A frame as an [`Encoder`] returns it: one codestream, the description of the image in it, and
/// whether the samples are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    codestream: Vec<u8>,
    description: PixelDescription,
    compression: Compression,
}

impl Encoded {
    /// The frame `codestream`, without padding.
    ///
    /// `description` is what the attributes of a data set have to say of the compressed image: that
    /// of the native frame, unless encoding changed something, as the Photometric Interpretation
    /// (0028,0004) by a color transformation (PS3.5 §8.2).
    #[must_use]
    pub const fn new(
        codestream: Vec<u8>,
        description: PixelDescription,
        compression: Compression,
    ) -> Self {
        Self {
            codestream,
            description,
            compression,
        }
    }

    /// The codestream, without padding.
    #[must_use]
    pub fn codestream(&self) -> &[u8] {
        &self.codestream
    }

    /// The description of the compressed image.
    #[must_use]
    pub const fn description(&self) -> &PixelDescription {
        &self.description
    }

    /// Whether the samples are kept.
    #[must_use]
    pub const fn compression(&self) -> &Compression {
        &self.compression
    }

    /// The codestream, the description and the compression.
    pub(super) fn into_parts(self) -> (Vec<u8>, PixelDescription, Compression) {
        (self.codestream, self.description, self.compression)
    }
}

/// Whether encoding a frame changed its samples (PS3.3 §C.7.6.1.1.5).
///
/// # Examples
/// ```
/// use dcmkit::codecs::Compression;
///
/// let jpeg_baseline = Compression::Lossy { method: "ISO_10918_1".into() };
/// assert_ne!(jpeg_baseline, Compression::Lossless);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Compression {
    /// Decoding gives back every sample.
    Lossless,
    /// Decoding gives samples close to those encoded.
    Lossy {
        /// The value for Lossy Image Compression Method (0028,2114): one of its Defined Terms
        /// (PS3.3 §C.7.6.1.1.5.1), such as `ISO_10918_1` for JPEG, or a term of the codec's own.
        method: Cow<'static, str>,
    },
}
