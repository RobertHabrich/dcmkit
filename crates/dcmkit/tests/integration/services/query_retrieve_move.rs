//! C-MOVE: the SCU against the SCP, which sends to a real Storage SCP over 127.0.0.1: all the
//! sub-operations succeeding, some failing or warning, all failing, an unknown and an unreachable
//! destination, cancel and shutdown, Identifiers the SCP refuses, the Move Originator, and
//! instances made from files.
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

use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::net::association::{Association, AssociationOptions, Incoming, Message, Received};
use dcmkit::net::dimse::{
    CEchoRq, CMoveRq, CMoveRsp, CStoreRq, CStoreRsp, Command, CommandField, Priority, Status,
    StatusClass, SubOperations,
};
use dcmkit::net::negotiation::{AeTitle, Answer, AssociationRequest, Name, ProposedContext};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{Implementation, WriteOptions, write_file};
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{
    self, AeRegistry, DOES_NOT_MATCH_SOP_CLASS, Destination, Destinations,
    MOVE_DESTINATION_UNKNOWN, Move, MoveError, MoveOptions, OUT_OF_RESOURCES_SUB_OPERATIONS,
    OUT_OF_RESOURCES_UNABLE_TO_CALCULATE, PENDING, Records, RetrieveCommand, RetrieveFailure,
    RetrieveHandler, RetrieveRequest, SUB_OPERATIONS_WARNING, UNABLE_TO_PROCESS, move_sop_class,
};
use dcmkit::services::scp::{Operation, Scp, Service, SopClass};
use dcmkit::services::storage::{Instance, Outcome};
use tokio::io::AsyncReadExt;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(30);

/// The AE title of the C-MOVE SCU.
const VIEWER: &str = "VIEWER";
/// The AE title of the C-MOVE SCP.
const ARCHIVE: &str = "ARCHIVE";
/// The AE title of the Storage SCP the instances go to.
const WORKSTATION: &str = "WORKSTATION";

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn title(title: &str) -> AeTitle {
    title.parse().expect("an AE title")
}

/// A made-up UID under a test root, numbered `n`.
fn made_up(n: usize) -> Uid {
    uid(&format!("1.2.826.0.1.3680043.9.9999.543.{n}"))
}

fn explicit() -> Uid {
    uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)
}

fn ct() -> Uid {
    uid(uids::CT_IMAGE_STORAGE)
}

fn mr() -> Uid {
    uid(uids::MR_IMAGE_STORAGE)
}

fn study_root() -> Uid {
    move_sop_class(Model::StudyRoot).expect("served")
}

