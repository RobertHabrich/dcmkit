//! The messages of DIMSE-C (PS3.7 §9.3). Command Group Length, Command Field and Command Data Set
//! Type are no fields here, as they follow from the rest.
//!
//! A request is made with its `new`, and a response with its `answering`, which takes what it
//! repeats from the request. The other fields are set after that:
//!
//! ```
//! use dcmkit::core::Uid;
//! use dcmkit::dictionary::uids;
//! use dcmkit::net::dimse::{CGetRq, CGetRsp, Priority, Status, SubOperations};
//!
//! let get = Uid::new(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET)?;
//! let mut response = CGetRsp::answering(&CGetRq::new(7, get, Priority::Medium), Status::SUCCESS);
//! response.sub_operations = SubOperations {
//!     completed: Some(3),
//!     failed: Some(0),
//!     warning: Some(0),
//!     ..SubOperations::default()
//! };
//! assert_eq!(response.message_id_being_responded_to, 7);
//! # Ok::<(), dcmkit::core::UidError>(())
//! ```

use crate::core::Uid;

use super::{Status, StatusClass, StatusDetail};
use crate::net::negotiation::{AeTitle, Name};

/// The Priority (0000,0700) of an operation (PS3.7 §9.3.1.1).
///
/// [`from_code`](Self::from_code) gives `Other` only for an undefined code, and so does decoding.
/// An `Other` cannot be sent, whatever its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "PS3.7 Table 9.3-1 has three priorities, and `Other` holds any other code"
)]
pub enum Priority {
    /// 0000H, MEDIUM.
    Medium,
    /// 0001H, HIGH.
    High,
    /// 0002H, LOW.
    Low,
    /// A code the standard does not define.
    Other(u16),
}

impl Priority {
    /// The priority with this code.
    #[must_use]
    pub const fn from_code(code: u16) -> Self {
        match code {
            0 => Self::Medium,
            1 => Self::High,
            2 => Self::Low,
            _ => Self::Other(code),
        }
    }

    /// The code.
    #[must_use]
    pub const fn code(self) -> u16 {
        match self {
            Self::Medium => 0,
            Self::High => 1,
            Self::Low => 2,
            Self::Other(code) => code,
        }
    }
}

/// The UID of a request as its response repeats it: not at all if it is malformed, as it could
/// not be sent.
fn repeated(name: &Name) -> Option<Name> {
    name.uid().map(Name::Valid)
}

/// A C-ECHO-RQ message (PS3.7 §9.3.5.1). No data set follows.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CEchoRq {
    /// Message ID (0000,0110).
    pub message_id: u16,
    /// Affected SOP Class UID (0000,0002).
    pub sop_class: Name,
}

impl CEchoRq {
    /// A request with these fields.
    #[must_use]
    pub const fn new(message_id: u16, sop_class: Uid) -> Self {
        Self {
            message_id,
            sop_class: Name::Valid(sop_class),
        }
    }
}

/// A C-ECHO-RSP message (PS3.7 §9.3.5.2). No data set follows.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CEchoRsp {
    /// Message ID Being Responded To (0000,0120).
    pub message_id_being_responded_to: u16,
    /// Affected SOP Class UID (0000,0002): that of the request, if it is there.
    pub sop_class: Option<Name>,
    /// Status (0000,0900).
    ///
    /// PS3.7 Table 9.3-13 has only Success, but PS3.7 §9.1.5.1.4 has failures too, so they can be
    /// sent.
    pub status: Status,
    /// What explains the status.
    pub detail: StatusDetail,
}

impl CEchoRsp {
    /// The response to `request`, with its Message ID, and its UID unless that is malformed.
    #[must_use]
    pub fn answering(request: &CEchoRq, status: Status) -> Self {
        Self {
            message_id_being_responded_to: request.message_id,
            sop_class: repeated(&request.sop_class),
            status,
            detail: StatusDetail::new(),
        }
    }
}

