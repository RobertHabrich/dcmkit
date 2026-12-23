//! What a peer may claim.

/// Bounds on the PDUs [`decode`](crate::net::pdu::decode) accepts, so that a hostile peer cannot make
/// the caller collect gigabytes (REQ-NET-0001).
///
/// The lengths compare with the PDU-length field, which does not count the 6 bytes up to its own
/// end. They are checked as soon as that field has arrived, and a PDU of exactly the limit is
/// accepted. The other PDUs need no limit: their PDU-length is always 4.
///
/// What an associate PDU costs is bounded by its length and by the number of its items and
/// sub-items, [`max_associate_items`](Self::max_associate_items): see there for the formula.
///
/// # Examples
/// ```
/// use dcmkit::net::pdu::PduLimits;
///
/// // 16 KiB announced to the peer as Maximum Length.
/// let limits = PduLimits::new().with_max_data_len(16 * 1024);
/// assert_eq!(limits.max_associate_len, PduLimits::DEFAULT_MAX_ASSOCIATE_LEN);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PduLimits {
    /// The longest A-ASSOCIATE-RQ or A-ASSOCIATE-AC PDU. The standard names no maximum for them.
    ///
    /// Their items are copied once the whole PDU has been received, after their number has been
    /// checked against [`max_associate_items`](Self::max_associate_items).
    /// Default: [`PduLimits::DEFAULT_MAX_ASSOCIATE_LEN`].
    pub max_associate_len: u32,
    /// The most items and sub-items an A-ASSOCIATE-RQ or A-ASSOCIATE-AC PDU may have. The
    /// standard names no maximum for them.
    ///
    /// Counted are the items of the PDU (PS3.8 §9.3.2 and §9.3.3), whatever their type; the
    /// sub-items of its presentation contexts (PS3.8 §9.3.2.2 and §9.3.3.2) and of its User
    /// Information item (PS3.8 §9.3.2.3); and in a request the Related-general-sop-class-uids of
    /// each SOP Class Common Extended Negotiation (PS3.7 Annex D.3.3.6), each of which is kept as
    /// one name. They are counted before anything of the PDU is copied: a PDU with more is
    /// refused with [`PduError::TooManyItems`](crate::net::pdu::PduError::TooManyItems), and costs
    /// nothing.
    ///
    /// Each of them becomes at most one value of at most 176 bytes in the request or the
    /// acceptance it is read into (a SOP Class Common Extended Negotiation, the largest), plus the
    /// bytes it copies from the PDU, which are never more than the PDU has. So what is kept of an
    /// associate PDU of length `L` with `N` items is at most `424 + 176 × N + L` bytes, besides
    /// the allocator's own overhead: 1.7 MiB with the defaults. While it is read, its lists grow
    /// to their size, which takes at most about three times as much, besides the PDU itself: 5
    /// MiB with the defaults.
    ///
    /// A limit of 0 allows no item at all, and so no association: it is no "no limit".
    /// Default: [`PduLimits::DEFAULT_MAX_ASSOCIATE_ITEMS`].
    pub max_associate_items: u32,
    /// The longest P-DATA-TF PDU: the Maximum Length announced to the peer, which its PDU-length
    /// shall never exceed (PS3.8 Annex D.1).
    ///
    /// An announced 0 means "no maximum", but a limit of 0 allows nothing: who announces 0
    /// decides here what to accept, up to `u32::MAX`.
    ///
    /// The data is borrowed, but the list of the presentation data values is allocated once the
    /// whole PDU has been received. For a PDU full of the shortest ones it takes up to about 15
    /// times the PDU's length while decoding.
    /// Default: [`PduLimits::DEFAULT_MAX_DATA_LEN`].
    pub max_data_len: u32,
}

impl PduLimits {
    /// The default [`max_associate_len`](PduLimits::max_associate_len): 1 MiB. A request with all
    /// 128 presentation contexts, each with 60 transfer syntaxes of 64 characters, takes about
    /// half of it.
    pub const DEFAULT_MAX_ASSOCIATE_LEN: u32 = 1024 * 1024;

    /// The default [`max_associate_items`](PduLimits::max_associate_items): 4096. A request with
    /// all 128 presentation contexts, each with 29 transfer syntaxes, and a User Information item
    /// with a Maximum Length, an Implementation Class UID and an Implementation Version Name has
    /// 3973. A PDU of 1 MiB made of empty items could have more than 260,000.
    pub const DEFAULT_MAX_ASSOCIATE_ITEMS: u32 = 4096;

    /// The default [`max_data_len`](PduLimits::max_data_len): 1 MiB.
    pub const DEFAULT_MAX_DATA_LEN: u32 = 1024 * 1024;

    /// The defaults, usable in a `const` context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_associate_len: Self::DEFAULT_MAX_ASSOCIATE_LEN,
            max_associate_items: Self::DEFAULT_MAX_ASSOCIATE_ITEMS,
            max_data_len: Self::DEFAULT_MAX_DATA_LEN,
        }
    }

    /// These limits with `max_associate_len` as the longest associate PDU.
    #[must_use]
    pub const fn with_max_associate_len(mut self, max_associate_len: u32) -> Self {
        self.max_associate_len = max_associate_len;
        self
    }

    /// These limits with `max_associate_items` as the most items and sub-items of an associate
    /// PDU.
    #[must_use]
    pub const fn with_max_associate_items(mut self, max_associate_items: u32) -> Self {
        self.max_associate_items = max_associate_items;
        self
    }

    /// These limits with `max_data_len` as the longest P-DATA-TF PDU.
    #[must_use]
    pub const fn with_max_data_len(mut self, max_data_len: u32) -> Self {
        self.max_data_len = max_data_len;
        self
    }
}

impl Default for PduLimits {
    fn default() -> Self {
        Self::new()
    }
}
