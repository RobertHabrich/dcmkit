//! What a peer may claim.

/// Bounds on the PDUs [`decode`](crate::pdu::decode) accepts, so that a hostile peer cannot make
/// the caller collect gigabytes (REQ-NET-0001).
///
/// Both compare with the PDU-length field, which does not count the 6 bytes up to its own end.
/// They are checked as soon as that field has arrived, and a PDU of exactly the limit is
/// accepted. The other PDUs need no limit: their PDU-length is always 4.
///
/// # Examples
/// ```
/// use dcmkit_net::pdu::PduLimits;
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
    /// Their items are copied once the whole PDU has been received. For a PDU full of empty items
    /// that takes up to about 24 times its length while decoding.
    /// Default: [`PduLimits::DEFAULT_MAX_ASSOCIATE_LEN`].
    pub max_associate_len: u32,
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

    /// The default [`max_data_len`](PduLimits::max_data_len): 1 MiB.
    pub const DEFAULT_MAX_DATA_LEN: u32 = 1024 * 1024;

    /// The defaults, usable in a `const` context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_associate_len: Self::DEFAULT_MAX_ASSOCIATE_LEN,
            max_data_len: Self::DEFAULT_MAX_DATA_LEN,
        }
    }

    /// These limits with `max_associate_len` as the longest associate PDU.
    #[must_use]
    pub const fn with_max_associate_len(mut self, max_associate_len: u32) -> Self {
        self.max_associate_len = max_associate_len;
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
