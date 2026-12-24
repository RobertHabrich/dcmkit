//! The Protocol Data Units of the DICOM Upper Layer (PS3.8 §9.3), to and from bytes.
//!
//! [`decode`] reads one PDU from the front of a buffer the caller owns, or says how many bytes
//! are missing. It keeps no state, so the bytes may arrive in any pieces. [`encode`] appends a
//! PDU to a buffer. Neither does any I/O.
//!
//! ```
//! use dcmkit::net::pdu::{self, Decoded, PData, Pdu, PduLimits, RawPdv};
//!
//! let mut sent = Vec::new();
//! let pdv = RawPdv { context_id: 1, data: b"\x03command" };
//! pdu::encode(&Pdu::PData(PData { pdvs: vec![pdv] }), &mut sent)?;
//! pdu::encode(&Pdu::ReleaseRq, &mut sent)?;
//!
//! let limits = PduLimits::new();
//! let (mut received, mut seen) = (Vec::new(), 0);
//! // What a socket would deliver, in pieces.
//! for piece in sent.chunks(5) {
//!     received.extend_from_slice(piece);
//!     // Handle every PDU that is complete, then drop its bytes.
//!     while let Decoded::Pdu { pdu, len } = pdu::decode(&received, &limits)? {
//!         match pdu {
//!             Pdu::PData(data) => assert_eq!(data.pdvs, [pdv]),
//!             other => assert_eq!(other, Pdu::ReleaseRq),
//!         }
//!         seen += 1;
//!         received.drain(..len);
//!     }
//! }
//! assert_eq!((seen, received.len()), (2, 0));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is checked
//!
//! Decoding checks the structure: the PDU type, the lengths, and that every item lies within its
//! PDU. A fault is a [`PduError`], which names the reason for the A-ABORT that answers it. It is
//! not recoverable: where the next PDU starts is not known, so the connection is of no further
//! use.
//!
//! The content is the caller's to judge, and is given as received. Protocol-version, the
//! application entity titles and the presentation context IDs can be wrong in a well-formed PDU,
//! where the answer may be an A-ASSOCIATE-RJ rather than an abort. Reserved fields are sent as the
//! standard says, and not tested when received.
//!
//! The variable items of the associate PDUs are [`RawItem`]s, whatever their type. PS3.8 §9.3.1
//! has items of unrecognized types ignored and skipped: that is for the reader of the items,
//! who knows which types there are. Here an unrecognized type is no error, and the item stays
//! available for diagnostics.

mod codes;
mod decode;
mod encode;
mod error;
mod limits;

use std::fmt;

pub use codes::{
    Abort, AbortReason, AcseRejectReason, PresentationRejectReason, RejectResult, RejectSource,
    UserRejectReason,
};
pub use decode::{Decoded, decode};
#[cfg(feature = "tokio")]
pub(in crate::net) use decode::{InPlace, decode_in_place};
pub use encode::encode;
pub use error::{EncodeError, PduError};
pub use limits::PduLimits;

/// The Protocol-version an associate PDU carries: version 1, "identified with bit 0 set" (PS3.8
/// §9.3.2 and §9.3.3). It is the only version there is.
///
/// Each bit stands for a version, and a receiver shall only test bit 0:
/// `version & PROTOCOL_VERSION != 0`.
pub const PROTOCOL_VERSION: u16 = 1;

/// The bytes of PDU-type, the reserved byte and PDU-length, which start every PDU.
const HEADER_LEN: usize = 6;

/// The bytes of Protocol-version and the fixed fields after it, which the variable items of an
/// associate PDU follow (bytes 7 to 74, PS3.8 §9.3.2 and §9.3.3).
const ASSOCIATE_FIXED_LEN: u32 = 68;

/// The PDU-length of the PDUs that have no variable field (PS3.8 §9.3.4 and §9.3.6 to §9.3.8).
const SHORT_PDU_LEN: u32 = 4;

