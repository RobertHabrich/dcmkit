//! C-GET: the SCU against the SCP over 127.0.0.1, the instances coming back on the same
//! association: all the sub-operations succeeding, some failing or warning, an instance without
//! a presentation context, one converted between Explicit and Implicit VR Little Endian for the
//! context there is or sent as stored only, role selections refused in part and in whole, cancel,
//! a C-STORE the SCU refuses, the default handler on the SCU, and the negotiation of the SCP,
//! whose services name the SOP Classes they invoke.
//!
//! The timers are real, and short: a paused clock would run ahead while the runtime waits for a
//! socket.

// Under Miri, which runs code many times slower, the real timers of these tests would run out
// before what they wait for, and it cannot open sockets; the library has no `unsafe` for it to
// check.
#![cfg(not(miri))]

use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dcmkit::core::{Tag, Uid, UidError, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::net::association::{
    Association, AssociationOptions, Incoming, Message, Received as Inbound,
};
use dcmkit::net::dimse::{
    CEchoRq, CGetRsp, CStoreRq, Command, CommandField, Priority, Status, StatusClass, SubOperations,
};
use dcmkit::net::negotiation::{
    AeTitle, Answer, AssociationRequest, ContextResult, Name, ProposedContext, RoleSelection, Roles,
};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{Implementation, ReadOptions, WriteOptions, read_file_with, write_file};
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{
    self, Conversion, Get, GetContexts, GetError, GetOptions, OUT_OF_RESOURCES_SUB_OPERATIONS,
    Records, RetrieveCommand, RetrieveFailure, RetrieveHandler, RetrieveRequest,
    SUB_OPERATIONS_WARNING, UNABLE_TO_PROCESS, get_sop_class,
};
use dcmkit::services::scp::{Operation, Scp, Service, SopClass};
use dcmkit::services::storage::{
    ConvertError, Directory, Instance, NotSent, Outcome, Received, Storage, StoreError,
    StoreHandler, StoreResponse,
};
use tokio::io::AsyncReadExt;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(30);

/// The AE title of the C-GET SCU.
const VIEWER: &str = "VIEWER";
/// The AE title of the C-GET SCP.
const ARCHIVE: &str = "ARCHIVE";

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn title(title: &str) -> AeTitle {
    title.parse().expect("an AE title")
}

/// A made-up UID under a test root, numbered `n`.
fn made_up(n: usize) -> Uid {
    uid(&format!("1.2.826.0.1.3680043.9.9999.544.{n}"))
}

fn explicit() -> Uid {
    uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)
}

fn implicit() -> Uid {
    uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)
}

fn jpeg() -> Uid {
    uid(uids::JPEG_BASELINE8_BIT)
}

fn ct() -> Uid {
    uid(uids::CT_IMAGE_STORAGE)
}

fn mr() -> Uid {
    uid(uids::MR_IMAGE_STORAGE)
}

fn study_root() -> Uid {
    get_sop_class(Model::StudyRoot).expect("served")
}

fn identity() -> Implementation {
    Implementation::new("1.2.826.0.1.3680043.9.9999.544", "ACME_544").expect("an identity")
}

fn scu_identity() -> Implementation {
    Implementation::new("1.2.826.0.1.3680043.9.9999.544.1", "ACME_SCU").expect("an identity")
}

/// Runs `future`, failing the test if it takes longer than [`PATIENCE`].
async fn soon<F: Future>(future: F) -> F::Output {
    timeout(PATIENCE, future).await.expect("in time")
}

/// The study every instance of these tests is in.
fn study() -> Uid {
    made_up(1000)
}

/// A data set of the study, of SOP Class `sop_class` and SOP Instance `made_up(n)`.
fn record(sop_class: Uid, n: usize) -> Dataset<'static> {
    let mut record = Dataset::new();
    record.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, b"P1".to_vec()));
    record
        .set_uid(tags::STUDY_INSTANCE_UID, study().as_str())
        .expect("a UID");
    record
        .set_uid(tags::SERIES_INSTANCE_UID, made_up(2000).as_str())
        .expect("a UID");
    record
        .set_uid(tags::SOP_CLASS_UID, sop_class.as_str())
        .expect("a UID");
    record
        .set_uid(tags::SOP_INSTANCE_UID, made_up(n).as_str())
        .expect("a UID");
    record.insert(DataElement::bytes(tags::MODALITY, Vr::Cs, b"CT".to_vec()));
    record
}

/// `count` CT records of the study, numbered 1 to `count`.
fn records(count: usize) -> Records {
    Records::new((1..=count).map(|n| record(ct(), n)))
}

/// A STUDY query of the study.
fn study_query() -> Query {
    Query::new(Model::StudyRoot, Level::Study).with_key(
        Key::new(
            tags::STUDY_INSTANCE_UID,
            Vr::Ui,
            Matching::Single(KeyValue::Text(study().as_str().into())),
        )
        .expect("a key"),
    )
}

/// The encoded data set of `instance`.
async fn bytes_of(instance: &Instance) -> Vec<u8> {
    let mut bytes = Vec::new();
    instance
        .data()
        .await
        .expect("its data")
        .read_to_end(&mut bytes)
        .await
        .expect("read");
    bytes
}

/// An instance the SCU kept, and the facts it was given with it.
#[derive(Debug, Clone)]
struct Kept {
    request: CStoreRq,
    calling_ae_title: AeTitle,
    called_ae_title: AeTitle,
    peer_ae_title: AeTitle,
    own_ae_title: AeTitle,
    peer_class_uid: String,
    own_class_uid: String,
    transfer_syntax: Uid,
    data: Vec<u8>,
}

/// The SCU's store handler: keeps what it receives, and answers each instance with the status
/// `status` gives for its SOP Instance UID.
#[derive(Clone)]
struct Keep {
    kept: Arc<Mutex<Vec<Kept>>>,
    status: Arc<dyn Fn(Uid) -> Status + Send + Sync>,
}

impl Keep {
    fn new() -> Self {
        Self {
            kept: Arc::default(),
            status: Arc::new(|_| Status::SUCCESS),
        }
    }

    fn with_status(mut self, status: impl Fn(Uid) -> Status + Send + Sync + 'static) -> Self {
        self.status = Arc::new(status);
        self
    }

    fn kept(&self) -> Vec<Kept> {
        self.kept.lock().expect("not poisoned").clone()
    }
}

impl StoreHandler for Keep {
    async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
        let mut data = Vec::new();
        received
            .data()
            .read_to_end(&mut data)
            .await
            .expect("the data set");
        let request = received.request().clone();
        let sop_instance = request.sop_instance.uid().expect("a UID");
        self.kept.lock().expect("not poisoned").push(Kept {
            request,
            calling_ae_title: received.calling_ae_title(),
            called_ae_title: received.called_ae_title(),
            peer_ae_title: received.peer_ae_title(),
            own_ae_title: received.own_ae_title(),
            peer_class_uid: received.peer_implementation().class_uid.to_string(),
            own_class_uid: received.own_implementation().class_uid.to_string(),
            transfer_syntax: received.transfer_syntax(),
            data,
        });
        (self.status)(sop_instance).into()
    }
}

/// A server running `handler` on 127.0.0.1, until it is stopped.
struct Running {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<()>,
}

impl Running {
    async fn start(handler: impl Handler) -> Self {
        Self::start_with(handler, ServerOptions::new()).await
    }

    async fn start_with(handler: impl Handler, options: ServerOptions) -> Self {
        let server = Server::bind("127.0.0.1:0", options).await.expect("a port");
        let address = server.local_addr().expect("its address");
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = tokio::spawn(server.serve(handler, async {
            let _ = stopped.await;
        }));
        Self {
            address,
            stop,
            serving,
        }
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        soon(self.serving).await.expect("the server ends");
    }
}

/// A C-GET SCP with `service`, served on 127.0.0.1.
async fn serve_get<H: RetrieveHandler>(service: Get<H>) -> Running {
    Running::start(Scp::new(identity()).with_service(service)).await
}

