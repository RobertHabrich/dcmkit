//! What can be wrong with the items of an associate PDU, in either direction.

use std::fmt;

use super::{AeTitleError, Name};
use crate::net::pdu::{
    AbortReason, AcseRejectReason, AssociateRj, PduType, RejectResult, RejectSource,
    UserRejectReason,
};

/// Why an associate PDU cannot be understood, or asks for what DICOM does not have.
///
/// [`reply`](Self::reply) says what to answer. Offsets count from 0 at the first byte of the PDU,
/// as those of [`PduError`](crate::net::pdu::PduError) do. No variant carries application
/// information, credentials, or the content of an unknown item.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NegotiationError {
    /// Bit 0 of the Protocol-version is not set: the peer does not support version 1, the only
    /// one there is (PS3.8 §9.3.2).
    #[error("{pdu_type} PDU with protocol version {version:#06X} at byte offset 6, without bit 0")]
    ProtocolVersion {
        /// The type of the PDU.
        pdu_type: PduType,
        /// The Protocol-version received.
        version: u16,
    },

    /// The application context of a request is not the DICOM one (PS3.7 Annex A.2.1).
    #[error("application context {name} in the item at byte offset {offset} is not DICOM's")]
    ApplicationContext {
        /// Where the item starts.
        offset: u64,
        /// The name received, which may be malformed.
        name: Name,
    },

    /// The Called-AE-title is no title.
    #[error("called AE title at byte offset 10: {0}")]
    CalledAeTitle(#[source] AeTitleError),

    /// The Calling-AE-title is no title.
    #[error("calling AE title at byte offset 26: {0}")]
    CallingAeTitle(#[source] AeTitleError),

    /// An item that has to be there is missing.
    #[error("no item {item_type:#04X} in the {}", Place(*.offset))]
    MissingItem {
        /// The type of the missing item.
        item_type: u8,
        /// Where the item starts that should contain it; 0 for the PDU itself.
        offset: u64,
    },

    /// A second item of a type that may be there once.
    #[error("second item {item_type:#04X} at byte offset {offset}, only one is allowed")]
    DuplicateItem {
        /// The type of the item.
        item_type: u8,
        /// Where the second one starts.
        offset: u64,
    },

    /// A second item for the same SOP Class, where each may have one (PS3.7 Annex D.3.3.4 to
    /// D.3.3.6).
    ///
    /// An A-ASSOCIATE-AC may repeat the SCP/SCU Role Selection item (54H) of a SOP Class with the
    /// same roles: PS3.7 §D.3.3.4 and §D.3.3.4.1 limit only the requestor to one per SOP Class,
    /// and §D.3.3.4.2 allows "one or more" in an A-ASSOCIATE-AC. Such a repeat is accepted and
    /// dropped. In an A-ASSOCIATE-AC this error is then a repeat with other roles than the first,
    /// or a second SOP Class Extended Negotiation item for the SOP Class.
    #[error("second item {item_type:#04X} for the same SOP Class at byte offset {offset}")]
    DuplicateSopClass {
        /// The type of the item.
        item_type: u8,
        /// Where the second one starts.
        offset: u64,
    },

    /// A sub-item goes past the end of the item that contains it.
    #[error("sub-item at byte offset {offset} takes {needed} bytes, {remaining} are left")]
    SubItemOverrun {
        /// Where the sub-item starts.
        offset: u64,
        /// The bytes it takes with its 4-byte header; 4 if the header itself is cut off.
        needed: u64,
        /// The bytes of the containing item from `offset` on.
        remaining: u64,
    },

    /// The length of an item does not fit its fields: one of them is cut off, or bytes are left
    /// after the last one.
    #[error(
        "item {item_type:#04X} at byte offset {offset} has length {length}, \
         which does not fit its fields"
    )]
    InvalidLength {
        /// The type of the item.
        item_type: u8,
        /// Where the item starts.
        offset: u64,
        /// The length of its value.
        length: u64,
    },

    /// An even Presentation-context-ID; they are "odd integers between 1 and 255" (PS3.8
    /// §9.3.2.2).
    #[error("even presentation context ID {id} in the item at byte offset {offset}")]
    EvenContextId {
        /// Where the presentation context item starts.
        offset: u64,
        /// The ID.
        id: u8,
    },

    /// A Presentation-context-ID that another context has already.
    #[error("second presentation context with ID {id} at byte offset {offset}")]
    DuplicateContextId {
        /// Where the second presentation context item starts.
        offset: u64,
        /// The ID.
        id: u8,
    },

    /// A role, or a Positive-response-requested, that is neither 0 nor 1 (PS3.7 Annex D.3.3.4 and
    /// D.3.3.7).
    #[error("value {value} at byte offset {offset} in an item {item_type:#04X}, must be 0 or 1")]
    InvalidFlag {
        /// The type of the item.
        item_type: u8,
        /// Where the field is.
        offset: u64,
        /// The value received.
        value: u8,
    },
}

/// What contains an item, for a message.
struct Place(u64);

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => f.write_str("PDU"),
            offset => write!(f, "item at byte offset {offset}"),
        }
    }
}

/// What to send to a peer whose associate PDU is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a peer is refused with an A-ASSOCIATE-RJ (PS3.8 §9.3.4) or an A-ABORT PDU (PS3.8 §9.3.8)"
)]
pub enum Reply {
    /// An A-ASSOCIATE-RJ PDU: the request is understood, and declined.
    Reject(AssociateRj),
    /// An A-ABORT PDU with this reason.
    ///
    /// Only an abort whose source is the service-provider carries a reason, and which source it
    /// is depends on the state of the association (PS3.8 §9.2).
    Abort(AbortReason),
}