/// The type of a PDU (PS3.8 §9.3.2 to §9.3.8). Displayed by its name in the standard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "PS3.8 §9.3.1 has seven PDUs")]
pub enum PduType {
    /// A-ASSOCIATE-RQ, 01H.
    AssociateRq,
    /// A-ASSOCIATE-AC, 02H.
    AssociateAc,
    /// A-ASSOCIATE-RJ, 03H.
    AssociateRj,
    /// P-DATA-TF, 04H.
    PData,
    /// A-RELEASE-RQ, 05H.
    ReleaseRq,
    /// A-RELEASE-RP, 06H.
    ReleaseRp,
    /// A-ABORT, 07H.
    Abort,
}

impl PduType {
    /// The type with this PDU-type code, or `None` if the standard defines none.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0x01 => Self::AssociateRq,
            0x02 => Self::AssociateAc,
            0x03 => Self::AssociateRj,
            0x04 => Self::PData,
            0x05 => Self::ReleaseRq,
            0x06 => Self::ReleaseRp,
            0x07 => Self::Abort,
            _ => return None,
        })
    }

    /// The PDU-type code, byte 1 of the PDU.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::AssociateRq => 0x01,
            Self::AssociateAc => 0x02,
            Self::AssociateRj => 0x03,
            Self::PData => 0x04,
            Self::ReleaseRq => 0x05,
            Self::ReleaseRp => 0x06,
            Self::Abort => 0x07,
        }
    }
}

impl fmt::Display for PduType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AssociateRq => "A-ASSOCIATE-RQ",
            Self::AssociateAc => "A-ASSOCIATE-AC",
            Self::AssociateRj => "A-ASSOCIATE-RJ",
            Self::PData => "P-DATA-TF",
            Self::ReleaseRq => "A-RELEASE-RQ",
            Self::ReleaseRp => "A-RELEASE-RP",
            Self::Abort => "A-ABORT",
        })
    }
}

/// A PDU of the DICOM Upper Layer. The standard has these seven (PS3.8 §9.3.1).
///
/// The fragments of a P-DATA-TF PDU borrow from the buffer they were decoded from. The other
/// PDUs borrow nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "PS3.8 §9.3.1 has seven PDUs")]
pub enum Pdu<'a> {
    /// A-ASSOCIATE-RQ: a request for an association.
    AssociateRq(AssociateRq),
    /// A-ASSOCIATE-AC: the request is accepted.
    AssociateAc(AssociateAc),
    /// A-ASSOCIATE-RJ: the request is rejected.
    AssociateRj(AssociateRj),
    /// P-DATA-TF: fragments of messages.
    PData(PData<'a>),
    /// A-RELEASE-RQ: a request to end the association in order.
    ReleaseRq,
    /// A-RELEASE-RP: the answer to [`ReleaseRq`](Self::ReleaseRq).
    ReleaseRp,
    /// A-ABORT: the association ends at once.
    Abort(Abort),
}

impl Pdu<'_> {
    /// The type of this PDU.
    #[must_use]
    pub const fn pdu_type(&self) -> PduType {
        match self {
            Self::AssociateRq(_) => PduType::AssociateRq,
            Self::AssociateAc(_) => PduType::AssociateAc,
            Self::AssociateRj(_) => PduType::AssociateRj,
            Self::PData(_) => PduType::PData,
            Self::ReleaseRq => PduType::ReleaseRq,
            Self::ReleaseRp => PduType::ReleaseRp,
            Self::Abort(_) => PduType::Abort,
        }
    }
}

/// An A-ASSOCIATE-RQ PDU (PS3.8 §9.3.2).
///
/// A decoded request also keeps its reserved bytes 43 to 74, because the answer returns them
/// ([`AssociateAc::answering`]). They count in a comparison with `==`, but are never sent:
/// [`encode`] writes the zeros the standard prescribes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociateRq {
    /// The versions of the protocol the requestor supports, one per bit: see
    /// [`PROTOCOL_VERSION`].
    pub protocol_version: u16,
    /// The title of the application entity the request is for: 16 characters, padded with
    /// spaces. Kept as received, whether or not it is a valid title.
    pub called_ae_title: [u8; 16],
    /// The title of the requesting application entity, in the same form.
    pub calling_ae_title: [u8; 16],
    /// The variable items, in the order they are sent.
    pub items: Vec<RawItem>,
    /// Bytes 43 to 74 as received.
    reserved: [u8; 32],
}

