//! DICOM service classes (PS3.4) over the associations of `dcmkit-net`.
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::services` with its feature `tokio`.
//!
//! Each service class has a module, with both roles: the SCU as functions on an
//! [`Association`](crate::net::association::Association), the SCP as a
//! [`Service`](scp::Service) that plugs into the frame of the SCP, [`scp`], whose behavior an
//! application supplies through a trait of `async fn`s.
//!
//! - [`scp`]: the frame of an SCP, [`Scp`](scp::Scp), a [`Handler`](crate::net::server::Handler)
//!   for the [`Server`](crate::net::server::Server) that answers associations and dispatches each
//!   request to the service of its SOP Class, with the hooks that decide how.
//! - [`verification`]: the Verification Service Class (PS3.4 Annex A), C-ECHO.
//! - [`storage`]: the Storage Service Class (PS3.4 Annex B), C-STORE, as SCU, stored data sets
//!   sent as they are stored, and as SCP, received instances given to an asynchronous handler,
//!   by default written into a directory as Part-10 files.
//! - [`query_retrieve`]: C-FIND, C-MOVE and C-GET of the Query/Retrieve Service Class (PS3.4
//!   Annex C), for the Patient Root and Study Root models. C-FIND as SCU, the matches streamed as
//!   they arrive, and as SCP, typed queries given to an asynchronous handler, by default one that
//!   matches records held in memory; C-MOVE as SCU, the progress of the sub-operations streamed,
//!   and as SCP, the instances an asynchronous handler names sent to the Move Destination an AE
//!   registry resolves, over Storage associations of their own; C-GET as SCU, the instances
//!   received on the same association given to the Storage SCP's handler, and as SCP, those an
//!   asynchronous handler names sent back on it.
//!
//! The services run on tokio, as `dcmkit-net`'s associations do.
//!
//! # Examples
//!
//! A Verification SCP on a server, the defaults of [`Scp`](scp::Scp), and a C-ECHO from an SCU:
//!
//! ```
//! use dcmkit::core::Uid;
//! use dcmkit::dictionary::uids;
//! use dcmkit::net::association::{Association, AssociationOptions};
//! use dcmkit::net::dimse::Status;
//! use dcmkit::net::negotiation::{AssociationRequest, ProposedContext};
//! use dcmkit::net::server::{Server, ServerOptions};
//! use dcmkit::parser::Implementation;
//! use dcmkit::services::scp::Scp;
//! use dcmkit::services::verification;
//!
//! # if cfg!(miri) {
//! #     return Ok(()); // Miri cannot open sockets.
//! # }
//! # tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
//! let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
//!
//! // The SCP, on port 0: the operating system chooses one.
//! let server = Server::bind("127.0.0.1:0", ServerOptions::new()).await?;
//! let address = server.local_addr()?;
//! let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
//! let serving = tokio::spawn(server.serve(Scp::new(identity), async {
//!     let _ = stopped.await;
//! }));
//!
//! // The SCU.
//! let verification = Uid::new(uids::VERIFICATION)?;
//! let implicit = Uid::new(uids::IMPLICIT_VR_LITTLE_ENDIAN)?;
//! let contexts = ProposedContext::numbered([(verification, [implicit])])?;
//! let request = AssociationRequest::new("ECHO_SCP".parse()?, "ACME".parse()?, identity, contexts);
//! let mut association =
//!     Association::connect(address, request, &AssociationOptions::new()).await?;
//! let response = verification::echo(&mut association).await?;
//! assert_eq!(response.status, Status::SUCCESS);
//! association.release().await?;
//!
//! let _ = stop.send(());
//! serving.await?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! # })?;
//! # Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
//! ```

pub mod query_retrieve;
pub mod scp;
pub mod storage;
pub mod verification;

use crate::core::Uid;

/// A UID of the registry. Evaluated at compile time: an invalid one fails the build.
const fn standard_uid(uid: &str) -> Uid {
    match Uid::new(uid) {
        Ok(uid) => uid,
        Err(_) => panic!("not a UID"),
    }
}
