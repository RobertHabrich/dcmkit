use std::io;

use crate::core::Tag;
use crate::encoding::{ConformanceWarning, DecodeError, EncodeError};

/// An error in the structure of a data-set byte stream, reported by [`TokenReader`] with the byte
/// offset where it was detected (PS3.5 §7.5). Reading never panics on malformed input.
///
/// [`TokenReader`]: crate::parser::TokenReader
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

    /// A data element appeared inside encapsulated pixel data, where only the offset table and
    /// fragment items are allowed (PS3.5 Annex A.4).
    #[error("data element {tag} inside encapsulated pixel data at byte offset {offset}")]
    ElementInPixelData {
        /// Byte offset of the element tag.
        offset: u64,
        /// The element tag.
        tag: Tag,
    },

    /// An offset table or fragment item of encapsulated pixel data used the undefined length;
    /// both are byte runs with defined lengths (PS3.5 Annex A.4, Tables A.4-1 and A.4-2).
    #[error("pixel data fragment with undefined length at byte offset {offset}")]
    FragmentWithUndefinedLength {
        /// Byte offset of the item tag.
        offset: u64,
    },

    /// Encapsulated pixel data was closed before its Basic Offset Table item, which is required
    /// even when empty (PS3.5 Annex A.4).
    #[error("encapsulated pixel data without a Basic Offset Table, closed at byte offset {offset}")]
    MissingOffsetTable {
        /// Byte offset of the Sequence Delimitation Item.
        offset: u64,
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

    /// The input ended inside encapsulated pixel data that was never closed by a Sequence
    /// Delimitation Item.
    #[error("input ended inside the encapsulated pixel data opened at byte offset {opened_at}")]
    UnterminatedPixelData {
        /// Byte offset of the Pixel Data element's tag.
        opened_at: u64,
    },

    /// A departure from the encoding rules, met by a reader set to be strict
    /// ([`TokenReader::with_strict`](crate::parser::TokenReader::with_strict)); a lenient one
    /// records it as a warning instead.
    #[error("not conformant: {0}")]
    NonConformant(ConformanceWarning),

    /// Sequences are nested deeper than the reader supports (see
    /// [`TokenReader::MAX_DEPTH`](crate::parser::TokenReader::MAX_DEPTH)).
    #[error("sequences nested too deeply at byte offset {offset}")]
    NestingTooDeep {
        /// Byte offset of the item or sequence that would exceed the limit.
        offset: u64,
    },

    /// The source failed. Reading from a slice never does; [`read_file_from`] does, and reports
    /// this as [`ParseError::Io`].
    ///
    /// [`read_file_from`]: crate::parser::read_file_from
    #[error("I/O error at byte offset {offset}: {message}")]
    Io {
        /// Byte offset of what was being read.
        offset: u64,
        /// What kind of failure it was.
        kind: io::ErrorKind,
        /// The failure as the source described it.
        message: String,
    },
}

