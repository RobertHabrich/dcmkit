//! A JPEG file as a DICOM instance, its codestream as it is (PS3.5 §8.2.1, Annex A.4.1; PS3.3 §A.8.1).

use std::borrow::Cow;

use crate::codecs::PhotometricInterpretation;
use crate::codecs::decode::{count, len};
use crate::codecs::jpeg::{Outline, Process};
use crate::codecs::transcode::{is_marked, method_of, ratio, state_loss};
use crate::core::{Tag, Uid, UidGenError, UidGenerator, Vr};
use crate::dictionary::{self, tags, uids};
use crate::iod::{AttributeType, Usage, iod_for_sop_class};
use crate::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use crate::parser::{self, IllegalReason};

mod error;
mod exif;
mod merge;

pub use error::{EncapsulateJpegError, EncapsulateJpegIssue};

/// What the instance is: a single-frame image converted from another format, without constraints on its
/// pixels (PS3.3 §A.8.1).
const SOP_CLASS: &str = uids::SECONDARY_CAPTURE_IMAGE_STORAGE;

/// Makes a DICOM instance, a Secondary Capture Image (PS3.3 §A.8.1), from a JPEG file. The image is not
/// decoded: its codestream becomes the Pixel Data (7FE0,0010) as it is.
///
/// ```
/// use dcmkit::codecs::{CodecRegistry, EncapsulateJpegIssue, ImageFrames, JpegEncapsulator};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{Dataset, SpecificCharacterSet};
/// use dcmkit::parser::{WriteOptions, read_file, write_file};
/// # use dcmkit::codecs::{PhotometricInterpretation, PixelDescription, PlanarConfiguration};
/// # let mut image = Dataset::new();
/// # for (tag, value) in [
/// #     (tags::SAMPLES_PER_PIXEL, 3),
/// #     (tags::PLANAR_CONFIGURATION, 0),
/// #     (tags::ROWS, 16),
/// #     (tags::COLUMNS, 24),
/// #     (tags::BITS_ALLOCATED, 8),
/// #     (tags::BITS_STORED, 8),
/// #     (tags::HIGH_BIT, 7),
/// #     (tags::PIXEL_REPRESENTATION, 0),
/// # ] {
/// #     image.set_u16s(tag, &[value])?;
/// # }
/// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "RGB")?;
/// # let description = PixelDescription::of(&image)?;
/// # let frame = [200, 90, 40].repeat(16 * 24);
/// # let encoded = CodecRegistry::new().encode(uids::JPEG_BASELINE8_BIT, &frame, &description)?;
/// # let jpeg = encoded.into_fragments().concat();
///
/// let mut attributes = Dataset::new();
/// attributes.set_character_set(SpecificCharacterSet::IsoIr192)?;
/// attributes.set_str(tags::PATIENT_NAME, "Müller^Hans")?;
/// attributes.set_str(tags::PATIENT_ID, "4711")?;
/// // A photo by a camera.
/// attributes.set_str(tags::MODALITY, "XC")?;
///
/// // `jpeg` holds the bytes of a JPEG file with an image in color.
/// let encapsulator = JpegEncapsulator::new().with_attributes(attributes);
/// let made = encapsulator.encapsulate(&jpeg)?;
/// for issue in &made.issues {
///     println!("{issue}");
/// }
///
/// let syntax = made.file.meta.transfer_syntax().ok_or("one is there")?;
/// assert_eq!(syntax.uid(), uids::JPEG_BASELINE8_BIT);
/// let bytes = write_file(&made.file, syntax, WriteOptions::new())?.bytes;
///
/// let file = read_file(&bytes)?;
/// let codecs = CodecRegistry::new();
/// let frame = ImageFrames::of(&file.dataset, syntax.uid(), &codecs)?.get(0)?;
/// assert_eq!((frame.description().rows(), frame.description().columns()), (16, 24));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Which files
/// Those that PS3.5 Tables 8.2.1-1 and 8.2.1-2 have a transfer syntax for:
///
/// | Process | Samples | Transfer syntax |
/// |---|---|---|
/// | Baseline (SOF0) | gray or color, of 8 bits | JPEG Baseline, `1.2.840.10008.1.2.4.50` |
/// | Extended sequential, Huffman coding (SOF1) | gray, of 8 or 12 bits | JPEG Extended, `1.2.840.10008.1.2.4.51` |
/// | Lossless, Huffman coding (SOF3) | gray or color, of 2 to 16 bits, not subsampled | JPEG Lossless, `1.2.840.10008.1.2.4.70` if every scan has the selection value 1, or else `1.2.840.10008.1.2.4.57` |
///
/// Any other is an [`EncapsulateJpegError`] that says why, such as a progressive JPEG, which is common
/// on the web, or one in CMYK.
///
/// The file is checked as far as that goes without decoding it: every marker segment up to the end of
/// the image (EOI) can be read, each component has a scan with the tables it needs, and the scans are
/// long enough for the size the image claims. So a file that was cut off, wherever that is, is refused.
/// **Damage within the compressed data is not found.** To be sure, decode the frame of the result
/// ([`ImageFrames`](crate::codecs::ImageFrames)).
///
/// # The attributes
/// The Image Pixel Module is filled from the headers. New are the SOP Instance UID (0008,0018), and the
/// Study and the Series Instance UID unless they are given. Conversion Type (0008,0064) is `WSD` unless
/// given. What the standard asks for but permits to be empty (Type 2), such as Patient's Name
/// (0010,0010), is empty unless given. Nothing is taken from the clock or from Exif, and nothing is
/// guessed that the file does not say: there is no Modality (0008,0060) and no Image Type (0008,0008)
/// unless you give them. **Give a Modality if you can.** The standard permits a Secondary Capture Image
/// without one (PS3.3 §C.8.6.1), but other images have to have it, and much software expects it.
///
/// Pixel Aspect Ratio (0028,0034) is there if the segment of JFIF says that the pixels are not square and
/// you give no spacing (PS3.3 §C.7.6.3.1.7). Of several such segments, the first that is as it has to be
/// counts, also after one that is not, such as one with text at its end; if none is, the first one does.
///
/// What you give, by [`with_attributes`](Self::with_attributes), is taken as it is, with these exceptions.
/// An empty value of an attribute that is filled here counts as none.
/// - What the JPEG file states may be given only as it is there, such as Rows (0028,0010); another value is
///   [`EncapsulateJpegError::Contradicts`], and so is a SOP Class UID (0008,0016) of another class.
/// - What it cannot state may be one of those that PS3.5 §8.2.1 permits: Photometric Interpretation
///   (0028,0004), and for a lossless image a smaller Bits Stored (0028,0101) and, in grayscale, a Pixel
///   Representation (0028,0103) of 1.
/// - A SOP Instance UID, an element that would describe other Pixel Data, such as an Extended Offset Table
///   (7FE0,0001), and one that no stored data set can hold, such as those of group 0002, also in an item, are
///   [`EncapsulateJpegError::NotAccepted`]. A Group Length (gggg,0000) of another group is left out.
///
/// All other values are not checked: [`validate_file`](crate::validate::validate_file) does that.
///
/// ## One patient, one study, one timezone
/// The attributes given win over those of the data set of
/// [`with_patient_and_study_of`](Self::with_patient_and_study_of), one by one, so the two have to be of the
/// same patient and study: if both have a value of Patient ID (0010,0020), of Issuer of Patient ID
/// (0010,0021), as the same identifier from two issuers is that of two patients, or of Study Instance UID
/// (0020,000D), it has to be the same, or the result is [`EncapsulateJpegError::SourcesDiffer`]. So it is
/// if both name the issuer by a Universal Entity ID (0040,0032) in Issuer of Patient ID Qualifiers Sequence
/// (0010,0024), and that or its type (0040,0033) is another one; the error names the sequence. **So to
/// put the image into another study of the patient, give the attributes of the patient yourself**, without
/// that data set.
///
/// **Where only one of the two has a Patient ID, nothing can be compared**, and attributes of two patients
/// can come together: an identifier you give beside the name in that data set. The same goes for the others.
/// Such a value is copied as it is, also if it cannot be read.
///
/// Timezone Offset From UTC (0008,0201) is taken from that data set as well, though it is of neither
/// module, as its dates and times would mean something else without it. It holds for every date and time
/// of the instance, **also for those you give**. If both have a value, it has to be the same: the text is
/// compared, so `-0000`, which PS3.3 §C.12.1.1.8 does not permit, is not `+0000`. If only you give one,
/// it holds for the dates and times of that data set too.
///
/// ## Text in two character sets
/// The two data sets that attributes can come from, [`with_attributes`](Self::with_attributes) and
/// [`with_patient_and_study_of`](Self::with_patient_and_study_of), each have their own Specific Character
/// Set (0008,0005), which is that of their own texts only. The bytes of the texts are copied as they are,
/// under the character set of one of the two, if all of them read the same in it: if both have the same
/// one, or one has only texts that are the same in the other. Otherwise the texts of both are converted
/// to UTF-8, and Specific Character Set is `ISO_IR 192`. A text that cannot be read in the set of its
/// data set is [`EncapsulateJpegError::Text`] then; where nothing is converted, it is copied. An item of
/// a sequence that has a Specific Character Set of its own keeps it, and its bytes. Values of the VR UN are
/// not known to be text, and are copied.
///
/// # The colors
/// A JPEG file need not say what its three components are. In this order it is:
/// 1. the Photometric Interpretation (0028,0004) you give;
/// 2. the segment of Adobe: RGB if there is no color transform, YCbCr if there is that;
/// 3. for Baseline, the segment of JFIF, which knows YCbCr only;
/// 4. the identifiers of the components, if they are `R`, `G` and `B`;
/// 5. what is usual: YCbCr for Baseline and RGB for a lossless image, which is reported
///    ([`EncapsulateJpegIssue::ColorSpaceAssumed`]).
///
/// YCbCr is `YBR_FULL_422` in Baseline, whatever the subsampling, as PS3.5 Table 8.2.1-1 has nothing
/// else for it, and `YBR_FULL` in a lossless image. So decoding an image in Baseline that is not
/// subsampled reports a
/// [`Contradiction::PhotometricInterpretation`](crate::codecs::Contradiction::PhotometricInterpretation).
/// Its samples are right.
///
/// An ICC profile stays in the codestream. It is not copied to ICC Profile (0028,2000), as that has to
/// be the profile of an input device (PS3.3 §C.11.15), and most files have that of a display. If you give
/// that attribute, it has to be the profile in the codestream, if there is one (PS3.5 §8.2.1).
///
/// # The loss
/// Baseline and Extended always lose something, so Lossy Image Compression (0028,2110) is 01, with the
/// method `ISO_10918_1`, and as ratio how many times longer the uncompressed image is than the
/// codestream (PS3.3 §C.7.6.1.1.5). You can give the ratio, and what was done before: then the last method
/// has to be this one. Of a lossless image nothing is said, as it may have had a loss before.
///
/// # Metadata in the file
/// Photos often have metadata: when and **where** they were taken, by which device, and a small
/// picture of what was there before it was cut. It stays in the codestream, where no DICOM tool looks for
/// it, [de-identification](crate::deid) neither, unless you ask for its removal
/// ([`with_metadata`](Self::with_metadata)). Either way it is reported. So is an orientation in Exif other
/// than upright: viewers will show such a picture turned, and only encoding it again can change that.
///
/// # Memory
/// The Pixel Data borrows the bytes of the file. With metadata removed, it is a copy of the rest.
#[derive(Debug, Clone, Default)]
pub struct JpegEncapsulator<'a> {
    patient_and_study_of: Option<&'a Dataset<'a>>,
    attributes: Dataset<'a>,
    uid_generator: Option<UidGenerator>,
    metadata: JpegMetadata,
}

