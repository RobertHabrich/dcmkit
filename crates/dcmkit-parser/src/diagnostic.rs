//! What a recovering read reports (REQ-PARSE-0012): each defect with a stable code, the byte
//! offset it is at, and the path of the element that was being decoded.

use std::fmt;

use dcmkit_core::Tag;
use dcmkit_dictionary::tags::{ITEM, ITEM_DELIMITATION_ITEM, SEQUENCE_DELIMITATION_ITEM};
use dcmkit_encoding::{DecodeError, WarningKind};
use dcmkit_object::DicomFile;

use crate::error::{ParseError, TokenError};
use crate::materialize::{Stream, StreamKind};

/// The stable code of a defect that reading can meet: what a [`Diagnostic`] reports, and what
/// [`ParseError::code`] classifies an error as.
///
/// Every code has a number that does not change: a code is never renumbered and a number is
/// never reused, so a code stored today means the same to a later version of the library. Its
/// text form ([`Display`](fmt::Display)) is `P` and the number in four digits, such as `P0101`;
/// [`ErrorCode::from_number`] maps a number back. The hundreds group the codes: `P00xx` the file
/// as a whole (PS3.10 §7.1) and the source it is read from, `P01xx` decoding a header or value (PS3.5 §7.1, Annex A.5), `P02xx`
/// the structure of sequences, items and encapsulated Pixel Data (PS3.5 §7.5, Annex A.4), and
/// `P03xx` departures from the encoding rules that only strict reading reports.
///
/// # Examples
/// ```
/// use dcmkit_parser::{ErrorCode, ParseError};
///
/// let error = ParseError::MissingMagic { offset: 128 };
/// assert_eq!(error.code(), ErrorCode::MissingMagic);
/// assert_eq!(error.code().to_string(), "P0002");
/// assert_eq!(ErrorCode::from_number(2), Some(ErrorCode::MissingMagic));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
#[repr(u16)]
pub enum ErrorCode {
    /// The input is too short for the File Preamble and `DICM` magic
    /// ([`ParseError::Truncated`]).
    Truncated = 1,
    /// No `DICM` magic after the File Preamble ([`ParseError::MissingMagic`]).
    MissingMagic = 2,
    /// A bare data set that does not read in any one encoding
    /// ([`ParseError::UnrecognizedEncoding`]).
    UnrecognizedEncoding = 3,
    /// The File Meta Information Group Length (0002,0000) is absent or malformed
    /// ([`ParseError::MissingGroupLength`]).
    MissingGroupLength = 4,
    /// The Transfer Syntax UID (0002,0010) is absent or names an unsupported transfer syntax
    /// ([`ParseError::UnsupportedTransferSyntax`]).
    UnsupportedTransferSyntax = 5,
    /// Reading or seeking in the source failed ([`ParseError::Io`]).
    Io = 6,

    /// The input — or the File Meta Information group, or an inflated data set — ends inside a
    /// header or before the end of a value, item or sequence that its length declares
    /// ([`DecodeError::UnexpectedEof`]).
    UnexpectedEof = 101,
    /// The VR field does not spell a known VR ([`DecodeError::UnknownVr`]).
    UnknownVr = 102,
    /// An undefined length where none is allowed ([`DecodeError::UndefinedLengthUnsupported`]).
    UndefinedLengthUnsupported = 103,
    /// A delimitation item with a non-zero length ([`DecodeError::DelimiterWithLength`]).
    DelimiterWithLength = 104,
    /// A deflated data set's stream ends before its final block
    /// ([`DecodeError::TruncatedDeflateStream`]).
    TruncatedDeflateStream = 105,
    /// A deflated data set is not a raw `deflate` stream
    /// ([`DecodeError::CorruptDeflateStream`]).
    CorruptDeflateStream = 106,
    /// A deflated data set inflates past the limit ([`DecodeError::InflatedSizeExceeded`]).
    InflatedSizeExceeded = 107,
    /// A decoding error without a code of its own: [`DecodeError`] may gain variants, and each
    /// reads as this until it is given one.
    Decode = 199,

