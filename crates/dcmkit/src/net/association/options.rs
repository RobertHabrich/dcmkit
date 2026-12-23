//! What an association may cost: its timeouts and limits.

use std::fmt;
use std::time::Duration;

use crate::net::pdu::PduLimits;
use crate::net::pdv::{Fragmenter, Reassembler};

/// The timeouts and limits of an association, on either side of it.
///
/// They bound what an untrusted peer can cost: how long it can keep the association waiting, and
/// how much memory it can make it hold. Whatever the size of a data set, an association holds one
/// received PDU (at most the Maximum Length it announces, 1 MiB by default), one command set (at
/// most [`max_command_len`](Self::max_command_len)) and one PDU to send (at most
/// [`max_pdu_len`](Self::max_pdu_len)).
///
/// It also keeps the request and the acceptance, for [`proposal`](super::Association::proposal)
/// and [`acceptance`](super::Association::acceptance). What is kept of a received associate PDU
/// of length `L` with `N` items and sub-items is at most `424 + 176 × N + L` bytes (see
/// [`PduLimits::max_associate_items`]): with the defaults, 1 MiB and 4096, at most 1.7 MiB.
/// Reading it takes up to about three times that for a moment, besides the PDU, which stays in
/// the receive buffer while the request is answered. Once
/// the association is established, the receive buffer is cut down to what the next PDUs may
/// need: the Maximum Length announced to the peer and the 6-byte header of a PDU, and 16 KiB at
/// least. It grows beyond that again only for an associate PDU, of up to
/// [`max_associate_len`](Self::max_associate_len), which ends the association.
///
/// The longest P-DATA-TF PDU it receives is not set here: it is the Maximum Length announced to
/// the peer, in the [`AssociationRequest`](crate::net::negotiation::AssociationRequest) or the
/// [`AssociationAccept`](crate::net::negotiation::AssociationAccept), so that the two cannot
/// differ.
///
/// # Examples
/// ```
/// use std::time::Duration;
///
/// use dcmkit::net::association::AssociationOptions;
///
/// let options = AssociationOptions::new()
///     .with_artim_timeout(Duration::from_secs(10))
///     .with_idle_timeout(Some(Duration::from_secs(300)));
/// assert_eq!(options.connect_timeout, Some(Duration::from_secs(30)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AssociationOptions {
    /// How long [`Association::connect`](super::Association::connect) waits for the TCP
    /// connection, `None` for as long as the operating system does. Default: 30 seconds.
    pub connect_timeout: Option<Duration>,

    /// The ARTIM timer (PS3.8 §9.1.5): how long an acceptor waits for the A-ASSOCIATE-RQ PDU,
    /// and either side for the peer to close the connection once the association is over.
    /// Default: 30 seconds.
    ///
    /// The requestor waits as long for the A-ASSOCIATE-AC or A-ASSOCIATE-RJ PDU, and for the
    /// A-RELEASE-RP PDU, and aborts the association when the time is up. The standard gives these
    /// waits no timer; this is a choice of the library, so that no peer can hold them open.
    pub artim_timeout: Duration,

    /// How long the association may wait for the peer while it is established: without a part of
    /// a message received, and without a byte of what it sends taken by the peer. When the time
    /// is up it is aborted. `None` waits for ever. Default: 60 seconds.
    ///
    /// The time runs only while the association waits for the peer, not while the application
    /// takes its time between two calls. A peer cannot keep the association alive with empty
    /// fragments: they are no part of a message.
    ///
    /// [`receive_while_busy`](super::Association::receive_while_busy) is exempt while it waits
    /// for the peer to send: for a side that performs an operation and only listens for a
    /// C-CANCEL meanwhile, the peer has nothing to answer. What that call has to write is still
    /// bounded.
    pub idle_timeout: Option<Duration>,

    /// The longest A-ASSOCIATE-RQ or A-ASSOCIATE-AC PDU received. Default:
    /// [`PduLimits::DEFAULT_MAX_ASSOCIATE_LEN`], 1 MiB.
    pub max_associate_len: u32,

    /// The most items and sub-items of an A-ASSOCIATE-RQ or A-ASSOCIATE-AC PDU received, as
    /// [`PduLimits::max_associate_items`] counts them. A PDU with more aborts the association
    /// as one longer than [`max_associate_len`](Self::max_associate_len) does. Default:
    /// [`PduLimits::DEFAULT_MAX_ASSOCIATE_ITEMS`], 4096.
    ///
    /// 0 is no exception: it refuses every associate PDU that has an item, and so every
    /// association.
    pub max_associate_items: u32,

    /// The longest command set received, in bytes. Default:
    /// [`Reassembler::DEFAULT_MAX_COMMAND_LEN`], 64 KiB.
    pub max_command_len: u32,

    /// The longest P-DATA-TF PDU sent, as its PDU-length counts, if the peer allows that much.
    /// At least 8. Default: [`Fragmenter::DEFAULT_MAX_PDU_LEN`], 128 KiB.
    pub max_pdu_len: u32,
}

