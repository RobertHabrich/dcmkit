//! The answer to a request by a policy.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use crate::core::Uid;
use crate::parser::Implementation;

use super::error::permanent;
use super::{
    AeTitle, AnsweredContext, AssociationAccept, AssociationRequest, AsynchronousOperations,
    ContextResult, DEFAULT_MAXIMUM_LENGTH, DICOM_APPLICATION_CONTEXT, Name, ProposedContext,
    RoleSelection, Roles,
};
use crate::net::pdu::{AssociateRj, RejectSource, UserRejectReason};

/// What an association-acceptor supports, and how it answers a request.
///
/// It is plain data, and [`answer`](Self::answer) depends on nothing else. A new one supports no
/// abstract syntax, so it accepts associations without any of their presentation contexts.
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::dictionary::uids;
/// use dcmkit::net::negotiation::{Acceptor, Roles};
/// use dcmkit::parser::Implementation;
///
/// # let identity = Implementation::LIBRARY;
/// let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
/// let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
/// let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
/// let acceptor = Acceptor::new(identity)
///     .with_called_ae_titles(["STORE_SCP".parse()?])
///     .with_abstract_syntax(ct, [explicit, implicit])
///     // For C-GET, where the requestor receives the images.
///     .with_requestor_roles(ct, Roles::BOTH);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acceptor {
    implementation: Implementation,
    maximum_length: Option<NonZeroU32>,
    /// The titles answered to, or `None` for any.
    called_ae_titles: Option<BTreeSet<AeTitle>>,
    /// The transfer syntaxes of each abstract syntax, the preferred one first.
    syntaxes: BTreeMap<Uid, Vec<Uid>>,
    /// The roles a requestor may have, where they are not the default.
    roles: BTreeMap<Uid, Roles>,
}

/// The answer to a request. It can be changed before it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "there is one per association, and it is soon taken apart"
)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an association is accepted or rejected (PS3.8 §7.1.1.7)"
)]
pub enum Answer {
    /// The association is accepted, each presentation context on its own.
    Accept(AssociationAccept),
    /// The association is rejected.
    Reject(AssociateRj),
}

/// A choice for a presentation context accepted it with a transfer syntax that is malformed, or
/// was not proposed for it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("presentation context {id} does not propose the transfer syntax {transfer_syntax} chosen")]
#[non_exhaustive]
pub struct UnproposedTransferSyntax {
    /// The ID of the context.
    pub id: u8,
    /// The transfer syntax chosen.
    pub transfer_syntax: Name,
}

impl Acceptor {
    /// An acceptor that supports nothing yet, and answers to every called AE title.
    ///
    /// `implementation` is the identity of the application, which has no default (PS3.7 Annex
    /// D.3.3.2).
    #[must_use]
    pub const fn new(implementation: Implementation) -> Self {
        Self {
            implementation,
            maximum_length: DEFAULT_MAXIMUM_LENGTH,
            called_ae_titles: None,
            syntaxes: BTreeMap::new(),
            roles: BTreeMap::new(),
        }
    }

    /// Supports `abstract_syntax` with `transfer_syntaxes`, the preferred one first: of those a
    /// context proposes, the first in this list is chosen. A second call for the same abstract
    /// syntax replaces the first.
    #[must_use]
    pub fn with_abstract_syntax(
        mut self,
        abstract_syntax: Uid,
        transfer_syntaxes: impl IntoIterator<Item = Uid>,
    ) -> Self {
        self.syntaxes
            .insert(abstract_syntax, transfer_syntaxes.into_iter().collect());
        self
    }

    /// Lets the requestor have these roles for `abstract_syntax`, if it proposes them. Without
    /// this call it can be SCU only, so that we are SCP.
    ///
    /// A requestor that proposes no roles is SCU by the standard's default, whatever is set here
    /// (PS3.7 Annex D.3.3.4).
    #[must_use]
    pub fn with_requestor_roles(mut self, abstract_syntax: Uid, roles: Roles) -> Self {
        self.roles.insert(abstract_syntax, roles);
        self
    }

    /// Answers only to these called AE titles, and rejects a request for another. Without this
    /// call, every title is answered.
    #[must_use]
    pub fn with_called_ae_titles(mut self, titles: impl IntoIterator<Item = AeTitle>) -> Self {
        self.called_ae_titles = Some(titles.into_iter().collect());
        self
    }

    /// Announces this as the longest P-DATA-TF PDU we receive, or with `None` that there is no
    /// maximum (PS3.8 Annex D.1).
    ///
    /// Default:
    /// [`PduLimits::DEFAULT_MAX_DATA_LEN`](crate::net::pdu::PduLimits::DEFAULT_MAX_DATA_LEN).
    /// Received PDUs are measured with [`PduLimits::max_data_len`](crate::net::pdu::PduLimits),
    /// which should not be less than what is announced here.
    #[must_use]
    pub const fn with_maximum_length(mut self, maximum_length: Option<NonZeroU32>) -> Self {
        self.maximum_length = maximum_length;
        self
    }

    /// The answer to `request`.
    ///
    /// It is rejected if its application context is not DICOM's, or its called AE title is not
    /// one of ours. Otherwise it is accepted, with one result for each presentation context, as
    /// [`choose`](Self::choose) gives it. An acceptance without any accepted context is still
    /// one.
    ///
    /// Of the optional items:
    ///
    /// - An Asynchronous Operations Window is answered with one operation at a time.
    /// - Roles are answered for the SOP Classes of accepted contexts: those proposed that
    ///   [`with_requestor_roles`](Self::with_requestor_roles) allows. For other SOP Classes there
    ///   is no answer, which declines the proposal.
    /// - A SOP Class Extended Negotiation and a user identity are not answered. The caller can add
    ///   an answer to the [`AssociationAccept`].
    #[must_use]
    pub fn answer(&self, request: &AssociationRequest) -> Answer {
        self.respond(request, |context| self.choose(context))
    }

