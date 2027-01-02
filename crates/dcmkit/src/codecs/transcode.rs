//! Converting a file or a data set to another transfer syntax, compressed or not (PS3.5 §8.2, Annex
//! A.4; PS3.3 §C.7.6.1.1.5).

use std::io::{self, Read, Seek};

use crate::codecs::{CodecRegistry, Compression, DecodeLimits};
use crate::core::{Uid, UidGenError, UidGenerator};
use crate::dictionary::tags;
use crate::encoding::TransferSyntax;
use crate::object::{DataElement, Dataset, DicomFile, FileMeta, TagPath, Value};
use crate::parser::transcode::{self as transcoding, transcode, transcode_dataset};
use crate::parser::{TranscodeError, WriteError, WriteOptions, WriteWarning, Written};

mod attributes;
mod budget;
mod cells;
mod derivation;
mod error;
mod images;
mod issues;
mod tables;
mod view;

use attributes::{describe, set_encapsulated, set_native};
use derivation::{Loss, Original};
pub(super) use derivation::{is_marked, method_of, state_loss};
pub use error::{ImageTranscodeError, TranscodeIssue};
use images::Work;
pub(super) use images::ratio;
use view::{PixelData, view};

/// Converts a file, or a bare data set, from any transfer syntax whose images the library or a codec
/// of yours decodes to any it writes: the uncompressed ones, and the compressed ones that have an
/// encoder in the [`CodecRegistry`].
///
/// Every element is kept, at any depth, but the Pixel Data (7FE0,0010) and the attributes that
/// describe how it is encoded, which are corrected to what it is now. The rest of a conversion, such
/// as the VRs of a data set from Implicit VR, is that of [`transcode`](crate::parser::transcode),
/// which this calls for two uncompressed transfer syntaxes.
///
/// # Which transfer syntax
/// - **Any to an uncompressed one** decodes the image. The frames follow each other without a gap, also
///   those of 1-bit pixels.
/// - **Any to a compressed one** decodes the image if it is compressed, and encodes each frame to one
///   fragment, with the encoder that the registry has: register one with other settings, such as
///   another quality, to use those. The Basic Offset Table is filled. The Extended Offset Table
///   (7FE0,0001) takes its place only where an offset does not fit 32 bits.
/// - **The one it has.** The compressed frames stay byte for byte, and the attributes stay as they are;
///   no codec is needed. So converting from JPEG Baseline to JPEG Baseline loses nothing. To compress
///   again with another quality, convert to an uncompressed transfer syntax first.
///
/// # What the target cannot hold
/// That is an error with the frame it is about ([`ImageTranscodeError::Encode`]), and there is no
/// result: no sample is changed so that it fits. There is one exception, in which nothing is lost:
/// native `YBR_FULL_422`, which RLE, JPEG Lossless, JPEG-LS and JPEG 2000 without a loss cannot hold, is
/// written as `YBR_FULL`, with each chrominance value for both of the pixels it belongs to
/// ([`TranscodeIssue::ChrominanceRepeated`]).
///
/// The bits of a cell outside Bits Stored (0028,0101) mean nothing (PS3.5 §8.1.1), and an encoder may
/// drop them ([`Encoder::keeps_unused_bits`](crate::codecs::Encoder::keeps_unused_bits)); something
/// else in them than 0 or the repeated sign is reported ([`TranscodeIssue::UnusedBitsDropped`]). Old
/// images can have an overlay there (PS3.3 §C.9.2). It is not moved to Overlay Data (60xx,3000):
/// where the encoder would drop or misplace it, that is an error
/// ([`ImageTranscodeError::Overlay`]).
///
/// The colors are not converted either. A JPEG image in `YBR_FULL_422` decodes to `YBR_FULL`, and is
/// written as that. `RGB` in JPEG 2000 says `YBR_RCT`, as a part of how the image is encoded (PS3.5 §8.2.4),
/// and is `RGB` again once it is decoded.
///
/// # Planar Configuration
/// The attribute says how the samples of the image that is written are stored, and an encoder says it
/// (PS3.3 §C.7.6.3.1.3). The one place where the standard asks for the one that the image would not have
/// is an ultrasound image of `YBR_FULL`: under RLE Lossless it is color by plane, Planar Configuration 1
/// (PS3.3 Table C.8-23, §C.8.5.6.1.16), and the transcoder separates the samples into planes before it
/// encodes them. Whether an image is an ultrasound one is decided as the validator's rule `V0404` does:
/// its SOP Class, that of the data set or else the Media Storage SOP Class of the File Meta
/// Information, has an IOD with the US Image Module (PS3.3 §C.8.5.6), and it has more than one sample
/// per pixel. Under JPEG Lossless, JPEG-LS Lossless and JPEG 2000 the Planar Configuration is 0, as that table
/// asks of them. Any other image keeps the order it has where the target allows it (PS3.5 Table 8.2.2-1).
///
/// # A compressed image and its attributes
/// Where a compressed frame says something else than the attributes, the frame is right (PS3.5 §8.2.1).
/// The attributes are corrected to it, and it is reported ([`TranscodeIssue::Contradiction`]). Frames
/// that differ from each other are an error, since one data set can say only one thing of them.
///
/// Correcting them can change the sign of the samples only with a codec of your own. It is an error
/// then if the data set has an attribute whose values depend on the sign, such as Smallest Image Pixel
/// Value (0028,0106).
///
/// # A lossy result
/// There is one only if you allow it, with [`with_lossy`](Self::with_lossy). Otherwise converting to a
/// transfer syntax whose encoder is lossy, JPEG Baseline of those the library encodes, is an error
/// ([`ImageTranscodeError::LossyNotAllowed`]), from a source that is lossy already too. To the transfer
/// syntax the image has, and to a lossless or an uncompressed one, nothing needs to be allowed.
/// [`adds_loss`](Self::adds_loss) tells beforehand which it is.
///
/// A lossy result is another image than the one it was made from, and says so (PS3.3 §C.7.6.1.1.5):
/// - Lossy Image Compression (0028,2110) is 01. The ratio and the method of this compression are
///   appended to Lossy Image Compression Ratio (0028,2112) and Method (0028,2114), at the same place in
///   both;
/// - Value 1 of Image Type (0008,0008) is `DERIVED`;
/// - it has a new SOP Instance UID, in the File Meta Information too, unless [`LossyUid`] says
///   otherwise. [`Transcoded::sop_instance_uid`] gives it;
/// - Derivation Description (0008,2111) and Derivation Code Sequence (0008,9215) say what was done, and
///   an item of Source Image Sequence (0008,2112) names the original, after what was in them.
///
/// The result of a lossless compression, or of none, is the same image and keeps its UID. Lossy Image
/// Compression that is 01 stays 01. Where the source is in JPEG Baseline or JPEG Extended, which always
/// lose something, and does not say so, it is set to 01 when the transfer syntax changes, as nothing
/// else would tell later ([`TranscodeIssue::LossNotStated`]). So it does where a decoder reports a loss
/// of the frames it decodes ([`Decoded::with_loss`](crate::codecs::Decoded::with_loss)), which is how a
/// source in JPEG-LS with a parameter NEAR above 0 is caught, and one in JPEG 2000 with the irreversible
/// wavelet transformation (the method is then `ISO_15444_1`), and one in JPEG XL that is in the color space
/// XYB (`ISO_18181_1`) or was made from a JPEG file (`ISO_10918_1`, always so in JPEG XL JPEG
/// Recompression); the method is that of the first frame
/// that has one, and one frame is enough. Frames that are not decoded, since the transfer syntax stays
/// the same, are not looked at. A source in JPEG 2000 with the reversible transformation only is left as
/// it is, as it can be without a loss. So is one that may have been cut short to a target size: a
/// reversible codestream does not say so, and a missing part is only a hint, so its decoder reports none
/// and the loss is not noticed.
///
/// A multi-frame image with functional groups has attributes for the derivation of each frame, such as
/// Frame Type (0008,9007) and Derivation Image Sequence (0008,9124). They stay as they are.
///
/// A data set without a SOP Instance UID, as a bare one can be, gets none, and names no original. One
/// without a SOP Class UID gets a new instance UID, but does not name the original, as that takes both.
///
/// # Images in items
/// Icons and other Pixel Data in the items of a sequence, private ones too, stay as they are if they
/// are native, which every transfer syntax permits (PS3.5 Annex A.4). Compressed ones are in the
/// transfer syntax of the file, so they are decoded to native ones when it changes, and the attributes
/// of the item corrected. Nothing in an item is ever compressed, and a data set says nothing of a loss
/// in its icon.
///
/// # Memory
/// Frames are decoded and encoded one at a time, each within [`DecodeLimits`]
/// ([`with_decode_limits`](Self::with_decode_limits)). All Pixel Data that is made for the result
/// together is within [`with_max_pixel_data_len`](Self::with_max_pixel_data_len), 2 GiB unless you say
/// otherwise: the native value of the image and of those in items, and for each compressed frame its
/// bytes and 72 more, for its place in the lists and offset tables, which are most of what a tiny frame
/// takes. That is checked by the attributes before a frame is decoded, and as the frames are.
///
/// The result is written from it, so that up to twice as much is in use, and with a deflated target the
/// deflated data set and what it takes to grow on top. Not counted are the frame at hand, the other
/// elements, Pixel Data that is not converted, and what the source and the places of its frames take.
///
/// To convert a file without having its Pixel Data in memory, read it with
/// [`ReadOptions::with_defer_values_above`](crate::parser::ReadOptions::with_defer_values_above) and
/// use [`transcode_from`](Self::transcode_from).
///
/// # Examples
/// To RLE Lossless and back:
/// ```
/// use dcmkit::codecs::Transcoder;
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::parser::read_file;
/// # use dcmkit::core::Vr;
/// # use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// # use dcmkit::parser::{WriteOptions, write_file};
/// # let mut image = Dataset::new();
/// # image.set_str(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)?;
/// # image.set_str(tags::SOP_INSTANCE_UID, "2.25.699")?;
/// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// # image.set_u16s(tags::ROWS, &[16])?;
/// # image.set_u16s(tags::COLUMNS, &[16])?;
/// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// # image.set_u16s(tags::BITS_STORED, &[8])?;
/// # image.set_u16s(tags::HIGH_BIT, &[7])?;
/// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// # image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![42; 256]));
/// # let explicit = TransferSyntax::ExplicitVrLittleEndian;
/// # let file = DicomFile::new(FileMeta::default(), image);
/// # let bytes = write_file(&file, explicit, WriteOptions::new())?.bytes;
///
/// // `bytes` is a file in Explicit VR Little Endian.
/// let file = read_file(&bytes)?;
/// let transcoder = Transcoder::default();
/// let rle = TransferSyntax::Encapsulated { uid: uids::RLE_LOSSLESS };
/// let compressed = transcoder.transcode(&file, rle)?;
/// assert!(compressed.bytes.len() < bytes.len());
/// assert_eq!(compressed.sop_instance_uid, None, "it is the same image");
///
/// let compressed = read_file(&compressed.bytes)?;
/// let back = transcoder.transcode(&compressed, TransferSyntax::ExplicitVrLittleEndian)?;
/// assert_eq!(read_file(&back.bytes)?.dataset, file.dataset);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// To JPEG Baseline, which has to be allowed as it loses something, with another quality than the
/// encoder of the library has by default:
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageTranscodeError, JpegBaselineEncoder, Transcoder};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::parser::read_file;
/// # use dcmkit::core::Vr;
/// # use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
/// # let mut image = Dataset::new();
/// # image.set_str(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)?;
/// # image.set_str(tags::SOP_INSTANCE_UID, "2.25.699")?;
/// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// # image.set_u16s(tags::ROWS, &[16])?;
/// # image.set_u16s(tags::COLUMNS, &[16])?;
/// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// # image.set_u16s(tags::BITS_STORED, &[8])?;
/// # image.set_u16s(tags::HIGH_BIT, &[7])?;
/// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// # image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![42; 256]));
/// # let mut meta = Dataset::new();
/// # meta.set_str(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
/// # let file = DicomFile::new(FileMeta::new(meta), image);
///
/// let encoder = JpegBaselineEncoder::new().with_quality(80)?;
/// let codecs = CodecRegistry::new().with_encoder(uids::JPEG_BASELINE8_BIT, encoder);
/// let transcoder = Transcoder::new(codecs);
///
/// // `file` is a file read from an uncompressed transfer syntax.
/// let jpeg = TransferSyntax::Encapsulated { uid: uids::JPEG_BASELINE8_BIT };
/// let refused = transcoder.transcode(&file, jpeg);
/// assert!(matches!(refused, Err(ImageTranscodeError::LossyNotAllowed { .. })));
///
/// let transcoder = transcoder.with_lossy(true);
/// let result = transcoder.transcode(&file, jpeg)?;
/// let compressed = read_file(&result.bytes)?.dataset;
/// let text = |tag| compressed.get(tag).unwrap().strings();
/// assert_eq!(text(tags::LOSSY_IMAGE_COMPRESSION)?, ["01"]);
/// assert_eq!(text(tags::LOSSY_IMAGE_COMPRESSION_METHOD)?, ["ISO_10918_1"]);
/// assert_eq!(text(tags::IMAGE_TYPE)?[0], "DERIVED");
///
/// let new = result.sop_instance_uid.expect("another image has a UID of its own");
/// assert_eq!(text(tags::SOP_INSTANCE_UID)?, [new.as_str()]);
/// let source = compressed.item(tags::SOURCE_IMAGE_SEQUENCE, 0).unwrap();
/// let original = source.get(tags::REFERENCED_SOP_INSTANCE_UID).unwrap();
/// assert_eq!(original.strings()?, ["2.25.699"]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Transcoder {
    codecs: CodecRegistry,
    write_options: WriteOptions,
    decode_limits: DecodeLimits,
    max_pixel_data_len: u64,
    /// Whether a conversion may add a loss.
    lossy: bool,
    lossy_uid: LossyUid,
}

