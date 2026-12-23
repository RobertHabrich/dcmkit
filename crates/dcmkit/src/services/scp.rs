//! The frame of an SCP, which every service class plugs into: [`Scp`], a [`Handler`] for the
//! [`Server`](crate::net::server::Server) that answers association requests, and dispatches each
//! request to the [`Service`] registered for the SOP Class of its presentation context.
//!
//! What it does is supplied through traits, each with a default:
//!
//! | Hook | Trait | Default |
//! |------|-------|---------|
//! | which presentation contexts are accepted, in which transfer syntax | [`ContextSelector`] | [`OursFirst`] |
//! | whether the association is accepted | [`AcceptancePolicy`] | [`AcceptAll`] |
//! | what a request does | [`Service`] | [`Verification`], registered by [`Scp::new`] |
//!
//! So `Scp::new(identity)` alone is a Verification SCP, and each further service class is a
//! [`with_service`](Scp::with_service):
//!
//! ```
//! use dcmkit::net::server::{Server, ServerOptions};
//! use dcmkit::parser::Implementation;
//! use dcmkit::services::scp::Scp;
//!
//! # async fn run() -> Result<(), Box<dyn std::error::Error>> {
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//! let scp = Scp::new(identity).with_called_ae_titles(["ECHO_SCP".parse()?]);
//! let server = Server::bind("0.0.0.0:11112", ServerOptions::new()).await?;
//! // Serves until the process ends; a shutdown future such as `tokio::signal::ctrl_c` ends it.
//! server.serve(scp, std::future::pending()).await;
//! # Ok(())
//! # }
//! ```
//!
//! # Answering a request
//!
//! An association request is rejected if its application context is not DICOM's, or it calls
//! another AE title than those of [`with_called_ae_titles`](Scp::with_called_ae_titles), as
//! rejected-permanent by the service-user (PS3.8 §9.3.4). Otherwise the [`ContextSelector`]
//! answers each presentation context, the roles proposed are answered as the registered
//! [`SopClass`]es allow (PS3.7 Annex D.3.3.4), an Asynchronous Operations Window with one
//! operation at a time (PS3.7 Annex D.3.3.3), and the [`AcceptancePolicy`] has the last word: it
//! sees the acceptance, can change it, or reject the association instead.
//!
//! The SOP Classes a service invokes sub-operations of on the requestor, as the C-GET SCP does
//! with C-STOREs, are negotiated too ([`Service::invoked_sop_classes`]): a context for one is
//! accepted where the requestor proposes the SCP role for it, and that role is allowed, merged
//! with what a service registered for the same SOP Class allows (PS3.4 §C.5.3). A service that is
//! replaced or removed no longer invokes anything: [`Scp::sop_classes`] and
//! [`Scp::invoked_sop_classes`] follow the services registered now.
//!
//! # Serving an association
//!
//! The requests are taken one at a time. Each is performed by the service of its context's SOP
//! Class, through an [`Operation`]; the [`Scp`] refuses what no service performs, and the
//! association goes on (PS3.7 §9.1.5.1.4, PS3.7 Annex C):
//!
//! | Request | Response |
//! |---------|----------|
//! | a request of a service, for its SOP Class, on a context for it in which the peer is SCU | what the service sends |
//! | a request on a context for a SOP Class no service serves | Refused: SOP Class not supported, 0122H (PS3.7 §C.5.6) |
//! | a request on a context in which the peer may not be SCU (PS3.7 Annex D.3.3.4) | 0122H |
//! | a request the service does not perform, or one without a type in [`Command`], such as those of DIMSE-N | Unrecognized operation, 0211H (PS3.7 §C.5.23) |
//! | a request of the service for another SOP Class than its context's | 0122H |
//! | a C-ECHO for the Verification SOP Class, on a context for another | Mistyped argument, 0212H (PS3.7 §C.5.15) |
//! | a request with a faulty field | Processing failure, 0110H (PS3.7 §C.5.21), if it has a Message ID |
//! | a request the service performed without a final response | 0110H |
//! | another request while an operation waits in [`Operation::cancelled`] or [`Operation::request`] | 0110H; one that comes while it does anything else is taken in turn once it has ended |
//! | a request whose service [aborts](Operation::abort) the association, or that came while it ran | none: the A-ABORT ends them all |
//! | a response, or a C-CANCEL request, outside an operation | none: they are ignored |
//!
//! A refused request's data set is skipped. A C-CANCEL for a running operation is given to it
//! (PS3.7 §7.5.3.3): see [`Operation::cancelled`].
//!
//! It serves until the peer releases or aborts the association, the association fails, a
//! service aborts it ([`Operation::abort`], as the service-user, PS3.8 §7.3), or the server's
//! shutdown is requested: then no new request is taken. A running operation sees the shutdown
//! through [`Operation::shutdown`], and may end; the server's
//! [`shutdown_deadline`](crate::net::server::ServerOptions::shutdown_deadline) bounds how long it
//! has. When the [`Scp`] returns, the server releases the association if it is still open; one a
//! service aborted, it does not, and tells
//! [`EndReason::Aborted`](crate::net::server::EndReason::Aborted).
//!
//! # Testing
//!
//! An [`Scp`] serves an association over any connection, as every
//! [`Handler`] does: one of `tokio::io::duplex`, accepted with its
//! [`answer`](crate::net::server::Handler::answer), and served with
//! [`serve`](crate::net::server::Handler::serve), with a
//! [`Connection::new`](crate::net::server::Connection::new) and a
//! [`Shutdown::channel`](crate::net::server::Shutdown::channel).