impl AssociateRq {
    /// A request with [`PROTOCOL_VERSION`]. The caller pads the titles to 16 characters.
    #[must_use]
    pub const fn new(
        called_ae_title: [u8; 16],
        calling_ae_title: [u8; 16],
        items: Vec<RawItem>,
    ) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            called_ae_title,
            calling_ae_title,
            items,
            reserved: [0; 32],
        }
    }
}

/// An A-ASSOCIATE-AC PDU (PS3.8 §9.3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociateAc {
    /// The versions of the protocol the acceptor supports, one per bit: see
    /// [`PROTOCOL_VERSION`].
    pub protocol_version: u16,
    /// The variable items, in the order they are sent.
    pub items: Vec<RawItem>,
    /// Bytes 11 to 74.
    echoed: [u8; 64],
}

impl AssociateAc {
    /// The acceptance of `request` with `items`, and with [`PROTOCOL_VERSION`].
    ///
    /// Bytes 11 to 74 are those of the request, as PS3.8 §9.3.3 demands: both titles and the 32
    /// reserved bytes, exactly as they were received.
    #[must_use]
    pub fn answering(request: &AssociateRq, items: Vec<RawItem>) -> Self {
        let mut echoed = [0; 64];
        let (called, rest) = echoed.split_at_mut(16);
        let (calling, reserved) = rest.split_at_mut(16);
        called.copy_from_slice(&request.called_ae_title);
        calling.copy_from_slice(&request.calling_ae_title);
        reserved.copy_from_slice(&request.reserved);
        Self {
            protocol_version: PROTOCOL_VERSION,
            items,
            echoed,
        }
    }

    /// Bytes 11 to 74, which should be those of the request. They are for diagnostics only:
    /// PS3.8 §9.3.3 has them not tested when received.
    #[must_use]
    pub const fn echoed(&self) -> &[u8; 64] {
        &self.echoed
    }
}

/// An A-ASSOCIATE-RJ PDU (PS3.8 §9.3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the PDU has a Result, and a Source with its Reason/Diag. (PS3.8 §9.3.4)"
)]
pub struct AssociateRj {
    /// Whether the rejection is permanent.
    pub result: RejectResult,
    /// Who rejected the request, and why.
    pub source: RejectSource,
}

/// A P-DATA-TF PDU (PS3.8 §9.3.5).
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the PDU has a list of these items and nothing else (PS3.8 §9.3.5)"
)]
pub struct PData<'a> {
    /// The Presentation Data Value Items, in order. A decoded PDU has at least one, and
    /// [`encode`] demands it.
    pub pdvs: Vec<RawPdv<'a>>,
}

/// A Presentation Data Value Item (PS3.8 §9.3.5.1) of a P-DATA-TF PDU, its content not looked at.
///
/// Its `Debug` output shows only the length of the data, which may be patient data.
#[derive(Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the item has a presentation context ID and a value (PS3.8 §9.3.5.1)"
)]
pub struct RawPdv<'a> {
    /// The presentation context of the data, as received: conformant IDs are odd.
    pub context_id: u8,
    /// The Presentation-data-value: the message control header and a fragment of a message
    /// (PS3.8 Annex E). It may be empty here, though a conformant one has at least the header.
    pub data: &'a [u8],
}

impl fmt::Debug for RawPdv<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawPdv")
            .field("context_id", &self.context_id)
            .field("data", &format_args!("{} bytes", self.data.len()))
            .finish()
    }
}

/// A variable item of an associate PDU (PS3.8 §9.3.2 and §9.3.3), its content not looked at.
///
/// Its `Debug` output shows only the length of the value: the User Information item may hold a
/// password (PS3.7 Annex D.3.3.7).
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "every item has a type, a length and a value (PS3.8 §9.3.2)"
)]
pub struct RawItem {
    /// The Item-type, which may be one the standard does not define.
    pub item_type: u8,
    /// The bytes after Item-length, at most 65535.
    pub value: Vec<u8>,
}

impl fmt::Debug for RawItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawItem")
            .field("item_type", &format_args!("{:#04X}", self.item_type))
            .field("value", &format_args!("{} bytes", self.value.len()))
            .finish()
    }
}