/// Which SOP Instance UID (0008,0018) the result of a lossy compression has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum LossyUid {
    /// A new one that needs no root of an organization ([`Uid::generate`]). The default: a lossy
    /// result is a new instance (PS3.3 §C.7.6.1.1.5).
    #[default]
    New,
    /// A new one under your own root.
    NewUnder(UidGenerator),
    /// The one it had. This departs from the standard, and gives two different images the same name:
    /// for one that never leaves the system that knows both. All else says of the result that it was
    /// compressed with a loss, as with a new one.
    Keep,
}

impl LossyUid {
    fn generate(self) -> Result<Option<Uid>, UidGenError> {
        match self {
            Self::New => Uid::generate().map(Some),
            Self::NewUnder(generator) => generator.generate().map(Some),
            Self::Keep => Ok(None),
        }
    }
}

/// A file or a data set in another transfer syntax, and what there is to know of the conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Transcoded {
    /// The bytes: a Part-10 file, or a bare data set where one was given.
    pub bytes: Vec<u8>,
    /// What the writer did that the caller may want to know
    /// ([`Written::warnings`](crate::parser::Written::warnings)).
    pub warnings: Vec<WriteWarning>,
    /// The new SOP Instance UID of a lossy result, if it got one ([`LossyUid`]).
    pub sop_instance_uid: Option<Uid>,
    /// What the conversion of the image found.
    pub issues: Vec<TranscodeIssue>,
}

