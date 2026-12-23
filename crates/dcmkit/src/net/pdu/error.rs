//! What can be wrong with a PDU.

use super::{ASSOCIATE_FIXED_LEN, AbortReason, PduType};

/// Why received bytes are no PDU. The stream cannot be read on after it.
///
/// Offsets count from 0 at the first byte of the PDU; the standard numbers the same bytes from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PduError {
    /// The first byte is no PDU-type of PS3.8 §9.3.
    #[error("unrecognized PDU type {code:#04X} at byte offset 0 of the PDU")]
    UnrecognizedType {
        /// The byte received as PDU-type.
        code: u8,
    },

    /// The PDU-length, at byte offset 2, is over the limit of
    /// [`PduLimits`](crate::net::pdu::PduLimits) for this type.
    #[error("{pdu_type} PDU with length {length} at byte offset 2, over the limit of {max}")]
    TooLong {
        /// The type of the PDU.
        pdu_type: PduType,
        /// The PDU-length received.
        length: u32,
        /// The limit.
        max: u32,
    },

    /// An A-ASSOCIATE-RQ or A-ASSOCIATE-AC PDU has more items and sub-items than
    /// [`PduLimits::max_associate_items`](crate::net::pdu::PduLimits::max_associate_items) allows. It
    /// is found before anything of the PDU is copied.
    #[error(
        "{pdu_type} PDU with more than {max} items and sub-items, \
         the item at byte offset {offset} goes over the limit"
    )]
    TooManyItems {
        /// The type of the PDU.
        pdu_type: PduType,
        /// Where the item starts whose own sub-items, or which itself, go over the limit.
        offset: u64,
        /// The limit.
        max: u32,
    },

    /// The PDU-length, at byte offset 2, is not one this type can have: other than 4 for a PDU
    /// of fixed length, or less than the 68 bytes of an associate PDU's fixed fields.
    #[error(
        "{pdu_type} PDU with length {length} at byte offset 2, must be {}{required}",
        if *.required == ASSOCIATE_FIXED_LEN { "at least " } else { "" }
    )]
    InvalidLength {
        /// The type of the PDU.
        pdu_type: PduType,
        /// The PDU-length received.
        length: u32,
        /// The only PDU-length there is (4), or the least one (68).
        required: u32,
    },

    /// An item, or a Presentation Data Value Item, goes past the end of its PDU.
    #[error(
        "item at byte offset {offset} of the {pdu_type} PDU takes {needed} bytes, \
         {remaining} are left"
    )]
    ItemOverrun {
        /// The type of the PDU.
        pdu_type: PduType,
        /// Where the item starts.
        offset: u64,
        /// The bytes the item takes with its 4-byte header; 4 if the header itself is cut off.
        needed: u64,
        /// The bytes of the PDU from `offset` on.
        remaining: u64,
    },

    /// A Presentation Data Value Item of length 0, which has no Presentation-context-ID.
    #[error("empty presentation data value item at byte offset {offset} of the P-DATA-TF PDU")]
    EmptyItem {
        /// Where the item starts.
        offset: u64,
    },

    /// A P-DATA-TF PDU without any of the "one or more" Presentation Data Value Items of PS3.8
    /// §9.3.5: its PDU-length, at byte offset 2, is 0.
    #[error("P-DATA-TF PDU with length 0 at byte offset 2, has no presentation data value item")]
    NoPresentationData,
}

impl PduError {
    /// The reason that says so in an A-ABORT PDU (PS3.8 §9.3.8): unrecognized-PDU for a type
    /// that is none, and invalid-PDU-parameter value for every fault in a PDU of a known type.
    ///
    /// Only an abort whose source is the service-provider carries a reason, and which source it
    /// is depends on the state of the association (PS3.8 §9.2).
    #[must_use]
    pub const fn abort_reason(&self) -> AbortReason {
        match self {
            Self::UnrecognizedType { .. } => AbortReason::UnrecognizedPdu,
            Self::TooLong { .. }
            | Self::TooManyItems { .. }
            | Self::InvalidLength { .. }
            | Self::ItemOverrun { .. }
            | Self::EmptyItem { .. }
            | Self::NoPresentationData => AbortReason::InvalidPduParameterValue,
        }
    }
}

/// Why a PDU cannot be encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The value of a [`RawItem`](crate::net::pdu::RawItem) is longer than its 16-bit Item-length can
    /// say.
    #[error("value of item {item_type:#04X} is {length} bytes long, at most 65535 can be sent")]
    ItemTooLong {
        /// The type of the item.
        item_type: u8,
        /// The length of its value.
        length: u64,
    },

    /// The PDU is longer than its 32-bit PDU-length can say.
    #[error("{pdu_type} PDU with length {length}, at most 4294967295 can be sent")]
    PduTooLong {
        /// The type of the PDU.
        pdu_type: PduType,
        /// The length of its content, without the 6-byte header.
        length: u64,
    },

    /// A P-DATA-TF PDU without a presentation data value, which has one or more (PS3.8 §9.3.5).
    #[error("P-DATA-TF PDU without a presentation data value item")]
    NoPresentationData,
}
