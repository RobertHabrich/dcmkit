//! The Query/Retrieve Service Class (PS3.4 Annex C): C-FIND, which asks the peer for the entities
//! that match a query, C-MOVE, which asks it to send the instances a query selects to a Storage
//! SCP, and C-GET, which asks it to send them back on the same association, for the Patient Root
//! and Study Root Information Models (PS3.4 §C.6.1, §C.6.2).
//!
//! The queries are those of `dcmkit::query`: a [`Query`](crate::query::Query) is a [`Model`], a
//! [`Level`](crate::query::Level) and typed keys, written into the Identifier of a C-FIND request
//! with [`Query::to_identifier`](crate::query::Query::to_identifier) and read from it with
//! [`Query::from_identifier`](crate::query::Query::from_identifier), which checks the
//! hierarchical rules of the baseline behavior (PS3.4 §C.4.1.2.1). Only the baseline is here:
//! neither side negotiates nor claims the extended behaviors (PS3.4 §C.5.1.1).
//!
//! As SCU, [`find`] sends a query on an association, and gives a [`FindRun`], whose
//! [`next`](FindRun::next) yields each match as its Pending response arrives, its Identifier
//! decoded, until the final response; [`FindRun::cancel`] sends a C-CANCEL-FIND request (PS3.4
//! §C.4.1.2.1, PS3.7 §9.3.2.3).
//!
//! As SCP, [`Find`] is the [`Service`](crate::services::scp::Service) of an
//! [`Scp`](crate::services::scp::Scp) that serves the Patient Root and Study Root Query/Retrieve
//! Information Model - FIND SOP Classes, and gives each query to a [`FindHandler`], an `async fn`
//! of the application, which sends each match through [`Matches`] as it finds it, and returns its
//! end: Success, or a [`FindFailure`] with a status of PS3.4 Table C.4-1. [`Records`], the default
//! handler, matches a list of data sets held in memory.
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
//! # C-MOVE
//!
//! As SCU, [`move_to`] sends a query and a Move Destination, the AE title of a Storage SCP, and
//! gives a [`MoveRun`], whose [`next`](MoveRun::next) yields the numbers of sub-operations of each
//! Pending response, Remaining, Completed, Failed and Warning, until the final response, which
//! [`MoveRun::response`] has with its status and numbers, and [`MoveRun::failed_instances`] the
//! SOP Instances that were not stored; [`MoveRun::cancel`] sends a C-CANCEL-MOVE request (PS3.4
//! §C.4.2.2.1, PS3.7 §9.3.4.3).
//!
//! As SCP, [`Move`] is the [`Service`](crate::services::scp::Service) that serves the MOVE SOP
//! Classes of both models. It asks its [`Destinations`] where the Move Destination is
//! ([`AeRegistry`], a map, by default; an unknown one is refused with A801H), its
//! [`RetrieveHandler`] for the instances the query selects ([`Records`] by default), and sends them
//! there by C-STORE through a [`StoreScu`](crate::services::storage::StoreScu), over associations
//! of its own, as they are stored, with a Pending response after each: the baseline behavior of
//! PS3.4 §C.4.2.3.1. The final status follows from the counts: Success if all succeeded, Failure if
//! all failed, Warning otherwise; a C-CANCEL-MOVE lets the C-STORE in flight end, and answers
//! Cancel with the counts. The handler and the request it is given, [`RetrieveRequest`], are not
//! bound to C-MOVE: C-GET shares them.
//!
//! # C-GET
//!
//! The instances of a C-GET come back on the association of the request, by C-STORE
//! sub-operations the SCP invokes on presentation contexts of their Storage SOP Classes, on which
//! the SCU, the association-requestor, has taken the SCP role with an SCP/SCU Role Selection
//! (PS3.4 §C.4.3, §C.5.3, PS3.7 Annex D.3.3.4).
//!
//! As SCU, [`GetContexts`] makes the presentation contexts and Role Selections of the association
//! request: the GET SOP Classes, and a documented list of 63 common Storage SOP Classes by
//! default, each in a context with Explicit and Implicit VR Little Endian: 65 of the 128 contexts
//! of an association. The SCP accepts one of the two for each; the SCP here converts an instance
//! stored in the other, where an SCP that sends instances as stored or not at all needs a context
//! in its transfer syntax. The caller replaces the list or adds contexts, one in Implicit VR
//! Little Endian alone, or for a compressed transfer syntax, for example.
//! [`get`] sends a query, and gives a [`GetRun`], whose [`next`](GetRun::next) gives each C-STORE
//! request that comes to a [`StoreHandler`](crate::services::storage::StoreHandler), the same trait
//! as the Storage SCP's, [`Directory`](crate::services::storage::Directory) included, answers it
//! with the handler's response, and yields the numbers of sub-operations of each Pending response,
//! until the final response, which [`GetRun::response`] has with its status and numbers, and
//! [`GetRun::failed_instances`] the SOP Instances that were not stored. On the SCU the peer, the
//! Storage SCU of the sub-operations, is the called AE:
//! [`Received::peer_ae_title`](crate::services::storage::Received::peer_ae_title) says so.
//! [`GetRun::cancel`] sends a C-CANCEL-GET request, and the run goes on answering C-STOREs until
//! the final response. The request is sent even where the peer refused some or all of the SCP
//! roles: [`GetRun::refused_storage_sop_classes`] names those SOP Classes.
//!
//! As SCP, [`Get`] is the [`Service`](crate::services::scp::Service) that serves the GET SOP
//! Classes of both models. It asks its [`RetrieveHandler`] for the instances the query selects
//! ([`Records`] by default), and sends each as it is stored on the first context for its SOP Class
//! in exactly its transfer syntax on which the peer is SCP, with a Pending response after each: the
//! baseline behavior of PS3.4 §C.4.3.3.1. Where there is none, an instance stored in Explicit or
//! Implicit VR Little Endian goes converted into the other on a context accepted in that one,
//! unless [`Get::with_conversion`] says [`Conversion::AsStored`]; the
//! [`Outcome`](crate::services::storage::Outcome) of each sub-operation says the transfer syntax it
//! was sent in. An instance without a context it can go on fails, and no C-STORE is attempted for
//! it. It names its Storage SOP Classes, every one of the registry by default, to the
//! [`Scp`](crate::services::scp::Scp) as those it invokes
//! ([`Service::invoked_sop_classes`](crate::services::scp::Service::invoked_sop_classes)), which
//! accepts their contexts with the requestor's SCP role. The final status follows from the counts
//! as for C-MOVE (PS3.4 Table C.4-3): Success if all succeeded, Failure if all failed, A702H if the
//! association has no context to store on at all, else C000H, and Warning otherwise; a C-CANCEL-GET
//! lets the C-STORE in flight end, and answers Cancel with the counts.
//!
//! # Examples
//!
//! A C-FIND SCP of two studies held in memory, and a query of the studies of a patient:
//!
//! ```
//! use dcmkit::core::{Uid, Vr};
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::net::association::{Association, AssociationOptions};
//! use dcmkit::net::dimse::Status;
//! use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
//! use dcmkit::net::server::{Server, ServerOptions};
//! use dcmkit::object::{DataElement, Dataset};
//! use dcmkit::parser::Implementation;
//! use dcmkit::query::{Key, Level, Matching, Model, Query};
//! use dcmkit::services::query_retrieve::{self, Find, Records};
//! use dcmkit::services::scp::Scp;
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
//!
//! A C-MOVE SCP of two instances held in memory, which sends a study to a workstation, a Storage
//! SCP that counts what it receives:
//!
//! ```
//! use std::sync::Arc;
//! use std::sync::atomic::{AtomicUsize, Ordering};
//!
//! use dcmkit::core::{Uid, Vr};
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::net::association::{Association, AssociationOptions};
//! use dcmkit::net::dimse::Status;
//! use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
//! use dcmkit::net::server::{Server, ServerOptions};
//! use dcmkit::object::{DataElement, Dataset};
//! use dcmkit::parser::Implementation;
//! use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
//! use dcmkit::services::query_retrieve::{self, AeRegistry, Move, Records};
//! use dcmkit::services::scp::Scp;
//! use dcmkit::services::storage::{Received, Storage, StoreHandler, StoreResponse};
//!
//! /// Counts the instances it receives, and keeps none.
//! struct Count(Arc<AtomicUsize>);
//!
//! impl StoreHandler for Count {
//!     async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
//!         self.0.fetch_add(1, Ordering::SeqCst);
//!         Status::SUCCESS.into()
//!     }
//! }
//!
//! fn instance(study: &str, uid: &str) -> Dataset<'static> {
//!     let mut instance = Dataset::new();
//!     instance.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE).expect("a UID");
//!     instance.set_uid(tags::SOP_INSTANCE_UID, uid).expect("a UID");
//!     instance.set_uid(tags::STUDY_INSTANCE_UID, study).expect("a UID");
//!     instance.insert(DataElement::bytes(tags::MODALITY, Vr::Cs, b"CT".to_vec()));
//!     instance
//! }
//!
//! # if cfg!(miri) {
//! #     return Ok(()); // Miri cannot open sockets.
//! # }
//! # tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//! let (stop, stopped) = tokio::sync::watch::channel(false);
//! let until_stopped = move || {
//!     let mut stopped = stopped.clone();
//!     async move {
//!         let _ = stopped.wait_for(|stop| *stop).await;
//!     }
//! };
//!
//! // The workstation, a Storage SCP.
//! let received = Arc::new(AtomicUsize::new(0));
//! let workstation = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
//! let workstation_address = workstation.local_addr()?;
//! let storage = Scp::new(identity).with_service(Storage::new(Count(Arc::clone(&received))));
//! let storing = tokio::spawn(workstation.serve(storage, until_stopped()));
//!
//! // The C-MOVE SCP, which knows the workstation by its AE title.
//! let study = "1.2.826.0.1.3680043.9.9999.1";
//! let records = Records::new([
//!     instance(study, "1.2.826.0.1.3680043.9.9999.1.1"),
//!     instance(study, "1.2.826.0.1.3680043.9.9999.1.2"),
//! ]);
//! let registry = AeRegistry::new().with("WORKSTATION".parse()?, workstation_address.to_string());
//! let archive = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
//! let archive_address = archive.local_addr()?;
//! let scp = Scp::new(identity).with_service(Move::new(records, registry));
//! let moving = tokio::spawn(archive.serve(scp, until_stopped()));
//!
//! // The SCU asks the archive to send the study to the workstation.
//! let study_root = query_retrieve::move_sop_class(Model::StudyRoot).expect("served");
//! let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
//! let contexts = ProposedContext::numbered([(study_root, [explicit])])?;
//! let request = AssociationRequest::new("ARCHIVE".parse()?, "VIEWER".parse()?, identity, contexts);
//! let mut association =
//!     Association::connect(archive_address, request, &AssociationOptions::new()).await?;
//! let query = Query::new(Model::StudyRoot, Level::Study).with_key(Key::new(
//!     tags::STUDY_INSTANCE_UID,
//!     Vr::Ui,
//!     Matching::Single(KeyValue::Text(study.into())),
//! )?);
//! let mut run = query_retrieve::move_to(&mut association, &query, "WORKSTATION".parse()?).await?;
//! while let Some(progress) = run.next().await? {
//!     println!("{:?} remaining", progress.remaining);
//! }
//! let response = run.response().expect("the final response");
//! assert_eq!(response.status, Status::SUCCESS);
//! assert_eq!(response.sub_operations.completed, Some(2));
//! assert!(run.failed_instances().is_empty());
//! association.release().await?;
//! assert_eq!(received.load(Ordering::SeqCst), 2);
//!
//! let _ = stop.send(true);
//! moving.await?;
//! storing.await?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! # })?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! ```
//!
//! A C-GET SCP of two instances held in memory, and an SCU that retrieves the study, counting the
//! instances as they come:
//!
//! ```
//! use std::sync::atomic::{AtomicUsize, Ordering};
//!
//! use dcmkit::core::Vr;
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::net::association::{Association, AssociationOptions};
//! use dcmkit::net::dimse::Status;
//! use dcmkit::net::server::{Server, ServerOptions};
//! use dcmkit::object::{DataElement, Dataset};
//! use dcmkit::parser::Implementation;
//! use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
//! use dcmkit::services::query_retrieve::{self, Get, GetContexts, Records};
//! use dcmkit::services::scp::Scp;
//! use dcmkit::services::storage::{Received, StoreHandler, StoreResponse};
//!
//! /// Counts the instances it receives, and keeps none.
//! struct Count(AtomicUsize);
//!
//! impl StoreHandler for Count {
//!     async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
//!         assert_eq!(received.peer_ae_title().as_str(), "ARCHIVE");
//!         self.0.fetch_add(1, Ordering::SeqCst);
//!         Status::SUCCESS.into()
//!     }
//! }
//!
//! fn instance(study: &str, uid: &str) -> Dataset<'static> {
//!     let mut instance = Dataset::new();
//!     instance.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE).expect("a UID");
//!     instance.set_uid(tags::SOP_INSTANCE_UID, uid).expect("a UID");
//!     instance.set_uid(tags::STUDY_INSTANCE_UID, study).expect("a UID");
//!     instance.insert(DataElement::bytes(tags::MODALITY, Vr::Cs, b"CT".to_vec()));
//!     instance
//! }
//!
//! # if cfg!(miri) {
//! #     return Ok(()); // Miri cannot open sockets.
//! # }
//! # tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//! let study = "1.2.826.0.1.3680043.9.9999.1";
//! let records = Records::new([
//!     instance(study, "1.2.826.0.1.3680043.9.9999.1.1"),
//!     instance(study, "1.2.826.0.1.3680043.9.9999.1.2"),
//! ]);
//! let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
//! let address = server.local_addr()?;
//! let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
//! let scp = Scp::new(identity).with_service(Get::new(records));
//! let serving = tokio::spawn(server.serve(scp, async {
//!     let _ = stopped.await;
//! }));
//!
//! // The SCU proposes the GET SOP Classes, and the common Storage SOP Classes as their SCP.
//! let request = GetContexts::new().request("ARCHIVE".parse()?, "VIEWER".parse()?, identity)?;
//! let mut association =
//!     Association::connect(address, request, &AssociationOptions::new()).await?;
//! let query = Query::new(Model::StudyRoot, Level::Study).with_key(Key::new(
//!     tags::STUDY_INSTANCE_UID,
//!     Vr::Ui,
//!     Matching::Single(KeyValue::Text(study.into())),
//! )?);
//! let count = Count(AtomicUsize::new(0));
//! let mut run = query_retrieve::get(&mut association, &query, &count).await?;
//! while let Some(progress) = run.next().await? {
//!     println!("{:?} remaining", progress.remaining);
//! }
//! let response = run.response().expect("the final response");
//! assert_eq!(response.status, Status::SUCCESS);
//! assert_eq!(response.sub_operations.completed, Some(2));
//! assert!(run.failed_instances().is_empty());
//! association.release().await?;
//! assert_eq!(count.0.load(Ordering::SeqCst), 2);
//!
//! let _ = stop.send(());
//! serving.await?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! # })?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! ```