    /// An item outside a sequence ([`TokenError::UnexpectedItem`]).
    UnexpectedItem = 201,
    /// A delimitation item with nothing to close ([`TokenError::UnexpectedDelimiter`]).
    UnexpectedDelimiter = 202,
    /// A data element directly inside a sequence ([`TokenError::ElementInSequence`]).
    ElementInSequence = 203,
    /// A data element inside encapsulated Pixel Data ([`TokenError::ElementInPixelData`]).
    ElementInPixelData = 204,
    /// An offset table or fragment of undefined length
    /// ([`TokenError::FragmentWithUndefinedLength`]).
    FragmentWithUndefinedLength = 205,
    /// Encapsulated Pixel Data without a Basic Offset Table ([`TokenError::MissingOffsetTable`]).
    MissingOffsetTable = 206,
    /// A Basic Offset Table that is not a whole number of entries
    /// ([`ParseError::InvalidOffsetTable`]).
    InvalidOffsetTable = 207,
    /// An element or item running past the end of the item or sequence enclosing it
    /// ([`TokenError::ExceedsEnclosingLength`]).
    ExceedsEnclosingLength = 208,
    /// The input ends inside an undefined-length sequence
    /// ([`TokenError::UnterminatedSequence`]).
    UnterminatedSequence = 209,
    /// The input ends inside an undefined-length item ([`TokenError::UnterminatedItem`]).
    UnterminatedItem = 210,
    /// The input ends inside encapsulated Pixel Data ([`TokenError::UnterminatedPixelData`]).
    UnterminatedPixelData = 211,
    /// Sequences nested deeper than the reader supports ([`TokenError::NestingTooDeep`]).
    NestingTooDeep = 212,
    /// A token where the data-set structure does not allow it
    /// ([`ParseError::UnexpectedToken`]).
    UnexpectedToken = 213,

    /// A value of odd length ([`WarningKind::OddLength`]), read strictly.
    OddLength = 301,
    /// A deflated data set whose stream has odd length and ends the input without its trailing
    /// NULL byte ([`WarningKind::MissingDeflatePad`]), read strictly.
    MissingDeflatePad = 302,
    /// Bytes after the end of a deflated data set's stream other than the NULL byte that pads one
    /// of odd length ([`WarningKind::DataAfterDeflateStream`]), read strictly.
    DataAfterDeflateStream = 303,
    /// A File Meta Information whose Group Length (0002,0000) does not end it
    /// ([`WarningKind::FileMetaGroupLengthMismatch`]), read strictly and recovering: a strict
    /// read that does not recover fails with the error the group meets when read as long as the
    /// Group Length says.
    FileMetaGroupLengthMismatch = 304,
    /// A File Meta Information without its Group Length (0002,0000)
    /// ([`WarningKind::MissingFileMetaGroupLength`]), read strictly and recovering: a strict read
    /// that does not recover fails with [`ParseError::MissingGroupLength`].
    MissingFileMetaGroupLength = 305,
    /// A File Meta Information in Implicit VR Little Endian
    /// ([`WarningKind::FileMetaNotExplicitVrLittleEndian`]), read strictly and recovering: a
    /// strict read that does not recover fails with the error its first element meets when read
    /// as Explicit VR.
    FileMetaNotExplicitVrLittleEndian = 306,
    /// A departure from the encoding rules without a code of its own: [`WarningKind`] may gain
    /// variants, and each reads as this until it is given one.
    NonConformant = 399,
}

