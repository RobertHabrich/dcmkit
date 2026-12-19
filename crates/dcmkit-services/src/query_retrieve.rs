//! The Query/Retrieve Service Class (PS3.4 Annex C): C-FIND, which asks the peer for the entities
//! that match a query, for the Patient Root and Study Root Information Models (PS3.4 §C.6.1,
//! §C.6.2).
//!
//! The queries are those of `dcmkit-query`: a [`Query`](dcmkit_query::Query) is a [`Model`], a
//! [`Level`](dcmkit_query::Level) and typed keys, written into the Identifier of a C-FIND request
//! with [`Query::to_identifier`](dcmkit_query::Query::to_identifier) and read from it with
//! [`Query::from_identifier`](dcmkit_query::Query::from_identifier), which checks the
//! hierarchical rules of the baseline behavior (PS3.4 §C.4.1.2.1). Only the baseline is here:
//! neither side negotiates nor claims the extended behaviors (PS3.4 §C.5.1.1).
//!
//! As SCU, [`find`] sends a query on an association, and gives a [`FindRun`], whose
//! [`next`](FindRun::next) yields each match as its Pending response arrives, its Identifier
//! decoded, until the final response; [`FindRun::cancel`] sends a C-CANCEL-FIND request (PS3.4
//! §C.4.1.2.1, PS3.7 §9.3.2.3).
//!
//! As SCP, [`Find`] is the [`Service`](crate::scp::Service) of an [`Scp`](crate::scp::Scp)
//! that serves the Patient Root and Study Root Query/Retrieve Information Model - FIND SOP
//! Classes, and gives each query to a [`FindHandler`], an `async fn` of the application, which
//! sends each match through [`Matches`] as it finds it, and returns its end: Success, or a
//! [`FindFailure`] with a status of PS3.4 Table C.4-1. [`Records`], the default handler, matches
//! a list of data sets held in memory.
//!
//! - Each match is sent as soon as the handler gives it, and the handler waits until it is out: a
//!   peer that reads slowly slows the handler down, and at most one match waits in memory.
//! - A C-CANCEL-FIND request, or the server's shutdown, stops the handler (its future is
//!   dropped), and the final status is Cancel, FE00H (PS3.4 §C.4.1.3.1).
//! - An Identifier that cannot be decoded, or is longer than
//!   [`Find::with_max_identifier_len`] allows, is answered with Failed: Unable to process,
//!   C000H; one that is no query of the model, with Error: Data Set does not match SOP Class,
//!   A900H. Either has an Error Comment (0000,0902), and the association goes on.
//!
//! # Examples
//!
//! A C-FIND SCP of two studies held in memory, and a query of the studies of a patient:
//!
//! ```
//! use dcmkit_core::{Uid, Vr};
//! use dcmkit_dictionary::{tags, uids};
//! use dcmkit_net::association::{Association, AssociationOptions};
//! use dcmkit_net::dimse::Status;
//! use dcmkit_net::negotiation::{AssociationRequest, ProposedContext};
//! use dcmkit_net::server::{Server, ServerOptions};
//! use dcmkit_object::{DataElement, Dataset};
//! use dcmkit_parser::Implementation;
//! use dcmkit_query::{Key, Level, Matching, Model, Query};
//! use dcmkit_services::query_retrieve::{self, Find, Records};
//! use dcmkit_services::scp::Scp;
//!
//! fn study(patient: &str, uid: &str) -> Dataset<'static> {
//!     let mut study = Dataset::new();
//!     study.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, patient.as_bytes().to_vec()));
//!     study.set_uid(tags::STUDY_INSTANCE_UID, uid).expect("a UID");
//!     study
//! }
//!
//! # if cfg!(miri) {
//! #     return Ok(()); // Miri cannot open sockets.
//! # }
//! # tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//! let records = Records::new([
//!     study("DOE^JANE", "1.2.826.0.1.3680043.9.9999.1"),
//!     study("ROE^RICHARD", "1.2.826.0.1.3680043.9.9999.2"),
//! ]);
//! let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
//! let address = server.local_addr()?;
//! let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
//! let scp = Scp::new(identity).with_service(Find::new(records));
//! let serving = tokio::spawn(server.serve(scp, async {
//!     let _ = stopped.await;
//! }));
//!
//! let study_root = Uid::new(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND)?;
//! let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
//! let contexts = ProposedContext::numbered([(study_root, [explicit])])?;
//! let request = AssociationRequest::new("FIND_SCP".parse()?, "ACME".parse()?, identity, contexts);
//! let mut association =
//!     Association::connect(address, request, &AssociationOptions::new()).await?;
//!
//! let query = Query::new(Model::StudyRoot, Level::Study)
//!     .with_key(Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard("DOE^*".into()))?)
//!     .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?);
//! let mut run = query_retrieve::find(&mut association, &query).await?;
//! let mut found = Vec::new();
//! while let Some(found_match) = run.next().await? {
//!     let uid = found_match.identifier.get(tags::STUDY_INSTANCE_UID).expect("asked for");
//!     found.push(uid.strings()?[0].to_string());
//! }
//! assert_eq!(found, ["1.2.826.0.1.3680043.9.9999.1"]);
//! assert_eq!(run.response().map(|response| response.status), Some(Status::SUCCESS));
//! association.release().await?;
//!
//! let _ = stop.send(());
//! serving.await?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! # })?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! ```

