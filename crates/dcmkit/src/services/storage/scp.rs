//! The Storage SOP Classes as SCP: the service that receives C-STOREs, and the handler an
//! application gives it.

use std::future::Future;
use std::sync::Arc;

use crate::core::{Uid, Vr};
use crate::dictionary::{tags, transfer_syntaxes, uid_entries, uids};
use crate::encoding::{EncodeError, EncodeOptions, TransferSyntax};
use crate::net::dimse::{CStoreRq, CStoreRsp, Command, CommandField, Status, StatusClass};
use crate::net::dimse::{ErrorComment, StatusDetail};
use crate::net::negotiation::{
    AeTitle, AssociationAccept, AssociationRequest, ImplementationIdentity,
};
use crate::net::server::Connection;
use crate::object::{DataElement, Dataset, DicomFile};
use crate::parser::encode_dataset;

use super::attributes::NO_ATTRIBUTES;
use super::{NamingInput, SafePathError};
use crate::services::scp::{Operation, RequestData, Service, SopClass};
use crate::services::standard_uid;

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
/// use dcmkit::net::dimse::{ErrorComment, Status};
/// use dcmkit::services::storage::{OUT_OF_RESOURCES, StoreResponse};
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
    /// What explains the status. A detail of [`Detail::Invalid`](crate::net::dimse::Detail)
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

    /// Whether the response says the instance is stored: its status is Success, or a Warning,
    /// such as Coercion of Data Elements, B000H, by which the instance is stored all the same
    /// (PS3.4 Table B.2-1, PS3.7 Annex C).
    ///
    /// ```
    /// use dcmkit::net::dimse::Status;
    /// use dcmkit::services::storage::{ELEMENTS_DISCARDED, OUT_OF_RESOURCES, StoreResponse};
    ///
    /// assert!(StoreResponse::from(Status::SUCCESS).is_stored());
    /// assert!(StoreResponse::from(ELEMENTS_DISCARDED).is_stored());
    /// assert!(!StoreResponse::from(OUT_OF_RESOURCES).is_stored());
    /// ```
    #[must_use]
    pub const fn is_stored(&self) -> bool {
        matches!(
            self.status.class(),
            StatusClass::Success | StatusClass::Warning
        )
    }
}

impl From<Status> for StoreResponse {
    fn from(status: Status) -> Self {
        Self::new(status)
    }
}

/// A path that is not safe refuses the request with Processing failure, 0110H (PS3.7 §C.5.21,
/// §9.1.1.1.9), and no detail: the error names what the peer sent, which the response does not
/// echo. So a [`Naming`](super::Naming) policy returns it with `?`.
///
/// ```
/// use dcmkit::net::dimse::Status;
/// use dcmkit::services::storage::{SafePath, StoreResponse};
///
/// let refused = StoreResponse::from(SafePath::new("../x").expect_err("unsafe"));
/// assert_eq!(refused.status, Status::PROCESSING_FAILURE);
/// ```
impl From<SafePathError> for StoreResponse {
    fn from(_: SafePathError) -> Self {
        Self::new(Status::PROCESSING_FAILURE)
    }
}

/// A C-STORE request as the Storage SCP receives it: the instance, as its data set arrives, and
/// the facts of its association. What a [`StoreHandler`] is given.
///
/// The Storage SCP is the [`Storage`] service of an [`Scp`](crate::services::scp::Scp), which
/// accepted the association, or the SCU of a C-GET, which requested it and receives the instances
/// it retrieves on it (PS3.4 §C.4.3.2.1): [`peer_ae_title`](Self::peer_ae_title) and
/// [`own_ae_title`](Self::own_ae_title) name the peer, the Storage SCU, and this side for both,
/// where [`calling_ae_title`](Self::calling_ae_title) and
/// [`called_ae_title`](Self::called_ae_title) are the association's titles as they are.
///
/// The data set, [`data`](Self::data), is read as it arrives, straight from the association's
/// receive buffer: never decoded nor encoded again, so whatever the peer sends, conformant or
/// not, compressed or deflated, is what is read, and an instance of any size can be consumed as
/// a stream. What the handler leaves unread is skipped.
#[derive(Debug)]
pub struct Received<'a> {
    facts: Facts,
    request: CStoreRq,
    transfer_syntax: Uid,
    data: RequestData<'a>,
}

