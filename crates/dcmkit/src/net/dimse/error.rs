//! What can be wrong with a command set, in either direction.

use std::fmt;

use crate::core::Tag;

use super::{CommandField, Status};
use crate::net::negotiation::AeTitleError;

/// Why received bytes are not a message that can be understood.
///
/// The two kinds differ in what is left to do. After a [`CommandSetError`] nothing in the bytes
/// can be relied on, not even whether a data set follows, so only an abort of the association is
/// left. After a [`FieldError`] the [`CommandSet`](super::CommandSet) can still be had, and the
/// operation be refused if it is a request with a Message ID: see the
/// [module documentation](super#a-faulty-request).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CommandError {
    /// The bytes are no command set.
    #[error(transparent)]
    Set(#[from] CommandSetError),

    /// They are one, but not the message its Command Field says.
    #[error(transparent)]
    Field(#[from] FieldError),
}

/// Why received bytes are no command set (PS3.7 §6.3.1).
///
/// Offsets count from 0 at the first byte of the command set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CommandSetError {
    /// An element goes past the end of the command set.
    #[error("element at byte offset {offset} takes {needed} bytes, {remaining} are left")]
    ElementOverrun {
        /// Where the element starts.
        offset: u64,
        /// The bytes it takes with its 8-byte header; 8 if the header itself is cut off.
        needed: u64,
        /// The bytes of the command set from `offset` on.
        remaining: u64,
    },

    /// An element whose group number is not 0000.
    #[error("{tag} at byte offset {offset} is no command element, its group number is not 0000")]
    NotACommandElement {
        /// Where the element starts.
        offset: u64,
        /// Its tag.
        tag: Tag,
    },

    /// An element of undefined length, FFFFFFFFH; a command element has an explicit one.
    #[error("{} at byte offset {offset} has undefined length", Field(*.tag))]
    UndefinedLength {
        /// Where the element starts.
        offset: u64,
        /// Its tag.
        tag: Tag,
    },

    /// An element of odd length.
    #[error("{} at byte offset {offset} has odd length {length}", Field(*.tag))]
    OddLength {
        /// Where the element starts.
        offset: u64,
        /// Its tag.
        tag: Tag,
        /// Its Value Length.
        length: u32,
    },

    /// An element with a lower tag than the one before it.
    #[error("{} at byte offset {offset} comes after {after}", Field(*.tag))]
    OutOfOrder {
        /// Where the element starts.
        offset: u64,
        /// Its tag.
        tag: Tag,
        /// The tag of the element before it.
        after: Tag,
    },

    /// A second element with the same tag.
    #[error("second {} at byte offset {offset}", Field(*.tag))]
    Duplicate {
        /// Where the second element starts.
        offset: u64,
        /// Its tag.
        tag: Tag,
    },

    /// No Command Group Length, Command Field, or Command Data Set Type. Every message has these
    /// three.
    #[error("command set without {}", Field(*.tag))]
    Missing {
        /// The tag of the missing element.
        tag: Tag,
    },

    /// The value of one of these three is not as long as it must be.
    #[error("{} at byte offset {offset} is {length} bytes long, must be {required}", Field(*.tag))]
    InvalidLength {
        /// Where the element starts.
        offset: u64,
        /// Its tag.
        tag: Tag,
        /// Its Value Length.
        length: u64,
        /// The length it must have: 4 for the Command Group Length, 2 for the others.
        required: u64,
    },

    /// The Command Group Length, the first element, is not the number of bytes after it.
    #[error("Command Group Length (0000,0000) is {stated}, but {actual} bytes follow it")]
    GroupLength {
        /// The value received.
        stated: u32,
        /// The number of bytes after the element.
        actual: u64,
    },
}