impl ErrorCode {
    /// Every code, in the order of their numbers.
    pub const ALL: &'static [Self] = &[
        Self::Truncated,
        Self::MissingMagic,
        Self::UnrecognizedEncoding,
        Self::MissingGroupLength,
        Self::UnsupportedTransferSyntax,
        Self::Io,
        Self::UnexpectedEof,
        Self::UnknownVr,
        Self::UndefinedLengthUnsupported,
        Self::DelimiterWithLength,
        Self::TruncatedDeflateStream,
        Self::CorruptDeflateStream,
        Self::InflatedSizeExceeded,
        Self::Decode,
        Self::UnexpectedItem,
        Self::UnexpectedDelimiter,
        Self::ElementInSequence,
        Self::ElementInPixelData,
        Self::FragmentWithUndefinedLength,
        Self::MissingOffsetTable,
        Self::InvalidOffsetTable,
        Self::ExceedsEnclosingLength,
        Self::UnterminatedSequence,
        Self::UnterminatedItem,
        Self::UnterminatedPixelData,
        Self::NestingTooDeep,
        Self::UnexpectedToken,
        Self::OddLength,
        Self::MissingDeflatePad,
        Self::DataAfterDeflateStream,
        Self::FileMetaGroupLengthMismatch,
        Self::MissingFileMetaGroupLength,
        Self::FileMetaNotExplicitVrLittleEndian,
        Self::NonConformant,
    ];

    /// The code's number, which never changes.
    #[must_use]
    pub const fn number(self) -> u16 {
        self as u16
    }

    /// The code numbered `number`, if there is one.
    #[must_use]
    pub fn from_number(number: u16) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|code| code.number() == number)
    }

    /// Whether the defect is input that ends too soon: before what a header, a length or an
    /// undefined-length sequence or item says is still to come, as a truncated file's does. The
    /// "input" may also be the File Meta Information group, as long as (0002,0000) declares it,
    /// or the inflated data set of a deflated file. A [`Diagnostic`] of such a code is located
    /// where that input ends.
    #[must_use]
    pub const fn is_end_of_input(self) -> bool {
        matches!(
            self,
            Self::Truncated
                | Self::UnexpectedEof
                | Self::TruncatedDeflateStream
                | Self::UnterminatedSequence
                | Self::UnterminatedItem
                | Self::UnterminatedPixelData
        )
    }

    /// The code of a decoding error.
    fn of_decode(error: &DecodeError) -> Self {
        match error {
            DecodeError::UnexpectedEof => Self::UnexpectedEof,
            DecodeError::UnknownVr(_) => Self::UnknownVr,
            DecodeError::UndefinedLengthUnsupported => Self::UndefinedLengthUnsupported,
            DecodeError::DelimiterWithLength { .. } => Self::DelimiterWithLength,
            DecodeError::TruncatedDeflateStream => Self::TruncatedDeflateStream,
            DecodeError::CorruptDeflateStream => Self::CorruptDeflateStream,
            DecodeError::InflatedSizeExceeded { .. } => Self::InflatedSizeExceeded,
            _ => Self::Decode,
        }
    }

    /// The code of a departure from the encoding rules.
    fn of_warning(kind: WarningKind) -> Self {
        match kind {
            WarningKind::OddLength { .. } => Self::OddLength,
            WarningKind::MissingDeflatePad => Self::MissingDeflatePad,
            WarningKind::DataAfterDeflateStream { .. } => Self::DataAfterDeflateStream,
            WarningKind::FileMetaGroupLengthMismatch { .. } => Self::FileMetaGroupLengthMismatch,
            WarningKind::MissingFileMetaGroupLength => Self::MissingFileMetaGroupLength,
            WarningKind::FileMetaNotExplicitVrLittleEndian => {
                Self::FileMetaNotExplicitVrLittleEndian
            }
            _ => Self::NonConformant,
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "P{:04}", self.number())
    }
}

impl ParseError {
    /// The stable code of this error.
    #[must_use]
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Truncated { .. } => ErrorCode::Truncated,
            Self::MissingMagic { .. } => ErrorCode::MissingMagic,
            Self::UnrecognizedEncoding { .. } => ErrorCode::UnrecognizedEncoding,
            Self::MissingGroupLength { .. } => ErrorCode::MissingGroupLength,
            Self::UnsupportedTransferSyntax { .. } => ErrorCode::UnsupportedTransferSyntax,
            Self::UnexpectedToken { .. } => ErrorCode::UnexpectedToken,
            Self::InvalidOffsetTable { .. } => ErrorCode::InvalidOffsetTable,
            Self::Decode { source, .. } => ErrorCode::of_decode(source),
            Self::NonConformant(warning) => ErrorCode::of_warning(warning.kind),
            Self::Token(error) => error.code(),
            Self::Io { .. } => ErrorCode::Io,
        }
    }
}

impl TokenError {
    /// The stable code of this error.
    #[must_use]
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Decode { source, .. } => ErrorCode::of_decode(source),
            Self::UnexpectedItem { .. } => ErrorCode::UnexpectedItem,
            Self::UnexpectedDelimiter { .. } => ErrorCode::UnexpectedDelimiter,
            Self::ElementInSequence { .. } => ErrorCode::ElementInSequence,
            Self::ElementInPixelData { .. } => ErrorCode::ElementInPixelData,
            Self::FragmentWithUndefinedLength { .. } => ErrorCode::FragmentWithUndefinedLength,
            Self::MissingOffsetTable { .. } => ErrorCode::MissingOffsetTable,
            Self::ExceedsEnclosingLength { .. } => ErrorCode::ExceedsEnclosingLength,
            Self::UnterminatedSequence { .. } => ErrorCode::UnterminatedSequence,
            Self::UnterminatedItem { .. } => ErrorCode::UnterminatedItem,
            Self::UnterminatedPixelData { .. } => ErrorCode::UnterminatedPixelData,
            Self::NonConformant(warning) => ErrorCode::of_warning(warning.kind),
            Self::NestingTooDeep { .. } => ErrorCode::NestingTooDeep,
            Self::Io { .. } => ErrorCode::Io,
        }
    }
}