    /// The answer to `request`, with `choose` in place of [`choose`](Self::choose), which it can
    /// call for the contexts it leaves to this policy.
    ///
    /// `choose` is asked once for each context, in the order of the request, unless the
    /// association is rejected. It is not asked about a context whose abstract syntax is
    /// malformed, which is always answered with
    /// [`AbstractSyntaxNotSupported`](ContextResult::AbstractSyntaxNotSupported).
    ///
    /// ```
    /// # use dcmkit::core::Uid;
    /// # use dcmkit::dictionary::uids;
    /// # use dcmkit::net::negotiation::{
    /// #     Acceptor, Answer, AssociationRequest, ContextResult, ProposedContext,
    /// # };
    /// # let identity = dcmkit::parser::Implementation::LIBRARY;
    /// # let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
    /// # let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
    /// # let contexts = ProposedContext::numbered([(ct, [implicit]), (ct, [implicit])])?;
    /// # let request = AssociationRequest::new("A".parse()?, "B".parse()?, identity, contexts);
    /// let acceptor = Acceptor::new(identity).with_abstract_syntax(ct, [implicit]);
    /// // One context for each SOP Class is enough.
    /// let mut seen = std::collections::HashSet::new();
    /// let answer = acceptor.answer_with(&request, |context| {
    ///     if seen.insert(context.abstract_syntax.clone()) {
    ///         acceptor.choose(context)
    ///     } else {
    ///         ContextResult::UserRejection
    ///     }
    /// })?;
    /// # let Answer::Accept(accept) = answer else { panic!("rejected") };
    /// # assert_eq!(accept.contexts[0].result, ContextResult::accepted(implicit));
    /// # assert_eq!(accept.contexts[1].result, ContextResult::UserRejection);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`UnproposedTransferSyntax`] if `choose` accepts a context with a transfer syntax that is
    /// malformed, or that the context does not propose.
    pub fn answer_with(
        &self,
        request: &AssociationRequest,
        mut choose: impl FnMut(&ProposedContext) -> ContextResult,
    ) -> Result<Answer, UnproposedTransferSyntax> {
        let mut fault = None;
        let answer = self.respond(request, |context| {
            let result = choose(context);
            if let ContextResult::Accepted(transfer_syntax) = &result
                && !context.proposes(transfer_syntax)
            {
                fault.get_or_insert_with(|| UnproposedTransferSyntax {
                    id: context.id,
                    transfer_syntax: transfer_syntax.clone(),
                });
            }
            result
        });
        fault.map_or(Ok(answer), Err)
    }

    /// The result this policy gives a context: acceptance with the first of our transfer syntaxes
    /// that it proposes, [`AbstractSyntaxNotSupported`](ContextResult::AbstractSyntaxNotSupported),
    /// or [`TransferSyntaxesNotSupported`](ContextResult::TransferSyntaxesNotSupported).
    #[must_use]
    pub fn choose(&self, context: &ProposedContext) -> ContextResult {
        let ours = context
            .abstract_syntax
            .uid()
            .and_then(|abstract_syntax| self.syntaxes.get(&abstract_syntax));
        let Some(ours) = ours else {
            return ContextResult::AbstractSyntaxNotSupported;
        };
        ours.iter()
            .copied()
            .find(|uid| context.proposes(&Name::Valid(*uid)))
            .map_or(
                ContextResult::TransferSyntaxesNotSupported,
                ContextResult::accepted,
            )
    }

    fn respond(
        &self,
        request: &AssociationRequest,
        mut choose: impl FnMut(&ProposedContext) -> ContextResult,
    ) -> Answer {
        let reject = |reason| Answer::Reject(permanent(RejectSource::ServiceUser(reason)));
        if request.application_context != DICOM_APPLICATION_CONTEXT {
            return reject(UserRejectReason::ApplicationContextNameNotSupported);
        }
        if let Some(titles) = &self.called_ae_titles
            && !titles.contains(&request.called_ae_title)
        {
            return reject(UserRejectReason::CalledAeTitleNotRecognized);
        }

        let mut accepted = BTreeSet::new();
        let mut contexts = Vec::with_capacity(request.contexts.len());
        for context in &request.contexts {
            let result = match context.abstract_syntax.uid() {
                Some(abstract_syntax) => {
                    let result = choose(context);
                    if matches!(result, ContextResult::Accepted(_)) {
                        accepted.insert(abstract_syntax);
                    }
                    result
                }
                None => ContextResult::AbstractSyntaxNotSupported,
            };
            contexts.push(AnsweredContext::new(context.id, result));
        }

        let mut accept = AssociationAccept::new(self.implementation, contexts);
        let proposed = &request.user_information;
        let answer = &mut accept.user_information;
        answer.maximum_length = self.maximum_length;
        answer.asynchronous_operations = proposed
            .asynchronous_operations
            .map(|_| AsynchronousOperations::SYNCHRONOUS);
        for selection in &proposed.roles {
            if let Some(sop_class) = selection.sop_class.uid()
                && accepted.contains(&sop_class)
            {
                let allowed = self.roles.get(&sop_class).copied().unwrap_or(Roles::SCU);
                answer.roles.push(RoleSelection {
                    sop_class: selection.sop_class.clone(),
                    roles: selection.roles.and(allowed),
                });
            }
        }
        Answer::Accept(accept)
    }
}