/// What becomes of the metadata in a JPEG file ([`JpegEncapsulator::with_metadata`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum JpegMetadata {
    /// It stays, and the codestream is that of the file, byte for byte up to its end. The default.
    #[default]
    Kept,
    /// It is left out: every comment (COM) and every segment of application data (APP0 to APP15), with
    /// Exif, XMP, IPTC, the thumbnails of JFIF extensions, and those the library does not know, but for
    /// the three that say how the samples are to be shown. These are one segment of JFIF (APP0) and one
    /// of Adobe (APP14), the first that is as it has to be, and those of an ICC profile (APP2). They stay
    /// byte for byte, with the small picture that a JFIF segment can hold
    /// ([`EncapsulateJpegIssue::ThumbnailKept`]), and so does everything else. Nothing is encoded again.
    ///
    /// A segment of JFIF or Adobe of another length than it has to have, which can hide text, is
    /// metadata as well. If the colors would be read otherwise without it, it stays all the same, and is
    /// reported as [`EncapsulateJpegIssue::MetadataKept`].
    ///
    /// Three places are not looked at and can still tell something: the texts of the ICC profile, such as
    /// its description; bytes after the last sample within the compressed data of a scan; and the fixed
    /// fields of the segments of JFIF and Adobe that stay, such as the version and the flags of Adobe,
    /// which have room for a few bytes.
    Removed,
}

