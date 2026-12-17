//! What a server may cost: its limits and timeouts.

use std::time::Duration;

use crate::association::AssociationOptions;

/// The limits and timeouts of a [`Server`](super::Server).
///
/// They bound what untrusted peers can cost the server together: how many associations it holds
/// at once, how long the [`Handler`](super::Handler) may take to answer a request, and how long a
/// shutdown waits. What each association may cost is in [`association`](Self::association).
///
/// With the defaults, a server takes at most about 72 MiB of buffers: 32 associations, each with
/// the buffers of [`AssociationOptions`], about 1.2 MiB (a received PDU of up to 1 MiB, a command
/// set of up to 64 KiB, and a PDU to send of up to 128 KiB), and 32 connections over the limit,
/// each reading a request of up to [`max_associate_len`](AssociationOptions::max_associate_len),
/// 1 MiB.
///
/// # Examples
/// ```
/// use std::time::Duration;
///
/// use dcmkit_net::association::AssociationOptions;
/// use dcmkit_net::server::ServerOptions;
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
