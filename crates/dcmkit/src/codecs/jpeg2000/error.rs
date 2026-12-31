//! What is wrong with a JPEG 2000 codestream.

use crate::codecs::{CodecError, PhotometricInterpretation, SampleType};

/// What [`Jpeg2000Decoder`](crate::codecs::Jpeg2000Decoder) and
/// [`Jpeg2000Encoder`](crate::codecs::Jpeg2000Encoder) put into a [`CodecError`]. An `offset` is
/// that of a byte of the compressed frame, counted from 0; of a marker, that of its byte `FF`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Jpeg2000Error {
    /// The codestream does not start with the marker SOC, nor with the signature of a JP2 file: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream does not start with SOC (FF4F)")]
    NoStart,

    /// A box of the JP2 file around the codestream has a length that it cannot have: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the box of the JP2 file at byte {offset} has a wrong length")]
    BoxLength {
        /// Where the box starts.
        offset: u64,
    },

    /// The JP2 file has no box with a codestream: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the JP2 file has no codestream")]
    NoCodestream,

    /// The codestream ends within a header, or before the end that a tile-part states: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream of {codestream_len} bytes ends within its headers or a tile-part")]
    Truncated {
        /// The bytes of the codestream, with those of a JP2 file around it.
        codestream_len: u64,
    },

    /// There is something else where a marker should be: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("there is no marker at byte {offset}")]
    NoMarker {
        /// Where it should be.
        offset: u64,
    },

    /// A marker is where it cannot be, or there a second time: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the marker FF{marker:02X} at byte {offset} cannot be there")]
    UnexpectedMarker {
        /// The second byte of the marker.
        marker: u8,
        /// Where the marker is.
        offset: u64,
    },

    /// A header has no segment of this marker, which each needs: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the main header has no segment of the marker FF{marker:02X}")]
    MissingSegment {
        /// The second byte of the marker.
        marker: u8,
    },

    /// A marker segment does not have the length its content takes, or segments PPM or PPT together not that
    /// of the packet headers they are for (T.800 §A.7.4, §A.7.5): in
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
        /// The parameter, with its symbol in T.800.
        parameter: &'static str,
        /// Its value.
        value: u32,
        /// Where it is.
        offset: u64,
    },

    /// The codestream has no tile-part of a tile: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error("the codestream has no data of the tile {tile} of {tiles}")]
    MissingTile {
        /// The tile, counted from 0.
        tile: u32,
        /// How many there are, by the size of the image and that of a tile.
        tiles: u32,
    },

    /// The data of a tile ends before its last packet, or has not even a byte for each: in
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed). A 0 at the end that may be padding is
    /// not counted, as [`Jpeg2000Decoder`](crate::codecs::Jpeg2000Decoder) says.
    #[error("the {len} bytes of the tile {tile} do not hold its {packets} packets")]
    MissingPackets {
        /// The tile, counted from 0.
        tile: u32,
        /// The packets of the tile: one for each layer of each precinct.
        packets: u64,
        /// The bytes of its data.
        len: u64,
    },

    /// The coded data are not as an encoder can have made them: a packet header states what cannot be, the data
    /// of a code block end in `FF` (T.800 §B.10.7), or a code block has a wrong segmentation symbol, by which
    /// some encoders make damage show (T.800 §D.5).
    /// So the samples would be wrong. In
    /// [`CodecError::Malformed`](crate::codecs::CodecError::Malformed).
    #[error(
        "the coded data of the tile {tile}, component {component}, resolution level {resolution}, are \
         damaged: {damage}"
    )]
    DamagedData {
        /// The tile, counted from 0.
        tile: u32,
        /// The component, counted from 0.
        component: u16,
        /// The resolution level, 0 for the lowest one.
        resolution: u8,
        /// What cannot be.
        damage: &'static str,
    },

    /// The codestream is one of High-Throughput JPEG 2000 (T.814): in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the codestream is High-Throughput JPEG 2000, by the segment at byte {offset}")]
    HighThroughput {
        /// Where the marker of the segment is that says so.
        offset: u64,
    },

    /// The codestream needs an extension of JPEG 2000 Part 2 (T.801): in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the codestream needs an extension of JPEG 2000 Part 2, by the segment at byte \
         {offset}"
    )]
    Extension {
        /// Where the marker of the segment is that says so.
        offset: u64,
    },

    /// A component is not sampled at each pixel: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the component {component} is subsampled")]
    Subsampled {
        /// The component, counted from 0.
        component: u16,
    },

    /// The samples have more than 16 bits: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the samples have {precision} bits, over 16")]
    Precision {
        /// The bits of a sample.
        precision: u8,
    },

    /// A component has samples of another precision than the first, or signed ones where that has not,
    /// or the other way round: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the component {component} has samples of another precision or sign than the first")]
    DifferingComponents {
        /// The component, counted from 0.
        component: u16,
    },

    /// The codestream has a multiple component transformation, which is one of three colors, and more
    /// components than that: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the codestream transforms the colors of an image of {components} components")]
    ColorTransform {
        /// How many there are.
        components: u16,
    },

    /// Finding the packets and the code blocks in them, by how the headers cut the image, takes far
    /// longer than decoding an image of this size does: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    ///
    /// No image cut as is usual is near that.
    #[error("finding the packets of the image takes {steps} steps, over {limit} for its size")]
    TooManySteps {
        /// How many steps it takes, or how many a part of it does.
        steps: u64,
        /// How many it may take, by the number of samples.
        limit: u64,
    },

    /// The image is cut into far more code blocks than one of its size usually is, which can take far
    /// longer to decode than its samples: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error("the image has {blocks} code blocks, over {limit} for its size")]
    TooManyBlocks {
        /// The code blocks of all tiles, components and resolution levels.
        blocks: u64,
        /// How many there may be, by the number of samples.
        limit: u64,
    },

    /// The codestream has another number of components than the data set declares, and does not say
    /// what they mean: in [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the codestream has {codestream} components, and Samples per Pixel (0028,0002) is \
         {declared}"
    )]
    ComponentCount {
        /// Samples per Pixel (0028,0002).
        declared: u16,
        /// The number of components by the codestream.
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

    /// The data set declares floating-point samples, which JPEG 2000 does not have: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "the samples of JPEG 2000 are integers, and those of the image are floating-point \
         numbers"
    )]
    FloatingPoint,

    /// The frame to encode has a Photometric Interpretation that PS3.5 Table 8.2.4-1 does not permit for
    /// native samples, or not with samples of this type: in
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "a frame of {photometric_interpretation} with {} samples of {bits_stored} bits is not \
         permitted in JPEG 2000 Lossless (PS3.5 §8.2.4)",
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

    /// The samples of the frame to encode are over 16 bits, or in a cell that PS3.5 Table 8.2.4-1 does not
    /// permit for the interpretation: 1 bit is for grayscale only, and a palette has cells of 8 or 16. In
    /// [`CodecError::Unsupported`](crate::codecs::CodecError::Unsupported).
    #[error(
        "{photometric_interpretation} samples of {bits_stored} bits in cells of {bits_allocated} are not \
         encoded as JPEG 2000, which has up to 16 bits stored, in the cells of PS3.5 Table 8.2.4-1"
    )]
    SampleSize {
        /// Photometric Interpretation (0028,0004).
        photometric_interpretation: PhotometricInterpretation,
        /// Bits Allocated (0028,0100).
        bits_allocated: u16,
        /// Bits Stored (0028,0101).
        bits_stored: u16,
    },
}

/// An error of the codec as the one its variant says it is in.
impl From<Jpeg2000Error> for CodecError {
    fn from(error: Jpeg2000Error) -> Self {
        match error {
            Jpeg2000Error::HighThroughput { .. }
            | Jpeg2000Error::Extension { .. }
            | Jpeg2000Error::Subsampled { .. }
            | Jpeg2000Error::Precision { .. }
            | Jpeg2000Error::DifferingComponents { .. }
            | Jpeg2000Error::ColorTransform { .. }
            | Jpeg2000Error::TooManySteps { .. }
            | Jpeg2000Error::TooManyBlocks { .. }
            | Jpeg2000Error::ComponentCount { .. }
            | Jpeg2000Error::SharedSamples { .. }
            | Jpeg2000Error::FloatingPoint
            | Jpeg2000Error::NotPermitted { .. }
            | Jpeg2000Error::SampleSize { .. } => Self::unsupported(error),
            _ => Self::malformed(error),
        }
    }
}
