//! What a service of an SCP is: the SOP Classes it serves, the requests it performs, and how.

use std::future::Future;
use std::sync::Arc;

use crate::core::Uid;
use crate::net::dimse::CommandField;
use crate::net::negotiation::Roles;

use super::{Boxed, Operation};

/// A SOP Class a [`Service`] serves, and how its presentation contexts are accepted.
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::dictionary::uids;
/// use dcmkit::net::negotiation::Roles;
/// use dcmkit::services::scp::SopClass;
///
/// let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
/// let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
/// let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
/// let sop_class = SopClass::new(ct, [explicit, implicit]).with_requestor_roles(Roles::BOTH);
/// assert_eq!(sop_class.transfer_syntaxes, [explicit, implicit]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SopClass {
    /// The SOP Class, the abstract syntax of its presentation contexts.
    pub abstract_syntax: Uid,
    /// The transfer syntaxes it is served in, the preferred one first. The default
    /// [`ContextSelector`](super::ContextSelector), [`OursFirst`](super::OursFirst), accepts a
    /// context with the first of these that it proposes.
    pub transfer_syntaxes: Vec<Uid>,
    /// The roles the association-requestor may have for it, if it proposes them (PS3.7 Annex
    /// D.3.3.4). [`Roles::SCU`] by default: the requestor invokes the operations, and we perform
    /// them. A requestor that proposes no roles is SCU, whatever is allowed here. Where another
    /// service invokes sub-operations of the SOP Class ([`Service::invoked_sop_classes`]), the
    /// [`Scp`](super::Scp) allows the SCP role too.
    pub requestor_roles: Roles,
}

impl SopClass {
    /// `abstract_syntax` in `transfer_syntaxes`, the preferred one first, with the requestor as
    /// its SCU.
    #[must_use]
    pub fn new(abstract_syntax: Uid, transfer_syntaxes: impl IntoIterator<Item = Uid>) -> Self {
        Self {
            abstract_syntax,
            transfer_syntaxes: transfer_syntaxes.into_iter().collect(),
            requestor_roles: Roles::SCU,
        }
    }

    /// This SOP Class, with the requestor allowed `roles`: [`Roles::BOTH`] for the storage SOP
    /// Classes of a C-GET, whose instances the requestor receives on the same association.
    #[must_use]
    pub const fn with_requestor_roles(mut self, roles: Roles) -> Self {
        self.requestor_roles = roles;
        self
    }
}