mod get_scp;
mod get_scu;
mod identifier;
mod move_scp;
mod move_scu;
mod records;
mod retrieve;
mod retrieve_scp;
mod scp;
mod scu;

pub use get_scp::{Conversion, Get};
pub use get_scu::{GetContexts, GetError, GetOptions, GetRun, get, get_with};
pub use identifier::IdentifierError;
pub(in crate::services) use identifier::part10_prefix;
pub use move_scp::Move;
pub use move_scu::{MoveError, MoveOptions, MoveRun, move_to, move_to_with};
pub use records::Records;
pub use retrieve::{
    AeRegistry, Destination, Destinations, RetrieveCommand, RetrieveFailure, RetrieveHandler,
    RetrieveRequest,
};
pub use scp::{Find, FindFailure, FindHandler, FindRequest, MatchError, Matches};
pub use scu::{FindError, FindOptions, FindRun, Match, find, find_with};

use crate::core::Uid;
use crate::dictionary::uids;
use crate::net::dimse::Status;
use crate::query::Model;

use crate::services::standard_uid;

/// FF00H, Pending: of a C-FIND, Matches are continuing, the current match is supplied, and any
/// Optional Keys were supported as Required Keys are (PS3.4 Table C.4-1); of a C-MOVE or a C-GET,
/// Sub-operations are continuing (PS3.4 Table C.4-2, Table C.4-3).
pub const PENDING: Status = Status::from_code(0xFF00);