/// An instance made of a JPEG file, and what there is to know of it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EncapsulatedJpeg<'a> {
    /// The instance. Its File Meta Information names the transfer syntax to write it in.
    pub file: DicomFile<'a>,
    /// What was assumed or left out, and what to know before it is passed on.
    pub issues: Vec<EncapsulateJpegIssue>,
}

impl<'a> JpegEncapsulator<'a> {
    /// Without any attribute given, with UIDs that need no root of an organization
    /// ([`Uid::generate`]), and with the metadata of the file kept.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// This encapsulator putting the image into the study of `dataset`, that of another image of the
    /// patient, say, in a series of its own.
    ///
    /// Taken are the attributes of the modules Patient, Clinical Trial Subject, General Study, Patient
    /// Study and Clinical Trial Study (PS3.3 Table A.8-1) that `dataset` has, and in the items of their
    /// sequences those that the standard has there. All else of it stays out: its series, equipment,
    /// image and pixels, private attributes, and others that are not in these modules, but for
    /// Timezone Offset From UTC (0008,0201). So do Patient Identity Removed (0012,0062),
    /// De-identification Method (0012,0063) and De-identification Method Code Sequence (0012,0064): they
    /// say what was done to that instance, not to this image. If it holds for this one, give them.
    ///
    /// For the texts see [the type](Self#text-in-two-character-sets), and
    /// [there](Self#one-patient-one-study-one-timezone) for what the attributes given have to have in
    /// common with `dataset`, which can be one that was read only up to its Pixel Data.
    ///
    /// Without a Study Instance UID (0020,000D) in it the image is in a new study
    /// ([`EncapsulateJpegIssue::NewStudy`]).
    #[must_use]
    pub const fn with_patient_and_study_of(mut self, dataset: &'a Dataset<'a>) -> Self {
        self.patient_and_study_of = Some(dataset);
        self
    }

