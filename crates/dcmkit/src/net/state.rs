//! The state machine of the DICOM Upper Layer (PS3.8 §9.2), as a table without I/O.
//!
//! A [`Machine`] holds the state of one association, on either side of it. [`Machine::handle`]
//! takes an [`Event`], moves to the next state, and returns a [`Step`]: the [`Effect`]s the caller
//! has to carry out, in order. The caller owns the connection, the PDUs and the timer. The machine
//! only says what is due, so every path through it can be tested without a connection.
//!
//! The names `Sta1` to `Sta13` and `AE-1` to `AA-8` are those of the standard, so that a log can
//! be compared with PS3.8 Table 9-10 and with other implementations.
//!
//! ```
//! use dcmkit::net::state::{Action, Effect, Event, Machine, State};
//!
//! // The requestor's side of an association that is opened and released.
//! let mut machine = Machine::new();
//! let mut effects = Vec::new();
//! for event in [
//!     Event::AssociateRequest,
//!     Event::TransportOpened,
//!     Event::AssociateAcPdu,
//!     Event::ReleaseRequest,
//!     Event::ReleaseRpPdu,
//! ] {
//!     effects.extend(machine.handle(event)?.effects());
//! }
//! assert_eq!(machine.state(), State::Sta1);
//! assert_eq!(
//!     effects,
//!     [
//!         Effect::OpenTransport,
//!         Effect::SendAssociateRq,
//!         Effect::ConfirmAssociateAccept,
//!         Effect::SendReleaseRq,
//!         Effect::ConfirmRelease,
//!         Effect::CloseTransport,
//!     ]
//! );
//!
//! // The standard gives no action for a release without an association. Nothing happens.
//! let error = machine.handle(Event::ReleaseRequest).unwrap_err();
//! assert_eq!((error.state, machine.state()), (State::Sta1, State::Sta1));
//! # Ok::<(), dcmkit::net::state::UnexpectedEvent>(())
//! ```
//!
//! # The ARTIM timer
//!
//! The Association Request/Reject/Release Timer limits how long a connection may stay open
//! without an association: before the A-ASSOCIATE-RQ PDU has arrived, and while waiting for the
//! peer to close. The machine starts and stops it with [`Effect::StartArtim`] and
//! [`Effect::StopArtim`], reads no clock, and is told of its end with [`Event::ArtimExpired`]. Its
//! duration belongs to the caller, who must make it configurable (PS3.8 §9.1.5).
//!
//! [`Event::ArtimExpired`] is only for the timer started last. An expiry from before a
//! [`Effect::StopArtim`] or a newer [`Effect::StartArtim`] must not be passed on, even if it was
//! already queued. The machine cannot tell the two apart: where a rejection or an abort has just
//! started the timer again, it would close the connection at once, and the peer might never
//! receive the PDU.
//!
//! # Events the table has no action for
//!
//! PS3.8 Table 9-10 leaves cells empty, and does not say what that means. Here it is an
//! [`UnexpectedEvent`], and the machine stays as it was. Some of these are ordinary races: the
//! application asks for a release when the peer has just aborted, for example. So the error is no
//! reason to abort the association: the request of the application fails, and that is all.
//!
//! A PDU that arrives in the wrong state is none of these while the connection is open. The table
//! has an action for it then, which usually aborts the association. Without an open connection, in
//! [`State::Sta1`] and [`State::Sta4`], there is no PDU to pass on: see
//! [`Effect::CloseTransport`].
//!
//! The enums here are exhaustive, unlike the error enums of this module. They are the closed sets
//! of PS3.8 §9.2, and a caller that overlooks an effect is wrong, so one that a new edition adds
//! should not compile unnoticed.

mod actions;
mod table;

use std::fmt;

pub use actions::{Action, Effect, Step};

use crate::net::pdu::{Abort, AbortReason};

