//! What happens on a server, for its log.

use std::io;
use std::net::SocketAddr;

use crate::net::association::{AssociateError, AssociationError};
use crate::net::negotiation::AeTitle;
use crate::net::pdu::{Abort, AssociateRj};

/// What has happened on a [`Server`](super::Server), as [`Handler::event`](super::Handler::event)
/// is told.
///
/// Every connection the server accepts gets a number, `connection`: 1, 2, 3 and so on, in the
/// order they are accepted. It ends with one of [`Rejected`](Self::Rejected),
/// [`Ended`](Self::Ended) or [`ConnectionFailed`](Self::ConnectionFailed); an association that
/// ends [`Opened`](Self::Opened) first.
#[derive(Debug)]
#[non_exhaustive]
pub enum ServerEvent {
    /// An association has been accepted, and the handler serves it.
    #[non_exhaustive]
    Opened {
        /// The number of the connection.
        connection: u64,
        /// The peer's address.
        peer: SocketAddr,
        /// The peer's AE title.
        calling_ae_title: AeTitle,
        /// The AE title the peer called.
        called_ae_title: AeTitle,
    },

    /// A request has been rejected, or a connection closed without an answer.
    #[non_exhaustive]
    Rejected {
        /// The number of the connection.
        connection: u64,
        /// The peer's address.
        peer: SocketAddr,
        /// Why.
        reason: RejectReason,
    },

    /// An association has ended.
    #[non_exhaustive]
    Ended {
        /// The number of the connection.
        connection: u64,
        /// The peer's address.
        peer: SocketAddr,
        /// How.
        reason: EndReason,
    },

    /// A connection has ended without an association: no request came in time, the request
    /// could not be understood, or the answer could not be sent.
    #[non_exhaustive]
    ConnectionFailed {
        /// The number of the connection.
        connection: u64,
        /// The peer's address.
        peer: SocketAddr,
        /// What went wrong.
        error: AssociateError,
    },

    /// A connection could not be accepted. The server goes on accepting: at once after an error
    /// of the one connection, which its peer can cause (aborted, reset, refused, or interrupted);
    /// after a pause of a tenth of a second after the others, such as too many open files, which
    /// are of the server's own resources and tend to last a little.
    #[non_exhaustive]
    AcceptFailed {
        /// What went wrong.
        error: io::Error,
    },
}

/// Why a request was rejected, in a [`ServerEvent::Rejected`].
///
/// The server's own rejections are rejected-transient: the same request may be accepted later
/// (PS3.8 §9.3.4). A rejection still going out at the
/// [`shutdown_deadline`](super::ServerOptions::shutdown_deadline) is cut off there, and the
/// connection closed: it is told with its reason all the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RejectReason {
    /// The server holds as many associations as it may
    /// ([`max_associations`](super::ServerOptions::max_associations)). Rejected by the
    /// service-provider (Presentation related function), with the reason local-limit-exceeded.
    LimitExceeded,
    /// The peer holds as many associations as one peer may
    /// ([`max_associations_per_peer`](super::ServerOptions::max_associations_per_peer)).
    /// Rejected by the service-provider (Presentation related function), with the reason
    /// local-limit-exceeded.
    PeerLimitExceeded,
    /// The server, or the peer, holds as many associations as it may, and as many connections
    /// wait for that rejection: the connection was closed at once, unread.
    Overloaded,
    /// The [handler](super::Handler::answer) has rejected it, with this A-ASSOCIATE-RJ PDU.
    Handler(AssociateRj),
    /// The handler did not answer within the
    /// [`negotiation_timeout`](super::ServerOptions::negotiation_timeout). Rejected by the
    /// service-provider (Presentation related function), with the reason temporary-congestion.
    NegotiationTimeout,
    /// The server is shutting down. Rejected by the service-provider (Presentation related
    /// function), with the reason temporary-congestion; or, if no request had come, or the
    /// acceptance had not gone out, by the
    /// [`shutdown_deadline`](super::ServerOptions::shutdown_deadline), the connection was closed.
    ShuttingDown,
    /// The handler panicked while it answered. Rejected by the service-user, with no reason
    /// given. Or the task of the connection panicked elsewhere before an association was opened,
    /// such as in a [`Drop`] of the handler's: the connection was closed then.
    Panicked,
}

/// How an association ended, in a [`ServerEvent::Ended`].
#[derive(Debug)]
#[non_exhaustive]
pub enum EndReason {
    /// The handler returned, and the server released the association.
    Released,
    /// The peer released the association.
    PeerReleased,
    /// The peer aborted the association, with this A-ABORT PDU.
    PeerAborted(Abort),
    /// The handler aborted the association, as the service-user, with
    /// [`Association::abort_in_place`](crate::net::association::Association::abort_in_place): the
    /// server made no release after it returned.
    Aborted,
    /// The association failed: the error the call that found it out returned, or the release
    /// of the server after the handler returned. An [`io::Error`] the handler was given is
    /// copied here as its kind and message.
    Failed(AssociationError),
    /// The handler panicked, and the server aborted the association, as the service-user. Or the
    /// task of the connection panicked elsewhere, such as in a [`Drop`] of the handler's: the
    /// connection was closed then, without an A-ABORT PDU.
    Panicked,
    /// The association lasted as long as it may
    /// ([`max_association_duration`](super::ServerOptions::max_association_duration)): the server
    /// stopped the handler, aborted the association as the service-user, and closed the
    /// connection without waiting for the peer.
    DurationExceeded,
    /// The association was still open at the
    /// [`shutdown_deadline`](super::ServerOptions::shutdown_deadline), or its release had not
    /// been answered: the server stopped the handler, aborted the association as the
    /// service-user, and closed the connection without waiting for the peer.
    ShutDown,
}
