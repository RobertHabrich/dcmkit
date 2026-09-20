//! Core DICOM primitives shared across the library.
//!
//! This crate defines the foundational value types — [`Tag`], [`Vr`] and [`Uid`] — with no
//! dependencies on encoding, I/O, or networking. Higher layers (encoding, parser, object model,
//! networking) build on these.
//!
//! References are to the DICOM standard (PS3.x); see individual items for the relevant sections.

mod tag;
mod uid;
mod vr;

pub use tag::Tag;
pub use uid::{Uid, UidError};
pub use vr::{CharacterRepertoire, ValueLength, Vr};
