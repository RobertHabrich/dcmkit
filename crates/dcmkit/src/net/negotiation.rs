//! What an association request proposes and what the answer accepts: the items of the
//! A-ASSOCIATE-RQ and A-ASSOCIATE-AC PDUs (PS3.8 §9.3.2 and §9.3.3, PS3.7 Annex D.3.3).
//!
//! An [`AssociationRequest`] and an [`AssociationAccept`] are the typed forms of the
//! [`AssociateRq`](crate::net::pdu::AssociateRq) and [`AssociateAc`](crate::net::pdu::AssociateAc)
//! PDUs, whose items are raw. An [`Acceptor`] is a policy: what we support, as plain data. It turns
//! a request into an answer, without a connection. [`AssociationRequest::accepted_contexts`]
//! compares the presentation contexts of the two, and gives those both sides can use.
//!
//! ```
//! use dcmkit::core::Uid;
//! use dcmkit::dictionary::uids;
//! use dcmkit::net::negotiation::{
//!     Acceptor, Answer, AssociationAccept, AssociationRequest, ProposedContext,
//! };
//! use dcmkit::parser::Implementation;
//!
//! let verification = Uid::new(uids::VERIFICATION)?;
//! let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
//! let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
//! let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
//! // An application names itself here: see `Implementation`.
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//!
//! // The requestor proposes two contexts, numbered 1 and 3.
//! let contexts = ProposedContext::numbered([
//!     (verification, vec![implicit]),
//!     (ct, vec![implicit, explicit]),
//! ])?;
//! let request = AssociationRequest::new("STORE_SCP".parse()?, "ACME".parse()?, identity, contexts);
//! let request_pdu = request.to_pdu()?; // …sent with `pdu::encode`, received with `pdu::decode`
//!
//! // The acceptor supports CT only, and prefers Explicit VR.
//! let acceptor = Acceptor::new(identity).with_abstract_syntax(ct, [explicit, implicit]);
//! let received = AssociationRequest::from_pdu(&request_pdu)?;
//! let Answer::Accept(accept) = acceptor.answer(&received) else {
//!     panic!("every called AE title is answered");
//! };
//! let accept_pdu = accept.to_pdu(&request_pdu)?;
//!
//! // The requestor finds the one context it can use.
//! let accept = AssociationAccept::from_pdu(&accept_pdu)?;
//! let usable = request.accepted_contexts(&accept)?;
//! assert_eq!(usable.len(), 1);
//! assert_eq!((usable[0].id, usable[0].abstract_syntax), (3, ct));
//! assert_eq!(usable[0].transfer_syntax, explicit);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is a fault
//!
//! A PDU whose items cannot be understood is refused with a [`NegotiationError`], which names the
//! [`Reply`] it calls for. What does not endanger the rest stays with its item instead:
//!
//! - A malformed UID is kept as [`Name::Invalid`]. A presentation context with a malformed
//!   abstract syntax is rejected alone, and a malformed transfer syntax is never chosen.
//! - Items of unrecognized types, "ignored and skipped" by PS3.8 §9.3.1, are kept for diagnostics
//!   in the `unknown` lists. An item of a type that does not belong where it was found counts as
//!   one.
//! - Items out of their order are read as if in order. The order of items of different types is
//!   not kept: they are sent in ascending order of their types, as PS3.8 §9.3.1 demands.
//!
//! # Secrets
//!
//! A request can carry a password or a token ([`Credentials`]). `Debug` output shows the lengths
//! of such fields, of application information, and of unknown items, never their bytes, and no
//! error carries them.

mod accept;
mod agreement;
mod error;
mod items;
mod name;
mod policy;
mod read;
mod request;
mod title;
mod write;

use std::num::NonZeroU32;

use crate::core::Uid;
use crate::dictionary::uids;

use crate::net::pdu::PduLimits;

pub use accept::{AnsweredContext, AssociationAccept, ContextResult, UserInformationAc};
pub use agreement::{AgreedContext, AgreementError};
pub use error::{NegotiationEncodeError, NegotiationError, Reply};
pub use items::{
    AsynchronousOperations, CommonExtendedNegotiation, Credentials, ExtendedNegotiation,
    ImplementationIdentity, RoleSelection, Roles, ServerResponse, UserIdentity,
};
pub use name::Name;
pub use policy::{Acceptor, Answer, UnproposedTransferSyntax};
pub use request::{AssociationRequest, ProposedContext, UserInformationRq};
pub use title::{AeTitle, AeTitleError};

/// The types of the items and sub-items (PS3.8 §9.3.2, §9.3.3 and Annex D.1, PS3.7 Annex D.3.3).
pub(in crate::net) mod item_type {
    pub(in crate::net) const APPLICATION_CONTEXT: u8 = 0x10;
    pub(in crate::net) const PROPOSED_CONTEXT: u8 = 0x20;
    pub(in crate::net) const ANSWERED_CONTEXT: u8 = 0x21;
    pub(in crate::net) const ABSTRACT_SYNTAX: u8 = 0x30;
    pub(in crate::net) const TRANSFER_SYNTAX: u8 = 0x40;
    pub(in crate::net) const USER_INFORMATION: u8 = 0x50;
    pub(in crate::net) const MAXIMUM_LENGTH: u8 = 0x51;
    pub(in crate::net) const IMPLEMENTATION_CLASS_UID: u8 = 0x52;
    pub(in crate::net) const ASYNCHRONOUS_OPERATIONS: u8 = 0x53;
    pub(in crate::net) const ROLE_SELECTION: u8 = 0x54;
    pub(in crate::net) const IMPLEMENTATION_VERSION_NAME: u8 = 0x55;
    pub(in crate::net) const EXTENDED_NEGOTIATION: u8 = 0x56;
    pub(in crate::net) const COMMON_EXTENDED_NEGOTIATION: u8 = 0x57;
    pub(in crate::net) const USER_IDENTITY: u8 = 0x58;
    pub(in crate::net) const SERVER_RESPONSE: u8 = 0x59;

    /// Whether the standard defines an item of this type, wherever it belongs.
    pub(in crate::net) const fn is_defined(item_type: u8) -> bool {
        matches!(
            item_type,
            APPLICATION_CONTEXT
                | PROPOSED_CONTEXT
                | ANSWERED_CONTEXT
                | ABSTRACT_SYNTAX
                | TRANSFER_SYNTAX
                | USER_INFORMATION..=SERVER_RESPONSE
        )
    }
}

/// The one application context DICOM defines (PS3.7 Annex A.2.1).
const DICOM_APPLICATION_CONTEXT: Uid = standard_uid(uids::DICOM_APPLICATION_CONTEXT);

/// The transfer syntax a rejected context is answered with. One has to be there, though it is
/// "not significant" then (PS3.8 §9.3.3.2). This is DICOM's default one (PS3.5 §10.1).
const INSIGNIFICANT_TRANSFER_SYNTAX: Uid = standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);

/// The Maximum Length announced unless the caller says otherwise: what [`PduLimits`] accepts by
/// default.
const DEFAULT_MAXIMUM_LENGTH: Option<NonZeroU32> = NonZeroU32::new(PduLimits::DEFAULT_MAX_DATA_LEN);

/// A UID of the registry. Evaluated at compile time: an invalid one fails the build.
const fn standard_uid(uid: &str) -> Uid {
    match Uid::new(uid) {
        Ok(uid) => uid,
        Err(_) => panic!("not a UID"),
    }
}
