//! What can go wrong with an association.

use std::io;

use super::Timer;
use crate::net::dimse::CommandEncodeError;
use crate::net::negotiation::{AgreementError, NegotiationEncodeError, NegotiationError};
use crate::net::pdu::{Abort, AssociateRj, EncodeError, PduError, PduType};
use crate::net::pdv::{FragmentError, PdvError};
use crate::net::state::{State, UnexpectedEvent};

/// Why an association could not be established.
///
/// Where the association got as far as a connection, the connection is closed when this is
/// returned.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AssociateError {
    /// The association is rejected. On the requestor's side by the peer, with its A-ASSOCIATE-RJ
    /// PDU; on the acceptor's side by the [`Acceptor`](crate::net::negotiation::Acceptor) that
    /// answered.
    #[error("association rejected: {:?}, {:?}", .0.result, .0.source)]
    Rejected(AssociateRj),

    /// The peer has aborted, with this A-ABORT PDU.
    #[error("association aborted by the peer: {0:?}")]
    Aborted(Abort),

    /// The peer's acceptance does not answer our request, or our own answer does not answer the
    /// peer's. On the requestor's side the association has been aborted with
    /// [`AgreementError::abort`]; on the acceptor's side, whose own answer is at fault, as the
    /// service-user (AA-1 of PS3.8 Table 9-9).
    #[error("acceptance does not answer the request: {0}")]
    Agreement(#[source] AgreementError),

    /// A timer has run out. The association has been aborted where it had begun. A TCP
    /// connection that [`Association::connect`](super::Association::connect) cannot open within
    /// its [`connect_timeout`](super::AssociationOptions::connect_timeout) is
    /// [`Timer::Connect`].
    #[error("association not established: {0}")]
    Timeout(Timer),

    /// The TCP connection that [`Association::connect`](super::Association::connect) opens
    /// cannot be opened: it is refused, the peer cannot be reached, or its name does not resolve;
    /// or Nagle's algorithm cannot be turned off on it (`TCP_NODELAY`). Nothing has been sent.
    #[error("cannot connect: {0}")]
    Connect(#[source] io::Error),

    /// The connection failed once it was open, while the association was being established.
    #[error("association not established: {0}")]
    Io(#[source] io::Error),

    /// The peer closed the connection without a word.
    #[error("connection closed by the peer")]
    Closed,

    /// The peer has broken the protocol. The association has been aborted, or for a request that
    /// cannot be accepted rejected: [`ProtocolError`] says how.
    #[error("association not established: {0}")]
    Protocol(#[source] ProtocolError),

    /// Our request or answer announces no Maximum Length (`None`, "no maximum"). That would let
    /// the peer send PDUs of any length, which the association would have to hold, so it is
    /// refused. A requestor sends nothing then; an acceptor aborts the association.
    #[error("no maximum length announced, which would leave the PDUs received unbounded")]
    NoMaximumLength,

    /// Our request or answer cannot be sent. An acceptor aborts the association then.
    #[error("association request or answer cannot be sent: {0}")]
    Negotiation(#[source] NegotiationEncodeError),

    /// Our request or answer does not fit into a PDU. An acceptor aborts the association then.
    #[error("association request or answer cannot be sent: {0}")]
    Encode(#[source] EncodeError),

    /// Our [`max_pdu_len`](super::AssociationOptions::max_pdu_len) leaves no room for a fragment:
    /// nothing is sent or received then. Or the peer's Maximum Length does, and the association
    /// has been aborted.
    #[error("nothing can be sent on this association: {0}")]
    Fragment(#[source] FragmentError),

    /// The state machine has no action for what the driver asked of it. It is a fault of the
    /// library, not of the peer.
    #[error("association not established: {0}")]
    State(#[source] UnexpectedEvent),
}

/// Why an established association failed, or a call on it.
///
/// Unless it says otherwise, the association is over with it, and its connection closed: every
/// later call returns [`Ended`](Self::Ended).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AssociationError {
    /// The peer has aborted, with this A-ABORT PDU. [`receive`](super::Association::receive)
    /// gives that as [`Received::Aborted`](super::Received::Aborted) instead.
    #[error("association aborted by the peer: {0:?}")]
    Aborted(Abort),

    /// A timer has run out, and the association has been aborted.
    #[error("association aborted: {0}")]
    Timeout(Timer),

    /// The connection failed.
    #[error("connection failed: {0}")]
    Io(#[source] io::Error),

    /// The peer closed the connection without an A-ABORT PDU.
    #[error("connection closed by the peer")]
    Closed,

    /// The peer has broken the protocol, and the association has been aborted.
    #[error("association aborted: {0}")]
    Protocol(#[source] ProtocolError),

    /// The association is over: an earlier call has said why.
    #[error("the association has ended")]
    Ended,

    /// An earlier call was cancelled in the middle of sending a message, which can neither be
    /// finished nor taken back. The association has been aborted, as a service-user.
    #[error("a message was cut off by a cancelled call, the association has been aborted")]
    Broken,

    /// The presentation context of a message to send was not accepted. Nothing was sent, and the
    /// association goes on.
    #[error("presentation context {context_id} was not accepted")]
    ContextNotAccepted {
        /// The presentation context ID.
        context_id: u8,
    },

    /// The command set says that a data set follows and none is given, or the other way round.
    /// Nothing was sent, and the association goes on.
    #[error(
        "the command set says that {} data set follows, but {} is given",
        if *.follows { "a" } else { "no" },
        if *.follows { "none" } else { "one" }
    )]
    DataSetMismatch {
        /// Whether the command set says that a data set follows.
        follows: bool,
    },

    /// The command cannot be sent. Nothing was sent, and the association goes on.
    #[error("command cannot be sent: {0}")]
    Command(#[source] CommandEncodeError),

    /// The data set read from the source cannot be sent: it is empty or of odd length. Its
    /// command set has been sent, so the association has been aborted.
    #[error("data set cannot be sent, the association has been aborted: {0}")]
    Fragment(#[source] FragmentError),

    /// Reading the data set to send failed. The message is cut off, so the association has been
    /// aborted.
    #[error("reading the data set to send failed, the association has been aborted: {0}")]
    Source(#[source] io::Error),

    /// The state machine has no action for what the driver asked of it. It is a fault of the
    /// library, not of the peer.
    #[error("{0}")]
    State(#[source] UnexpectedEvent),
}

/// How the peer has broken the protocol. The association has been aborted with an A-ABORT PDU of
/// the service-provider, whose reason [`abort_reason`](PduError::abort_reason) of the fault
/// names, unless the variant says otherwise.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProtocolError {
    /// The bytes received are no PDU.
    #[error("{0}")]
    Pdu(#[source] PduError),

    /// An associate PDU that cannot be understood. A request is answered with
    /// [`NegotiationError::reply`]: an A-ASSOCIATE-RJ PDU or an A-ABORT PDU. On the acceptor's
    /// side, before an association exists, the abort is the service-user's, as PS3.8 Table 9-10
    /// has it (AA-1).
    #[error("{0}")]
    Negotiation(#[source] NegotiationError),

    /// The fragments of a message break the rules of PS3.8 Annex E.
    #[error("{0}")]
    Pdv(#[source] PdvError),

    /// A PDU that is not expected in this state: the reason is unexpected-PDU. Before an
    /// association exists, on the acceptor's side, the abort is the service-user's (AA-1).
    #[error("{pdu_type} PDU not expected in state {state}")]
    UnexpectedPdu {
        /// The type of the PDU.
        pdu_type: PduType,
        /// The state of the association when it arrived.
        state: State,
    },
}

impl AssociationError {
    /// A copy of the error, for the [server](crate::net::server)'s events: an [`io::Error`] is copied
    /// as its kind and message.
    pub(in crate::net) fn duplicate(&self) -> Self {
        let io = |error: &io::Error| io::Error::new(error.kind(), error.to_string());
        match self {
            Self::Aborted(abort) => Self::Aborted(*abort),
            Self::Timeout(timer) => Self::Timeout(*timer),
            Self::Io(error) => Self::Io(io(error)),
            Self::Closed => Self::Closed,
            Self::Protocol(error) => Self::Protocol(error.clone()),
            Self::Ended => Self::Ended,
            Self::Broken => Self::Broken,
            Self::ContextNotAccepted { context_id } => Self::ContextNotAccepted {
                context_id: *context_id,
            },
            Self::DataSetMismatch { follows } => Self::DataSetMismatch { follows: *follows },
            Self::Command(error) => Self::Command(*error),
            Self::Fragment(error) => Self::Fragment(*error),
            Self::Source(error) => Self::Source(io(error)),
            Self::State(error) => Self::State(*error),
        }
    }
}

impl AssociateError {
    /// The error of an association that failed while it was being established. Only some of the
    /// variants of [`AssociationError`] can come then.
    pub(super) fn establishing(error: AssociationError) -> Self {
        match error {
            AssociationError::Aborted(abort) => Self::Aborted(abort),
            AssociationError::Timeout(timer) => Self::Timeout(timer),
            AssociationError::Io(error) | AssociationError::Source(error) => Self::Io(error),
            AssociationError::Protocol(error) => Self::Protocol(error),
            AssociationError::Fragment(error) => Self::Fragment(error),
            AssociationError::State(error) => Self::State(error),
            AssociationError::Closed
            | AssociationError::Ended
            | AssociationError::Broken
            | AssociationError::ContextNotAccepted { .. }
            | AssociationError::DataSetMismatch { .. }
            | AssociationError::Command(_) => Self::Closed,
        }
    }
}
