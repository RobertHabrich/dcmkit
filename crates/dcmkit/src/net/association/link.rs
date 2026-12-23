//! The connection of one association: the PDUs in and out, the state machine and the timers.
//!
//! Everything here is a `poll` function over state in [`Link`], so that a call can be cancelled
//! at any `.await` and taken up again by the next one, and so that a [`DataReader`] can drive the
//! connection from within `poll_read`.
//!
//! [`DataReader`]: super::DataReader

use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::io;
use std::ops::Range;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep};

use super::{AssociateError, AssociationError, AssociationOptions, ProtocolError, Timer};
use crate::net::dimse::CommandSet;
use crate::net::pdu::{
    self, Abort, AbortReason, AssociateAc, AssociateRj, AssociateRq, Decoded, InPlace, Pdu,
    PduError, PduLimits, PduType,
};
use crate::net::pdv::{Part, Reassembler};
use crate::net::state::{Action, Effect, Event, Machine, State, Step};

/// The least room read into at once, so that small PDUs come in a few reads.
const MIN_READ_BUFFER: usize = 16 * 1024;

/// The bytes of a PDU up to the end of its PDU-length field.
const PDU_HEADER_LEN: usize = 6;

/// A part of a received message, as [`Reassembler`] gives it, with the bytes of the data set as a
/// range of the receive buffer.
#[derive(Debug)]
pub(super) enum Item {
    Command { context_id: u8, set: CommandSet },
    Data(Range<usize>),
    End,
}

/// How the association ended, for the call that reports it.
#[derive(Debug)]
pub(super) enum Outcome {
    /// The peer has released it, and we have answered.
    Released,
    /// We have released it, and the peer has answered.
    ReleaseConfirmed,
    /// The peer has aborted it.
    Aborted(Abort),
    /// The application has aborted it.
    Abandoned,
    /// It failed.
    Failed(AssociationError),
    /// It could not be established.
    Refused(AssociateError),
}

impl Outcome {
    /// The error of a call that establishes the association.
    pub(super) fn into_associate_error(self) -> AssociateError {
        match self {
            Self::Refused(error) => error,
            Self::Aborted(abort) => AssociateError::Aborted(abort),
            Self::Failed(error) => AssociateError::establishing(error),
            Self::Released | Self::ReleaseConfirmed | Self::Abandoned => AssociateError::Closed,
        }
    }

    /// The error of a call on an established association, which does not expect this end.
    pub(super) fn into_error(self) -> AssociationError {
        match self {
            Self::Failed(error) => error,
            Self::Aborted(abort) => AssociationError::Aborted(abort),
            Self::Released | Self::ReleaseConfirmed | Self::Abandoned | Self::Refused(_) => {
                AssociationError::Ended
            }
        }
    }
}

/// What [`Link::poll_next`] has found.
pub(super) enum Next {
    /// There is an [`Item`] in [`Link::parts`].
    Part,
    /// The association is over, its connection closed, and [`Link::outcome`] says why.
    Ended,
}

/// An associate PDU, which the code that establishes the association reads itself.
pub(super) enum Associate {
    Request(AssociateRq),
    Accept(AssociateAc),
    Reject(AssociateRj),
}

/// What [`Link::poll_input`] has found.
enum Input {
    /// A whole PDU, at the read offset of the receive buffer.
    Pdu,
    /// The connection is closed, by the peer or by a failure.
    Closed(Option<io::Error>),
    /// A timer has run out.
    Timer(Fired),
    /// The bytes received are no PDU.
    Invalid(PduError),
}

/// Which deadline has passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fired {
    /// The ARTIM timer of the state machine.
    Artim,
    /// The requestor's wait for an answer, which lasts as long as the ARTIM timer.
    Reply,
    /// The idle timeout.
    Idle,
    /// The wait for the connection's shutdown.
    Close,
}

/// Why writing stopped.
pub(super) enum Failure {
    Io(io::Error),
    Timer(Fired),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shutdown {
    Open,
    Closing,
    Done,
}

/// The connection of one association.
pub(super) struct Link<S> {
    stream: S,
    machine: Machine,
    options: AssociationOptions,
    /// The limits of received PDUs. `max_data_len` is the Maximum Length we have announced.
    pub(super) limits: PduLimits,