/// The state of an association on one side of it (PS3.8 §9.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "the states of PS3.8 §9.2.1")]
pub enum State {
    /// Idle: no association and no connection.
    Sta1,
    /// Transport connection open, awaiting the A-ASSOCIATE-RQ PDU.
    Sta2,
    /// Awaiting the local A-ASSOCIATE response: the application accepts or rejects.
    Sta3,
    /// Awaiting the opening of the transport connection.
    Sta4,
    /// Awaiting the A-ASSOCIATE-AC or A-ASSOCIATE-RJ PDU.
    Sta5,
    /// Association established, ready for data transfer.
    Sta6,
    /// Awaiting the A-RELEASE-RP PDU. The peer may still send data.
    Sta7,
    /// Awaiting the local A-RELEASE response. The application may still send data.
    Sta8,
    /// Release collision, requestor side: awaiting the local A-RELEASE response.
    Sta9,
    /// Release collision, acceptor side: awaiting the A-RELEASE-RP PDU.
    Sta10,
    /// Release collision, requestor side: awaiting the A-RELEASE-RP PDU.
    Sta11,
    /// Release collision, acceptor side: awaiting the local A-RELEASE response.
    Sta12,
    /// Awaiting the close of the transport connection. The association no longer exists.
    Sta13,
}

impl fmt::Display for State {
    /// The name in the standard and what it means: `Sta7 (awaiting A-RELEASE-RP PDU)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Sta1 => "Sta1 (idle)",
            Self::Sta2 => "Sta2 (awaiting A-ASSOCIATE-RQ PDU)",
            Self::Sta3 => "Sta3 (awaiting local A-ASSOCIATE response)",
            Self::Sta4 => "Sta4 (awaiting transport connection)",
            Self::Sta5 => "Sta5 (awaiting A-ASSOCIATE-AC or A-ASSOCIATE-RJ PDU)",
            Self::Sta6 => "Sta6 (association established)",
            Self::Sta7 => "Sta7 (awaiting A-RELEASE-RP PDU)",
            Self::Sta8 => "Sta8 (awaiting local A-RELEASE response)",
            Self::Sta9 => {
                "Sta9 (release collision, requestor side, awaiting local A-RELEASE response)"
            }
            Self::Sta10 => "Sta10 (release collision, acceptor side, awaiting A-RELEASE-RP PDU)",
            Self::Sta11 => "Sta11 (release collision, requestor side, awaiting A-RELEASE-RP PDU)",
            Self::Sta12 => {
                "Sta12 (release collision, acceptor side, awaiting local A-RELEASE response)"
            }
            Self::Sta13 => "Sta13 (awaiting transport connection close)",
        })
    }
}

