//! What a server may cost: its limits and timeouts.

use std::time::Duration;

use crate::net::association::AssociationOptions;

/// The limits and timeouts of a [`Server`](super::Server).
///
/// They bound what untrusted peers can cost the server together: how many associations it holds
/// at once, and how many of them one peer, how long an association and the
/// [`Handler`](super::Handler)'s answer to a request may take, and how long a shutdown waits. What
/// each association may cost is in [`association`](Self::association).
///
/// With the defaults, a server holds at most about 180 MiB for its connections. Each of 32
/// associations holds about 2.9 MiB: the buffers of [`AssociationOptions`], about 1.2 MiB (a
/// received PDU of up to 1 MiB, a command set of up to 64 KiB, and a PDU to send of up to 128
/// KiB), and the request it keeps, at most 1.7 MiB (`424 + 176 × N + L` bytes for a request of
/// length `L` with `N` items and sub-items, see
/// [`PduLimits::max_associate_items`](crate::net::pdu::PduLimits::max_associate_items)). Each of 32
/// connections over the limit holds about 2.7 MiB until it is rejected: a request of up to
/// [`max_associate_len`](AssociationOptions::max_associate_len), 1 MiB, as it was received and as
/// it was read. Reading a request takes up to about 3.4 MiB more for a moment, while its lists
/// grow; that is done on a worker thread of the runtime, so at most as many requests as it has
/// threads are read at once. One peer can hold at most 8 of the associations, about 23 MiB.
///
/// # Examples
/// ```
/// use std::time::Duration;
///
/// use dcmkit::net::association::AssociationOptions;
/// use dcmkit::net::server::ServerOptions;
///
/// let options = ServerOptions::new()
///     .with_max_associations(100)
///     .with_association(AssociationOptions::new().with_artim_timeout(Duration::from_secs(10)));
/// assert_eq!(options.shutdown_deadline, Duration::from_secs(10));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ServerOptions {
    /// The options of each association. Default: [`AssociationOptions::new`].
    pub association: AssociationOptions,

    /// How many associations the server holds at once. Default: 32.
    ///
    /// A connection takes up one from the moment it is accepted: while the server waits for its
    /// request (at most for the [ARTIM timer](AssociationOptions::artim_timeout)), while the
    /// request is answered, and while the association lasts.
    ///
    /// A connection beyond the limit is not left hanging: its request is read, again at most for
    /// the ARTIM timer, and rejected as rejected-transient by the service-provider, with the
    /// reason local-limit-exceeded (PS3.8 §9.3.4). As many connections as this can wait for
    /// that rejection at once; one beyond those is closed at once, unread.
    ///
    /// With 0, every connection is closed at once, unread: none is rejected either.
    pub max_associations: usize,

    /// How many of the associations one peer may hold at once, counted by its IP address,
    /// whatever its port; 0 for no limit of its own. Default: 8.
    ///
    /// Counted as [`max_associations`](Self::max_associations) counts: a connection takes up one
    /// from the moment it is accepted until it ends. An IPv4 address that comes as an
    /// IPv4-mapped IPv6 address, to a server listening on both, counts as the IPv4 address. An
    /// IPv6 address counts by itself, the whole of it: a host with a prefix of its own, such as a
    /// /64, can come from many addresses, and is not held to this limit.
    ///
    /// A connection beyond it is treated as one beyond `max_associations`: its request is read, at
    /// most for the ARTIM timer, and rejected as rejected-transient by the service-provider, with
    /// the reason local-limit-exceeded (PS3.8 §9.3.4), among the connections that wait for that
    /// rejection; one beyond those is closed at once, unread. The connections that wait for the
    /// rejection do not count against the peer.
    ///
    /// Many hosts can share one address, behind a NAT gateway or a proxy, and then share its
    /// associations too: for such peers, raise it, or turn it off with 0. Unlike
    /// [`AssociationOptions::max_associate_items`], whose 0 refuses every association, 0 here
    /// means no limit.
    pub max_associations_per_peer: usize,

    /// How long an association may last, from when it is established; `None` for as long as it
    /// likes. Default: `None`.
    ///
    /// When the time is up, the server stops the [handler](super::Handler::serve) wherever it
    /// waits, aborts the association as the service-user (AA-1 of PS3.8 Table 9-9), gives the
    /// A-ABORT PDU a tenth of a second to go out, and closes the connection without waiting for
    /// the peer, as at the [`shutdown_deadline`](Self::shutdown_deadline). It tells
    /// [`EndReason::DurationExceeded`](super::EndReason::DurationExceeded).
    ///
    /// It counts from the establishment, not from the connection, as the time before is bounded
    /// already: by the [ARTIM timer](AssociationOptions::artim_timeout) while the request is
    /// awaited, and by the [`negotiation_timeout`](Self::negotiation_timeout) while it is
    /// answered. So a connection lasts at most their sum and this. A duration of zero aborts
    /// every association as soon as it is established: the handler is stopped where it first
    /// waits. A peer that keeps an association busy can hold it no
    /// longer than this, which the [idle timeout](AssociationOptions::idle_timeout) does not
    /// bound.
    pub max_association_duration: Option<Duration>,

    /// How long the [`Handler`](super::Handler) may take to [answer](super::Handler::answer) a
    /// request. When the time is up, the request is rejected as rejected-transient by the
    /// service-provider, with the reason temporary-congestion (PS3.8 §9.3.4). Default: 30
    /// seconds.
    ///
    /// PS3.8 Table 9-10 has no timer while a request waits for the answer of the application
    /// (State Sta3); the server bounds that wait itself, so that no request can be held open.
    pub negotiation_timeout: Duration,

    /// How long a shutdown takes at most: how long the server waits, once the shutdown future
    /// has completed, for the connections still open to end, whatever they wait for. Then the
    /// associations are aborted and every connection is closed, without waiting for the peers.
    /// Default: 10 seconds.
    ///
    /// [`Server::serve`](super::Server::serve) returns at most a little more than this after the
    /// shutdown future: an A-ABORT PDU is given a tenth of a second to go out.
    pub shutdown_deadline: Duration,
}