    /// This encapsulator giving the instance `attributes`, in place of any given before. They win over
    /// those of [`with_patient_and_study_of`](Self::with_patient_and_study_of), also where they are
    /// empty, but for an empty Study Instance UID or Timezone Offset From UTC. [The
    /// type](Self#the-attributes) says which cannot be given, and which have to be the same in both.
    #[must_use]
    pub fn with_attributes(mut self, attributes: Dataset<'a>) -> Self {
        self.attributes = attributes;
        self
    }

    /// This encapsulator making its UIDs with `generator`, under the root of your organization.
    #[must_use]
    pub const fn with_uid_generator(mut self, generator: UidGenerator) -> Self {
        self.uid_generator = Some(generator);
        self
    }

    /// This encapsulator treating the metadata of the file as `metadata` says.
    #[must_use]
    pub const fn with_metadata(mut self, metadata: JpegMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    /// Makes an instance of `jpeg`, the bytes of a JPEG file.
    ///
    /// # Errors
    /// [`EncapsulateJpegError`] says which there are.
    pub fn encapsulate(
        &self,
        jpeg: &'a [u8],
    ) -> Result<EncapsulatedJpeg<'a>, EncapsulateJpegError> {
        let outline = Outline::read(jpeg)?;
        let kind = Kind::of(&outline)?;
        let mut issues = Vec::new();

        let codestream = self.codestream(jpeg, &outline, &mut issues)?;

        check_accepted(&self.attributes)?;
        let mut dataset = merge::merged(&self.attributes, self.patient_and_study_of)?;
        // An empty value of these is none.
        for tag in OWN.into_iter().chain([tags::PIXEL_ASPECT_RATIO]) {
            if !has(&dataset, tag) {
                dataset.remove(tag);
            }
        }
        let given = Given(&dataset);
        given.one_of(tags::SOP_CLASS_UID, &[SOP_CLASS])?;
        given.one_of(tags::NUMBER_OF_FRAMES, &["1"])?;
        given.icc_profile(&outline)?;
        let pixels = Pixels::of(&outline, kind, &given, &mut issues)?;
        let aspect = pixel_aspect_ratio(&outline, &given)?;
        if kind.is_lossy() {
            given.one_of(tags::LOSSY_IMAGE_COMPRESSION, &["01"])?;
            given.last_method(method_of(kind.transfer_syntax()))?;
        }

        pixels.describe(&mut dataset);
        if let Some(ratio) = aspect {
            put(&mut dataset, tags::PIXEL_ASPECT_RATIO, Vr::Is, &ratio);
        }
        if let Some(method) = method_of(kind.transfer_syntax()) {
            let ratio = ratio(pixels.native_len(), len(&codestream));
            state_loss(&mut dataset, method, ratio);
            debug_assert!(is_marked(&dataset), "it says that there was a loss");
        }
        self.identify(&mut dataset, &mut issues)?;
        if !has(&dataset, tags::CONVERSION_TYPE) {
            put(&mut dataset, tags::CONVERSION_TYPE, Vr::Cs, "WSD");
        }
        add_empty(&mut dataset);

        let meta = file_meta(&dataset, kind.transfer_syntax());
        dataset.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData {
                offset_table: vec![0],
                fragments: vec![codestream],
            },
        ));
        Ok(EncapsulatedJpeg {
            file: DicomFile::new(meta, dataset),
            issues,
        })
    }

    /// The codestream for the Pixel Data, and what there is to say of the rest of the file.
    fn codestream(
        &self,
        jpeg: &'a [u8],
        outline: &Outline<'_>,
        issues: &mut Vec<EncapsulateJpegIssue>,
    ) -> Result<Cow<'a, [u8]>, EncapsulateJpegError> {
        let metadata = outline.metadata_len();
        let deciding = outline.data.deciding.unwrap_or(0);
        let removed = match self.metadata {
            JpegMetadata::Kept => 0,
            JpegMetadata::Removed => metadata,
        };
        for (len, issue) in [
            (
                removed,
                EncapsulateJpegIssue::MetadataRemoved {
                    len: count(removed),
                },
            ),
            (
                metadata - removed + deciding,
                EncapsulateJpegIssue::MetadataKept {
                    len: count(metadata - removed + deciding),
                },
            ),
        ] {
            if len > 0 {
                issues.push(issue);
            }
        }
        if outline.data.thumbnail {
            issues.push(EncapsulateJpegIssue::ThumbnailKept);
        }
        let orientation = outline.data.exif.and_then(exif::orientation);
        if let Some(value) = orientation.filter(|value| *value != 1) {
            issues.push(EncapsulateJpegIssue::Orientation { value });
        }
        let after = count(jpeg.len() - outline.len);
        if after > 0 {
            issues.push(EncapsulateJpegIssue::BytesAfterEnd { len: after });
        }

        let codestream = if removed > 0 {
            Cow::Owned(outline.without_metadata())
        } else {
            Cow::Borrowed(jpeg.get(..outline.len).unwrap_or(jpeg))
        };
        check_len(len(&codestream))?;
        Ok(codestream)
    }

    /// Gives `dataset` its class and its UIDs.
    fn identify(
        &self,
        dataset: &mut Dataset<'_>,
        issues: &mut Vec<EncapsulateJpegIssue>,
    ) -> Result<(), UidGenError> {
        let new = || match self.uid_generator {
            Some(generator) => generator.generate(),
            None => Uid::generate(),
        };
        put(dataset, tags::SOP_CLASS_UID, Vr::Ui, SOP_CLASS);
        put(dataset, tags::SOP_INSTANCE_UID, Vr::Ui, new()?.as_str());
        if !has(dataset, tags::STUDY_INSTANCE_UID) {
            put(dataset, tags::STUDY_INSTANCE_UID, Vr::Ui, new()?.as_str());
            if self.patient_and_study_of.is_some() {
                issues.push(EncapsulateJpegIssue::NewStudy);
            }
        }
        if !has(dataset, tags::SERIES_INSTANCE_UID) {
            put(dataset, tags::SERIES_INSTANCE_UID, Vr::Ui, new()?.as_str());
        }
        Ok(())
    }
}

