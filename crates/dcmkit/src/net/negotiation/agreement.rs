//! What a request and its acceptance amount to.

use std::collections::{BTreeMap, HashMap};

use crate::core::Uid;

use super::{
    AssociationAccept, AssociationRequest, AsynchronousOperations, ContextResult, Name, Roles,
};
use crate::net::pdu::{Abort, AbortReason};

/// A presentation context both sides can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AgreedContext {
    /// The Presentation-context-ID.
    pub id: u8,
    /// What the context is for.
    pub abstract_syntax: Uid,
    /// How its data sets are encoded.
    pub transfer_syntax: Uid,
    /// The roles the requestor has; the acceptor has the opposite ones. Both are missing if the
    /// acceptor declined every role proposed, which leaves the context without a use.
    pub requestor_roles: Roles,
}

/// Why an acceptance does not answer the request: its contexts, or a negotiation of the User
/// Information that was not offered. The association cannot be used, and the requestor sends an
/// A-ABORT PDU: see [`abort`](Self::abort).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AgreementError {
    /// The acceptor wants another application context than was proposed. It may, but there is none
    /// besides the one of DICOM to work in (PS3.8 §7.1.1.2).
    #[error("application context {name} is not the one proposed")]
    ApplicationContext {
        /// The name received, which may be malformed.
        name: Name,
    },

    /// A context has no result, where results and proposed contexts correspond one to one (PS3.8
    /// §7.1.1.14).
    #[error("no result for presentation context {id}")]
    MissingResult {
        /// The ID proposed.
        id: u8,
    },

    /// A result is for a context that was not proposed, or is the second one for its context.
    #[error("result for presentation context {id}, which is not proposed or has one already")]
    UnexpectedResult {
        /// The ID in the answer.
        id: u8,
    },

    /// A context is accepted whose abstract syntax is malformed. A requestor cannot have sent it,
    /// so this is an acceptor's fault, found when it checks its own answer.
    #[error("presentation context {id} is accepted with the malformed abstract syntax {name}")]
    MalformedAbstractSyntax {
        /// The ID of the context.
        id: u8,
        /// The name proposed.
        name: Name,
    },

    /// A context is accepted with a transfer syntax that was not proposed for it, or that is
    /// malformed.
    #[error(
        "presentation context {id} is accepted with transfer syntax {transfer_syntax}, \
         which was not proposed for it"
    )]
    TransferSyntax {
        /// The ID of the context.
        id: u8,
        /// The name received.
        transfer_syntax: Name,
    },

    /// The Asynchronous Operations Window allowed is larger than the one offered, or none was
    /// offered. It "shall be equal or less" than the offer, and left out without one (PS3.7 Annex
    /// D.3.3.3). 0 is unlimited, larger than any other number.
    #[error(
        "asynchronous operations window of {} invoked and {} performed is larger than {}",
        .allowed.invoked, .allowed.performed, Offer(*.offered)
    )]
    AsynchronousOperations {
        /// The window offered, `None` if the request has none.
        offered: Option<AsynchronousOperations>,
        /// The window in the acceptance.
        allowed: AsynchronousOperations,
    },

    /// A SOP Class Extended Negotiation answers one that was not offered: the request has none
    /// for its SOP Class. Without an offer it "shall be omitted" (PS3.7 Annex D.3.3.5).
    #[error("SOP Class Extended Negotiation for {sop_class}, which was not offered")]
    ExtendedNegotiation {
        /// The SOP Class of the answer, which may be malformed.
        sop_class: Name,
    },

    /// A server response to a user identity, where the request has none, or does not ask for a
    /// positive response. The acceptance "shall not contain" one then (PS3.7 Annex D.3.3.7).
    #[error("user identity server response, which was not requested")]
    ServerResponse,
}

/// The window offered, for a message.
struct Offer(Option<AsynchronousOperations>);

impl std::fmt::Display for Offer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(offered) => write!(
                f,
                "the {} invoked and {} performed offered",
                offered.invoked, offered.performed
            ),
            None => f.write_str("none offered"),
        }
    }
}

impl AgreementError {
    /// The abort to send. For another application context it is the user's, as PS3.8 §7.1.1.2
    /// says. Every other fault, a negotiation of the User Information that was not offered
    /// included, is an invalid-PDU-parameter value the provider has found.
    #[must_use]
    pub const fn abort(&self) -> Abort {
        match self {
            Self::ApplicationContext { .. } => Abort::ServiceUser,
            Self::MissingResult { .. }
            | Self::UnexpectedResult { .. }
            | Self::MalformedAbstractSyntax { .. }
            | Self::TransferSyntax { .. }
            | Self::AsynchronousOperations { .. }
            | Self::ExtendedNegotiation { .. }
            | Self::ServerResponse => Abort::ServiceProvider(AbortReason::InvalidPduParameterValue),
        }
    }
}

