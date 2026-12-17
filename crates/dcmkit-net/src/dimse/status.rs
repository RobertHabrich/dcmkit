//! The status of a response and the fields that explain it (PS3.7 Annex C).

use std::fmt;

use dcmkit_core::Tag;

use crate::text::Text;

/// The status of a response (PS3.7 Annex C): the exact 16-bit code, whatever it is.
///
/// The constants are the codes PS3.7 itself fixes. Every Pending code, and every code from A000H to
/// CFFFH, belongs to a service class (PS3.4). The other codes of the form 01xx and 02xx are
/// reserved for the standard, and those outside the table of Annex C are not to be used.
///
/// ```
/// use dcmkit_net::dimse::{Status, StatusClass};
///
/// assert_eq!(Status::SOP_CLASS_NOT_SUPPORTED.code(), 0x0122);
/// assert_eq!(Status::from_code(0xA700).class(), StatusClass::Failure);
/// assert_eq!(Status::from_code(0xA700).to_string(), "A700H");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Status(u16);

/// What a [`Status`] says about its operation: the Status Classes of PS3.7 Annex C.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatusClass {
    /// The operation completed successfully.
    Success,
    /// The operation continues, and more responses follow.
    Pending,
    /// The operation was canceled.
    Cancel,
    /// The operation completed, with a deviation.
    Warning,
    /// The operation failed and was not performed.
    Failure,
    /// The code is in none of the classes. "Implementations shall not use" such a code (PS3.7
    /// Annex C), so it cannot be sent.
    Unassigned,
}

impl Status {
    /// 0000H, Success (PS3.7 §C.1.1).
    pub const SUCCESS: Self = Self(0x0000);
    /// FE00H, Cancel (PS3.7 §C.3.1).
    pub const CANCEL: Self = Self(0xFE00);
    /// 0107H, Attribute List warning (PS3.7 §C.4.2).
    pub const ATTRIBUTE_LIST_WARNING: Self = Self(0x0107);
    /// 0116H, Attribute Value out of range: a warning (PS3.7 §C.4.3).
    pub const ATTRIBUTE_VALUE_OUT_OF_RANGE: Self = Self(0x0116);
    /// 0122H, Refused: SOP Class not supported (PS3.7 §C.5.6).
    pub const SOP_CLASS_NOT_SUPPORTED: Self = Self(0x0122);
    /// 0119H, Class-Instance conflict (PS3.7 §C.5.7).
    pub const CLASS_INSTANCE_CONFLICT: Self = Self(0x0119);
    /// 0111H, Duplicate SOP Instance (PS3.7 §C.5.8).
    pub const DUPLICATE_SOP_INSTANCE: Self = Self(0x0111);
    /// 0210H, Duplicate invocation: the Message ID is in use (PS3.7 §C.5.9).
    pub const DUPLICATE_INVOCATION: Self = Self(0x0210);
    /// 0115H, Invalid argument value (PS3.7 §C.5.10).
    pub const INVALID_ARGUMENT_VALUE: Self = Self(0x0115);
    /// 0106H, Invalid Attribute Value (PS3.7 §C.5.11).
    pub const INVALID_ATTRIBUTE_VALUE: Self = Self(0x0106);
    /// 0117H, Invalid SOP Instance: its UID violates the UID construction rules (PS3.7
    /// §C.5.12).
    pub const INVALID_SOP_INSTANCE: Self = Self(0x0117);
    /// 0120H, Missing Attribute (PS3.7 §C.5.13).
    pub const MISSING_ATTRIBUTE: Self = Self(0x0120);
    /// 0121H, Missing Attribute Value (PS3.7 §C.5.14).
    pub const MISSING_ATTRIBUTE_VALUE: Self = Self(0x0121);
    /// 0212H, Mistyped argument (PS3.7 §C.5.15).
    pub const MISTYPED_ARGUMENT: Self = Self(0x0212);
    /// 0114H, No such argument (PS3.7 §C.5.16).
    pub const NO_SUCH_ARGUMENT: Self = Self(0x0114);
    /// 0105H, No such Attribute (PS3.7 §C.5.17).
    pub const NO_SUCH_ATTRIBUTE: Self = Self(0x0105);
    /// 0113H, No such Event Type (PS3.7 §C.5.18).
    pub const NO_SUCH_EVENT_TYPE: Self = Self(0x0113);
    /// 0112H, No such SOP Instance (PS3.7 §C.5.19).
    pub const NO_SUCH_SOP_INSTANCE: Self = Self(0x0112);
    /// 0118H, No such SOP Class (PS3.7 §C.5.20).
    pub const NO_SUCH_SOP_CLASS: Self = Self(0x0118);
    /// 0110H, Processing Failure (PS3.7 §C.5.21).
    pub const PROCESSING_FAILURE: Self = Self(0x0110);
    /// 0213H, Resource limitation (PS3.7 §C.5.22).
    pub const RESOURCE_LIMITATION: Self = Self(0x0213);
    /// 0211H, Unrecognized operation (PS3.7 §C.5.23).
    pub const UNRECOGNIZED_OPERATION: Self = Self(0x0211);
    /// 0123H, No such Action Type (PS3.7 §C.5.24).
    pub const NO_SUCH_ACTION_TYPE: Self = Self(0x0123);
    /// 0124H, Refused: Not authorized (PS3.7 §C.5.25).
    pub const NOT_AUTHORIZED: Self = Self(0x0124);

    /// The status with this code.
    #[must_use]
    pub const fn from_code(code: u16) -> Self {
        Self(code)
    }