/// A C-STORE-RQ message (PS3.7 §9.3.1.1). The data set that follows is the SOP Instance.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CStoreRq {
    /// Message ID (0000,0110).
    pub message_id: u16,
    /// Affected SOP Class UID (0000,0002).
    pub sop_class: Name,
    /// Affected SOP Instance UID (0000,1000).
    ///
    /// [`Status::INVALID_SOP_INSTANCE`] refuses a malformed one. A malformed one is sent only
    /// as [`allow_malformed_sop_instance`](Self::allow_malformed_sop_instance) says.
    pub sop_instance: Name,
    /// Priority (0000,0700).
    pub priority: Priority,
    /// Move Originator Application Entity Title (0000,1030): who invoked the C-MOVE operation
    /// that this is a sub-operation of.
    pub move_originator_ae_title: Option<AeTitle>,
    /// Move Originator Message ID (0000,1031): the Message ID of that C-MOVE-RQ.
    pub move_originator_message_id: Option<u16>,
    /// Whether the request may be sent with a malformed [`sop_instance`](Self::sop_instance): a
    /// [`Name::Invalid`] whose bytes are still [UI text](Name::is_ui_text), such as the UID of a
    /// stored file that has an empty component (PS3.5 §9.1), which a peer can still read. It is
    /// sent as it is, padded to an even length with a NUL as a UID is (PS3.5 §9.1), and decoded
    /// back without that NUL. Any other
    /// malformed one, and a malformed UID in any other field or message, is never sent:
    /// [`CommandEncodeError::InvalidName`](super::CommandEncodeError::InvalidName).
    ///
    /// `false` unless set: [`new`](Self::new) and decoding leave it so.
    pub allow_malformed_sop_instance: bool,
}

impl CStoreRq {
    /// A request with these fields, not for a C-MOVE operation.
    #[must_use]
    pub const fn new(
        message_id: u16,
        sop_class: Uid,
        sop_instance: Uid,
        priority: Priority,
    ) -> Self {
        Self {
            message_id,
            sop_class: Name::Valid(sop_class),
            sop_instance: Name::Valid(sop_instance),
            priority,
            move_originator_ae_title: None,
            move_originator_message_id: None,
            allow_malformed_sop_instance: false,
        }
    }
}

/// A C-STORE-RSP message (PS3.7 §9.3.1.2). No data set follows.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CStoreRsp {
    /// Message ID Being Responded To (0000,0120).
    pub message_id_being_responded_to: u16,
    /// Affected SOP Class UID (0000,0002): that of the request, if it is there.
    pub sop_class: Option<Name>,
    /// Affected SOP Instance UID (0000,1000): that of the request, if it is there.
    pub sop_instance: Option<Name>,
    /// Status (0000,0900).
    pub status: Status,
    /// What explains the status.
    pub detail: StatusDetail,
}

impl CStoreRsp {
    /// The response to `request`, with its Message ID, and those of its UIDs that are not
    /// malformed.
    #[must_use]
    pub fn answering(request: &CStoreRq, status: Status) -> Self {
        Self {
            message_id_being_responded_to: request.message_id,
            sop_class: repeated(&request.sop_class),
            sop_instance: repeated(&request.sop_instance),
            status,
            detail: StatusDetail::new(),
        }
    }
}

/// A C-FIND-RQ message (PS3.7 §9.3.2.1). The data set that follows is the Identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CFindRq {
    /// Message ID (0000,0110).
    pub message_id: u16,
    /// Affected SOP Class UID (0000,0002).
    pub sop_class: Name,
    /// Priority (0000,0700).
    pub priority: Priority,
}

impl CFindRq {
    /// A request with these fields.
    #[must_use]
    pub const fn new(message_id: u16, sop_class: Uid, priority: Priority) -> Self {
        Self {
            message_id,
            sop_class: Name::Valid(sop_class),
            priority,
        }
    }
}

/// A C-FIND-RSP message (PS3.7 §9.3.2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CFindRsp {
    /// Message ID Being Responded To (0000,0120).
    pub message_id_being_responded_to: u16,
    /// Affected SOP Class UID (0000,0002): that of the request, if it is there.
    pub sop_class: Option<Name>,
    /// Status (0000,0900).
    pub status: Status,
    /// What explains the status.
    pub detail: StatusDetail,
    /// Whether a data set follows, the Identifier of a match.
    ///
    /// It belongs to a Pending status and to no other (PS3.7 §9.1.2.1.6), and only such a
    /// response can be sent. What is received may differ.
    pub has_identifier: bool,
}

impl CFindRsp {
    /// The response to `request`, with its Message ID, and its UID unless that is malformed. An
    /// Identifier follows if `status` is Pending.
    #[must_use]
    pub fn answering(request: &CFindRq, status: Status) -> Self {
        Self {
            message_id_being_responded_to: request.message_id,
            sop_class: repeated(&request.sop_class),
            status,
            detail: StatusDetail::new(),
            has_identifier: status.class() == StatusClass::Pending,
        }
    }
}

/// The numbers of C-STORE sub-operations in a C-GET-RSP or C-MOVE-RSP (PS3.7 §9.1.3.1 and
/// §9.1.4.1).
///
/// A response with a Pending status has all four. Otherwise they are optional, but the number of
/// remaining ones can be there only with a Cancel status. Only such a response can be sent. What
/// is received may differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "PS3.7 Table 9.1-3 counts sub-operations in these four numbers"
)]
pub struct SubOperations {
    /// Number of Remaining Sub-operations (0000,1020).
    pub remaining: Option<u16>,
    /// Number of Completed Sub-operations (0000,1021): those with a Success status.
    pub completed: Option<u16>,
    /// Number of Failed Sub-operations (0000,1022).
    pub failed: Option<u16>,
    /// Number of Warning Sub-operations (0000,1023).
    pub warning: Option<u16>,
}