/// An error reading a DICOM file. Reading never panics on malformed input, and every error
/// carries the byte offset in the input where it was detected: see [`ParseError::offset`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ParseError {
    /// The input is too short to contain the 128-byte preamble and "DICM" magic.
    #[error("input ends at byte offset {offset}, too short for a Part-10 preamble and magic")]
    Truncated {
        /// The input's length: where it ends.
        offset: u64,
    },

    /// The four bytes after the preamble were not "DICM".
    #[error("missing 'DICM' magic at byte offset {offset}, after the 128-byte preamble")]
    MissingMagic {
        /// Where the magic belongs: byte 128.
        offset: u64,
    },

    /// Input without the Part-10 header, read as a bare data set on request, whose first
    /// elements do not read as a data set in exactly one of Implicit VR Little Endian, Explicit
    /// VR Little Endian and Explicit VR Big Endian: it is no data set, or not recognizably one.
    /// `part` names the part whose first elements those are: the leading group-0002 elements, at
    /// offset 0, or the data set, at offset 0 where no such elements lead it and else where they
    /// end.
    #[error(
        "no Part-10 header, and the {part} at byte offset {offset}: its first elements do not \
         read as a data set in any one encoding"
    )]
    UnrecognizedEncoding {
        /// Where the unrecognized part starts: 0, or the end of leading group-0002 elements.
        offset: u64,
        /// The part whose encoding does not infer.
        part: EncodingPart,
    },

    /// The File Meta Information Group Length (0002,0000) was absent or malformed, in a strict
    /// read ([`ReadOptions::strict`](crate::parser::ReadOptions::strict)) or a group whose end
    /// cannot be found otherwise. A lenient read finds the end of the group at the first element of
    /// another group, and accepts the group with
    /// [`WarningKind::MissingFileMetaGroupLength`](crate::encoding::WarningKind::MissingFileMetaGroupLength).
    #[error(
        "missing or malformed File Meta Information Group Length (0002,0000) at byte offset \
         {offset}"
    )]
    MissingGroupLength {
        /// Where the group length belongs: byte 132, after the magic.
        offset: u64,
    },

    /// The declared transfer syntax is missing or not supported yet. One that is missing can be
    /// given ([`ReadOptions::transfer_syntax`](crate::parser::ReadOptions::transfer_syntax)).
    #[error("unsupported or missing transfer syntax {uid:?}, declared at byte offset {offset}")]
    UnsupportedTransferSyntax {
        /// Where the File Meta Information that declares it, or lacks it, starts.
        offset: u64,
        /// The Transfer Syntax UID (0002,0010), if present.
        uid: Option<String>,
    },

    /// A token appeared where the data-set structure does not allow it.
    #[error("unexpected token at byte offset {offset}")]
    UnexpectedToken {
        /// Byte offset of the offending tag within the file.
        offset: u64,
    },

    /// The Basic Offset Table of encapsulated pixel data is not a whole number of 32-bit entries
    /// (PS3.5 Annex A.4, Table A.4-1).
    #[error("Basic Offset Table at byte offset {offset} is not a multiple of 4 bytes")]
    InvalidOffsetTable {
        /// Byte offset of the offset table's item tag within the file.
        offset: u64,
    },

    /// A data element, or a deflated data set, could not be decoded.
    #[error("{source} at byte offset {offset}")]
    Decode {
        /// Where the element starts, or the deflated data set.
        offset: u64,
        /// The underlying decoding error.
        source: DecodeError,
    },

    /// A departure from the encoding rules, read with
    /// [`ReadOptions::strict`](crate::parser::ReadOptions::strict); lenient reading records it in
    /// [`DicomFile::warnings`](crate::object::DicomFile::warnings) instead.
    #[error("not conformant: {0}")]
    NonConformant(ConformanceWarning),

    /// The data-set structure is malformed.
    #[error(transparent)]
    Token(TokenError),

    /// Reading or seeking in the source failed ([`read_file_from`](crate::parser::read_file_from)
    /// and [`read_file_recovering_from`](crate::parser::read_file_recovering_from)): nothing is
    /// known about what is wrong with the input, if anything. Reading from a slice never fails with
    /// this.
    #[error("I/O error at byte offset {offset}: {message}")]
    Io {
        /// Where in the source reading had got to.
        offset: u64,
        /// What kind of failure it was.
        kind: io::ErrorKind,
        /// The failure as the source described it.
        message: String,
    },
}

impl ParseError {
    /// The byte offset in the input where the error was detected. Within a deflated data set,
    /// structural errors give positions within the inflated stream (PS3.5 Annex A.5), an error
    /// inflating it the position of the deflated stream, and a departure in what follows the
    /// stream ([`WarningKind::MissingDeflatePad`], [`WarningKind::DataAfterDeflateStream`]) the
    /// position in the input where the stream ends.
    ///
    /// [`WarningKind::MissingDeflatePad`]: crate::encoding::WarningKind::MissingDeflatePad
    /// [`WarningKind::DataAfterDeflateStream`]: crate::encoding::WarningKind::DataAfterDeflateStream
    #[must_use]
    pub fn offset(&self) -> u64 {
        match self {
            Self::Truncated { offset }
            | Self::MissingMagic { offset }
            | Self::UnrecognizedEncoding { offset, .. }
            | Self::MissingGroupLength { offset }
            | Self::UnsupportedTransferSyntax { offset, .. }
            | Self::UnexpectedToken { offset }
            | Self::InvalidOffsetTable { offset }
            | Self::Decode { offset, .. }
            | Self::Io { offset, .. } => *offset,
            Self::NonConformant(warning) => warning.offset,
            Self::Token(error) => error.offset(),
        }
    }
}

