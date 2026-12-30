//! Why there is no DICOM instance of a JPEG file, and what there is to know of one.

use std::fmt;

use crate::codecs::error::Named;
use crate::codecs::{JpegError, PhotometricInterpretation};
use crate::core::{Tag, UidGenError};
use crate::object::ValueError;

/// Why [`JpegEncapsulator`](crate::codecs::JpegEncapsulator) makes no instance.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EncapsulateJpegError {
    /// The file is no JPEG image, one of a process that no transfer syntax is for, such as a
    /// progressive one ([`JpegError::Process`]), damaged, or cut off ([`JpegError::NoFrameHeader`],
    /// [`JpegError::Truncated`], [`JpegError::NoEnd`]). Also a lossless one whose components are
    /// sampled at different rates ([`JpegError::Subsampled`]).
    #[error("the file is no JPEG image that can be encapsulated: {0}")]
    Jpeg(#[from] JpegError),

    /// The image has a number of components that PS3.5 Tables 8.2.1-1 and 8.2.1-2 have for no JPEG
    /// transfer syntax: any but 1 and 3. Four are usually CMYK.
    #[error(
        "the image has {components} components, and PS3.5 §8.2.1 permits 1 or 3 (gray or color)"
    )]
    Components {
        /// How many it has.
        components: usize,
    },

    /// The image is of the extended sequential process and has three components. PS3.5 Table 8.2.1-1
    /// permits only grayscale in JPEG Extended.
    #[error("the image is extended sequential JPEG in color, which PS3.5 §8.2.1 does not permit")]
    ExtendedColor,

    /// The codestream is longer than a fragment can be (PS3.5 Annex A.4).
    #[error("the codestream of {codestream_len} bytes is longer than a fragment can be")]
    TooLong {
        /// Its bytes.
        codestream_len: u64,
    },

    /// An attribute was given a value that contradicts the JPEG file, or that PS3.5 §8.2.1 does not
    /// permit for it.
    #[error("{} is given another value than it can have for this file: {expected}", Named(*tag))]
    Contradicts {
        /// The attribute.
        tag: Tag,
        /// What it can be, for a reader.
        expected: String,
    },

    /// The two data sets given have different values of an attribute that both have to have the same of:
    /// Patient ID (0010,0020), Issuer of Patient ID (0010,0021), Study Instance UID (0020,000D) or
    /// Timezone Offset From UTC (0008,0201). Or it is Issuer of Patient ID Qualifiers Sequence
    /// (0010,0024), and the Universal Entity ID (0040,0032) in it, or the type of that (0040,0033), is
    /// another one.
    /// The instance would be of two patients or studies, or have wrong times.
    #[error(
        "{} has another value in the attributes given than in the data set to take the patient and study from",
        Named(*tag)
    )]
    SourcesDiffer {
        /// The attribute.
        tag: Tag,
    },

    /// An attribute was given that cannot be: the SOP Instance UID (0008,0018), which is always a new
    /// one; what would describe other Pixel Data than the one there is; or an element that has no
    /// place in a stored data set ([`IllegalReason`](crate::parser::IllegalReason)), nor in an item of one,
    /// such as one of the File Meta Information.
    #[error("{} cannot be given: the instance gets its own, or none", Named(*tag))]
    NotAccepted {
        /// The attribute.
        tag: Tag,
    },

    /// Something of a given data set was left unread: the value of this element, or all from this one
    /// on, where reading stopped before it
    /// ([`Dataset::unread_from`](crate::object::Dataset::unread_from)).
    #[error("{}, or what follows it, was left unread in a given data set", Named(*tag))]
    Unread {
        /// The element.
        tag: Tag,
    },

    /// A text cannot be read in the character set that its data set declares, and has to be, for one of
    /// two reasons:
    /// - The two data sets given have texts in different character sets, so that both have to be converted
    ///   to Unicode. This can be any attribute with text.
    /// - Both have a value of an attribute that has to be the same, and not the same bytes in the same
    ///   character set: Patient ID (0010,0020), Issuer of Patient ID (0010,0021), Study Instance UID
    ///   (0020,000D), Timezone Offset From UTC (0008,0201), or Universal Entity ID (0040,0032) or
    ///   Universal Entity ID Type (0040,0033) in Issuer of Patient ID Qualifiers Sequence (0010,0024).
    #[error(
        "{} cannot be read, which is needed to convert or compare it: {source}",
        Named(*tag)
    )]
    Text {
        /// The attribute, at the top level or in an item.
        tag: Tag,
        /// Why it cannot be read.
        source: ValueError,
    },

    /// There is no new UID.
    #[error(transparent)]
    Uid(#[from] UidGenError),
}