    /// Received bytes, `rx_len` of them, of which the first `rx_start` have been consumed; the
    /// rest is room to read into. Consuming a PDU only moves `rx_start` on: the unread bytes are
    /// moved to the front at most once before a read, so that a run of small PDUs costs no more
    /// than their bytes.
    rx: Vec<u8>,
    rx_start: usize,
    rx_len: usize,
    /// The length of the PDU at `rx_start` whose parts are in `parts`. It is dropped once they
    /// have been taken.
    held: usize,
    /// The bytes moved to the front of `rx`, for the tests of what a run of PDUs costs.
    #[cfg(test)]
    moved: usize,
    /// Whether the bytes received are no PDUs any more, and are dropped until the connection
    /// closes.
    poisoned: bool,
    /// The parts of messages received and not yet taken.
    pub(super) parts: VecDeque<Item>,
    /// Puts the messages together, from the establishment of the association on.
    pub(super) reassembler: Option<Reassembler>,
    /// Whether a message has been given to the application whose [`Item::End`] has not been
    /// taken yet. The next call skips its rest.
    pub(super) in_message: bool,

    /// PDUs to send, whole ones only, of which `tx_pos` bytes have been written.
    tx: Vec<u8>,
    tx_pos: usize,
    /// The bytes written to the connection, for telling whether a message has begun to go out.
    written: u64,

    /// When the ARTIM timer runs out, if it runs.
    artim: Option<Instant>,
    /// When the requestor stops waiting for an answer, in the states that wait for one.
    reply: Option<Instant>,
    /// Since when the association has waited for the peer without progress, `None` if it has
    /// not waited since the last progress. It counts only in the states of an association.
    idle_from: Option<Instant>,
    /// Whether a wait for the peer to send, with nothing left to write, is no idle time: set for
    /// the one call of [`receive_while_busy`](super::Association::receive_while_busy).
    busy: bool,
    /// When the wait for the connection's shutdown ends.
    close_by: Option<Instant>,
    sleep: Pin<Box<Sleep>>,
    shutdown: Shutdown,

    /// How the association ended, until a call has reported it.
    pub(super) outcome: Option<Outcome>,
}

impl<S> fmt::Debug for Link<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Link")
            .field("state", &self.machine.state())
            .field("received", &format_args!("{} bytes", self.unread().len()))
            .field("parts", &self.parts.len())
            .field(
                "to_send",
                &format_args!("{} bytes", self.tx.len() - self.tx_pos),
            )
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

impl<S> Link<S> {
    /// A link over `stream`, which receives P-DATA-TF PDUs of up to `max_data_len`.
    pub(super) fn new(stream: S, options: AssociationOptions, max_data_len: u32) -> Self {
        Self {
            stream,
            machine: Machine::new(),
            options,
            limits: PduLimits::new()
                .with_max_associate_len(options.max_associate_len)
                .with_max_associate_items(options.max_associate_items)
                .with_max_data_len(max_data_len),
            rx: Vec::new(),
            rx_start: 0,
            rx_len: 0,
            held: 0,
            #[cfg(test)]
            moved: 0,
            poisoned: false,
            parts: VecDeque::new(),
            reassembler: None,
            in_message: false,
            tx: Vec::new(),
            tx_pos: 0,
            written: 0,
            artim: None,
            reply: None,
            idle_from: None,
            busy: false,
            close_by: None,
            sleep: Box::pin(tokio::time::sleep_until(Instant::now())),
            shutdown: Shutdown::Open,
            outcome: None,
        }
    }

    pub(super) const fn state(&self) -> State {
        self.machine.state()
    }

    pub(super) const fn options(&self) -> &AssociationOptions {
        &self.options
    }

    pub(super) const fn written(&self) -> u64 {
        self.written
    }

    /// The buffer that PDUs to send are appended to.
    pub(super) const fn tx(&mut self) -> &mut Vec<u8> {
        &mut self.tx
    }

    /// The sizes of the buffers, for the tests of what an association holds.
    #[cfg(test)]
    pub(super) fn buffer_sizes(&self) -> (usize, usize) {
        (self.rx.capacity(), self.tx.capacity())
    }