/// FF01H, Pending: Matches are continuing, with a warning that one or more Optional Keys were not
/// supported, for existence or for matching, for this Identifier (PS3.4 Table C.4-1).
pub const PENDING_OPTIONAL_KEYS_UNSUPPORTED: Status = Status::from_code(0xFF01);

/// A700H, Refused: Out of resources (PS3.4 Table C.4-1).
pub const OUT_OF_RESOURCES: Status = Status::from_code(0xA700);

/// A900H, Error: Data Set does not match SOP Class (PS3.4 Table C.4-1): the Identifier is no
/// query of the SOP Class's model.
pub const DOES_NOT_MATCH_SOP_CLASS: Status = Status::from_code(0xA900);

/// C000H, Failed: Unable to process (PS3.4 Table C.4-1, Table C.4-2, Table C.4-3), the first code
/// of Cxxx. The final status of a C-MOVE or a C-GET whose sub-operations all failed too, Failed:
/// Sub-operations Complete - All yielding Failure, which shares the range (PS3.4 Table C.4-2,
/// Table C.4-3).
pub const UNABLE_TO_PROCESS: Status = Status::from_code(0xC000);

/// A701H, Refused: Out of resources - Unable to calculate number of matches (PS3.4 Table C.4-2,
/// Table C.4-3): a C-MOVE or C-GET SCP cannot tell which instances the query selects.
pub const OUT_OF_RESOURCES_UNABLE_TO_CALCULATE: Status = Status::from_code(0xA701);