/// A C-GET-RQ message (PS3.7 §9.3.3.1). The data set that follows is the Identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CGetRq {
    /// Message ID (0000,0110).
    pub message_id: u16,
    /// Affected SOP Class UID (0000,0002).
    pub sop_class: Name,
    /// Priority (0000,0700), of the sub-operations too.
    pub priority: Priority,
}

impl CGetRq {
    /// A request with these fields.
    #[must_use]
    pub const fn new(message_id: u16, sop_class: Uid, priority: Priority) -> Self {
        Self {
            message_id,
            sop_class: Name::Valid(sop_class),
            priority,
        }
    }
}

/// A C-GET-RSP message (PS3.7 §9.3.3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CGetRsp {
    /// Message ID Being Responded To (0000,0120).
    pub message_id_being_responded_to: u16,
    /// Affected SOP Class UID (0000,0002): that of the request, if it is there.
    pub sop_class: Option<Name>,
    /// Status (0000,0900).
    pub status: Status,
    /// What explains the status.
    pub detail: StatusDetail,
    /// How far the sub-operations are. A Pending response needs all four numbers.
    pub sub_operations: SubOperations,
    /// Whether a data set follows, an Identifier. The service class says when one does.
    pub has_identifier: bool,
}

impl CGetRsp {
    /// The response to `request`, with its Message ID, and its UID unless that is malformed. It
    /// has no numbers of sub-operations and no Identifier.
    #[must_use]
    pub fn answering(request: &CGetRq, status: Status) -> Self {
        Self {
            message_id_being_responded_to: request.message_id,
            sop_class: repeated(&request.sop_class),
            status,
            detail: StatusDetail::new(),
            sub_operations: SubOperations::default(),
            has_identifier: false,
        }
    }
}

/// A C-MOVE-RQ message (PS3.7 §9.3.4.1). The data set that follows is the Identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CMoveRq {
    /// Message ID (0000,0110).
    pub message_id: u16,
    /// Affected SOP Class UID (0000,0002).
    pub sop_class: Name,
    /// Priority (0000,0700), of the sub-operations too.
    pub priority: Priority,
    /// Move Destination (0000,0600): where to send the SOP Instances.
    pub move_destination: AeTitle,
}

impl CMoveRq {
    /// A request with these fields.
    #[must_use]
    pub const fn new(
        message_id: u16,
        sop_class: Uid,
        priority: Priority,
        move_destination: AeTitle,
    ) -> Self {
        Self {
            message_id,
            sop_class: Name::Valid(sop_class),
            priority,
            move_destination,
        }
    }
}

/// A C-MOVE-RSP message (PS3.7 §9.3.4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CMoveRsp {
    /// Message ID Being Responded To (0000,0120).
    pub message_id_being_responded_to: u16,
    /// Affected SOP Class UID (0000,0002): that of the request, if it is there.
    pub sop_class: Option<Name>,
    /// Status (0000,0900).
    pub status: Status,
    /// What explains the status.
    pub detail: StatusDetail,
    /// How far the sub-operations are. A Pending response needs all four numbers.
    pub sub_operations: SubOperations,
    /// Whether a data set follows, an Identifier. The service class says when one does.
    pub has_identifier: bool,
}

impl CMoveRsp {
    /// The response to `request`, with its Message ID, and its UID unless that is malformed. It
    /// has no numbers of sub-operations and no Identifier.
    #[must_use]
    pub fn answering(request: &CMoveRq, status: Status) -> Self {
        Self {
            message_id_being_responded_to: request.message_id,
            sop_class: repeated(&request.sop_class),
            status,
            detail: StatusDetail::new(),
            sub_operations: SubOperations::default(),
            has_identifier: false,
        }
    }
}

/// A C-CANCEL request: the C-CANCEL-FIND-RQ, C-CANCEL-GET-RQ and C-CANCEL-MOVE-RQ messages (PS3.7
/// §9.3.2.3, §9.3.3.3 and §9.3.4.3), which are the same. No data set follows.
///
/// It has no Message ID, and no response: the operation it cancels has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct CCancelRq {
    /// Message ID Being Responded To (0000,0120): the Message ID of the operation to cancel.
    pub message_id_being_responded_to: u16,
}

impl CCancelRq {
    /// A request to cancel the operation with this Message ID.
    #[must_use]
    pub const fn new(message_id_being_responded_to: u16) -> Self {
        Self {
            message_id_being_responded_to,
        }
    }
}