    /// The received bytes that have been moved to the front of the receive buffer, for the tests
    /// of what a run of PDUs costs.
    #[cfg(test)]
    pub(super) const fn moved(&self) -> usize {
        self.moved
    }

    /// The received bytes not consumed yet.
    fn unread(&self) -> &[u8] {
        self.rx.get(self.rx_start..self.rx_len).unwrap_or_default()
    }

    /// Drops the received bytes not consumed yet.
    const fn clear_rx(&mut self) {
        self.rx_start = 0;
        self.rx_len = 0;
    }

    /// Received bytes, from the receive buffer.
    pub(super) fn received(&self, range: Range<usize>) -> &[u8] {
        self.rx.get(range).unwrap_or_default()
    }

    /// Drops PDUs that have not begun to go out.
    pub(super) fn discard_unsent(&mut self) {
        self.cut_tx();
    }

    /// Records how the association ended, unless that is known already.
    pub(super) fn set_outcome(&mut self, outcome: Outcome) {
        if self.outcome.is_none() {
            self.outcome = Some(outcome);
        }
    }

    /// Starts the requestor's wait for an answer.
    pub(super) fn start_reply_timer(&mut self) {
        self.reply = later(self.options.artim_timeout);
    }

    /// Says that the association is not waiting for the peer: the idle time starts anew when it
    /// next waits.
    pub(super) const fn progress(&mut self) {
        self.idle_from = None;
    }

    /// Says whether this side is busy with an operation, so that waiting for the peer to send is
    /// not idle: the idle timeout applies then only while something waits to be written.
    pub(super) const fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    /// Passes `event` to the state machine, and carries out the effects of its step. `payload` is
    /// the PDU of a `SendAssociate…` effect.
    pub(super) fn handle(&mut self, event: Event, payload: &[u8]) -> Result<(), AssociationError> {
        let step = self
            .machine
            .handle(event)
            .map_err(AssociationError::State)?;
        self.execute(step, payload);
        Ok(())
    }

    /// Like [`handle`](Self::handle), for an event that the driver itself decides on, where the
    /// table has an action in every state it can come in. Should it have none, the association
    /// fails with that.
    pub(super) fn decide(&mut self, event: Event) {
        self.decide_with(event, &[]);
    }

    /// [`decide`](Self::decide) with the payload of [`handle`](Self::handle).
    pub(super) fn decide_with(&mut self, event: Event, payload: &[u8]) {
        if let Err(error) = self.handle(event, payload) {
            self.set_outcome(Outcome::Failed(error));
            self.begin_close();
        }
    }

    /// Aborts the association, as the service-user. In a state without an association to
    /// abort, the connection is closed.
    pub(super) fn abort(&mut self) {
        match self.machine.handle(Event::AbortRequest) {
            Ok(step) => self.execute(step, &[]),
            // Aborted already, and waiting for the connection to close.
            Err(_) if self.machine.state() == State::Sta13 => {}
            Err(_) => self.begin_close(),
        }
    }

    /// Aborts the association as `abort` says: as the service-user, or as the provider with its
    /// reason.
    pub(super) fn abort_with(&mut self, abort: Abort) {
        match abort {
            Abort::ServiceProvider(reason) => self.decide(Event::InvalidPdu(reason)),
            Abort::ServiceUser | Abort::Other { .. } => self.abort(),
        }
    }

    fn execute(&mut self, step: Step, payload: &[u8]) {
        for effect in step.effects() {
            match effect {
                Effect::SendAssociateRq | Effect::SendAssociateAc | Effect::SendAssociateRj => {
                    self.tx.extend_from_slice(payload);
                }
                Effect::SendReleaseRq => self.push_short(PduType::ReleaseRq, (0, 0)),
                Effect::SendReleaseRp => self.push_short(PduType::ReleaseRp, (0, 0)),
                Effect::SendAbort(abort) => {
                    // An abort after the PDU that is going out, and instead of those that are not.
                    self.cut_tx();
                    self.push_short(PduType::Abort, abort.codes());
                }
                Effect::StartArtim => self.artim = later(self.options.artim_timeout),
                Effect::StopArtim => self.artim = None,
                Effect::CloseTransport => self.begin_close(),
                // The caller has written the PDU of `SendData`, and has the connection already.
                // Indications and confirmations are for the caller to read from the step.
                Effect::SendData
                | Effect::OpenTransport
                | Effect::AcceptTransport
                | Effect::IndicateAssociate
                | Effect::ConfirmAssociateAccept
                | Effect::ConfirmAssociateReject
                | Effect::IndicateData
                | Effect::IndicateRelease
                | Effect::ConfirmRelease
                | Effect::IndicateAbort
                | Effect::IndicateProviderAbort(_) => {}
            }
        }
        if step.state == State::Sta1 {
            self.begin_close();
        }
    }

