//! Queries of the Query/Retrieve Service Class (PS3.4 Annex C), independent of the network: the
//! Patient Root and Study Root Information Models, typed matching keys read from and written to
//! Identifiers, and a matcher that applies a query to a data set.
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::query`. An SCP translates a [`Query`] to its own database, or matches its data sets
//! with [`Query::matches`] and answers with [`Query::response`]; an SCU builds one and writes its
//! Identifier with [`Query::to_identifier`]. The C-FIND messages that carry the Identifiers are
//! not here.
//!
//! - A [`Model`] has [`Level`]s, each with its Unique, Required and Optional Keys (PS3.4
//!   §C.6.1.1, §C.6.2.1), generated from the standard into `dcmkit-iod`
//!   ([`crate::iod::query`]).
//! - A [`Query`] is a model, a level and [`Key`]s; each key a tag, a VR and the [`Matching`] it
//!   asks for: Universal, Single Value, List of UID, Wild Card, Range or Sequence Matching (PS3.4
//!   §C.2.2.2.1 to §C.2.2.2.6).
//! - [`Query::from_identifier`] reads an Identifier and refuses, with a [`QueryError`], one that
//!   breaks the hierarchical rules of the baseline behavior (PS3.4 §C.4.1.2.1) or asks for a kind
//!   of matching its VR does not allow; untrusted input never panics.
//! - Specific Character Set (0008,0005) tells how the keys of an Identifier are encoded, and is
//!   never matched (PS3.4 §C.2.2.2). Timezone Offset From UTC (0008,0201) and Query/Retrieve
//!   View (0008,0053) are no keys either: a query carries them, and never matches them.
//! - [`MatchOptions`] holds the choices the standard leaves open: person names match regardless of
//!   case by default.
//!
//! Matching that needs Extended Negotiation (relational queries, combined date-time, fuzzy
//! semantic, empty value and multiple value matching) and the retired Patient/Study Only model are
//! not implemented.
//!
//! # Examples
//! ```
//! use dcmkit::core::Vr;
//! use dcmkit::dictionary::tags;
//! use dcmkit::object::{DataElement, Dataset};
//! use dcmkit::query::{Level, Matching, Model, Query};
//!
//! // The Identifier of a C-FIND request: studies of patients named DOE, from 2024 on.
//! let mut identifier = Dataset::new();
//! for (tag, vr, value) in [
//!     (tags::QUERY_RETRIEVE_LEVEL, Vr::Cs, &b"STUDY "[..]),
//!     (tags::STUDY_DATE, Vr::Da, b"20240101-"),
//!     (tags::PATIENT_NAME, Vr::Pn, b"DOE^*"),
//!     (tags::STUDY_INSTANCE_UID, Vr::Ui, b""),
//! ] {
//!     identifier.insert(DataElement::bytes(tag, vr, value));
//! }
//! let query = Query::from_identifier(Model::StudyRoot, &identifier)?;
//! assert_eq!(query.level(), Level::Study);
//! let name = query.key(tags::PATIENT_NAME).expect("a key");
//! assert_eq!(name.matching(), &Matching::WildCard("DOE^*".into()));
//!
//! // A study the SCP holds.
//! let mut study = Dataset::new();
//! for (tag, vr, value) in [
//!     (tags::STUDY_DATE, Vr::Da, &b"20240315"[..]),
//!     (tags::PATIENT_NAME, Vr::Pn, b"Doe^Jane"),
//!     (tags::STUDY_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"),
//!     (tags::MODALITIES_IN_STUDY, Vr::Cs, b"CT"),
//! ] {
//!     study.insert(DataElement::bytes(tag, vr, value));
//! }
//! assert!(query.matches(&study), "PN matching ignores case by default");
//!
//! // The response holds the keys asked for, with the study's values, and the level.
//! let response = query.response(&study);
//! assert_eq!(response.get(tags::STUDY_INSTANCE_UID).unwrap().strings()?, ["1.2.3.4"]);
//! assert!(response.get(tags::MODALITIES_IN_STUDY).is_none(), "not asked for");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod error;
mod identifier;
mod key;
mod matcher;
mod temporal;

#[doc(inline)]
pub use crate::iod::query::{KeyType, Level, Model};
pub use error::{QueryError, ValueProblem};
pub use identifier::{Query, View};
pub use key::{Key, KeyValue, Matching, MatchingKind};
pub use matcher::MatchOptions;
