//! What is wrong with a JPEG-LS codestream, or with a frame to encode as one.

use crate::codecs::encode::Refused;
use crate::codecs::markers::SyntaxError;
use crate::codecs::{PhotometricInterpretation, SampleType};

/// What [`JpegLsDecoder`](crate::codecs::JpegLsDecoder) and
/// [`JpegLsEncoder`](crate::codecs::JpegLsEncoder) put into a
/// [`CodecError`](crate::codecs::CodecError). An `offset` is that of a byte of the codestream, counted
/// from 0; of a marker, that of its byte `FF`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JpegLsError {
    /// The codestream does not start with the marker SOI: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream does not start with SOI (FFD8)")]
    NoStart,

    /// The codestream ends within its headers, before there is a frame header: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream of {codestream_len} bytes ends before its frame header does")]
    NoFrameHeader {
        /// The bytes of the codestream.
        codestream_len: u64,
    },

    /// The codestream ends within a marker segment, or where the next marker should be, before all
    /// components were in a scan: in [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream of {codestream_len} bytes ends before the scans of all components")]
    Truncated {
        /// The bytes of the codestream.
        codestream_len: u64,
    },

    /// There is something else where a marker should be: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("there is no marker at byte {offset}")]
    NoMarker {
        /// Where it should be.
        offset: u64,
    },

    /// A marker is where it cannot be, or is one that JPEG-LS does not have: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the marker FF{marker:02X} at byte {offset} cannot be there")]
    UnexpectedMarker {
        /// The second byte of the marker.
        marker: u8,
        /// Where the marker is.
        offset: u64,
    },

    /// A marker segment does not have the length its content takes: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the segment of the marker FF{marker:02X} at byte {offset} has a wrong length")]
    SegmentLength {
        /// The second byte of the marker.
        marker: u8,
        /// Where the marker is.
        offset: u64,
    },

    /// A parameter of a marker segment has a value it cannot have, for a preset coding parameter in a
    /// scan that uses it (T.87 Table C.1): in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("{parameter} at byte {offset} is {value}, which it cannot be")]
    InvalidParameter {
        /// The parameter, with its symbol in T.87 or T.81.
        parameter: &'static str,
        /// Its value.
        value: u32,
        /// Where it is.
        offset: u64,
    },

    /// The frame header leaves the number of samples per line to a segment LSE before the first scan
    /// (T.87 §C.2.2), and there is none: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream does not state its number of samples per line")]
    NoNumberOfColumns,

    /// The frame header leaves the number of lines to a segment, and neither one LSE before the end of
    /// the first scan or right after it, nor one DNL there (T.87 §C.2.2), states it: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream does not state its number of lines")]
    NoNumberOfLines,

    /// A segment LSE or DNL states another size of the image than there was before, which it may not
    /// change (T.87 §C.2.2): in [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("{dimension} is {stated}, and redefined as {redefined} at byte {offset}")]
    SizeRedefined {
        /// The dimension, with its symbol in T.87.
        dimension: &'static str,
        /// What it was.
        stated: u32,
        /// What the segment states.
        redefined: u32,
        /// Where the marker of the segment is.
        offset: u64,
    },

    /// The frame header gives two components the same identifier, or a component is in two scans or
    /// twice in one: in [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the component {component} is there again at byte {offset}")]
    RepeatedComponent {
        /// The identifier of the component.
        component: u8,
        /// Where it is the second time.
        offset: u64,
    },

    /// A scan has a component that the frame header does not name: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the scan has a component {component} at byte {offset}, which the frame has not")]
    UnknownComponent {
        /// The identifier of the component.
        component: u8,
        /// Where it is.
        offset: u64,
    },

    /// The image ends, by its marker EOI, without a scan of this component: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream ends at byte {offset} without a scan of the component {component}")]
    MissingComponent {
        /// The identifier of the component.
        component: u8,
        /// Where the marker EOI is.
        offset: u64,
    },

    /// The restart markers are not in sequence, so that a part of the scan is missing: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the restart marker at byte {offset} is RST{found}, not RST{expected}")]
    RestartOrder {
        /// The number of the marker that should be there.
        expected: u8,
        /// That of the marker that is.
        found: u8,
        /// Where it is.
        offset: u64,
    },

    /// The coded data has bits that are no code: more zeros than one begins with, or a code for an
    /// error that no sample can have (T.87 §A.4.5, §A.5.3). In
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("there is no code for the bits at byte {offset}")]
    InvalidCode {
        /// The byte in which the bits start.
        offset: u64,
    },

    /// The coded data has a run of equal samples that goes past the end of its line: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the run at byte {offset} is longer than its line")]
    RunTooLong {
        /// The byte in which the code of its length starts.
        offset: u64,
    },

    /// The codestream is too short for its image, whatever is in it: a bit stands for at most 32768
    /// samples of a line (T.87 §A.7.1), and of up to four components at once. Nothing was allocated for
    /// the image. In [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream of {codestream_len} bytes cannot hold the {samples} samples it states")]
    CannotHold {
        /// The samples of the image: rows by columns by components.
        samples: u64,
        /// The bytes of the codestream.
        codestream_len: u64,
    },

    /// The coded data of a scan, or of a restart interval in it, ends too early: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("a scan ends at byte {offset} with {actual} of its {needed} samples")]
    TooShort {
        /// Where the data ends: with a marker, or the codestream.
        offset: u64,
        /// The samples of the scan.
        needed: u64,
        /// The samples there are up to that byte.
        actual: u64,
    },

    /// The codestream is JPEG, or another codec by its frame header, but not JPEG-LS: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the codestream is not JPEG-LS, by the marker FF{marker:02X} at byte {offset}")]
    NotJpegLs {
        /// The second byte of the marker of the frame header.
        marker: u8,
        /// Where the marker is.
        offset: u64,
    },

    /// Components are sampled at different rates, which PS3.5 §8.2.3 does not have: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("a component has other sampling factors, at byte {offset}")]
    Subsampled {
        /// Where the factors are, in the frame header, of the first component whose are not those of
        /// the one before it.
        offset: u64,
    },

    /// A scan maps the samples of a component to the entries of a table, whose meaning T.87 leaves open
    /// (T.87 §C.2.4.1.2): in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the component {component} uses the mapping table {table}, at byte {offset}")]
    MappingTable {
        /// The identifier of the component.
        component: u8,
        /// The number of the table.
        table: u8,
        /// Where the scan header names it.
        offset: u64,
    },

    /// The codestream has the marker segment by which Hewlett-Packard's encoder says that the colors
    /// were transformed, in a form that is not known to be undone in the same way by all: another
    /// transform than 1, 2 and 3, components that are not interleaved, not three, or of other than 8
    /// or 16 bits, or an image not labelled `RGB`. Or it comes after a scan, and names another transform
    /// than the one undone there. In
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the codestream has a color transform of Hewlett-Packard, by the segment at byte {offset}, \
         that is not supported for this image"
    )]
    ColorTransform {
        /// Where the marker APP8 of the segment is.
        offset: u64,
    },

    /// The codestream has another number of components than the data set declares, and does not say
    /// what they mean: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the codestream has {codestream} components, and Samples per Pixel (0028,0002) is {declared}"
    )]
    ComponentCount {
        /// Samples per Pixel (0028,0002).
        declared: u16,
        /// The number of components by the frame header.
        codestream: u16,
    },

    /// The frame is labelled with an interpretation in which pixels share samples, and which has no
    /// counterpart where they do not: `YBR_PARTIAL_422`. In
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "a decoded frame cannot be {photometric_interpretation}, in which pixels share samples"
    )]
    SharedSamples {
        /// Photometric Interpretation (0028,0004).
        photometric_interpretation: PhotometricInterpretation,
    },

    /// The data set declares floating-point samples, which JPEG-LS does not have, or a frame to encode
    /// has them: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the samples of JPEG-LS are integers, and those of the image are floating-point numbers"
    )]
    FloatingPoint,

    /// PS3.5 §8.2.3 does not permit the frame to encode in JPEG-LS Lossless: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "a frame of {photometric_interpretation} with {} samples of {bits_stored} bits is not \
         permitted in JPEG-LS Lossless (PS3.5 §8.2.3)",
        if *.sample_type == SampleType::Signed { "signed" } else { "unsigned" }
    )]
    NotPermitted {
        /// Photometric Interpretation (0028,0004).
        photometric_interpretation: PhotometricInterpretation,
        /// Bits Stored (0028,0101).
        bits_stored: u16,
        /// What the samples are, by Pixel Representation (0028,0103).
        sample_type: SampleType,
    },

    /// The samples of the frame to encode have a precision or a cell that JPEG-LS does not have: PS3.5
    /// Table 8.2.3-1 has 2 to 16 Bits Stored in cells of 8 or 16. In
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "samples of {bits_stored} bits in cells of {bits_allocated} cannot be JPEG-LS, which has 2 to \
         16 bits stored in cells of 8 or 16 (PS3.5 Table 8.2.3-1)"
    )]
    Precision {
        /// Bits Allocated (0028,0100).
        bits_allocated: u16,
        /// Bits Stored (0028,0101).
        bits_stored: u16,
    },
}