    /// Appends a PDU of PDU-length 4: A-RELEASE-RQ, A-RELEASE-RP or A-ABORT (PS3.8 §9.3.6 to
    /// §9.3.8), with its last two bytes.
    fn push_short(&mut self, pdu_type: PduType, (third, fourth): (u8, u8)) {
        self.tx
            .extend_from_slice(&[pdu_type.code(), 0, 0, 0, 0, 4, 0, 0, third, fourth]);
    }

    /// Drops the PDUs in `tx` that have not begun to go out. The one that has is kept whole, as
    /// the peer could not read anything after half a PDU.
    fn cut_tx(&mut self) {
        let mut end = 0usize;
        while end < self.tx_pos {
            let Some(&[_, _, a, b, c, d]) = self.tx.get(end..end.saturating_add(PDU_HEADER_LEN))
            else {
                break;
            };
            let length = u32::from_be_bytes([a, b, c, d]) as usize;
            end = end.saturating_add(PDU_HEADER_LEN).saturating_add(length);
        }
        self.tx.truncate(end);
    }

    /// Closes the connection, once: what is not sent yet and what is received is dropped, and
    /// nothing more is read. The association is over.
    fn begin_close(&mut self) {
        if self.shutdown == Shutdown::Open {
            self.clear_rx();
            self.shutdown = Shutdown::Closing;
            self.close_by = later(self.options.artim_timeout);
            self.artim = None;
            self.reply = None;
            self.tx.clear();
            self.tx_pos = 0;
            self.parts.clear();
            self.held = 0;
        }
    }