/// An association of the SCU with the SCP at `address`, proposing `contexts`.
async fn connect_with(
    address: SocketAddr,
    contexts: &GetContexts,
) -> Association<tokio::net::TcpStream> {
    let request = contexts
        .request(title(ARCHIVE), title(VIEWER), scu_identity())
        .expect("at most 128 contexts");
    soon(Association::connect(
        address,
        request,
        &AssociationOptions::new(),
    ))
    .await
    .expect("an association")
}

/// An association of the SCU with the SCP at `address`, proposing the default contexts.
async fn connect(address: SocketAddr) -> Association<tokio::net::TcpStream> {
    connect_with(address, &GetContexts::new()).await
}

/// What a C-GET came to: the numbers of each Pending response, the final response, the failed
/// instances it named, and the storage SOP Classes whose SCP role was not agreed.
#[derive(Debug)]
struct Got {
    pending: Vec<SubOperations>,
    response: CGetRsp,
    failed: Vec<Name>,
    refused: Vec<Uid>,
    received: usize,
}

/// Gets what `query` selects on `association`, giving each instance to `handler`, to the end.
async fn get_on<H: StoreHandler>(
    association: &mut Association<tokio::net::TcpStream>,
    query: &Query,
    handler: &H,
) -> Got {
    let mut run = soon(query_retrieve::get(association, query, handler))
        .await
        .expect("sent");
    let mut pending = Vec::new();
    while let Some(numbers) = soon(run.next()).await.expect("a response") {
        pending.push(numbers);
    }
    Got {
        pending,
        response: run.response().expect("the final response").clone(),
        failed: run.failed_instances().to_vec(),
        refused: run.refused_storage_sop_classes().to_vec(),
        received: run.received(),
    }
}

/// Gets the study from the SCP at `address` with the default contexts, to the end.
async fn get_study<H: StoreHandler>(address: SocketAddr, handler: &H) -> Got {
    let mut association = connect(address).await;
    let got = get_on(&mut association, &study_query(), handler).await;
    soon(association.release()).await.expect("released");
    got
}

/// The numbers of a Pending response.
const fn pending(remaining: u16, completed: u16, failed: u16, warning: u16) -> SubOperations {
    SubOperations {
        remaining: Some(remaining),
        completed: Some(completed),
        failed: Some(failed),
        warning: Some(warning),
    }
}

/// The numbers of a final response but Cancel.
const fn performed(completed: u16, failed: u16, warning: u16) -> SubOperations {
    SubOperations {
        remaining: None,
        completed: Some(completed),
        failed: Some(failed),
        warning: Some(warning),
    }
}

fn names(numbers: impl IntoIterator<Item = usize>) -> Vec<Name> {
    numbers
        .into_iter()
        .map(|n| Name::Valid(made_up(n)))
        .collect()
}

// --- The sub-operations ---

// Covers: REQ-SVC-0005
#[tokio::test]
async fn every_instance_comes_back_on_the_association_and_the_get_succeeds() {
    let archive = serve_get(Get::new(records(3))).await;
    let keep = Keep::new();

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::get_with(
        &mut association,
        &study_query(),
        &keep,
        &GetOptions::new().with_priority(Priority::High),
    ))
    .await
    .expect("sent");
    assert!(run.refused_storage_sop_classes().is_empty());
    let mut progress = Vec::new();
    while let Some(numbers) = soon(run.next()).await.expect("a response") {
        progress.push(numbers);
    }
    assert_eq!(
        progress,
        [
            pending(2, 1, 0, 0),
            pending(1, 2, 0, 0),
            pending(0, 3, 0, 0)
        ]
    );
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::SUCCESS);
    assert_eq!(response.sub_operations, performed(3, 0, 0));
    assert!(!response.has_identifier, "no Failed SOP Instance UID List");
    assert!(run.failed_instances().is_empty());
    assert_eq!(run.received(), 3);
    soon(association.release()).await.expect("released");

    let kept = keep.kept();
    assert_eq!(kept.len(), 3);
    for (n, kept) in kept.iter().enumerate() {
        assert_eq!(kept.request.sop_instance, Name::Valid(made_up(n + 1)));
        assert_eq!(kept.request.sop_class, Name::Valid(ct()));
        // The same priority as the C-GET (PS3.4 §C.4.3.1.2), and no Move Originator.
        assert_eq!(kept.request.priority, Priority::High);
        assert_eq!(kept.request.move_originator_ae_title, None);
        // The association's titles as they are; the peer, the Storage SCU, is the called AE.
        assert_eq!(kept.calling_ae_title, title(VIEWER));
        assert_eq!(kept.called_ae_title, title(ARCHIVE));
        assert_eq!(kept.peer_ae_title, title(ARCHIVE));
        assert_eq!(kept.own_ae_title, title(VIEWER));
        assert_eq!(kept.peer_class_uid, "1.2.826.0.1.3680043.9.9999.544");
        assert_eq!(kept.own_class_uid, "1.2.826.0.1.3680043.9.9999.544.1");
        // Sent as stored, byte for byte.
        assert_eq!(kept.transfer_syntax, explicit());
        let expected =
            Instance::from_dataset(&record(ct(), n + 1), TransferSyntax::ExplicitVrLittleEndian)
                .expect("an instance");
        assert_eq!(kept.data, bytes_of(&expected).await);
    }
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn some_failing_and_some_warning_is_a_warning_with_the_failed_list() {
    let warned = made_up(2);
    let refused = made_up(3);
    let keep = Keep::new().with_status(move |sop_instance| {
        if sop_instance == warned {
            Status::from_code(0xB007)
        } else if sop_instance == refused {
            Status::from_code(0xA700)
        } else {
            Status::SUCCESS
        }
    });
    let archive = serve_get(Get::new(records(4))).await;

    let got = get_study(archive.address, &keep).await;
    assert_eq!(
        got.pending,
        [
            pending(3, 1, 0, 0),
            pending(2, 1, 0, 1),
            pending(1, 1, 1, 1),
            pending(0, 2, 1, 1)
        ]
    );
    assert_eq!(got.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(got.response.sub_operations, performed(2, 1, 1));
    assert!(got.response.has_identifier);
    assert_eq!(got.failed, names([3]));
    assert_eq!(got.received, 4);
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn every_instance_refused_by_the_handler_is_a_failure_with_every_uid_listed() {
    let keep = Keep::new().with_status(|_| Status::from_code(0xC000));
    let archive = serve_get(Get::new(records(3))).await;

    let got = get_study(archive.address, &keep).await;
    assert_eq!(got.pending.len(), 3);
    // Failed: Sub-operations Complete - All yielding Failure (PS3.4 Table C.4-3): the
    // association had contexts to store on.
    assert_eq!(got.response.status, UNABLE_TO_PROCESS);
    assert_eq!(got.response.sub_operations, performed(0, 3, 0));
    assert_eq!(got.failed, names([1, 2, 3]));
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn an_instance_without_a_presentation_context_fails_without_a_c_store() {
    // The SCU proposes CT only, in Explicit and Implicit VR Little Endian: the MR instance has no
    // context, nor has the CT instance stored in JPEG Baseline (PS3.4 §C.4.3.3.1).
    let compressed =
        Instance::from_encoded(ct(), made_up(4), jpeg(), vec![0; 16]).expect("an instance");
    let mut instances = Vec::new();
    for dataset in [record(ct(), 1), record(mr(), 2), record(ct(), 3)] {
        instances.push(
            Instance::from_dataset(&dataset, TransferSyntax::ExplicitVrLittleEndian)
                .expect("an instance"),
        );
    }
    instances.push(compressed);
    let handler = Fixed(Arc::new(Mutex::new(instances)));
    let archive = serve_get(Get::new(handler)).await;
    let keep = Keep::new();
    let contexts = GetContexts::new().with_storage_sop_classes([ct()]);

    let mut association = connect_with(archive.address, &contexts).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(got.response.sub_operations, performed(2, 2, 0));
    assert_eq!(got.failed, names([2, 4]));
    // No C-STORE was attempted for those.
    assert_eq!(got.received, 2);
    assert!(got.refused.is_empty());

    // With a context for CT in JPEG Baseline, the compressed instance comes too, as stored.
    let contexts = contexts.with_storage_context(ct(), [jpeg()]);
    let keep = Keep::new();
    let mut association = connect_with(archive.address, &contexts).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.sub_operations, performed(3, 1, 0));
    assert_eq!(got.failed, names([2]));
    let kept = keep.kept();
    let jpeg_kept = kept
        .iter()
        .find(|kept| kept.request.sop_instance == Name::Valid(made_up(4)))
        .expect("the compressed instance");
    assert_eq!(jpeg_kept.transfer_syntax, jpeg());
    assert_eq!(jpeg_kept.data, vec![0; 16]);
    archive.stop().await;
}

/// A handler that names the same instances, whatever the query.
struct Fixed(Arc<Mutex<Vec<Instance>>>);

impl RetrieveHandler for Fixed {
    async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        Ok(self.0.lock().expect("not poisoned").clone())
    }
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn an_instance_stored_in_implicit_vr_comes_back_converted_or_on_a_context_of_its_own() {
    let explicit_one =
        Instance::from_dataset(&record(ct(), 1), TransferSyntax::ExplicitVrLittleEndian)
            .expect("an instance");
    let implicit_one =
        Instance::from_dataset(&record(ct(), 2), TransferSyntax::ImplicitVrLittleEndian)
            .expect("an instance");
    let handler = Fixed(Arc::new(Mutex::new(vec![
        explicit_one.clone(),
        implicit_one.clone(),
    ])));
    let archive = serve_get(Get::new(handler)).await;

    // The defaults: one context for CT, in Explicit and Implicit VR Little Endian, which the SCP
    // accepts in Explicit, and the instance stored in Implicit VR Little Endian goes on it,
    // converted.
    let keep = Keep::new();
    let got = get_study(archive.address, &keep).await;
    assert_eq!(got.response.status, Status::SUCCESS);
    assert_eq!(got.response.sub_operations, performed(2, 0, 0));
    let kept = keep.kept();
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].transfer_syntax, explicit());
    assert_eq!(kept[0].data, bytes_of(&explicit_one).await);
    assert_eq!(kept[1].transfer_syntax, explicit());
    assert_same_values(
        &decode(&kept[1].data, TransferSyntax::ExplicitVrLittleEndian),
        &record(ct(), 2),
    );

    // With a context in Implicit VR Little Endian alone too, it goes on that one as stored, byte
    // for byte.
    let keep = Keep::new();
    let contexts = GetContexts::new().with_storage_context(ct(), [implicit()]);
    let mut association = connect_with(archive.address, &contexts).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.status, Status::SUCCESS);
    assert_eq!(got.response.sub_operations, performed(2, 0, 0));
    let kept = keep.kept();
    assert_eq!(kept[0].transfer_syntax, explicit());
    assert_eq!(kept[1].transfer_syntax, implicit());
    assert_eq!(kept[1].data, bytes_of(&implicit_one).await);
    archive.stop().await;

    // Sent as stored only: that instance has no context.
    let handler = Fixed(Arc::new(Mutex::new(vec![explicit_one, implicit_one])));
    let archive = serve_get(Get::new(handler).with_conversion(Conversion::AsStored)).await;
    let mut association = connect_proposing(archive.address, &[vec![explicit(), implicit()]]).await;
    let got = get_on(&mut association, &study_query(), &Keep::new()).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(got.response.sub_operations, performed(1, 1, 0));
    assert_eq!(got.failed, names([2]));
    assert_eq!(got.received, 1);
    archive.stop().await;
}

