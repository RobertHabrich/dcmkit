//! One operation of an SCP: the request, and the association it came on, for the service that
//! performs it.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::dictionary::tags;
use crate::net::association::{Association, AssociationError, Message, Received};
use crate::net::dimse::{
    Command, CommandEncodeError, CommandField, CommandSet, FieldError, Status, StatusClass,
};
use crate::net::negotiation::{AgreedContext, AssociationAccept, AssociationRequest};
use crate::net::pdu::Abort;
use crate::net::server::{Connection, Shutdown};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::Boxed;

/// How many refusals of requests received while an operation runs are held until they can be
/// sent. A peer that sends more, beyond the window of one outstanding operation (PS3.7 Annex
/// D.3.3.3), is not read from until they are out.
const MAX_HELD_REFUSALS: usize = 16;

/// A message an operation has received, without its data set, or the end of the association.
#[allow(
    clippy::large_enum_variant,
    reason = "there is one per call, and it is soon taken apart"
)]
pub(in crate::services) enum Inbound {
    /// A message. Its data set, if it has one, is skipped by the next call.
    Message {
        context_id: u8,
        set: CommandSet,
        command: Result<Command, FieldError>,
    },
    /// The peer has released the association.
    Released,
    /// The peer has aborted the association.
    Aborted(Abort),
}

/// An [`Association`] over any connection, as an [`Operation`] uses it: a trait object, so that
/// neither an operation nor a service is generic over the connection.
pub(in crate::services) trait Channel: Send {
    fn contexts(&self) -> &[AgreedContext];
    fn proposal(&self) -> &AssociationRequest;
    fn acceptance(&self) -> &AssociationAccept;
    fn is_requestor(&self) -> bool;
    fn next_message_id(&mut self) -> u16;
    /// Reads the data set of the message received last, from where reading it stopped: the end
    /// if there is nothing left of it.
    fn poll_data(&mut self, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>>;
    fn send<'a>(
        &'a mut self,
        context_id: u8,
        set: &'a CommandSet,
        data: Option<&'a mut (dyn AsyncRead + Send + Unpin)>,
    ) -> Boxed<'a, Result<(), AssociationError>>;
    /// [`send`](Self::send) with a command, encoded by the association into a buffer it keeps:
    /// [`Association::send`], whose one error before anything is sent is
    /// [`AssociationError::Command`].
    fn send_command<'a>(
        &'a mut self,
        context_id: u8,
        command: &'a Command,
        data: Option<&'a mut (dyn AsyncRead + Send + Unpin)>,
    ) -> Boxed<'a, Result<(), AssociationError>>;
    fn receive(&mut self) -> Boxed<'_, Result<Inbound, AssociationError>>;
    /// [`receive`](Self::receive) while an operation is performed, which does not count as
    /// idle: [`Association::receive_while_busy`].
    fn receive_while_busy(&mut self) -> Boxed<'_, Result<Inbound, AssociationError>>;
    /// Aborts the association as the service-user: [`Association::abort_in_place`], whose one
    /// error, [`AssociationError::Broken`], leaves the association aborted all the same.
    fn abort(&mut self) -> Boxed<'_, ()>;
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Channel for Association<S> {
    fn contexts(&self) -> &[AgreedContext] {
        Self::contexts(self)
    }

    fn proposal(&self) -> &AssociationRequest {
        Self::proposal(self)
    }

    fn acceptance(&self) -> &AssociationAccept {
        Self::acceptance(self)
    }

    fn is_requestor(&self) -> bool {
        Self::is_requestor(self)
    }

    fn next_message_id(&mut self) -> u16 {
        Self::next_message_id(self)
    }

    fn poll_data(&mut self, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.data() {
            Some(mut data) => Pin::new(&mut data).poll_read(cx, buf),
            None => Poll::Ready(Ok(())),
        }
    }

    fn send<'a>(
        &'a mut self,
        context_id: u8,
        set: &'a CommandSet,
        data: Option<&'a mut (dyn AsyncRead + Send + Unpin)>,
    ) -> Boxed<'a, Result<(), AssociationError>> {
        Box::pin(self.send_command_set(context_id, set, data))
    }

    fn send_command<'a>(
        &'a mut self,
        context_id: u8,
        command: &'a Command,
        data: Option<&'a mut (dyn AsyncRead + Send + Unpin)>,
    ) -> Boxed<'a, Result<(), AssociationError>> {
        Box::pin(Self::send(self, context_id, command, data))
    }

    fn receive(&mut self) -> Boxed<'_, Result<Inbound, AssociationError>> {
        Box::pin(async move { inbound(Self::receive(self).await?) })
    }

    fn receive_while_busy(&mut self) -> Boxed<'_, Result<Inbound, AssociationError>> {
        Box::pin(async move { inbound(Self::receive_while_busy(self).await?) })
    }

    fn abort(&mut self) -> Boxed<'_, ()> {
        Box::pin(async move {
            // `Broken`, its one error, says why the association was aborted already: it is
            // aborted either way.
            let _ = self.abort_in_place().await;
        })
    }
}

