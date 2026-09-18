/// An error decoding DICOM data. Decoding never panics on malformed input; it returns one of these.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The input ended before a complete tag, VR, length, or value could be read.
    #[error("unexpected end of input")]
    UnexpectedEof,

    /// The two-byte VR field did not spell a known VR code.
    #[error("unknown VR code {0:?}")]
    UnknownVr([u8; 2]),

    /// A value used the undefined length `0xFFFFFFFF` with a VR other than SQ or UN; encapsulated
    /// pixel data is not supported yet (#21).
    #[error("undefined-length values are only supported for SQ and UN")]
    UndefinedLengthUnsupported,

    /// An Item Delimitation Item or Sequence Delimitation Item carried a non-zero length, which
    /// the standard requires to be zero (PS3.5 §7.5.2, Table 7.5-3).
    #[error("delimitation item {tag} has non-zero length {length}")]
    DelimiterWithLength {
        /// The delimitation tag.
        tag: dicom_core::Tag,
        /// The length field's value.
        length: u32,
    },
}

/// An error encoding DICOM data.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The value is longer than the element's length field can express.
    #[error("value length {length} exceeds the maximum for VR {vr}")]
    ValueTooLong {
        /// The VR code of the offending element.
        vr: &'static str,
        /// The value length in bytes.
        length: usize,
    },
}