// --- Conversion between Explicit and Implicit VR Little Endian ---

/// An association of the SCU with the SCP at `address`, proposing the Study Root GET SOP Class
/// in Explicit VR Little Endian, and a context for CT in each list of `ct_contexts`, with the SCP
/// role.
async fn connect_proposing(
    address: SocketAddr,
    ct_contexts: &[Vec<Uid>],
) -> Association<tokio::net::TcpStream> {
    let mut contexts = vec![(study_root(), vec![explicit()])];
    contexts.extend(ct_contexts.iter().map(|syntaxes| (ct(), syntaxes.clone())));
    let contexts = ProposedContext::numbered(contexts).expect("contexts");
    let mut request =
        AssociationRequest::new(title(ARCHIVE), title(VIEWER), scu_identity(), contexts);
    request.user_information.roles = vec![RoleSelection {
        sop_class: ct().into(),
        roles: Roles::SCP,
    }];
    soon(Association::connect(
        address,
        request,
        &AssociationOptions::new(),
    ))
    .await
    .expect("an association")
}

/// `data`, a data set encoded in `transfer_syntax`, decoded: read as the data set of a Part-10
/// file whose File Meta Information names that transfer syntax.
fn decode(data: &[u8], transfer_syntax: TransferSyntax) -> Dataset<'static> {
    let mut uids = Dataset::new();
    uids.set_uid(tags::SOP_CLASS_UID, ct().as_str())
        .expect("a UID");
    uids.set_uid(tags::SOP_INSTANCE_UID, made_up(1).as_str())
        .expect("a UID");
    let file = DicomFile::new(FileMeta::default(), uids);
    let written = write_file(&file, transfer_syntax, WriteOptions::new()).expect("written");
    let group = u32::from_le_bytes(written.bytes[140..144].try_into().expect("4 bytes"));
    let meta_end = 144 + usize::try_from(group).expect("fits");
    let mut bytes = written.bytes[..meta_end].to_vec();
    bytes.extend_from_slice(data);
    read_file_with(&bytes, ReadOptions::new())
        .expect("decodes")
        .dataset
        .into_owned()
}

/// Asserts that `theirs` and `ours` hold the same tags in the same order, and the same value bytes
/// at every depth, whatever their VRs.
fn assert_same_values(theirs: &Dataset<'_>, ours: &Dataset<'_>) {
    let a: Vec<_> = theirs.iter().map(|element| element.tag).collect();
    let b: Vec<_> = ours.iter().map(|element| element.tag).collect();
    assert_eq!(a, b, "tags and order");
    for (x, y) in theirs.iter().zip(ours) {
        match (x.items(), y.items()) {
            (Some(p), Some(q)) => {
                assert_eq!(p.len(), q.len(), "{}", x.tag);
                for (p, q) in p.iter().zip(q) {
                    assert_same_values(p, q);
                }
            }
            _ => assert_eq!(x.value_bytes(), y.value_bytes(), "{}", x.tag),
        }
    }
}

/// A CT record numbered `n`, with what Implicit VR cannot say the VR of: a private element, a
/// binary value, and a sequence.
fn rich_record(n: usize) -> Dataset<'static> {
    let mut record = record(ct(), n);
    record.insert(DataElement::bytes(
        tags::ROWS,
        Vr::Us,
        512_u16.to_le_bytes().to_vec(),
    ));
    record.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        b"ACME".to_vec(),
    ));
    record.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Ul,
        7_u32.to_le_bytes().to_vec(),
    ));
    let mut item = Dataset::new();
    item.set_uid(tags::REFERENCED_SOP_INSTANCE_UID, made_up(n + 100).as_str())
        .expect("a UID");
    record.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    record
}

/// What became of each sub-operation: the transfer syntax it was sent in, and its error, if any.
type Outcomes = Arc<Mutex<Vec<(Option<Uid>, Option<String>)>>>;

/// A handler that names the same instances, whatever the query, and keeps what became of each
/// sub-operation.
struct Watched {
    instances: Vec<Instance>,
    outcomes: Outcomes,
}

impl Watched {
    fn new(instances: Vec<Instance>) -> (Self, Outcomes) {
        let outcomes = Arc::default();
        let watched = Self {
            instances,
            outcomes: Arc::clone(&outcomes),
        };
        (watched, outcomes)
    }
}

