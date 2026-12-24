//! The status of a response and the fields that explain it (PS3.7 Annex C).

use std::fmt;

use crate::core::Tag;

use crate::net::text::Text;

/// The status of a response (PS3.7 Annex C): the exact 16-bit code, whatever it is.
///
/// The constants are the codes PS3.7 itself fixes. Every Pending code, and every code from A000H to
/// CFFFH, belongs to a service class (PS3.4). The other codes of the form 01xx and 02xx are
/// reserved for the standard, and those outside the table of Annex C are not to be used.
///
/// ```
/// use dcmkit::net::dimse::{Status, StatusClass};
///
/// assert_eq!(Status::SOP_CLASS_NOT_SUPPORTED.code(), 0x0122);
/// assert_eq!(Status::from_code(0xA700).class(), StatusClass::Failure);
/// assert_eq!(Status::from_code(0xA700).to_string(), "A700H");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Status(u16);

/// What a [`Status`] says about its operation: the Status Classes of PS3.7 Annex C.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "PS3.7 Annex C has five classes, and `Unassigned` holds every other code"
)]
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

/// The DIMSE-C service a [`Status`] answers: the same code means different things to different
/// services, so [`Status::name`] needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DimseService {
    /// C-ECHO (PS3.7 §9.1.5), which has the statuses of PS3.7 Annex C only.
    Echo,
    /// C-STORE (PS3.7 §9.1.1, PS3.4 Table B.2-1).
    Store,
    /// C-FIND (PS3.4 Table C.4-1).
    Find,
    /// C-MOVE (PS3.4 Table C.4-2).
    Move,
    /// C-GET (PS3.4 Table C.4-3).
    Get,
}

impl StatusClass {
    /// The name of the class (PS3.7 Annex C).
    ///
    /// ```
    /// use dcmkit::net::dimse::StatusClass;
    ///
    /// assert_eq!(StatusClass::Warning.name(), "Warning");
    /// ```
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Success => "Success",
            Self::Pending => "Pending",
            Self::Cancel => "Cancel",
            Self::Warning => "Warning",
            Self::Failure => "Failure",
            Self::Unassigned => "unassigned",
        }
    }
}

impl Status {
    /// The name of the status for `service`: its own name where the service names the code
    /// (PS3.7 §9.1.1.1.9, §9.1.5.1.4, PS3.4 Table B.2-1, Table C.4-1, Table C.4-2, Table C.4-3),
    /// else the name PS3.7 Annex C gives it, else that of its [`class`](Self::class).
    ///
    /// The names are short forms of the wording of the tables, such as `Matching is complete` for
    /// `Matching is complete - No final Identifier is supplied`.
    ///
    /// ```
    /// use dcmkit::net::dimse::{DimseService, Status};
    ///
    /// let status = Status::from_code(0xA701);
    /// assert_eq!(
    ///     status.name(DimseService::Move),
    ///     "Refused: Out of resources - Unable to calculate number of matches"
    /// );
    /// assert_eq!(status.name(DimseService::Store), "Refused: Out of resources");
    /// assert_eq!(Status::from_code(0xC123).name(DimseService::Echo), "Failure");
    /// ```
    #[must_use]
    pub const fn name(self, service: DimseService) -> &'static str {
        let specific = match service {
            DimseService::Echo => None,
            DimseService::Store => store_name(self),
            DimseService::Find => find_name(self),
            DimseService::Move => move_or_get_name(self, true),
            DimseService::Get => move_or_get_name(self, false),
        };
        match specific {
            Some(name) => name,
            None => general_name(self),
        }
    }
}

/// The names of PS3.7 Annex C and §9.1.5.1.4 (C-ECHO), or the class's.
const fn general_name(status: Status) -> &'static str {
    match status {
        Status::SUCCESS => "Success",
        Status::SOP_CLASS_NOT_SUPPORTED => "Refused: SOP Class not supported",
        Status::DUPLICATE_INVOCATION => "Duplicate invocation",
        Status::MISTYPED_ARGUMENT => "Mistyped argument",
        Status::UNRECOGNIZED_OPERATION => "Unrecognized operation",
        // What an SCP answers a faulty request with (PS3.7 §C.5.21).
        Status::PROCESSING_FAILURE => "Processing failure",
        other => other.class().name(),
    }
}

/// PS3.4 Table B.2-1, with `x` any hexadecimal digit, and PS3.7 §9.1.1.1.9.
const fn store_name(status: Status) -> Option<&'static str> {
    Some(match status.code() {
        0xB000 => "Coercion of Data Elements",
        0xB006 => "Elements Discarded",
        0xB007 => "Data Set does not match SOP Class",
        0xA700..=0xA7FF => "Refused: Out of resources",
        0xA900..=0xA9FF => "Error: Data Set does not match SOP Class",
        0xC000..=0xCFFF => "Error: Cannot understand",
        _ => match status {
            Status::INVALID_SOP_INSTANCE => "Invalid SOP Instance",
            Status::NOT_AUTHORIZED => "Refused: Not authorized",
            _ => return None,
        },
    })
}

/// PS3.4 Table C.4-1.
const fn find_name(status: Status) -> Option<&'static str> {
    Some(match status.code() {
        0xA700 => "Refused: Out of resources",
        0xA900 => "Error: Data Set does not match SOP Class",
        0xC000..=0xCFFF => "Failed: Unable to process",
        0xFE00 => "Matching terminated due to Cancel request",
        0x0000 => "Matching is complete",
        0xFF00 => "Matches are continuing",
        0xFF01 => "Matches are continuing, some Optional Keys not supported",
        _ => return None,
    })
}