/// Why a command set of a known command is not the message it says it is (PS3.7 §9.3).
///
/// Offsets count from 0 at the first byte of the command set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FieldError {
    /// A field the message must have is missing.
    #[error("{command} without {}", Field(*.tag))]
    Missing {
        /// The message.
        command: CommandField,
        /// The tag of the missing field.
        tag: Tag,
    },

    /// A number that is not 2 bytes long.
    #[error(
        "{} at byte offset {offset} of the {command} is {length} bytes long, must be 2",
        Field(*.tag)
    )]
    InvalidLength {
        /// The message.
        command: CommandField,
        /// The tag of the field.
        tag: Tag,
        /// Where its element starts.
        offset: u64,
        /// The length of its value.
        length: u64,
    },

    /// An application entity title that is none. An empty one is none either.
    #[error("{} at byte offset {offset} of the {command}: {error}", Field(*.tag))]
    AeTitle {
        /// The message.
        command: CommandField,
        /// The tag of the field.
        tag: Tag,
        /// Where its element starts.
        offset: u64,
        /// What is wrong with the title. Its offsets are positions in the value.
        #[source]
        error: AeTitleError,
    },

    /// The Command Data Set Type says that no data set follows, where the message needs one.
    #[error("{command} without a data set")]
    MissingDataSet {
        /// The message.
        command: CommandField,
    },

    /// The Command Data Set Type says that a data set follows, where the message has none.
    #[error("{command} with a data set, which it cannot have")]
    UnexpectedDataSet {
        /// The message.
        command: CommandField,
    },
}

/// Why a message cannot be sent: it is not what the standard has a sender send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CommandEncodeError {
    /// A [`Name::Invalid`](crate::net::negotiation::Name::Invalid): never sent, but as the Affected
    /// SOP Instance UID of a C-STORE-RQ that allows it
    /// ([`CStoreRq::allow_malformed_sop_instance`](super::CStoreRq::allow_malformed_sop_instance)),
    /// if it is UI text.
    #[error("malformed UID in {}", Field(*.tag))]
    InvalidName {
        /// The tag of the field.
        tag: Tag,
    },

    /// A [`Priority::Other`](super::Priority::Other), which PS3.7 §9.3 does not define.
    #[error("undefined priority {priority:04X}H")]
    UndefinedPriority {
        /// The priority.
        priority: u16,
    },

    /// A status of the class [`Unassigned`](super::StatusClass::Unassigned), which
    /// "implementations shall not use" (PS3.7 Annex C).
    #[error("status {status} is in none of the status classes")]
    UnassignedStatus {
        /// The status.
        status: Status,
    },

    /// A [`Detail::Invalid`](super::Detail::Invalid).
    #[error("malformed {}", Field(*.tag))]
    InvalidDetail {
        /// The tag of the field.
        tag: Tag,
    },

    /// An Offending Element without a tag; it has one or more (PS3.7 Table E.1-1).
    #[error("Offending Element (0000,0901) without a tag")]
    NoOffendingElement,

    /// A C-GET-RSP or C-MOVE-RSP with a Pending status that lacks one of the four numbers of
    /// sub-operations (PS3.7 §9.1.3.1 and §9.1.4.1).
    #[error("{command} with the pending status {status} without {}", Field(*.tag))]
    MissingSubOperations {
        /// The message.
        command: CommandField,
        /// Its status.
        status: Status,
        /// The tag of the missing number.
        tag: Tag,
    },

    /// A C-GET-RSP or C-MOVE-RSP that has the Number of Remaining Sub-operations with a status
    /// that is neither Pending nor Cancel (PS3.7 §9.1.3.1.7 and §9.1.4.1.8).
    #[error("{command} with status {status} has a number of remaining sub-operations")]
    UnexpectedRemaining {
        /// The message.
        command: CommandField,
        /// Its status.
        status: Status,
    },

    /// A C-FIND-RSP with a Pending status, but without an Identifier (PS3.7 §9.1.2.1.6).
    #[error("C-FIND-RSP with the pending status {status} has no identifier")]
    MissingIdentifier {
        /// The status.
        status: Status,
    },

    /// A C-FIND-RSP with an Identifier, but not with a Pending status (PS3.7 §9.1.2.1.5).
    #[error("C-FIND-RSP with status {status} has an identifier, only a pending one can")]
    UnexpectedIdentifier {
        /// The status.
        status: Status,
    },

    /// A [`Command::Other`](super::Command::Other) whose command has a variant of its own.
    #[error("{command} as a command without a type")]
    NotOther {
        /// The command.
        command: CommandField,
    },

    /// More bytes than the 32-bit lengths of a command set can say.
    #[error("command of {length} bytes, at most 4294967295 can be sent")]
    TooLong {
        /// The length of the elements, or of the one that is too long by itself.
        length: u64,
    },
}

/// A field for a message: its name, if the dictionary has one, and its tag.
struct Field(Tag);

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match crate::dictionary::get(self.0) {
            Some(entry) => write!(f, "{} {}", entry.name, self.0),
            None => write!(f, "element {}", self.0),
        }
    }
}