impl RetrieveHandler for Watched {
    async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        Ok(self.instances.clone())
    }

    async fn sub_operation(&self, _: &RetrieveRequest, outcome: &Outcome) {
        let error = match &outcome.result {
            Ok(_) => None,
            Err(NotSent::Store(StoreError::NotAccepted { .. })) => Some("NotAccepted".to_owned()),
            Err(NotSent::Store(StoreError::Convert {
                source: ConvertError::Decode(_),
                ..
            })) => Some("Convert(Decode)".to_owned()),
            Err(NotSent::Store(StoreError::Convert {
                source: ConvertError::Encode(_),
                ..
            })) => Some("Convert(Encode)".to_owned()),
            Err(other) => Some(other.to_string()),
        };
        self.outcomes
            .lock()
            .expect("not poisoned")
            .push((outcome.transfer_syntax, error));
    }
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn an_instance_is_converted_for_a_context_in_the_other_little_endian_syntax() {
    let stored_implicit =
        Instance::from_dataset(&rich_record(1), TransferSyntax::ImplicitVrLittleEndian)
            .expect("an instance");
    let stored_explicit =
        Instance::from_dataset(&rich_record(2), TransferSyntax::ExplicitVrLittleEndian)
            .expect("an instance");
    let cases = [
        (
            stored_implicit,
            explicit(),
            TransferSyntax::ExplicitVrLittleEndian,
            1,
        ),
        (
            stored_explicit,
            implicit(),
            TransferSyntax::ImplicitVrLittleEndian,
            2,
        ),
    ];
    for (instance, only, syntax, n) in cases {
        let (handler, outcomes) = Watched::new(vec![instance]);
        let archive = serve_get(Get::new(handler)).await;
        let keep = Keep::new();
        let mut association = connect_proposing(archive.address, &[vec![only]]).await;
        let got = get_on(&mut association, &study_query(), &keep).await;
        soon(association.release()).await.expect("released");
        assert_eq!(got.response.status, Status::SUCCESS, "{syntax:?}");
        assert_eq!(got.response.sub_operations, performed(1, 0, 0));
        let kept = keep.kept();
        let [kept] = &kept[..] else {
            panic!("one instance: {kept:?}")
        };
        assert_eq!(kept.transfer_syntax, only);
        let received = decode(&kept.data, syntax);
        assert_same_values(&received, &rich_record(n));
        if syntax == TransferSyntax::ExplicitVrLittleEndian {
            // The VRs of the dictionary, and UN where Implicit VR could not say.
            let vr_of = |tag| received.get(tag).expect("present").vr;
            assert_eq!(vr_of(tags::ROWS), Vr::Us);
            assert_eq!(vr_of(tags::REFERENCED_IMAGE_SEQUENCE), Vr::Sq);
            assert_eq!(vr_of(Tag::new(0x0009, 0x1001)), Vr::Un);
        }
        // The hook is told the transfer syntax it was sent in.
        let outcomes = outcomes.lock().expect("not poisoned").clone();
        assert_eq!(outcomes, [(Some(only), None)]);
        archive.stop().await;
    }
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn sent_as_stored_only_neither_is_converted() {
    let stored_implicit =
        Instance::from_dataset(&rich_record(1), TransferSyntax::ImplicitVrLittleEndian)
            .expect("an instance");
    let stored_explicit =
        Instance::from_dataset(&rich_record(2), TransferSyntax::ExplicitVrLittleEndian)
            .expect("an instance");
    for (instance, only, n) in [
        (stored_implicit, explicit(), 1),
        (stored_explicit, implicit(), 2),
    ] {
        let (handler, outcomes) = Watched::new(vec![instance]);
        let service = Get::new(handler).with_conversion(Conversion::AsStored);
        assert_eq!(service.conversion(), Conversion::AsStored);
        let archive = serve_get(service).await;
        let keep = Keep::new();
        let mut association = connect_proposing(archive.address, &[vec![only]]).await;
        let got = get_on(&mut association, &study_query(), &keep).await;
        soon(association.release()).await.expect("released");
        // Failed: Sub-operations Complete - All yielding Failure, and no C-STORE.
        assert_eq!(got.response.status, UNABLE_TO_PROCESS);
        assert_eq!(got.response.sub_operations, performed(0, 1, 0));
        assert_eq!(got.failed, names([n]));
        assert_eq!(got.received, 0);
        let outcomes = outcomes.lock().expect("not poisoned").clone();
        assert_eq!(outcomes, [(None, Some("NotAccepted".to_owned()))]);
        archive.stop().await;
    }
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_context_in_the_stored_syntax_wins_over_conversion() {
    let instance = Instance::from_dataset(&rich_record(1), TransferSyntax::ImplicitVrLittleEndian)
        .expect("an instance");
    let (handler, outcomes) = Watched::new(vec![instance.clone()]);
    let archive = serve_get(Get::new(handler)).await;
    let keep = Keep::new();
    // The context in Explicit VR Little Endian first: the one in Implicit wins all the same.
    let mut association =
        connect_proposing(archive.address, &[vec![explicit()], vec![implicit()]]).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.status, Status::SUCCESS);
    let kept = keep.kept();
    let [kept] = &kept[..] else {
        panic!("one instance: {kept:?}")
    };
    assert_eq!(kept.transfer_syntax, implicit());
    assert_eq!(kept.data, bytes_of(&instance).await, "byte for byte");
    let outcomes = outcomes.lock().expect("not poisoned").clone();
    assert_eq!(outcomes, [(Some(implicit()), None)]);
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_data_set_that_does_not_convert_fails_without_a_c_store() {
    // A length that runs past the end of the data set: it does not decode.
    let broken = vec![
        0x08, 0x00, 0x52, 0x00, 0xF0, 0xFF, 0xFF, 0x7F, b'S', b'T', b'U', b'D',
    ];
    let instance =
        Instance::from_encoded(ct(), made_up(1), implicit(), broken).expect("an instance");
    let good = Instance::from_dataset(&rich_record(2), TransferSyntax::ImplicitVrLittleEndian)
        .expect("an instance");
    let (handler, outcomes) = Watched::new(vec![instance, good]);
    let archive = serve_get(Get::new(handler)).await;
    let keep = Keep::new();
    let mut association = connect_proposing(archive.address, &[vec![explicit()]]).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(got.response.sub_operations, performed(1, 1, 0));
    assert_eq!(got.failed, names([1]));
    assert_eq!(
        got.received, 1,
        "no C-STORE for the one that does not convert"
    );
    let outcomes = outcomes.lock().expect("not poisoned").clone();
    assert_eq!(
        outcomes,
        [
            (None, Some("Convert(Decode)".to_owned())),
            (Some(explicit()), None)
        ]
    );
    archive.stop().await;
}

/// The idle timeout of the C-GET SCP's association in the test of time: half as long as its
/// handler takes, and long enough for the ordinary waits around it on a slow runner.
const SHORT_IDLE: Duration = Duration::from_secs(1);

/// A handler that takes `.0` to name the instances of `.1`.
struct Slow(Duration, Records);

impl RetrieveHandler for Slow {
    async fn instances(&self, request: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        tokio::time::sleep(self.0).await;
        self.1.instances(request).await
    }
}

// Covers: REQ-SVC-0005
// #723: the SCP's wait for a C-CANCEL while the handler runs is not idle: a handler that takes
// twice the idle timeout of the association does not abort the C-GET. The SCU's idle timeout,
// the default 60 seconds, exceeds the wait for the first message.
#[tokio::test]
async fn a_handler_longer_than_the_idle_timeout_completes() {
    let association = AssociationOptions::new().with_idle_timeout(Some(SHORT_IDLE));
    let options = ServerOptions::new().with_association(association);
    let service = Get::new(Slow(SHORT_IDLE * 2, records(2)));
    let archive = Running::start_with(Scp::new(identity()).with_service(service), options).await;
    let keep = Keep::new();

    let got = get_study(archive.address, &keep).await;
    assert_eq!(got.pending, [pending(1, 1, 0, 0), pending(0, 2, 0, 0)]);
    assert_eq!(got.response.status, Status::SUCCESS);
    assert_eq!(got.response.sub_operations, performed(2, 0, 0));
    assert_eq!(got.received, 2);
    assert_eq!(keep.kept().len(), 2);
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn no_instances_is_a_success_without_sub_operations() {
    let archive = serve_get(Get::new(Records::new([]))).await;
    let got = get_study(archive.address, &Keep::new()).await;
    assert!(got.pending.is_empty());
    assert_eq!(got.response.status, Status::SUCCESS);
    assert_eq!(got.response.sub_operations, performed(0, 0, 0));
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_data_set_that_does_not_encode_in_the_other_syntax_fails_without_a_c_store() {
    // A Private Creator longer than its 16-bit length in Explicit VR can hold: Implicit VR stores
    // it with its 32-bit length, Explicit VR cannot, and it may not be UN (PS3.5 §6.2.2).
    let mut long = rich_record(1);
    long.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        vec![b'A'; 70_000],
    ));
    let instance =
        Instance::from_dataset(&long, TransferSyntax::ImplicitVrLittleEndian).expect("an instance");
    let (handler, outcomes) = Watched::new(vec![instance]);
    let archive = serve_get(Get::new(handler)).await;
    let mut association = connect_proposing(archive.address, &[vec![explicit()]]).await;
    let got = get_on(&mut association, &study_query(), &Keep::new()).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.status, UNABLE_TO_PROCESS);
    assert_eq!(got.response.sub_operations, performed(0, 1, 0));
    assert_eq!(got.received, 0, "no C-STORE");
    let outcomes = outcomes.lock().expect("not poisoned").clone();
    assert_eq!(outcomes, [(None, Some("Convert(Encode)".to_owned()))]);
    archive.stop().await;
}

// Covers: REQ-SVC-0005, REQ-PARSE-0010
#[tokio::test]
async fn a_value_too_long_for_the_other_syntax_is_sent_as_un() {
    // An LO value longer than its 16-bit length in Explicit VR can hold (PS3.5 §6.2.2).
    let mut long = rich_record(1);
    long.insert(DataElement::bytes(
        tags::STUDY_DESCRIPTION,
        Vr::Lo,
        vec![b'A'; 70_000],
    ));
    let instance =
        Instance::from_dataset(&long, TransferSyntax::ImplicitVrLittleEndian).expect("an instance");
    let (handler, outcomes) = Watched::new(vec![instance]);
    let archive = serve_get(Get::new(handler)).await;
    let keep = Keep::new();
    let mut association = connect_proposing(archive.address, &[vec![explicit()]]).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.status, Status::SUCCESS);
    assert_eq!(got.response.sub_operations, performed(1, 0, 0));
    let kept = keep.kept();
    let [kept] = &kept[..] else {
        panic!("one instance: {kept:?}")
    };
    assert_eq!(kept.transfer_syntax, explicit());
    let received = decode(&kept.data, TransferSyntax::ExplicitVrLittleEndian);
    assert_same_values(&received, &long);
    let element = received.get(tags::STUDY_DESCRIPTION).expect("present");
    assert_eq!(element.vr, Vr::Un);
    let outcomes = outcomes.lock().expect("not poisoned").clone();
    assert_eq!(outcomes, [(Some(explicit()), None)]);
    archive.stop().await;
}