/// What can happen to an association: the rows of PS3.8 Table 9-10.
///
/// An event carries only what decides the step. A received PDU itself, with its content, stays
/// with the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the events of PS3.8 Table 9-10; a new one must not go unnoticed"
)]
pub enum Event {
    /// The application requests an association, which makes this side the requestor.
    AssociateRequest,
    /// The requested transport connection is open ("Transport Connection Confirmation").
    TransportOpened,
    /// An A-ASSOCIATE-AC PDU was received.
    AssociateAcPdu,
    /// An A-ASSOCIATE-RJ PDU was received.
    AssociateRjPdu,
    /// A peer opens a transport connection to us ("Transport Connection Indication"), which
    /// makes this side the acceptor.
    TransportRequested,
    /// An A-ASSOCIATE-RQ PDU was received.
    AssociateRqPdu {
        /// Whether the request is acceptable to the service-provider, that is the Upper Layer
        /// itself: it supports the protocol version, for example. If not, the request is rejected
        /// without asking the application, whose own answer is
        /// [`AssociateAccept`](Self::AssociateAccept) or
        /// [`AssociateReject`](Self::AssociateReject). It matters in [`State::Sta2`] only.
        acceptable: bool,
    },
    /// The application accepts the association.
    AssociateAccept,
    /// The application rejects the association.
    AssociateReject,
    /// The application has data to send.
    DataRequest,
    /// A P-DATA-TF PDU was received.
    DataPdu,
    /// The application requests the release of the association.
    ReleaseRequest,
    /// An A-RELEASE-RQ PDU was received.
    ReleaseRqPdu,
    /// An A-RELEASE-RP PDU was received.
    ReleaseRpPdu,
    /// The application answers the release the peer requested.
    ReleaseResponse,
    /// The application aborts the association.
    AbortRequest,
    /// An A-ABORT PDU was received, with this content.
    AbortPdu(Abort),
    /// The transport connection is closed, by the peer or by a failure, or it could not be
    /// opened. Not for the close that [`Effect::CloseTransport`] asks for.
    TransportClosed,
    /// The ARTIM timer has expired: the one started last, and not stopped since. See the
    /// [module documentation](self#the-artim-timer).
    ArtimExpired,
    /// What was received is no valid PDU, for this reason. It is
    /// [`PduError::abort_reason`](crate::net::pdu::PduError::abort_reason) for a fault in the
    /// structure, and may also come from the content.
    InvalidPdu(AbortReason),
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AssociateRequest => "A-ASSOCIATE request",
            Self::TransportOpened => "transport connection confirmation",
            Self::AssociateAcPdu => "A-ASSOCIATE-AC PDU",
            Self::AssociateRjPdu => "A-ASSOCIATE-RJ PDU",
            Self::TransportRequested => "transport connection indication",
            Self::AssociateRqPdu { .. } => "A-ASSOCIATE-RQ PDU",
            Self::AssociateAccept => "A-ASSOCIATE response (accept)",
            Self::AssociateReject => "A-ASSOCIATE response (reject)",
            Self::DataRequest => "P-DATA request",
            Self::DataPdu => "P-DATA-TF PDU",
            Self::ReleaseRequest => "A-RELEASE request",
            Self::ReleaseRqPdu => "A-RELEASE-RQ PDU",
            Self::ReleaseRpPdu => "A-RELEASE-RP PDU",
            Self::ReleaseResponse => "A-RELEASE response",
            Self::AbortRequest => "A-ABORT request",
            Self::AbortPdu(_) => "A-ABORT PDU",
            Self::TransportClosed => "transport connection closed indication",
            Self::ArtimExpired => "ARTIM timer expiry",
            Self::InvalidPdu(_) => "unrecognized or invalid PDU",
        })
    }
}

/// An event that PS3.8 Table 9-10 has no action for in the state it came in: an empty cell.
///
/// The machine is unchanged. See the [module documentation](self) for what to do about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{event} not possible in state {state}")]
#[non_exhaustive]
pub struct UnexpectedEvent {
    /// The state the machine was in, and still is.
    pub state: State,
    /// The event.
    pub event: Event,
}

/// The Upper Layer state machine of one association, on one side of it.
///
/// It is a small value: the state, and which side requested the association. Handling the same
/// event in an equal machine always gives the same step. Back in [`State::Sta1`] it equals a new
/// one and can be used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Machine {
    state: State,
    /// Whether this side is the association-requestor, which decides AR-8. False in Sta1.
    requestor: bool,
}

impl Machine {
    /// A machine in [`State::Sta1`]. Its first event decides which side it is on.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: State::Sta1,
            requestor: false,
        }
    }

    /// The current state.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// Moves to the next state, and says what the caller has to do.
    ///
    /// # Errors
    /// [`UnexpectedEvent`] if PS3.8 Table 9-10 has no action for `event` in the current state. The
    /// machine is unchanged then.
    pub fn handle(&mut self, event: Event) -> Result<Step, UnexpectedEvent> {
        let Some(action) = table::action(self.state, event) else {
            return Err(UnexpectedEvent {
                state: self.state,
                event,
            });
        };
        let step = actions::perform(action, event, self.requestor);
        self.requestor = match step.state {
            State::Sta1 => false,
            _ => self.requestor || action == Action::Ae1,
        };
        self.state = step.state;
        Ok(step)
    }
}

impl Default for Machine {
    fn default() -> Self {
        Self::new()
    }
}