/// PS3.4 Table C.4-2 (C-MOVE) and Table C.4-3 (C-GET), which differ in A801 only.
const fn move_or_get_name(status: Status, is_move: bool) -> Option<&'static str> {
    Some(match status.code() {
        0xA701 => "Refused: Out of resources - Unable to calculate number of matches",
        0xA702 => "Refused: Out of resources - Unable to perform sub-operations",
        0xA801 if is_move => "Refused: Move Destination unknown",
        0xA900 => "Error: Data Set does not match SOP Class",
        0xC000..=0xCFFF => "Failed: Unable to process",
        0xFE00 => "Sub-operations terminated due to Cancel Indication",
        0xB000 => "Sub-operations Complete - Some or all yielding Warning and/or some Failure",
        0x0000 => "Sub-operations Complete - All yielding Success",
        0xFF00 => "Sub-operations are continuing",
        _ => return None,
    })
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
#[expect(
    clippy::exhaustive_enums,
    reason = "a field received is well-formed or not"
)]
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
/// use dcmkit::net::dimse::{ErrorComment, ErrorCommentError};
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

#[cfg(test)]
mod tests {
    use super::{DimseService, Status, StatusClass};

    fn name(service: DimseService, code: u16) -> &'static str {
        Status::from_code(code).name(service)
    }

    #[test]
    fn echo_and_general_names() {
        let echo = |code| name(DimseService::Echo, code);
        assert_eq!(echo(0x0000), "Success");
        assert_eq!(echo(0x0122), "Refused: SOP Class not supported");
        assert_eq!(echo(0x0210), "Duplicate invocation");
        assert_eq!(echo(0x0212), "Mistyped argument");
        assert_eq!(echo(0x0211), "Unrecognized operation");
        assert_eq!(echo(0x0110), "Processing failure");
        assert_eq!(echo(0xC123), "Failure");
        assert_eq!(echo(0xB000), "Warning");
        assert_eq!(echo(0xFF00), "Pending");
        assert_eq!(echo(0xFE00), "Cancel");
        assert_eq!(echo(0x0300), "unassigned");
    }

    #[test]
    fn store_names_fall_back_to_the_general_ones() {
        let store = |code| name(DimseService::Store, code);
        assert_eq!(store(0xB000), "Coercion of Data Elements");
        assert_eq!(store(0xB006), "Elements Discarded");
        assert_eq!(store(0xB007), "Data Set does not match SOP Class");
        assert_eq!(store(0xA7FF), "Refused: Out of resources");
        assert_eq!(store(0xA9FF), "Error: Data Set does not match SOP Class");
        assert_eq!(store(0xC000), "Error: Cannot understand");
        assert_eq!(store(0x0117), "Invalid SOP Instance");
        assert_eq!(store(0x0124), "Refused: Not authorized");
        assert_eq!(store(0x0122), "Refused: SOP Class not supported");
        assert_eq!(store(0xB001), "Warning");
    }

    #[test]
    fn find_names() {
        let find = |code| name(DimseService::Find, code);
        assert_eq!(find(0xA700), "Refused: Out of resources");
        assert_eq!(find(0xA900), "Error: Data Set does not match SOP Class");
        assert_eq!(find(0xCFFF), "Failed: Unable to process");
        assert_eq!(find(0xFE00), "Matching terminated due to Cancel request");
        assert_eq!(find(0x0000), "Matching is complete");
        assert_eq!(find(0xFF00), "Matches are continuing");
        assert_eq!(
            find(0xFF01),
            "Matches are continuing, some Optional Keys not supported"
        );
        // Not in Table C.4-1: the class.
        assert_eq!(find(0xA701), "Failure");
    }

    #[test]
    fn move_and_get_names_differ_in_a801() {
        for service in [DimseService::Move, DimseService::Get] {
            assert_eq!(
                name(service, 0xA701),
                "Refused: Out of resources - Unable to calculate number of matches"
            );
            assert_eq!(
                name(service, 0xA702),
                "Refused: Out of resources - Unable to perform sub-operations"
            );
            assert_eq!(
                name(service, 0xA900),
                "Error: Data Set does not match SOP Class"
            );
            assert_eq!(name(service, 0xC001), "Failed: Unable to process");
            assert_eq!(
                name(service, 0xFE00),
                "Sub-operations terminated due to Cancel Indication"
            );
            assert_eq!(
                name(service, 0xB000),
                "Sub-operations Complete - Some or all yielding Warning and/or some Failure"
            );
            assert_eq!(
                name(service, 0x0000),
                "Sub-operations Complete - All yielding Success"
            );
            assert_eq!(name(service, 0xFF00), "Sub-operations are continuing");
        }
        assert_eq!(
            name(DimseService::Move, 0xA801),
            "Refused: Move Destination unknown"
        );
        assert_eq!(name(DimseService::Get, 0xA801), "Failure");
    }

    #[test]
    fn class_names() {
        assert_eq!(StatusClass::Success.name(), "Success");
        assert_eq!(StatusClass::Pending.name(), "Pending");
        assert_eq!(StatusClass::Cancel.name(), "Cancel");
        assert_eq!(StatusClass::Warning.name(), "Warning");
        assert_eq!(StatusClass::Failure.name(), "Failure");
        assert_eq!(StatusClass::Unassigned.name(), "unassigned");
    }
}
