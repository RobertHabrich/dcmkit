//! Messages as fragments in P-DATA-TF PDUs, and back (PS3.8 Annex E).
//!
//! Empty so far: [`pdu`](crate::pdu) gives the fragments as [`RawPdv`](crate::pdu::RawPdv)s,
//! their message control header still part of the data.

// Deferred (#557): fragmentation within the peer's Maximum Length, and reassembly.