/// What came of the images of a data set.
#[derive(Debug, Default)]
struct Converted {
    sop_instance_uid: Option<Uid>,
    issues: Vec<TranscodeIssue>,
}

impl Converted {
    fn written(self, written: Written) -> Transcoded {
        Transcoded {
            bytes: written.bytes,
            warnings: written.warnings,
            sop_instance_uid: self.sop_instance_uid,
            issues: self.issues,
        }
    }
}

/// The two transfer syntaxes.
#[derive(Debug, Clone, Copy)]
struct Syntaxes {
    from: TransferSyntax,
    to: TransferSyntax,
}

impl Syntaxes {
    /// Whether the Pixel Data stays as it is.
    fn keep_pixels(self) -> bool {
        self.from == self.to || !(self.from.is_encapsulated() || self.to.is_encapsulated())
    }
}

/// For a call without a source.
const fn no_source() -> Option<&'static mut io::Empty> {
    None
}

impl Transcoder {
    /// The most bytes of Pixel Data a conversion makes, unless
    /// [`with_max_pixel_data_len`](Self::with_max_pixel_data_len) says otherwise: 2 GiB.
    pub const DEFAULT_MAX_PIXEL_DATA_LEN: u64 = 2 * 1024 * 1024 * 1024;

    /// Converts with `codecs`, without compressing with a loss, and writes with the defaults
    /// ([`WriteOptions::new`]).
    #[must_use]
    pub const fn new(codecs: CodecRegistry) -> Self {
        Self {
            codecs,
            write_options: WriteOptions::new(),
            decode_limits: DecodeLimits::new(),
            max_pixel_data_len: Self::DEFAULT_MAX_PIXEL_DATA_LEN,
            lossy: false,
            lossy_uid: LossyUid::New,
        }
    }