// --- Role selection ---

/// An SCP with a C-GET service that sends CT only, beside a Storage service for CT and MR, which
/// allows the requestor the SCU role only: CT is merged, so the requestor may be its SCP, but the
/// SCP role of MR is refused.
async fn serve_mr_refused(records: Records, keep: &Keep) -> Running {
    let scp = Scp::new(identity())
        .with_service(Storage::new(keep.clone()).with_sop_classes([ct(), mr()]))
        .with_service(Get::new(records).with_storage_sop_classes([ct()]));
    Running::start(scp).await
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_refused_role_fails_its_instances_and_the_rest_come() {
    let records = Records::new([record(ct(), 1), record(mr(), 2), record(ct(), 3)]);
    let keep = Keep::new();
    let archive = serve_mr_refused(records, &keep).await;
    let contexts = GetContexts::new().with_storage_sop_classes([ct(), mr()]);

    let mut association = connect_with(archive.address, &contexts).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    // The C-GET was sent all the same; the run names the SOP Class.
    assert_eq!(got.refused, [mr()]);
    assert_eq!(got.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(got.response.sub_operations, performed(2, 1, 0));
    assert_eq!(got.failed, names([2]));
    assert_eq!(got.received, 2);
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn every_role_refused_is_out_of_resources_with_every_uid_listed() {
    // The C-GET service sends no Storage SOP Class: only the Storage service's contexts are
    // accepted, with the requestor as SCU.
    let keep = Keep::new();
    let scp = Scp::new(identity())
        .with_service(Storage::new(keep.clone()).with_sop_classes([ct(), mr()]))
        .with_service(Get::new(records(3)).with_storage_sop_classes([]));
    let archive = Running::start(scp).await;
    let contexts = GetContexts::new().with_storage_sop_classes([ct(), mr()]);

    let mut association = connect_with(archive.address, &contexts).await;
    let got = get_on(&mut association, &study_query(), &keep).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.refused, [ct(), mr()]);
    assert_eq!(got.pending.len(), 3);
    // Refused: Out of resources - Unable to perform sub-operations (PS3.4 Table C.4-3).
    assert_eq!(got.response.status, OUT_OF_RESOURCES_SUB_OPERATIONS);
    assert_eq!(got.response.sub_operations, performed(0, 3, 0));
    assert_eq!(got.failed, names([1, 2, 3]));
    assert_eq!(got.received, 0);
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn an_scp_that_declines_every_storage_context_refuses_every_role() {
    // Only the GET SOP Classes are served: no Storage context is accepted at all.
    let archive = serve_get(Get::new(records(2)).with_storage_sop_classes([])).await;
    let got = get_study(archive.address, &Keep::new()).await;
    assert_eq!(
        got.refused.len(),
        GetContexts::DEFAULT_STORAGE_SOP_CLASSES.len()
    );
    assert_eq!(got.response.status, OUT_OF_RESOURCES_SUB_OPERATIONS);
    assert_eq!(got.response.sub_operations, performed(0, 2, 0));
    assert_eq!(got.failed, names([1, 2]));
    archive.stop().await;
}

// --- Cancel ---

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_cancel_lets_the_store_in_flight_end_and_starts_no_more() {
    let archive = serve_get(Get::new(records(5))).await;
    let keep = Keep::new();

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::get(&mut association, &study_query(), &keep))
        .await
        .expect("sent");
    let first = soon(run.next()).await.expect("a response");
    assert_eq!(first, Some(pending(4, 1, 0, 0)));
    // The SCP has sent the second C-STORE, and waits for its response: it reads the C-CANCEL
    // first, then lets that C-STORE end.
    soon(run.cancel()).await.expect("cancelled");
    let mut later = Vec::new();
    while let Some(numbers) = soon(run.next()).await.expect("a response") {
        later.push(numbers);
    }
    assert!(later.is_empty(), "no Pending response after the C-CANCEL");
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    // Those not initiated are the remaining ones (PS3.4 §C.4.3.3.1).
    assert_eq!(
        response.sub_operations,
        SubOperations {
            remaining: Some(3),
            completed: Some(2),
            failed: Some(0),
            warning: Some(0),
        }
    );
    assert!(!response.has_identifier);
    assert_eq!(run.received(), 2);
    drop(run);
    assert_eq!(keep.kept().len(), 2);

    // The association goes on.
    let got = get_on(&mut association, &study_query(), &Keep::new()).await;
    assert_eq!(got.response.status, Status::SUCCESS);
    assert_eq!(got.response.sub_operations, performed(5, 0, 0));
    soon(association.release()).await.expect("released");
    archive.stop().await;
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_cancel_after_a_failure_answers_cancel_with_the_failed_list() {
    let archive = serve_get(Get::new(records(5))).await;
    let failing = made_up(2);
    let keep = Keep::new().with_status(move |sop_instance| {
        if sop_instance == failing {
            Status::from_code(0xA700)
        } else {
            Status::SUCCESS
        }
    });

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::get(&mut association, &study_query(), &keep))
        .await
        .expect("sent");
    assert_eq!(
        soon(run.next()).await.expect("a response"),
        Some(pending(4, 1, 0, 0))
    );
    soon(run.cancel()).await.expect("cancelled");
    assert_eq!(soon(run.next()).await.expect("the final response"), None);
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    assert_eq!(
        response.sub_operations,
        SubOperations {
            remaining: Some(3),
            completed: Some(1),
            failed: Some(1),
            warning: Some(0),
        }
    );
    assert!(response.has_identifier);
    assert_eq!(run.failed_instances(), names([2]));
    drop(run);
    soon(association.release()).await.expect("released");
    archive.stop().await;
}

/// [`Records`], whose hook holds the sub-operation of the second instance until the test lets it
/// go: it says when it has started, and waits for the release.
struct Held {
    records: Records,
    started: Arc<Notify>,
    release: Arc<Notify>,
}

impl RetrieveHandler for Held {
    async fn instances(&self, request: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        self.records.instances(request).await
    }

    async fn sub_operation(&self, _: &RetrieveRequest, outcome: &Outcome) {
        if outcome.index == 1 {
            self.started.notify_one();
            self.release.notified().await;
        }
    }
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_cancel_stops_the_sub_operations_that_fail_without_a_c_store() {
    // One CT instance, then MR ones, for which the SCU proposes no context: no C-STORE is in
    // flight while they fail, and the SCP reads the C-CANCEL between them all the same.
    let records =
        Records::new(std::iter::once(record(ct(), 1)).chain((2..=8).map(|n| record(mr(), n))));
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let archive = serve_get(Get::new(Held {
        records,
        started: Arc::clone(&started),
        release: Arc::clone(&release),
    }))
    .await;
    let contexts = GetContexts::new().with_storage_sop_classes([ct()]);
    let mut association = connect_with(archive.address, &contexts).await;
    let keep = Keep::new();
    let mut run = soon(query_retrieve::get(&mut association, &study_query(), &keep))
        .await
        .expect("sent");
    assert_eq!(
        soon(run.next()).await.expect("a response"),
        Some(pending(7, 1, 0, 0))
    );
    // The first MR instance has failed, and its hook holds the SCP: the C-CANCEL goes out
    // before the SCP looks for one again.
    soon(started.notified()).await;
    soon(run.cancel()).await.expect("cancelled");
    // Time for the bytes to arrive at the SCP before it is let go.
    tokio::time::sleep(Duration::from_millis(50)).await;
    release.notify_one();
    while soon(run.next()).await.expect("a response").is_some() {}
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    let numbers = response.sub_operations;
    assert_eq!(numbers.completed, Some(1));
    assert_eq!(numbers.warning, Some(0));
    let failed = numbers.failed.expect("Failed");
    let remaining = numbers.remaining.expect("Remaining");
    // The MR instance under way when the C-CANCEL came failed, and the rest were not initiated:
    // Failed 1 and Remaining 6, unless the bytes were slow to arrive, when one more may fail.
    assert!(failed >= 1, "{numbers:?}");
    assert!(remaining >= 1, "{numbers:?}");
    assert_eq!(1 + failed + remaining, 8);
    assert_eq!(run.failed_instances(), names(2..2 + usize::from(failed)));
    drop(run);
    soon(association.release()).await.expect("released");
    archive.stop().await;
}

// --- The audit hook ---

/// [`Records`], with the outcome of each sub-operation kept.
struct Audited {
    records: Records,
    outcomes: Arc<Mutex<Vec<(u16, bool, bool)>>>,
}

impl RetrieveHandler for Audited {
    async fn instances(&self, request: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        assert!(matches!(request.request(), RetrieveCommand::Get(_)));
        assert_eq!(request.request().move_destination(), None);
        self.records.instances(request).await
    }

    async fn sub_operation(&self, request: &RetrieveRequest, outcome: &Outcome) {
        self.outcomes.lock().expect("not poisoned").push((
            request.request().message_id(),
            outcome.is_stored(),
            outcome.result.is_err(),
        ));
    }
}

// Covers: REQ-SVC-0005, REQ-SVC-0006
#[tokio::test]
async fn the_hook_is_told_of_each_sub_operation() {
    let outcomes = Arc::default();
    let records = Records::new([record(ct(), 1), record(mr(), 2)]);
    let archive = serve_get(Get::new(Audited {
        records,
        outcomes: Arc::clone(&outcomes),
    }))
    .await;
    let contexts = GetContexts::new().with_storage_sop_classes([ct()]);
    let mut association = connect_with(archive.address, &contexts).await;
    let got = get_on(&mut association, &study_query(), &Keep::new()).await;
    soon(association.release()).await.expect("released");
    assert_eq!(got.response.sub_operations, performed(1, 1, 0));
    let outcomes = outcomes.lock().expect("not poisoned").clone();
    // The CT instance stored, the MR one without a context: no response.
    assert_eq!(outcomes, [(1, true, false), (1, false, true)]);
    archive.stop().await;
}

// --- The SCU as Storage SCP ---

/// A C-GET SCP that sends one C-STORE for MR on the context of CT, which the SCU refuses, then
/// answers the C-GET with what the C-STORE's response said.
struct Mistyped;

impl Service for Mistyped {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(study_root(), [explicit()])]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_GET_RQ]
    }

    fn invoked_sop_classes(&self) -> Vec<Uid> {
        vec![ct()]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CGetRq(request) = operation.command().clone() else {
            return;
        };
        let context_id = operation
            .contexts()
            .iter()
            .find(|context| context.abstract_syntax == ct())
            .expect("a CT context")
            .id;
        let message_id = operation.next_message_id();
        let store = CStoreRq::new(message_id, mr(), made_up(1), Priority::Medium);
        let response = operation
            .request(context_id, &store.into(), Some(&[0_u8; 8][..]))
            .await
            .expect("a response");
        let Command::CStoreRsp(response) = response else {
            panic!("a C-STORE-RSP");
        };
        let status = response.status;
        let mut answer = CGetRsp::answering(&request, status);
        answer.sub_operations = performed(0, 1, 0);
        let _ = operation.respond(&answer.into(), None::<&[u8]>).await;
    }
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_c_store_for_another_sop_class_than_its_context_is_refused() {
    let archive = Running::start(Scp::new(identity()).with_service(Mistyped)).await;
    let keep = Keep::new();
    let got = get_study(archive.address, &keep).await;
    // Refused: SOP Class not supported (PS3.7 §C.5.6), as an SCP refuses it.
    assert_eq!(got.response.status, Status::SOP_CLASS_NOT_SUPPORTED);
    assert_eq!(got.response.status.class(), StatusClass::Failure);
    assert_eq!(got.received, 0);
    assert!(keep.kept().is_empty());
    archive.stop().await;
}

/// A directory of its own in the temporary directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("dcmkit-544-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A Part-10 file of a CT instance, in Explicit VR Little Endian, its data set `dataset` and its
/// Media Storage SOP Instance UID (0002,0003) `sop_instance` as it is stored (PS3.10 §7.1).
fn part10_with_instance_uid(sop_instance: &[u8], dataset: &[u8]) -> Vec<u8> {
    let element = |tag: Tag, vr: &[u8; 2], value: &[u8]| {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&tag.group.to_le_bytes());
        bytes.extend_from_slice(&tag.element.to_le_bytes());
        bytes.extend_from_slice(vr);
        bytes.extend_from_slice(&u16::try_from(value.len()).expect("short").to_le_bytes());
        bytes.extend_from_slice(value);
        bytes
    };
    let padded = |text: &str| {
        let mut value = text.as_bytes().to_vec();
        if value.len() % 2 == 1 {
            value.push(0);
        }
        value
    };
    let mut meta = element(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        b"UI",
        &padded(ct().as_str()),
    );
    meta.extend(element(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        b"UI",
        sop_instance,
    ));
    meta.extend(element(
        tags::TRANSFER_SYNTAX_UID,
        b"UI",
        &padded(explicit().as_str()),
    ));
    let length = u32::try_from(meta.len()).expect("short").to_le_bytes();
    let mut file = vec![0; 128];
    file.extend_from_slice(b"DICM");
    file.extend(element(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        b"UL",
        &length,
    ));
    file.extend(meta);
    file.extend_from_slice(dataset);
    file
}