/// A service of an [`Scp`](super::Scp): the SOP Classes it serves, the requests it performs,
/// and what it does with each.
///
/// This is the low-level trait of the frame, one per service class. Each service class has a
/// handler trait of its own on top, for applications: [`EchoHandler`] for the Verification
/// Service Class, whose service is [`Verification`]. An application implements `Service` itself
/// only for what the library has no service class for, or to replace one.
///
/// [`perform`](Self::perform) is an `async fn` in an implementation, whose future must be
/// [`Send`]: each association is served in a task of its own, on any thread of the runtime. One
/// service serves every association at once, so it takes `&self`, and shares its state as it
/// sees fit.
///
/// ```
/// use dcmkit::core::Uid;
/// use dcmkit::dictionary::uids;
/// use dcmkit::net::dimse::{CEchoRsp, Command, CommandField, Status};
/// use dcmkit::services::scp::{Operation, Service, SopClass};
///
/// /// Answers every C-ECHO with Success, as `Verification` does.
/// struct Echo;
///
/// impl Service for Echo {
///     fn sop_classes(&self) -> Vec<SopClass> {
///         let verification = Uid::new(uids::VERIFICATION).expect("a UID");
///         let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).expect("a UID");
///         vec![SopClass::new(verification, [implicit])]
///     }
///
///     fn operations(&self) -> &[CommandField] {
///         &[CommandField::C_ECHO_RQ]
///     }
///
///     async fn perform(&self, operation: &mut Operation<'_>) {
///         let Command::CEchoRq(request) = operation.command() else {
///             return; // not possible: only a C-ECHO-RQ comes here
///         };
///         let response = CEchoRsp::answering(request, Status::SUCCESS);
///         // An error ends the operation: the association has failed.
///         let _ = operation.respond(&response.into(), None::<&[u8]>).await;
///     }
/// }
/// ```
///
/// [`EchoHandler`]: crate::services::verification::EchoHandler
/// [`Verification`]: crate::services::verification::Verification
pub trait Service: Send + Sync + 'static {
    /// The SOP Classes the service serves. It is asked once, when the service is
    /// [registered](super::Scp::with_service).
    fn sop_classes(&self) -> Vec<SopClass>;

    /// The requests the service performs, such as [`CommandField::C_STORE_RQ`]. The
    /// [`Scp`](super::Scp) refuses the others with Unrecognized operation, 0211H (PS3.7
    /// §C.5.23), and does not call [`perform`](Self::perform) for them.
    fn operations(&self) -> &[CommandField];

    /// Performs `operation`, one request: one of [`operations`](Self::operations), for one of
    /// the [`sop_classes`](Self::sop_classes), on a presentation context for it in which the peer
    /// is the SCU.
    ///
    /// It sends the responses with [`Operation::respond`]. If it returns without a final one,
    /// the request is answered with Processing failure, 0110H (PS3.7 §C.5.21). It is given the
    /// association's requests one at a time: the next request is not received until it has
    /// returned. A service that must not go on with the association aborts it with
    /// [`Operation::abort`]: the request then gets no further response, not even the Processing
    /// failure, and the association is not served further.
    fn perform(&self, operation: &mut Operation<'_>) -> impl Future<Output = ()> + Send;

    /// The SOP Classes whose operations the service invokes on the peer as sub-operations of its
    /// own, on the same association, as their SCU where the association-requestor is their SCP:
    /// the Storage SOP Classes of the C-STOREs of a C-GET (PS3.4 §C.4.3.3.1, §C.5.3). It is asked
    /// once, when the service is [registered](super::Scp::with_service). None by default.
    ///
    /// The [`Scp`](super::Scp) accepts a presentation context for each of them on which the
    /// requestor proposes the SCP role (PS3.7 Annex D.3.3.4), in every transfer syntax of the
    /// registry, Explicit VR Little Endian first, as a sub-operation sends an instance in the
    /// transfer syntax it is stored in, and answers the role with the SCP role allowed. For a SOP
    /// Class a service is also registered for, as a Storage SCP is, its context is accepted as
    /// that service's [`SopClass`] says, in its transfer syntaxes, and the roles allowed are
    /// those of the [`SopClass`] with the SCP role added: the requestor may then send C-STOREs
    /// to that service, and receive those of the sub-operations, on the same context. A context
    /// for a SOP Class only invoked, on which the requestor does not propose the SCP role, is
    /// not accepted: nothing could go on it. A service whose [`sop_classes`](Self::sop_classes)
    /// is empty is never registered, so what it invokes is ignored.
    fn invoked_sop_classes(&self) -> Vec<Uid> {
        Vec::new()
    }
}

impl<T: Service> Service for Arc<T> {
    fn sop_classes(&self) -> Vec<SopClass> {
        T::sop_classes(self)
    }

    fn invoked_sop_classes(&self) -> Vec<Uid> {
        T::invoked_sop_classes(self)
    }

    fn operations(&self) -> &[CommandField] {
        T::operations(self)
    }

    fn perform(&self, operation: &mut Operation<'_>) -> impl Future<Output = ()> + Send {
        T::perform(self, operation)
    }
}

/// [`Service`] as a trait object, which the [`Scp`](super::Scp) keeps its services as (ADR 0007
/// §3).
pub(super) trait Registered: Send + Sync {
    fn operations(&self) -> &[CommandField];

    fn perform<'a>(&'a self, operation: &'a mut Operation<'_>) -> Boxed<'a, ()>;
}

impl<T: Service> Registered for T {
    fn operations(&self) -> &[CommandField] {
        Service::operations(self)
    }

    fn perform<'a>(&'a self, operation: &'a mut Operation<'_>) -> Boxed<'a, ()> {
        Box::pin(Service::perform(self, operation))
    }
}