/// Where in a data set's tree of sequences and items something is: the steps from the top level
/// down to it, written as DCMTK writes paths — `(0008,1140)[1].(0008,1155)` is Referenced SOP
/// Instance UID in the second item of Referenced Image Sequence. Items count from zero. The
/// items of encapsulated Pixel Data are its Basic Offset Table, item 0, and then its fragments
/// (PS3.5 Annex A.4).
///
/// A [`Diagnostic`]'s path names what was being decoded. That is usually a data element, but may
/// be an item (a path ending in `[n]`), a stray item or delimitation tag (a path ending in
/// `(FFFE,E000)` or the like), or, where the input ended before a tag, the sequence or item it
/// ended in. The empty path is the data set as a whole.
///
/// # Examples
/// ```
/// use dcmkit_dictionary::tags;
/// use dcmkit_parser::{PathStep, TagPath};
///
/// let path = TagPath::new(vec![
///     PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
///     PathStep::Item(1),
///     PathStep::Tag(tags::REFERENCED_SOP_INSTANCE_UID),
/// ]);
/// assert_eq!(path.to_string(), "(0008,1140)[1].(0008,1155)");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct TagPath {
    steps: Vec<PathStep>,
}

/// One step of a [`TagPath`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathStep {
    /// The data element with this tag, in the data set or item the steps before lead to.
    Tag(Tag),
    /// The item with this index, from zero, of the sequence or encapsulated Pixel Data the step
    /// before names.
    Item(usize),
}

impl TagPath {
    /// The path of `steps`, outermost first.
    #[must_use]
    pub const fn new(steps: Vec<PathStep>) -> Self {
        Self { steps }
    }

    /// The steps, outermost first.
    #[must_use]
    pub fn steps(&self) -> &[PathStep] {
        &self.steps
    }

    /// Whether the path has no steps: the data set as a whole.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// What the last step names, for a diagnostic's message.
    fn innermost(&self) -> String {
        match self.steps.last() {
            Some(PathStep::Tag(tag)) if *tag == ITEM => "an item".to_owned(),
            Some(PathStep::Tag(tag))
                if *tag == ITEM_DELIMITATION_ITEM || *tag == SEQUENCE_DELIMITATION_ITEM =>
            {
                "a delimitation item".to_owned()
            }
            Some(PathStep::Tag(tag)) => format!("data element {tag}"),
            Some(PathStep::Item(_)) => "an item".to_owned(),
            None => "an element".to_owned(),
        }
    }
}

impl FromIterator<PathStep> for TagPath {
    fn from_iter<I: IntoIterator<Item = PathStep>>(steps: I) -> Self {
        Self::new(steps.into_iter().collect())
    }
}

impl fmt::Display for TagPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, step) in self.steps.iter().enumerate() {
            match step {
                PathStep::Tag(tag) if index == 0 => write!(f, "{tag}")?,
                PathStep::Tag(tag) => write!(f, ".{tag}")?,
                PathStep::Item(item) => write!(f, "[{item}]")?,
            }
        }
        Ok(())
    }
}

/// A defect met by [`read_file_recovering`](crate::read_file_recovering): what it is, where in
/// the input, and what was being decoded. A failure of the source itself
/// ([`ErrorCode::Io`]) is reported the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    /// What is wrong.
    pub code: ErrorCode,
    /// Where: the byte offset of the element, item or delimiter at fault — or, when the input
    /// ends too soon ([`ErrorCode::is_end_of_input`]), the offset where it ends, so a truncated
    /// file's diagnostic is located where it was cut. Within a deflated data set, a position in
    /// the inflated stream (PS3.5 Annex A.5), as for [`ParseError::offset`] — except for what
    /// follows the deflated stream ([`ErrorCode::MissingDeflatePad`],
    /// [`ErrorCode::DataAfterDeflateStream`]), located where the stream ends in the input.
    pub offset: u64,
    /// What was being decoded.
    pub path: TagPath,
    /// A description for people, naming the offsets involved. Its wording may change; the
    /// `code` is what to match on.
    pub message: String,
}