    /// The next deadline, and what it is for.
    fn deadline(&mut self) -> Option<(Instant, Fired)> {
        let state = self.machine.state();
        let established = matches!(
            state,
            State::Sta6
                | State::Sta7
                | State::Sta8
                | State::Sta9
                | State::Sta10
                | State::Sta11
                | State::Sta12
        );
        // Busy, this side waits for the peer to send only as it chooses to; a write the peer does
        // not take is still a wait for it.
        let waits_idle = !self.busy || !self.tx.is_empty();
        if !waits_idle {
            // A write that waited earlier in the call has no bearing on the next one.
            self.idle_from = None;
        }
        let idle = match self.options.idle_timeout {
            Some(timeout) if established && waits_idle => {
                let from = *self.idle_from.get_or_insert_with(Instant::now);
                from.checked_add(timeout).map(|at| (at, Fired::Idle))
            }
            _ => None,
        };
        let waits_for_answer = matches!(
            state,
            State::Sta5 | State::Sta7 | State::Sta9 | State::Sta10 | State::Sta11 | State::Sta12
        );
        let reply = self
            .reply
            .filter(|_| waits_for_answer)
            .map(|at| (at, Fired::Reply));
        let artim = self.artim.map(|at| (at, Fired::Artim));
        let close = self.close_by.map(|at| (at, Fired::Close));
        [artim, reply, idle, close]
            .into_iter()
            .flatten()
            .min_by_key(|&(at, _)| at)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Link<S> {
    /// Whether a deadline has passed. It registers the task to be woken when the next one does.
    fn poll_timer(&mut self, cx: &mut Context<'_>) -> Poll<Fired> {
        let Some((at, fired)) = self.deadline() else {
            return Poll::Pending;
        };
        if self.sleep.deadline() != at {
            self.sleep.as_mut().reset(at);
        }
        self.sleep.as_mut().poll(cx).map(|()| fired)
    }

    /// Writes what is in `tx`, and flushes it.
    pub(super) fn poll_flush_tx(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Failure>> {
        if self.tx.is_empty() {
            return Poll::Ready(Ok(()));
        }
        while let Some(rest) = self.tx.get(self.tx_pos..).filter(|rest| !rest.is_empty()) {
            match Pin::new(&mut self.stream).poll_write(cx, rest) {
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(Failure::Io(io::ErrorKind::WriteZero.into())));
                }
                Poll::Ready(Ok(written)) => {
                    self.tx_pos = self.tx_pos.saturating_add(written);
                    self.written = self.written.saturating_add(written as u64);
                    self.progress();
                }
                Poll::Ready(Err(error)) => return Poll::Ready(Err(Failure::Io(error))),
                Poll::Pending => {
                    return self.poll_timer(cx).map(|fired| Err(Failure::Timer(fired)));
                }
            }
        }
        match Pin::new(&mut self.stream).poll_flush(cx) {
            Poll::Ready(Ok(())) => {
                self.tx.clear();
                self.tx_pos = 0;
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(Failure::Io(error))),
            Poll::Pending => self.poll_timer(cx).map(|fired| Err(Failure::Timer(fired))),
        }
    }

    /// Reads until a whole PDU is at the read offset of the receive buffer, or something else
    /// happens.
    ///
    /// A PDU is handed out only after the timers have been polled, and against a unit of tokio's
    /// cooperative budget of the task ([`tokio::task::coop`]), whether it was read now or is in
    /// the buffer already. So a peer that sends PDUs faster than they are handled, small ones
    /// above all, can neither keep a timer from running out, as the ARTIM timer of PS3.8 §9.1.5,
    /// nor keep the runtime's worker from its other tasks: once the budget is spent, this yields,
    /// and goes on when the task is polled again.
    fn poll_input(&mut self, cx: &mut Context<'_>) -> Poll<Input> {
        loop {
            let needed = if self.poisoned {
                self.clear_rx();
                1
            } else {
                match missing(self.unread(), self.limits) {
                    Ok(0) => {
                        if let Poll::Ready(fired) = self.poll_timer(cx) {
                            return Poll::Ready(Input::Timer(fired));
                        }
                        // Pending once the budget is spent, with the task woken to go on.
                        let budget = ready!(tokio::task::coop::poll_proceed(cx));
                        budget.made_progress();
                        return Poll::Ready(Input::Pdu);
                    }
                    Ok(needed) => needed,
                    Err(error) => return Poll::Ready(Input::Invalid(error)),
                }
            };
            // Before reading, so that a peer that is always ready cannot keep a timer from
            // running out.
            if let Poll::Ready(fired) = self.poll_timer(cx) {
                return Poll::Ready(Input::Timer(fired));
            }
            self.compact();
            let room = self.rx_len.saturating_add(needed).max(MIN_READ_BUFFER);
            if self.rx.len() < room {
                // Exactly: the buffer is to hold one PDU, not twice as much.
                self.rx.reserve_exact(room - self.rx.len());
                self.rx.resize(room, 0);
            }
            let mut buf = ReadBuf::new(self.rx.get_mut(self.rx_len..).unwrap_or_default());
            match Pin::new(&mut self.stream).poll_read(cx, &mut buf) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(error)) => return Poll::Ready(Input::Closed(Some(error))),
                Poll::Ready(Ok(())) => match buf.filled().len() {
                    0 => return Poll::Ready(Input::Closed(None)),
                    read => self.rx_len = self.rx_len.saturating_add(read),
                },
            }
        }
    }

    /// Whether the association is over: back in [`State::Sta1`], or its connection given up,
    /// as after a fault of the library, where the state machine is left as it was.
    fn is_closing(&self) -> bool {
        self.machine.state() == State::Sta1 || self.shutdown != Shutdown::Open
    }

    /// Drops the first `len` received bytes not consumed yet.
    const fn consume(&mut self, len: usize) {
        self.rx_start = self.rx_start.saturating_add(len);
        if self.rx_start >= self.rx_len {
            // Nothing left to keep: the next read goes to the front, without moving anything.
            self.clear_rx();
        }
    }

