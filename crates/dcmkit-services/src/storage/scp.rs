//! The Storage SOP Classes as SCP: the service that receives C-STOREs, and the handler an
//! application gives it.

use std::future::Future;
use std::sync::Arc;

use dcmkit_core::Uid;
use dcmkit_dictionary::{transfer_syntaxes, uid_entries, uids};
use dcmkit_net::dimse::{CStoreRq, CStoreRsp, Command, CommandField, Status, StatusClass};
use dcmkit_net::dimse::{ErrorComment, StatusDetail};
use dcmkit_net::negotiation::{AeTitle, ImplementationIdentity};
use dcmkit_net::server::Connection;

use super::NamingInput;
use crate::scp::{Operation, RequestData, Service, SopClass};
use crate::standard_uid;

/// A700H, Refused: Out of resources (PS3.4 Table B.2-1), the first code of A7xx: the instance
/// could not be stored, for want of disk space or because writing it failed.
pub const OUT_OF_RESOURCES: Status = Status::from_code(0xA700);

/// A900H, Error: Data Set does not match SOP Class (PS3.4 Table B.2-1), the first code of A9xx.
pub const DATA_SET_DOES_NOT_MATCH_SOP_CLASS: Status = Status::from_code(0xA900);

/// C000H, Error: Cannot understand (PS3.4 Table B.2-1), the first code of Cxxx.
pub const CANNOT_UNDERSTAND: Status = Status::from_code(0xC000);

/// B000H, Warning: Coercion of Data Elements (PS3.4 Table B.2-1): stored, with some values
/// changed.
pub const COERCION_OF_DATA_ELEMENTS: Status = Status::from_code(0xB000);

/// B007H, Warning: Data Set does not match SOP Class (PS3.4 Table B.2-1): stored all the same.
pub const DATA_SET_DOES_NOT_MATCH_SOP_CLASS_WARNING: Status = Status::from_code(0xB007);

/// B006H, Warning: Elements Discarded (PS3.4 Table B.2-1): stored, without some elements.
pub const ELEMENTS_DISCARDED: Status = Status::from_code(0xB006);

/// What the Storage SCP answers a C-STORE request with: the status of PS3.4 Table B.2-1, and what
/// explains it, Offending Element (0000,0901) and Error Comment (0000,0902) (PS3.7 Annex C).
///
/// A [`Status`] alone converts into one, so a handler can return `Status::SUCCESS.into()`.
///
/// ```
/// use dcmkit_net::dimse::{ErrorComment, Status};
/// use dcmkit_services::storage::{OUT_OF_RESOURCES, StoreResponse};
///
/// let stored = StoreResponse::from(Status::SUCCESS);
/// assert_eq!(stored.status, Status::SUCCESS);
/// let full = StoreResponse::new(OUT_OF_RESOURCES).with_error_comment(ErrorComment::new("disk full")?);
/// assert_eq!(full.detail.error_comment.and_then(|c| c.valid().cloned()), Some(ErrorComment::new("disk full")?));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoreResponse {
    /// The status: Success; a Warning, B000H, B006H or B007H, which says the instance was
    /// stored all the same; or a Failure, A7xx, A9xx, Cxxx (`x` any hexadecimal digit), or one of PS3.7 §9.1.1.1.9, such as
    /// Invalid SOP Instance, 0117H (PS3.4 Table B.2-1).
    pub status: Status,
    /// What explains the status. A detail of [`Detail::Invalid`](dcmkit_net::dimse::Detail)
    /// cannot be sent: the request is answered with Processing failure, 0110H, then.
    pub detail: StatusDetail,
}

impl StoreResponse {
    /// The response with `status`, and no detail.
    #[must_use]
    pub fn new(status: Status) -> Self {
        Self {
            status,
            detail: StatusDetail::new(),
        }
    }

    /// This response, with `detail`.
    #[must_use]
    pub fn with_detail(mut self, detail: StatusDetail) -> Self {
        self.detail = detail;
        self
    }

