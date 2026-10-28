//! Stable codes for the defects reading can meet (REQ-PARSE-0012), by which errors are
//! classified.

use std::fmt;

use dicom_encoding::{DecodeError, WarningKind};

use crate::error::{ParseError, TokenError};

/// The stable code of a defect that reading can meet: what [`ParseError::code`] classifies an
/// error as.
///
/// Every code has a number that does not change: a code is never renumbered and a number is
/// never reused, so a code stored today means the same to a later version of the library. Its
/// text form ([`Display`](fmt::Display)) is `P` and the number in four digits, such as `P0101`;
/// [`ErrorCode::from_number`] maps a number back. The hundreds group the codes: `P00xx` the file
/// as a whole (PS3.10 §7.1), `P01xx` decoding a header or value (PS3.5 §7.1, Annex A.5), `P02xx`
/// the structure of sequences, items and encapsulated Pixel Data (PS3.5 §7.5, Annex A.4), and
/// `P03xx` departures from the encoding rules that only strict reading reports.
///
/// # Examples
/// ```
/// use dicom_parser::{ErrorCode, ParseError};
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
    /// or the inflated data set of a deflated file.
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;
    use crate::error::{ParseError, TokenError};
    use dicom_dictionary::tags;
    use dicom_encoding::{ConformanceWarning, DecodeError, WarningKind};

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
        let errors = [
            ParseError::Truncated { offset: 0 },
            ParseError::MissingMagic { offset: 0 },
            ParseError::UnrecognizedEncoding { offset: 0 },
            ParseError::MissingGroupLength { offset: 0 },
            ParseError::UnsupportedTransferSyntax {
                offset: 0,
                uid: None,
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
    }
}