    /// Moves the received bytes not consumed yet to the front of the receive buffer, before a
    /// read. Not while the parts of a received PDU are held, whose data are ranges of the buffer.
    fn compact(&mut self) {
        if self.rx_start == 0 || self.held > 0 || !self.parts.is_empty() {
            return;
        }
        self.rx.copy_within(self.rx_start..self.rx_len, 0);
        #[cfg(test)]
        {
            self.moved = self.moved.saturating_add(self.rx_len - self.rx_start);
        }
        self.rx_len -= self.rx_start;
        self.rx_start = 0;
    }

    /// Cuts the receive buffer down to what the PDUs to come may need, once the association is
    /// established: an associate PDU may have made it larger. After it come P-DATA-TF PDUs of up
    /// to the Maximum Length we have announced, and PDUs of 10 bytes; and since the buffer grows
    /// only to the size of the PDU it is to hold, it grows beyond that again only for an
    /// associate PDU, of up to `max_associate_len`, which ends the association (AA-8 of PS3.8
    /// Table 9-10).
    pub(super) fn fit_rx(&mut self) {
        // Not while the parts of a received PDU are held, whose data are ranges of the buffer.
        if self.held > 0 || !self.parts.is_empty() {
            return;
        }
        self.compact();
        let most = (self.limits.max_data_len as usize)
            .saturating_add(PDU_HEADER_LEN)
            .max(MIN_READ_BUFFER)
            .max(self.rx_len);
        if self.rx.capacity() > most {
            self.rx.truncate(most);
            self.rx.shrink_to_fit();
        }
    }

    /// Shuts the connection down, as far as the peer lets it within the ARTIM timeout.
    fn poll_close(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        self.begin_close();
        if self.shutdown == Shutdown::Closing {
            match Pin::new(&mut self.stream).poll_shutdown(cx) {
                // A failure is of no consequence: the connection is given up either way.
                Poll::Ready(_) => {}
                Poll::Pending => {
                    if self.poll_timer(cx).is_pending() {
                        return Poll::Pending;
                    }
                }
            }
            self.shutdown = Shutdown::Done;
            self.close_by = None;
        }
        Poll::Ready(())
    }

    /// Drives the association until a part of a message has been received, or it is over. Its
    /// replies are sent on the way, and once it is over, the connection is closed.
    pub(super) fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Next> {
        loop {
            if !self.parts.is_empty() {
                return Poll::Ready(Next::Part);
            }
            if self.held > 0 {
                self.consume(self.held);
                self.held = 0;
            }
            if self.is_closing() {
                ready!(self.poll_close(cx));
                return Poll::Ready(Next::Ended);
            }
            if let Err(failure) = ready!(self.poll_flush_tx(cx)) {
                self.on_failure(failure);
                continue;
            }
            let input = ready!(self.poll_input(cx));
            self.on_input(input);
        }
    }

    /// Drives the association until the associate PDU it waits for arrives, in [`State::Sta2`]
    /// or [`State::Sta5`]. `None` if it is over instead.
    pub(super) fn poll_associate(&mut self, cx: &mut Context<'_>) -> Poll<Option<Associate>> {
        loop {
            if self.is_closing() {
                ready!(self.poll_close(cx));
                return Poll::Ready(None);
            }
            if let Err(failure) = ready!(self.poll_flush_tx(cx)) {
                self.on_failure(failure);
                continue;
            }
            let input = ready!(self.poll_input(cx));
            if let Input::Pdu = input
                && let Some(associate) = self.take_associate()
            {
                return Poll::Ready(Some(associate));
            }
            self.on_input(input);
        }
    }

    /// The associate PDU at the read offset of the receive buffer, if the state waits for it.
    fn take_associate(&mut self) -> Option<Associate> {
        let state = self.machine.state();
        let unread = self.rx.get(self.rx_start..self.rx_len).unwrap_or_default();
        let decoded = pdu::decode(unread, &self.limits);
        let (associate, len) = match decoded {
            Ok(Decoded::Pdu {
                pdu: Pdu::AssociateRq(request),
                len,
            }) if state == State::Sta2 => (Associate::Request(request), len),
            Ok(Decoded::Pdu {
                pdu: Pdu::AssociateAc(accept),
                len,
            }) if state == State::Sta5 => (Associate::Accept(accept), len),
            Ok(Decoded::Pdu {
                pdu: Pdu::AssociateRj(reject),
                len,
            }) if state == State::Sta5 => (Associate::Reject(reject), len),
            _ => return None,
        };
        self.consume(len);
        Some(associate)
    }

