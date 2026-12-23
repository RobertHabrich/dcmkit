//! Associations over tokio, as requestor and acceptor: the protocol of this crate driven over a
//! connection (PS3.8 §7, PS3.8 §9.2).
//!
//! Needs the feature `tokio`, which is on by default in `dcmkit-net`, and off by default in the
//! `dcmkit` facade.
//!
//! An [`Association`] is one association over any connection `S` that tokio can read and write:
//! a [`TcpStream`](tokio::net::TcpStream), a TLS stream, or an in-memory one for tests. The
//! requestor opens it with [`Association::request`] or [`Association::connect`]. The acceptor
//! takes a connection with [`Incoming::receive`] and answers the request, or does both with
//! [`Association::accept`]. Then messages go both ways with [`send`](Association::send) and
//! [`receive`](Association::receive), until [`release`](Association::release) or
//! [`abort`](Association::abort) ends the association, or the peer does.
//!
//! Every step goes through the [state machine](crate::net::state) of PS3.8 Table 9-10. The PDUs, the
//! negotiation, the command sets and the fragments are those of the other modules of this
//! crate.
//!
//! ```
//! use dcmkit::core::Uid;
//! use dcmkit::dictionary::uids;
//! use dcmkit::net::association::{Association, AssociationOptions, Message, Received};
//! use dcmkit::net::dimse::{CEchoRq, CEchoRsp, Command, Status};
//! use dcmkit::net::negotiation::{Acceptor, AssociationRequest, ProposedContext};
//! use dcmkit::parser::Implementation;
//!
//! # tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
//! let verification = Uid::new(uids::VERIFICATION)?;
//! let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//! let options = AssociationOptions::new();
//! // Two ends of a connection in memory, in place of TCP.
//! let (scu_end, scp_end) = tokio::io::duplex(64 * 1024);
//!
//! // The acceptor answers one C-ECHO, and the release.
//! let acceptor = Acceptor::new(identity).with_abstract_syntax(verification, [implicit]);
//! let scp = tokio::spawn(async move {
//!     let mut association = Association::accept(scp_end, &acceptor, &options).await?;
//!     loop {
//!         // Taken apart in a `let`: the rest no longer borrows the association.
//!         let Received::Message(Message { context_id, command, .. }) =
//!             association.receive().await?
//!         else {
//!             break; // released, or aborted
//!         };
//!         let Ok(Command::CEchoRq(echo)) = command else { continue };
//!         let response = CEchoRsp::answering(&echo, Status::SUCCESS);
//!         association.send(context_id, &response.into(), None::<&[u8]>).await?;
//!     }
//!     Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
//! });
//!
//! // The requestor.
//! let contexts = ProposedContext::numbered([(verification, [implicit])])?;
//! let request = AssociationRequest::new("ECHO_SCP".parse()?, "ACME".parse()?, identity, contexts);
//! let mut association = Association::request(scu_end, request, &options).await?;
//! let context_id = association.contexts()[0].id;
//! let echo = CEchoRq::new(association.next_message_id(), verification);
//! association.send(context_id, &echo.into(), None::<&[u8]>).await?;
//! let Received::Message(message) = association.receive().await? else {
//!     panic!("the response");
//! };
//! assert!(matches!(message.command, Ok(Command::CEchoRsp(_))));
//! association.release().await?;
//! # scp.await??;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! # })?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! ```
//!
//! # Data sets
//!
//! A data set is never held whole. What is sent is read from an [`AsyncRead`] one PDU at a time,
//! no faster than the peer takes it. What is received is read from the [`DataReader`] of the
//! message, which hands on the fragments as they arrive. An association holds one received PDU,
//! one command set and one PDU to send, whatever the size of the data set: see
//! [`AssociationOptions`].
//!
//! # Timers
//!
//! [`AssociationOptions`] bound how long the peer can make the association wait: the ARTIM timer
//! of PS3.8 §9.1.5, the requestor's waits for an answer, and an idle timeout once the association
//! is established. When one runs out, the association is aborted. They need a tokio runtime with
//! its time driver enabled, as `#[tokio::main]` has it; without one, tokio panics.
//!
//! The idle timeout bounds a wait for the peer to answer. A side that performs a long operation,
//! and only listens meanwhile for what the peer may send, as an SCP for a C-CANCEL, does not wait
//! for an answer: [`receive_while_busy`](Association::receive_while_busy) receives without the
//! idle timeout, except while what it has to send is not taken by the peer.
//!
//! # Cancellation
//!
//! [`receive`](Association::receive) can be cancelled, in `tokio::select!` for example, without
//! losing anything: the next call takes up where it stopped. So a requestor can send a C-CANCEL
//! while it waits for responses.
//!
//! [`send`](Association::send) is different. A message that has begun to go out can neither be
//! finished nor taken back, and nothing else may be sent until it is finished (PS3.8 Annex E.1).
//! If a call is cancelled in the middle of a message, the association is broken: the next call
//! aborts it and returns [`AssociationError::Broken`], and nothing else is ever sent on it. A
//! call cancelled before a byte of its message went out leaves the association as it was.
//!
//! Dropping an `Association` closes the connection without an A-ABORT PDU, which the peer takes
//! for a provider abort: an `async` drop is not possible. [`abort`](Association::abort) says it
//! properly.
//!
//! # What is not here
//!
//! An association sends and receives one message at a time, as DIMSE-C does without an
//! Asynchronous Operations Window. Matching responses to requests is for the services. Serving
//! many associations at once is the [server](crate::net::server)'s.

mod error;
mod establish;
mod link;
mod options;

use std::future::poll_fn;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub use error::{AssociateError, AssociationError, ProtocolError};
pub use establish::Incoming;
pub use options::{AssociationOptions, Timer};