/// What the tables of PS3.5 §8.2.1 tell apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Baseline {
        color: bool,
    },
    /// In grayscale only.
    Extended,
    Lossless {
        color: bool,
        first_order: bool,
    },
}

impl Kind {
    fn of(outline: &Outline<'_>) -> Result<Self, EncapsulateJpegError> {
        let color = match outline.components().len() {
            1 => false,
            3 => true,
            components => return Err(EncapsulateJpegError::Components { components }),
        };
        match outline.process() {
            Process::Baseline => Ok(Self::Baseline { color }),
            Process::Extended if color => Err(EncapsulateJpegError::ExtendedColor),
            Process::Extended => Ok(Self::Extended),
            Process::Lossless => match outline.subsampled() {
                Some(error) => Err(error.into()),
                None => Ok(Self::Lossless {
                    color,
                    first_order: outline.first_order,
                }),
            },
        }
    }

    fn transfer_syntax(self) -> &'static str {
        match self {
            Self::Baseline { .. } => uids::JPEG_BASELINE8_BIT,
            Self::Extended => uids::JPEG_EXTENDED12_BIT,
            Self::Lossless {
                first_order: true, ..
            } => uids::JPEG_LOSSLESS_SV1,
            Self::Lossless { .. } => uids::JPEG_LOSSLESS,
        }
    }

    fn is_lossy(self) -> bool {
        !matches!(self, Self::Lossless { .. })
    }

    fn is_color(self) -> bool {
        matches!(
            self,
            Self::Baseline { color: true } | Self::Lossless { color: true, .. }
        )
    }

    /// The Photometric Interpretations that the tables have for it.
    fn permitted(self) -> &'static [PhotometricInterpretation] {
        use PhotometricInterpretation::{
            Monochrome1, Monochrome2, PaletteColor, Rgb, YbrFull, YbrFull422,
        };
        match self {
            Self::Baseline { color: true } => &[YbrFull422, Rgb],
            Self::Lossless { color: true, .. } => &[YbrFull, Rgb],
            Self::Lossless { color: false, .. } => &[Monochrome2, Monochrome1, PaletteColor],
            Self::Baseline { color: false } | Self::Extended => &[Monochrome2, Monochrome1],
        }
    }
}

/// The attributes given, checked where they say something of the image.
struct Given<'d>(&'d Dataset<'d>);