/// A702H, Refused: Out of resources - Unable to perform sub-operations (PS3.4 Table C.4-2,
/// Table C.4-3): the final status of a C-MOVE whose sub-operations all failed without an
/// association with the destination, or of a C-GET whose association has no presentation context
/// on which the SCP can send a C-STORE.
pub const OUT_OF_RESOURCES_SUB_OPERATIONS: Status = Status::from_code(0xA702);

/// A801H, Refused: Move Destination unknown (PS3.4 Table C.4-2).
pub const MOVE_DESTINATION_UNKNOWN: Status = Status::from_code(0xA801);

/// B000H, Warning: Sub-operations Complete - Some or all yielding Warning and/or some (but not
/// all) yielding Failure (PS3.4 Table C.4-2, Table C.4-3).
pub const SUB_OPERATIONS_WARNING: Status = Status::from_code(0xB000);

/// The most bytes an Identifier received from the peer may have by default, encoded as it is
/// received, and inflated for a deflated transfer syntax: 1 MiB. A query, or a match, is a few
/// hundred bytes; the bound keeps a hostile peer from claiming memory.
pub const DEFAULT_MAX_IDENTIFIER_LEN: usize = 1024 * 1024;

/// The Patient Root Query/Retrieve Information Model - FIND SOP Class (PS3.4 §C.6.1.3).
const PATIENT_ROOT_FIND: Uid =
    standard_uid(uids::PATIENT_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND);

