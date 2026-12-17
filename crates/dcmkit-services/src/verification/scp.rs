//! The Verification SOP Class as SCP.

use std::future::Future;
use std::sync::Arc;

use dcmkit_dictionary::uids;
use dcmkit_net::association::{Association, Message, Received};
use dcmkit_net::dimse::{CEchoRq, CEchoRsp, Command, CommandField, Status};
use dcmkit_net::negotiation::{Acceptor, AeTitle, Answer, AssociationRequest};
use dcmkit_net::server::{Connection, Handler, Shutdown};
use dcmkit_parser::Implementation;
use tokio::io::{AsyncRead, AsyncWrite};

use super::{VERIFICATION, standard_uid};
use crate::scp::{Operation, Service, SopClass};

/// What the SCP answers a C-ECHO request with: the application's part of the Verification SOP
/// Class as SCP.
///
/// An implementation writes `async fn echo`, whose future must be [`Send`]: each association is
/// served in a task of its own, on any thread of the runtime. One handler serves every
/// association at once.
///
/// ```
/// use std::sync::atomic::{AtomicU64, Ordering};
///
/// use dcmkit_net::dimse::{CEchoRq, Status};
/// use dcmkit_net::server::Connection;
/// use dcmkit_services::verification::EchoHandler;
///
/// /// Counts the C-ECHO requests, and answers each with Success.
/// #[derive(Default)]
/// struct Counting(AtomicU64);
///
/// impl EchoHandler for Counting {
///     async fn echo(&self, _: &Connection, _: &CEchoRq) -> Status {
///         self.0.fetch_add(1, Ordering::Relaxed);
///         Status::SUCCESS
///     }
/// }
/// ```
pub trait EchoHandler: Send + Sync + 'static {
    /// The status of the response to `request`, a C-ECHO request for the Verification SOP Class
    /// on `connection`.
    ///
    /// The statuses PS3.7 §9.1.5.1.4 gives are Success, and the failures Refused: SOP Class not
    /// supported, Duplicate invocation, Mistyped argument and Unrecognized operation. Whatever it
    /// returns is sent, but for a status the standard assigns to no class, which cannot be
    /// (PS3.7 Annex C): the request is answered with Processing failure, 0110H, then.
    fn echo(
        &self,
        connection: &Connection,
        request: &CEchoRq,
    ) -> impl Future<Output = Status> + Send;
}

impl<H: EchoHandler> EchoHandler for Arc<H> {
    fn echo(
        &self,
        connection: &Connection,
        request: &CEchoRq,
    ) -> impl Future<Output = Status> + Send {
        H::echo(self, connection, request)
    }
}

/// The default [`EchoHandler`]: it answers every C-ECHO request with Success (PS3.4 Annex A).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Success;

impl EchoHandler for Success {
    async fn echo(&self, _: &Connection, _: &CEchoRq) -> Status {
        Status::SUCCESS
    }
}

/// The Verification SOP Class as SCP: a [`Handler`] for the
/// [`Server`](dcmkit_net::server::Server).
///
/// It accepts associations with the Verification SOP Class in Implicit VR Little Endian, DICOM's
/// default transfer syntax (PS3.5 §10.1), or Explicit VR Little Endian, and serves them with
/// [`serve`]: C-ECHO requests are answered with the status of its [`EchoHandler`], [`Success`]
/// unless [`with_handler`](Self::with_handler) gives another; the other requests are refused, as
/// the [module documentation](super) says.
///
/// ```
/// use dcmkit_net::server::{Server, ServerOptions};
/// use dcmkit_parser::Implementation;
/// use dcmkit_services::verification::VerificationScp;
///
/// # async fn run() -> Result<(), Box<dyn std::error::Error>> {
/// let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
/// let scp = VerificationScp::new(identity).with_called_ae_titles(["ECHO_SCP".parse()?]);
/// let server = Server::bind("0.0.0.0:11112", ServerOptions::new()).await?;
/// // Serves until the process ends; a shutdown future such as `tokio::signal::ctrl_c` ends it.
/// server.serve(scp, std::future::pending()).await;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct VerificationScp<H = Success> {
    acceptor: Acceptor,
    handler: H,
}