impl Diagnostic {
    /// The diagnostic of `error`, met in `stream` while decoding what `path` names.
    pub(crate) fn of(error: &ParseError, path: TagPath, stream: Stream) -> Self {
        let code = error.code();
        let offset = if code.is_end_of_input() {
            stream.end
        } else {
            error.offset()
        };
        let message = message(error, &path, stream);
        Self {
            code,
            offset,
            path,
            message,
        }
    }
}

/// The message of `error`'s diagnostic: the error's own, except that input ending too soon is
/// described from where it ends.
fn message(error: &ParseError, path: &TagPath, stream: Stream) -> String {
    if !error.code().is_end_of_input() {
        return error.to_string();
    }
    let input = match stream.kind {
        StreamKind::Input => "the input",
        StreamKind::MetaGroup => "the File Meta Information group",
        StreamKind::Inflated => "the inflated data set",
    };
    let ends = format!("{input} ends at byte offset {}", stream.end);
    match error {
        // Only the File Meta Information is read as a whole rather than token by token.
        ParseError::Decode {
            offset,
            source: DecodeError::UnexpectedEof,
        } if path.is_empty() => {
            format!("{ends}, inside the File Meta Information group at byte offset {offset}")
        }
        ParseError::Decode {
            offset,
            source: DecodeError::TruncatedDeflateStream,
        } => format!("{ends}, inside the deflated data set at byte offset {offset}"),
        ParseError::Decode { offset, .. }
        | ParseError::Token(TokenError::Decode { offset, .. }) => {
            format!(
                "{ends}, inside {} at byte offset {offset}",
                path.innermost()
            )
        }
        ParseError::Token(TokenError::UnterminatedSequence { opened_at }) => format!(
            "{ends}, inside the undefined-length sequence opened at byte offset {opened_at}"
        ),
        ParseError::Token(TokenError::UnterminatedItem { opened_at }) => {
            format!("{ends}, inside the undefined-length item opened at byte offset {opened_at}")
        }
        ParseError::Token(TokenError::UnterminatedPixelData { opened_at }) => {
            format!("{ends}, inside the encapsulated pixel data opened at byte offset {opened_at}")
        }
        _ => format!("{ends}: {error}"),
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            write!(f, "{}: {}", self.code, self.message)
        } else {
            write!(f, "{} {}: {}", self.code, self.path, self.message)
        }
    }
}

/// What [`read_file_recovering`](crate::read_file_recovering) read: the file as far as it is
/// readable, and what is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RecoveredFile<'a> {
    /// The file, decoded up to the defect reading stopped at, if it stopped. A sequence or
    /// encapsulated Pixel Data that reading stopped inside is kept with the items or fragments
    /// decoded before the defect, and the item it stopped inside with the elements decoded before
    /// it; an element whose own header or value is at fault is left out. Defects read past leave
    /// no trace in the file except where their diagnostic says.
    pub file: DicomFile<'a>,
    /// The defects met, in the order met, which is input order: each one read past, then, if
    /// reading stopped, the one it stopped at. Empty when the input reads without a defect, as
    /// it does with [`read_file_with`](crate::read_file_with), which then returns the same file.
    pub diagnostics: Vec<Diagnostic>,
    /// Where reading stopped, if it did: the byte offset of the first input not decoded into
    /// [`file`](Self::file) — of the element, item or delimiter at fault, or where the input
    /// ended inside an undefined-length sequence or item. Within a deflated data set, a position
    /// in the inflated stream. `None` when reading went on to the end.
    pub stopped_at: Option<u64>,
}