/// The facts of an association a [`Received`] gives, whichever side requested it.
#[derive(Debug, Clone)]
pub(in crate::services) struct Facts {
    connection: Connection,
    calling_ae_title: AeTitle,
    called_ae_title: AeTitle,
    /// Whether this side, the Storage SCP, requested the association: the SCU of a C-GET.
    requestor: bool,
    peer_implementation: ImplementationIdentity,
    own_implementation: ImplementationIdentity,
}

impl Facts {
    /// The facts of the association of `proposal` and `acceptance`, on `connection`, which this
    /// side requested if `requestor`.
    pub(in crate::services) fn of(
        connection: Connection,
        proposal: &AssociationRequest,
        acceptance: &AssociationAccept,
        requestor: bool,
    ) -> Self {
        let requested = proposal.user_information.implementation.clone();
        let accepted = acceptance.user_information.implementation.clone();
        let (peer_implementation, own_implementation) = if requestor {
            (accepted, requested)
        } else {
            (requested, accepted)
        };
        Self {
            connection,
            calling_ae_title: proposal.calling_ae_title,
            called_ae_title: proposal.called_ae_title,
            requestor,
            peer_implementation,
            own_implementation,
        }
    }

    /// The AE title of the peer: the called one where this side requested the association.
    const fn peer_ae_title(&self) -> AeTitle {
        if self.requestor {
            self.called_ae_title
        } else {
            self.calling_ae_title
        }
    }

    /// This side's AE title: the calling one where it requested the association.
    const fn own_ae_title(&self) -> AeTitle {
        if self.requestor {
            self.calling_ae_title
        } else {
            self.called_ae_title
        }
    }
}

impl<'a> Received<'a> {
    /// The request `request`, on a context in `transfer_syntax`, of an association of `facts`,
    /// its data set read from `data`.
    pub(in crate::services) const fn new(
        facts: Facts,
        request: CStoreRq,
        transfer_syntax: Uid,
        data: RequestData<'a>,
    ) -> Self {
        Self {
            facts,
            request,
            transfer_syntax,
            data,
        }
    }

    /// The request, once the handler is done with it.
    pub(in crate::services) fn into_request(self) -> CStoreRq {
        self.request
    }