impl VerificationScp {
    /// An SCP of `identity` that answers every C-ECHO request with Success, and answers to every
    /// called AE title.
    ///
    /// `identity` is the identity of the application, which has no default (PS3.7 Annex
    /// D.3.3.2).
    #[must_use]
    pub fn new(identity: Implementation) -> Self {
        Self {
            acceptor: Acceptor::new(identity).with_abstract_syntax(
                VERIFICATION,
                [
                    standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
                    standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                ],
            ),
            handler: Success,
        }
    }
}

impl<H> VerificationScp<H> {
    /// This SCP, answering C-ECHO requests with the status of `handler`.
    #[must_use]
    pub fn with_handler<H2: EchoHandler>(self, handler: H2) -> VerificationScp<H2> {
        VerificationScp {
            acceptor: self.acceptor,
            handler,
        }
    }

    /// This SCP, answering only to these called AE titles, and rejecting a request for another,
    /// as [`Acceptor::with_called_ae_titles`] does.
    #[must_use]
    pub fn with_called_ae_titles(mut self, titles: impl IntoIterator<Item = AeTitle>) -> Self {
        self.acceptor = self.acceptor.with_called_ae_titles(titles);
        self
    }

    /// The policy that answers the requests.
    #[must_use]
    pub const fn acceptor(&self) -> &Acceptor {
        &self.acceptor
    }

    /// The handler of the C-ECHO requests.
    #[must_use]
    pub const fn handler(&self) -> &H {
        &self.handler
    }
}

impl<H: EchoHandler> Handler for VerificationScp<H> {
    async fn answer(&self, _: &Connection, request: &AssociationRequest) -> Answer {
        self.acceptor.answer(request)
    }

    async fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        serve(connection, association, shutdown, &self.handler).await;
    }
}