/// The Study Root Query/Retrieve Information Model - FIND SOP Class (PS3.4 §C.6.2.3).
const STUDY_ROOT_FIND: Uid = standard_uid(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND);

/// The Patient Root Query/Retrieve Information Model - MOVE SOP Class (PS3.4 §C.6.1.3).
const PATIENT_ROOT_MOVE: Uid =
    standard_uid(uids::PATIENT_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_MOVE);

/// The Study Root Query/Retrieve Information Model - MOVE SOP Class (PS3.4 §C.6.2.3).
const STUDY_ROOT_MOVE: Uid = standard_uid(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_MOVE);

/// The Patient Root Query/Retrieve Information Model - GET SOP Class (PS3.4 §C.6.1.3).
const PATIENT_ROOT_GET: Uid = standard_uid(uids::PATIENT_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET);

/// The Study Root Query/Retrieve Information Model - GET SOP Class (PS3.4 §C.6.2.3).
const STUDY_ROOT_GET: Uid = standard_uid(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET);

/// The FIND SOP Class of `model` (PS3.4 §C.6.1.3, §C.6.2.3): the abstract syntax of the
/// presentation contexts a query of the model goes on. `None` for a model this module does not
/// serve; it serves every [`Model`] there is.
///
/// ```
/// use dcmkit::dictionary::uids;
/// use dcmkit::query::Model;
/// use dcmkit::services::query_retrieve::find_sop_class;
///
/// let sop_class = find_sop_class(Model::StudyRoot).expect("served");
/// assert_eq!(sop_class.as_str(), uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND);
/// ```
#[must_use]
pub const fn find_sop_class(model: Model) -> Option<Uid> {
    match model {
        Model::PatientRoot => Some(PATIENT_ROOT_FIND),
        Model::StudyRoot => Some(STUDY_ROOT_FIND),
    }
}