    /// The connection the association is on. On the SCU of a C-GET, where no server accepted
    /// it, the one its [`GetOptions`](crate::services::query_retrieve::GetOptions) give.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.facts.connection
    }

    /// The Calling AE Title of the association: the peer's, the Storage SCU's, where the peer
    /// requested it; this side's on the SCU of a C-GET. [`peer_ae_title`](Self::peer_ae_title)
    /// is the peer's either way.
    #[must_use]
    pub const fn calling_ae_title(&self) -> AeTitle {
        self.facts.calling_ae_title
    }

    /// The Called AE Title of the association: this side's, where the peer requested it; the
    /// peer's on the SCU of a C-GET. [`own_ae_title`](Self::own_ae_title) is this side's either
    /// way.
    #[must_use]
    pub const fn called_ae_title(&self) -> AeTitle {
        self.facts.called_ae_title
    }

    /// The AE title of the peer, the Storage SCU that sends the instance: the Calling AE Title of
    /// an association the peer requested, the Called AE Title of one this side requested, as the
    /// SCU of a C-GET does (PS3.4 §C.4.3.2.1).
    #[must_use]
    pub const fn peer_ae_title(&self) -> AeTitle {
        self.facts.peer_ae_title()
    }

    /// This side's AE title, the Storage SCP's: the Called AE Title of an association the peer
    /// requested, the Calling AE Title of one this side requested.
    #[must_use]
    pub const fn own_ae_title(&self) -> AeTitle {
        self.facts.own_ae_title()
    }

    /// The peer's implementation, as its association request, or on the SCU of a C-GET its
    /// acceptance, announced it (PS3.7 Annex D.3.3.2): untrusted, possibly malformed.
    #[must_use]
    pub const fn peer_implementation(&self) -> &ImplementationIdentity {
        &self.facts.peer_implementation
    }

    /// This side's implementation, the writer of a file of the instance (PS3.10 §7.1): as the
    /// acceptance of the association announced it, the identity of the
    /// [`Scp`](crate::services::scp::Scp) unless its
    /// [`AcceptancePolicy`](crate::services::scp::AcceptancePolicy) changed it; on the SCU of a
    /// C-GET, as its association request did.
    #[must_use]
    pub const fn own_implementation(&self) -> &ImplementationIdentity {
        &self.facts.own_implementation
    }

    /// The request: Affected SOP Class UID, the abstract syntax of its presentation context;
    /// Affected SOP Instance UID as received, which may be malformed
    /// ([`Name::Invalid`](crate::net::negotiation::Name::Invalid)); Priority; and the Move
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
    /// names a file from, without [`attributes`](NamingInput::attributes), which
    /// [`Directory`](super::Directory) reads where it is asked to.
    #[must_use]
    pub const fn naming_input(&self) -> NamingInput<'_> {
        NamingInput {
            connection: self.facts.connection,
            calling_ae_title: self.facts.calling_ae_title,
            called_ae_title: self.facts.called_ae_title,
            peer_ae_title: self.facts.peer_ae_title(),
            own_ae_title: self.facts.own_ae_title(),
            peer_implementation: &self.facts.peer_implementation,
            own_implementation: &self.facts.own_implementation,
            request: &self.request,
            transfer_syntax: self.transfer_syntax,
            attributes: &NO_ATTRIBUTES,
        }
    }

    /// The start of a Part-10 file of this instance, which its data set, as it arrives, completes
    /// (PS3.10 §7.1, Table 7.1-1): the File Preamble, 128 bytes of zeros, the prefix `DICM`, and
    /// the File Meta Information, in Explicit VR Little Endian. What [`Directory`](super::Directory)
    /// writes, for a [`StoreHandler`] that writes files of its own. The File Meta Information has:
    ///
    /// - File Meta Information Group Length (0002,0000) and Version (0002,0001), `00H 01H`;
    /// - Media Storage SOP Class and Instance UID (0002,0002), (0002,0003): the request's Affected
    ///   SOP Class and Instance UIDs, as received ([`request`](Self::request));
    /// - Transfer Syntax UID (0002,0010): that of the presentation context
    ///   ([`transfer_syntax`](Self::transfer_syntax));
    /// - Implementation Class UID (0002,0012) and Version Name (0002,0013): this side's, the
    ///   writer's, as the association announced it ([`own_implementation`](Self::own_implementation));
    /// - Source and Sending Application Entity Title (0002,0016), (0002,0017): the peer's AE title
    ///   ([`peer_ae_title`](Self::peer_ae_title)), the calling one where the peer requested the
    ///   association, the called one on the SCU of a C-GET; Receiving Application Entity Title
    ///   (0002,0018): this side's ([`own_ae_title`](Self::own_ae_title)).
    ///
    /// Each value is padded to an even length, a UI with 00H, an AE and an SH with 20H
    /// (PS3.5 §6.2).
    ///
    /// ```
    /// use tokio::io::AsyncReadExt;
    ///
    /// use dcmkit::net::dimse::Status;
    /// use dcmkit::services::storage::{Received, StoreHandler, StoreResponse};
    ///
    /// /// Keeps each instance in memory, as a Part-10 file.
    /// struct InMemory;
    ///
    /// impl StoreHandler for InMemory {
    ///     async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
    ///         let Ok(mut file) = received.file_header() else {
    ///             return Status::PROCESSING_FAILURE.into();
    ///         };
    ///         if received.data().read_to_end(&mut file).await.is_err() {
    ///             return Status::PROCESSING_FAILURE.into();
    ///         }
    ///         // Kept somewhere safe before it is answered with Success.
    ///         Status::SUCCESS.into()
    ///     }
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// The error of the encoder, where a value is too long for its element's 16-bit length field
    /// (PS3.5 §7.1.2): an Affected SOP Instance UID of the request, as received, of 64 KiB, for
    /// example.
    pub fn file_header(&self) -> Result<Vec<u8>, EncodeError> {
        let request = &self.request;
        let own = &self.facts.own_implementation;
        // The peer sent the instance, whichever side requested the association: on the SCU of a
        // C-GET, it is the called AE.
        let source = self.peer_ae_title();
        let receiving = self.own_ae_title();
        let mut meta = Dataset::new();
        let elements = [
            (
                tags::FILE_META_INFORMATION_VERSION,
                Vr::Ob,
                &[0x00, 0x01][..],
            ),
            (
                tags::MEDIA_STORAGE_SOP_CLASS_UID,
                Vr::Ui,
                request.sop_class.as_bytes(),
            ),
            (
                tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
                Vr::Ui,
                request.sop_instance.as_bytes(),
            ),
            (
                tags::TRANSFER_SYNTAX_UID,
                Vr::Ui,
                self.transfer_syntax.as_bytes(),
            ),
            (
                tags::IMPLEMENTATION_CLASS_UID,
                Vr::Ui,
                own.class_uid.as_bytes(),
            ),
            (
                tags::SOURCE_APPLICATION_ENTITY_TITLE,
                Vr::Ae,
                source.as_str().as_bytes(),
            ),
            (
                tags::SENDING_APPLICATION_ENTITY_TITLE,
                Vr::Ae,
                source.as_str().as_bytes(),
            ),
            (
                tags::RECEIVING_APPLICATION_ENTITY_TITLE,
                Vr::Ae,
                receiving.as_str().as_bytes(),
            ),
        ];
        for (tag, vr, value) in elements {
            meta.insert(DataElement::bytes(tag, vr, value));
        }
        if let Some(version_name) = own.version_name.as_deref() {
            meta.insert(DataElement::bytes(
                tags::IMPLEMENTATION_VERSION_NAME,
                Vr::Sh,
                version_name,
            ));
        }
        let mut group = Vec::new();
        encode_dataset(
            &meta,
            TransferSyntax::ExplicitVrLittleEndian,
            EncodeOptions::new(),
            &mut group,
        )?;
        let group_length = u32::try_from(group.len()).unwrap_or(u32::MAX);
        let mut header = vec![0; DicomFile::PREAMBLE_LEN];
        header.extend_from_slice(b"DICM");
        let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
        header.extend_from_slice(&tag.group.to_le_bytes());
        header.extend_from_slice(&tag.element.to_le_bytes());
        header.extend_from_slice(Vr::Ul.code().as_bytes());
        header.extend_from_slice(&4_u16.to_le_bytes());
        header.extend_from_slice(&group_length.to_le_bytes());
        header.extend_from_slice(&group);
        Ok(header)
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
/// use dcmkit::net::dimse::Status;
/// use dcmkit::services::storage::{Received, StoreHandler, StoreResponse};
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

/// The Storage SOP Classes as SCP: the [`Service`] of an [`Scp`](crate::services::scp::Scp) that
/// receives C-STOREs, and gives each instance to its [`StoreHandler`].
///
/// By default it serves every Storage SOP Class of the dictionary's registry, retired ones
/// included, as old modalities still send them, each in every transfer syntax of the registry,
/// retired and compressed ones included, as the data set is given as it arrives: Explicit VR
/// Little Endian first, then Implicit VR Little Endian, then the others in the order of their
/// UIDs. The default [`ContextSelector`](crate::services::scp::ContextSelector) accepts a context
/// with the first of these that it proposes. The builder narrows or extends the set:
/// [`with_sop_classes`](Self::with_sop_classes), [`with_sop_class`](Self::with_sop_class) (a
/// private SOP Class, for example), [`without_sop_class`](Self::without_sop_class) and
/// [`with_transfer_syntaxes`](Self::with_transfer_syntaxes).
///
/// The response to each C-STORE request is the handler's [`StoreResponse`], with the request's
/// Affected SOP Class and Instance UIDs where they are well-formed. The requests the frame refuses
/// before, such as one with a faulty field, never reach the handler: see the
/// [frame](crate::services::scp).
///
/// A Storage SCP that writes each instance into a directory, with a naming policy of its own: the
/// calling AE title, then the SOP Instance UID. The values come from the peer, and the
/// [`SafePath`](super::SafePath) refuses those that would leave the directory, and with them the
/// instance, with Processing failure, 0110H:
///
/// ```
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::scp::Scp;
/// use dcmkit::services::storage::{Directory, NamingInput, SafePath, Storage, StoreResponse};
///
/// let by_sender = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
///     let file_name = format!("{}.dcm", input.sop_instance_text()?);
///     Ok(SafePath::from_components([input.calling_ae_title.as_str(), &file_name])?)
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
        let facts = Facts::of(
            *operation.connection(),
            operation.proposal(),
            operation.acceptance(),
            false,
        );
        let transfer_syntax = operation.context().transfer_syntax;
        let Some(data) = operation.data() else {
            // Not possible: a C-STORE request without a data set is faulty, and the frame refuses
            // it with Processing failure (PS3.7 §9.3.1.1).
            return;
        };
        let mut received = Received::new(facts, request, transfer_syntax, data);
        let answer = self.handler.store(&mut received).await;
        let response = store_response(&received.into_request(), answer);
        // A detail that cannot be sent is refused before anything is sent, and the frame
        // answers with Processing failure. Any other error is one of the association, which is
        // over.
        let _ = operation.respond(&response.into(), None::<&[u8]>).await;
    }
}