    /// This transcoder writing with `options`, which mean what they mean for
    /// [`transcode`](crate::parser::transcode).
    #[must_use]
    pub const fn with_write_options(mut self, options: WriteOptions) -> Self {
        self.write_options = options;
        self
    }

    /// This transcoder decoding frames within `limits`.
    #[must_use]
    pub const fn with_decode_limits(mut self, limits: DecodeLimits) -> Self {
        self.decode_limits = limits;
        self
    }

    /// This transcoder making at most `len` bytes of Pixel Data for one result, native and compressed,
    /// the images in items counted too ([`ImageTranscodeError::TooLarge`]). A native value can have at
    /// most 4 GiB - 2, whatever `len` is, as its length field holds no more. Pixel Data that stays as
    /// it is does not count.
    #[must_use]
    pub const fn with_max_pixel_data_len(mut self, len: u64) -> Self {
        self.max_pixel_data_len = len;
        self
    }

    /// This transcoder compressing with a loss too if `lossy`, where the encoder of the target does. The
    /// result is then another image, with a SOP Instance UID of its own unless
    /// [`with_lossy_uid`](Self::with_lossy_uid) says otherwise ([`Transcoder`](Self#a-lossy-result)).
    ///
    /// Not allowed by default: each conversion for which [`adds_loss`](Self::adds_loss) is `Some(true)`
    /// is then refused with [`ImageTranscodeError::LossyNotAllowed`], and no other is. That is checked
    /// first, by the two transfer syntaxes alone, before anything is read from a source, decoded or
    /// encoded. So it is the error also where the data set has no Pixel Data, is damaged, or could not be
    /// held by the target.
    #[must_use]
    pub const fn with_lossy(mut self, lossy: bool) -> Self {
        self.lossy = lossy;
        self
    }

    /// This transcoder giving a lossy result the SOP Instance UID that `uid` says.
    #[must_use]
    pub const fn with_lossy_uid(mut self, uid: LossyUid) -> Self {
        self.lossy_uid = uid;
        self
    }