/// A handler that names the same instances, whatever the query, and keeps the
/// [`Outcome::malformed_sop_instance`] of each sub-operation.
struct Reported {
    instances: Vec<Instance>,
    reported: Arc<Mutex<Vec<Option<UidError>>>>,
}

impl RetrieveHandler for Reported {
    async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        Ok(self.instances.clone())
    }

    async fn sub_operation(&self, _: &RetrieveRequest, outcome: &Outcome) {
        self.reported
            .lock()
            .expect("not poisoned")
            .push(outcome.malformed_sop_instance);
    }
}

/// The SCU's store handler: keeps the Affected SOP Instance UID of each request, and answers
/// each with `status`.
#[derive(Clone)]
struct Answering {
    status: Status,
    sop_instances: Arc<Mutex<Vec<Name>>>,
}

impl StoreHandler for Answering {
    async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
        let mut data = Vec::new();
        let _ = received.data().read_to_end(&mut data).await;
        let sop_instance = received.request().sop_instance.clone();
        self.sop_instances
            .lock()
            .expect("not poisoned")
            .push(sop_instance);
        self.status.into()
    }
}

// Covers: REQ-SVC-0005, REQ-SVC-0007
// A file whose SOP Instance UID is malformed but UI text (PS3.5 §9.1) is sent as it is stored by
// a C-GET SCP too, reported, and named so in the Failed SOP Instance UID List.
#[tokio::test]
async fn a_c_get_scp_sends_a_malformed_sop_instance_uid_as_stored_and_reports_it() {
    let dir = TempDir::new();
    // An empty component, of odd length, stored padded with a NUL.
    let malformed = b"1.2.826.0.1.3680043.9.9999.544..1".to_vec();
    assert_eq!(malformed.len() % 2, 1);
    let mut stored = malformed.clone();
    stored.push(0);
    let well_formed =
        Instance::from_dataset(&record(ct(), 1), TransferSyntax::ExplicitVrLittleEndian)
            .expect("an instance");
    let dataset = bytes_of(&well_formed).await;
    let path = dir.0.join("malformed.dcm");
    std::fs::write(&path, part10_with_instance_uid(&stored, &dataset)).expect("written");
    let instance = Instance::open(&path).await.expect("an instance");
    assert_eq!(*instance.sop_instance(), Name::Invalid(malformed.clone()));
    let why = UidError::EmptyComponent { offset: 31 };
    assert_eq!(instance.malformed_sop_instance(), Some(why));

    for (status, completed, failed) in [(Status::SUCCESS, 1, 0), (Status::from_code(0xA700), 0, 1)]
    {
        let reported = Arc::default();
        let handler = Reported {
            instances: vec![instance.clone()],
            reported: Arc::clone(&reported),
        };
        let archive = serve_get(Get::new(handler)).await;
        let answering = Answering {
            status,
            sop_instances: Arc::default(),
        };
        let got = get_study(archive.address, &answering).await;
        archive.stop().await;

        // Received as stored, without the NUL that pads it to an even length (PS3.5 §9.1).
        let received = answering
            .sop_instances
            .lock()
            .expect("not poisoned")
            .clone();
        assert_eq!(received, [Name::Invalid(malformed.clone())], "{status}");
        assert_eq!(
            *reported.lock().expect("not poisoned"),
            [Some(why)],
            "{status}"
        );
        assert_eq!(
            got.response.sub_operations,
            performed(completed, failed, 0),
            "{status}"
        );
        // The list names it, read back without its padding.
        let expected = if failed == 0 {
            Vec::new()
        } else {
            vec![Name::Invalid(malformed.clone())]
        };
        assert_eq!(got.failed, expected, "{status}");
    }
}