impl AssociationOptions {
    /// The default [`connect_timeout`](Self::connect_timeout): 30 seconds.
    pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

    /// The default [`artim_timeout`](Self::artim_timeout): 30 seconds.
    pub const DEFAULT_ARTIM_TIMEOUT: Duration = Duration::from_secs(30);

    /// The default [`idle_timeout`](Self::idle_timeout): 60 seconds.
    pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_mins(1);

    /// The defaults, usable in a `const` context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            connect_timeout: Some(Self::DEFAULT_CONNECT_TIMEOUT),
            artim_timeout: Self::DEFAULT_ARTIM_TIMEOUT,
            idle_timeout: Some(Self::DEFAULT_IDLE_TIMEOUT),
            max_associate_len: PduLimits::DEFAULT_MAX_ASSOCIATE_LEN,
            max_associate_items: PduLimits::DEFAULT_MAX_ASSOCIATE_ITEMS,
            max_command_len: Reassembler::DEFAULT_MAX_COMMAND_LEN,
            max_pdu_len: Fragmenter::DEFAULT_MAX_PDU_LEN,
        }
    }

    /// These options with `connect_timeout`.
    #[must_use]
    pub const fn with_connect_timeout(mut self, connect_timeout: Option<Duration>) -> Self {
        self.connect_timeout = connect_timeout;
        self
    }

    /// These options with `artim_timeout`.
    #[must_use]
    pub const fn with_artim_timeout(mut self, artim_timeout: Duration) -> Self {
        self.artim_timeout = artim_timeout;
        self
    }

    /// These options with `idle_timeout`.
    #[must_use]
    pub const fn with_idle_timeout(mut self, idle_timeout: Option<Duration>) -> Self {
        self.idle_timeout = idle_timeout;
        self
    }

    /// These options with `max_associate_len`.
    #[must_use]
    pub const fn with_max_associate_len(mut self, max_associate_len: u32) -> Self {
        self.max_associate_len = max_associate_len;
        self
    }

    /// These options with `max_associate_items`.
    #[must_use]
    pub const fn with_max_associate_items(mut self, max_associate_items: u32) -> Self {
        self.max_associate_items = max_associate_items;
        self
    }

    /// These options with `max_command_len`.
    #[must_use]
    pub const fn with_max_command_len(mut self, max_command_len: u32) -> Self {
        self.max_command_len = max_command_len;
        self
    }

    /// These options with `max_pdu_len`.
    #[must_use]
    pub const fn with_max_pdu_len(mut self, max_pdu_len: u32) -> Self {
        self.max_pdu_len = max_pdu_len;
        self
    }
}

impl Default for AssociationOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// A timer of [`AssociationOptions`] that has run out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Timer {
    /// [`connect_timeout`](AssociationOptions::connect_timeout).
    Connect,
    /// [`artim_timeout`](AssociationOptions::artim_timeout): the ARTIM timer, or one of the waits
    /// of the requestor that last as long.
    Artim,
    /// [`idle_timeout`](AssociationOptions::idle_timeout).
    Idle,
}

impl fmt::Display for Timer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Connect => "connect timeout",
            Self::Artim => "ARTIM timeout",
            Self::Idle => "idle timeout",
        })
    }
}