    /// Whether converting from `from` to `to` compresses the image with a loss, and so makes another
    /// one of it (PS3.3 §C.7.6.1.1.5): for asking a user's consent before anything is converted, which
    /// [`with_lossy`](Self::with_lossy) then passes on. The answer is the same whether that allows a loss
    /// or not.
    ///
    /// - `Some(true)` where `to` is compressed, is not `from`, and its encoder is lossy
    ///   ([`Encoder::is_lossy`](crate::codecs::Encoder::is_lossy)). That `from` is lossy already
    ///   changes nothing: it is a further loss. Such a conversion is refused unless it is allowed
    ///   ([`ImageTranscodeError::LossyNotAllowed`]).
    /// - `Some(false)` for an uncompressed `to`, for one whose encoder is lossless, and for the
    ///   transfer syntax the image is in, whose frames stay as they are.
    /// - `None` where `to` is compressed, is not `from`, and has no encoder: there is no conversion to
    ///   it ([`ImageTranscodeError::NoEncoder`]).
    ///
    /// `from` is a [`TransferSyntax`], or an `Option` of one: `None`, for a source that names none the
    /// library knows, is another than any `to`.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::Transcoder;
    /// use dcmkit::dictionary::uids;
    /// use dcmkit::encoding::TransferSyntax;
    ///
    /// let transcoder = Transcoder::default();
    /// let explicit = TransferSyntax::ExplicitVrLittleEndian;
    /// let compressed = |uid| TransferSyntax::Encapsulated { uid };
    /// let baseline = compressed(uids::JPEG_BASELINE8_BIT);
    ///
    /// assert_eq!(transcoder.adds_loss(explicit, baseline), Some(true));
    /// assert_eq!(transcoder.adds_loss(explicit, compressed(uids::RLE_LOSSLESS)), Some(false));
    /// // The image is lossy already: decoding it loses nothing more, compressing it anew does.
    /// assert_eq!(transcoder.adds_loss(baseline, explicit), Some(false));
    /// assert_eq!(transcoder.adds_loss(baseline, baseline), Some(false), "the frames stay");
    /// let extended = compressed(uids::JPEG_EXTENDED12_BIT);
    /// assert_eq!(transcoder.adds_loss(extended, baseline), Some(true));
    /// assert_eq!(transcoder.adds_loss(explicit, compressed(uids::JPEG2000)), None, "no encoder");
    /// ```
    #[must_use]
    pub fn adds_loss(
        &self,
        from: impl Into<Option<TransferSyntax>>,
        to: TransferSyntax,
    ) -> Option<bool> {
        if !to.is_encapsulated() || from.into() == Some(to) {
            return Some(false);
        }
        self.codecs.is_lossy(to.uid())
    }

    /// Checks that converting from `from` to `to` adds no loss, or that it may: before anything else, as
    /// [`with_lossy`](Self::with_lossy) says.
    fn check_loss(
        &self,
        from: Option<TransferSyntax>,
        to: TransferSyntax,
    ) -> Result<(), ImageTranscodeError> {
        if !self.lossy && self.adds_loss(from, to) == Some(true) {
            return Err(ImageTranscodeError::LossyNotAllowed { uid: to.uid() });
        }
        Ok(())
    }

    /// Converts `file`, read from the transfer syntax its File Meta Information names, to `to`, as a
    /// Part-10 file.
    ///
    /// # Errors
    /// [`ImageTranscodeError`] says which there are. A value left unread is one
    /// ([`WriteError::DeferredValue`] in [`TranscodeError::Write`]): use
    /// [`transcode_from`](Self::transcode_from).
    pub fn transcode(
        &self,
        file: &DicomFile<'_>,
        to: TransferSyntax,
    ) -> Result<Transcoded, ImageTranscodeError> {
        self.file(file, to, no_source())
    }