impl Given<'_> {
    fn get(&self, tag: Tag) -> Option<&DataElement<'_>> {
        self.0.get(tag).filter(|element| has_value(element))
    }

    /// The one text that `tag` has, without the spaces around it, if it is one of `expected`. `None` if
    /// none is given.
    fn one_of<'e>(
        &self,
        tag: Tag,
        expected: &[&'e str],
    ) -> Result<Option<&'e str>, EncapsulateJpegError> {
        let Some(element) = self.get(tag) else {
            return Ok(None);
        };
        let texts = element.strings().unwrap_or_default();
        let known = match texts.as_slice() {
            [text] => expected
                .iter()
                .find(|known| **known == text.trim_matches(' ')),
            _ => None,
        };
        known
            .copied()
            .map(Some)
            .ok_or_else(|| contradicts(tag, expected.join(" or ")))
    }

    /// The number that `tag` has, `default` if none is given.
    fn number(
        &self,
        tag: Tag,
        default: u16,
        expected: std::ops::RangeInclusive<u16>,
    ) -> Result<u16, EncapsulateJpegError> {
        let Some(element) = self.get(tag) else {
            return Ok(default);
        };
        match element.as_u16s().as_deref() {
            Ok([number]) if expected.contains(number) => Ok(*number),
            _ => {
                let (from, to) = expected.into_inner();
                Err(contradicts(
                    tag,
                    if from == to {
                        from.to_string()
                    } else {
                        format!("{from} to {to}")
                    },
                ))
            }
        }
    }

    /// Checks that ICC Profile (0028,2000) is the one in the codestream, if there is one (PS3.5
    /// §8.2.1).
    fn icc_profile(&self, outline: &Outline<'_>) -> Result<(), EncapsulateJpegError> {
        let tag = tags::ICC_PROFILE;
        let Some(element) = self.get(tag).filter(|_| !outline.data.icc.is_empty()) else {
            return Ok(());
        };
        let mut parts = outline.data.icc.clone();
        parts.sort_by_key(|(number, _)| *number);
        let mut rest = element.value_bytes();
        for (_, part) in parts {
            rest = rest.and_then(|rest| rest.strip_prefix(part));
        }
        match rest {
            Some([] | [0]) => Ok(()),
            _ => Err(contradicts(tag, "the profile in the codestream".to_owned())),
        }
    }

    /// Checks that the last Lossy Image Compression Method (0028,2114) is `method`.
    fn last_method(&self, method: Option<&str>) -> Result<(), EncapsulateJpegError> {
        let tag = tags::LOSSY_IMAGE_COMPRESSION_METHOD;
        let (Some(element), Some(method)) = (self.get(tag), method) else {
            return Ok(());
        };
        let methods = element.strings().unwrap_or_default();
        if methods
            .last()
            .is_some_and(|last| last.trim_matches(' ') == method)
        {
            return Ok(());
        }
        Err(contradicts(tag, format!("{method} as the last value")))
    }
}

fn contradicts(tag: Tag, expected: String) -> EncapsulateJpegError {
    EncapsulateJpegError::Contradicts { tag, expected }
}

/// The attributes of the Image Pixel Module that the image has (PS3.3 §C.7.6.3).
#[derive(Debug)]
struct Pixels {
    interpretation: PhotometricInterpretation,
    samples: u16,
    rows: u16,
    columns: u16,
    allocated: u16,
    stored: u16,
    representation: u16,
}

impl Pixels {
    fn of(
        outline: &Outline<'_>,
        kind: Kind,
        given: &Given<'_>,
        issues: &mut Vec<EncapsulateJpegIssue>,
    ) -> Result<Self, EncapsulateJpegError> {
        let stated = |tag, value| given.number(tag, value, value..=value);
        let samples = stated(tags::SAMPLES_PER_PIXEL, if kind.is_color() { 3 } else { 1 })?;
        if kind.is_color() {
            stated(tags::PLANAR_CONFIGURATION, 0)?;
        } else if given.get(tags::PLANAR_CONFIGURATION).is_some() {
            let expected = "absent, as the image has one sample per pixel";
            return Err(contradicts(tags::PLANAR_CONFIGURATION, expected.to_owned()));
        }
        let interpretation = interpretation(outline, kind, given, issues)?;

        let precision = u16::from(outline.precision());
        let least = if kind.is_lossy() { precision } else { 1 };
        let stored = given.number(tags::BITS_STORED, precision, least..=precision)?;
        let palette = interpretation == PhotometricInterpretation::PaletteColor;
        let signed = !(kind.is_lossy() || kind.is_color() || palette);
        Ok(Self {
            interpretation,
            samples,
            rows: stated(tags::ROWS, outline.rows)?,
            columns: stated(tags::COLUMNS, outline.columns())?,
            allocated: stated(tags::BITS_ALLOCATED, precision.next_multiple_of(8))?,
            stored: {
                stated(tags::HIGH_BIT, stored - 1)?;
                stored
            },
            representation: given.number(tags::PIXEL_REPRESENTATION, 0, 0..=u16::from(signed))?,
        })
    }

    fn describe(&self, dataset: &mut Dataset<'_>) {
        let interpretation = self.interpretation.as_str();
        put(
            dataset,
            tags::PHOTOMETRIC_INTERPRETATION,
            Vr::Cs,
            interpretation,
        );
        for (tag, number) in [
            (tags::SAMPLES_PER_PIXEL, self.samples),
            (tags::ROWS, self.rows),
            (tags::COLUMNS, self.columns),
            (tags::BITS_ALLOCATED, self.allocated),
            (tags::BITS_STORED, self.stored),
            (tags::HIGH_BIT, self.stored - 1),
            (tags::PIXEL_REPRESENTATION, self.representation),
        ] {
            put_number(dataset, tag, number);
        }
        if self.samples > 1 {
            put_number(dataset, tags::PLANAR_CONFIGURATION, 0);
        } else {
            dataset.remove(tags::PLANAR_CONFIGURATION);
        }
    }

    /// The bytes of the image without compression.
    fn native_len(&self) -> u64 {
        // Below 2^16 each, and the last two below 2^2.
        u64::from(self.rows)
            * u64::from(self.columns)
            * u64::from(self.samples)
            * u64::from(self.allocated / 8)
    }
}

