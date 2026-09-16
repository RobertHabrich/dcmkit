use dicom_encoding::DecodeError;

/// An error reading a Part-10 DICOM file. Reading never panics on malformed input.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ParseError {
    /// The input is too short to contain the 128-byte preamble and "DICM" magic.
    #[error("input is too short for a Part-10 preamble and magic")]
    Truncated,

    /// The four bytes after the preamble were not "DICM".
    #[error("missing 'DICM' magic after the 128-byte preamble")]
    MissingMagic,

    /// The File Meta Information Group Length (0002,0000) was absent or malformed.
    #[error("missing or malformed File Meta Information Group Length (0002,0000)")]
    MissingGroupLength,

    /// The declared transfer syntax is missing or not supported yet. Carries the UID, if present.
    #[error("unsupported or missing transfer syntax: {0:?}")]
    UnsupportedTransferSyntax(Option<String>),

    /// An item or delimiter appeared where a data element was expected.
    #[error("unexpected item or delimiter at byte offset {offset}")]
    UnexpectedToken {
        /// Byte offset of the offending tag within the file.
        offset: u64,
    },

    /// A data element could not be decoded.
    #[error(transparent)]
    Decode(#[from] DecodeError),
}