    /// [`transcode`](Self::transcode) for a file whose larger values were left unread, with the source
    /// it was read from. The frames of its Pixel Data are read one at a time where they are converted.
    /// All other values left unread are read at once, and so is Pixel Data that stays as it is.
    ///
    /// # Errors
    /// Those of [`transcode`](Self::transcode), and if `source` cannot be read.
    ///
    /// # Examples
    /// ```no_run
    /// use dcmkit::codecs::Transcoder;
    /// use dcmkit::dictionary::uids;
    /// use dcmkit::encoding::TransferSyntax;
    /// use dcmkit::parser::{ReadOptions, read_file_from};
    /// use std::fs::{self, File};
    /// use std::io::BufReader;
    ///
    /// let mut source = BufReader::new(File::open("large.dcm")?);
    /// let options = ReadOptions::new().with_defer_values_above(1024);
    /// let file = read_file_from(&mut source, options)?;
    ///
    /// let to = TransferSyntax::Encapsulated { uid: uids::JPEG_LOSSLESS_SV1 };
    /// let result = Transcoder::default().transcode_from(&file, to, &mut source)?;
    /// for issue in &result.issues {
    ///     eprintln!("large.dcm: {issue}");
    /// }
    /// fs::write("compressed.dcm", result.bytes)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn transcode_from(
        &self,
        file: &DicomFile<'_>,
        to: TransferSyntax,
        source: &mut (impl Read + Seek),
    ) -> Result<Transcoded, ImageTranscodeError> {
        self.file(file, to, Some(source))
    }

    /// Converts `dataset`, read from the transfer syntax `from`, to `to`, as a bare data set: that of a
    /// DIMSE message, whose presentation context names its transfer syntax. See
    /// [`transcode_dataset`](crate::parser::transcode_dataset) for what a bare data set leaves out,
    /// and [`Transcoder`] for one without SOP UIDs.
    ///
    /// # Errors
    /// Those of [`transcode`](Self::transcode), but for a missing SOP UID, which is none here.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::Transcoder;
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::encoding::TransferSyntax;
    /// use dcmkit::object::{DataElement, EncapsulatedPixelData};
    /// # use dcmkit::object::Dataset;
    /// # let mut image = Dataset::new();
    /// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// # image.set_u16s(tags::ROWS, &[1])?;
    /// # image.set_u16s(tags::COLUMNS, &[4])?;
    /// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
    /// # image.set_u16s(tags::BITS_STORED, &[8])?;
    /// # image.set_u16s(tags::HIGH_BIT, &[7])?;
    /// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    ///
    /// // `image` is a data set with the attributes of an image of 4 pixels of 8 bits.
    /// let pixels = EncapsulatedPixelData::new(vec![0], [&[1, 2, 3, 4][..]]);
    /// image.insert(DataElement::encapsulated_pixel_data(pixels));
    ///
    /// let uid = uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
    /// let from = TransferSyntax::Encapsulated { uid };
    /// let to = TransferSyntax::ExplicitVrLittleEndian;
    /// let native = Transcoder::default().transcode_dataset(&image, from, to)?;
    /// assert!(native.bytes.ends_with(&[b'O', b'B', 0, 0, 4, 0, 0, 0, 1, 2, 3, 4]));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn transcode_dataset(
        &self,
        dataset: &Dataset<'_>,
        from: TransferSyntax,
        to: TransferSyntax,
    ) -> Result<Transcoded, ImageTranscodeError> {
        let syntaxes = Syntaxes { from, to };
        self.check_loss(Some(from), to)?;
        check_source(dataset, from)?;
        if !syntaxes.keep_pixels() {
            check_loaded(dataset)?;
        }
        let original = Original::of(dataset, None);
        self.bare(dataset, syntaxes, &original, no_source())
    }

    /// Converts `dataset`, checked by [`check_source`], to a bare data set. All of its values are read
    /// but the Pixel Data, which may be in `source`.
    fn bare<S: Read + Seek>(
        &self,
        dataset: &Dataset<'_>,
        syntaxes: Syntaxes,
        original: &Original,
        source: Option<&mut S>,
    ) -> Result<Transcoded, ImageTranscodeError> {
        let Syntaxes { from, to } = syntaxes;
        let options = self.write_options;
        if syntaxes.keep_pixels() {
            let written = if from.is_encapsulated() {
                transcoding::write_converted_dataset(dataset, from, to, options)?
            } else {
                transcode_dataset(dataset, from, to, options)?
            };
            return Ok(Converted::default().written(written));
        }
        let mut result = view(dataset, &mut no_source(), PixelData::LeftOut)
            .map_err(ImageTranscodeError::Read)?;
        transcoding::check_dataset(&result, to)?;
        let converted = self.convert(dataset, &mut result, syntaxes, original, source)?;
        let written = transcoding::write_converted_dataset(&result, from, to, options)?;
        Ok(converted.written(written))
    }

    /// Converts `file`, with what was left unread in `source`.
    fn file<S: Read + Seek>(
        &self,
        file: &DicomFile<'_>,
        to: TransferSyntax,
        mut source: Option<&mut S>,
    ) -> Result<Transcoded, ImageTranscodeError> {
        let from = file.meta.transfer_syntax();
        self.check_loss(from, to)?;
        let from = from.ok_or(TranscodeError::NoSourceTransferSyntax)?;
        let syntaxes = Syntaxes { from, to };
        let options = self.write_options;
        check_source(&file.dataset, from)?;

        let read;
        let file = if source.is_some() {
            let pixel_data = if syntaxes.keep_pixels() {
                PixelData::Read
            } else {
                PixelData::AsItIs
            };
            read = file_view(file, &mut source, pixel_data)?;
            &read
        } else {
            file
        };
        if syntaxes.keep_pixels() {
            let written = if from.is_encapsulated() {
                transcoding::write_converted_file(file, from, to, options)?
            } else {
                transcode(file, to, options)?
            };
            return Ok(Converted::default().written(written));
        }
        if source.is_none() {
            check_loaded(&file.dataset)?;
        }

        let mut result = file_view(file, &mut no_source(), PixelData::LeftOut)?;
        transcoding::check_file(&result, to, options)?;
        let original = Original::of(&file.dataset, Some(file.meta.elements()));
        let converted = self.convert(
            &file.dataset,
            &mut result.dataset,
            syntaxes,
            &original,
            source,
        )?;
        let written = transcoding::write_converted_file(&result, from, to, options)?;
        Ok(converted.written(written))
    }

    /// Converts the images of `dataset`, all of whose other values are read, for `result`, which has
    /// everything of it but its Pixel Data.
    fn convert<S: Read + Seek>(
        &self,
        dataset: &Dataset<'_>,
        result: &mut Dataset<'_>,
        syntaxes: Syntaxes,
        original: &Original,
        source: Option<&mut S>,
    ) -> Result<Converted, ImageTranscodeError> {
        let Syntaxes { from, to } = syntaxes;
        let mut work = Work::new(
            &self.codecs,
            self.decode_limits,
            from,
            self.max_pixel_data_len,
        );
        if to.is_encapsulated() {
            check_target(dataset, to, &self.codecs)?;
        }
        if from.is_encapsulated() {
            work.items(result, &mut Vec::new())?;
        }
        if dataset.get(tags::PIXEL_DATA).is_none() {
            return Ok(Converted {
                sop_instance_uid: None,
                issues: work.issues.finish(),
            });
        }

        let path = TagPath::element(tags::PIXEL_DATA);
        let mut image = work.open(dataset, source, path)?;
        // By what the source says, before anything is changed.
        let by_syntax = method_of(from.uid());
        let marked = is_marked(dataset);
        let mut sop_instance_uid = None;
        if to.is_encapsulated() {
            let encoded = work.encode(&mut image, dataset, to, original.is_ultrasound())?;
            describe(
                result,
                image.declared(),
                &encoded.description,
                image.len(),
                &[],
            )?;
            // The transfer syntax first, then what the decoder reported of the frames.
            let method = by_syntax.or(encoded.loss.as_deref());
            let lossy_before = marked || method.is_some();
            if let Some(method) = method {
                work.state_loss(result, method, encoded.decoded_len, dataset)?;
            }
            if let Compression::Lossy { method } = &encoded.compression {
                if original.is_instance() {
                    sop_instance_uid = self.lossy_uid.generate()?;
                }
                let loss = Loss {
                    method,
                    ratio: ratio(encoded.native_len, encoded.lengths.iter().sum()),
                    original,
                    again: lossy_before,
                    instance: sop_instance_uid.as_ref(),
                };
                for tag in loss.describe(result)? {
                    work.issues.add(TranscodeIssue::DerivationNotAdded { tag });
                }
            }
            set_encapsulated(result, encoded.fragments, &encoded.lengths)
                .map_err(|excess| image.exceeds(excess))?;
        } else {
            let native = work.decode(&mut image)?;
            describe(
                result,
                image.declared(),
                &native.description,
                image.len(),
                &[],
            )?;
            let method = by_syntax.or(native.loss.as_deref());
            if let Some(method) = method {
                work.state_loss(result, method, native.decoded_len, dataset)?;
            }
            set_native(result, &native.description, native.value);
        }
        Ok(Converted {
            sop_instance_uid,
            issues: work.issues.finish(),
        })
    }
}

