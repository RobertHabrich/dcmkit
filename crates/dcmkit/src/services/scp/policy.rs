//! How an [`Scp`](super::Scp) answers an association request: which presentation contexts it
//! accepts, and whether it accepts the association at all.

use std::future::Future;
use std::sync::Arc;

use crate::core::Uid;
use crate::net::negotiation::{
    AssociationAccept, AssociationRequest, ContextResult, ProposedContext,
};
use crate::net::pdu::{
    AcseRejectReason, AssociateRj, RejectResult, RejectSource, UserRejectReason,
};
use crate::net::server::Connection;

use super::Boxed;

/// Whether an [`Scp`](super::Scp) accepts an association: the last word on a request, once the
/// presentation contexts have been chosen.
///
/// [`decide`](Self::decide) is an `async fn` in an implementation, whose future must be
/// [`Send`]: it may wait, to look the peer up in a directory, or to verify its user identity.
/// It has to answer within the server's
/// [`negotiation_timeout`](crate::net::server::ServerOptions::negotiation_timeout), or the request
/// is rejected.
///
/// The default, [`AcceptAll`], accepts every association the [`Scp`](super::Scp) itself does not
/// reject: one for another application context, or for a called AE title it does not answer to.
///
/// ```
/// use dcmkit::net::negotiation::{AeTitle, AssociationAccept, AssociationRequest};
/// use dcmkit::net::pdu::AssociateRj;
/// use dcmkit::net::server::Connection;
/// use dcmkit::services::scp::{AcceptancePolicy, Rejection};
///
/// /// Accepts the AE titles it knows only.
/// struct Known(Vec<AeTitle>);
///
/// impl AcceptancePolicy for Known {
///     async fn decide(
///         &self,
///         _: &Connection,
///         request: &AssociationRequest,
///         _: &mut AssociationAccept,
///     ) -> Result<(), AssociateRj> {
///         if self.0.contains(&request.calling_ae_title) {
///             Ok(())
///         } else {
///             Err(Rejection::calling_ae_title())
///         }
///     }
/// }
/// ```
pub trait AcceptancePolicy: Send + Sync + 'static {
    /// Whether to accept `request`, a request of the peer on `connection`, with `accept`, the
    /// acceptance the [`Scp`](super::Scp) is about to send: `Ok` to send it, or the
    /// A-ASSOCIATE-RJ to send instead (PS3.8 §9.3.4), which [`Rejection`] has the common ones of.
    ///
    /// `accept` has the result of each presentation context, as the
    /// [`ContextSelector`] chose it, and the answers to the optional items. The policy may change
    /// it: answer a user identity with a server response (PS3.7 Annex D.3.3.7), reject a
    /// context, or add an answer to an extended negotiation. A context it accepts must propose
    /// the transfer syntax it is accepted with, or the association is aborted.
    fn decide(
        &self,
        connection: &Connection,
        request: &AssociationRequest,
        accept: &mut AssociationAccept,
    ) -> impl Future<Output = Result<(), AssociateRj>> + Send;
}

impl<P: AcceptancePolicy> AcceptancePolicy for Arc<P> {
    fn decide(
        &self,
        connection: &Connection,
        request: &AssociationRequest,
        accept: &mut AssociationAccept,
    ) -> impl Future<Output = Result<(), AssociateRj>> + Send {
        P::decide(self, connection, request, accept)
    }
}

/// The default [`AcceptancePolicy`]: it accepts every association, as the
/// [`ContextSelector`] has answered it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "it has nothing to configure, and is named as a value"
)]
pub struct AcceptAll;

impl AcceptancePolicy for AcceptAll {
    async fn decide(
        &self,
        _: &Connection,
        _: &AssociationRequest,
        _: &mut AssociationAccept,
    ) -> Result<(), AssociateRj> {
        Ok(())
    }
}

/// [`AcceptancePolicy`] as a trait object, which the [`Scp`](super::Scp) keeps its policy as
/// (ADR 0007 §3).
pub(super) trait DynPolicy: Send + Sync {
    fn decide<'a>(
        &'a self,
        connection: &'a Connection,
        request: &'a AssociationRequest,
        accept: &'a mut AssociationAccept,
    ) -> Boxed<'a, Result<(), AssociateRj>>;
}

impl<P: AcceptancePolicy> DynPolicy for P {
    fn decide<'a>(
        &'a self,
        connection: &'a Connection,
        request: &'a AssociationRequest,
        accept: &'a mut AssociationAccept,
    ) -> Boxed<'a, Result<(), AssociateRj>> {
        Box::pin(AcceptancePolicy::decide(self, connection, request, accept))
    }
}

/// The A-ASSOCIATE-RJ PDUs an [`AcceptancePolicy`] most often returns (PS3.8 §9.3.4).
///
/// ```
/// use dcmkit::net::pdu::{AcseRejectReason, RejectResult, RejectSource};
/// use dcmkit::services::scp::Rejection;
///
/// let rejection = Rejection::user_identity();
/// assert_eq!(rejection.result, RejectResult::Permanent);
/// assert_eq!(rejection.source, RejectSource::ProviderAcse(AcseRejectReason::NoReasonGiven));
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Rejection;

