//! The Storage Service Class (PS3.4 Annex B): C-STORE, which sends an instance to be stored.
//!
//! As SCU, an [`Instance`] is what is sent: a SOP Class, a SOP Instance, and a data set encoded
//! in a transfer syntax, sent as it is encoded, byte for byte (REQ-SVC-0007). An instance opened
//! from a file has the UIDs of its File Meta Information, and its data set stays on disk until it
//! is sent, one PDU at a time.
//!
//! - [`store`] sends one instance on an association, and returns the response, whatever its
//!   status. Where no presentation context was accepted for its SOP Class in its transfer
//!   syntax, it says so, and sends nothing: a data set is never converted into another transfer
//!   syntax behind the caller's back.
//! - [`propose`] gives the presentation contexts to propose for a list of instances, split into
//!   as many associations as they need: one has at most 128 (PS3.8 §9.3.2.2).
//! - [`StoreScu`] does both: [`StoreScu::run`] sends a list of instances over as many
//!   associations as it takes, and gives what became of each as an [`Outcome`].
//! - [`Transcoding`] is its option to send a transcoded copy of an instance whose transfer syntax
//!   the peer does not accept ([`StoreScu::with_transcoding`], REQ-SVC-0008). Without it nothing is
//!   ever converted.
//!
//! As SCP, [`Storage`] is the [`Service`](crate::services::scp::Service) of an
//! [`Scp`](crate::services::scp::Scp) that receives C-STOREs, by default for every Storage SOP
//! Class of the registry in every transfer syntax, and gives each instance to a [`StoreHandler`],
//! an `async fn` of the application, as it arrives: its data set is read as a stream
//! ([`Received::data`]), never decoded nor encoded again, so that what is not conformant survives.
//! The handler answers with the status of PS3.4 Table B.2-1, as a [`StoreResponse`].
//!
//! - [`Directory`], the default handler, writes each instance into a directory as a Part-10 file,
//!   with its File Meta Information (PS3.10 §7.1) and the data set byte for byte. A partly
//!   received instance leaves no file that looks complete; a file that exists already is
//!   replaced, kept or numbered, as [`Collision`] says. [`Directory::write`] writes as it does
//!   and says where and how, as [`Stored`] and its [`Placement`], for a handler of the
//!   application that wraps it and then acts on the file.
//! - [`Naming`] is its naming policy, `<SOP Instance UID>.dcm` by default ([`SopInstanceUid`]),
//!   or a closure, also as a `Box<dyn Naming>` or an `Arc<dyn Naming>`.
//!   What names a file comes from the peer, and is untrusted: every path is a [`SafePath`],
//!   whose components cannot leave the directory, nor name a device. A policy refuses with `?`:
//!   [`NamingInput::sop_instance_text`], by which the default names a file, gives the UID as
//!   received, a malformed one too where it is still UI text, 1 to 64 digits and periods
//!   (PS3.5 Table 6.2-1), which [`Stored::malformed_sop_instance`] reports, and Invalid SOP
//!   Instance, 0117H, for any other; [`NamingInput::sop_instance_uid`] gives that for every
//!   malformed UID; and a [`SafePathError`] converts into Processing failure, 0110H.
//!   [`Directory::with_attributes`] has top-level attributes of the data set read before naming,
//!   such as the Study Instance UID of a sort by study, bounded by a limit, and given to the
//!   policy as [`Attributes`], whose read may be [`CutShort`].
//! - [`Received::file_header`] is the File Preamble, `DICM` and File Meta Information that
//!   [`Directory`] writes before the data set, for a handler that writes Part-10 files of its own.
//!
//! # Examples
//!
//! An instance built in memory, sent to a Storage SCP of the application's own, a
//! [`Service`](crate::services::scp::Service) (a [`StoreHandler`] for [`Storage`] does the same in
//! fewer lines):
//!
//! ```
//! use dcmkit::core::Uid;
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::encoding::TransferSyntax;
//! use dcmkit::net::dimse::{CStoreRsp, Command, CommandField, Status};
//! use dcmkit::net::server::{Server, ServerOptions};
//! use dcmkit::object::Dataset;
//! use dcmkit::parser::Implementation;
//! use dcmkit::services::scp::{Operation, Scp, Service, SopClass};
//! use dcmkit::services::storage::{Instance, StoreScu};
//!
//! /// Stores nothing, and says it has.
//! struct Archive;
//!
//! impl Service for Archive {
//!     fn sop_classes(&self) -> Vec<SopClass> {
//!         let ct = Uid::new(uids::CT_IMAGE_STORAGE).expect("a UID");
//!         let explicit = Uid::new(uids::EXPLICIT_VR_LITTLE_ENDIAN).expect("a UID");
//!         vec![SopClass::new(ct, [explicit])]
//!     }
//!
//!     fn operations(&self) -> &[CommandField] {
//!         &[CommandField::C_STORE_RQ]
//!     }
//!
//!     async fn perform(&self, operation: &mut Operation<'_>) {
//!         let Command::CStoreRq(request) = operation.command().clone() else { return };
//!         let response = CStoreRsp::answering(&request, Status::SUCCESS);
//!         let _ = operation.respond(&response.into(), None::<&[u8]>).await;
//!     }
//! }
//!
//! # if cfg!(miri) {
//! #     return Ok(()); // Miri cannot open sockets.
//! # }
//! # tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//! let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
//! let address = server.local_addr()?;
//! let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
//! let scp = Scp::new(identity).with_service(Archive);
//! let serving = tokio::spawn(server.serve(scp, async {
//!     let _ = stopped.await;
//! }));
//!
//! let mut dataset = Dataset::new();
//! dataset.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
//! dataset.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")?;
//! let instance = Instance::from_dataset(&dataset, TransferSyntax::ExplicitVrLittleEndian)?;
//!
//! let scu = StoreScu::new(identity, "ACME".parse()?, "ARCHIVE".parse()?);
//! let mut run = scu.run(address, [instance]);
//! let outcome = run.next().await.expect("one instance");
//! assert!(outcome.is_stored());
//! assert!(run.next().await.is_none());
//!
//! let _ = stop.send(());
//! serving.await?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! # })?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! ```

mod attributes;
mod directory;
mod instance;
mod run;
mod safe_path;
mod scp;
mod scu;
#[cfg(test)]
mod tests;
mod transcoding;

pub use attributes::{Attributes, CutShort};
pub use directory::{Collision, Directory, Naming, NamingInput, Placement, SopInstanceUid, Stored};
pub use instance::{Instance, InstanceData, InstanceError};
pub use run::{NotSent, Outcome, StoreRun, StoreScu};
pub use safe_path::{SafePath, SafePathError};
pub use scp::{
    CANNOT_UNDERSTAND, COERCION_OF_DATA_ELEMENTS, DATA_SET_DOES_NOT_MATCH_SOP_CLASS,
    DATA_SET_DOES_NOT_MATCH_SOP_CLASS_WARNING, ELEMENTS_DISCARDED, OUT_OF_RESOURCES, Received,
    Storage, StoreHandler, StoreResponse,
};
pub use scu::{ConvertError, StoreError, propose, store};
pub use transcoding::{
    TranscodeFailure, TranscodeRefusal, TranscodedCopy, Transcoding, TranscodingError,
};

pub(in crate::services) use scp::{
    Facts, registry_storage_sop_classes, registry_transfer_syntaxes, store_response,
};