    /// This response, with an Error Comment (0000,0902).
    #[must_use]
    pub fn with_error_comment(mut self, comment: ErrorComment) -> Self {
        self.detail = self.detail.with_error_comment(comment);
        self
    }
}

impl From<Status> for StoreResponse {
    fn from(status: Status) -> Self {
        Self::new(status)
    }
}

/// A C-STORE request as the Storage SCP receives it: the instance, as its data set arrives, and
/// the facts of its association. What a [`StoreHandler`] is given.
///
/// The data set, [`data`](Self::data), is read as it arrives, straight from the association's
/// receive buffer: never decoded nor encoded again, so whatever the peer sends, conformant or
/// not, compressed or deflated, is what is read, and an instance of any size can be consumed as
/// a stream. What the handler leaves unread is skipped.
#[derive(Debug)]
pub struct Received<'a> {
    connection: Connection,
    calling_ae_title: AeTitle,
    called_ae_title: AeTitle,
    peer_implementation: ImplementationIdentity,
    own_implementation: ImplementationIdentity,
    request: CStoreRq,
    transfer_syntax: Uid,
    data: RequestData<'a>,
}

impl<'a> Received<'a> {
    /// The connection the association is on.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// The AE title of the peer, the Storage SCU: the Calling AE Title of the association.
    #[must_use]
    pub const fn calling_ae_title(&self) -> AeTitle {
        self.calling_ae_title
    }

    /// The AE title the peer called, this SCP's: the Called AE Title of the association.
    #[must_use]
    pub const fn called_ae_title(&self) -> AeTitle {
        self.called_ae_title
    }

    /// The peer's implementation, as its association request announced it (PS3.7 Annex
    /// D.3.3.2): untrusted, possibly malformed.
    #[must_use]
    pub const fn peer_implementation(&self) -> &ImplementationIdentity {
        &self.peer_implementation
    }

    /// This SCP's implementation, as the acceptance of the association announced it: the
    /// identity of the [`Scp`](crate::scp::Scp), unless its
    /// [`AcceptancePolicy`](crate::scp::AcceptancePolicy) changed it. The writer of a file of the
    /// instance (PS3.10 §7.1).
    #[must_use]
    pub const fn own_implementation(&self) -> &ImplementationIdentity {
        &self.own_implementation
    }

    /// The request: Affected SOP Class UID, the abstract syntax of its presentation context;
    /// Affected SOP Instance UID as received, which may be malformed
    /// ([`Name::Invalid`](dcmkit_net::negotiation::Name::Invalid)); Priority; and the Move
    /// Originator of a C-MOVE it is a sub-operation of.
    #[must_use]
    pub const fn request(&self) -> &CStoreRq {
        &self.request
    }

    /// The transfer syntax of the presentation context: that of the data set.
    #[must_use]
    pub const fn transfer_syntax(&self) -> Uid {
        self.transfer_syntax
    }

    /// The data set, read as it arrives, without a copy of the whole. It ends where the data set
    /// does; if the association ends before, reading fails with an error of kind
    /// [`ConnectionAborted`](std::io::ErrorKind::ConnectionAborted).
    pub const fn data(&mut self) -> &mut RequestData<'a> {
        &mut self.data
    }

    /// The facts of this request, without its data set: what a [`Naming`](super::Naming) policy
    /// names a file from.
    #[must_use]
    pub const fn naming_input(&self) -> NamingInput<'_> {
        NamingInput {
            connection: self.connection,
            calling_ae_title: self.calling_ae_title,
            called_ae_title: self.called_ae_title,
            peer_implementation: &self.peer_implementation,
            own_implementation: &self.own_implementation,
            request: &self.request,
            transfer_syntax: self.transfer_syntax,
        }
    }
}