/// Something about an instance made of a JPEG file that was assumed, left out, or is to be known before
/// it is passed on. The instance is right all the same.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncapsulateJpegIssue {
    /// Nothing says what the three components of the image are, so Photometric Interpretation
    /// (0028,0004) is what such a file usually has. If the colors are wrong, give the attribute.
    ColorSpaceAssumed {
        /// What was assumed.
        photometric_interpretation: PhotometricInterpretation,
    },

    /// The Photometric Interpretation (0028,0004) given is not what the file says of itself. The given
    /// one is taken.
    ColorSpaceContradicted {
        /// The one given.
        given: PhotometricInterpretation,
        /// What the segment of Adobe or JFIF in the file says.
        marked: PhotometricInterpretation,
    },

    /// The file has metadata, which is in the instance: Exif, XMP, IPTC, comments, or other application
    /// data. It can tell the place, the time, the device and names, and hold a small picture from
    /// before the image was edited. De-identification does not find it there.
    ///
    /// Where it was to be left out, this is a segment of JFIF or Adobe that holds more than it has to,
    /// and stays as the colors would be read otherwise without it.
    MetadataKept {
        /// The bytes of the segments that hold it.
        len: u64,
    },

    /// The file has metadata, which was left out of the instance as asked for.
    MetadataRemoved {
        /// The bytes of the segments that held it.
        len: u64,
    },

    /// The JFIF segment of the file holds a small picture, which is in the instance, also where
    /// metadata was to be left out. It can be from before the image was edited.
    ThumbnailKept,

    /// The Exif data says that the picture is to be turned or mirrored to be upright. The instance
    /// does not say so, and viewers will show it as it is stored.
    Orientation {
        /// The value of the Exif tag Orientation, from 2 to 8.
        value: u8,
    },

    /// Bytes follow the end of the image, such as a second picture or a video, and were left out.
    BytesAfterEnd {
        /// How many.
        len: u64,
    },

    /// The data set to take the patient and study from has no Study Instance UID (0020,000D), and none
    /// was given, so the image is in a new study.
    NewStudy,
}

impl fmt::Display for EncapsulateJpegIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ColorSpaceAssumed {
                photometric_interpretation,
            } => write!(
                f,
                "nothing says what the color components are; {photometric_interpretation} is assumed"
            ),
            Self::ColorSpaceContradicted { given, marked } => write!(
                f,
                "the color components are {given} as given, and {marked} by the markers of the file"
            ),
            Self::MetadataKept { len } => write!(
                f,
                "{len} bytes of metadata, such as Exif, stay in the image and can tell the place, the \
                 time and the device"
            ),
            Self::MetadataRemoved { len } => {
                write!(f, "{len} bytes of metadata, such as Exif, are left out")
            }
            Self::ThumbnailKept => {
                f.write_str("the image has a small picture of itself in its JFIF segment, which stays")
            }
            Self::Orientation { value } => write!(
                f,
                "the picture is stored turned or mirrored (Exif orientation {value}), and will be shown \
                 like that"
            ),
            Self::BytesAfterEnd { len } => {
                write!(f, "{len} bytes after the end of the image are left out")
            }
            Self::NewStudy => f.write_str(
                "the data set that names the study has no Study Instance UID, so the image is in a new \
                 study",
            ),
        }
    }
}