    /// Takes the next PDU, the end of the connection or a timer, as the state machine says.
    fn on_input(&mut self, input: Input) {
        match input {
            Input::Pdu => self.on_pdu(),
            Input::Invalid(error) => {
                self.poisoned = true;
                self.violation(ProtocolError::Pdu(error), error.abort_reason());
            }
            Input::Closed(error) => self.on_closed(error),
            Input::Timer(fired) => self.on_timer(fired),
        }
    }

    /// Ends the association for what failed while writing.
    pub(super) fn on_failure(&mut self, failure: Failure) {
        match failure {
            Failure::Io(error) => self.on_closed(Some(error)),
            Failure::Timer(fired) => self.on_timer(fired),
        }
    }

    fn on_closed(&mut self, error: Option<io::Error>) {
        self.set_outcome(Outcome::Failed(
            error.map_or(AssociationError::Closed, AssociationError::Io),
        ));
        self.decide(Event::TransportClosed);
        self.begin_close();
        // The connection is gone: there is nothing to shut down.
        self.shutdown = Shutdown::Done;
        self.close_by = None;
    }

    fn on_timer(&mut self, fired: Fired) {
        match fired {
            Fired::Artim => {
                self.artim = None;
                self.set_outcome(Outcome::Failed(AssociationError::Timeout(Timer::Artim)));
                self.decide(Event::ArtimExpired);
            }
            Fired::Reply | Fired::Idle => {
                self.reply = None;
                let timer = if fired == Fired::Idle {
                    Timer::Idle
                } else {
                    Timer::Artim
                };
                self.set_outcome(Outcome::Failed(AssociationError::Timeout(timer)));
                self.abort();
            }
            Fired::Close => {
                self.close_by = None;
                self.shutdown = Shutdown::Done;
            }
        }
    }

    /// Aborts the association for a fault of the peer, as the state machine says.
    pub(super) fn violation(&mut self, error: ProtocolError, reason: AbortReason) {
        self.set_outcome(Outcome::Failed(AssociationError::Protocol(error)));
        self.decide(Event::InvalidPdu(reason));
    }

    /// Handles the PDU at the read offset of the receive buffer.
    fn on_pdu(&mut self) {
        let state = self.machine.state();
        let unread = self.rx.get(self.rx_start..self.rx_len).unwrap_or_default();
        let decoded = pdu::decode_in_place(unread, &self.limits);
        let (pdu, len) = match decoded {
            Ok(Some((InPlace::PData(pdvs), len))) => {
                // The parts of messages it brings are queued as the reassembler gives them, the
                // bytes of a data set as ranges of the receive buffer: nothing is allocated for
                // them (PS3.8 §9.3.5, PS3.8 Annex E).
                let step = self.machine.handle(Event::DataPdu);
                let mut fault = None;
                if let Ok(step) = &step
                    && step.effects().any(|effect| effect == Effect::IndicateData)
                    && let Some(reassembler) = &mut self.reassembler
                {
                    let base = self.rx.as_ptr().addr();
                    let queued = self.parts.len();
                    let parts = &mut self.parts;
                    let received = reassembler.receive_into(pdvs, |part| {
                        parts.push_back(match part {
                            Part::Command { context_id, set } => Item::Command { context_id, set },
                            Part::Data(bytes) => {
                                let start = bytes.as_ptr().addr().saturating_sub(base);
                                Item::Data(start..start.saturating_add(bytes.len()))
                            }
                            Part::End => Item::End,
                        });
                    });
                    if let Err(error) = received {
                        // Nothing of a PDU with a fault is given.
                        self.parts.truncate(queued);
                        fault = Some(error);
                    }
                }
                match step {
                    Ok(step) => {
                        if matches!(step.action, Action::Aa1 | Action::Aa7 | Action::Aa8) {
                            self.set_outcome(Outcome::Failed(AssociationError::Protocol(
                                ProtocolError::UnexpectedPdu {
                                    pdu_type: PduType::PData,
                                    state,
                                },
                            )));
                        }
                        self.execute(step, &[]);
                    }
                    Err(error) => {
                        self.set_outcome(Outcome::Failed(AssociationError::State(error)));
                        return self.begin_close();
                    }
                }
                if self.parts.is_empty() {
                    self.consume(len);
                } else {
                    self.held = len;
                    self.progress();
                }
                if let Some(error) = fault {
                    self.violation(ProtocolError::Pdv(error), error.abort_reason());
                }
                return;
            }
            Ok(Some((InPlace::Other(pdu), len))) => (pdu, len),
            // `poll_input` has seen that the PDU is whole.
            Ok(None) => return,
            Err(error) => {
                self.poisoned = true;
                return self.violation(ProtocolError::Pdu(error), error.abort_reason());
            }
        };
        let pdu_type = pdu.pdu_type();
        let (event, fault) = match pdu {
            // Handled above.
            Pdu::PData(_) => return,
            // Also in the middle of a message, which is cut off then: PS3.8 Table 9-10 has AR-2
            // for it, and the requestor of the release issues nothing more but an abort (PS3.8
            // §7.2), so the message can never be finished.
            Pdu::ReleaseRq => (Event::ReleaseRqPdu, None),
            Pdu::ReleaseRp => (Event::ReleaseRpPdu, None),
            Pdu::Abort(abort) => (Event::AbortPdu(abort), Some(abort)),
            Pdu::AssociateRq(_) => (Event::AssociateRqPdu { acceptable: true }, None),
            Pdu::AssociateAc(_) => (Event::AssociateAcPdu, None),
            Pdu::AssociateRj(_) => (Event::AssociateRjPdu, None),
        };
        self.consume(len);
        match self.machine.handle(event) {
            Ok(step) => self.after_pdu(step, pdu_type, state, fault),
            Err(error) => {
                self.set_outcome(Outcome::Failed(AssociationError::State(error)));
                self.begin_close();
            }
        }
    }