/// What an operation takes of `received`.
fn inbound<S>(received: Received<'_, S>) -> Result<Inbound, AssociationError> {
    // Taken apart in a `let`: the data set is dropped, and skipped by the next call.
    match received {
        Received::Message(Message {
            context_id,
            set,
            command,
            ..
        }) => Ok(Inbound::Message {
            context_id,
            set,
            command,
        }),
        Received::Released => Ok(Inbound::Released),
        Received::Aborted(abort) => Ok(Inbound::Aborted(abort)),
        // Every end but these is an error of the association; a new kind of end most likely
        // too.
        _ => Err(AssociationError::Ended),
    }
}

/// Why an [`Operation`] could not do what was asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OperationError {
    /// The final response of the operation has been sent already: a response with a status
    /// other than Pending ends it (PS3.7 Annex C). Nothing was sent.
    #[error("the operation has had its final response")]
    Finished,

    /// The command is not a response to the request of the operation: its Command Field is not
    /// that of the request with the response bit, or its Message ID Being Responded To is not the
    /// request's Message ID. Nothing was sent.
    #[error("a {command} is not the response to the operation's request")]
    NotTheResponse {
        /// The command.
        command: CommandField,
    },

    /// The command of a sub-operation is not a request that has a response: a response, or a
    /// C-CANCEL request. Nothing was sent.
    #[error("a {command} is no request with a response")]
    NotARequest {
        /// The command.
        command: CommandField,
    },

    /// The presentation context of a sub-operation was not accepted, or this side may not be
    /// the SCU of its SOP Class on it (PS3.7 Annex D.3.3.4). Nothing was sent.
    #[error("presentation context {context_id} is not one this side can invoke operations on")]
    NotScu {
        /// The ID of the context.
        context_id: u8,
    },

    /// The command cannot be sent: it is not what the standard has a sender send, such as a
    /// response with a status of no class. Nothing was sent.
    #[error("the command cannot be sent: {0}")]
    Command(#[source] CommandEncodeError),

    /// The association failed, or the message could not be sent: [`AssociationError`] says
    /// whether the association is over.
    #[error(transparent)]
    Association(#[from] AssociationError),

    /// The peer released the association before it responded to a sub-operation. The
    /// association is over.
    #[error("the peer released the association before it responded")]
    Released,

    /// The peer aborted the association before it responded to a sub-operation, with this
    /// A-ABORT PDU. The association is over.
    #[error("the peer aborted the association before it responded: {0:?}")]
    Aborted(Abort),

    /// The peer responded to a sub-operation with a response that has a faulty field. Its data
    /// set, if it had one, is skipped; the association goes on.
    #[error("the peer responded with a faulty message: {0}")]
    Malformed(#[source] FieldError),
}

/// One operation of an [`Scp`](super::Scp): a request, which a [`Service`](super::Service)
/// performs, and the association it came on.
///
/// The operation gives the request ([`command`](Self::command), its data set with
/// [`data`](Self::data)), and what the association has agreed. Through it, the service sends the
/// responses ([`respond`](Self::respond)), invokes sub-operations on the same association
/// ([`request`](Self::request), for C-GET), and hears of a C-CANCEL
/// ([`cancelled`](Self::cancelled)) and of the server's [`shutdown`](Self::shutdown).
///
/// One operation is outstanding at a time: the [`Scp`](super::Scp) answers every request for an
/// Asynchronous Operations Window with one (PS3.7 Annex D.3.3.3). While it runs, only a C-CANCEL
/// for it, and the responses to its sub-operations, may come from the peer. The association is
/// read only while the operation waits in [`cancelled`](Self::cancelled) or
/// [`request`](Self::request): another request that comes then is refused with Processing
/// failure, 0110H (PS3.7 §C.5.21), its data set skipped, and the operation goes on. One that
/// comes while the operation does anything else is not read until the operation has ended, and is
/// then taken in turn as any request is.
///
/// A service that must not go on with the association, such as one whose peer breaks the rules
/// of the service, [`abort`](Self::abort)s it: the A-ABORT goes out at once, and the
/// [`Scp`](super::Scp) serves the association no longer.
#[allow(
    clippy::struct_excessive_bools,
    reason = "five facts of an operation, each on its own, not the states of one machine"
)]
pub struct Operation<'a> {
    channel: &'a mut dyn Channel,
    connection: &'a Connection,
    shutdown: &'a Shutdown,
    context: AgreedContext,
    set: CommandSet,
    command: Command,
    /// Whether the request has a data set that no receive has skipped yet.
    data: bool,
    /// Whether the final response has been sent.
    finished: bool,
    /// Whether a C-CANCEL for the operation has come.
    cancelled: bool,
    /// Whether a receive has found the end of the association, or the operation has aborted
    /// it.
    ended: bool,
    /// Whether the operation has aborted the association.
    aborted: bool,
    /// Refusals of requests received while the operation runs, to be sent.
    refusals: VecDeque<(u8, CommandSet)>,
}