/// Which part of a bare data set (REQ-PARSE-0007) an encoding is inferred for, as named by an
/// error that it does not infer ([`ParseError::UnrecognizedEncoding`]) or that an edit changes it
/// ([`EditError::EncodingChanged`](crate::parser::EditError::EncodingChanged)).
///
/// Nothing declares the encoding of input without the Part-10 header: it is inferred from the
/// first elements of each part whose encoding is not named (PS3.5 §7). Leading group-0002
/// elements, as some such files have, are its File Meta Information (PS3.10 §7.1); where their
/// end is not found as a Part-10 file's is, their encoding is inferred from them. The data set
/// after them is inferred from its own first elements where they name no transfer syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EncodingPart {
    /// The group-0002 elements that lead a bare data set at offset 0: its File Meta Information
    /// (PS3.10 §7.1).
    MetaGroup,
    /// The data set (PS3.5 §7): at offset 0 where no group-0002 elements lead it, else where they
    /// end.
    Dataset,
}

impl std::fmt::Display for EncodingPart {
    /// The part in prose: "leading group 0002" or "data set".
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MetaGroup => "leading group 0002",
            Self::Dataset => "data set",
        })
    }
}

impl TokenError {
    /// The byte offset in the input where the error was detected.
    #[must_use]
    pub fn offset(&self) -> u64 {
        match self {
            Self::Decode { offset, .. }
            | Self::UnexpectedItem { offset }
            | Self::UnexpectedDelimiter { offset, .. }
            | Self::ElementInSequence { offset, .. }
            | Self::ElementInPixelData { offset, .. }
            | Self::FragmentWithUndefinedLength { offset }
            | Self::MissingOffsetTable { offset }
            | Self::ExceedsEnclosingLength { offset, .. }
            | Self::NestingTooDeep { offset }
            | Self::Io { offset, .. } => *offset,
            Self::UnterminatedSequence { opened_at }
            | Self::UnterminatedItem { opened_at }
            | Self::UnterminatedPixelData { opened_at } => *opened_at,
            Self::NonConformant(warning) => warning.offset,
        }
    }
}

impl From<TokenError> for ParseError {
    /// Wraps a token error, except that a strict reader's departure from the encoding rules and
    /// a failure of the source are parse errors of their own, [`ParseError::NonConformant`] and
    /// [`ParseError::Io`].
    fn from(error: TokenError) -> Self {
        match error {
            TokenError::NonConformant(warning) => Self::NonConformant(warning),
            TokenError::Io {
                offset,
                kind,
                message,
            } => Self::Io {
                offset,
                kind,
                message,
            },
            error => Self::Token(error),
        }
    }
}