/// What the Storage SCU, which there is only with the feature `tokio`, needs to transcode while it sends.
#[cfg(feature = "tokio")]
impl Transcoder {
    /// [`transcode_dataset`](Self::transcode_dataset) for an instance to send, whose larger values were
    /// left unread in `source`. `meta` has its Media Storage SOP Class and Instance UIDs, which name
    /// the instance where the data set does not: so a lossy result always has a new UID, unless
    /// [`LossyUid::Keep`] says otherwise.
    pub(crate) fn transcode_instance<S: Read + Seek>(
        &self,
        dataset: &Dataset<'_>,
        meta: &Dataset<'_>,
        (from, to): (TransferSyntax, TransferSyntax),
        source: &mut S,
    ) -> Result<Transcoded, ImageTranscodeError> {
        let syntaxes = Syntaxes { from, to };
        self.check_loss(Some(from), to)?;
        check_source(dataset, from)?;
        let pixel_data = if syntaxes.keep_pixels() {
            PixelData::Read
        } else {
            PixelData::AsItIs
        };
        let read = view(dataset, &mut Some(&mut *source), pixel_data)
            .map_err(ImageTranscodeError::Read)?;
        let original = Original::of(&read, Some(meta));
        self.bare(&read, syntaxes, &original, Some(source))
    }

    /// Whether the images of the transfer syntax `from` can be read: it is an uncompressed one, or
    /// there is a decoder for it.
    pub(crate) fn decodes(&self, from: TransferSyntax) -> bool {
        !from.is_encapsulated() || self.codecs.decoder(from.uid()).is_some()
    }

