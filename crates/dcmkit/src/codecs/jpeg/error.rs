//! What is wrong with a JPEG codestream.

use crate::codecs::encode::Refused;
use crate::codecs::markers::SyntaxError;
use crate::codecs::{PhotometricInterpretation, SampleType};

/// What [`JpegDecoder`](crate::codecs::JpegDecoder),
/// [`JpegBaselineEncoder`](crate::codecs::JpegBaselineEncoder) and
/// [`JpegLosslessEncoder`](crate::codecs::JpegLosslessEncoder) put into a
/// [`CodecError`](crate::codecs::CodecError), and
/// [`JpegEncapsulator`](crate::codecs::JpegEncapsulator) into an
/// [`EncapsulateJpegError`](crate::codecs::EncapsulateJpegError). An `offset` is that of a byte of the
/// codestream, counted from 0; of a marker, that of its byte `FF`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JpegError {
    /// The codestream does not start with the marker SOI (T.81 §B.2.1): in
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

    /// All components are in a scan, and the codestream ends without the marker EOI, as one that was cut
    /// off in its last scan does: what
    /// [`JpegEncapsulator`](crate::codecs::JpegEncapsulator) refuses. The decoder takes such a
    /// codestream, if its image is complete.
    #[error("the codestream of {codestream_len} bytes ends without its end of image (EOI, FFD9)")]
    NoEnd {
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

    /// A marker is where it cannot be, or is reserved: in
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

    /// A parameter of a marker segment has a value it cannot have: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("{parameter} at byte {offset} is {value}, which it cannot be")]
    InvalidParameter {
        /// The parameter, with its symbol in T.81.
        parameter: &'static str,
        /// Its value.
        value: u16,
        /// Where it is.
        offset: u64,
    },

    /// The frame header does not state the number of lines, and no DNL segment (T.81 §B.2.5) after
    /// the first scan does: in [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream does not state its number of lines")]
    NoNumberOfLines,

    /// A Huffman table has more codes than there can be of their lengths (T.81 Annex C): in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the Huffman table at byte {offset} has more codes than there can be")]
    HuffmanTable {
        /// Where the table is.
        offset: u64,
    },

    /// A scan uses a Huffman table that no DHT segment before it defines: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error(
        "the scan at byte {offset} uses the Huffman table {destination} of class {class}, which is \
         not defined"
    )]
    NoHuffmanTable {
        /// The class of the table, Tc: 0 for the DC coefficients and for a lossless process, 1 for
        /// the AC coefficients.
        class: u8,
        /// The destination of the table.
        destination: u8,
        /// Where the marker SOS of the scan is.
        offset: u64,
    },

    /// A component of a DCT process uses a quantization table that no DQT segment before its scan
    /// defines: in [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error(
        "the scan at byte {offset} uses the quantization table {destination}, which is not defined"
    )]
    NoQuantizationTable {
        /// The destination of the table.
        destination: u8,
        /// Where the marker SOS of the scan is.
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

    /// The restart interval of a lossless scan is no whole number of rows of MCUs, as it has to be
    /// (T.81 §H.1.1), and is shorter than the scan: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error(
        "the restart interval of the scan at byte {offset} is {interval}, no multiple of the {row} \
         MCUs of a row"
    )]
    RestartInterval {
        /// The restart interval, in MCUs.
        interval: u16,
        /// The MCUs of a row.
        row: u32,
        /// Where the marker SOS of the scan is.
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

    /// The entropy-coded data has bits that are no code of the Huffman table: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("there is no Huffman code for the bits at byte {offset}")]
    InvalidCode {
        /// The byte in which the bits start.
        offset: u64,
    },

    /// The entropy-coded data of a DCT process has a code whose value is for no coefficient that its
    /// block can have: past the 64 there are, or of a category that coefficients of the precision do
    /// not reach (T.81 §F.1.2). The code for 16 zeros is one only where it goes past them, not where it
    /// is for the last 16. In [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the Huffman code at byte {offset} is for a coefficient that the block cannot have")]
    InvalidCoefficient {
        /// The byte in which the code starts.
        offset: u64,
    },

    /// The codestream is too short for its image, whatever is in it: in a lossless process a sample
    /// takes at least a bit, and in a DCT process a block of 64 at least two. Nothing was allocated
    /// for the image. In
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream of {codestream_len} bytes cannot hold the {samples} samples it states")]
    CannotHold {
        /// The samples of the image: rows by columns by components, fewer for a component that is
        /// subsampled.
        samples: u64,
        /// The bytes of the codestream.
        codestream_len: u64,
    },

    /// The entropy-coded data of a scan, or of a restart interval in it, ends too early: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("a scan ends at byte {offset} with {actual} of its {needed} samples")]
    TooShort {
        /// Where the data ends: with a marker, or the codestream.
        offset: u64,
        /// The samples of the scan, those that only complete its last MCUs not counted.
        needed: u64,
        /// The samples there are up to that byte: in a DCT process those of the complete blocks.
        actual: u64,
    },

    /// The codestream is of a process that is not decoded, such as a progressive one, one with
    /// arithmetic coding, or JPEG-LS: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("{}, by its marker FF{marker:02X} at byte {offset}, is not supported", process_name(*marker).unwrap_or("the process"))]
    Process {
        /// The second byte of the marker that shows it: of the frame header (SOF), or DAC, DHP or
        /// EXP.
        marker: u8,
        /// Where the marker is.
        offset: u64,
    },

    /// Components are sampled at different rates, which PS3.5 Table 8.2.1-2 does not permit for a
    /// lossless process: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("a component of a lossless codestream has other sampling factors, at byte {offset}")]
    Subsampled {
        /// Where the factors are, in the frame header, of the first component whose are not those of
        /// the one before it.
        offset: u64,
    },

    /// The frame header states a number of lines, and a DNL segment after the first scan another
    /// one: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the number of lines is {lines} in the frame header, and redefined as {redefined} at byte \
         {offset}"
    )]
    LinesRedefined {
        /// The number of lines by the frame header.
        lines: u16,
        /// That by the DNL segment.
        redefined: u16,
        /// Where the marker DNL is.
        offset: u64,
    },

    /// The codestream has another number of components than the data set declares, and does not say
    /// what they mean (PS3.5 §8.2.1): in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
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
    /// counterpart where they do not, as in a decoded frame: `YBR_PARTIAL_422`. PS3.5 §8.2.1 has it
    /// for no JPEG transfer syntax. In
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "a decoded frame cannot be {photometric_interpretation}, in which pixels share samples"
    )]
    SharedSamples {
        /// Photometric Interpretation (0028,0004).
        photometric_interpretation: PhotometricInterpretation,
    },

    /// The data set declares floating-point samples, which JPEG does not have, or a frame to encode has
    /// them: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the samples of JPEG are integers, and those of the image are floating-point numbers")]
    FloatingPoint,

    /// PS3.5 §8.2.1 does not permit the frame to encode in the transfer syntax, and it is not one that
    /// the encoder converts: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "a frame of {photometric_interpretation} with {} samples of {bits_stored} bits is not \
         permitted in this JPEG transfer syntax (PS3.5 §8.2.1)",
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

    /// The samples of the frame to encode have a precision or a cell that JPEG Lossless does not have:
    /// T.81 §B.2.2 has precisions of 2 to 16 bits, and PS3.5 Table 8.2.1-2 cells of 8 or 16, so that one
    /// bit stored is refused as well, though the table has it. In
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "samples of {bits_stored} bits in cells of {bits_allocated} cannot be JPEG Lossless, which \
         has 2 to 16 bits stored in cells of 8 or 16 (T.81 §B.2.2, PS3.5 Table 8.2.1-2)"
    )]
    Precision {
        /// Bits Allocated (0028,0100).
        bits_allocated: u16,
        /// Bits Stored (0028,0101).
        bits_stored: u16,
    },

    /// The quality asked of an encoder is not from 1 to 100: what
    /// [`JpegBaselineEncoder::with_quality`](crate::codecs::JpegBaselineEncoder::with_quality)
    /// returns.
    #[error("a quality of {quality} is not from 1 to 100")]
    Quality {
        /// The quality.
        quality: u8,
    },
}

impl From<SyntaxError> for JpegError {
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
                value,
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
impl From<Refused> for JpegError {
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

/// The process that the marker with the second byte `marker` stands for, of those not decoded
/// (T.81 Table B.1; of T.87, SOF55).
pub(super) fn process_name(marker: u8) -> Option<&'static str> {
    Some(match marker {
        0xC2 => "progressive JPEG",
        0xC5..=0xC7 | 0xDE | 0xDF => "hierarchical JPEG",
        0xC9 => "extended sequential JPEG with arithmetic coding",
        0xCA => "progressive JPEG with arithmetic coding",
        0xCB => "lossless JPEG with arithmetic coding",
        0xCD..=0xCF => "hierarchical JPEG with arithmetic coding",
        0xCC => "JPEG with arithmetic coding",
        0xF7 => "JPEG-LS",
        _ => return None,
    })
}
