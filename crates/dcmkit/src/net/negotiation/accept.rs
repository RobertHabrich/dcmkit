//! The answer of an association-acceptor that accepts.

use std::num::NonZeroU32;

use crate::core::Uid;
use crate::parser::Implementation;

use super::read::{Context, ContextIds, VariableItems, accept_user_information};
use super::write::{self, UserData};
use super::{
    AsynchronousOperations, DEFAULT_MAXIMUM_LENGTH, DICOM_APPLICATION_CONTEXT, ExtendedNegotiation,
    INSIGNIFICANT_TRANSFER_SYNTAX, ImplementationIdentity, Name, NegotiationEncodeError,
    NegotiationError, RoleSelection, ServerResponse, item_type,
};
use crate::net::pdu::{AssociateAc, AssociateRq, PROTOCOL_VERSION, PduType, RawItem};

/// The acceptance of an association: the content of an A-ASSOCIATE-AC PDU (PS3.8 §9.3.3).
///
/// An association can be accepted without any of its presentation contexts. What can be used is
/// told by [`AssociationRequest::accepted_contexts`](super::AssociationRequest::accepted_contexts).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AssociationAccept {
    /// The application context of the association, which is not checked when read: the requestor
    /// compares it with the one it proposed.
    pub application_context: Name,
    /// The results, one for each context of the request, in any order.
    pub contexts: Vec<AnsweredContext>,
    /// The User Information.
    pub user_information: UserInformationAc,
    /// Items of unrecognized types. They are sent too, if the standard does not define their
    /// type.
    pub unknown: Vec<RawItem>,
}

/// The answer to a presentation context (PS3.8 §9.3.3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnsweredContext {
    /// The Presentation-context-ID of the proposal.
    pub id: u8,
    /// Whether the context is accepted.
    pub result: ContextResult,
    /// Sub-items of unrecognized types. They are sent too, if the standard does not define their
    /// type. Those of a rejected context are not read: the field they are in is not significant.
    pub unknown: Vec<RawItem>,
}

/// The Result/Reason of a presentation context (PS3.8 §9.3.3.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "PS3.8 Table 9-18 has five results, and `Other` holds any other code"
)]
pub enum ContextResult {
    /// 0, acceptance, with the transfer syntax the acceptor has chosen.
    Accepted(Name),
    /// 1, user-rejection: the application does not want the context.
    UserRejection,
    /// 2, no-reason (provider rejection).
    NoReason,
    /// 3, abstract-syntax-not-supported (provider rejection).
    AbstractSyntaxNotSupported,
    /// 4, transfer-syntaxes-not-supported (provider rejection).
    TransferSyntaxesNotSupported,
    /// A value the standard does not define, which does not accept the context. It is read, but
    /// cannot be sent. Decoding never gives it one of 0 to 4.
    Other(u8),
}

/// The User Information of an acceptance (PS3.8 §9.3.3.3, PS3.7 Annex D.3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UserInformationAc {
    /// The longest P-DATA-TF PDU the acceptor receives, as its PDU-length counts (PS3.8 Annex
    /// D.1). `None` is sent as 0, and means that there is no maximum.
    pub maximum_length: Option<NonZeroU32>,
    /// The implementation that answers.
    pub implementation: ImplementationIdentity,
    /// The Asynchronous Operations Window allowed, not larger than the one offered. It is left
    /// out if the request has none; `None` is one operation at a time.
    pub asynchronous_operations: Option<AsynchronousOperations>,
    /// Which of the proposed roles are accepted, for SOP Classes whose roles were proposed. For a
    /// SOP Class without an answer the requestor is SCU.
    pub roles: Vec<RoleSelection>,
    /// Answers to SOP Class Extended Negotiations, at most one for each SOP Class.
    pub extended: Vec<ExtendedNegotiation>,
    /// The confirmation that the user identity was accepted. It is left out unless the request
    /// asks for one.
    pub server_response: Option<ServerResponse>,
    /// Sub-items of unrecognized types. They are sent too, if the standard does not define their
    /// type.
    pub unknown: Vec<RawItem>,
}

impl ContextResult {
    /// The acceptance with a transfer syntax.
    #[must_use]
    pub const fn accepted(transfer_syntax: Uid) -> Self {
        Self::Accepted(Name::Valid(transfer_syntax))
    }

    /// The Result/Reason field.
    #[must_use]
    pub const fn code(&self) -> u8 {
        match self {
            Self::Accepted(_) => 0,
            Self::UserRejection => 1,
            Self::NoReason => 2,
            Self::AbstractSyntaxNotSupported => 3,
            Self::TransferSyntaxesNotSupported => 4,
            Self::Other(code) => *code,
        }
    }
}

impl AnsweredContext {
    /// The answer to the context with this ID.
    #[must_use]
    pub const fn new(id: u8, result: ContextResult) -> Self {
        Self {
            id,
            result,
            unknown: Vec::new(),
        }
    }

    fn read(context: Context<'_>) -> Result<Self, NegotiationError> {
        let id = context.id;
        let result = match context.result {
            0 => {
                let (transfer_syntax, unknown) = context.accepted()?;
                return Ok(Self {
                    id,
                    result: ContextResult::Accepted(transfer_syntax),
                    unknown,
                });
            }
            1 => ContextResult::UserRejection,
            2 => ContextResult::NoReason,
            3 => ContextResult::AbstractSyntaxNotSupported,
            4 => ContextResult::TransferSyntaxesNotSupported,
            other => ContextResult::Other(other),
        };
        // The sub-items are "not significant" and "not tested" (PS3.8 §9.3.3.2).
        Ok(Self::new(id, result))
    }