/// An error writing a Part-10 DICOM file (PS3.10 §7).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// The data set has no SOP Class UID (0008,0016) — absent, empty, or not a plain value — to
    /// copy into Media Storage SOP Class UID (0002,0002), which is Type 1 (PS3.10 Table 7.1-1).
    #[error("data set has no SOP Class UID (0008,0016) for the File Meta Information")]
    MissingSopClassUid,

    /// The data set has no SOP Instance UID (0008,0018) — absent, empty, or not a plain value — to
    /// copy into Media Storage SOP Instance UID (0002,0003), which is Type 1 (PS3.10 Table 7.1-1).
    #[error("data set has no SOP Instance UID (0008,0018) for the File Meta Information")]
    MissingSopInstanceUid,

    /// A value of the File Meta Information or the data set, at any depth, was left unread
    /// ([`ReadOptions::defer_values_above`](crate::parser::ReadOptions::defer_values_above)), so
    /// there is nothing to write for it. Load it first
    /// ([`Dataset::load_deferred`](crate::object::Dataset::load_deferred)).
    #[error("the value of {tag} was left unread; load it before writing")]
    DeferredValue {
        /// The element's tag.
        tag: Tag,
    },

    /// The File Meta Information or the data set, or an item in it at any depth, was read in part
    /// ([`Dataset::unread_from`](crate::object::Dataset::unread_from)), so what would be written
    /// is not the whole of it, and would pass for it. Reading stopped at a defect
    /// ([`read_file_recovering`](crate::parser::read_file_recovering)) or before the tag it was
    /// asked to stop at ([`ReadOptions::stop_before`](crate::parser::ReadOptions::stop_before)). To
    /// write what was read all the same, clear the marks first
    /// ([`DicomFile::clear_unread`](crate::object::DicomFile::clear_unread)).
    #[error(
        "the file was read in part, its content from {from} on unread; clear the mark to write \
         it as it is"
    )]
    PartlyRead {
        /// The tag from which on elements may be unread, in the outermost data set or item that
        /// is marked so.
        from: Tag,
    },

    /// The file is a Media Storage Directory (DICOMDIR), which is written in Explicit VR Little
    /// Endian only (PS3.10 §8.6), and `uid` names another transfer syntax. Its data set holds a
    /// Directory Record Sequence (0004,1220), or (0002,0002) in its File Meta Information names the
    /// Media Storage Directory Storage SOP Class, as it still does when a recovering read has lost
    /// the sequence.
    #[error(
        "a Media Storage Directory is written in Explicit VR Little Endian only (PS3.10 §8.6), \
         not in transfer syntax {uid}"
    )]
    DirectoryTransferSyntax {
        /// The UID of the transfer syntax asked for.
        uid: &'static str,
    },

    /// An offset of a Media Storage Directory (DICOMDIR) that the writer cannot carry into the
    /// file it writes. The offsets name records by their position in the file (PS3.3 Table F.3-3),
    /// which writing changes, so the writer writes each offset anew as the position of the record
    /// it named: the record that was read where the offset points
    /// ([`Dataset::item_offset`](crate::object::Dataset::item_offset)). An offset that names no
    /// such record is not set to zero, nor guessed at.
    #[error("{tag} of {}: {problem}", match record {
        Some(index) => format!("directory record {index}"),
        None => "the data set".to_owned(),
    })]
    DirectoryOffset {
        /// The index in the Directory Record Sequence (0004,1220) of the record that holds the
        /// offset; `None` for the top-level data set, which holds (0004,1200) and (0004,1202).
        record: Option<usize>,
        /// The offset attribute: (0004,1200), (0004,1202), (0004,1400) or (0004,1420).
        tag: Tag,
        /// What is wrong with it.
        problem: DirectoryOffsetProblem,
    },

    /// There is no memory for the encoded data set, or for a deflated target the one to deflate. The
    /// deflated bytes themselves are not covered: a lack of memory for those aborts the process.
    #[error("there is no memory for the {needed} bytes the data set can take")]
    OutOfMemory {
        /// The most bytes that the data set takes, before it is deflated.
        needed: u64,
    },

    /// The File Meta Information or the data set could not be encoded.
    #[error(transparent)]
    Encode(#[from] EncodeError),
}

/// Why the writer cannot carry an offset of a Media Storage Directory into the file it writes:
/// what a [`WriteError::DirectoryOffset`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DirectoryOffsetProblem {
    /// It is not one 4-byte UL value (PS3.3 Table F.3-3): there is no telling what it names.
    #[error("not one 4-byte UL value")]
    NotOneUl,
    /// It names byte offset `offset`, where no directory record was read: broken in the input,
    /// or the record that was there replaced by one built in memory, which has no position.
    #[error("names byte offset {offset}, where no directory record was read")]
    NamesNoRecord {
        /// The offset it holds.
        offset: u32,
    },
    /// It names byte offset `offset`, where more than one record of the sequence says it was read:
    /// copies of one record, made in memory.
    #[error("names byte offset {offset}, where more than one directory record says it was read")]
    NamesSeveralRecords {
        /// The offset it holds.
        offset: u32,
    },
    /// The record it names is written at byte offset `position`, which a 4-byte offset cannot
    /// hold.
    #[error("names a record written at byte offset {position}, past what 4 bytes can hold")]
    BeyondFourGib {
        /// Where the record is written.
        position: u64,
    },
}