/// What the samples mean: as given, or else as the file says or is usual.
fn interpretation(
    outline: &Outline<'_>,
    kind: Kind,
    given: &Given<'_>,
    issues: &mut Vec<EncapsulateJpegIssue>,
) -> Result<PhotometricInterpretation, EncapsulateJpegError> {
    use PhotometricInterpretation::{Rgb, YbrFull};
    let permitted = kind.permitted();
    // YCbCr has another name in Baseline.
    let named = |marked: PhotometricInterpretation| match permitted {
        [ybr, ..] if marked == YbrFull => ybr.clone(),
        _ => marked,
    };
    let marked = outline.marked().filter(|_| kind.is_color()).map(named);

    let terms: Vec<&str> = permitted
        .iter()
        .map(PhotometricInterpretation::as_str)
        .collect();
    if let Some(term) = given.one_of(tags::PHOTOMETRIC_INTERPRETATION, &terms)? {
        let given = PhotometricInterpretation::from_code(term);
        if let Some(marked) = marked.filter(|marked| *marked != given) {
            issues.push(EncapsulateJpegIssue::ColorSpaceContradicted {
                given: given.clone(),
                marked,
            });
        }
        return Ok(given);
    }
    if !kind.is_color() {
        return Ok(PhotometricInterpretation::Monochrome2);
    }
    if let Some(marked) = marked {
        return Ok(marked);
    }
    if outline.components().eq(*b"RGB") {
        return Ok(Rgb);
    }
    let usual = if kind.is_lossy() { named(YbrFull) } else { Rgb };
    issues.push(EncapsulateJpegIssue::ColorSpaceAssumed {
        photometric_interpretation: usual.clone(),
    });
    Ok(usual)
}

/// The Pixel Aspect Ratio (0028,0034) by the JFIF segment, if its pixels are not square: the height of a
/// pixel, then its width (PS3.3 §C.7.6.3.1.7). `None` also if there is a spacing, which says it, or if
/// the segment does not state it, as a density of 0 does not.
fn pixel_aspect_ratio(
    outline: &Outline<'_>,
    given: &Given<'_>,
) -> Result<Option<String>, EncapsulateJpegError> {
    // After the identifier, 5 bytes, the version and the unit, both of which do not matter.
    let densities = outline.data.jfif.and_then(|jfif| jfif.get(8..12));
    let Some(&[x1, x0, y1, y0]) = densities else {
        return Ok(None);
    };
    let across = u16::from_be_bytes([x1, x0]);
    let down = u16::from_be_bytes([y1, y0]);
    if across == 0 || down == 0 || across == down {
        return Ok(None);
    }
    // The more pixels there are to an inch of a line, the narrower they are. So the height is to the
    // width as the horizontal density is to the vertical one.
    let common = greatest_common_divisor(across, down);
    let ratio = (across / common, down / common);
    let text = format!("{}\\{}", ratio.0, ratio.1);
    let tag = tags::PIXEL_ASPECT_RATIO;
    if let Some(element) = given.get(tag) {
        return match element.integers().as_deref() {
            Ok([height, width])
                if *height > 0
                    && i64::from(*height) * i64::from(ratio.1)
                        == i64::from(*width) * i64::from(ratio.0) =>
            {
                Ok(None)
            }
            _ => Err(contradicts(tag, format!("the ratio {text}"))),
        };
    }
    let spacings = [
        tags::PIXEL_SPACING,
        tags::IMAGER_PIXEL_SPACING,
        tags::NOMINAL_SCANNED_PIXEL_SPACING,
    ];
    let has_spacing = spacings.into_iter().any(|tag| given.get(tag).is_some());
    Ok((!has_spacing).then_some(text))
}

const fn greatest_common_divisor(mut a: u16, mut b: u16) -> u16 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Checks that a codestream of `codestream_len` bytes fits in a fragment, whose length is even and not
/// FFFFFFFF (PS3.5 Annex A.4).
fn check_len(codestream_len: u64) -> Result<(), EncapsulateJpegError> {
    if codestream_len < u64::from(u32::MAX) {
        Ok(())
    } else {
        Err(EncapsulateJpegError::TooLong { codestream_len })
    }
}

/// The identity of the instance, and what tells of other Pixel Data than the codestream in one fragment
/// with a Basic Offset Table.
const OWN: [Tag; 8] = [
    tags::SOP_INSTANCE_UID,
    tags::PIXEL_DATA,
    tags::PIXEL_DATA_PROVIDER_URL,
    tags::FLOAT_PIXEL_DATA,
    tags::DOUBLE_FLOAT_PIXEL_DATA,
    tags::EXTENDED_OFFSET_TABLE,
    tags::EXTENDED_OFFSET_TABLE_LENGTHS,
    tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
];