mod operation;
mod policy;
mod service;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::core::Uid;
use crate::net::association::{Association, Message, Received};
use crate::net::dimse::{Command, CommandField, FieldError, Status};
use crate::net::negotiation::{
    Acceptor, AeTitle, AgreedContext, Answer, AssociationRequest, Name, Roles,
};
use crate::net::pdu::UserRejectReason;
use crate::net::server::{Connection, Handler, Shutdown};
use crate::parser::Implementation;
use tokio::io::{AsyncRead, AsyncWrite};

pub use operation::{Operation, OperationError, RequestData};
pub use policy::{AcceptAll, AcceptancePolicy, ContextSelector, OursFirst, Rejection};
pub use service::{Service, SopClass};

pub(in crate::services) use operation::can_invoke;
use policy::DynPolicy;
use service::Registered;

use crate::services::storage::registry_transfer_syntaxes;
use crate::services::verification::{VERIFICATION, Verification};

/// A future as the trait objects of this module give it.
type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// An SCP: the services it performs, and how it answers associations. A
/// [`Handler`] for the [`Server`](crate::net::server::Server).
///
/// See the [module documentation](self) for what it does.
///
/// ```
/// use dcmkit::net::dimse::{CEchoRq, Status};
/// use dcmkit::net::server::Connection;
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::scp::Scp;
/// use dcmkit::services::verification::{EchoHandler, Verification};
///
/// /// Answers every C-ECHO with Success, and says so.
/// struct Logged;
///
/// impl EchoHandler for Logged {
///     async fn echo(&self, connection: &Connection, _: &CEchoRq) -> Status {
///         println!("C-ECHO from {}", connection.peer);
///         Status::SUCCESS
///     }
/// }
///
/// # let identity = Implementation::LIBRARY;
/// let scp = Scp::new(identity).with_service(Verification::new().with_handler(Logged));
/// # let _ = scp;
/// ```
#[derive(Clone)]
pub struct Scp {
    identity: Implementation,
    called_ae_titles: Option<Vec<AeTitle>>,
    services: BTreeMap<Uid, Registration>,
    /// The SOP Classes the registered services invoke sub-operations of, on the requestor as
    /// their SCP ([`Service::invoked_sop_classes`]): the union over the registrations, made anew
    /// by `rebuild`.
    invoked: BTreeSet<Uid>,
    /// The transfer syntaxes of a context for a SOP Class that is only invoked: every one of the
    /// registry.
    invoked_transfer_syntaxes: Vec<Uid>,
    /// The answer to the optional items, made from the fields above.
    acceptor: Acceptor,
    policy: Arc<dyn DynPolicy>,
    selector: Arc<dyn ContextSelector>,
}

