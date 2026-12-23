//! What can be wrong with the fragments of a message, in either direction.

use crate::net::dimse::CommandSetError;
use crate::net::pdu::AbortReason;

/// Why received fragments are no message. The association cannot go on after it.
///
/// Each `offset` is where the Presentation Data Value Item at fault starts, counted from 0 at the
/// first byte of its P-DATA-TF PDU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PdvError {
    /// A presentation context that was not accepted for this association.
    #[error(
        "fragment at byte offset {offset} of the P-DATA-TF PDU in presentation context \
         {context_id}, which was not accepted"
    )]
    ContextNotAccepted {
        /// Where the item starts.
        offset: u64,
        /// The presentation context ID received.
        context_id: u8,
    },

    /// Another presentation context than that of the message, which is not finished.
    #[error(
        "fragment at byte offset {offset} of the P-DATA-TF PDU in presentation context \
         {context_id}, within a message in {expected}"
    )]
    ContextChanged {
        /// Where the item starts.
        offset: u64,
        /// The presentation context ID received.
        context_id: u8,
        /// The one of the fragments before it.
        expected: u8,
    },

    /// A presentation data value without its first byte, the Message Control Header.
    #[error(
        "presentation data value at byte offset {offset} of the P-DATA-TF PDU has no message \
         control header"
    )]
    NoControlHeader {
        /// Where the item starts.
        offset: u64,
    },

    /// A data set fragment where one of a command set is due: before the last one of the command
    /// set, or after a command set that says no data set follows.
    #[error(
        "data set fragment at byte offset {offset} of the P-DATA-TF PDU, where a command \
         fragment is due"
    )]
    UnexpectedData {
        /// Where the item starts.
        offset: u64,
    },

    /// A command fragment before the last fragment of the data set.
    #[error(
        "command fragment at byte offset {offset} of the P-DATA-TF PDU, where a data set \
         fragment is due"
    )]
    UnexpectedCommand {
        /// Where the item starts.
        offset: u64,
    },

    /// A fragment after the end of a message in the same PDU, whose fragments shall all be of one
    /// message.
    #[error("fragment at byte offset {offset} of the P-DATA-TF PDU, in which a message has ended")]
    AfterEnd {
        /// Where the item starts.
        offset: u64,
    },

    /// A fragment of odd length.
    #[error("fragment at byte offset {offset} of the P-DATA-TF PDU has odd length {length}")]
    OddLength {
        /// Where the item starts.
        offset: u64,
        /// The length of the fragment, without its Message Control Header.
        length: u64,
    },

    /// The command set is over the limit of
    /// [`Reassembler::with_max_command_len`](super::Reassembler::with_max_command_len).
    #[error(
        "command set of at least {length} bytes with the fragment at byte offset {offset} of the \
         P-DATA-TF PDU, over the limit of {max}"
    )]
    CommandTooLong {
        /// Where the item starts with which it exceeds the limit.
        offset: u64,
        /// The length of its fragments so far, this one included.
        length: u64,
        /// The limit.
        max: u32,
    },

    /// The command set is complete, but malformed. The offsets in this error count from the first
    /// byte of the command set.
    #[error("malformed command set: {0}")]
    CommandSet(#[source] CommandSetError),
}

impl PdvError {
    /// The reason that says so in an A-ABORT PDU (PS3.8 §9.3.8), for
    /// [`Event::InvalidPdu`](crate::net::state::Event::InvalidPdu).
    ///
    /// It is unexpected-PDU parameter for a fragment out of place, and invalid-PDU-parameter value
    /// for one that is wrong wherever it comes, or is in the wrong presentation context. A command
    /// set over the limit is no fault by the standard, so its reason is reason-not-specified.
    #[must_use]
    pub const fn abort_reason(&self) -> AbortReason {
        match self {
            Self::UnexpectedData { .. }
            | Self::UnexpectedCommand { .. }
            | Self::AfterEnd { .. } => AbortReason::UnexpectedPduParameter,
            Self::ContextNotAccepted { .. }
            | Self::ContextChanged { .. }
            | Self::NoControlHeader { .. }
            | Self::OddLength { .. }
            | Self::CommandSet(_) => AbortReason::InvalidPduParameterValue,
            Self::CommandTooLong { .. } => AbortReason::NotSpecified,
        }
    }
}

/// Why a message cannot be sent in fragments, or not like this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FragmentError {
    /// A maximum length that leaves no room for a fragment. The shortest one has 2 bytes, behind
    /// 6 bytes of Item-length, presentation context ID and Message Control Header.
    #[error("no fragment fits into a P-DATA-TF PDU of maximum length {maximum}, it takes 8")]
    MaximumTooShort {
        /// The peer's Maximum Length, or the sender's own.
        maximum: u32,
    },

    /// The message before is not finished.
    #[error("the data set of the message before is not finished")]
    Unfinished,

    /// No data set is due: no message has been started, or it has no data set, or that is
    /// finished.
    #[error("no data set is due")]
    NoDataSet,

    /// The command set says that a data set follows, but there is not a byte of it. An empty
    /// presentation data value shall not be sent (PS3.8 Annex E.1).
    #[error("the data set is empty, which cannot be sent")]
    EmptyDataSet,

    /// The data set has an odd length, where every fragment must have an even one.
    #[error("the data set has odd length {length}")]
    OddDataSet {
        /// Its length.
        length: u64,
    },
}