use link::{Item, Link, Next, Outcome};

use crate::net::dimse::{self, Command, CommandSet, FieldError};
use crate::net::negotiation::{AgreedContext, AssociationAccept, AssociationRequest};
use crate::net::pdu::Abort;
use crate::net::pdv::Fragmenter;
use crate::net::state::{Event, State};

/// The longest command set whose buffer [`Association::send`] keeps for the next one, in bytes:
/// any of DIMSE-C but those with long lists of Offending Elements.
const MAX_KEPT_COMMAND_LEN: usize = 4 * 1024;

/// An established association, on either side of it.
///
/// See the [module documentation](self).
#[derive(Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "four facts of an association, each on its own, not the states of one machine"
)]
pub struct Association<S> {
    link: Link<S>,
    requestor: bool,
    request: AssociationRequest,
    accept: AssociationAccept,
    contexts: Vec<AgreedContext>,
    fragmenter: Fragmenter,
    /// The bytes of a data set read from its source, at most a fragment of them.
    chunk: Vec<u8>,
    /// The command set [`send`](Self::send) encodes, kept for the next one: a message allocates
    /// no command set of its own.
    command: Vec<u8>,
    message_id: u16,
    /// Whether the last call to [`receive`](Self::receive) gave a message with a data set: what
    /// [`data`](Self::data) may take up. Cleared when the next call begins, so that one cancelled
    /// while it skips that data set leaves nothing to take up.
    data_set: bool,
    /// Whether a message is being sent: set until it is out, so that a cancelled call shows.
    sending: bool,
    /// [`Link::written`] when the message began.
    message_start: u64,
    /// Whether a call has reported the end of the association.
    ended: bool,
    /// How the association ended, as the first call to find it out saw it: for the
    /// [server](crate::net::server), which owns the association while a handler serves it.
    ending: Option<Ending>,
}

/// How an association ended: its outcome, as an [`Association`] keeps it.
#[derive(Debug)]
pub(in crate::net) enum Ending {
    /// We have released it, and the peer has answered.
    ReleaseConfirmed,
    /// The peer has released it, and we have answered.
    Released,
    /// The peer has aborted it.
    Aborted(Abort),
    /// We have aborted it.
    Abandoned,
    /// It failed: a copy of the error the call returned.
    Failed(AssociationError),
}

/// What the peer has sent: the result of [`Association::receive`].
#[derive(Debug)]
#[non_exhaustive]
#[allow(
    clippy::large_enum_variant,
    reason = "there is one per call, and it is soon taken apart"
)]
pub enum Received<'a, S> {
    /// A message.
    Message(Message<'a, S>),
    /// The peer has released the association. It has been answered: DICOM's release is always
    /// affirmative (PS3.8 §7.2). The association is over.
    Released,
    /// The peer has aborted the association, with this A-ABORT PDU: as the service-user, or as
    /// the service-provider with a reason. The association is over.
    Aborted(Abort),
}

/// A message received: its command, and its data set if one follows.
///
/// The data set borrows the association: read it, or drop it, before the next call. What is
/// left of it is skipped then. Taken apart in a `let`, the other fields do not keep the
/// association borrowed, and an answer can be sent while they are at hand:
///
/// ```
/// # use dcmkit::net::association::{Association, AssociationError, Message, Received};
/// # use dcmkit::net::dimse::{CEchoRsp, Command, Status};
/// # async fn serve(mut association: Association<tokio::io::DuplexStream>)
/// # -> Result<(), AssociationError> {
/// let Received::Message(Message { context_id, command, data, .. }) =
///     association.receive().await?
/// else {
///     return Ok(());
/// };
/// drop(data); // …or read it first
/// if let Ok(Command::CEchoRq(echo)) = command {
///     let response = CEchoRsp::answering(&echo, Status::SUCCESS);
///     association.send(context_id, &response.into(), None::<&[u8]>).await?;
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Message<'a, S> {
    /// The presentation context of the message, one of the [accepted](Association::contexts)
    /// ones.
    pub context_id: u8,
    /// The command set as received.
    pub set: CommandSet,
    /// The command, or what is wrong with its fields. A faulty request can be refused with
    /// [`CommandSet::refusal`], sent with [`Association::send_command_set`], and the association
    /// goes on.
    pub command: Result<Command, FieldError>,
    /// The data set, if the command set says that one follows.
    pub data: Option<DataReader<'a, S>>,
}

/// The data set of a received [`Message`], read as it arrives.
///
/// It hands on the fragments in the association's receive buffer, without copying them into a
/// data set, and reads the next PDU when they are used up. Its end is the end of the data set.
///
/// If the association ends before the data set does, reading fails with an error of kind
/// [`io::ErrorKind::ConnectionAborted`], and the next call on the association says why: an
/// abort, an error, or a release in the middle of the message.
#[derive(Debug)]
pub struct DataReader<'a, S> {
    link: &'a mut Link<S>,
    done: bool,
}

impl<S> Association<S> {
    fn new(
        link: Link<S>,
        requestor: bool,
        request: AssociationRequest,
        accept: AssociationAccept,
        contexts: Vec<AgreedContext>,
        fragmenter: Fragmenter,
    ) -> Self {
        Self {
            link,
            requestor,
            request,
            accept,
            contexts,
            fragmenter,
            chunk: Vec::new(),
            command: Vec::new(),
            message_id: 1,
            data_set: false,
            sending: false,
            message_start: 0,
            ended: false,
            ending: None,
        }
    }

    /// The presentation contexts both sides can use, in the order of the request. There may be
    /// none.
    #[must_use]
    pub fn contexts(&self) -> &[AgreedContext] {
        &self.contexts
    }