/// A service, as registered for one of its SOP Classes.
#[derive(Clone)]
struct Registration {
    /// As the service declared it, except that `requestor_roles` is the merged roles: the
    /// declared ones, with the SCP role added where a service invokes the SOP Class
    /// ([`Scp::rebuild`] sets it).
    sop_class: SopClass,
    /// The roles the service declared for the SOP Class, before the merge.
    declared_roles: Roles,
    /// The SOP Classes of the service's [`Service::invoked_sop_classes`], asked once.
    invoked: Arc<[Uid]>,
    service: Arc<dyn Registered>,
}

impl fmt::Debug for Scp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scp")
            .field("identity", &self.identity)
            .field("called_ae_titles", &self.called_ae_titles)
            .field(
                "sop_classes",
                &self
                    .services
                    .keys()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
            )
            .field(
                "invoked_sop_classes",
                &self
                    .invoked
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Scp {
    /// An SCP of `identity` with the defaults: the Verification Service Class, whose C-ECHO
    /// requests are answered with Success, in Implicit or Explicit VR Little Endian; every
    /// called AE title answered; [`OursFirst`] and [`AcceptAll`].
    ///
    /// `identity` is the identity of the application, which has no default (PS3.7 Annex
    /// D.3.3.2).
    #[must_use]
    pub fn new(identity: Implementation) -> Self {
        Self {
            identity,
            called_ae_titles: None,
            services: BTreeMap::new(),
            invoked: BTreeSet::new(),
            invoked_transfer_syntaxes: registry_transfer_syntaxes(),
            acceptor: Acceptor::new(identity),
            policy: Arc::new(AcceptAll),
            selector: Arc::new(OursFirst),
        }
        .with_service(Verification::new())
    }

    /// This SCP, with `service` registered for each of its [`sop_classes`](Service::sop_classes).
    /// It replaces the service registered for one of them before, the default Verification
    /// service included. The SOP Classes it [invokes](Service::invoked_sop_classes) are added to
    /// those of the other registered services. A service it replaces, for all of its SOP Classes,
    /// no longer counts: what it invoked is dropped with it.
    #[must_use]
    pub fn with_service(mut self, service: impl Service) -> Self {
        let invoked: Arc<[Uid]> = service.invoked_sop_classes().into();
        let sop_classes = service.sop_classes();
        let service: Arc<dyn Registered> = Arc::new(service);
        for sop_class in sop_classes {
            self.services.insert(
                sop_class.abstract_syntax,
                Registration {
                    declared_roles: sop_class.requestor_roles,
                    sop_class,
                    invoked: Arc::clone(&invoked),
                    service: Arc::clone(&service),
                },
            );
        }
        self.rebuild();
        self
    }

    /// This SCP, without a service for the Verification SOP Class: its contexts are not accepted
    /// by [`OursFirst`].
    #[must_use]
    pub fn without_verification(mut self) -> Self {
        self.services.remove(&VERIFICATION);
        self.rebuild();
        self
    }

    /// This SCP, answering only to these called AE titles, and rejecting a request for another
    /// as rejected-permanent by the service-user, called-AE-title-not-recognized (PS3.8
    /// §9.3.4). Without this call, every title is answered.
    #[must_use]
    pub fn with_called_ae_titles(mut self, titles: impl IntoIterator<Item = AeTitle>) -> Self {
        self.called_ae_titles = Some(titles.into_iter().collect());
        self.rebuild();
        self
    }

    /// This SCP, deciding with `policy` whether to accept an association, in place of
    /// [`AcceptAll`].
    #[must_use]
    pub fn with_policy(mut self, policy: impl AcceptancePolicy) -> Self {
        self.policy = Arc::new(policy);
        self
    }

    /// This SCP, choosing the presentation contexts with `selector`, in place of [`OursFirst`].
    #[must_use]
    pub fn with_selector(mut self, selector: impl ContextSelector) -> Self {
        self.selector = Arc::new(selector);
        self
    }

    /// The SOP Classes of the registered services, in the order of their UIDs, with the roles the
    /// requestor may take as the [`Scp`] allows them: those the service declared, and the SCP role
    /// too for a SOP Class a registered service [invokes](Service::invoked_sop_classes).
    pub fn sop_classes(&self) -> impl Iterator<Item = &SopClass> {
        self.services
            .values()
            .map(|registration| &registration.sop_class)
    }

    /// The SOP Classes the registered services invoke sub-operations of, on the requestor as
    /// their SCP ([`Service::invoked_sop_classes`]), in the order of their UIDs. A service that is
    /// replaced or removed no longer counts.
    pub fn invoked_sop_classes(&self) -> impl Iterator<Item = &Uid> {
        self.invoked.iter()
    }

    /// The transfer syntaxes a context for `abstract_syntax` is accepted in, the preferred one
    /// first, for `request`: those of the service registered for it; for a SOP Class that is only
    /// invoked, every one of the registry if `request` proposes the SCP role for it, else none.
    /// `None` for a SOP Class that is neither.
    fn ours(&self, abstract_syntax: Uid, request: &AssociationRequest) -> Option<&[Uid]> {
        if let Some(registration) = self.services.get(&abstract_syntax) {
            return Some(&registration.sop_class.transfer_syntaxes);
        }
        let proposes_scp = request.user_information.roles.iter().any(|selection| {
            selection.roles.scp && selection.sop_class.uid() == Some(abstract_syntax)
        });
        (proposes_scp && self.invoked.contains(&abstract_syntax))
            .then_some(self.invoked_transfer_syntaxes.as_slice())
    }

    /// Makes the acceptor anew from the identity, the titles and the services.
    fn rebuild(&mut self) {
        self.invoked = self
            .services
            .values()
            .flat_map(|registration| registration.invoked.iter().copied())
            .collect();
        let mut acceptor = Acceptor::new(self.identity);
        if let Some(titles) = &self.called_ae_titles {
            acceptor = acceptor.with_called_ae_titles(titles.iter().copied());
        }
        for (abstract_syntax, registration) in &mut self.services {
            // A SOP Class a service invokes: the requestor may be its SCP too (PS3.4 §C.5.3).
            // Always from the declared roles, so that the SCP role does not outlive the invoker.
            let mut roles = registration.declared_roles;
            roles.scp |= self.invoked.contains(abstract_syntax);
            registration.sop_class.requestor_roles = roles;
            let sop_class = &registration.sop_class;
            acceptor = acceptor
                .with_abstract_syntax(
                    *abstract_syntax,
                    sop_class.transfer_syntaxes.iter().copied(),
                )
                .with_requestor_roles(*abstract_syntax, roles);
        }
        for abstract_syntax in &self.invoked {
            if !self.services.contains_key(abstract_syntax) {
                acceptor = acceptor
                    .with_abstract_syntax(
                        *abstract_syntax,
                        self.invoked_transfer_syntaxes.iter().copied(),
                    )
                    .with_requestor_roles(*abstract_syntax, Roles::SCP);
            }
        }
        self.acceptor = acceptor;
    }

    /// What to do with a request received on `context_id`.
    fn dispatch(
        &self,
        contexts: &[AgreedContext],
        requestor: bool,
        context_id: u8,
        command: Result<Command, FieldError>,
    ) -> Dispatch<'_> {
        let Ok(command) = command else {
            return Dispatch::Refuse(Status::PROCESSING_FAILURE);
        };
        let field = command.command_field();
        if field.is_response() || field == CommandField::C_CANCEL_RQ {
            // Nothing to answer (PS3.7 §9.3.2.3): outside an operation, they belong to none.
            return Dispatch::Ignore;
        }
        let Some(affected) = affected_sop_class(&command) else {
            return Dispatch::Refuse(Status::UNRECOGNIZED_OPERATION);
        };
        let Some(context) = contexts.iter().find(|context| context.id == context_id) else {
            // Not possible: the association receives on accepted contexts only.
            return Dispatch::Refuse(Status::SOP_CLASS_NOT_SUPPORTED);
        };
        if field == CommandField::C_ECHO_RQ
            && affected.uid() == Some(VERIFICATION)
            && context.abstract_syntax != VERIFICATION
        {
            // "One of the parameters supplied has not been agreed for use on the Association"
            // (PS3.7 §9.1.5.1.4).
            return Dispatch::Refuse(Status::MISTYPED_ARGUMENT);
        }
        let Some(registration) = self.services.get(&context.abstract_syntax) else {
            return Dispatch::Refuse(Status::SOP_CLASS_NOT_SUPPORTED);
        };
        // The peer invokes operations as the SCU of the SOP Class (PS3.7 Annex D.3.3.4).
        if !can_invoke(context, !requestor) {
            return Dispatch::Refuse(Status::SOP_CLASS_NOT_SUPPORTED);
        }
        if !registration.service.operations().contains(&field) {
            return Dispatch::Refuse(Status::UNRECOGNIZED_OPERATION);
        }
        if affected.uid() != Some(context.abstract_syntax) {
            return Dispatch::Refuse(Status::SOP_CLASS_NOT_SUPPORTED);
        }
        Dispatch::Perform {
            service: &*registration.service,
            context: *context,
            command,
        }
    }
}