/// What the Storage SCP does with a received instance: the application's part of the Storage
/// SOP Classes as SCP (PS3.4 Annex B).
///
/// An implementation writes `async fn store`, whose future must be [`Send`]: each association is
/// served in a task of its own, on any thread of the runtime. One handler serves every
/// association at once. [`Directory`](super::Directory) is the default: it writes Part-10 files.
///
/// Answering Success says the instance has been stored (PS3.4 §B.2.2): a handler should not do
/// so before what it keeps is safe. Whatever it returns is sent, but for a status that is no
/// Success, Warning or Failure (PS3.7 Annex C), which a C-STORE response cannot have: the request
/// is answered with Processing failure, 0110H, then.
///
/// ```
/// use tokio::io::AsyncReadExt;
///
/// use dcmkit_net::dimse::Status;
/// use dcmkit_services::storage::{Received, StoreHandler, StoreResponse};
///
/// /// Counts the bytes of each data set, and keeps nothing.
/// struct Measure;
///
/// impl StoreHandler for Measure {
///     async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
///         let mut buf = vec![0; 64 * 1024];
///         let mut total = 0;
///         loop {
///             match received.data().read(&mut buf).await {
///                 Ok(0) => break,
///                 Ok(read) => total += read,
///                 Err(_) => return Status::PROCESSING_FAILURE.into(),
///             }
///         }
///         println!("{} from {}: {total} bytes", received.request().sop_instance, received.calling_ae_title());
///         Status::SUCCESS.into()
///     }
/// }
/// ```
pub trait StoreHandler: Send + Sync + 'static {
    /// The response to `received`, a C-STORE request for one of the SOP Classes of the
    /// [`Storage`] service, on a presentation context for it.
    fn store(&self, received: &mut Received<'_>) -> impl Future<Output = StoreResponse> + Send;
}

impl<H: StoreHandler> StoreHandler for Arc<H> {
    fn store(&self, received: &mut Received<'_>) -> impl Future<Output = StoreResponse> + Send {
        H::store(self, received)
    }
}

/// The Storage SOP Classes as SCP: the [`Service`] of an [`Scp`](crate::scp::Scp) that receives
/// C-STOREs, and gives each instance to its [`StoreHandler`].
///
/// By default it serves every Storage SOP Class of the dictionary's registry, retired ones
/// included, as old modalities still send them, each in every transfer syntax of the registry,
/// retired and compressed ones included, as the data set is given as it arrives: Explicit VR
/// Little Endian first, then Implicit VR Little Endian, then the others in the order of their
/// UIDs. The default [`ContextSelector`](crate::scp::ContextSelector) accepts a context with the
/// first of these that it proposes. The builder narrows or extends the set:
/// [`with_sop_classes`](Self::with_sop_classes), [`with_sop_class`](Self::with_sop_class) (a
/// private SOP Class, for example), [`without_sop_class`](Self::without_sop_class) and
/// [`with_transfer_syntaxes`](Self::with_transfer_syntaxes).
///
/// The response to each C-STORE request is the handler's [`StoreResponse`], with the request's
/// Affected SOP Class and Instance UIDs where they are well-formed. The requests the frame refuses
/// before, such as one with a faulty field, never reach the handler: see the [frame](crate::scp).
///
/// A Storage SCP that writes each instance into a directory, with a naming policy of its own: the
/// calling AE title, then the SOP Instance UID. The values come from the peer, and the
/// [`SafePath`](super::SafePath) refuses those that would leave the directory:
///
/// ```
/// use dcmkit_net::dimse::Status;
/// use dcmkit_parser::Implementation;
/// use dcmkit_services::scp::Scp;
/// use dcmkit_services::storage::{Directory, NamingInput, SafePath, Storage, StoreResponse};
///
/// let by_sender = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
///     let uid = input.request.sop_instance.uid().ok_or(Status::INVALID_SOP_INSTANCE)?;
///     let file_name = format!("{uid}.dcm");
///     SafePath::from_components([input.calling_ae_title.as_str(), &file_name])
///         .map_err(|_| Status::PROCESSING_FAILURE.into())
/// };
/// let storage = Storage::new(Directory::new("incoming").with_naming(by_sender));
/// # let identity = Implementation::LIBRARY;
/// let scp = Scp::new(identity).with_service(storage);
/// # let _ = scp;
/// ```
#[derive(Debug, Clone)]
pub struct Storage<H> {
    handler: H,
    sop_classes: Vec<Uid>,
    transfer_syntaxes: Vec<Uid>,
}