    /// The request, as it was sent or received.
    #[must_use]
    pub const fn proposal(&self) -> &AssociationRequest {
        &self.request
    }

    /// The acceptance, as it was sent or received.
    #[must_use]
    pub const fn acceptance(&self) -> &AssociationAccept {
        &self.accept
    }

    /// Whether this side requested the association.
    #[must_use]
    pub const fn is_requestor(&self) -> bool {
        self.requestor
    }

    /// The data set of the message [`receive`](Self::receive) gave last, from where reading it
    /// stopped: the same data set as the [`DataReader`] of its [`Message`], taken up again.
    ///
    /// The reader of a message borrows the association, so that nothing can be sent while it
    /// is at hand. With this, a caller can drop it, send, and read on: a service that sends a
    /// response before it has read the whole data set of the request, for example, or that reads
    /// it a part at a time between other calls.
    ///
    /// `None` if that message has no data set, or it has been read to its end, or another call
    /// to `receive` has begun since, which skips what was left of it, even if it was cancelled.
    pub const fn data(&mut self) -> Option<DataReader<'_, S>> {
        // Once the data set is read to its end, the link is out of the message.
        if self.data_set && self.link.in_message && !self.ended {
            Some(DataReader {
                link: &mut self.link,
                done: false,
            })
        } else {
            None
        }
    }

    /// A Message ID for a request: 1, 2, 3 and so on, after 65535 again from 1. No two of the
    /// last 65535 are equal.
    pub const fn next_message_id(&mut self) -> u16 {
        let id = self.message_id;
        self.message_id = match id.checked_add(1) {
            Some(next) => next,
            None => 1,
        };
        id
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Association<S> {
    /// Sends a message: `command`, and its data set read from `data`.
    ///
    /// The data set is sent one PDU at a time, each as soon as the peer has taken the one before:
    /// nothing is read from `data` ahead of the connection. It is sent as read: it must be in the
    /// transfer syntax of the presentation context, and of even length. Without a data set, `data`
    /// is `None::<&[u8]>`.
    ///
    /// # Errors
    ///
    /// [`AssociationError::Command`], [`AssociationError::ContextNotAccepted`] and
    /// [`AssociationError::DataSetMismatch`] before anything is sent; the association goes on
    /// then. [`AssociationError::Source`] or [`AssociationError::Fragment`] if `data` fails or is
    /// no data set that can be sent, and the other variants if the association fails: it is over
    /// then.
    ///
    /// Nothing is read from the peer while a message is sent. If the peer aborts during a long
    /// data set, that shows as a failed write ([`AssociationError::Io`] or
    /// [`AssociationError::Closed`]), not as its A-ABORT PDU.
    ///
    /// # Cancel safety
    ///
    /// Cancelled in the middle of a message, it leaves the association broken: see the [module
    /// documentation](self#cancellation).
    pub async fn send(
        &mut self,
        context_id: u8,
        command: &Command,
        data: Option<impl AsyncRead + Unpin>,
    ) -> Result<(), AssociationError> {
        // Taken out while the message is sent, which borrows the association. A call cancelled
        // meanwhile leaves an empty buffer behind, which the next one grows again.
        let mut encoded = std::mem::take(&mut self.command);
        encoded.clear();
        let sent = match dimse::encode_into(command, &mut encoded) {
            Ok(head) => self.send_encoded(context_id, &encoded, head, data).await,
            Err(error) => Err(AssociationError::Command(error)),
        };
        // Not kept once it has grown beyond what a command set usually needs, as for a long
        // list of Offending Elements.
        if encoded.capacity() <= MAX_KEPT_COMMAND_LEN {
            self.command = encoded;
        }
        sent
    }

    /// [`send`](Self::send) with a command set as it is, such as the refusal of a faulty request
    /// that [`CommandSet::refusal`] makes.
    ///
    /// # Errors
    ///
    /// As [`send`](Self::send).
    pub async fn send_command_set(
        &mut self,
        context_id: u8,
        set: &CommandSet,
        data: Option<impl AsyncRead + Unpin>,
    ) -> Result<(), AssociationError> {
        let head = dimse::Head {
            command_field: set.command_field(),
            has_data_set: set.has_data_set(),
        };
        self.send_encoded(context_id, set.as_bytes(), head, data)
            .await
    }

    /// Sends a message: the command set `encoded`, of which `head` tells, and its data set.
    async fn send_encoded(
        &mut self,
        context_id: u8,
        encoded: &[u8],
        head: dimse::Head,
        data: Option<impl AsyncRead + Unpin>,
    ) -> Result<(), AssociationError> {
        self.prepare()?;
        if self.link.outcome.is_some() || self.link.state() != State::Sta6 {
            return Err(self
                .conclude()
                .await
                .map_or(AssociationError::Ended, Outcome::into_error));
        }
        if !self.contexts.iter().any(|context| context.id == context_id) {
            return Err(AssociationError::ContextNotAccepted { context_id });
        }
        if head.has_data_set != data.is_some() {
            return Err(AssociationError::DataSetMismatch {
                follows: head.has_data_set,
            });
        }
        self.link.handle(Event::DataRequest, &[])?;
        self.sending = true;
        self.message_start = self.link.written();
        let started =
            self.fragmenter
                .start_encoded(context_id, encoded, head.has_data_set, self.link.tx());
        if let Err(error) = started {
            // Not possible: a message is started only when the one before is finished.
            return Err(self.give_up(AssociationError::Fragment(error)).await);
        }
        self.flush().await?;
        if let Some(mut data) = data {
            self.send_data_set(&mut data).await?;
        }
        self.sending = false;
        Ok(())
    }

    /// Sends the data set from `data`, after its command set.
    async fn send_data_set(
        &mut self,
        data: &mut (impl AsyncRead + Unpin),
    ) -> Result<(), AssociationError> {
        let chunk_len = (self.link.options().max_pdu_len as usize).clamp(8, 64 * 1024);
        self.chunk.resize(chunk_len, 0);
        loop {
            let mut buf = ReadBuf::new(&mut self.chunk);
            let read = poll_fn(|cx| Pin::new(&mut *data).poll_read(cx, &mut buf)).await;
            if let Err(error) = read {
                return Err(self.give_up(AssociationError::Source(error)).await);
            }
            let read = buf.filled().len();
            if read == 0 {
                break;
            }
            // Reading the source is no wait for the peer.
            self.link.progress();
            let mut piece = self.chunk.get(..read).unwrap_or_default();
            loop {
                match self.fragmenter.data(&mut piece, self.link.tx()) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => {
                        return Err(self.give_up(AssociationError::Fragment(error)).await);
                    }
                }
                // `piece` borrows `chunk`, which flushing does not touch.
                if let Err(failure) = poll_fn(|cx| self.link.poll_flush_tx(cx)).await {
                    self.link.on_failure(failure);
                    self.sending = false;
                    return Err(self.end_error().await);
                }
            }
        }
        if let Err(error) = self.fragmenter.finish(self.link.tx()) {
            // The command set is out: the message can only be cut off.
            return Err(self.give_up(AssociationError::Fragment(error)).await);
        }
        self.flush().await
    }

    /// Writes what is due, and ends the association if that fails.
    async fn flush(&mut self) -> Result<(), AssociationError> {
        match poll_fn(|cx| self.link.poll_flush_tx(cx)).await {
            Ok(()) => Ok(()),
            Err(failure) => {
                self.link.on_failure(failure);
                self.sending = false;
                Err(self.end_error().await)
            }
        }
    }

    /// Aborts the association because of `error`, in the middle of a message, and returns it.
    async fn give_up(&mut self, error: AssociationError) -> AssociationError {
        self.sending = false;
        self.link.set_outcome(Outcome::Failed(error));
        self.link.abort();
        self.end_error().await
    }

    /// Drives the association to its end, and gives the error that says why it ended.
    async fn end_error(&mut self) -> AssociationError {
        self.conclude()
            .await
            .map_or(AssociationError::Ended, Outcome::into_error)
    }

    /// Receives the next message, or the end of the association.
    ///
    /// What is left of the data set of the message before is skipped first. Replies the protocol
    /// calls for are sent on the way: the answer to a release, or an abort if the peer breaks the
    /// protocol.
    ///
    /// A release may come in the middle of a message, as PS3.8 Table 9-10 has it (AR-2). The
    /// message is cut off then, as the requestor of the release sends nothing more but an abort
    /// (PS3.8 §7.2): a half-received command set is dropped, the [`DataReader`] of a data set
    /// fails, and this gives [`Received::Released`].
    ///
    /// # Errors
    ///
    /// [`AssociationError`] if the association fails: it is over then.
    ///
    /// # Cancel safety
    ///
    /// It is cancel-safe: if it is cancelled, nothing is lost, and the next call goes on where it
    /// stopped.
    pub async fn receive(&mut self) -> Result<Received<'_, S>, AssociationError> {
        self.receive_as(false).await
    }

    /// [`receive`](Self::receive) for a side that is busy with an operation and only listens
    /// for what the peer may send meanwhile, as an SCP listens for a C-CANCEL (PS3.7 §7.5.3.3)
    /// while it performs a C-FIND, a C-GET or a C-MOVE: the wait for the peer to send does not
    /// count against the [idle timeout](AssociationOptions::idle_timeout).
    ///
    /// Everything else is as with `receive`: the results, the rest of the data set before that is
    /// skipped, the replies the protocol calls for, and the cancel safety. What the call has to
    /// write is still bounded by the idle timeout, if the peer does not take it, and a release by
    /// the peer is answered and timed as ever: the ARTIM timer (PS3.8 §9.1.5) and the waits of
    /// [`release`](Self::release) are not touched.
    ///
    /// The exemption lasts for this call only. The next call, `receive` or any other, waits under
    /// the idle timeout again, also after this one was cancelled, and so does reading the
    /// [`DataReader`] of the message it gives. A peer that is gone without closing the connection
    /// is not noticed while this call waits, as nothing is sent: only once what this side sends
    /// is no longer taken, or the connection fails.
    ///
    /// # Errors
    ///
    /// As [`receive`](Self::receive).
    ///
    /// # Cancel safety
    ///
    /// As [`receive`](Self::receive): it is cancel-safe.
    pub async fn receive_while_busy(&mut self) -> Result<Received<'_, S>, AssociationError> {
        self.receive_as(true).await
    }

    /// [`receive`](Self::receive), or [`receive_while_busy`](Self::receive_while_busy) if
    /// `busy`.
    async fn receive_as(&mut self, busy: bool) -> Result<Received<'_, S>, AssociationError> {
        self.prepare()?;
        self.data_set = false;
        self.link.set_busy(busy);
        let message = poll_fn(|cx| poll_message(&mut self.link, cx)).await;
        self.link.set_busy(false);
        if let Some((context_id, set)) = message {
            self.data_set = set.has_data_set();
            let command = Command::from_set(&set);
            let data = set.has_data_set().then_some(DataReader {
                link: &mut self.link,
                done: false,
            });
            return Ok(Received::Message(Message {
                context_id,
                set,
                command,
                data,
            }));
        }
        self.ended = true;
        let outcome = self.link.outcome.take();
        self.note(outcome.as_ref());
        match outcome {
            Some(Outcome::Released) => Ok(Received::Released),
            Some(Outcome::Aborted(abort)) => Ok(Received::Aborted(abort)),
            Some(outcome) => Err(outcome.into_error()),
            None => Err(AssociationError::Ended),
        }
    }

    /// Releases the association (PS3.8 §7.2), and waits for the peer's answer, at most for
    /// [`artim_timeout`](AssociationOptions::artim_timeout).
    ///
    /// Messages that arrive in the meantime are dropped. If the peer requests a release at the
    /// same time, the collision is resolved as PS3.8 §7.2 says.
    ///
    /// # Errors
    ///
    /// [`AssociationError::Aborted`] if the peer aborts instead,
    /// [`AssociationError::Timeout`] if it does not answer in time, and the other variants if the
    /// association fails.
    pub async fn release(mut self) -> Result<(), AssociationError> {
        self.release_in_place().await
    }

    /// [`release`](Self::release), leaving the association in place: for the
    /// [server](crate::net::server), which owns it.
    pub(in crate::net) async fn release_in_place(&mut self) -> Result<(), AssociationError> {
        self.prepare()?;
        if self.link.outcome.is_none() && self.link.state() == State::Sta6 {
            self.link.handle(Event::ReleaseRequest, &[])?;
            self.link.start_reply_timer();
        }
        match self.conclude().await {
            Some(Outcome::ReleaseConfirmed | Outcome::Released) => Ok(()),
            Some(outcome) => Err(outcome.into_error()),
            None => Err(AssociationError::Ended),
        }
    }

    /// Aborts the association, as the service-user (PS3.8 §7.3), and waits for the peer to
    /// close the connection, at most for [`artim_timeout`](AssociationOptions::artim_timeout).
    ///
    /// It is [`abort_in_place`](Self::abort_in_place), which says more, on an association that
    /// is given up.
    ///
    /// # Errors
    ///
    /// [`AssociationError::Broken`] if a cancelled call had broken the association, which was
    /// aborted for that.
    pub async fn abort(mut self) -> Result<(), AssociationError> {
        self.abort_in_place().await
    }

    /// Aborts the association, as the service-user (PS3.8 §7.3), leaving the `Association` in
    /// place: for a [server](crate::net::server)'s [`Handler::serve`](crate::net::server::Handler::serve),
    /// which is given `&mut Association<S>` and cannot call [`abort`](Self::abort), and must
    /// abort when the peer breaks the rules of a service, for example.
    ///
    /// It sends an A-ABORT PDU with the source DICOM UL service-user, and no reason (AA-1 of
    /// PS3.8 Table 9-9), unless the association is aborted or closed already. Then it waits for
    /// the peer to close the connection, dropping whatever arrives, at most for
    /// [`artim_timeout`](AssociationOptions::artim_timeout), and closes it itself if the peer
    /// has not by then (AA-2). A peer that closes first, or whose connection fails meanwhile,
    /// changes nothing: the association is aborted all the same.
    ///
    /// The association is over afterwards: every later call ([`send`](Self::send),
    /// [`receive`](Self::receive), [`release`](Self::release) and the others) returns
    /// [`AssociationError::Ended`], and [`data`](Self::data) gives `None`. Calling this again, or
    /// on an association that a call has already found ended, does nothing, and returns `Ok`.
    ///
    /// Served by a [`Server`](crate::net::server::Server), the association is not released when the
    /// handler returns, and the server tells
    /// [`EndReason::Aborted`](crate::net::server::EndReason::Aborted).
    ///
    /// ```
    /// # use dcmkit::net::association::{Association, AssociationError};
    /// # async fn serve(association: &mut Association<tokio::io::DuplexStream>)
    /// # -> Result<(), AssociationError> {
    /// association.abort_in_place().await?;
    /// assert!(matches!(association.receive().await, Err(AssociationError::Ended)));
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`AssociationError::Broken`] if a cancelled call had broken the association, which was
    /// aborted for that.
    ///
    /// # Cancel safety
    ///
    /// Cancelled, the association is over all the same, but the A-ABORT PDU may not have gone
    /// out yet. A [server](crate::net::server) gives it a tenth of a second to go out once the handler
    /// returns, and then closes the connection, without waiting for the peer. Anywhere else,
    /// dropping the association closes the connection, without the A-ABORT PDU if it was not
    /// out, which the peer takes for a provider abort.
    pub async fn abort_in_place(&mut self) -> Result<(), AssociationError> {
        if self.ended {
            return Ok(());
        }
        // An error is no matter here (the association has ended): the abort must go out all the
        // same.
        let _ = self.prepare();
        if self.link.outcome.is_none() {
            // Noted at once, so that a call cancelled while it waits for the peer leaves it.
            self.note(Some(&Outcome::Abandoned));
            self.link.set_outcome(Outcome::Abandoned);
            self.link.abort();
        }
        match self.conclude().await {
            Some(Outcome::Failed(AssociationError::Broken)) => Err(AssociationError::Broken),
            _ => Ok(()),
        }
    }

    /// Aborts the association as the service-user (AA-1 of PS3.8 Table 9-9), whatever a
    /// cancelled call has left, and gives the A-ABORT PDU at most `grace` to go out. It does not
    /// wait for the peer to close the connection: dropping the association closes it, as AA-2
    /// would. For the [server](crate::net::server) at its shutdown deadline, where neither the peer
    /// nor the ARTIM timer may hold it up.
    pub(in crate::net) async fn abort_at_once(&mut self, grace: std::time::Duration) {
        // A message a cancelled call has cut off is seen to, as anywhere: an error is no matter.
        let _ = self.prepare();
        self.ended = true;
        self.link.set_outcome(Outcome::Abandoned);
        // Nothing is sent where the association is aborted or closed already.
        self.link.abort();
        let _ = tokio::time::timeout(grace, poll_fn(|cx| self.link.poll_flush_tx(cx))).await;
    }

    /// Sees to what an earlier call has left: the end of the association, or a message it was
    /// sending when it was cancelled.
    fn prepare(&mut self) -> Result<(), AssociationError> {
        if self.ended {
            return Err(AssociationError::Ended);
        }
        if self.sending {
            self.sending = false;
            if self.link.written() == self.message_start {
                // Nothing of the message went out: it is as if it had not been begun.
                self.link.discard_unsent();
                // The fragmenter keeps the lengths it was made with, so this cannot fail and
                // leaves nothing half done.
                self.fragmenter.reset();
            } else {
                // AA-1 of PS3.8 Table 9-9: the local application aborts.
                self.link
                    .set_outcome(Outcome::Failed(AssociationError::Broken));
                self.link.abort();
            }
        }
        // The idle time counts from here, for every call: a cancelled
        // `receive_while_busy` leaves no exemption behind.
        self.link.set_busy(false);
        self.link.progress();
        Ok(())
    }

    /// Drives the association to its end, dropping what is received, and takes its outcome.
    async fn conclude(&mut self) -> Option<Outcome> {
        self.ended = true;
        let outcome = drive_to_end(&mut self.link).await;
        self.note(outcome.as_ref());
        outcome
    }
}