impl Rejection {
    /// The user identity is not authorized: rejected-permanent, as retries with the same
    /// identity will be rejected too, by the source "DICOM UL service-provider (ACSE related
    /// function)", no-reason-given, as PS3.7 Annex D.3.3.7.3 demands.
    #[must_use]
    pub const fn user_identity() -> AssociateRj {
        AssociateRj {
            result: RejectResult::Permanent,
            source: RejectSource::ProviderAcse(AcseRejectReason::NoReasonGiven),
        }
    }

    /// The calling AE title is not one the policy accepts: rejected-permanent by the
    /// service-user, calling-AE-title-not-recognized.
    #[must_use]
    pub const fn calling_ae_title() -> AssociateRj {
        Self::permanent(UserRejectReason::CallingAeTitleNotRecognized)
    }

    /// The called AE title is not one the policy answers to: rejected-permanent by the
    /// service-user, called-AE-title-not-recognized.
    #[must_use]
    pub const fn called_ae_title() -> AssociateRj {
        Self::permanent(UserRejectReason::CalledAeTitleNotRecognized)
    }

    /// Rejected-permanent by the service-user, for `reason`: the same request will be rejected
    /// again.
    #[must_use]
    pub const fn permanent(reason: UserRejectReason) -> AssociateRj {
        AssociateRj {
            result: RejectResult::Permanent,
            source: RejectSource::ServiceUser(reason),
        }
    }

    /// Rejected-transient by the service-user, for `reason`: the same request may be accepted
    /// later.
    #[must_use]
    pub const fn transient(reason: UserRejectReason) -> AssociateRj {
        AssociateRj {
            result: RejectResult::Transient,
            source: RejectSource::ServiceUser(reason),
        }
    }
}

/// Which presentation contexts an [`Scp`](super::Scp) accepts, and in which transfer syntax.
///
/// It only computes, so it is an ordinary method; what waits belongs to the
/// [`AcceptancePolicy`], which sees the result.
///
/// The default, [`OursFirst`], accepts a context for a SOP Class a service serves with the first
/// of the service's transfer syntaxes that it proposes.
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::net::negotiation::{ContextResult, ProposedContext};
/// use dcmkit::services::scp::{ContextSelector, OursFirst};
///
/// /// As `OursFirst`, but in the order of the requestor's preference.
/// struct Theirs;
///
/// impl ContextSelector for Theirs {
///     fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult {
///         let Some(ours) = ours else {
///             return ContextResult::AbstractSyntaxNotSupported;
///         };
///         context
///             .transfer_syntaxes
///             .iter()
///             .filter_map(|name| name.uid())
///             .find(|uid| ours.contains(uid))
///             .map_or(ContextResult::TransferSyntaxesNotSupported, ContextResult::accepted)
///     }
/// }
/// # let _ = OursFirst;
/// ```
pub trait ContextSelector: Send + Sync + 'static {
    /// The result for `context`, a presentation context of the request: acceptance with one of
    /// the transfer syntaxes it proposes, or a rejection (PS3.8 §9.3.3.2).
    ///
    /// `ours` is the transfer syntaxes of the service registered for its abstract syntax, the
    /// preferred one first, or `None` if no service serves it. A context accepted without one is
    /// accepted for the association, but each of its requests is refused with Refused: SOP Class
    /// not supported, 0122H (PS3.7 §C.5.6). A context whose abstract syntax is malformed is
    /// not asked about: it is never accepted.
    ///
    /// Accepting a context with a transfer syntax it does not propose is a fault: the association
    /// is rejected then, as rejected-transient by the service-user, no-reason-given.
    fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult;
}

impl<C: ContextSelector> ContextSelector for Arc<C> {
    fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult {
        C::select(self, context, ours)
    }
}

/// The default [`ContextSelector`]: a context is accepted with the first of our transfer
/// syntaxes that it proposes, whatever order the requestor proposes them in.
///
/// A context for a SOP Class no service serves is answered with abstract-syntax-not-supported,
/// one that proposes none of our transfer syntaxes with transfer-syntaxes-not-supported (PS3.8
/// §9.3.3.2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "it has nothing to configure, and is named as a value"
)]
pub struct OursFirst;

impl ContextSelector for OursFirst {
    fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult {
        let Some(ours) = ours else {
            return ContextResult::AbstractSyntaxNotSupported;
        };
        ours.iter()
            .copied()
            .find(|uid| {
                context
                    .transfer_syntaxes
                    .iter()
                    .any(|name| name.uid() == Some(*uid))
            })
            .map_or(
                ContextResult::TransferSyntaxesNotSupported,
                ContextResult::accepted,
            )
    }
}