    /// Carries out `step`, which a PDU of `pdu_type` has led to in `state`: `abort` if it is an
    /// A-ABORT PDU.
    fn after_pdu(&mut self, step: Step, pdu_type: PduType, state: State, abort: Option<Abort>) {
        match step.action {
            // The peer releases: DICOM's release is always affirmative (PS3.8 §7.2).
            Action::Ar2 => {
                self.execute(step, &[]);
                self.set_outcome(Outcome::Released);
                self.decide(Event::ReleaseResponse);
            }
            // A release collision (PS3.8 §7.2): the requestor answers at once, the acceptor
            // after the answer to its own request.
            Action::Ar8 => {
                self.execute(step, &[]);
                if step.state == State::Sta9 {
                    self.decide(Event::ReleaseResponse);
                }
            }
            Action::Ar3 => {
                self.set_outcome(Outcome::ReleaseConfirmed);
                self.execute(step, &[]);
            }
            Action::Ar10 => {
                self.execute(step, &[]);
                self.set_outcome(Outcome::ReleaseConfirmed);
                self.decide(Event::ReleaseResponse);
            }
            Action::Aa3 | Action::Aa2 => {
                if let Some(abort) = abort {
                    self.set_outcome(Outcome::Aborted(abort));
                }
                self.execute(step, &[]);
            }
            Action::Aa1 | Action::Aa7 | Action::Aa8 => {
                self.set_outcome(Outcome::Failed(AssociationError::Protocol(
                    ProtocolError::UnexpectedPdu { pdu_type, state },
                )));
                self.execute(step, &[]);
            }
            _ => self.execute(step, &[]),
        }
    }
}

/// How many more bytes the PDU at the front of `buf` needs, 0 if it is whole. A whole PDU is
/// not decoded here: that is left to the one call that uses it.
fn missing(buf: &[u8], limits: PduLimits) -> Result<usize, PduError> {
    if let [_, _, a, b, c, d, ..] = *buf {
        let length = u32::from_be_bytes([a, b, c, d]) as usize;
        if buf.len() >= PDU_HEADER_LEN.saturating_add(length) {
            return Ok(0);
        }
    }
    match pdu::decode(buf, &limits)? {
        Decoded::Incomplete { needed } => Ok(needed),
        Decoded::Pdu { .. } => Ok(0),
    }
}

/// The instant `duration` from now, `None` if that is beyond what the clock can say.
fn later(duration: Duration) -> Option<Instant> {
    Instant::now().checked_add(duration)
}