impl From<SyntaxError> for JpegLsError {
    fn from(error: SyntaxError) -> Self {
        match error {
            SyntaxError::NoStart => Self::NoStart,
            SyntaxError::NoMarker { offset } => Self::NoMarker { offset },
            SyntaxError::UnexpectedMarker { marker, offset } => {
                Self::UnexpectedMarker { marker, offset }
            }
            SyntaxError::SegmentLength { marker, offset } => Self::SegmentLength { marker, offset },
            SyntaxError::InvalidParameter {
                parameter,
                value,
                offset,
            } => Self::InvalidParameter {
                parameter,
                value: value.into(),
                offset,
            },
            SyntaxError::RestartOrder {
                expected,
                found,
                offset,
            } => Self::RestartOrder {
                expected,
                found,
                offset,
            },
        }
    }
}

/// Of a frame that an encoder refuses.
impl From<Refused> for JpegLsError {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::FloatingPoint => Self::FloatingPoint,
            Refused::Precision {
                bits_allocated,
                bits_stored,
            } => Self::Precision {
                bits_allocated,
                bits_stored,
            },
            Refused::NotPermitted {
                photometric_interpretation,
                bits_stored,
                sample_type,
            } => Self::NotPermitted {
                photometric_interpretation,
                bits_stored,
                sample_type,
            },
        }
    }
}
