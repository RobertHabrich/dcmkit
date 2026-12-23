//! The DICOM network protocol: the Upper Layer of PS3.8 and the messages of PS3.7.
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::net`.
//!
//! [`pdu`] encodes and decodes the seven Protocol Data Units of the DICOM Upper Layer (PS3.8
//! §9.3). It does no I/O: it works on bytes the caller has received or is about to send, so it
//! needs no async runtime and can be tested without a connection.
//!
//! The layers above it have a module each:
//!
//! - [`negotiation`]: what an association request proposes and what the answer accepts.
//! - [`state`]: the state machine of the Upper Layer.
//! - [`dimse`]: the command sets of the DIMSE-C messages.
//! - [`pdv`]: messages as fragments in P-DATA-TF PDUs, and back.
//!
//! All of these are synchronous and do no I/O. `association` drives them over a connection:
//! associations over tokio, as requestor and acceptor. `server` serves many of them at once, over
//! TCP, within limits, with a shutdown. Both need the feature `tokio`, which is on by default;
//! without it, the crate does not depend on tokio, and its parts can be driven over another
//! runtime.

#[cfg(feature = "tokio")]
pub mod association;
pub mod dimse;
pub mod negotiation;
pub mod pdu;
pub mod pdv;
#[cfg(feature = "tokio")]
pub mod server;
pub mod state;
mod text;