mod identifier;
mod records;
mod scp;
mod scu;

pub use identifier::IdentifierError;
pub use records::Records;
pub use scp::{Find, FindFailure, FindHandler, FindRequest, MatchError, Matches};
pub use scu::{FindError, FindOptions, FindRun, Match, find, find_with};

use dcmkit_core::Uid;
use dcmkit_dictionary::uids;
use dcmkit_net::dimse::Status;
use dcmkit_query::Model;

use crate::standard_uid;

/// FF00H, Pending: Matches are continuing, the current match is supplied, and any Optional Keys
/// were supported as Required Keys are (PS3.4 Table C.4-1).
pub const PENDING: Status = Status::from_code(0xFF00);

/// FF01H, Pending: Matches are continuing, with a warning that one or more Optional Keys were not
/// supported, for existence or for matching, for this Identifier (PS3.4 Table C.4-1).
pub const PENDING_OPTIONAL_KEYS_UNSUPPORTED: Status = Status::from_code(0xFF01);

/// A700H, Refused: Out of resources (PS3.4 Table C.4-1).
pub const OUT_OF_RESOURCES: Status = Status::from_code(0xA700);

/// A900H, Error: Data Set does not match SOP Class (PS3.4 Table C.4-1): the Identifier is no
/// query of the SOP Class's model.
pub const DOES_NOT_MATCH_SOP_CLASS: Status = Status::from_code(0xA900);

/// C000H, Failed: Unable to process (PS3.4 Table C.4-1), the first code of Cxxx.
pub const UNABLE_TO_PROCESS: Status = Status::from_code(0xC000);

/// The most bytes an Identifier received from the peer may have by default, encoded as it is
/// received, and inflated for a deflated transfer syntax: 1 MiB. A query, or a match, is a few
/// hundred bytes; the bound keeps a hostile peer from claiming memory.
pub const DEFAULT_MAX_IDENTIFIER_LEN: usize = 1024 * 1024;

/// The Patient Root Query/Retrieve Information Model - FIND SOP Class (PS3.4 §C.6.1.3).
const PATIENT_ROOT_FIND: Uid =
    standard_uid(uids::PATIENT_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND);

/// The Study Root Query/Retrieve Information Model - FIND SOP Class (PS3.4 §C.6.2.3).
const STUDY_ROOT_FIND: Uid = standard_uid(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND);

/// The FIND SOP Class of `model` (PS3.4 §C.6.1.3, §C.6.2.3): the abstract syntax of the
/// presentation contexts a query of the model goes on. `None` for a model this module does not
/// serve, which a later version of `dcmkit-query` may have.
///
/// ```
/// use dcmkit_dictionary::uids;
/// use dcmkit_query::Model;
/// use dcmkit_services::query_retrieve::find_sop_class;
///
/// let sop_class = find_sop_class(Model::StudyRoot).expect("served");
/// assert_eq!(sop_class.as_str(), uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND);
/// ```
#[must_use]
pub const fn find_sop_class(model: Model) -> Option<Uid> {
    match model {
        Model::PatientRoot => Some(PATIENT_ROOT_FIND),
        Model::StudyRoot => Some(STUDY_ROOT_FIND),
        _ => None,
    }
}

/// The model whose FIND SOP Class is `sop_class`, if it is one of those of [`find_sop_class`].
#[must_use]
pub fn find_model(sop_class: Uid) -> Option<Model> {
    Model::ALL
        .into_iter()
        .find(|&model| find_sop_class(model) == Some(sop_class))
}