impl RecoveredFile<'_> {
    /// Whether reading went on to the end of the input, reading past any defects.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.stopped_at.is_none()
    }

    /// Detaches the result from the buffer it was read from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> RecoveredFile<'static> {
        RecoveredFile {
            file: self.file.into_owned(),
            diagnostics: self.diagnostics,
            stopped_at: self.stopped_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ErrorCode, PathStep, TagPath};
    use crate::error::{EncodingPart, ParseError, TokenError};
    use dcmkit_core::Tag;
    use dcmkit_dictionary::tags;
    use dcmkit_encoding::{ConformanceWarning, DecodeError, WarningKind};

    #[test]
    fn codes_are_numbered_once_and_spelled_with_four_digits() {
        // Covers: REQ-PARSE-0012
        let numbers: Vec<u16> = ErrorCode::ALL.iter().map(|code| code.number()).collect();
        assert!(
            numbers.windows(2).all(|pair| pair[0] < pair[1]),
            "ascending and unique: {numbers:?}"
        );
        for &code in ErrorCode::ALL {
            assert_eq!(ErrorCode::from_number(code.number()), Some(code));
        }
        assert_eq!(ErrorCode::from_number(0), None);
        assert_eq!(ErrorCode::UnexpectedEof.to_string(), "P0101");
        assert_eq!(ErrorCode::Truncated.to_string(), "P0001");
    }

    #[test]
    fn the_numbers_are_the_documented_ones() {
        // Covers: REQ-PARSE-0012
        // Stored codes must keep their meaning: these never change.
        let fixed = [
            (ErrorCode::Truncated, 1),
            (ErrorCode::MissingMagic, 2),
            (ErrorCode::UnrecognizedEncoding, 3),
            (ErrorCode::MissingGroupLength, 4),
            (ErrorCode::UnsupportedTransferSyntax, 5),
            (ErrorCode::Io, 6),
            (ErrorCode::UnexpectedEof, 101),
            (ErrorCode::UnknownVr, 102),
            (ErrorCode::UndefinedLengthUnsupported, 103),
            (ErrorCode::DelimiterWithLength, 104),
            (ErrorCode::TruncatedDeflateStream, 105),
            (ErrorCode::CorruptDeflateStream, 106),
            (ErrorCode::InflatedSizeExceeded, 107),
            (ErrorCode::Decode, 199),
            (ErrorCode::UnexpectedItem, 201),
            (ErrorCode::UnexpectedDelimiter, 202),
            (ErrorCode::ElementInSequence, 203),
            (ErrorCode::ElementInPixelData, 204),
            (ErrorCode::FragmentWithUndefinedLength, 205),
            (ErrorCode::MissingOffsetTable, 206),
            (ErrorCode::InvalidOffsetTable, 207),
            (ErrorCode::ExceedsEnclosingLength, 208),
            (ErrorCode::UnterminatedSequence, 209),
            (ErrorCode::UnterminatedItem, 210),
            (ErrorCode::UnterminatedPixelData, 211),
            (ErrorCode::NestingTooDeep, 212),
            (ErrorCode::UnexpectedToken, 213),
            (ErrorCode::OddLength, 301),
            (ErrorCode::MissingDeflatePad, 302),
            (ErrorCode::DataAfterDeflateStream, 303),
            (ErrorCode::FileMetaGroupLengthMismatch, 304),
            (ErrorCode::MissingFileMetaGroupLength, 305),
            (ErrorCode::FileMetaNotExplicitVrLittleEndian, 306),
            (ErrorCode::NonConformant, 399),
        ];
        assert_eq!(fixed.len(), ErrorCode::ALL.len(), "every code is pinned");
        for (code, number) in fixed {
            assert_eq!(code.number(), number, "{code:?}");
        }
    }

    #[test]
    fn every_error_has_its_own_listed_code() {
        // Covers: REQ-PARSE-0012
        let decode = |source| ParseError::Decode { offset: 0, source };
        let token = |error| ParseError::Token(error);
        let warning =
            ConformanceWarning::new(0, tags::PATIENT_NAME, WarningKind::OddLength { length: 3 });
        let part = EncodingPart::Dataset;
        let ts = tags::TRANSFER_SYNTAX_UID;
        let missing_pad = ConformanceWarning::new(0, ts, WarningKind::MissingDeflatePad);
        let after_stream =
            ConformanceWarning::new(0, ts, WarningKind::DataAfterDeflateStream { length: 2 });
        let meta = |kind| {
            let warning =
                ConformanceWarning::new(132, tags::FILE_META_INFORMATION_GROUP_LENGTH, kind);
            ParseError::NonConformant(warning)
        };
        let errors = [
            ParseError::Truncated { offset: 0 },
            ParseError::MissingMagic { offset: 0 },
            ParseError::UnrecognizedEncoding { offset: 0, part },
            ParseError::MissingGroupLength { offset: 0 },
            ParseError::UnsupportedTransferSyntax {
                offset: 0,
                uid: None,
            },
            ParseError::Io {
                offset: 0,
                kind: std::io::ErrorKind::Other,
                message: String::new(),
            },
            decode(DecodeError::UnexpectedEof),
            decode(DecodeError::UnknownVr(*b"??")),
            decode(DecodeError::UndefinedLengthUnsupported),
            decode(DecodeError::DelimiterWithLength {
                tag: tags::ITEM_DELIMITATION_ITEM,
                length: 1,
            }),
            decode(DecodeError::TruncatedDeflateStream),
            decode(DecodeError::CorruptDeflateStream),
            decode(DecodeError::InflatedSizeExceeded { limit: 0 }),
            token(TokenError::UnexpectedItem { offset: 0 }),
            token(TokenError::UnexpectedDelimiter {
                offset: 0,
                tag: tags::ITEM_DELIMITATION_ITEM,
            }),
            token(TokenError::ElementInSequence {
                offset: 0,
                tag: tags::PATIENT_NAME,
            }),
            token(TokenError::ElementInPixelData {
                offset: 0,
                tag: tags::PATIENT_NAME,
            }),
            token(TokenError::FragmentWithUndefinedLength { offset: 0 }),
            token(TokenError::MissingOffsetTable { offset: 0 }),
            ParseError::InvalidOffsetTable { offset: 0 },
            token(TokenError::ExceedsEnclosingLength { offset: 0, end: 0 }),
            token(TokenError::UnterminatedSequence { opened_at: 0 }),
            token(TokenError::UnterminatedItem { opened_at: 0 }),
            token(TokenError::UnterminatedPixelData { opened_at: 0 }),
            token(TokenError::NestingTooDeep { offset: 0 }),
            ParseError::UnexpectedToken { offset: 0 },
            ParseError::NonConformant(warning),
            ParseError::NonConformant(missing_pad),
            ParseError::NonConformant(after_stream),
            meta(WarningKind::FileMetaGroupLengthMismatch {
                declared: 0,
                actual: 2,
            }),
            meta(WarningKind::MissingFileMetaGroupLength),
            meta(WarningKind::FileMetaNotExplicitVrLittleEndian),
        ];
        let codes: Vec<ErrorCode> = errors.iter().map(ParseError::code).collect();
        // All but the two fallbacks, each once.
        assert_eq!(codes.len(), ErrorCode::ALL.len() - 2);
        for code in ErrorCode::ALL {
            let count = codes.iter().filter(|c| *c == code).count();
            let fallback = matches!(code, ErrorCode::Decode | ErrorCode::NonConformant);
            assert_eq!(count, usize::from(!fallback), "{code:?}");
        }
        assert_eq!(
            token(TokenError::Decode {
                offset: 0,
                source: DecodeError::UnknownVr(*b"??")
            })
            .code(),
            ErrorCode::UnknownVr,
            "the same defect has the same code whichever error carries it"
        );
        assert_eq!(
            token(TokenError::NonConformant(warning)).code(),
            ErrorCode::OddLength
        );
        assert_eq!(
            token(TokenError::Io {
                offset: 0,
                kind: std::io::ErrorKind::Other,
                message: String::new(),
            })
            .code(),
            ErrorCode::Io
        );
    }

    #[test]
    fn paths_are_written_as_dcmtk_writes_them() {
        // Covers: REQ-PARSE-0012
        let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
        let path: TagPath = [
            PathStep::Tag(sequence),
            PathStep::Item(0),
            PathStep::Tag(sequence),
            PathStep::Item(12),
            PathStep::Tag(tags::REFERENCED_SOP_INSTANCE_UID),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            path.to_string(),
            "(0008,1140)[0].(0008,1140)[12].(0008,1155)"
        );
        assert_eq!(
            TagPath::new(vec![PathStep::Tag(tags::PIXEL_DATA), PathStep::Item(0)]).to_string(),
            "(7FE0,0010)[0]"
        );
        assert_eq!(
            TagPath::new(vec![
                PathStep::Tag(sequence),
                PathStep::Tag(Tag::new(0x0009, 0x1001))
            ])
            .to_string(),
            "(0008,1140).(0009,1001)",
            "an element found directly inside a sequence"
        );
        assert_eq!(TagPath::default().to_string(), "");
        assert!(TagPath::default().is_empty());
    }
}