impl<H: StoreHandler> Storage<H> {
    /// The service, giving each received instance to `handler`, for every Storage SOP Class of
    /// the registry in every transfer syntax of the registry.
    #[must_use]
    pub fn new(handler: H) -> Self {
        Self {
            handler,
            sop_classes: registry_storage_sop_classes(),
            transfer_syntaxes: registry_transfer_syntaxes(),
        }
    }
}

impl<H> Storage<H> {
    /// This service, serving exactly `sop_classes`, in place of those it served.
    #[must_use]
    pub fn with_sop_classes(mut self, sop_classes: impl IntoIterator<Item = Uid>) -> Self {
        self.sop_classes.clear();
        for sop_class in sop_classes {
            self = self.with_sop_class(sop_class);
        }
        self
    }

    /// This service, serving `sop_class` too: a private Storage SOP Class, for example.
    #[must_use]
    pub fn with_sop_class(mut self, sop_class: Uid) -> Self {
        if !self.sop_classes.contains(&sop_class) {
            self.sop_classes.push(sop_class);
        }
        self
    }

    /// This service, without `sop_class`: its contexts are not accepted, nor its requests
    /// performed.
    #[must_use]
    pub fn without_sop_class(mut self, sop_class: Uid) -> Self {
        self.sop_classes.retain(|known| *known != sop_class);
        self
    }

    /// This service, serving its SOP Classes in `transfer_syntaxes`, the preferred one first, in
    /// place of those of the registry.
    #[must_use]
    pub fn with_transfer_syntaxes(
        mut self,
        transfer_syntaxes: impl IntoIterator<Item = Uid>,
    ) -> Self {
        self.transfer_syntaxes.clear();
        for transfer_syntax in transfer_syntaxes {
            if !self.transfer_syntaxes.contains(&transfer_syntax) {
                self.transfer_syntaxes.push(transfer_syntax);
            }
        }
        self
    }

    /// The handler of the received instances.
    #[must_use]
    pub const fn handler(&self) -> &H {
        &self.handler
    }

    /// The SOP Classes it serves.
    #[must_use]
    pub fn sop_class_uids(&self) -> &[Uid] {
        &self.sop_classes
    }

    /// The transfer syntaxes it serves them in, the preferred one first.
    #[must_use]
    pub fn transfer_syntaxes(&self) -> &[Uid] {
        &self.transfer_syntaxes
    }
}

impl<H: StoreHandler> Service for Storage<H> {
    fn sop_classes(&self) -> Vec<SopClass> {
        self.sop_classes
            .iter()
            .map(|sop_class| SopClass::new(*sop_class, self.transfer_syntaxes.iter().copied()))
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_STORE_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CStoreRq(request) = operation.command().clone() else {
            return; // not possible: the frame gives C-STORE requests only
        };
        let proposal = operation.proposal();
        let calling_ae_title = proposal.calling_ae_title;
        let called_ae_title = proposal.called_ae_title;
        let peer_implementation = proposal.user_information.implementation.clone();
        let own_implementation = operation
            .acceptance()
            .user_information
            .implementation
            .clone();
        let connection = *operation.connection();
        let transfer_syntax = operation.context().transfer_syntax;
        let Some(data) = operation.data() else {
            // Not possible: a C-STORE request without a data set is faulty, and the frame refuses
            // it with Processing failure (PS3.7 §9.3.1.1).
            return;
        };
        let mut received = Received {
            connection,
            calling_ae_title,
            called_ae_title,
            peer_implementation,
            own_implementation,
            request,
            transfer_syntax,
            data,
        };
        let answer = self.handler.store(&mut received).await;
        let request = received.request;
        let status = match answer.status.class() {
            StatusClass::Success | StatusClass::Warning | StatusClass::Failure => answer.status,
            // No status of a C-STORE response (PS3.4 Table B.2-1, PS3.7 §9.1.1.1.9).
            StatusClass::Pending | StatusClass::Cancel | StatusClass::Unassigned => {
                Status::PROCESSING_FAILURE
            }
        };
        let mut response = CStoreRsp::answering(&request, status);
        if status == answer.status {
            response.detail = answer.detail;
        }
        // A detail that cannot be sent is refused before anything is sent, and the frame
        // answers with Processing failure. Any other error is one of the association, which is
        // over.
        let _ = operation.respond(&response.into(), None::<&[u8]>).await;
    }
}