fn identity() -> Implementation {
    Implementation::new("1.2.826.0.1.3680043.9.9999.543", "ACME_543").expect("an identity")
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

/// A C-STORE the destination received.
#[derive(Debug, Clone)]
struct Stored {
    request: CStoreRq,
    /// The Calling AE Title of its association.
    calling_ae_title: AeTitle,
    /// The Called AE Title of its association.
    called_ae_title: AeTitle,
    data: Vec<u8>,
}

/// A Storage SCP that keeps what it receives, and answers each C-STORE with the status `status`
/// gives for its SOP Instance UID, after `delay`. While `gate` is closed, it holds each C-STORE
/// after the first until it opens.
#[derive(Clone)]
struct Workstation {
    sop_classes: Vec<Uid>,
    stored: Arc<Mutex<Vec<Stored>>>,
    status: Arc<dyn Fn(Uid) -> Status + Send + Sync>,
    gate: Option<Arc<Gate>>,
    delay: Duration,
}

/// What holds a destination's C-STOREs back.
struct Gate {
    open: Notify,
    opened: std::sync::atomic::AtomicBool,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Notify::new(),
            opened: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn open(&self) {
        self.opened.store(true, Ordering::SeqCst);
        self.open.notify_waiters();
    }

    async fn pass(&self) {
        loop {
            let notified = self.open.notified();
            if self.opened.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }
}

impl Workstation {
    fn new(sop_classes: impl IntoIterator<Item = Uid>) -> Self {
        Self {
            sop_classes: sop_classes.into_iter().collect(),
            stored: Arc::default(),
            status: Arc::new(|_| Status::SUCCESS),
            gate: None,
            delay: Duration::ZERO,
        }
    }

    fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    fn with_status(mut self, status: impl Fn(Uid) -> Status + Send + Sync + 'static) -> Self {
        self.status = Arc::new(status);
        self
    }

    fn with_gate(mut self, gate: Arc<Gate>) -> Self {
        self.gate = Some(gate);
        self
    }

    fn stored(&self) -> Vec<Stored> {
        self.stored.lock().expect("not poisoned").clone()
    }
}

impl Service for Workstation {
    fn sop_classes(&self) -> Vec<SopClass> {
        self.sop_classes
            .iter()
            .map(|sop_class| SopClass::new(*sop_class, [explicit()]))
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_STORE_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CStoreRq(request) = operation.command().clone() else {
            return;
        };
        let mut data = Vec::new();
        if let Some(mut reader) = operation.data() {
            reader.read_to_end(&mut data).await.expect("the data set");
        }
        let first = self.stored.lock().expect("not poisoned").is_empty();
        if let Some(gate) = &self.gate
            && !first
        {
            gate.pass().await;
        }
        tokio::time::sleep(self.delay).await;
        let proposal = operation.proposal();
        let sop_instance = request.sop_instance.uid().expect("a UID");
        self.stored.lock().expect("not poisoned").push(Stored {
            request: request.clone(),
            calling_ae_title: proposal.calling_ae_title,
            called_ae_title: proposal.called_ae_title,
            data,
        });
        let response = CStoreRsp::answering(&request, (self.status)(sop_instance));
        let _ = operation.respond(&response.into(), None::<&[u8]>).await;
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

/// The destination, a Storage SCP, served on 127.0.0.1.
async fn serve_destination(destination: &Workstation) -> Running {
    Running::start(
        Scp::new(identity())
            .without_verification()
            .with_service(destination.clone()),
    )
    .await
}

/// A C-MOVE SCP with `service`, served on 127.0.0.1.
async fn serve_move<H: RetrieveHandler, D: Destinations>(service: Move<H, D>) -> Running {
    Running::start(Scp::new(identity()).with_service(service)).await
}

/// A registry that knows the workstation at `address`.
fn registry(address: SocketAddr) -> AeRegistry {
    AeRegistry::new().with(title(WORKSTATION), address.to_string())
}

/// An association of the SCU with the C-MOVE SCP at `address`, for the Study Root MOVE SOP
/// Class.
async fn connect(address: SocketAddr) -> Association<tokio::net::TcpStream> {
    connect_for(address, study_root()).await
}

/// An association of the SCU with the C-MOVE SCP at `address`, for `sop_class`.
async fn connect_for(address: SocketAddr, sop_class: Uid) -> Association<tokio::net::TcpStream> {
    let contexts = ProposedContext::numbered([(sop_class, [explicit()])]).expect("contexts");
    let request = AssociationRequest::new(
        title(ARCHIVE),
        title(VIEWER),
        Implementation::new("1.2.3", "ACME_SCU").expect("an identity"),
        contexts,
    );
    soon(Association::connect(
        address,
        request,
        &AssociationOptions::new(),
    ))
    .await
    .expect("an association")
}

/// What a C-MOVE came to: the numbers of each Pending response, the final response, and the
/// failed instances it named.
#[derive(Debug)]
struct Moved {
    pending: Vec<SubOperations>,
    response: CMoveRsp,
    failed: Vec<Name>,
}

/// Moves the study to the workstation through the SCP at `address`, to the end.
async fn move_study(address: SocketAddr) -> Moved {
    let mut association = connect(address).await;
    let moved = move_on(&mut association, &study_query()).await;
    soon(association.release()).await.expect("released");
    moved
}

/// Moves what `query` selects to the workstation on `association`, to the end.
async fn move_on(association: &mut Association<tokio::net::TcpStream>, query: &Query) -> Moved {
    let mut run = soon(query_retrieve::move_to(
        association,
        query,
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    let mut pending = Vec::new();
    while let Some(numbers) = soon(run.next()).await.expect("a response") {
        pending.push(numbers);
    }
    Moved {
        pending,
        response: run.response().expect("the final response").clone(),
        failed: run.failed_instances().to_vec(),
    }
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

// Covers: REQ-SVC-0004
#[tokio::test]
async fn every_instance_arrives_and_the_move_succeeds() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(3), registry(workstation.address))).await;

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::move_to_with(
        &mut association,
        &study_query(),
        title(WORKSTATION),
        &MoveOptions::new().with_priority(Priority::High),
    ))
    .await
    .expect("sent");
    let message_id = run.message_id();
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
    soon(association.release()).await.expect("released");

    let stored = destination.stored();
    assert_eq!(stored.len(), 3);
    for (n, stored) in stored.iter().enumerate() {
        assert_eq!(stored.request.sop_instance, Name::Valid(made_up(n + 1)));
        // The Storage SCU is the C-MOVE SCP, calling the destination (PS3.4 §C.4.2.3.1).
        assert_eq!(stored.calling_ae_title, title(ARCHIVE));
        assert_eq!(stored.called_ae_title, title(WORKSTATION));
        // The Move Originator is the C-MOVE SCU and its request (PS3.7 §9.3.1.1).
        assert_eq!(stored.request.move_originator_ae_title, Some(title(VIEWER)));
        assert_eq!(stored.request.move_originator_message_id, Some(message_id));
        // The same priority as the C-MOVE (PS3.4 §C.4.2.1.2).
        assert_eq!(stored.request.priority, Priority::High);
        let expected =
            Instance::from_dataset(&record(ct(), n + 1), TransferSyntax::ExplicitVrLittleEndian)
                .expect("an instance");
        let mut bytes = Vec::new();
        expected
            .data()
            .await
            .expect("its data")
            .read_to_end(&mut bytes)
            .await
            .expect("read");
        assert_eq!(stored.data, bytes);
    }
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn some_failing_and_some_warning_is_a_warning_with_the_failed_list() {
    let warned = made_up(2);
    let refused = made_up(3);
    let destination = Workstation::new([ct()]).with_status(move |sop_instance| {
        if sop_instance == warned {
            Status::from_code(0xB007)
        } else if sop_instance == refused {
            Status::from_code(0xA700)
        } else {
            Status::SUCCESS
        }
    });
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(4), registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(
        moved.pending,
        [
            pending(3, 1, 0, 0),
            pending(2, 1, 0, 1),
            pending(1, 1, 1, 1),
            pending(0, 2, 1, 1)
        ]
    );
    assert_eq!(moved.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(moved.response.sub_operations, performed(2, 1, 1));
    assert!(moved.response.has_identifier);
    assert_eq!(moved.failed, names([3]));
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn every_instance_warning_is_a_warning_without_a_list() {
    let destination = Workstation::new([ct()]).with_status(|_| Status::from_code(0xB000));
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(2), registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(moved.response.sub_operations, performed(0, 0, 2));
    assert!(!moved.response.has_identifier);
    assert!(moved.failed.is_empty());
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn every_instance_refused_is_a_failure_with_every_uid_listed() {
    let destination = Workstation::new([ct()]).with_status(|_| Status::from_code(0xC000));
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(3), registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.pending.len(), 3);
    // Failed: Sub-operations Complete - All yielding Failure (PS3.4 Table C.4-2).
    assert_eq!(moved.response.status, UNABLE_TO_PROCESS);
    assert_eq!(moved.response.status.class(), StatusClass::Failure);
    assert_eq!(moved.response.sub_operations, performed(0, 3, 0));
    assert_eq!(moved.failed, names([1, 2, 3]));
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn an_instance_without_an_accepted_context_fails() {
    // The destination stores CT only: the MR instance has no presentation context (PS3.4
    // §C.4.2.3.1).
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let records = Records::new([record(ct(), 1), record(mr(), 2), record(ct(), 3)]);
    let archive = serve_move(Move::new(records, registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(moved.response.sub_operations, performed(2, 1, 0));
    assert_eq!(moved.failed, names([2]));
    assert_eq!(destination.stored().len(), 2);
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn an_unknown_destination_is_refused() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let registry = AeRegistry::new().with(title("ELSEWHERE"), workstation.address.to_string());
    let archive = serve_move(Move::new(records(2), registry)).await;

    let moved = move_study(archive.address).await;
    assert!(moved.pending.is_empty());
    assert_eq!(moved.response.status, MOVE_DESTINATION_UNKNOWN);
    assert_eq!(moved.response.sub_operations, performed(0, 0, 0));
    let comment = moved.response.detail.error_comment.expect("a comment");
    let comment = comment.valid().expect("well-formed");
    assert!(comment.as_str().contains(WORKSTATION), "{comment:?}");
    assert!(moved.response.detail.offending_elements.is_none());
    assert!(!moved.response.has_identifier);
    assert!(destination.stored().is_empty());
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn an_unreachable_destination_fails_every_sub_operation() {
    // A port nothing listens on.
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        listener.local_addr().expect("its address")
    };
    let archive = serve_move(Move::new(records(3), registry(closed))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.pending.len(), 3);
    assert_eq!(moved.pending.last(), Some(&pending(0, 0, 3, 0)));
    // Refused: Out of resources - Unable to perform sub-operations (PS3.4 Table C.4-2).
    assert_eq!(moved.response.status, OUT_OF_RESOURCES_SUB_OPERATIONS);
    assert_eq!(moved.response.sub_operations, performed(0, 3, 0));
    assert_eq!(moved.failed, names([1, 2, 3]));
    archive.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn a_failed_list_too_long_for_ui_arrives_whole() {
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        listener.local_addr().expect("its address")
    };
    // 1300 UIDs of 60 characters: some 79 000 bytes, more than a UI's 16-bit Value Length can
    // hold in Explicit VR Little Endian (PS3.5 §6.2.2).
    let uids: Vec<Uid> = (0..1300)
        .map(|n| {
            uid(&format!(
                "1.2.826.0.1.3680043.9.9999.543.1234567890.1234567890.{}",
                100_000 + n
            ))
        })
        .collect();
    let watch = Watch {
        instances: uids
            .iter()
            .map(|&sop_instance| {
                Instance::from_encoded(ct(), sop_instance, explicit(), vec![0; 8])
                    .expect("an instance")
            })
            .collect(),
        ..Watch::default()
    };
    let archive = serve_move(Move::new(watch, registry(closed))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.pending.len(), 1300);
    assert_eq!(moved.response.status, OUT_OF_RESOURCES_SUB_OPERATIONS);
    assert_eq!(moved.response.sub_operations, performed(0, 1300, 0));
    assert!(moved.response.has_identifier);
    let expected: Vec<Name> = uids.into_iter().map(Name::Valid).collect();
    assert_eq!(moved.failed, expected);
    archive.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn no_instances_is_a_success_without_sub_operations() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(Records::new([]), registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert!(moved.pending.is_empty());
    assert_eq!(moved.response.status, Status::SUCCESS);
    assert_eq!(moved.response.sub_operations, performed(0, 0, 0));
    archive.stop().await;
    workstation.stop().await;
}

// --- Cancel ---

// Covers: REQ-SVC-0004
#[tokio::test]
async fn a_cancel_lets_the_store_in_flight_end_and_starts_no_more() {
    let gate = Gate::new();
    let destination = Workstation::new([ct()]).with_gate(Arc::clone(&gate));
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(5), registry(workstation.address))).await;

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::move_to(
        &mut association,
        &study_query(),
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    // The first instance is stored; the second is held at the destination.
    let first = soon(run.next()).await.expect("a response");
    assert_eq!(first, Some(pending(4, 1, 0, 0)));
    soon(run.cancel()).await.expect("cancelled");
    // Time for the SCP to read the C-CANCEL while the second C-STORE is in flight.
    tokio::time::sleep(Duration::from_millis(300)).await;
    gate.open();
    let mut later = Vec::new();
    while let Some(numbers) = soon(run.next()).await.expect("a response") {
        later.push(numbers);
    }
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    let numbers = response.sub_operations;
    let completed = numbers.completed.expect("Completed");
    // The C-STORE in flight ended; none started after the C-CANCEL was read.
    assert!(completed >= 2, "{numbers:?}");
    assert_eq!(numbers.failed, Some(0));
    assert_eq!(numbers.warning, Some(0));
    // Those not initiated are the remaining ones (PS3.4 §C.4.2.3.1).
    let remaining = numbers.remaining.expect("Remaining");
    assert!(remaining >= 1, "{numbers:?}");
    assert_eq!(completed + remaining, 5);
    assert!(!response.has_identifier);
    assert_eq!(destination.stored().len(), usize::from(completed));
    // No Pending response after the C-CANCEL was read.
    assert!(later.len() < usize::from(completed), "{later:?}");
    // The association goes on.
    let moved = move_on(&mut association, &study_query()).await;
    assert_eq!(moved.response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");
    archive.stop().await;
    workstation.stop().await;
}

// --- Time ---

/// The idle timeout of the C-MOVE SCP's associations in the tests of time: half as long as a
/// sub-operation of theirs, and long enough for the ordinary waits around it on a slow runner.
const SHORT_IDLE: Duration = Duration::from_secs(1);

/// A C-MOVE SCP with `service`, served on 127.0.0.1, whose associations have an idle timeout of
/// [`SHORT_IDLE`].
async fn serve_move_impatient<H: RetrieveHandler, D: Destinations>(service: Move<H, D>) -> Running {
    let association = AssociationOptions::new().with_idle_timeout(Some(SHORT_IDLE));
    let options = ServerOptions::new().with_association(association);
    Running::start_with(Scp::new(identity()).with_service(service), options).await
}

// Covers: REQ-SVC-0004
// #723: the SCP's wait for a C-CANCEL is not idle: a sub-operation twice as long as the idle
// timeout of its association does not abort the C-MOVE. The SCU's idle timeout, the default 60
// seconds, exceeds the gap between the responses.
#[tokio::test]
async fn a_sub_operation_longer_than_the_idle_timeout_completes() {
    let destination = Workstation::new([ct()]).with_delay(SHORT_IDLE * 2);
    let workstation = serve_destination(&destination).await;
    let archive = serve_move_impatient(Move::new(records(1), registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.pending, [pending(0, 1, 0, 0)]);
    assert_eq!(moved.response.status, Status::SUCCESS);
    assert_eq!(moved.response.sub_operations, performed(1, 0, 0));
    assert_eq!(destination.stored().len(), 1);
    archive.stop().await;
    workstation.stop().await;
}

/// A handler that takes `.0` to name the instances of `.1`.
struct Slow(Duration, Records);

impl RetrieveHandler for Slow {
    async fn instances(&self, request: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        tokio::time::sleep(self.0).await;
        self.1.instances(request).await
    }
}

// Covers: REQ-SVC-0004
// #723: nor does a handler that runs longer than the idle timeout, before any response.
#[tokio::test]
async fn a_handler_longer_than_the_idle_timeout_completes() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let handler = Slow(SHORT_IDLE * 2, records(2));
    let archive = serve_move_impatient(Move::new(handler, registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.response.status, Status::SUCCESS);
    assert_eq!(moved.response.sub_operations, performed(2, 0, 0));
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
// #723: a C-CANCEL that comes after the SCP has waited for it longer than its idle timeout still
// reaches the operation.
#[tokio::test]
async fn a_cancel_after_a_wait_longer_than_the_idle_timeout_is_a_cancel() {
    let gate = Gate::new();
    let destination = Workstation::new([ct()]).with_gate(Arc::clone(&gate));
    let workstation = serve_destination(&destination).await;
    let archive = serve_move_impatient(Move::new(records(3), registry(workstation.address))).await;

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::move_to(
        &mut association,
        &study_query(),
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    assert_eq!(
        soon(run.next()).await.expect("a response"),
        Some(pending(2, 1, 0, 0))
    );
    // The second C-STORE is held at the destination, and the SCP waits.
    tokio::time::sleep(SHORT_IDLE * 2).await;
    soon(run.cancel()).await.expect("cancelled");
    tokio::time::sleep(Duration::from_millis(300)).await;
    gate.open();
    while soon(run.next()).await.expect("a response").is_some() {}
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    assert_eq!(
        response.sub_operations,
        SubOperations {
            remaining: Some(1),
            completed: Some(2),
            failed: Some(0),
            warning: Some(0),
        }
    );
    soon(association.release()).await.expect("released");
    archive.stop().await;
    workstation.stop().await;
}

/// A handler that never names its instances, and says when it has started.
struct Stuck(Arc<Notify>);

impl RetrieveHandler for Stuck {
    async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        self.0.notify_one();
        std::future::pending().await
    }
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn a_cancel_while_the_handler_runs_is_a_cancel_without_sub_operations() {
    let started = Arc::new(Notify::new());
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(
        Stuck(Arc::clone(&started)),
        registry(workstation.address),
    ))
    .await;

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::move_to(
        &mut association,
        &study_query(),
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    soon(started.notified()).await;
    soon(run.cancel()).await.expect("cancelled");
    assert_eq!(soon(run.next()).await.expect("a response"), None);
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    assert_eq!(response.sub_operations, performed(0, 0, 0));
    soon(association.release()).await.expect("released");
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn the_shutdown_during_the_sub_operations_is_a_cancel() {
    let gate = Gate::new();
    let destination = Workstation::new([ct()]).with_gate(Arc::clone(&gate));
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(3), registry(workstation.address))).await;

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::move_to(
        &mut association,
        &study_query(),
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    assert_eq!(
        soon(run.next()).await.expect("a response"),
        Some(pending(2, 1, 0, 0))
    );
    let _ = archive.stop.send(());
    tokio::time::sleep(Duration::from_millis(300)).await;
    gate.open();
    while soon(run.next()).await.expect("a response").is_some() {}
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    let numbers = response.sub_operations;
    assert_eq!(
        numbers.completed.zip(numbers.remaining).map(|(c, r)| c + r),
        Some(3)
    );
    drop(association);
    soon(archive.serving).await.expect("the server ends");
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn a_cancel_after_a_failure_answers_cancel_with_the_failed_list() {
    let gate = Gate::new();
    let destination = Workstation::new([ct()])
        .with_status(|sop_instance| {
            if sop_instance == made_up(1) {
                Status::from_code(0xA700)
            } else {
                Status::SUCCESS
            }
        })
        .with_gate(Arc::clone(&gate));
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(4), registry(workstation.address))).await;

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::move_to(
        &mut association,
        &study_query(),
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    // The first instance is refused; the second is held at the destination.
    assert_eq!(
        soon(run.next()).await.expect("a response"),
        Some(pending(3, 0, 1, 0))
    );
    soon(run.cancel()).await.expect("cancelled");
    // Time for the SCP to read the C-CANCEL while the second C-STORE is in flight.
    tokio::time::sleep(Duration::from_millis(300)).await;
    gate.open();
    while soon(run.next()).await.expect("a response").is_some() {}
    let response = run.response().expect("the final response");
    assert_eq!(response.status, Status::CANCEL);
    let numbers = response.sub_operations;
    assert_eq!(numbers.failed, Some(1));
    assert_eq!(numbers.warning, Some(0));
    let completed = numbers.completed.expect("Completed");
    assert!(completed >= 1, "{numbers:?}");
    assert_eq!(
        numbers.remaining.map(|remaining| remaining + completed),
        Some(3)
    );
    // Cancel carries the list when a sub-operation failed (PS3.4 §C.4.2.1.4.2).
    assert!(response.has_identifier);
    assert_eq!(run.failed_instances(), names([1]));
    soon(association.release()).await.expect("released");
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn an_scu_that_drops_the_association_stops_the_sub_operations() {
    let gate = Gate::new();
    let destination = Workstation::new([ct()]).with_gate(Arc::clone(&gate));
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(5), registry(workstation.address))).await;

    let mut association = connect(archive.address).await;
    let mut run = soon(query_retrieve::move_to(
        &mut association,
        &study_query(),
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    assert_eq!(
        soon(run.next()).await.expect("a response"),
        Some(pending(4, 1, 0, 0))
    );
    // The second C-STORE is held at the destination when the SCU goes away.
    drop(run);
    drop(association);
    // Time for the SCP to find the association gone while the second C-STORE is in flight.
    tokio::time::sleep(Duration::from_millis(300)).await;
    gate.open();
    // The SCP lets the C-STORE in flight end, starts no more, and the server stops at once.
    let stopping = std::time::Instant::now();
    archive.stop().await;
    assert!(
        stopping.elapsed() < Duration::from_secs(5),
        "{:?}",
        stopping.elapsed()
    );
    let stored = destination.stored().len();
    assert!((2..5).contains(&stored), "{stored}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        destination.stored().len(),
        stored,
        "no C-STORE after the end"
    );
    workstation.stop().await;
}

// --- The SCP's handler, and what it is given ---

/// A handler that keeps the request it is given, names `instances`, and counts the
/// sub-operations it is told of, keeping the transfer syntax each was sent in.
#[derive(Default)]
struct Watch {
    query: Mutex<Option<Query>>,
    request: Mutex<Option<RetrieveCommand>>,
    calling: Mutex<Option<AeTitle>>,
    instances: Vec<Instance>,
    told: AtomicUsize,
    stored: AtomicUsize,
    sent_in: Mutex<Vec<Option<Uid>>>,
}

impl RetrieveHandler for Watch {
    async fn instances(&self, request: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        *self.query.lock().expect("not poisoned") = Some(request.query().clone());
        *self.request.lock().expect("not poisoned") = Some(request.request().clone());
        *self.calling.lock().expect("not poisoned") = Some(request.calling_ae_title());
        Ok(self.instances.clone())
    }

    async fn sub_operation(&self, _: &RetrieveRequest, outcome: &Outcome) {
        self.told.fetch_add(1, Ordering::SeqCst);
        self.sent_in
            .lock()
            .expect("not poisoned")
            .push(outcome.transfer_syntax);
        if outcome.is_stored() {
            self.stored.fetch_add(1, Ordering::SeqCst);
        }
    }
}

// Covers: REQ-SVC-0004, REQ-SVC-0006
#[tokio::test]
async fn the_handler_sees_only_the_unique_keys_and_hears_of_each_sub_operation() {
    let destination = Workstation::new([ct()]).with_status(|sop_instance| {
        if sop_instance == made_up(2) {
            Status::from_code(0xA700)
        } else {
            Status::SUCCESS
        }
    });
    let workstation = serve_destination(&destination).await;
    let watch = Arc::new(Watch {
        instances: (1..=3)
            .map(|n| {
                Instance::from_dataset(&record(ct(), n), TransferSyntax::ExplicitVrLittleEndian)
                    .expect("an instance")
            })
            .collect(),
        ..Watch::default()
    });
    let archive = serve_move(Move::new(Arc::clone(&watch), registry(workstation.address))).await;

    // Keys beside the Unique Key, at the query's level: ignored (PS3.4 §C.4.2.1.4.1).
    let query = study_query()
        .with_key(Key::universal(tags::STUDY_DATE, Vr::Da).expect("a key"))
        .with_key(Key::universal(tags::STUDY_DESCRIPTION, Vr::Lo).expect("a key"));
    let mut association = connect(archive.address).await;
    let moved = move_on(&mut association, &query).await;
    soon(association.release()).await.expect("released");
    assert_eq!(moved.response.sub_operations, performed(2, 1, 0));

    let seen = watch
        .query
        .lock()
        .expect("not poisoned")
        .clone()
        .expect("a query");
    assert_eq!(seen, study_query());
    let Some(RetrieveCommand::Move(request)) = watch.request.lock().expect("not poisoned").clone()
    else {
        panic!("a C-MOVE");
    };
    assert_eq!(request.move_destination, title(WORKSTATION));
    assert_eq!(request.sop_class, Name::Valid(study_root()));
    assert_eq!(
        *watch.calling.lock().expect("not poisoned"),
        Some(title(VIEWER))
    );
    assert_eq!(watch.told.load(Ordering::SeqCst), 3);
    assert_eq!(watch.stored.load(Ordering::SeqCst), 2);
    // Each sent as stored, the one refused too.
    assert_eq!(
        *watch.sent_in.lock().expect("not poisoned"),
        [Some(explicit()); 3]
    );
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn keys_that_are_no_unique_keys_of_the_level_or_above_are_ignored() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let watch = Arc::new(Watch::default());
    let archive = serve_move(Move::new(Arc::clone(&watch), registry(workstation.address))).await;

    // A STUDY move of the Patient Root model with Patient Name, a key of the level above that is
    // not its Unique Key, and SOP Instance UID and Modality, keys of levels below: a baseline
    // C-FIND SCP refuses these (PS3.4 §C.4.1.2.1), a C-MOVE SCP acts on the Unique Keys alone
    // (PS3.4 §C.4.2.3.1).
    let single = |text: &str| Matching::Single(KeyValue::Text(text.into()));
    let unique = Query::new(Model::PatientRoot, Level::Study)
        .with_key(Key::new(tags::PATIENT_ID, Vr::Lo, single("P1")).expect("a key"))
        .with_key(
            Key::new(tags::STUDY_INSTANCE_UID, Vr::Ui, single(study().as_str())).expect("a key"),
        );
    let query = unique
        .clone()
        .with_key(Key::new(tags::PATIENT_NAME, Vr::Pn, single("DOE^JANE")).expect("a key"))
        .with_key(
            Key::new(tags::SOP_INSTANCE_UID, Vr::Ui, single(made_up(1).as_str())).expect("a key"),
        )
        .with_key(Key::universal(tags::MODALITY, Vr::Cs).expect("a key"))
        .with_key(Key::universal(tags::STUDY_DATE, Vr::Da).expect("a key"));
    let patient_root = move_sop_class(Model::PatientRoot).expect("served");
    let mut association = connect_for(archive.address, patient_root).await;
    let moved = move_on(&mut association, &query).await;
    soon(association.release()).await.expect("released");
    assert_eq!(moved.response.status, Status::SUCCESS);
    let seen = watch
        .query
        .lock()
        .expect("not poisoned")
        .clone()
        .expect("a query");
    assert_eq!(seen, unique);
    archive.stop().await;
    workstation.stop().await;
}

/// A handler that fails with `failure`.
struct Failing(RetrieveFailure);

impl RetrieveHandler for Failing {
    async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
        Err(self.0.clone())
    }
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn a_failing_handler_is_answered_with_its_failure() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let failure = RetrieveFailure::out_of_resources()
        .with_offending_elements([tags::STUDY_INSTANCE_UID])
        .with_error_comment(dcmkit::net::dimse::ErrorComment::new("busy").expect("a comment"));
    let archive = serve_move(Move::new(Failing(failure), registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.response.status, OUT_OF_RESOURCES_UNABLE_TO_CALCULATE);
    assert_eq!(
        moved
            .response
            .detail
            .error_comment
            .and_then(|c| c.valid().map(|c| c.as_str().to_owned())),
        Some("busy".to_owned())
    );
    // PS3.4 Table C.4-2 relates no Offending Element to A701H.
    assert!(moved.response.detail.offending_elements.is_none());
    assert_eq!(moved.response.sub_operations, performed(0, 0, 0));
    archive.stop().await;
    workstation.stop().await;
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn records_send_the_matching_instances_once_and_skip_what_is_no_instance() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let mut study_only = Dataset::new();
    study_only
        .set_uid(tags::STUDY_INSTANCE_UID, study().as_str())
        .expect("a UID");
    let mut elsewhere = record(ct(), 9);
    elsewhere
        .set_uid(tags::STUDY_INSTANCE_UID, made_up(3000).as_str())
        .expect("a UID");
    let records = Records::new([
        study_only,
        record(ct(), 1),
        record(ct(), 1),
        elsewhere,
        record(ct(), 2),
    ]);
    let archive = serve_move(Move::new(records, registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.response.status, Status::SUCCESS);
    assert_eq!(moved.response.sub_operations, performed(2, 0, 0));
    let stored: Vec<_> = destination
        .stored()
        .into_iter()
        .map(|stored| stored.request.sop_instance)
        .collect();
    assert_eq!(stored, names([1, 2]));
    archive.stop().await;
    workstation.stop().await;
}

/// Resolves every Move Destination to the one destination, called by another AE title.
struct Elsewhere(SocketAddr);

impl Destinations for Elsewhere {
    async fn resolve(&self, _: AeTitle, request: &RetrieveRequest) -> Option<Destination> {
        // Only for the viewer.
        (request.calling_ae_title() == title(VIEWER))
            .then(|| Destination::new(self.0.to_string(), title("STORE_SCP")))
    }
}

// Covers: REQ-SVC-0004, REQ-SVC-0006
#[tokio::test]
async fn destinations_of_the_application_resolve_the_move_destination() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(Move::new(records(1), Elsewhere(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.response.status, Status::SUCCESS);
    let stored = destination.stored();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].called_ae_title, title("STORE_SCP"));
    archive.stop().await;
    workstation.stop().await;
}

// --- Identifiers the SCP refuses ---

/// Sends a C-MOVE-RQ with `identifier` as it is on `association`, and receives the final
/// response.
async fn raw_move(
    association: &mut Association<tokio::net::TcpStream>,
    identifier: &[u8],
) -> CMoveRsp {
    let message_id = association.next_message_id();
    let request = CMoveRq::new(
        message_id,
        study_root(),
        Priority::Medium,
        title(WORKSTATION),
    );
    soon(association.send(1, &request.into(), Some(identifier)))
        .await
        .expect("sent");
    loop {
        let received = soon(association.receive()).await.expect("a message");
        let Received::Message(Message { command, .. }) = received else {
            panic!("the association ended");
        };
        let Ok(Command::CMoveRsp(response)) = command else {
            panic!("a C-MOVE-RSP");
        };
        if response.status.class() != StatusClass::Pending {
            return response;
        }
    }
}

/// `dataset` in Explicit VR Little Endian.
fn encoded(dataset: &Dataset<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    dcmkit::parser::encode_dataset(
        dataset,
        TransferSyntax::ExplicitVrLittleEndian,
        dcmkit::encoding::EncodeOptions::new(),
        &mut bytes,
    )
    .expect("encoded");
    bytes
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn identifiers_that_are_no_query_are_refused_and_the_association_goes_on() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let archive = serve_move(
        Move::new(records(1), registry(workstation.address)).with_max_identifier_len(256),
    )
    .await;
    let mut association = connect(archive.address).await;

    // Garbage: Failed: Unable to process.
    let garbage = [0x08, 0x00, 0x52, 0x00, b'C', b'S', 0xFF, 0x7F, b'S', b'T'];
    let response = raw_move(&mut association, &garbage).await;
    assert_eq!(response.status, UNABLE_TO_PROCESS);
    assert!(response.detail.error_comment.is_some());

    // Longer than the bound: the same.
    let mut long = Dataset::new();
    long.insert(DataElement::bytes(
        tags::QUERY_RETRIEVE_LEVEL,
        Vr::Cs,
        b"STUDY ".to_vec(),
    ));
    long.insert(DataElement::bytes(
        tags::STUDY_DESCRIPTION,
        Vr::Lo,
        vec![b'A'; 512],
    ));
    let response = raw_move(&mut association, &encoded(&long)).await;
    assert_eq!(response.status, UNABLE_TO_PROCESS);

    // No Query/Retrieve Level: Error: Data Set does not match SOP Class, naming it.
    let mut no_level = Dataset::new();
    no_level
        .set_uid(tags::STUDY_INSTANCE_UID, study().as_str())
        .expect("a UID");
    let response = raw_move(&mut association, &encoded(&no_level)).await;
    assert_eq!(response.status, DOES_NOT_MATCH_SOP_CLASS);
    assert_eq!(
        response.detail.offending_elements,
        Some(dcmkit::net::dimse::Detail::Valid(vec![
            tags::QUERY_RETRIEVE_LEVEL
        ]))
    );
    assert_eq!(response.sub_operations, performed(0, 0, 0));
    assert!(destination.stored().is_empty());

    // The association goes on.
    let moved = move_on(&mut association, &study_query()).await;
    assert_eq!(moved.response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");
    archive.stop().await;
    workstation.stop().await;
}

/// Moves what `query` selects on `association`, and gives the final response.
async fn final_response(
    association: &mut Association<tokio::net::TcpStream>,
    query: &Query,
) -> CMoveRsp {
    move_on(association, query).await.response
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn a_unique_key_of_the_level_that_names_no_entity_is_refused() {
    let destination = Workstation::new([ct()]);
    let workstation = serve_destination(&destination).await;
    let watch = Arc::new(Watch::default());
    let archive = serve_move(Move::new(Arc::clone(&watch), registry(workstation.address))).await;
    let offending = |tag| Some(dcmkit::net::dimse::Detail::Valid(vec![tag]));

    // An empty Study Instance UID at the STUDY level: Universal Matching, no single value or
    // list of UIDs (PS3.4 §C.4.2.2.1).
    let mut association = connect(archive.address).await;
    let universal = Query::new(Model::StudyRoot, Level::Study)
        .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui).expect("a key"));
    let response = final_response(&mut association, &universal).await;
    assert_eq!(response.status, DOES_NOT_MATCH_SOP_CLASS);
    assert_eq!(
        response.detail.offending_elements,
        offending(tags::STUDY_INSTANCE_UID)
    );
    assert!(response.detail.error_comment.is_some());
    assert!(!response.has_identifier);
    // The association goes on.
    let moved = move_on(&mut association, &study_query()).await;
    assert_eq!(moved.response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");

    // Patient ID `*` at the PATIENT level: Wild Card Matching, which a C-FIND accepts there.
    let patient_root = move_sop_class(Model::PatientRoot).expect("served");
    let mut association = connect_for(archive.address, patient_root).await;
    let wild = Query::new(Model::PatientRoot, Level::Patient).with_key(
        Key::new(tags::PATIENT_ID, Vr::Lo, Matching::WildCard("*".into())).expect("a key"),
    );
    let response = final_response(&mut association, &wild).await;
    assert_eq!(response.status, DOES_NOT_MATCH_SOP_CLASS);
    assert_eq!(
        response.detail.offending_elements,
        offending(tags::PATIENT_ID)
    );
    // The same key at a level above: refused by the hierarchical rules (PS3.4 §C.4.1.2.1).
    let above = Query::new(Model::PatientRoot, Level::Study)
        .with_key(
            Key::new(tags::PATIENT_ID, Vr::Lo, Matching::WildCard("*".into())).expect("a key"),
        )
        .with_key(
            Key::new(
                tags::STUDY_INSTANCE_UID,
                Vr::Ui,
                Matching::Single(KeyValue::Text(study().as_str().into())),
            )
            .expect("a key"),
        );
    let response = final_response(&mut association, &above).await;
    assert_eq!(response.status, DOES_NOT_MATCH_SOP_CLASS);
    assert_eq!(
        response.detail.offending_elements,
        offending(tags::PATIENT_ID)
    );
    soon(association.release()).await.expect("released");

    // Neither reached the handler; only the move in between did.
    assert_eq!(
        watch.query.lock().expect("not poisoned").clone(),
        Some(study_query())
    );
    assert!(
        destination.stored().is_empty(),
        "the handler names no instances"
    );
    archive.stop().await;
    workstation.stop().await;
}

// --- The SCU ---

// Covers: REQ-SVC-0004
#[tokio::test]
async fn no_accepted_context_is_an_error_before_anything_is_sent() {
    let archive = serve_move(Move::new(records(1), AeRegistry::new())).await;
    // A context for the Patient Root MOVE SOP Class only.
    let patient_root = move_sop_class(Model::PatientRoot).expect("served");
    let contexts = ProposedContext::numbered([(patient_root, [explicit()])]).expect("contexts");
    let request = AssociationRequest::new(title(ARCHIVE), title(VIEWER), identity(), contexts);
    let mut association = soon(Association::connect(
        archive.address,
        request,
        &AssociationOptions::new(),
    ))
    .await
    .expect("an association");
    let refused = query_retrieve::move_to(&mut association, &study_query(), title(WORKSTATION))
        .await
        .expect_err("no context");
    assert!(
        matches!(refused, MoveError::NotAccepted { sop_class } if sop_class == study_root()),
        "{refused:?}"
    );
    soon(association.release()).await.expect("released");
    archive.stop().await;
}

// --- Instances from files ---

/// A file in the temporary directory, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn with(name: &str, bytes: &[u8]) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("dcmkit-543-it-{}-{n}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).expect("written");
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `record(ct(), n)` as a Part-10 file in Explicit VR Little Endian: its bytes, and where its
/// data set starts.
fn part10(n: usize) -> (Vec<u8>, usize) {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), record(ct(), n));
    let written = write_file(
        &file,
        TransferSyntax::ExplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .expect("written");
    let data = encoded(&record(ct(), n));
    let start = written.bytes.len() - data.len();
    assert_eq!(written.bytes[start..], data[..]);
    (written.bytes, start)
}

// Covers: REQ-SVC-0004, REQ-SVC-0007
#[tokio::test]
async fn instances_from_files_are_read_when_sent_and_failures_then_are_failed_sub_operations() {
    let (bytes, start) = part10(1);
    let good = TempFile::with("good.dcm", &bytes);
    let missing = std::env::temp_dir().join(format!(
        "dcmkit-543-it-{}-never-written.dcm",
        std::process::id()
    ));
    let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let instances = vec![
        Instance::from_file(&good.0, ct(), made_up(1), explicit()),
        // Nothing is read until it is sent: a file that does not exist makes an instance.
        Instance::from_file(&missing, ct(), made_up(2), explicit()),
        // The file declares another transfer syntax than the caller says.
        Instance::from_file(&good.0, ct(), made_up(3), implicit),
    ];
    assert_eq!(instances[1].path(), Some(missing.as_path()));
    assert_eq!(instances[1].data_len(), None);

    let destination = Workstation::new([ct()]);
    let destination_implicit = destination.clone();
    let workstation = Running::start(
        Scp::new(identity())
            .without_verification()
            .with_service(Both(destination_implicit)),
    )
    .await;
    let watch = Watch {
        instances,
        ..Watch::default()
    };
    let archive = serve_move(Move::new(watch, registry(workstation.address))).await;

    let moved = move_study(archive.address).await;
    assert_eq!(moved.response.status, SUB_OPERATIONS_WARNING);
    assert_eq!(moved.response.sub_operations, performed(1, 2, 0));
    assert_eq!(moved.failed, names([2, 3]));
    let stored = destination.stored();
    assert_eq!(stored.len(), 1);
    // The data set as it is stored in the file (REQ-SVC-0007).
    assert_eq!(stored[0].data, bytes[start..]);
    archive.stop().await;
    workstation.stop().await;
}

/// A destination that accepts its SOP Classes in Implicit VR Little Endian too.
#[derive(Clone)]
struct Both(Workstation);

impl Service for Both {
    fn sop_classes(&self) -> Vec<SopClass> {
        self.0
            .sop_classes
            .iter()
            .map(|sop_class| {
                SopClass::new(
                    *sop_class,
                    [explicit(), uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
                )
            })
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        self.0.operations()
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        self.0.perform(operation).await;
    }
}

// Covers: REQ-SVC-0004
#[test]
fn the_pending_status_is_ff00() {
    assert_eq!(PENDING.code(), 0xFF00);
    assert_eq!(PENDING.class(), StatusClass::Pending);
}

// Covers: REQ-SVC-0004
#[tokio::test]
async fn a_request_from_the_peer_during_a_move_is_refused_with_0211_and_the_run_goes_on() {
    let scp = Scp::new(identity()).with_service(Move::new(
        records(1),
        registry(SocketAddr::from(([127, 0, 0, 1], 11112))),
    ));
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
    let contexts = ProposedContext::numbered([(study_root(), [explicit()])]).expect("contexts");
    let request = AssociationRequest::new(
        title(ARCHIVE),
        title(VIEWER),
        Implementation::new("1.2.3", "ACME_SCU").expect("an identity"),
        contexts,
    );
    let (requested, mut peer) = tokio::join!(
        Association::request(client_end, request, &options),
        accepting
    );
    let mut association = requested.expect("requested");

    // The peer: receives the C-MOVE-RQ, sends a C-ECHO-RQ, and ends the run once the SCU has
    // answered it.
    let peer = tokio::spawn(async move {
        let Ok(Received::Message(Message {
            context_id,
            command: Ok(Command::CMoveRq(request)),
            ..
        })) = peer.receive().await
        else {
            panic!("a C-MOVE-RQ");
        };
        let echo = CEchoRq::new(request.message_id.wrapping_add(50), uid(uids::VERIFICATION));
        peer.send(context_id, &echo.into(), None::<&[u8]>)
            .await
            .expect("sent");
        let Ok(Received::Message(Message {
            command: Ok(Command::CEchoRsp(refusal)),
            ..
        })) = peer.receive().await
        else {
            panic!("a C-ECHO-RSP");
        };
        let mut done = CMoveRsp::answering(&request, Status::SUCCESS);
        done.sub_operations = performed(1, 0, 0);
        peer.send(context_id, &done.into(), None::<&[u8]>)
            .await
            .expect("sent");
        (peer, refusal)
    });

    let mut run = soon(query_retrieve::move_to(
        &mut association,
        &study_query(),
        title(WORKSTATION),
    ))
    .await
    .expect("sent");
    let first = soon(run.next()).await;
    assert!(
        matches!(first, Err(MoveError::Unexpected(CommandField::C_ECHO_RQ))),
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