// Covers: REQ-SVC-0005, REQ-SVC-0006
#[tokio::test]
async fn the_default_handler_writes_the_retrieved_instances_with_the_peer_as_source() {
    let archive = serve_get(Get::new(records(2))).await;
    let dir = TempDir::new();
    let directory = Directory::new(dir.0.join("store"));
    let got = get_study(archive.address, &directory).await;
    assert_eq!(got.response.status, Status::SUCCESS);
    for n in 1..=2 {
        let path = dir.0.join("store").join(format!("{}.dcm", made_up(n)));
        let bytes = std::fs::read(&path).expect("the file");
        let file = read_file_with(&bytes, ReadOptions::new()).expect("a Part-10 file");
        let meta = file.meta.elements();
        let text = |tag| {
            meta.get(tag)
                .and_then(|element| element.value_bytes())
                .map(|bytes| String::from_utf8_lossy(bytes).trim_end().to_owned())
        };
        // The SCP sent it: it is the source, and the SCU the receiver (PS3.10 §7.1).
        assert_eq!(
            text(tags::SOURCE_APPLICATION_ENTITY_TITLE).as_deref(),
            Some(ARCHIVE)
        );
        assert_eq!(
            text(tags::SENDING_APPLICATION_ENTITY_TITLE).as_deref(),
            Some(ARCHIVE)
        );
        assert_eq!(
            text(tags::RECEIVING_APPLICATION_ENTITY_TITLE).as_deref(),
            Some(VIEWER)
        );
    }
    archive.stop().await;
}

// --- The negotiation of the SCP ---

fn connection() -> Connection {
    Connection::new(1, SocketAddr::from(([127, 0, 0, 1], 104)))
}

/// A request that proposes the Study Root GET SOP Class, and `storage`, each a SOP Class, its
/// transfer syntaxes, and the roles proposed for it, if any.
fn negotiation(storage: &[(Uid, &[Uid], Option<Roles>)]) -> AssociationRequest {
    let contexts = ProposedContext::numbered(
        std::iter::once((study_root(), vec![explicit()])).chain(
            storage
                .iter()
                .map(|(sop_class, syntaxes, _)| (*sop_class, syntaxes.to_vec())),
        ),
    )
    .expect("contexts");
    let mut request =
        AssociationRequest::new(title(ARCHIVE), title(VIEWER), scu_identity(), contexts);
    request.user_information.roles = storage
        .iter()
        .filter_map(|(sop_class, _, roles)| {
            roles.map(|roles| RoleSelection {
                sop_class: (*sop_class).into(),
                roles,
            })
        })
        .collect();
    request
}

/// The result and the answered roles of each storage context of `request`, as `scp` answers it.
async fn answered(
    scp: &Scp,
    request: &AssociationRequest,
) -> (Vec<ContextResult>, Vec<RoleSelection>) {
    let Answer::Accept(accept) = scp.answer(&connection(), request).await else {
        panic!("rejected");
    };
    assert_eq!(
        accept.contexts[0].result,
        ContextResult::accepted(explicit()),
        "the GET context"
    );
    let results = accept.contexts[1..]
        .iter()
        .map(|context| context.result.clone())
        .collect();
    (results, accept.user_information.roles)
}

// Covers: REQ-SVC-0005, REQ-SVC-0006
#[tokio::test]
async fn an_invoked_sop_class_is_accepted_where_the_requestor_proposes_the_scp_role() {
    let scp = Scp::new(identity())
        .with_service(Get::new(records(1)).with_storage_sop_classes([ct(), mr()]));
    assert_eq!(
        scp.invoked_sop_classes().copied().collect::<Vec<_>>(),
        [ct(), mr()]
    );
    let request = negotiation(&[
        // The SCP and SCU roles proposed: the SCP role is allowed, not the SCU one.
        (ct(), &[jpeg(), implicit(), explicit()], Some(Roles::BOTH)),
        // No roles proposed: the requestor would be SCU, and no service serves MR.
        (mr(), &[explicit()], None),
        // A SOP Class the service does not send.
        (
            uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
            &[explicit()],
            Some(Roles::SCP),
        ),
    ]);
    let (results, roles) = answered(&scp, &request).await;
    // Every transfer syntax of the registry, Explicit VR Little Endian first.
    assert_eq!(results[0], ContextResult::accepted(explicit()));
    assert_eq!(results[1], ContextResult::AbstractSyntaxNotSupported);
    assert_eq!(results[2], ContextResult::AbstractSyntaxNotSupported);
    assert_eq!(
        roles,
        [RoleSelection {
            sop_class: ct().into(),
            roles: Roles::SCP,
        }]
    );

    // A compressed transfer syntax alone is accepted too: instances go as stored.
    let request = negotiation(&[(ct(), &[jpeg()], Some(Roles::SCP))]);
    let (results, _) = answered(&scp, &request).await;
    assert_eq!(results[0], ContextResult::accepted(jpeg()));
}