impl ServerOptions {
    /// The default [`max_associations`](Self::max_associations): 32.
    pub const DEFAULT_MAX_ASSOCIATIONS: usize = 32;

    /// The default [`max_associations_per_peer`](Self::max_associations_per_peer): 8.
    pub const DEFAULT_MAX_ASSOCIATIONS_PER_PEER: usize = 8;

    /// The default [`negotiation_timeout`](Self::negotiation_timeout): 30 seconds.
    pub const DEFAULT_NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(30);

    /// The default [`shutdown_deadline`](Self::shutdown_deadline): 10 seconds.
    pub const DEFAULT_SHUTDOWN_DEADLINE: Duration = Duration::from_secs(10);

    /// The defaults, usable in a `const` context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            association: AssociationOptions::new(),
            max_associations: Self::DEFAULT_MAX_ASSOCIATIONS,
            max_associations_per_peer: Self::DEFAULT_MAX_ASSOCIATIONS_PER_PEER,
            max_association_duration: None,
            negotiation_timeout: Self::DEFAULT_NEGOTIATION_TIMEOUT,
            shutdown_deadline: Self::DEFAULT_SHUTDOWN_DEADLINE,
        }
    }

    /// These options with `association`.
    #[must_use]
    pub const fn with_association(mut self, association: AssociationOptions) -> Self {
        self.association = association;
        self
    }

    /// These options with `max_associations`.
    #[must_use]
    pub const fn with_max_associations(mut self, max_associations: usize) -> Self {
        self.max_associations = max_associations;
        self
    }

    /// These options with `max_associations_per_peer`.
    #[must_use]
    pub const fn with_max_associations_per_peer(
        mut self,
        max_associations_per_peer: usize,
    ) -> Self {
        self.max_associations_per_peer = max_associations_per_peer;
        self
    }

    /// These options with `max_association_duration`.
    #[must_use]
    pub const fn with_max_association_duration(
        mut self,
        max_association_duration: Option<Duration>,
    ) -> Self {
        self.max_association_duration = max_association_duration;
        self
    }

    /// These options with `negotiation_timeout`.
    #[must_use]
    pub const fn with_negotiation_timeout(mut self, negotiation_timeout: Duration) -> Self {
        self.negotiation_timeout = negotiation_timeout;
        self
    }

    /// These options with `shutdown_deadline`.
    #[must_use]
    pub const fn with_shutdown_deadline(mut self, shutdown_deadline: Duration) -> Self {
        self.shutdown_deadline = shutdown_deadline;
        self
    }
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self::new()
    }
}