/// Serves `association` as a Verification SCP: answers its C-ECHO requests with the status of
/// `handler`, and refuses its other requests, as the [module documentation](super) says, until
/// the association ends or `shutdown` is requested.
///
/// It is the loop of [`VerificationScp`], for an application's own
/// [`Handler`] to call from its [`serve`](Handler::serve). It returns when the peer releases or
/// aborts the association, when the association fails, or once `shutdown` is requested while it
/// waits for a request; the association is left as it is then, for the server to release.
///
/// It does not check that the peer may be the SCU of the Verification SOP Class on the context
/// of a request: which roles the peer has is the policy's that accepted the association (PS3.7
/// Annex D.3.3.4). With the [`Acceptor`] of [`VerificationScp`], the requestor is always the SCU.
pub async fn serve<S, H>(
    connection: &Connection,
    association: &mut Association<S>,
    shutdown: &Shutdown,
    handler: &H,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    H: EchoHandler,
{
    loop {
        // `receive` is cancel-safe: a message cut off by the shutdown stays for the next call.
        let received = tokio::select! {
            biased;
            () = shutdown.requested() => return,
            received = association.receive() => received,
        };
        // Taken apart in a `let`: a data set, which nothing here reads, is dropped, and skipped by
        // the next call on the association.
        let Ok(Received::Message(Message {
            context_id,
            set,
            command,
            ..
        })) = received
        else {
            return; // released, aborted, or failed
        };
        let abstract_syntax = association
            .contexts()
            .iter()
            .find(|context| context.id == context_id)
            .map(|context| context.abstract_syntax);
        let response = match command {
            Ok(Command::CEchoRq(request)) => {
                let status = if request.sop_class.uid() != Some(VERIFICATION) {
                    // Another SOP Class (PS3.7 §9.1.5.1.4, PS3.7 §C.5.6).
                    Status::SOP_CLASS_NOT_SUPPORTED
                } else if abstract_syntax != Some(VERIFICATION) {
                    // The Verification SOP Class, on a context not agreed for it: "one of the
                    // parameters supplied has not been agreed for use on the Association" (PS3.7
                    // §9.1.5.1.4).
                    Status::MISTYPED_ARGUMENT
                } else {
                    handler.echo(connection, &request).await
                };
                let response = Command::from(CEchoRsp::answering(&request, status));
                // A status of no class cannot be sent (PS3.7 Annex C): Processing failure then.
                match response.to_set() {
                    Ok(response) => response,
                    Err(_) => match set.refusal(Status::PROCESSING_FAILURE) {
                        Some(refusal) => refusal,
                        None => continue,
                    },
                }
            }
            // A request this SCP does not perform: Unrecognized operation (PS3.7 §C.5.23). None
            // for a response or a C-CANCEL request, which have no response (PS3.7 §9.3.2.3).
            Ok(_) => match set.refusal(Status::UNRECOGNIZED_OPERATION) {
                Some(refusal) => refusal,
                None => continue,
            },
            // A request with a faulty field: Processing failure (PS3.7 §C.5.21), where it has a
            // Message ID to respond to.
            Err(_) => match set.refusal(Status::PROCESSING_FAILURE) {
                Some(refusal) => refusal,
                None => continue,
            },
        };
        if association
            .send_command_set(context_id, &response, None::<&[u8]>)
            .await
            .is_err()
        {
            return;
        }
    }
}

/// The Verification SOP Class as SCP: the [`Service`] of an [`Scp`](crate::scp::Scp) that
/// answers C-ECHO requests.
///
/// It serves the Verification SOP Class in Implicit VR Little Endian, DICOM's default transfer
/// syntax (PS3.5 §10.1), or Explicit VR Little Endian, with the requestor as SCU, and performs
/// C-ECHO requests: each is answered with the status of its [`EchoHandler`], [`Success`] unless
/// [`with_handler`](Self::with_handler) gives another. [`Scp::new`](crate::scp::Scp::new)
/// registers one with [`Success`]; [`with_service`](crate::scp::Scp::with_service) replaces it.
///
/// ```
/// use dcmkit_parser::Implementation;
/// use dcmkit_services::scp::Scp;
/// use dcmkit_services::verification::{Success, Verification};
///
/// # let identity = Implementation::LIBRARY;
/// // What `Scp::new` has already.
/// let scp = Scp::new(identity).with_service(Verification::new().with_handler(Success));
/// # let _ = scp;
/// ```
#[derive(Debug, Clone, Default)]
pub struct Verification<H = Success> {
    handler: H,
}

impl Verification {
    /// The service, answering every C-ECHO request with Success.
    #[must_use]
    pub const fn new() -> Self {
        Self { handler: Success }
    }
}

impl<H> Verification<H> {
    /// This service, answering C-ECHO requests with the status of `handler`.
    #[must_use]
    pub fn with_handler<H2: EchoHandler>(self, handler: H2) -> Verification<H2> {
        Verification { handler }
    }

    /// The handler of the C-ECHO requests.
    #[must_use]
    pub const fn handler(&self) -> &H {
        &self.handler
    }
}

impl<H: EchoHandler> Service for Verification<H> {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(
            VERIFICATION,
            [
                standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
                standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
            ],
        )]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_ECHO_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CEchoRq(request) = operation.command().clone() else {
            return; // not possible: the frame gives C-ECHO requests only
        };
        let status = self.handler.echo(operation.connection(), &request).await;
        let response = CEchoRsp::answering(&request, status);
        // A status of no class cannot be sent (PS3.7 Annex C), and the frame answers with
        // Processing failure then. Any other error is one of the association, which is over.
        let _ = operation.respond(&response.into(), None::<&[u8]>).await;
    }
}