impl NegotiationError {
    /// The answer this fault calls for.
    ///
    /// A request is rejected, permanently, for its protocol version, its application context, or
    /// one of its titles (PS3.8 §9.3.4). Everything else is an invalid-PDU-parameter value, and
    /// so is every fault of an A-ASSOCIATE-AC PDU, which cannot be rejected.
    #[must_use]
    pub const fn reply(&self) -> Reply {
        let source = match self {
            Self::ProtocolVersion {
                pdu_type: PduType::AssociateRq,
                ..
            } => RejectSource::ProviderAcse(AcseRejectReason::ProtocolVersionNotSupported),
            Self::ApplicationContext { .. } => {
                RejectSource::ServiceUser(UserRejectReason::ApplicationContextNameNotSupported)
            }
            Self::CalledAeTitle(_) => {
                RejectSource::ServiceUser(UserRejectReason::CalledAeTitleNotRecognized)
            }
            Self::CallingAeTitle(_) => {
                RejectSource::ServiceUser(UserRejectReason::CallingAeTitleNotRecognized)
            }
            Self::ProtocolVersion { .. }
            | Self::MissingItem { .. }
            | Self::DuplicateItem { .. }
            | Self::DuplicateSopClass { .. }
            | Self::SubItemOverrun { .. }
            | Self::InvalidLength { .. }
            | Self::EvenContextId { .. }
            | Self::DuplicateContextId { .. }
            | Self::InvalidFlag { .. } => {
                return Reply::Abort(AbortReason::InvalidPduParameterValue);
            }
        };
        Reply::Reject(permanent(source))
    }
}

/// A permanent rejection.
pub(super) const fn permanent(source: RejectSource) -> AssociateRj {
    AssociateRj {
        result: RejectResult::Permanent,
        source,
    }
}

/// Why a request or an answer cannot be sent: it does not fit its fields, or it is not what the
/// standard has a sender send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NegotiationEncodeError {
    /// The value of an item is longer than its 16-bit Item-length can say. For the user
    /// information, 50H, that is all its sub-items together.
    #[error("value of item {item_type:#04X} is {length} bytes long, at most 65535 can be sent")]
    ItemTooLong {
        /// The type of the item.
        item_type: u8,
        /// The length of its value.
        length: u64,
    },

    /// A [`Name::Invalid`].
    #[error("malformed UID in item {item_type:#04X}")]
    InvalidName {
        /// The type of the item.
        item_type: u8,
    },

    /// An Implementation Version Name that is not 1 to 16 characters of printable ASCII (PS3.7
    /// Annex D.3.3.2).
    #[error("implementation version name is not 1 to 16 characters of printable ASCII")]
    InvalidVersionName,

    /// No presentation context; there are one or more (PS3.8 §9.3.2 and §9.3.3).
    #[error("no presentation context")]
    NoContext,

    /// More presentation contexts than the 128 there are IDs for.
    #[error("more than 128 presentation contexts")]
    TooManyContexts,

    /// An even Presentation-context-ID (PS3.8 §9.3.2.2).
    #[error("even presentation context ID {id}")]
    EvenContextId {
        /// The ID.
        id: u8,
    },

    /// Two presentation contexts with the same ID.
    #[error("two presentation contexts with ID {id}")]
    DuplicateContextId {
        /// The ID.
        id: u8,
    },

    /// A proposed presentation context without a transfer syntax (PS3.8 §9.3.2.2).
    #[error("presentation context {id} proposes no transfer syntax")]
    NoTransferSyntax {
        /// The ID of the context.
        id: u8,
    },

    /// A [`ContextResult::Other`](super::ContextResult::Other), which PS3.8 §9.3.3.2 does not
    /// define.
    #[error("presentation context {id} has the undefined result {result}")]
    UndefinedResult {
        /// The ID of the context.
        id: u8,
        /// The result.
        result: u8,
    },

    /// Two items for the same SOP Class, where each may have one (PS3.7 Annex D.3.3.4 to
    /// D.3.3.6).
    #[error("two items {item_type:#04X} for the same SOP Class")]
    DuplicateSopClass {
        /// The type of the items.
        item_type: u8,
    },

    /// A request whose role selection proposes neither role; there are only SCU, SCP, and both
    /// (PS3.7 Annex D.3.3.4).
    #[error("role selection that proposes no role")]
    NoRole,

    /// A [`CommonExtendedNegotiation`](super::CommonExtendedNegotiation) of a version other than
    /// 0, which may have more fields than are known here (PS3.7 Annex D.3.3.6.1).
    #[error("common extended negotiation of version {version}, only version 0 can be sent")]
    CommonExtendedVersion {
        /// The version.
        version: u8,
    },

    /// A [`Credentials::Other`](super::Credentials::Other): its type is reserved (PS3.7 Annex
    /// D.3.3.7.1).
    #[error("user identity of type {identity_type}, which is not one of the named types")]
    ReservedIdentityType {
        /// The User-Identity-Type.
        identity_type: u8,
    },

    /// An item in a list of unknown items whose type the standard defines: such an item has its
    /// own field, or does not belong there.
    #[error("item {item_type:#04X} among the unknown items has a type the standard defines")]
    NotUnknown {
        /// The type of the item.
        item_type: u8,
    },
}