/// Every Storage SOP Class of the registry, retired ones included, in the order of their UIDs.
fn registry_storage_sop_classes() -> Vec<Uid> {
    uid_entries()
        .iter()
        .filter(|entry| entry.is_storage_sop_class())
        .filter_map(|entry| Uid::new(entry.value).ok())
        .collect()
}

/// Every transfer syntax of the registry: Explicit VR Little Endian, Implicit VR Little Endian,
/// then the others in the order of their UIDs.
fn registry_transfer_syntaxes() -> Vec<Uid> {
    let ours = [
        standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
        standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
    ];
    let others = transfer_syntaxes()
        .filter_map(|entry| Uid::new(entry.value).ok())
        .filter(|uid| !ours.contains(uid));
    ours.into_iter().chain(others).collect()
}

#[cfg(test)]
mod tests {
    use dcmkit_dictionary::{sop_class, uids};

    use super::{Storage, StoreHandler, registry_storage_sop_classes, registry_transfer_syntaxes};
    use crate::scp::Service;
    use crate::standard_uid;
    use crate::storage::Received;
    use crate::storage::StoreResponse;

    struct Nothing;

    impl StoreHandler for Nothing {
        async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
            dcmkit_net::dimse::Status::SUCCESS.into()
        }
    }

    // Covers: REQ-SVC-0002
    #[test]
    fn every_storage_sop_class_in_every_transfer_syntax_by_default() {
        let storage = Storage::new(Nothing);
        let sop_classes = storage.sop_classes();
        let registry = registry_storage_sop_classes();
        assert_eq!(sop_classes.len(), registry.len());
        assert!(registry.len() > 100);
        // A retired one is served too.
        let retired = standard_uid(uids::ULTRASOUND_IMAGE_STORAGE_RETIRED);
        assert!(registry.contains(&retired));
        assert!(sop_class(retired.as_str()).is_some_and(|entry| entry.retired));
        // Not a SOP Class of another service.
        assert!(!registry.contains(&standard_uid(uids::VERIFICATION)));

        let transfer_syntaxes = registry_transfer_syntaxes();
        assert_eq!(
            transfer_syntaxes[..2],
            [
                standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)
            ]
        );
        assert!(transfer_syntaxes.contains(&standard_uid(uids::JPEG_BASELINE8_BIT)));
        assert!(
            transfer_syntaxes.contains(&standard_uid(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN))
        );
        assert!(transfer_syntaxes[2..].is_sorted_by_key(|uid| uid.as_str().to_owned()));
        for sop_class in &sop_classes {
            assert_eq!(sop_class.transfer_syntaxes, transfer_syntaxes);
        }
    }

    #[test]
    fn the_builder_narrows_and_extends_the_set() {
        let ct = standard_uid(uids::CT_IMAGE_STORAGE);
        let mr = standard_uid(uids::MR_IMAGE_STORAGE);
        let private = dcmkit_core::Uid::new("1.2.826.0.1.3680043.9.9999.541.1").expect("a UID");
        let explicit = standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let storage = Storage::new(Nothing)
            .with_sop_classes([ct, mr, ct])
            .with_sop_class(private)
            .without_sop_class(mr)
            .with_transfer_syntaxes([explicit, explicit]);
        assert_eq!(storage.sop_class_uids(), [ct, private]);
        assert_eq!(storage.transfer_syntaxes(), [explicit]);
        let served: Vec<_> = storage
            .sop_classes()
            .into_iter()
            .map(|sop_class| (sop_class.abstract_syntax, sop_class.transfer_syntaxes))
            .collect();
        assert_eq!(served, [(ct, vec![explicit]), (private, vec![explicit])]);
    }
}
