//! Core DICOM primitives shared across the library.
//!
//! The [user guide](https://roberthabrich.github.io/dcmkit/) shows it in use.
//!
//! This module defines the foundational value types — [`Tag`], [`Vr`] and [`Uid`] — with no
//! dependencies on encoding, I/O, or networking. Higher layers (encoding, parser, object model,
//! networking) build on these. [`Uid::generate`] and [`UidGenerator`] create new UIDs.
//!
//! References are to the DICOM standard (PS3.x); see individual items for the relevant sections.

mod tag;
mod uid;
mod uid_gen;
mod vr;

pub use tag::Tag;
pub use uid::{Uid, UidError};
pub use uid_gen::{UidGenError, UidGenerator, UidRootError};
pub use vr::{CharacterRepertoire, ValueLength, Vr};
