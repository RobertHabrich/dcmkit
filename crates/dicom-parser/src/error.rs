use dicom_core::Tag;
use dicom_encoding::DecodeError;

/// An error in the structure of a data-set byte stream, reported by [`TokenReader`] with the byte
/// offset where it was detected (PS3.5 §7.5). Reading never panics on malformed input.
///
/// [`TokenReader`]: crate::TokenReader
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TokenError {
    /// A header or value could not be decoded at `offset`.
    #[error("{source} at byte offset {offset}")]
    Decode {
        /// Byte offset of the token being decoded.
        offset: u64,
        /// The underlying decoding error.
        source: DecodeError,
    },

    /// An Item (FFFE,E000) appeared outside a sequence.
    #[error("item outside a sequence at byte offset {offset}")]
    UnexpectedItem {
        /// Byte offset of the item tag.
        offset: u64,
    },

    /// An Item Delimitation Item (FFFE,E00D) or Sequence Delimitation Item (FFFE,E0DD) appeared
    /// without a matching open undefined-length item or sequence.
    #[error("unexpected delimiter {tag} at byte offset {offset}")]
    UnexpectedDelimiter {
        /// Byte offset of the delimiter tag.
        offset: u64,
        /// The delimiter tag.
        tag: Tag,
    },

    /// A data element appeared directly inside a sequence, where only items are allowed
    /// (PS3.5 §7.5.1).
    #[error("data element {tag} directly inside a sequence at byte offset {offset}")]
    ElementInSequence {
        /// Byte offset of the element tag.
        offset: u64,
        /// The element tag.
        tag: Tag,
    },

    /// An element or item with a defined length runs past the end of the defined-length item or
    /// sequence enclosing it.
    #[error(
        "length of the element or item at byte offset {offset} exceeds its enclosing end {end}"
    )]
    ExceedsEnclosingLength {
        /// Byte offset of the offending element or item tag.
        offset: u64,
        /// Byte offset at which the enclosing item or sequence ends.
        end: u64,
    },

    /// The input ended inside an undefined-length sequence that was never closed by a Sequence
    /// Delimitation Item.
    #[error("input ended inside the undefined-length sequence opened at byte offset {opened_at}")]
    UnterminatedSequence {
        /// Byte offset of the sequence element's tag.
        opened_at: u64,
    },

    /// The input ended inside an undefined-length item that was never closed by an Item
    /// Delimitation Item.
    #[error("input ended inside the undefined-length item opened at byte offset {opened_at}")]
    UnterminatedItem {
        /// Byte offset of the item tag.
        opened_at: u64,
    },

    /// Sequences are nested deeper than the reader supports (see
    /// [`TokenReader::MAX_DEPTH`](crate::TokenReader::MAX_DEPTH)).
    #[error("sequences nested too deeply at byte offset {offset}")]
    NestingTooDeep {
        /// Byte offset of the item or sequence that would exceed the limit.
        offset: u64,
    },
}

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

    /// A token appeared where the data-set structure does not allow it.
    #[error("unexpected token at byte offset {offset}")]
    UnexpectedToken {
        /// Byte offset of the offending tag within the file.
        offset: u64,
    },

    /// A data element could not be decoded.
    #[error(transparent)]
    Decode(#[from] DecodeError),

    /// The data-set structure is malformed.
    #[error(transparent)]
    Token(#[from] TokenError),
}