impl<S> Association<S> {
    /// Whether a call has found the end of the association: nothing more can be done with it.
    pub(in crate::net) const fn is_over(&self) -> bool {
        self.ended
    }

    /// How the association ended, if a call has found that out.
    pub(in crate::net) const fn take_ending(&mut self) -> Option<Ending> {
        self.ending.take()
    }

    /// Keeps `outcome` as the [`Ending`], if it is the first one found.
    fn note(&mut self, outcome: Option<&Outcome>) {
        if self.ending.is_some() {
            return;
        }
        self.ending = outcome.map(|outcome| match outcome {
            Outcome::ReleaseConfirmed => Ending::ReleaseConfirmed,
            Outcome::Released => Ending::Released,
            Outcome::Aborted(abort) => Ending::Aborted(*abort),
            Outcome::Abandoned => Ending::Abandoned,
            Outcome::Failed(error) => Ending::Failed(error.duplicate()),
            // Not after the association was established.
            Outcome::Refused(_) => Ending::Failed(AssociationError::Ended),
        });
    }
}

/// Drives `link` to the end of the association, dropping what is received, and takes its
/// outcome.
async fn drive_to_end<S: AsyncRead + AsyncWrite + Unpin>(link: &mut Link<S>) -> Option<Outcome> {
    poll_fn(|cx| {
        loop {
            match ready!(link.poll_next(cx)) {
                Next::Part => {
                    link.parts.pop_front();
                }
                Next::Ended => return Poll::Ready(()),
            }
        }
    })
    .await;
    link.in_message = false;
    link.outcome.take()
}