    /// Whether a conversion may add a loss ([`with_lossy`](Self::with_lossy)).
    pub(crate) const fn allows_loss(&self) -> bool {
        self.lossy
    }

    /// [`with_lossy`](Self::with_lossy) in place: a `const fn` of the option cannot move the transcoder
    /// out of its field and back.
    pub(crate) const fn set_lossy(&mut self, lossy: bool) {
        self.lossy = lossy;
    }

    /// Whether a lossy result keeps the SOP Instance UID it had ([`LossyUid::Keep`]).
    pub(crate) const fn keeps_lossy_uid(&self) -> bool {
        matches!(self.lossy_uid, LossyUid::Keep)
    }
}

/// With the codecs of the library, and the defaults of [`Transcoder::new`].
impl Default for Transcoder {
    fn default() -> Self {
        Self::new(CodecRegistry::new())
    }
}

/// `file` without a copy of its values, as [`view`] has its data set.
fn file_view<'v, S: Read + Seek>(
    file: &'v DicomFile<'_>,
    source: &mut Option<&mut S>,
    pixel_data: PixelData,
) -> Result<DicomFile<'v>, ImageTranscodeError> {
    let read = ImageTranscodeError::Read;
    let meta = view(file.meta.elements(), source, PixelData::Read).map_err(read)?;
    let dataset = view(&file.dataset, source, pixel_data).map_err(read)?;
    Ok(DicomFile::new(FileMeta::new(meta), dataset).with_preamble(file.preamble))
}

/// Checks that the Pixel Data of `dataset` is as the transfer syntax it was read from has it.
fn check_source(dataset: &Dataset<'_>, from: TransferSyntax) -> Result<(), ImageTranscodeError> {
    transcoding::check_fragments(dataset, from)?;
    let is_encapsulated = dataset.get(tags::PIXEL_DATA).is_none_or(|element| {
        matches!(
            element.value,
            Value::Encapsulated(_) | Value::DeferredEncapsulated(_)
        )
    });
    if from.is_encapsulated() && !is_encapsulated {
        return Err(ImageTranscodeError::NotEncapsulated { uid: from.uid() });
    }
    Ok(())
}

/// Checks that the Pixel Data of `dataset` was read, where there is no source to read it from.
fn check_loaded(dataset: &Dataset<'_>) -> Result<(), ImageTranscodeError> {
    let tag = tags::PIXEL_DATA;
    if dataset.get(tag).is_some_and(DataElement::is_deferred) {
        return Err(TranscodeError::Write(WriteError::DeferredValue { tag }).into());
    }
    Ok(())
}

/// Checks that `dataset` has what `to`, a compressed transfer syntax, is for, and that there is an
/// encoder for it.
fn check_target(
    dataset: &Dataset<'_>,
    to: TransferSyntax,
    codecs: &CodecRegistry,
) -> Result<(), ImageTranscodeError> {
    if dataset.get(tags::PIXEL_DATA).is_none() {
        let float = [tags::FLOAT_PIXEL_DATA, tags::DOUBLE_FLOAT_PIXEL_DATA];
        let float = float.into_iter().find(|tag| dataset.get(*tag).is_some());
        return Err(float.map_or(ImageTranscodeError::NoPixelData, |tag| {
            ImageTranscodeError::FloatingPoint { tag }
        }));
    }
    if codecs.encoder(to.uid()).is_none() {
        return Err(ImageTranscodeError::NoEncoder { uid: to.uid() });
    }
    Ok(())
}

#[cfg(all(test, feature = "tokio"))]
mod tests {
    use super::*;
    use crate::dictionary::uids;

    /// A source that must not be touched.
    struct Closed;

    impl Read for Closed {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("the source is read")
        }
    }

    impl Seek for Closed {
        fn seek(&mut self, _: io::SeekFrom) -> io::Result<u64> {
            panic!("the source is sought")
        }
    }

    // Covers: REQ-CODEC-0011
    #[test]
    fn an_instance_to_send_is_refused_a_loss_that_is_not_allowed_too() {
        let baseline = TransferSyntax::Encapsulated {
            uid: uids::JPEG_BASELINE8_BIT,
        };
        let empty = Dataset::new();
        let convert = |transcoder: Transcoder, from| {
            transcoder.transcode_instance(&empty, &empty, (from, baseline), &mut Closed)
        };
        let explicit = TransferSyntax::ExplicitVrLittleEndian;
        let refused = convert(Transcoder::default(), explicit);
        assert!(
            matches!(
                refused,
                Err(ImageTranscodeError::LossyNotAllowed { uid }) if uid == baseline.uid()
            ),
            "{refused:?}"
        );
        let allowed = convert(Transcoder::default().with_lossy(true), explicit);
        assert!(
            matches!(allowed, Err(ImageTranscodeError::NoPixelData)),
            "{allowed:?}"
        );
        assert!(convert(Transcoder::default(), baseline).is_ok());
    }
}