    /// The code.
    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    /// The class of the code, by the table of PS3.7 Annex C.
    #[must_use]
    pub const fn class(self) -> StatusClass {
        match self.0 {
            0x0000 => StatusClass::Success,
            0x0001 | 0x0107 | 0x0116 | 0xB000..=0xBFFF => StatusClass::Warning,
            0x0100..=0x02FF | 0xA000..=0xAFFF | 0xC000..=0xCFFF => StatusClass::Failure,
            0xFE00 => StatusClass::Cancel,
            0xFF00 | 0xFF01 => StatusClass::Pending,
            _ => StatusClass::Unassigned,
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04X}H", self.0)
    }
}

impl fmt::Debug for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Status({self})")
    }
}

/// The fields of a response that explain its status (PS3.7 Annex C). All are optional.
///
/// A fault in one of them is no reason to lose the response: it is kept as [`Detail::Invalid`].
/// Such a detail cannot be sent.
///
/// Annex C names these fields with some statuses only, but does not forbid them with the others.
/// So they are read and sent with any.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct StatusDetail {
    /// Offending Element (0000,0901): the elements in which the error was detected.
    pub offending_elements: Option<Detail<Vec<Tag>>>,
    /// Error Comment (0000,0902): a description of the error.
    pub error_comment: Option<Detail<ErrorComment>>,
    /// Error ID (0000,0903): an error code of the application's own.
    pub error_id: Option<Detail<u16>>,
}

impl StatusDetail {
    /// No detail.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// These details with an Offending Element, which needs one tag or more to be sent.
    #[must_use]
    pub fn with_offending_elements(mut self, tags: impl IntoIterator<Item = Tag>) -> Self {
        self.offending_elements = Some(Detail::Valid(tags.into_iter().collect()));
        self
    }

    /// These details with an Error Comment.
    #[must_use]
    pub fn with_error_comment(mut self, comment: ErrorComment) -> Self {
        self.error_comment = Some(Detail::Valid(comment));
        self
    }

    /// These details with an Error ID.
    #[must_use]
    pub fn with_error_id(mut self, id: u16) -> Self {
        self.error_id = Some(Detail::Valid(id));
        self
    }
}

/// The value of a field of a [`StatusDetail`], or what a peer has sent instead of one.
///
/// Decoding gives `Invalid` only for bytes that are no value of the field. `Debug` and `Display`
/// show them escaped, and the first 64 at most.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Detail<T> {
    /// A value as the standard defines it.
    Valid(T),
    /// The bytes received, padding included: a list of tags whose length is 0 or no multiple of
    /// 4, an Error ID that is not 2 bytes long, or a comment that is no [`ErrorComment`].
    Invalid(Vec<u8>),
}

impl<T> Detail<T> {
    /// The value, or `None` for a malformed one.
    #[must_use]
    pub const fn valid(&self) -> Option<&T> {
        match self {
            Self::Valid(value) => Some(value),
            Self::Invalid(_) => None,
        }
    }
}

impl<T: fmt::Display> fmt::Display for Detail<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Valid(value) => value.fmt(f),
            Self::Invalid(bytes) => fmt::Debug::fmt(&Text(bytes), f),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Detail<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Valid(value) => f.debug_tuple("Valid").field(value).finish(),
            Self::Invalid(bytes) => f.debug_tuple("Invalid").field(&Text(bytes)).finish(),
        }
    }
}

/// The text of an Error Comment (0000,0902): at most 64 printable ASCII characters without a
/// backslash.
///
/// Its VR is LO (PS3.5 §6.2), but "only characters from the Default Character Repertoire may be
/// used" (PS3.7 Annex C), so there are no escape sequences either. Leading and trailing spaces
/// are padding, and no part of it. It may be empty.
///
/// ```
/// use dcmkit_net::dimse::{ErrorComment, ErrorCommentError};
///
/// assert_eq!(ErrorComment::new("disk full ")?.as_str(), "disk full");
/// let error = ErrorComment::new("C:\\").unwrap_err();
/// assert_eq!(error, ErrorCommentError::Character { byte: b'\\', offset: 2 });
/// # Ok::<(), ErrorCommentError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ErrorComment(String);

impl ErrorComment {
    /// The most characters a comment can have.
    pub const MAX_LEN: usize = 64;

    /// The comment in `text`, without the spaces around it.
    ///
    /// # Errors
    ///
    /// [`ErrorCommentError`] if it is too long, or has a character a comment cannot have.
    pub fn new(text: &str) -> Result<Self, ErrorCommentError> {
        let start = text.len() - text.trim_start_matches(' ').len();
        let comment = text.trim_matches(' ');
        if comment.len() > Self::MAX_LEN {
            return Err(ErrorCommentError::TooLong { len: comment.len() });
        }
        for (at, byte) in comment.bytes().enumerate() {
            if !matches!(byte, 0x20..=0x7E) || byte == b'\\' {
                let offset = start + at;
                return Err(ErrorCommentError::Character { byte, offset });
            }
        }
        Ok(Self(comment.to_owned()))
    }

    /// The text, without spaces around it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ErrorComment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}

/// Why a text is no Error Comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum ErrorCommentError {
    /// More than 64 characters, the spaces around them not counted.
    #[error("error comment is {len} bytes long, more than the maximum of 64")]
    TooLong {
        /// The length in bytes, without the spaces around it.
        len: usize,
    },

    /// A control character, a backslash, or a byte outside ASCII.
    #[error("invalid character {byte:#04x} at offset {offset} of the error comment")]
    Character {
        /// The offending byte.
        byte: u8,
        /// Where it occurs, a byte position in the text given.
        offset: usize,
    },
}