/// Waits for the command set of the next message, skipping the rest of the one before. `None`
/// if the association is over.
fn poll_message<S: AsyncRead + AsyncWrite + Unpin>(
    link: &mut Link<S>,
    cx: &mut Context<'_>,
) -> Poll<Option<(u8, CommandSet)>> {
    loop {
        if let Next::Ended = ready!(link.poll_next(cx)) {
            link.in_message = false;
            return Poll::Ready(None);
        }
        match link.parts.pop_front() {
            Some(Item::End) => link.in_message = false,
            Some(Item::Command { context_id, set }) if !link.in_message => {
                link.in_message = true;
                if !set.has_data_set() && matches!(link.parts.front(), Some(Item::End)) {
                    link.parts.pop_front();
                    link.in_message = false;
                }
                return Poll::Ready(Some((context_id, set)));
            }
            // The rest of a message the application has not read.
            Some(Item::Data(_) | Item::Command { .. }) | None => {}
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for DataReader<'_, S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(Ok(()));
        }
        loop {
            match this.link.parts.front_mut() {
                Some(Item::Data(range)) => {
                    let len = range.len().min(buf.remaining());
                    let start = range.start;
                    range.start = range.start.saturating_add(len);
                    if range.start >= range.end {
                        this.link.parts.pop_front();
                    }
                    buf.put_slice(this.link.received(start..start.saturating_add(len)));
                    // The application has what it waited for.
                    this.link.progress();
                    return Poll::Ready(Ok(()));
                }
                Some(Item::End | Item::Command { .. }) => {
                    if let Some(Item::End) = this.link.parts.front() {
                        this.link.parts.pop_front();
                        this.link.in_message = false;
                    }
                    this.done = true;
                    return Poll::Ready(Ok(()));
                }
                None => {
                    if let Next::Ended = ready!(this.link.poll_next(cx)) {
                        this.done = true;
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "the association ended before the data set did",
                        )));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::core::Uid;
    use crate::dictionary::uids;
    use crate::parser::Implementation;
    use tokio::io::AsyncReadExt;

    use super::*;
    use crate::net::dimse::{CEchoRq, CStoreRq, Command, Priority};
    use crate::net::negotiation::{Acceptor, ProposedContext};
    use crate::net::pdu::{PduLimits, RawItem};

    /// A data set of zeros, made as it is read, which counts what has been read.
    struct Source {
        left: u64,
        read: Arc<AtomicU64>,
        received: Arc<AtomicU64>,
        ahead: Arc<AtomicU64>,
    }

    impl AsyncRead for Source {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let len = usize::try_from(self.left)
                .unwrap_or(usize::MAX)
                .min(buf.remaining());
            buf.put_slice(&vec![0; len]);
            self.left -= len as u64;
            let read = self.read.fetch_add(len as u64, Ordering::SeqCst) + len as u64;
            let ahead = read - self.received.load(Ordering::SeqCst);
            self.ahead.fetch_max(ahead, Ordering::SeqCst);
            Poll::Ready(Ok(()))
        }
    }

    // Covers: REQ-NET-0006
    // What an association holds does not grow with the data set, and nothing is read from its
    // source ahead of what the peer takes.
    #[tokio::test]
    async fn a_large_data_set_passes_through_bounded_buffers() {
        let size: u64 = if cfg!(miri) { 1 << 20 } else { 256 << 20 };
        let identity = Implementation::new("1.2.3", "ACME_1").unwrap();
        let ct = Uid::new(uids::CT_IMAGE_STORAGE).unwrap();
        let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).unwrap();
        let contexts = ProposedContext::numbered([(ct, [implicit])]).unwrap();
        let request = AssociationRequest::new(
            "SCP".parse().unwrap(),
            "SCU".parse().unwrap(),
            identity,
            contexts,
        );
        let acceptor = Acceptor::new(identity).with_abstract_syntax(ct, [implicit]);
        let options = AssociationOptions::new();
        let (scu, scp) = tokio::io::duplex(64 * 1024);
        let (scu, scp) = tokio::join!(
            Association::request(scu, request, &options),
            Association::accept(scp, &acceptor, &options),
        );
        let (mut scu, mut scp) = (scu.unwrap(), scp.unwrap());

        let received = Arc::new(AtomicU64::new(0));
        let ahead = Arc::new(AtomicU64::new(0));
        let source = Source {
            left: size,
            read: Arc::new(AtomicU64::new(0)),
            received: Arc::clone(&received),
            ahead: Arc::clone(&ahead),
        };
        let command = CStoreRq::new(1, ct, Uid::new("1.2.3.4").unwrap(), Priority::Medium).into();
        let (sent, ()) = tokio::join!(scu.send(1, &command, Some(source)), async {
            let Ok(Received::Message(message)) = scp.receive().await else {
                panic!("no message");
            };
            let mut data = message.data.unwrap();
            let mut buf = vec![0; 64 * 1024];
            loop {
                let read = data.read(&mut buf).await.unwrap();
                if read == 0 {
                    break;
                }
                received.fetch_add(read as u64, Ordering::SeqCst);
            }
        });
        sent.unwrap();
        assert_eq!(received.load(Ordering::SeqCst), size);

        // The source is read no further ahead than a few PDUs and the connection's buffer.
        let ahead = ahead.load(Ordering::SeqCst);
        assert!(ahead <= 1 << 20, "{ahead} bytes read ahead");
        // One PDU received, one PDU sent, one piece of the source.
        let max_pdu = Fragmenter::DEFAULT_MAX_PDU_LEN as usize;
        let (rx, _) = scp.link.buffer_sizes();
        assert!(
            rx <= max_pdu + 6 + 16 * 1024,
            "receive buffer of {rx} bytes"
        );
        assert!(rx <= PduLimits::DEFAULT_MAX_DATA_LEN as usize + 6);
        let (_, tx) = scu.link.buffer_sizes();
        assert!(tx <= 2 * max_pdu, "send buffer of {tx} bytes");
        assert!(scu.chunk.capacity() <= 64 * 1024);
    }

    // Covers: REQ-NET-0006
    // #632: a request of nearly 1 MiB makes the acceptor's receive buffer as large. Once the
    // association is established, the buffer is cut down to what the P-DATA-TF PDUs of the
    // Maximum Length it announced may need, and the request it keeps has no room to spare.
    #[tokio::test]
    async fn a_large_request_does_not_keep_the_receive_buffer_large() {
        let items = if cfg!(miri) { 2 } else { 15 };
        let identity = Implementation::new("1.2.3", "ACME_1").unwrap();
        let verification = Uid::new(uids::VERIFICATION).unwrap();
        let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).unwrap();
        let contexts = ProposedContext::numbered([(verification, [implicit])]).unwrap();
        let mut request = AssociationRequest::new(
            "SCP".parse().unwrap(),
            "SCU".parse().unwrap(),
            identity,
            contexts,
        );
        // Items of a type the standard does not define, which are sent and kept as they are.
        request.unknown = (0..items)
            .map(|_| RawItem {
                item_type: 0xEE,
                value: vec![7; 65_535],
            })
            .collect();
        let small = NonZeroU32::new(16 * 1024).unwrap();
        for maximum in [
            small,
            NonZeroU32::new(PduLimits::DEFAULT_MAX_DATA_LEN).unwrap(),
        ] {
            let acceptor = Acceptor::new(identity)
                .with_abstract_syntax(verification, [implicit])
                .with_maximum_length(Some(maximum));
            let options = AssociationOptions::new();
            let (scu, scp) = tokio::io::duplex(64 * 1024);
            let (scu, scp) = tokio::join!(
                Association::request(scu, request.clone(), &options),
                Association::accept(scp, &acceptor, &options),
            );
            let (scu, scp) = (scu.unwrap(), scp.unwrap());
            let (rx, _) = scp.link.buffer_sizes();
            let most = (maximum.get() as usize + 6).max(16 * 1024);
            assert!(rx <= most, "receive buffer of {rx} bytes, over {most}");
            let kept = &scp.proposal().unknown;
            assert_eq!((kept.len(), kept.capacity()), (items, items));
            let (rx, _) = scu.link.buffer_sizes();
            assert!(rx <= most, "receive buffer of {rx} bytes, over {most}");
        }
    }

    // Covers: REQ-NET-0006
    // #629: consuming a PDU does not move what is received after it; only the rest of a PDU cut
    // off by the end of a read is moved, once, before the next read.
    #[tokio::test]
    async fn small_pdus_are_consumed_without_moving_the_buffer() {
        const MESSAGES: u16 = if cfg!(miri) { 100 } else { 2_000 };
        let identity = Implementation::new("1.2.3", "ACME_1").unwrap();
        let verification = Uid::new(uids::VERIFICATION).unwrap();
        let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).unwrap();
        let contexts = ProposedContext::numbered([(verification, [implicit])]).unwrap();
        let request = AssociationRequest::new(
            "SCP".parse().unwrap(),
            "SCU".parse().unwrap(),
            identity,
            contexts,
        );
        let acceptor = Acceptor::new(identity).with_abstract_syntax(verification, [implicit]);
        let options = AssociationOptions::new();
        let (scu, scp) = tokio::io::duplex(1024 * 1024);
        let (scu, scp) = tokio::join!(
            Association::request(scu, request, &options),
            Association::accept(scp, &acceptor, &options),
        );
        let (mut scu, mut scp) = (scu.unwrap(), scp.unwrap());

        // Messages of one small PDU each, all of them sent before the first is received.
        let start = scu.link.written();
        for id in 1..=MESSAGES {
            let command = CEchoRq::new(id, verification).into();
            scu.send(1, &command, None::<&[u8]>).await.unwrap();
        }
        let sent = usize::try_from(scu.link.written() - start).unwrap();
        let pdu_len = sent / usize::from(MESSAGES);
        for _ in 0..MESSAGES {
            let Ok(Received::Message(message)) = scp.receive().await else {
                panic!("no message");
            };
            assert!(matches!(message.command, Ok(Command::CEchoRq(_))));
        }

        // At most the rest of one PDU per read of 16 KiB: moving the buffer per PDU would have
        // moved several kilobytes per PDU.
        let moved = scp.link.moved();
        let reads = sent.div_ceil(16 * 1024 - pdu_len) + 1;
        assert!(
            moved < reads * pdu_len,
            "{moved} bytes moved, {sent} received"
        );
    }

    // Covers: REQ-NET-0006
    // #784: an abort goes out after a cancelled send that wrote nothing.
    #[tokio::test]
    async fn abort_in_place_aborts_when_preparing_fails() {
        let identity = Implementation::new("1.2.3", "ACME_1").unwrap();
        let verification = Uid::new(uids::VERIFICATION).unwrap();
        let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).unwrap();
        let contexts = ProposedContext::numbered([(verification, [implicit])]).unwrap();
        let request = AssociationRequest::new(
            "SCP".parse().unwrap(),
            "SCU".parse().unwrap(),
            identity,
            contexts,
        );
        let acceptor = Acceptor::new(identity).with_abstract_syntax(verification, [implicit]);
        let options = AssociationOptions::new();
        let (scu, scp) = tokio::io::duplex(64 * 1024);
        let (scu, scp) = tokio::join!(
            Association::request(scu, request, &options),
            Association::accept(scp, &acceptor, &options),
        );
        let (mut scu, mut scp) = (scu.unwrap(), scp.unwrap());

        // A send was cancelled before anything of it went out, and then another is left
        // unprepared: the abort goes out whatever `prepare` says.
        scu.sending = true;
        scu.message_start = scu.link.written();

        // The peer reads the A-ABORT PDU and closes, as it should, so that the abort need not
        // wait for the ARTIM timer.
        let (aborted, received) = tokio::join!(scu.abort_in_place(), async {
            let aborted = matches!(scp.receive().await, Ok(Received::Aborted(_)));
            drop(scp);
            aborted
        });
        aborted.unwrap();
        assert!(received);
        assert!(matches!(scu.take_ending(), Some(Ending::Abandoned)));
        assert!(matches!(scu.receive().await, Err(AssociationError::Ended)));
    }

    // Covers: REQ-NET-0006
    // #791: preparing after a cancelled send that wrote nothing cannot fail, whatever the
    // Maximum Length says, and leaves the association clean.
    #[tokio::test]
    async fn prepare_cannot_fail_after_a_cancelled_send() {
        let identity = Implementation::new("1.2.3", "ACME_1").unwrap();
        let verification = Uid::new(uids::VERIFICATION).unwrap();
        let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN).unwrap();
        let contexts = ProposedContext::numbered([(verification, [implicit])]).unwrap();
        let request = AssociationRequest::new(
            "SCP".parse().unwrap(),
            "SCU".parse().unwrap(),
            identity,
            contexts,
        );
        let acceptor = Acceptor::new(identity).with_abstract_syntax(verification, [implicit]);
        let options = AssociationOptions::new();
        let (scu, scp) = tokio::io::duplex(64 * 1024);
        let (scu, scp) = tokio::join!(
            Association::request(scu, request, &options),
            Association::accept(scp, &acceptor, &options),
        );
        let (mut scu, _scp) = (scu.unwrap(), scp.unwrap());

        // A message was begun and cancelled before anything of it went out, with a data set
        // half taken and the call busy.
        let mut out = Vec::new();
        let ct = Uid::new(uids::CT_IMAGE_STORAGE).unwrap();
        let command: Command =
            CStoreRq::new(1, ct, Uid::new("1.2.3.4").unwrap(), Priority::Medium).into();
        let command = command.to_set().unwrap();
        scu.fragmenter.start(1, &command, &mut out).unwrap();
        scu.sending = true;
        scu.message_start = scu.link.written();
        scu.link.set_busy(true);
        assert!(!scu.fragmenter.is_idle());

        scu.prepare().unwrap();
        assert!(!scu.sending);
        assert!(scu.fragmenter.is_idle());
    }
}