/// Checks that `attributes` have none that cannot be given.
fn check_accepted(attributes: &Dataset<'_>) -> Result<(), EncapsulateJpegError> {
    let own = attributes.iter().filter(|element| has_value(element));
    let own = own.map(|element| element.tag).find(|tag| OWN.contains(tag));
    own.or_else(|| illegal(attributes))
        .map_or(Ok(()), |tag| Err(EncapsulateJpegError::NotAccepted { tag }))
}

/// The first element of `dataset`, or of an item in it at any depth, that no stored data set can hold.
fn illegal(dataset: &Dataset<'_>) -> Option<Tag> {
    dataset.iter().find_map(|element| {
        let items = element.items().unwrap_or_default();
        let illegal_here = IllegalReason::of(element.tag).map(|_| element.tag);
        illegal_here.or_else(|| items.iter().find_map(illegal))
    })
}

/// Gives `dataset` an empty element for each attribute that the standard asks for but permits to be
/// empty (PS3.5 §7.4.3), in the modules that every instance has, and the empty Patient Orientation that
/// an image without another orientation has (PS3.3 Table C.7-9).
fn add_empty(dataset: &mut Dataset<'_>) {
    let modules = iod_for_sop_class(SOP_CLASS).map_or(&[][..], |iod| iod.modules);
    let mandatory = modules
        .iter()
        .filter(|module| module.usage == Usage::Mandatory);
    let type_2 = mandatory
        .flat_map(|module| module.module.flatten())
        .filter(|flat| flat.depth == 0 && flat.inclusion_condition.is_none())
        .map(|flat| flat.attribute)
        .filter(|attribute| attribute.kind == AttributeType::Two)
        .map(|attribute| attribute.tag);
    let oriented = has(dataset, tags::IMAGE_ORIENTATION_PATIENT);
    let orientation = (!oriented).then_some(tags::PATIENT_ORIENTATION);
    for tag in type_2.chain(orientation) {
        if dataset.get(tag).is_some() {
            continue;
        }
        let vrs = dictionary::get(tag).map_or(&[][..], |entry| entry.vrs);
        match vrs.first() {
            Some(Vr::Sq) => dataset.insert(DataElement::sequence(tag, Vec::new())),
            Some(vr) => dataset.insert(DataElement::bytes(tag, *vr, Vec::new())),
            None => continue,
        };
    }
}

/// The File Meta Information that the instance `dataset` has in the transfer syntax `uid`, as this library
/// writes it. A writer puts its own identity there.
fn file_meta<'a>(dataset: &Dataset<'_>, uid: &str) -> FileMeta<'a> {
    let mut meta = Dataset::new();
    meta.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        vec![0, 1],
    ));
    put(
        &mut meta,
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        Vr::Ui,
        SOP_CLASS,
    );
    let instance = dataset.get(tags::SOP_INSTANCE_UID);
    let instance = instance
        .and_then(DataElement::value_bytes)
        .unwrap_or_default();
    let tag = tags::MEDIA_STORAGE_SOP_INSTANCE_UID;
    meta.insert(DataElement::bytes(tag, Vr::Ui, instance.to_vec()));
    put(&mut meta, tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid);
    let class = parser::IMPLEMENTATION_CLASS_UID;
    put(&mut meta, tags::IMPLEMENTATION_CLASS_UID, Vr::Ui, class);
    let version = parser::IMPLEMENTATION_VERSION_NAME;
    put(
        &mut meta,
        tags::IMPLEMENTATION_VERSION_NAME,
        Vr::Sh,
        version,
    );
    FileMeta::new(meta)
}

fn put(dataset: &mut Dataset<'_>, tag: Tag, vr: Vr, text: &str) {
    dataset.insert(DataElement::bytes(tag, vr, text.as_bytes().to_vec()));
}

fn put_number(dataset: &mut Dataset<'_>, tag: Tag, number: u16) {
    let bytes = number.to_le_bytes().to_vec();
    dataset.insert(DataElement::bytes(tag, Vr::Us, bytes));
}

fn has(dataset: &Dataset<'_>, tag: Tag) -> bool {
    dataset.get(tag).is_some_and(has_value)
}

/// Whether `element` has more than padding.
fn has_value(element: &DataElement<'_>) -> bool {
    element.value_bytes().is_none_or(|bytes| {
        let padding: &[u8] = match element.vr {
            Vr::Ui => b"\0 ",
            vr if vr.padding() == Some(b' ') => b" ",
            _ => b"",
        };
        !bytes.iter().all(|byte| padding.contains(byte))
    })
}

#[cfg(test)]
mod tests {
    use super::{EncapsulateJpegError, check_len};

    // Covers: REQ-CODEC-0013
    #[test]
    fn a_codestream_is_as_long_as_a_fragment_can_be() {
        for len in [0, 1, 0xFFFF_FFFD, 0xFFFF_FFFE] {
            assert!(check_len(len).is_ok(), "{len}");
        }
        for len in [0xFFFF_FFFF, 0x1_0000_0000, u64::MAX] {
            assert!(matches!(
                check_len(len),
                Err(EncapsulateJpegError::TooLong { codestream_len }) if codestream_len == len
            ));
        }
    }
}