/// The C-STORE response to `request` that sends `answer`, a handler's: its status and detail;
/// Processing failure, 0110H, for a status no C-STORE response can have (PS3.4 Table B.2-1,
/// PS3.7 §9.1.1.1.9), a Pending or a Cancel one.
pub(in crate::services) fn store_response(request: &CStoreRq, answer: StoreResponse) -> CStoreRsp {
    let status = match answer.status.class() {
        StatusClass::Success | StatusClass::Warning | StatusClass::Failure => answer.status,
        StatusClass::Pending | StatusClass::Cancel | StatusClass::Unassigned => {
            Status::PROCESSING_FAILURE
        }
    };
    let mut response = CStoreRsp::answering(request, status);
    if status == answer.status {
        response.detail = answer.detail;
    }
    response
}

/// Every Storage SOP Class of the registry, retired ones included, in the order of their UIDs.
pub(in crate::services) fn registry_storage_sop_classes() -> Vec<Uid> {
    uid_entries()
        .iter()
        .filter(|entry| entry.is_storage_sop_class())
        .filter_map(|entry| Uid::new(entry.value).ok())
        .collect()
}

/// Every transfer syntax of the registry: Explicit VR Little Endian, Implicit VR Little Endian,
/// then the others in the order of their UIDs.
pub(in crate::services) fn registry_transfer_syntaxes() -> Vec<Uid> {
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
    use crate::dictionary::{sop_class, uids};

    use super::{Storage, StoreHandler, registry_storage_sop_classes, registry_transfer_syntaxes};
    use crate::services::scp::Service;
    use crate::services::standard_uid;
    use crate::services::storage::Received;
    use crate::services::storage::StoreResponse;

    struct Nothing;

    impl StoreHandler for Nothing {
        async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
            crate::net::dimse::Status::SUCCESS.into()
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
        let private = crate::core::Uid::new("1.2.826.0.1.3680043.9.9999.541.1").expect("a UID");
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

    // Covers: REQ-SVC-0006
    #[test]
    fn a_response_says_stored_for_success_and_every_warning() {
        use crate::net::dimse::Status;

        use super::{
            CANNOT_UNDERSTAND, COERCION_OF_DATA_ELEMENTS, DATA_SET_DOES_NOT_MATCH_SOP_CLASS,
            DATA_SET_DOES_NOT_MATCH_SOP_CLASS_WARNING, ELEMENTS_DISCARDED, OUT_OF_RESOURCES,
        };

        // PS3.4 Table B.2-1: Success and the Warnings store; the Failures do not.
        for status in [
            Status::SUCCESS,
            COERCION_OF_DATA_ELEMENTS,
            DATA_SET_DOES_NOT_MATCH_SOP_CLASS_WARNING,
            ELEMENTS_DISCARDED,
        ] {
            assert!(StoreResponse::from(status).is_stored(), "{status}");
        }
        for status in [
            OUT_OF_RESOURCES,
            DATA_SET_DOES_NOT_MATCH_SOP_CLASS,
            CANNOT_UNDERSTAND,
            Status::PROCESSING_FAILURE,
            Status::INVALID_SOP_INSTANCE,
            Status::SOP_CLASS_NOT_SUPPORTED,
            Status::CANCEL,
            Status::from_code(0xFF00),
        ] {
            assert!(!StoreResponse::from(status).is_stored(), "{status}");
        }
        // Every code: stored exactly for 0000H and the Warning codes of PS3.7 Annex C.
        for code in 0..=u16::MAX {
            let warning = matches!(code, 0x0001 | 0x0107 | 0x0116 | 0xB000..=0xBFFF);
            assert_eq!(
                StoreResponse::from(Status::from_code(code)).is_stored(),
                code == 0 || warning,
                "{code:04X}"
            );
        }
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn an_unsafe_path_is_a_processing_failure_without_detail() {
        use crate::net::dimse::{Status, StatusDetail};

        use crate::services::storage::SafePath;

        for hostile in ["../x", "a//b", "CON", "a:b", ""] {
            let error = SafePath::new(hostile).expect_err("unsafe");
            let response = StoreResponse::from(error);
            assert_eq!(response.status, Status::PROCESSING_FAILURE, "{hostile:?}");
            assert_eq!(response.detail, StatusDetail::new(), "{hostile:?}");
        }
    }
}