impl fmt::Debug for Operation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Operation")
            .field("connection", &self.connection)
            .field("context", &self.context)
            .field("command", &self.command)
            .field("finished", &self.finished)
            .field("cancelled", &self.cancelled)
            .finish_non_exhaustive()
    }
}

impl<'a> Operation<'a> {
    /// The operation of `command`, received on `context` of `channel`.
    pub(super) fn new(
        channel: &'a mut dyn Channel,
        connection: &'a Connection,
        shutdown: &'a Shutdown,
        context: AgreedContext,
        set: CommandSet,
        command: Command,
    ) -> Self {
        Self {
            channel,
            connection,
            shutdown,
            context,
            data: set.has_data_set(),
            set,
            command,
            finished: false,
            cancelled: false,
            ended: false,
            aborted: false,
            refusals: VecDeque::new(),
        }
    }

    /// The connection the association is on.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        self.connection
    }

    /// The server's shutdown. An operation that takes long should end soon once it is
    /// [requested](Shutdown::requested), with a final response such as Cancel, FE00H, or a
    /// failure: at the server's
    /// [`shutdown_deadline`](crate::net::server::ServerOptions::shutdown_deadline), the
    /// association is aborted wherever the operation waits.
    #[must_use]
    pub const fn shutdown(&self) -> &Shutdown {
        self.shutdown
    }

    /// The presentation context of the request, on which the responses go.
    #[must_use]
    pub const fn context(&self) -> &AgreedContext {
        &self.context
    }

    /// Every presentation context both sides can use, as
    /// [`Association::contexts`] has them: for the sub-operations of a C-GET, which go on the
    /// contexts of their own SOP Classes.
    #[must_use]
    pub fn contexts(&self) -> &[AgreedContext] {
        self.channel.contexts()
    }

    /// The association request, with the AE titles and the peer's implementation.
    #[must_use]
    pub fn proposal(&self) -> &AssociationRequest {
        self.channel.proposal()
    }

    /// The acceptance of the association.
    #[must_use]
    pub fn acceptance(&self) -> &AssociationAccept {
        self.channel.acceptance()
    }

    /// The request: one of the service's [`operations`](super::Service::operations), with its
    /// Affected SOP Class the abstract syntax of its [`context`](Self::context).
    #[must_use]
    pub const fn command(&self) -> &Command {
        &self.command
    }

    /// The command set of the request as received, with elements [`Command`] does not keep.
    #[must_use]
    pub const fn command_set(&self) -> &CommandSet {
        &self.set
    }

    /// The Message ID of the request, which its responses answer.
    #[must_use]
    pub fn message_id(&self) -> u16 {
        // Every request a service is given has one: the frame refuses those without.
        self.set.message_id().unwrap_or_default()
    }

    /// The data set of the request, read as it arrives, if it has one: a C-STORE's instance, a
    /// C-FIND's Identifier. It is read through the association's receive buffer, without a copy
    /// of the whole, and it can be taken up again after a [`respond`](Self::respond), where
    /// reading stopped.
    ///
    /// `None` if the request has no data set, or [`cancelled`](Self::cancelled) or
    /// [`request`](Self::request) has received from the association since, which skips what was
    /// left of it, or the operation has [aborted](Self::abort) the association. What is not read
    /// when the operation ends is skipped.
    pub fn data(&mut self) -> Option<RequestData<'_>> {
        if self.data {
            Some(RequestData {
                channel: &mut *self.channel,
            })
        } else {
            None
        }
    }

    /// A Message ID for a sub-operation's request, from the association's
    /// [`next_message_id`](Association::next_message_id).
    pub fn next_message_id(&mut self) -> u16 {
        self.channel.next_message_id()
    }

    /// Whether a C-CANCEL for this operation has come (PS3.7 §7.5.3.3): seen by
    /// [`cancelled`](Self::cancelled) or [`request`](Self::request).
    #[must_use]
    pub const fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// Sends `response`, with its data set from `data`, on the context of the request, and waits
    /// until it is out: a peer that reads slowly holds the operation back.
    ///
    /// `response` must answer the request: the same command with the response bit, and the
    /// request's Message ID as its Message ID Being Responded To; the typed responses'
    /// `answering` makes one. A response whose status is not Pending is the final one (PS3.7
    /// Annex C): nothing can be sent after it. Without a data set, `data` is `None::<&[u8]>`.
    ///
    /// # Errors
    ///
    /// [`OperationError::Finished`], [`OperationError::NotTheResponse`] and
    /// [`OperationError::Command`] before anything is sent; [`OperationError::Association`] if
    /// it could not be sent, with [`AssociationError::Ended`] once the operation has
    /// [aborted](Self::abort) the association.
    ///
    /// # Cancel safety
    ///
    /// Cancelled in the middle of the message, it leaves the association broken, as
    /// [`Association::send`] does.
    pub async fn respond(
        &mut self,
        response: &Command,
        data: Option<impl AsyncRead + Unpin + Send>,
    ) -> Result<(), OperationError> {
        if self.aborted {
            return Err(AssociationError::Ended.into());
        }
        if self.finished {
            return Err(OperationError::Finished);
        }
        // Read from the response itself, which the association encodes into a buffer of its
        // own: a response allocates no command set.
        let (responds_to, pending) = if let Some(fields) = response_fields(response) {
            fields
        } else {
            let set = response.to_set().map_err(OperationError::Command)?;
            (set.message_id_being_responded_to(), is_pending(&set))
        };
        let command = response.command_field();
        if command != response_field(self.set.command_field())
            || responds_to != Some(self.message_id())
        {
            // A command that cannot be sent is refused as that first.
            response.to_set().map_err(OperationError::Command)?;
            return Err(OperationError::NotTheResponse { command });
        }
        if !self.refusals.is_empty() {
            // Before the refusals go out: nothing is sent for a response that cannot be.
            response.to_set().map_err(OperationError::Command)?;
        }
        self.send_refusals().await?;
        let mut data = data;
        let data = data
            .as_mut()
            .map(|data| data as &mut (dyn AsyncRead + Send + Unpin));
        match self
            .channel
            .send_command(self.context.id, response, data)
            .await
        {
            Ok(()) => {}
            // Found before anything was sent.
            Err(AssociationError::Command(error)) => return Err(OperationError::Command(error)),
            Err(error) => return Err(error.into()),
        }
        if !pending {
            self.finished = true;
        }
        Ok(())
    }

    /// Invokes a sub-operation on the same association: sends `request`, with its data set from
    /// `data`, on the presentation context `context_id`, and returns the peer's response. The
    /// C-STOREs of a C-GET go this way (PS3.4 §C.4.3).
    ///
    /// `request` needs a Message ID of its own: [`next_message_id`](Self::next_message_id)
    /// gives one. The data set of the response, if it has one, is skipped. A C-CANCEL for the
    /// operation that comes while it waits is noted: [`is_cancelled`](Self::is_cancelled) says
    /// so, and [`cancelled`](Self::cancelled) returns at once. It waits as long as the
    /// association's [idle timeout](crate::net::association::AssociationOptions::idle_timeout)
    /// allows.
    ///
    /// # Errors
    ///
    /// [`OperationError::Finished`] once the operation has had its final response: it is no
    /// longer outstanding, and has no sub-operations. [`OperationError::NotARequest`],
    /// [`OperationError::NotScu`] and [`OperationError::Command`] before anything is sent;
    /// [`OperationError::Association`], [`OperationError::Released`] or
    /// [`OperationError::Aborted`] if the association fails or ends, and
    /// [`OperationError::Association`] with [`AssociationError::Ended`], before anything else,
    /// once the operation has [aborted](Self::abort) the association;
    /// [`OperationError::Malformed`] for a faulty response.
    ///
    /// # Cancel safety
    ///
    /// Cancelled while the request is being sent, it leaves the association broken. Cancelled
    /// while it waits for the response, the response is dropped when it comes.
    pub async fn request(
        &mut self,
        context_id: u8,
        request: &Command,
        data: Option<impl AsyncRead + Unpin + Send>,
    ) -> Result<Command, OperationError> {
        if self.aborted {
            return Err(AssociationError::Ended.into());
        }
        if self.finished {
            return Err(OperationError::Finished);
        }
        let field = request.command_field();
        if field.is_response() || field == CommandField::C_CANCEL_RQ {
            return Err(OperationError::NotARequest { command: field });
        }
        let set = request.to_set().map_err(OperationError::Command)?;
        let message_id = set
            .message_id()
            .ok_or(OperationError::NotARequest { command: field })?;
        let requestor = self.channel.is_requestor();
        if !self
            .channel
            .contexts()
            .iter()
            .any(|context| context.id == context_id && can_invoke(context, requestor))
        {
            return Err(OperationError::NotScu { context_id });
        }
        self.send_refusals().await?;
        let mut data = data;
        let data = data
            .as_mut()
            .map(|data| data as &mut (dyn AsyncRead + Send + Unpin));
        self.channel.send(context_id, &set, data).await?;
        loop {
            self.data = false;
            let (context_id, received, command) = match self.channel.receive().await {
                Ok(Inbound::Message {
                    context_id,
                    set,
                    command,
                }) => (context_id, set, command),
                Ok(Inbound::Released) => {
                    self.ended = true;
                    return Err(OperationError::Released);
                }
                Ok(Inbound::Aborted(abort)) => {
                    self.ended = true;
                    return Err(OperationError::Aborted(abort));
                }
                Err(error) => {
                    self.ended = true;
                    return Err(OperationError::Association(error));
                }
            };
            if received.command_field() == response_field(field)
                && received.message_id_being_responded_to() == Some(message_id)
            {
                return command.map_err(OperationError::Malformed);
            }
            self.note(context_id, &received);
            // Sent at once: this call is no place to wait in `select!`.
            self.send_refusals().await?;
        }
    }

    /// Waits until a C-CANCEL for this operation comes (PS3.7 §7.5.3.3), or the association
    /// ends: in `tokio::select!` beside the work, which stops then, and answers with Cancel,
    /// FE00H (PS3.7 §C.3.1).
    ///
    /// It returns at once if one has come already. While it waits, it receives from the
    /// association, which skips what is left of the request's data set: read that first.
    /// Requests that come meanwhile are refused once the operation sends its next message; after
    /// 16 of them, beyond the window of one operation, no more is read until they are out.
    ///
    /// Its wait does not count as idle: the peer has nothing to answer while the operation runs,
    /// so a sub-operation or a handler that takes longer than the association's
    /// [idle timeout](crate::net::association::AssociationOptions::idle_timeout) does not abort
    /// it ([`Association::receive_while_busy`]). The idle timeout still bounds the operation's
    /// own waits for the peer: the responses it sends, and [`request`](Self::request).
    ///
    /// Once the final response has gone out, it waits for ever, and receives nothing: the
    /// operation is no longer outstanding, and what the peer sends next is a request of its own,
    /// for the [`Scp`](super::Scp) to take once the operation has ended. In `select!` it stays
    /// harmless then. Once the operation has [aborted](Self::abort) the association, it returns
    /// at once.
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use dcmkit::net::dimse::{CFindRsp, Command, Status};
    /// use dcmkit::services::scp::Operation;
    ///
    /// /// A C-FIND that takes a second to find nothing, unless it is cancelled before.
    /// async fn find(operation: &mut Operation<'_>) {
    ///     let Command::CFindRq(request) = operation.command().clone() else { return };
    ///     let status = tokio::select! {
    ///         () = operation.cancelled() => Status::CANCEL,
    ///         () = tokio::time::sleep(Duration::from_secs(1)) => Status::SUCCESS,
    ///     };
    ///     let response = CFindRsp::answering(&request, status);
    ///     let _ = operation.respond(&response.into(), None::<&[u8]>).await;
    /// }
    /// ```
    ///
    /// # Cancel safety
    ///
    /// It is cancel-safe: cancelled, it loses nothing.
    pub async fn cancelled(&mut self) {
        if self.aborted {
            return;
        }
        if self.finished && !self.cancelled {
            return std::future::pending().await;
        }
        while !self.cancelled && !self.ended {
            if self.refusals.len() >= MAX_HELD_REFUSALS {
                // The peer floods the association with requests: no more is read until the
                // refusals are out.
                std::future::pending::<()>().await;
            }
            self.data = false;
            match self.channel.receive_while_busy().await {
                Ok(Inbound::Message {
                    context_id, set, ..
                }) => self.note(context_id, &set),
                Ok(Inbound::Released | Inbound::Aborted(_)) | Err(_) => self.ended = true,
            }
        }
    }

    /// Aborts the association, as the service-user (PS3.8 §7.3): for a service that must not go
    /// on with it, such as one whose peer breaks the rules of the service.
    ///
    /// It sends an A-ABORT PDU with the source DICOM UL service-user, and no reason (AA-1 of
    /// PS3.8 Table 9-9), at once, and waits for the peer to close the connection, as
    /// [`Association::abort_in_place`] does. The refusals of requests the peer sent while the
    /// operation ran, which are held until the operation's next message, are dropped unsent, and
    /// an operation without its final response gets none: the peer learns of the end of all of
    /// them from the A-ABORT. It aborts whether or not the final response has been sent.
    ///
    /// The operation has ended then: [`respond`](Self::respond) and [`request`](Self::request)
    /// return [`OperationError::Association`] with [`AssociationError::Ended`], and send nothing;
    /// [`cancelled`](Self::cancelled) returns at once; [`data`](Self::data) gives `None`. The
    /// [`Scp`](super::Scp) serves the association no longer once the service has returned, and
    /// the [`Server`](crate::net::server::Server) makes no release, and tells
    /// [`EndReason::Aborted`](crate::net::server::EndReason::Aborted).
    ///
    /// It returns nothing: the one error of [`Association::abort_in_place`],
    /// [`AssociationError::Broken`] for an association a cancelled call had broken, leaves the
    /// association aborted all the same (the server tells
    /// [`EndReason::Failed`](crate::net::server::EndReason::Failed) then). Calling it again does
    /// nothing; on an association that has ended already, it sends nothing.
    ///
    /// ```
    /// use dcmkit::net::dimse::Command;
    /// use dcmkit::services::scp::Operation;
    ///
    /// /// Aborts the association on a C-FIND that comes without an Identifier.
    /// async fn find(operation: &mut Operation<'_>) {
    ///     let Command::CFindRq(_) = operation.command() else { return };
    ///     if operation.data().is_none() {
    ///         operation.abort().await;
    ///     }
    /// }
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Cancelled, the association is aborted all the same, and the operation ended, but the
    /// A-ABORT PDU may not have gone out yet: the server gives it a tenth of a second to go out
    /// once the [`Scp`](super::Scp) returns.
    pub async fn abort(&mut self) {
        if self.aborted {
            return;
        }
        // Noted before the wait, so that a cancelled call leaves the operation ended.
        self.aborted = true;
        self.ended = true;
        self.data = false;
        self.refusals.clear();
        self.channel.abort().await;
    }

    /// Takes note of a message received while the operation runs, other than the response it
    /// waits for: a C-CANCEL for it, or a request to refuse. Other responses are dropped.
    fn note(&mut self, context_id: u8, set: &CommandSet) {
        if set.command_field() == CommandField::C_CANCEL_RQ {
            if set.message_id_being_responded_to() == Some(self.message_id()) {
                self.cancelled = true;
            }
            return;
        }
        // Beyond the window of one outstanding operation: there is no status for it, and
        // Processing failure says least that is wrong (PS3.7 §C.5.21).
        if let Some(refusal) = set.refusal(Status::PROCESSING_FAILURE) {
            self.refusals.push_back((context_id, refusal));
        }
    }

    /// Sends the refusals held.
    async fn send_refusals(&mut self) -> Result<(), AssociationError> {
        while let Some((context_id, refusal)) = self.refusals.pop_front() {
            self.channel.send(context_id, &refusal, None).await?;
        }
        Ok(())
    }

    /// Ends the operation once the service has returned: sends the refusals held, and
    /// Processing failure, 0110H (PS3.7 §C.5.21), if the service has sent no final response.
    /// Whether the association goes on: not once it has ended, or the service has aborted it.
    pub(super) async fn finish(mut self) -> bool {
        if self.ended || self.send_refusals().await.is_err() {
            return false;
        }
        if !self.finished
            && let Some(refusal) = self.set.refusal(Status::PROCESSING_FAILURE)
        {
            return self
                .channel
                .send(self.context.id, &refusal, None)
                .await
                .is_ok();
        }
        true
    }
}