impl AssociationRequest {
    /// Checks an acceptance against this request, and gives the contexts that are accepted, in
    /// the order of the request. There may be none.
    ///
    /// It is for both sides: the requestor checks what it has received, and the acceptor can
    /// check what it is about to send. Why a context is not among them is in
    /// [`AssociationAccept::contexts`].
    ///
    /// The roles are those both proposed and accepted. An answer for a role, or a SOP Class, that
    /// was not proposed is ignored, and without an answer the requestor is SCU (PS3.7 Annex
    /// D.3.3.4).
    ///
    /// Besides the application context, the presentation contexts and their transfer syntaxes,
    /// it checks that the User Information answers only what was offered: an Asynchronous
    /// Operations Window no larger than the one offered (PS3.7 Annex D.3.3.3), a SOP Class
    /// Extended Negotiation only for a SOP Class that has one in the request (PS3.7 Annex
    /// D.3.3.5), and a server response only where the request has a user identity that asks for a
    /// positive response (PS3.7 Annex D.3.3.7).
    ///
    /// # Errors
    ///
    /// [`AgreementError`] if the application context is not the one proposed, the results do not
    /// correspond to the contexts proposed, a context is accepted with a transfer syntax that was
    /// not proposed for it, or although its abstract syntax is malformed, or the User Information
    /// answers what was not offered.
    pub fn accepted_contexts(
        &self,
        accept: &AssociationAccept,
    ) -> Result<Vec<AgreedContext>, AgreementError> {
        if accept.application_context.uid() != Some(self.application_context) {
            return Err(AgreementError::ApplicationContext {
                name: accept.application_context.clone(),
            });
        }
        self.check_user_information(accept)?;
        let mut results = BTreeMap::new();
        for context in &accept.contexts {
            if results.insert(context.id, &context.result).is_some() {
                return Err(AgreementError::UnexpectedResult { id: context.id });
            }
        }
        let roles = self.agreed_roles(accept);
        let mut agreed = Vec::new();
        for context in &self.contexts {
            let id = context.id;
            let Some(result) = results.remove(&id) else {
                return Err(AgreementError::MissingResult { id });
            };
            let ContextResult::Accepted(name) = result else {
                continue;
            };
            let Some(abstract_syntax) = context.abstract_syntax.uid() else {
                return Err(AgreementError::MalformedAbstractSyntax {
                    id,
                    name: context.abstract_syntax.clone(),
                });
            };
            let Some(transfer_syntax) = name.uid().filter(|_| context.proposes(name)) else {
                return Err(AgreementError::TransferSyntax {
                    id,
                    transfer_syntax: name.clone(),
                });
            };
            agreed.push(AgreedContext {
                id,
                abstract_syntax,
                transfer_syntax,
                requestor_roles: roles.get(&abstract_syntax).copied().unwrap_or(Roles::SCU),
            });
        }
        match results.first_key_value() {
            Some((&id, _)) => Err(AgreementError::UnexpectedResult { id }),
            None => Ok(agreed),
        }
    }

    /// Whether the User Information of `accept` answers only what this request offers.
    fn check_user_information(&self, accept: &AssociationAccept) -> Result<(), AgreementError> {
        let offered = &self.user_information;
        let answered = &accept.user_information;
        if let Some(allowed) = answered.asynchronous_operations {
            let within =
                |allowed: u16, offered: u16| offered == 0 || (allowed != 0 && allowed <= offered);
            let fits = offered.asynchronous_operations.is_some_and(|offered| {
                within(allowed.invoked, offered.invoked)
                    && within(allowed.performed, offered.performed)
            });
            if !fits {
                return Err(AgreementError::AsynchronousOperations {
                    offered: offered.asynchronous_operations,
                    allowed,
                });
            }
        }
        if let Some(answer) = answered.extended.iter().find(|answer| {
            !offered
                .extended
                .iter()
                .any(|offer| offer.sop_class == answer.sop_class)
        }) {
            return Err(AgreementError::ExtendedNegotiation {
                sop_class: answer.sop_class.clone(),
            });
        }
        let requested = offered
            .user_identity
            .as_ref()
            .is_some_and(|identity| identity.positive_response_requested);
        if answered.server_response.is_some() && !requested {
            return Err(AgreementError::ServerResponse);
        }
        Ok(())
    }

    /// The roles of the requestor for the SOP Classes where both sides have selected some.
    fn agreed_roles(&self, accept: &AssociationAccept) -> HashMap<Uid, Roles> {
        let selected = |roles: &[super::RoleSelection]| -> HashMap<Uid, Roles> {
            roles
                .iter()
                .filter_map(|selection| Some((selection.sop_class.uid()?, selection.roles)))
                .collect()
        };
        let proposed = selected(&self.user_information.roles);
        let mut agreed = selected(&accept.user_information.roles);
        agreed.retain(|sop_class, roles| match proposed.get(sop_class) {
            Some(proposed) => {
                *roles = roles.and(*proposed);
                true
            }
            None => false,
        });
        agreed
    }
}