    fn to_item(&self) -> Result<RawItem, NegotiationEncodeError> {
        let insignificant = Name::Valid(INSIGNIFICANT_TRANSFER_SYNTAX);
        let transfer_syntax = match &self.result {
            ContextResult::Accepted(transfer_syntax) => transfer_syntax,
            ContextResult::Other(result) => {
                return Err(NegotiationEncodeError::UndefinedResult {
                    id: self.id,
                    result: *result,
                });
            }
            _ => &insignificant,
        };
        let transfer_syntax = write::name_item(item_type::TRANSFER_SYNTAX, transfer_syntax)?;
        let sub_items = write::ascending(vec![transfer_syntax], &self.unknown)?;
        write::context(
            item_type::ANSWERED_CONTEXT,
            self.id,
            self.result.code(),
            &sub_items,
        )
    }
}

impl AssociationAccept {
    /// An acceptance in DICOM's application context.
    ///
    /// `implementation` is the identity of the application, which has no default (PS3.7 Annex
    /// D.3.3.2). Everything optional is left out, and the Maximum Length is
    /// [`PduLimits::DEFAULT_MAX_DATA_LEN`](crate::net::pdu::PduLimits::DEFAULT_MAX_DATA_LEN).
    /// An [`Acceptor`](super::Acceptor) makes one that fits a request.
    #[must_use]
    pub fn new(implementation: Implementation, contexts: Vec<AnsweredContext>) -> Self {
        Self {
            application_context: DICOM_APPLICATION_CONTEXT.into(),
            contexts,
            user_information: UserInformationAc {
                maximum_length: DEFAULT_MAXIMUM_LENGTH,
                implementation: implementation.into(),
                asynchronous_operations: None,
                roles: Vec::new(),
                extended: Vec::new(),
                server_response: None,
                unknown: Vec::new(),
            },
            unknown: Vec::new(),
        }
    }

    /// The acceptance in a PDU. It is not compared with the request:
    /// [`accepted_contexts`](super::AssociationRequest::accepted_contexts) does that.
    ///
    /// # Errors
    ///
    /// [`NegotiationError`] for the first fault. Its [`reply`](NegotiationError::reply) is always
    /// an abort.
    pub fn from_pdu(pdu: &AssociateAc) -> Result<Self, NegotiationError> {
        if pdu.protocol_version & PROTOCOL_VERSION == 0 {
            return Err(NegotiationError::ProtocolVersion {
                pdu_type: PduType::AssociateAc,
                version: pdu.protocol_version,
            });
        }
        let items = VariableItems::read(&pdu.items, item_type::ANSWERED_CONTEXT)?;
        let mut ids = ContextIds::new();
        let mut contexts = Vec::new();
        for item in items.contexts {
            contexts.push(AnsweredContext::read(Context::read(item, &mut ids)?)?);
        }
        let (data, server_response) = accept_user_information(items.user_information)?;
        let mut accept = Self {
            application_context: items.application_context.name(),
            contexts,
            user_information: UserInformationAc {
                maximum_length: data.maximum_length,
                implementation: data.implementation,
                asynchronous_operations: data.asynchronous_operations,
                roles: data.roles,
                extended: data.extended,
                server_response,
                unknown: data.unknown,
            },
            unknown: items.unknown,
        };
        accept.shrink_to_fit();
        Ok(accept)
    }

    /// Gives back the room its lists grew into while they were read: a received acceptance is
    /// kept for as long as its association lasts.
    fn shrink_to_fit(&mut self) {
        self.contexts.shrink_to_fit();
        for context in &mut self.contexts {
            context.unknown.shrink_to_fit();
        }
        let user = &mut self.user_information;
        user.roles.shrink_to_fit();
        user.extended.shrink_to_fit();
        user.unknown.shrink_to_fit();
        self.unknown.shrink_to_fit();
    }

    /// The PDU that gives this answer to `request`, whose bytes 11 to 74 it repeats (PS3.8
    /// §9.3.3). Items are in ascending order of their types.
    ///
    /// The contents are not compared with the request. After changing what an
    /// [`Acceptor`](super::Acceptor) has made,
    /// [`accepted_contexts`](super::AssociationRequest::accepted_contexts) checks the application
    /// context, the presentation contexts and their transfer syntaxes, and that the Asynchronous
    /// Operations Window, the Extended Negotiations and the server response answer only what the
    /// request offers, as the requestor will.
    ///
    /// # Errors
    ///
    /// [`NegotiationEncodeError`] if something does not fit its field, or is not what the
    /// standard allows an acceptor to send.
    pub fn to_pdu(&self, request: &AssociateRq) -> Result<AssociateAc, NegotiationEncodeError> {
        if self.contexts.is_empty() {
            return Err(NegotiationEncodeError::NoContext);
        }
        let mut items = vec![write::name_item(
            item_type::APPLICATION_CONTEXT,
            &self.application_context,
        )?];
        let mut ids = ContextIds::new();
        for context in &self.contexts {
            write::check_id(context.id, &mut ids)?;
            items.push(context.to_item()?);
        }
        items.push(self.user_information.to_item()?);
        let items = write::ascending(items, &self.unknown)?;
        Ok(AssociateAc::answering(request, items))
    }
}

impl UserInformationAc {
    fn to_item(&self) -> Result<RawItem, NegotiationEncodeError> {
        let mut data = UserData::new(self.maximum_length, &self.implementation)?;
        data.asynchronous_operations(self.asynchronous_operations)?;
        data.roles(&self.roles)?;
        data.extended(&self.extended)?;
        data.server_response(self.server_response.as_ref())?;
        data.finish(&self.unknown)
    }
}