// Covers: REQ-SVC-0005, REQ-SVC-0006
#[tokio::test]
async fn a_service_registered_for_an_invoked_sop_class_keeps_its_syntaxes_and_gains_the_scp_role() {
    let storage = Storage::new(Keep::new())
        .with_sop_classes([ct(), mr()])
        .with_transfer_syntaxes([implicit()]);
    let get = Get::new(records(1)).with_storage_sop_classes([ct()]);
    // In either order of registration.
    for scp in [
        Scp::new(identity())
            .with_service(storage.clone())
            .with_service(get.clone()),
        Scp::new(identity())
            .with_service(get.clone())
            .with_service(storage.clone()),
    ] {
        let request = negotiation(&[
            // The Storage service's transfer syntax, not every one: Explicit is not accepted.
            (ct(), &[explicit()], Some(Roles::BOTH)),
            (ct(), &[explicit(), implicit()], Some(Roles::BOTH)),
            // Not invoked: the Storage service alone, the SCU role only.
            (mr(), &[implicit()], Some(Roles::BOTH)),
        ]);
        let (results, roles) = answered(&scp, &request).await;
        assert_eq!(results[0], ContextResult::TransferSyntaxesNotSupported);
        assert_eq!(results[1], ContextResult::accepted(implicit()));
        assert_eq!(results[2], ContextResult::accepted(implicit()));
        let role_of = |sop_class: Uid| {
            roles
                .iter()
                .find(|role| role.sop_class == sop_class.into())
                .map(|role| role.roles)
        };
        // Both: the requestor may send C-STOREs to the Storage service and receive those of the
        // C-GET on the same context.
        assert_eq!(role_of(ct()), Some(Roles::BOTH));
        assert_eq!(role_of(mr()), Some(Roles::SCU));

        // Without a Role Selection the context is the Storage service's, with the requestor as
        // SCU, as it always was.
        let request = negotiation(&[(ct(), &[implicit()], None)]);
        let (results, roles) = answered(&scp, &request).await;
        assert_eq!(results[0], ContextResult::accepted(implicit()));
        assert!(roles.is_empty());
    }
}

/// A service for the SOP Classes of a C-GET service, which replaces it, that invokes nothing and
/// does nothing.
struct Quiet;

impl Service for Quiet {
    fn sop_classes(&self) -> Vec<SopClass> {
        Get::new(records(0)).sop_classes()
    }

    fn operations(&self) -> &[CommandField] {
        &[]
    }

    async fn perform(&self, _: &mut Operation<'_>) {}
}

// Covers: REQ-SVC-0005, REQ-SVC-0006
#[tokio::test]
async fn sop_classes_reports_the_scp_role_of_the_invoked_ones_only() {
    let storage = Storage::new(Keep::new()).with_sop_classes([ct(), mr()]);
    let get = Get::new(records(1)).with_storage_sop_classes([ct()]);
    let scp = Scp::new(identity()).with_service(storage).with_service(get);
    let role_of = |scp: &Scp, sop_class: Uid| {
        scp.sop_classes()
            .find(|registered| registered.abstract_syntax == sop_class)
            .map(|registered| registered.requestor_roles)
    };
    assert_eq!(role_of(&scp, ct()), Some(Roles::BOTH));
    assert_eq!(role_of(&scp, mr()), Some(Roles::SCU));

    // Registering again does not ratchet: replaced, CT is SCU only once more.
    let scp = scp.with_service(Quiet);
    assert_eq!(role_of(&scp, ct()), Some(Roles::SCU));
    assert_eq!(role_of(&scp, mr()), Some(Roles::SCU));
}

// Covers: REQ-SVC-0005, REQ-SVC-0006
#[tokio::test]
async fn a_replaced_service_no_longer_invokes_its_sop_classes() {
    let get = Get::new(records(1)).with_storage_sop_classes([ct(), mr()]);
    let scp = Scp::new(identity()).with_service(get);
    assert_eq!(scp.invoked_sop_classes().count(), 2);

    // Replaced for the same SOP Class by one that invokes nothing.
    let scp = scp.with_service(Quiet);
    assert_eq!(scp.invoked_sop_classes().count(), 0);
    let request = negotiation(&[(ct(), &[explicit()], Some(Roles::SCP))]);
    let (results, roles) = answered(&scp, &request).await;
    assert_eq!(results[0], ContextResult::AbstractSyntaxNotSupported);
    assert!(roles.is_empty());
}

/// A service for the Verification SOP Class that invokes CT and does nothing.
struct Invoker;

impl Service for Invoker {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(uid(uids::VERIFICATION), [explicit()])]
    }

    fn operations(&self) -> &[CommandField] {
        &[]
    }

    fn invoked_sop_classes(&self) -> Vec<Uid> {
        vec![ct()]
    }

    async fn perform(&self, _: &mut Operation<'_>) {}
}

// Covers: REQ-SVC-0005, REQ-SVC-0006
#[tokio::test]
async fn a_removed_service_no_longer_invokes_its_sop_classes() {
    let scp = Scp::new(identity()).with_service(Invoker);
    assert_eq!(scp.invoked_sop_classes().collect::<Vec<_>>(), [&ct()]);
    let scp = scp.without_verification();
    assert_eq!(scp.invoked_sop_classes().count(), 0);
}

// Covers: REQ-SVC-0005
#[tokio::test]
async fn a_request_from_the_peer_during_a_get_is_refused_with_0211_and_the_run_goes_on() {
    let scp = Scp::new(identity()).with_service(Get::new(records(1)));
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let options = AssociationOptions::new();
    let accepting = async {
        let incoming = Incoming::receive(server_end, &options)
            .await
            .expect("a request");
        let connection = Connection::new(7, SocketAddr::from(([127, 0, 0, 1], 104)));
        let Answer::Accept(accept) = scp.answer(&connection, incoming.request()).await else {
            panic!("rejected");
        };
        incoming.accept(accept).await.expect("accepted")
    };
    let request = GetContexts::new()
        .request(title(ARCHIVE), title(VIEWER), scu_identity())
        .expect("at most 128 contexts");
    let (requested, mut peer) = tokio::join!(
        Association::request(client_end, request, &options),
        accepting
    );
    let mut association = requested.expect("requested");

    // The peer: receives the C-GET-RQ, sends a C-ECHO-RQ, and ends the run once the SCU has
    // answered it.
    let peer = tokio::spawn(async move {
        let Ok(Inbound::Message(Message {
            context_id,
            command: Ok(Command::CGetRq(request)),
            ..
        })) = peer.receive().await
        else {
            panic!("a C-GET-RQ");
        };
        let echo = CEchoRq::new(request.message_id.wrapping_add(50), uid(uids::VERIFICATION));
        peer.send(context_id, &echo.into(), None::<&[u8]>)
            .await
            .expect("sent");
        let Ok(Inbound::Message(Message {
            command: Ok(Command::CEchoRsp(refusal)),
            ..
        })) = peer.receive().await
        else {
            panic!("a C-ECHO-RSP");
        };
        let mut done = CGetRsp::answering(&request, Status::SUCCESS);
        done.sub_operations = performed(1, 0, 0);
        peer.send(context_id, &done.into(), None::<&[u8]>)
            .await
            .expect("sent");
        (peer, refusal)
    });

    let keep = Keep::new();
    let mut run = soon(query_retrieve::get(&mut association, &study_query(), &keep))
        .await
        .expect("sent");
    let first = soon(run.next()).await;
    assert!(
        matches!(first, Err(GetError::Unexpected(CommandField::C_ECHO_RQ))),
        "{first:?}"
    );
    assert!(soon(run.next()).await.expect("a response").is_none());
    assert_eq!(
        run.response().map(|response| response.status),
        Some(Status::SUCCESS)
    );
    let (_peer, refusal) = soon(peer).await.expect("no panic");
    assert_eq!(refusal.status, Status::UNRECOGNIZED_OPERATION);
    // The association is dropped, not released: the peer here only drives the messages.
}
