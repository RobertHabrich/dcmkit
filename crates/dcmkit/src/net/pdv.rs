//! Messages as fragments in P-DATA-TF PDUs, and back (PS3.8 Annex E).
//!
//! A DIMSE message is a command set, and for some messages a data set after it (PS3.7 §6.3). It
//! travels as fragments, each in a Presentation Data Value (PDV) of its own, behind a Message
//! Control Header that says which of the two it belongs to and whether it is the last one.
//!
//! [`Fragmenter`] writes messages as P-DATA-TF PDUs no longer than the peer accepts.
//! [`Reassembler`] takes the PDUs of the peer, and gives the command set and the bytes of the data
//! set. Both see one message after the other, so an association has one of each. Neither does any
//! I/O, and neither holds a whole data set: it passes through in pieces.
//!
//! ```
//! use std::num::NonZeroU32;
//!
//! use dcmkit::core::Uid;
//! use dcmkit::dictionary::uids;
//! use dcmkit::net::dimse::{CStoreRq, Command, Priority};
//! use dcmkit::net::pdu::{self, Decoded, Pdu, PduLimits};
//! use dcmkit::net::pdv::{Fragmenter, Part, Reassembler};
//!
//! let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
//! let request = CStoreRq::new(7, ct, Uid::new("1.2.3.4")?, Priority::Medium);
//! let command = Command::from(request).to_set()?;
//! let data_set = [0x42; 100];
//!
//! // `wire` stands for the connection. The peer accepts PDUs of 64 bytes.
//! let (mut wire, mut pdu) = (Vec::new(), Vec::new());
//! let mut fragmenter = Fragmenter::new(NonZeroU32::new(64))?;
//! fragmenter.start(1, &command, &mut pdu)?;
//! // What reading a file would give, in pieces.
//! for mut piece in data_set.chunks(33) {
//!     while fragmenter.data(&mut piece, &mut pdu)? {
//!         wire.append(&mut pdu); // send, and clear
//!     }
//! }
//! fragmenter.finish(&mut pdu)?;
//! wire.append(&mut pdu);
//!
//! // The other side has accepted the presentation context 1.
//! let mut reassembler = Reassembler::new([1]);
//! let (mut received, mut ends) = (Vec::new(), 0);
//! let mut rest = &wire[..];
//! while let Decoded::Pdu { pdu: Pdu::PData(pdu), len } = pdu::decode(rest, &PduLimits::new())? {
//!     for part in reassembler.receive(&pdu)? {
//!         match part {
//!             Part::Command { context_id, set } => assert_eq!((context_id, &set), (1, &command)),
//!             Part::Data(bytes) => received.extend_from_slice(bytes),
//!             Part::End => ends += 1,
//!         }
//!     }
//!     rest = &rest[len..];
//! }
//! assert_eq!((&received[..], ends), (&data_set[..], 1));
//! # assert!(rest.is_empty());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is checked
//!
//! The rules of PS3.8 Annex E.1 hold for what is received: the command set is complete before its
//! data set starts, every fragment has an even length, a message keeps to one presentation
//! context, which must have been accepted, and no fragment of another message comes before its end,
//! or in the same PDU. A breach is a [`PdvError`], which names the reason for the A-ABORT that
//! answers it. The association is over then.
//!
//! Some things are accepted that the standard has no sender send, or recommends against: empty
//! fragments, the last one or not, consecutive fragments of the same type in one PDU, and any
//! value of the bits 2 to 7 of the Message Control Header.
//!
//! The fragments sent obey all the rules. There is one in each PDU, and none is empty.
//!
//! # Patient data
//!
//! `Debug` output shows the lengths of fragments and buffers, never their bytes, and no error
//! carries them.

mod error;
mod fragment;
mod reassemble;

pub use error::{FragmentError, PdvError};
pub use fragment::Fragmenter;
pub use reassemble::{Part, Reassembler};

/// Bit 0 of the Message Control Header: the fragment is of a command set, not of a data set (PS3.8
/// Annex E.2).
const COMMAND: u8 = 0b01;

/// Bit 1 of the Message Control Header: the fragment is the last one of its command set or data
/// set.
const LAST: u8 = 0b10;
