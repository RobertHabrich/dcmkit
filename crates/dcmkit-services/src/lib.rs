//! DICOM service classes (PS3.4) over the associations of `dcmkit-net`.
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::services` with its feature `tokio`.
//!
//! Each service class has a module, with both roles: the SCU as functions on an
//! [`Association`](dcmkit_net::association::Association), the SCP as a
//! [`Handler`](dcmkit_net::server::Handler) for the [`Server`](dcmkit_net::server::Server), whose
//! behavior an application supplies through a trait of `async fn`s.
//!
//! - [`verification`]: the Verification Service Class (PS3.4 Annex A), C-ECHO.
//!
//! The services run on tokio, as `dcmkit-net`'s associations do.
//!
//! # Examples
//!
//! A Verification SCP on a server, and a C-ECHO from an SCU:
//!
//! ```
//! use dcmkit_core::Uid;
//! use dcmkit_dictionary::uids;
//! use dcmkit_net::association::{Association, AssociationOptions};
//! use dcmkit_net::dimse::Status;
//! use dcmkit_net::negotiation::{AssociationRequest, ProposedContext};
//! use dcmkit_net::server::{Server, ServerOptions};
//! use dcmkit_parser::Implementation;
//! use dcmkit_services::verification::{self, VerificationScp};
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
//! let serving = tokio::spawn(server.serve(VerificationScp::new(identity), async {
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

pub mod verification;