/// What the [`Scp`] does with a request.
#[allow(
    clippy::large_enum_variant,
    reason = "there is one per request, and it is soon taken apart"
)]
enum Dispatch<'a> {
    /// Nothing: it has no response.
    Ignore,
    /// Refuses it with this status.
    Refuse(Status),
    /// Gives it to `service`.
    Perform {
        service: &'a dyn Registered,
        context: AgreedContext,
        command: Command,
    },
}

/// The Affected SOP Class of a request of DIMSE-C, `None` for another command.
fn affected_sop_class(command: &Command) -> Option<&Name> {
    match command {
        Command::CEchoRq(request) => Some(&request.sop_class),
        Command::CStoreRq(request) => Some(&request.sop_class),
        Command::CFindRq(request) => Some(&request.sop_class),
        Command::CGetRq(request) => Some(&request.sop_class),
        Command::CMoveRq(request) => Some(&request.sop_class),
        _ => None,
    }
}

impl Handler for Scp {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        let chosen = self.acceptor.answer_with(request, |context| {
            let ours = context
                .abstract_syntax
                .uid()
                .and_then(|abstract_syntax| self.ours(abstract_syntax, request));
            self.selector.select(context, ours)
        });
        let mut accept = match chosen {
            Ok(Answer::Accept(accept)) => accept,
            Ok(rejected) => return rejected,
            // The selector accepted a context with a transfer syntax it does not propose.
            Err(_) => {
                return Answer::Reject(Rejection::transient(UserRejectReason::NoReasonGiven));
            }
        };
        match self.policy.decide(connection, request, &mut accept).await {
            Ok(()) => Answer::Accept(accept),
            Err(rejection) => Answer::Reject(rejection),
        }
    }

    async fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        loop {
            // `receive` is cancel-safe: a message cut off by the shutdown stays for the next call.
            let received = tokio::select! {
                biased;
                () = shutdown.requested() => return,
                received = association.receive() => received,
            };
            // Taken apart in a `let`: the data set is dropped here, and taken up again by the
            // operation, or skipped by the next call.
            let Ok(Received::Message(Message {
                context_id,
                set,
                command,
                ..
            })) = received
            else {
                return; // released, aborted, or failed
            };
            let dispatch = self.dispatch(
                association.contexts(),
                association.is_requestor(),
                context_id,
                command,
            );
            match dispatch {
                Dispatch::Ignore => {}
                Dispatch::Refuse(status) => {
                    if let Some(refusal) = set.refusal(status)
                        && association
                            .send_command_set(context_id, &refusal, None::<&[u8]>)
                            .await
                            .is_err()
                    {
                        return;
                    }
                }
                Dispatch::Perform {
                    service,
                    context,
                    command,
                } => {
                    let mut operation =
                        Operation::new(association, connection, shutdown, context, set, command);
                    service.perform(&mut operation).await;
                    if !operation.finish().await {
                        return;
                    }
                }
            }
        }
    }
}