/// The data set of the request of an [`Operation`], read as it arrives: what
/// [`Operation::data`] gives.
///
/// It ends where the data set does. If the association ends before, reading fails with an error
/// of kind [`io::ErrorKind::ConnectionAborted`].
pub struct RequestData<'a> {
    channel: &'a mut dyn Channel,
}

impl<'a> RequestData<'a> {
    /// The data set of the message `channel` received last, from where reading it stopped: for
    /// a C-STORE request the SCU of a C-GET receives, outside an [`Operation`].
    pub(in crate::services) fn new(channel: &'a mut dyn Channel) -> Self {
        Self { channel }
    }
}

impl fmt::Debug for RequestData<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestData").finish_non_exhaustive()
    }
}

impl AsyncRead for RequestData<'_> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.get_mut().channel.poll_data(cx, buf)
    }
}

/// The Command Field of the response to `request`.
const fn response_field(request: CommandField) -> CommandField {
    CommandField::from_code(request.code() | 0x8000)
}

/// The Message ID Being Responded To of `response`, and whether its status is Pending, as its
/// command set has them, without encoding one: `None` for a request, or a command this does not
/// know.
fn response_fields(response: &Command) -> Option<(Option<u16>, bool)> {
    let (responds_to, status) = match response {
        Command::CEchoRsp(rsp) => (rsp.message_id_being_responded_to, rsp.status),
        Command::CStoreRsp(rsp) => (rsp.message_id_being_responded_to, rsp.status),
        Command::CFindRsp(rsp) => (rsp.message_id_being_responded_to, rsp.status),
        Command::CGetRsp(rsp) => (rsp.message_id_being_responded_to, rsp.status),
        Command::CMoveRsp(rsp) => (rsp.message_id_being_responded_to, rsp.status),
        Command::Other(set) => return Some((set.message_id_being_responded_to(), is_pending(set))),
        _ => return None,
    };
    Some((Some(responds_to), status.class() == StatusClass::Pending))
}

/// Whether the response `set` has the status Pending: more responses follow (PS3.7 Annex C).
fn is_pending(set: &CommandSet) -> bool {
    set.get(tags::STATUS)
        .and_then(|value| <[u8; 2]>::try_from(value).ok())
        .is_some_and(|code| {
            Status::from_code(u16::from_le_bytes(code)).class() == StatusClass::Pending
        })
}

/// Whether this side, the requestor or not, can invoke operations on `context`: be the SCU of
/// its SOP Class. The acceptor is SCU where the requestor is SCP (PS3.7 Annex D.3.3.4).
pub(in crate::services) const fn can_invoke(context: &AgreedContext, requestor: bool) -> bool {
    if requestor {
        context.requestor_roles.scu
    } else {
        context.requestor_roles.scp
    }
}