/// The model whose FIND SOP Class is `sop_class`, if it is one of those of [`find_sop_class`].
#[must_use]
pub(in crate::services::query_retrieve) fn find_model(sop_class: Uid) -> Option<Model> {
    Model::ALL
        .iter()
        .copied()
        .find(|&model| find_sop_class(model) == Some(sop_class))
}

/// The MOVE SOP Class of `model` (PS3.4 §C.6.1.3, §C.6.2.3): the abstract syntax of the
/// presentation contexts a C-MOVE of the model goes on. `None` for a model this module does not
/// serve; it serves every [`Model`] there is.
///
/// ```
/// use dcmkit::dictionary::uids;
/// use dcmkit::query::Model;
/// use dcmkit::services::query_retrieve::move_sop_class;
///
/// let sop_class = move_sop_class(Model::PatientRoot).expect("served");
/// assert_eq!(sop_class.as_str(), uids::PATIENT_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_MOVE);
/// ```
#[must_use]
pub const fn move_sop_class(model: Model) -> Option<Uid> {
    match model {
        Model::PatientRoot => Some(PATIENT_ROOT_MOVE),
        Model::StudyRoot => Some(STUDY_ROOT_MOVE),
    }
}

/// The model whose MOVE SOP Class is `sop_class`, if it is one of those of [`move_sop_class`].
#[must_use]
pub(in crate::services::query_retrieve) fn move_model(sop_class: Uid) -> Option<Model> {
    Model::ALL
        .iter()
        .copied()
        .find(|&model| move_sop_class(model) == Some(sop_class))
}

/// The GET SOP Class of `model` (PS3.4 §C.6.1.3, §C.6.2.3): the abstract syntax of the
/// presentation contexts a C-GET of the model goes on. `None` for a model this module does not
/// serve; it serves every [`Model`] there is.
///
/// ```
/// use dcmkit::dictionary::uids;
/// use dcmkit::query::Model;
/// use dcmkit::services::query_retrieve::get_sop_class;
///
/// let sop_class = get_sop_class(Model::StudyRoot).expect("served");
/// assert_eq!(sop_class.as_str(), uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET);
/// ```
#[must_use]
pub const fn get_sop_class(model: Model) -> Option<Uid> {
    match model {
        Model::PatientRoot => Some(PATIENT_ROOT_GET),
        Model::StudyRoot => Some(STUDY_ROOT_GET),
    }
}

/// The model whose GET SOP Class is `sop_class`, if it is one of those of [`get_sop_class`].
#[must_use]
pub(in crate::services::query_retrieve) fn get_model(sop_class: Uid) -> Option<Model> {
    Model::ALL
        .iter()
        .copied()
        .find(|&model| get_sop_class(model) == Some(sop_class))
}
