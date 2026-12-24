//! The Verification SOP Class as SCP.

use std::future::Future;
use std::sync::Arc;

use crate::dictionary::uids;
use crate::net::dimse::{CEchoRq, CEchoRsp, Command, CommandField, Status};
use crate::net::server::Connection;

use super::VERIFICATION;
use crate::services::scp::{Operation, Service, SopClass};
use crate::services::standard_uid;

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
/// use dcmkit::net::dimse::{CEchoRq, Status};
/// use dcmkit::net::server::Connection;
/// use dcmkit::services::verification::EchoHandler;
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
#[expect(
    clippy::exhaustive_structs,
    reason = "it has nothing to configure, and is named as a value"
)]
pub struct Success;

impl EchoHandler for Success {
    async fn echo(&self, _: &Connection, _: &CEchoRq) -> Status {
        Status::SUCCESS
    }
}

/// The Verification SOP Class as SCP: the [`Service`] of an [`Scp`](crate::services::scp::Scp) that
/// answers C-ECHO requests.
///
/// It serves the Verification SOP Class in Implicit VR Little Endian, DICOM's default transfer
/// syntax (PS3.5 §10.1), or Explicit VR Little Endian, with the requestor as SCU, and performs
/// C-ECHO requests: each is answered with the status of its [`EchoHandler`], [`Success`] unless
/// [`with_handler`](Self::with_handler) gives another. [`Scp::new`](crate::services::scp::Scp::new)
/// registers one with [`Success`]; [`with_service`](crate::services::scp::Scp::with_service)
/// replaces it.
///
/// ```
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::scp::Scp;
/// use dcmkit::services::verification::{Success, Verification};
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
