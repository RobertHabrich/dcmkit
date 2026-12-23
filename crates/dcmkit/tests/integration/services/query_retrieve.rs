//! C-FIND: the SCU against the SCP, over connections in memory, at each level of the Patient Root
//! and Study Root models; cancel, backpressure, malformed and oversized Identifiers, the
//! failures of a handler, and the server's shutdown.
//!
//! The timers are real, and short: a paused clock would run ahead while the runtime waits for
//! the connection.

// Under Miri, which runs code many times slower, the real timers of these tests would run out
// before what they wait for; the library has no `unsafe` for it to check.
#![cfg(not(miri))]

use std::collections::BTreeSet;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, TransferSyntax};
use dcmkit::net::association::{Association, AssociationOptions, Incoming, Message, Received};
use dcmkit::net::dimse::{
    CEchoRq, CFindRq, CFindRsp, Command, CommandField, ErrorComment, Priority, Status, StatusClass,
    StatusDetail,
};
use dcmkit::net::negotiation::{Answer, AssociationRequest, ContextResult, ProposedContext};
use dcmkit::net::server::{Connection, Handler, Shutdown, ShutdownTrigger};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::parser::{Implementation, encode_dataset};
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use dcmkit::services::query_retrieve::{
    self, DOES_NOT_MATCH_SOP_CLASS, Find, FindError, FindFailure, FindHandler, FindOptions,
    FindRequest, IdentifierError, Matches, PENDING, PENDING_OPTIONAL_KEYS_UNSUPPORTED, Records,
    UNABLE_TO_PROCESS, find_sop_class,
};
use dcmkit::services::scp::{ContextSelector, Operation, Scp, Service, SopClass};
use dcmkit::services::verification;
use tokio::io::DuplexStream;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(30);

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

/// A made-up UID under a test root, numbered `n`.
fn made_up(n: &str) -> String {
    format!("1.2.826.0.1.3680043.9.9999.542.{n}")
}

fn explicit() -> Uid {
    uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)
}

fn implicit() -> Uid {
    uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)
}

fn patient_root() -> Uid {
    find_sop_class(Model::PatientRoot).expect("served")
}

fn study_root() -> Uid {
    find_sop_class(Model::StudyRoot).expect("served")
}

fn scp_identity() -> Implementation {
    Implementation::new("1.2.826.0.1.3680043.9.9999.542", "ACME_SCP").expect("an identity")
}

fn connection() -> Connection {
    Connection::new(7, SocketAddr::from(([127, 0, 0, 1], 104)))
}

/// Runs `future`, failing the test if it takes longer than [`PATIENCE`].
async fn soon<F: Future>(future: F) -> F::Output {
    timeout(PATIENCE, future).await.expect("in time")
}

/// An association served by `scp` over a connection in memory: the requestor's association,
/// the trigger of the SCP's shutdown, and the task that serves.
struct InMemory {
    association: Association<DuplexStream>,
    trigger: ShutdownTrigger,
    serving: JoinHandle<()>,
}

impl InMemory {
    /// An association proposing a context for each of `contexts`, numbered 1, 3, 5…, over a
    /// connection that buffers `capacity` bytes each way.
    async fn start(scp: Scp, capacity: usize, contexts: Vec<(Uid, Uid)>) -> Self {
        Self::start_with(scp, capacity, contexts, AssociationOptions::new()).await
    }

    /// [`start`](Self::start), with `scp_options` for the SCP's side of the association.
    async fn start_with(
        scp: Scp,
        capacity: usize,
        contexts: Vec<(Uid, Uid)>,
        scp_options: AssociationOptions,
    ) -> Self {
        let scp = Arc::new(scp);
        let (client_end, server_end) = tokio::io::duplex(capacity);
        let options = AssociationOptions::new();
        let accepting = {
            let scp = Arc::clone(&scp);
            async move {
                let incoming = Incoming::receive(server_end, &scp_options)
                    .await
                    .expect("a request");
                let Answer::Accept(accept) = scp.answer(&connection(), incoming.request()).await
                else {
                    panic!("rejected");
                };
                incoming.accept(accept).await.expect("accepted")
            }
        };
        let contexts = ProposedContext::numbered(
            contexts
                .into_iter()
                .map(|(abstract_syntax, transfer_syntax)| (abstract_syntax, [transfer_syntax])),
        )
        .expect("contexts");
        let request = AssociationRequest::new(
            "FIND_SCP".parse().expect("a title"),
            "FIND_SCU".parse().expect("a title"),
            Implementation::new("1.2.3", "ACME_SCU").expect("an identity"),
            contexts,
        );
        let (requested, mut accepted) = tokio::join!(
            Association::request(client_end, request, &options),
            accepting
        );
        let (trigger, shutdown) = Shutdown::channel();
        let serving = tokio::spawn(async move {
            scp.serve(&connection(), &mut accepted, &shutdown).await;
        });
        Self {
            association: requested.expect("requested"),
            trigger,
            serving,
        }
    }

    /// An association with both FIND SOP Classes in `transfer_syntax`, Patient Root on context
    /// 1 and Study Root on context 3.
    async fn both(scp: Scp, transfer_syntax: Uid) -> Self {
        Self::start(
            scp,
            64 * 1024,
            vec![
                (patient_root(), transfer_syntax),
                (study_root(), transfer_syntax),
            ],
        )
        .await
    }

    /// Releases the association, and waits for the SCP to return.
    async fn release(self) {
        soon(self.association.release()).await.expect("released");
        soon(self.serving).await.expect("no panic");
    }
}

/// The SCP of `handler`, for both FIND SOP Classes in its default transfer syntaxes.
fn find_scp(handler: impl FindHandler) -> Scp {
    Scp::new(scp_identity()).with_service(Find::new(handler))
}

/// The matches of `query` on `association`, and the final response.
async fn run_query(
    association: &mut Association<DuplexStream>,
    query: &Query,
) -> (Vec<Dataset<'static>>, CFindRsp) {
    let mut run = soon(query_retrieve::find(association, query))
        .await
        .expect("sent");
    let mut found = Vec::new();
    while let Some(found_match) = soon(run.next()).await.expect("a response") {
        assert!(found_match.optional_keys_supported());
        found.push(found_match.identifier);
    }
    let response = run.response().expect("the final response").clone();
    (found, response)
}

/// The text of `tag` in `dataset`, its padding trimmed.
fn text(dataset: &Dataset<'_>, tag: Tag) -> String {
    let element = dataset.get(tag).expect("present");
    element
        .strings()
        .expect("text")
        .first()
        .map(ToString::to_string)
        .unwrap_or_default()
}

// --- The records ---

/// A data set of an instance: patient `patient`, study `study`, series `series`, instance
/// `instance`, each identifying its entity, with a Patient's Name, Study Date and Modality.
fn instance(
    patient: &str,
    name: &str,
    study: &str,
    series: &str,
    instance: &str,
) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    let mut text = |tag: Tag, vr: Vr, value: &str| {
        let mut bytes = value.as_bytes().to_vec();
        if bytes.len() % 2 == 1 {
            bytes.push(b' ');
        }
        dataset.insert(DataElement::bytes(tag, vr, bytes));
    };
    text(tags::PATIENT_ID, Vr::Lo, patient);
    text(tags::PATIENT_NAME, Vr::Pn, name);
    text(tags::STUDY_DATE, Vr::Da, "20240315");
    text(tags::MODALITY, Vr::Cs, "CT");
    dataset
        .set_uid(tags::STUDY_INSTANCE_UID, &made_up(study))
        .expect("a UID");
    dataset
        .set_uid(tags::SERIES_INSTANCE_UID, &made_up(series))
        .expect("a UID");
    dataset
        .set_uid(tags::SOP_INSTANCE_UID, &made_up(instance))
        .expect("a UID");
    dataset
        .set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    dataset
}

/// Two patients: P1, with studies 1 (series 1.1 of instances 1.1.1 and 1.1.2, series 1.2 of
/// instance 1.2.1) and 2 (series 2.1 of instance 2.1.1); P2, with study 3 (series 3.1 of
/// instance 3.1.1).
fn records() -> Records {
    Records::new([
        instance("P1", "DOE^JANE", "1", "1.1", "1.1.1"),
        instance("P1", "DOE^JANE", "1", "1.1", "1.1.2"),
        instance("P1", "DOE^JANE", "1", "1.2", "1.2.1"),
        instance("P1", "DOE^JANE", "2", "2.1", "2.1.1"),
        instance("P2", "ROE^RICHARD", "3", "3.1", "3.1.1"),
    ])
}

fn single(tag: Tag, vr: Vr, value: &str) -> Key {
    Key::new(tag, vr, Matching::Single(KeyValue::Text(value.into()))).expect("a key")
}

fn universal(tag: Tag, vr: Vr) -> Key {
    Key::universal(tag, vr).expect("a key")
}

/// Each level of each model: the query, the key whose values the matches are told by, and
/// those values.
fn level_queries() -> Vec<(Query, Tag, Vec<String>)> {
    let p1 = || single(tags::PATIENT_ID, Vr::Lo, "P1");
    let study1 = || single(tags::STUDY_INSTANCE_UID, Vr::Ui, &made_up("1"));
    let series11 = || single(tags::SERIES_INSTANCE_UID, Vr::Ui, &made_up("1.1"));
    let uids_of = |list: &[&str]| list.iter().map(|n| made_up(n)).collect::<Vec<_>>();
    vec![
        (
            Query::new(Model::PatientRoot, Level::Patient)
                .with_key(universal(tags::PATIENT_ID, Vr::Lo))
                .with_key(universal(tags::PATIENT_NAME, Vr::Pn)),
            tags::PATIENT_ID,
            vec!["P1".to_owned(), "P2".to_owned()],
        ),
        (
            Query::new(Model::PatientRoot, Level::Study)
                .with_key(p1())
                .with_key(universal(tags::STUDY_INSTANCE_UID, Vr::Ui))
                .with_key(universal(tags::STUDY_DATE, Vr::Da)),
            tags::STUDY_INSTANCE_UID,
            uids_of(&["1", "2"]),
        ),
        (
            Query::new(Model::PatientRoot, Level::Series)
                .with_key(p1())
                .with_key(study1())
                .with_key(universal(tags::SERIES_INSTANCE_UID, Vr::Ui))
                .with_key(single(tags::MODALITY, Vr::Cs, "CT")),
            tags::SERIES_INSTANCE_UID,
            uids_of(&["1.1", "1.2"]),
        ),
        (
            Query::new(Model::PatientRoot, Level::Image)
                .with_key(p1())
                .with_key(study1())
                .with_key(series11())
                .with_key(universal(tags::SOP_INSTANCE_UID, Vr::Ui)),
            tags::SOP_INSTANCE_UID,
            uids_of(&["1.1.1", "1.1.2"]),
        ),
        (
            Query::new(Model::StudyRoot, Level::Study)
                .with_key(
                    Key::new(
                        tags::PATIENT_NAME,
                        Vr::Pn,
                        Matching::WildCard("doe*".into()),
                    )
                    .expect("a key"),
                )
                .with_key(universal(tags::STUDY_INSTANCE_UID, Vr::Ui)),
            tags::STUDY_INSTANCE_UID,
            uids_of(&["1", "2"]),
        ),
        (
            Query::new(Model::StudyRoot, Level::Series)
                .with_key(study1())
                .with_key(universal(tags::SERIES_INSTANCE_UID, Vr::Ui)),
            tags::SERIES_INSTANCE_UID,
            uids_of(&["1.1", "1.2"]),
        ),
        (
            Query::new(Model::StudyRoot, Level::Image)
                .with_key(study1())
                .with_key(series11())
                .with_key(universal(tags::SOP_INSTANCE_UID, Vr::Ui)),
            tags::SOP_INSTANCE_UID,
            uids_of(&["1.1.1", "1.1.2"]),
        ),
    ]
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn the_scu_finds_at_each_level_of_both_models_in_both_transfer_syntaxes() {
    for transfer_syntax in [explicit(), implicit()] {
        let mut find = InMemory::both(find_scp(records()), transfer_syntax).await;
        for (query, tag, expected) in level_queries() {
            let (found, response) = run_query(&mut find.association, &query).await;
            assert_eq!(response.status, Status::SUCCESS, "{query:?}");
            let values: Vec<String> = found
                .iter()
                .map(|identifier| text(identifier, tag))
                .collect();
            assert_eq!(values, expected, "{query:?}");
            for identifier in &found {
                assert_eq!(
                    text(identifier, tags::QUERY_RETRIEVE_LEVEL),
                    query.level().as_str()
                );
                // Each key asked for is there, and nothing else but the level.
                let asked: BTreeSet<Tag> = query
                    .keys()
                    .iter()
                    .map(Key::tag)
                    .chain([tags::QUERY_RETRIEVE_LEVEL])
                    .collect();
                let got: BTreeSet<Tag> = identifier.iter().map(|element| element.tag).collect();
                assert_eq!(got, asked);
            }
        }
        find.release().await;
    }
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn a_query_that_matches_nothing_has_only_success() {
    let mut find = InMemory::both(find_scp(records()), explicit()).await;
    let query = Query::new(Model::StudyRoot, Level::Study)
        .with_key(single(tags::PATIENT_ID, Vr::Lo, "NOBODY"))
        .with_key(universal(tags::STUDY_INSTANCE_UID, Vr::Ui));
    let (found, response) = run_query(&mut find.association, &query).await;
    assert!(found.is_empty());
    assert_eq!(response.status, Status::SUCCESS);
    find.release().await;
}

#[tokio::test]
async fn a_query_without_a_context_for_its_model_sends_nothing() {
    let mut find = InMemory::start(
        find_scp(records()),
        64 * 1024,
        vec![(study_root(), explicit())],
    )
    .await;
    let query = Query::new(Model::PatientRoot, Level::Patient)
        .with_key(universal(tags::PATIENT_ID, Vr::Lo));
    let error = query_retrieve::find(&mut find.association, &query)
        .await
        .expect_err("no context");
    assert!(matches!(error, FindError::NotAccepted { sop_class } if sop_class == patient_root()));
    // The association goes on.
    let query = Query::new(Model::StudyRoot, Level::Study)
        .with_key(universal(tags::STUDY_INSTANCE_UID, Vr::Ui));
    let (found, response) = run_query(&mut find.association, &query).await;
    assert_eq!((found.len(), response.status), (3, Status::SUCCESS));
    find.release().await;
}

// --- Handlers of their own ---

/// Sets its flag when dropped: whether a handler's future was dropped.
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A match, numbered `n`.
fn numbered(n: usize) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::bytes(
        tags::QUERY_RETRIEVE_LEVEL,
        Vr::Cs,
        b"STUDY ".to_vec(),
    ));
    dataset
        .set_uid(tags::STUDY_INSTANCE_UID, &made_up(&n.to_string()))
        .expect("a UID");
    dataset
}

/// Sends `count` matches, counting each before it sends it; then, if `stuck`, waits for ever.
#[derive(Clone, Default)]
struct Many {
    count: usize,
    stuck: bool,
    produced: Arc<AtomicUsize>,
    dropped: Arc<AtomicBool>,
    returned: Arc<AtomicBool>,
}

impl Many {
    fn new(count: usize) -> Self {
        Self {
            count,
            ..Self::default()
        }
    }
}

impl FindHandler for Many {
    async fn find(&self, _: &FindRequest, matches: &mut Matches<'_>) -> Result<(), FindFailure> {
        let _flag = DropFlag(Arc::clone(&self.dropped));
        for n in 0..self.count {
            self.produced.fetch_add(1, Ordering::SeqCst);
            if matches.send(&numbered(n)).await.is_err() {
                break;
            }
        }
        if self.stuck {
            std::future::pending::<()>().await;
        }
        self.returned.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn study_query() -> Query {
    Query::new(Model::StudyRoot, Level::Study).with_key(universal(tags::STUDY_INSTANCE_UID, Vr::Ui))
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn a_cancel_stops_the_handler_and_the_final_status_is_cancel() {
    let handler = Many::new(100_000);
    let mut find = InMemory::start(
        find_scp(handler.clone()),
        64 * 1024,
        vec![
            (study_root(), explicit()),
            (uid(uids::VERIFICATION), implicit()),
        ],
    )
    .await;
    let query = study_query();
    let mut run = soon(query_retrieve::find(&mut find.association, &query))
        .await
        .expect("sent");
    let first = soon(run.next())
        .await
        .expect("a response")
        .expect("a match");
    assert_eq!(first.response.status, PENDING);
    soon(run.cancel()).await.expect("cancelled");
    let mut after = 0;
    while soon(run.next()).await.expect("a response").is_some() {
        after += 1;
    }
    assert_eq!(
        run.response().map(|response| response.status),
        Some(Status::CANCEL)
    );
    // The responses sent before the SCP took the C-CANCEL came; then it stopped.
    assert!(after < 1000, "{after} matches after the cancel");
    assert!(
        handler.dropped.load(Ordering::SeqCst),
        "the handler's future was dropped"
    );
    assert!(
        !handler.returned.load(Ordering::SeqCst),
        "the handler did not run to its end"
    );
    let produced = handler.produced.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(handler.produced.load(Ordering::SeqCst), produced, "stopped");
    // The association goes on.
    let echo = soon(verification::echo(&mut find.association))
        .await
        .expect("a response");
    assert_eq!(echo.status, Status::SUCCESS);
    find.release().await;
}

/// Takes `.0` before each of `.1` matches, and as long again before it returns.
struct Slow(Duration, usize);

impl FindHandler for Slow {
    async fn find(&self, _: &FindRequest, matches: &mut Matches<'_>) -> Result<(), FindFailure> {
        for n in 0..self.1 {
            tokio::time::sleep(self.0).await;
            if matches.send(&numbered(n)).await.is_err() {
                return Ok(());
            }
        }
        tokio::time::sleep(self.0).await;
        Ok(())
    }
}

// Covers: REQ-SVC-0003
// #723: the SCP's wait for a C-CANCEL is not idle: a handler that takes four times the idle
// timeout of the SCP's association before each response still completes. The SCU's idle
// timeout, the default 60 seconds, exceeds the gap between the responses. On a paused clock,
// which moves only while every task waits, so that a slow runner cannot make the ordinary waits
// around the handler outlast the short idle timeout.
#[tokio::test(start_paused = true)]
async fn a_handler_longer_than_the_idle_timeout_completes() {
    let idle = Duration::from_millis(250);
    let mut find = InMemory::start_with(
        find_scp(Slow(idle * 4, 1)),
        64 * 1024,
        vec![(study_root(), explicit())],
        AssociationOptions::new().with_idle_timeout(Some(idle)),
    )
    .await;
    let (found, response) = run_query(&mut find.association, &study_query()).await;
    assert_eq!(found.len(), 1);
    assert_eq!(response.status, Status::SUCCESS);
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn a_peer_that_does_not_read_holds_the_handler_back() {
    const COUNT: usize = 2000;
    let handler = Many::new(COUNT);
    // 1 KiB each way: a few responses fill the connection.
    let mut find = InMemory::start(
        find_scp(handler.clone()),
        1024,
        vec![(study_root(), explicit())],
    )
    .await;
    let query = study_query();
    let mut run = soon(query_retrieve::find(&mut find.association, &query))
        .await
        .expect("sent");
    // The SCU reads nothing for a while.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ahead = handler.produced.load(Ordering::SeqCst);
    assert!(ahead >= 1, "the handler has started");
    // What the connection buffers, a few responses of about a hundred bytes, and the one match
    // waiting to be sent.
    assert!(ahead <= 32, "{ahead} matches made while nothing was read");
    let mut found = 0;
    while soon(run.next()).await.expect("a response").is_some() {
        found += 1;
    }
    assert_eq!(found, COUNT);
    assert_eq!(
        run.response().map(|response| response.status),
        Some(Status::SUCCESS)
    );
    assert!(handler.returned.load(Ordering::SeqCst));
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn the_shutdown_of_the_server_stops_the_handler_with_cancel() {
    let handler = Many {
        count: 1,
        stuck: true,
        ..Many::default()
    };
    let mut find = InMemory::both(find_scp(handler.clone()), explicit()).await;
    let query = study_query();
    let mut run = soon(query_retrieve::find(&mut find.association, &query))
        .await
        .expect("sent");
    assert!(soon(run.next()).await.expect("a response").is_some());
    find.trigger.trigger();
    assert!(soon(run.next()).await.expect("a response").is_none());
    assert_eq!(
        run.response().map(|response| response.status),
        Some(Status::CANCEL)
    );
    assert!(handler.dropped.load(Ordering::SeqCst));
    assert!(!handler.returned.load(Ordering::SeqCst));
    // The SCP takes no more requests, and returns.
    soon(find.serving).await.expect("no panic");
}

/// Ends with `failure`, after one match sent with FF01H.
struct Failing(FindFailure);

impl FindHandler for Failing {
    async fn find(
        &self,
        request: &FindRequest,
        matches: &mut Matches<'_>,
    ) -> Result<(), FindFailure> {
        assert_eq!(request.calling_ae_title().as_str(), "FIND_SCU");
        assert_eq!(request.called_ae_title().as_str(), "FIND_SCP");
        assert_eq!(request.request().priority, Priority::High);
        assert_eq!(request.query().level(), Level::Study);
        let _ = matches.send_optional_keys_unsupported(&numbered(1)).await;
        Err(self.0.clone())
    }
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn the_failures_of_a_handler_are_its_final_status_with_their_detail() {
    let comment = ErrorComment::new("database offline").expect("a comment");
    let failures = [
        // PS3.4 Table C.4-1 relates no Offending Element to A700H: it is not sent.
        (
            FindFailure::out_of_resources()
                .with_error_comment(comment.clone())
                .with_offending_elements([tags::PATIENT_ID]),
            StatusDetail::new().with_error_comment(comment.clone()),
        ),
        (
            FindFailure::does_not_match_sop_class().with_offending_elements([tags::PATIENT_ID]),
            StatusDetail::new().with_offending_elements([tags::PATIENT_ID]),
        ),
        (
            FindFailure::unable_to_process(0xC123)
                .expect("Cxxx")
                .with_error_comment(comment.clone())
                .with_offending_elements([tags::STUDY_DATE]),
            StatusDetail::new()
                .with_offending_elements([tags::STUDY_DATE])
                .with_error_comment(comment.clone()),
        ),
    ];
    for (failure, detail) in failures {
        let mut find = InMemory::both(find_scp(Failing(failure.clone())), explicit()).await;
        let query = study_query();
        let options = FindOptions::new().with_priority(Priority::High);
        let mut run = soon(query_retrieve::find_with(
            &mut find.association,
            &query,
            &options,
        ))
        .await
        .expect("sent");
        let first = soon(run.next())
            .await
            .expect("a response")
            .expect("a match");
        assert_eq!(first.response.status, PENDING_OPTIONAL_KEYS_UNSUPPORTED);
        assert!(!first.optional_keys_supported());
        assert_eq!(
            text(&first.identifier, tags::STUDY_INSTANCE_UID),
            made_up("1")
        );
        assert!(soon(run.next()).await.expect("a response").is_none());
        let response = run.response().expect("final");
        assert_eq!(response.status, failure.status());
        assert_eq!(response.detail, detail);
        assert_eq!(response.status.class(), StatusClass::Failure);
        find.release().await;
    }
}

// --- Malformed and oversized Identifiers ---

/// Sends a C-FIND request for Study Root on context `context_id` with `identifier` as its data
/// set, as it is, and returns the response.
async fn raw_find(
    association: &mut Association<DuplexStream>,
    context_id: u8,
    identifier: &[u8],
) -> CFindRsp {
    let message_id = association.next_message_id();
    let request = CFindRq::new(message_id, study_root(), Priority::Medium);
    soon(association.send(context_id, &request.into(), Some(identifier)))
        .await
        .expect("sent");
    let received = soon(association.receive()).await.expect("received");
    let Received::Message(Message { command, .. }) = received else {
        panic!("a message, not the end of the association");
    };
    let Ok(Command::CFindRsp(response)) = command else {
        panic!("a C-FIND-RSP: {command:?}");
    };
    assert_eq!(response.message_id_being_responded_to, message_id);
    response
}

fn comment_of(response: &CFindRsp) -> String {
    response
        .detail
        .error_comment
        .as_ref()
        .and_then(|comment| comment.valid())
        .map(|comment| comment.as_str().to_owned())
        .expect("an Error Comment")
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn an_identifier_that_does_not_decode_is_unable_to_process_and_the_association_goes_on() {
    let mut find = InMemory::both(find_scp(records()), explicit()).await;
    // (0008,0052) CS whose length runs past the end.
    let garbage = [0x08, 0x00, 0x52, 0x00, b'C', b'S', 0x40, 0x00, b'S', b'T'];
    let response = raw_find(&mut find.association, 3, &garbage).await;
    assert_eq!(response.status, UNABLE_TO_PROCESS);
    assert!(!comment_of(&response).is_empty());
    // The association goes on.
    let (found, response) = run_query(&mut find.association, &study_query()).await;
    assert_eq!((found.len(), response.status), (3, Status::SUCCESS));
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn an_identifier_that_is_no_query_does_not_match_the_sop_class() {
    let mut find = InMemory::both(find_scp(records()), explicit()).await;
    // A key of the SERIES level in a STUDY query (PS3.4 §C.4.1.2.1), sent as it is.
    let query = study_query().with_key(universal(tags::SERIES_INSTANCE_UID, Vr::Ui));
    assert!(query.validate().is_err());
    let (found, response) = run_query(&mut find.association, &query).await;
    assert!(found.is_empty());
    assert_eq!(response.status, DOES_NOT_MATCH_SOP_CLASS);
    let offending = response
        .detail
        .offending_elements
        .as_ref()
        .and_then(|tags| tags.valid());
    assert_eq!(offending, Some(&vec![tags::SERIES_INSTANCE_UID]));
    let comment = comment_of(&response);
    assert!(
        comment.len() <= 64 && comment.contains("below"),
        "{comment}"
    );
    // No Query/Retrieve Level at all: the level is the offending element.
    let mut identifier = Vec::new();
    let tag = tags::PATIENT_ID;
    identifier.extend_from_slice(&tag.group.to_le_bytes());
    identifier.extend_from_slice(&tag.element.to_le_bytes());
    identifier.extend_from_slice(b"LO");
    identifier.extend_from_slice(&2_u16.to_le_bytes());
    identifier.extend_from_slice(b"P1");
    let response = raw_find(&mut find.association, 3, &identifier).await;
    assert_eq!(response.status, DOES_NOT_MATCH_SOP_CLASS);
    let offending = response
        .detail
        .offending_elements
        .as_ref()
        .and_then(|tags| tags.valid());
    assert_eq!(offending, Some(&vec![tags::QUERY_RETRIEVE_LEVEL]));
    // The association goes on.
    let (found, response) = run_query(&mut find.association, &study_query()).await;
    assert_eq!((found.len(), response.status), (3, Status::SUCCESS));
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn an_identifier_past_the_limit_is_unable_to_process_and_the_association_goes_on() {
    let scp =
        Scp::new(scp_identity()).with_service(Find::new(records()).with_max_identifier_len(256));
    let mut find = InMemory::both(scp, explicit()).await;
    let long = "A".repeat(400);
    let query = study_query()
        .with_key(single(tags::STUDY_DESCRIPTION, Vr::Lo, &long[..64]))
        .with_key(single(tags::ACCESSION_NUMBER, Vr::Sh, "X"))
        .with_key(single(tags::REFERRING_PHYSICIAN_NAME, Vr::Pn, &long[..200]));
    let (found, response) = run_query(&mut find.association, &query).await;
    assert!(found.is_empty());
    assert_eq!(response.status, UNABLE_TO_PROCESS);
    assert!(
        comment_of(&response).contains("256"),
        "{}",
        comment_of(&response)
    );
    // The association goes on; a short query is answered.
    let (found, response) = run_query(&mut find.association, &study_query()).await;
    assert_eq!((found.len(), response.status), (3, Status::SUCCESS));
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn a_match_past_the_scu_limit_is_an_error_and_the_run_goes_on() {
    let mut find = InMemory::both(find_scp(records()), explicit()).await;
    let query = Query::new(Model::StudyRoot, Level::Study)
        .with_key(universal(tags::STUDY_INSTANCE_UID, Vr::Ui))
        .with_key(universal(tags::PATIENT_NAME, Vr::Pn));
    // ROE^RICHARD makes the third match a little longer than the others.
    let len = |patient: &str, name: &str, study: &str| {
        let response = query.response(&instance(patient, name, study, "9", "9"));
        let mut encoded = Vec::new();
        encode_dataset(
            &response,
            TransferSyntax::ExplicitVrLittleEndian,
            EncodeOptions::new(),
            &mut encoded,
        )
        .expect("encoded");
        encoded.len()
    };
    let short = len("P1", "DOE^JANE", "1");
    assert!(len("P2", "ROE^RICHARD", "3") > short);
    let options = FindOptions::new().with_max_identifier_len(short);
    let mut run = soon(query_retrieve::find_with(
        &mut find.association,
        &query,
        &options,
    ))
    .await
    .expect("sent");
    let mut found = 0;
    let mut too_long = 0;
    loop {
        match soon(run.next()).await {
            Ok(Some(_)) => found += 1,
            Ok(None) => break,
            Err(FindError::Identifier {
                response,
                error: IdentifierError::TooLong { max },
            }) => {
                assert_eq!(response.status, PENDING);
                assert_eq!(max, short);
                too_long += 1;
            }
            Err(error) => panic!("{error}"),
        }
    }
    assert_eq!((found, too_long), (2, 1));
    assert_eq!(
        run.response().map(|response| response.status),
        Some(Status::SUCCESS)
    );
    find.release().await;
}

/// A C-FIND SCP of its own, which answers with a Pending response whose Identifier is garbage,
/// then a good one, then Success.
struct Garbled;

impl Service for Garbled {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(study_root(), [explicit()])]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_FIND_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CFindRq(request) = operation.command().clone() else {
            return;
        };
        let garbage = [0x08, 0x00, 0x52, 0x00, b'C', b'S', 0x40, 0x00, b'S', b'T'];
        let pending = CFindRsp::answering(&request, PENDING);
        let _ = operation
            .respond(&pending.clone().into(), Some(&garbage[..]))
            .await;
        // `numbered(7)` in Explicit VR Little Endian.
        let mut good = Vec::new();
        for (tag, value) in [
            (tags::QUERY_RETRIEVE_LEVEL, b"STUDY ".to_vec()),
            (tags::STUDY_INSTANCE_UID, {
                let mut uid = made_up("7").into_bytes();
                if uid.len() % 2 == 1 {
                    uid.push(0);
                }
                uid
            }),
        ] {
            good.extend_from_slice(&tag.group.to_le_bytes());
            good.extend_from_slice(&tag.element.to_le_bytes());
            good.extend_from_slice(if tag == tags::QUERY_RETRIEVE_LEVEL {
                b"CS"
            } else {
                b"UI"
            });
            good.extend_from_slice(&u16::try_from(value.len()).expect("short").to_le_bytes());
            good.extend_from_slice(&value);
        }
        let _ = operation
            .respond(&pending.into(), Some(good.as_slice()))
            .await;
        let done = CFindRsp::answering(&request, Status::SUCCESS);
        let _ = operation.respond(&done.into(), None::<&[u8]>).await;
    }
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn a_match_that_does_not_decode_is_an_error_and_the_run_goes_on() {
    let scp = Scp::new(scp_identity()).with_service(Garbled);
    let mut find = InMemory::start(scp, 64 * 1024, vec![(study_root(), explicit())]).await;
    let query = study_query();
    let mut run = soon(query_retrieve::find(&mut find.association, &query))
        .await
        .expect("sent");
    let first = soon(run.next()).await;
    assert!(
        matches!(
            first,
            Err(FindError::Identifier {
                error: IdentifierError::Decode(_),
                ..
            })
        ),
        "{first:?}"
    );
    let second = soon(run.next())
        .await
        .expect("a response")
        .expect("a match");
    assert_eq!(
        text(&second.identifier, tags::STUDY_INSTANCE_UID),
        made_up("7")
    );
    assert!(soon(run.next()).await.expect("a response").is_none());
    assert_eq!(
        run.response().map(|response| response.status),
        Some(Status::SUCCESS)
    );
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn a_record_that_cannot_be_encoded_ends_records_with_c001() {
    // An LO value longer than its 16-bit length field holds in Explicit VR (PS3.5 §7.1.2).
    let mut unencodable = instance("P3", "POE^EDGAR", "4", "4.1", "4.1.1");
    unencodable.insert(DataElement::bytes(
        tags::STUDY_DESCRIPTION,
        Vr::Lo,
        vec![b'A'; 0x1_0000],
    ));
    let handler = Records::new([
        instance("P1", "DOE^JANE", "1", "1.1", "1.1.1"),
        instance("P1", "DOE^JANE", "2", "2.1", "2.1.1"),
        unencodable,
        instance("P2", "ROE^RICHARD", "3", "3.1", "3.1.1"),
    ]);
    let mut find = InMemory::start(
        find_scp(handler),
        64 * 1024,
        vec![
            (study_root(), explicit()),
            (uid(uids::VERIFICATION), implicit()),
        ],
    )
    .await;
    let query = study_query().with_key(universal(tags::STUDY_DESCRIPTION, Vr::Lo));
    let (found, response) = run_query(&mut find.association, &query).await;
    let studies: Vec<String> = found
        .iter()
        .map(|identifier| text(identifier, tags::STUDY_INSTANCE_UID))
        .collect();
    assert_eq!(
        studies,
        [made_up("1"), made_up("2")],
        "the matches before it"
    );
    assert_eq!(response.status, Status::from_code(0xC001));
    assert_eq!(comment_of(&response), "a match cannot be encoded");
    // The association goes on.
    let echo = soon(verification::echo(&mut find.association))
        .await
        .expect("a response");
    assert_eq!(echo.status, Status::SUCCESS);
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn the_scu_finds_on_a_deflated_context() {
    let deflated = uid(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN);
    let scp = Scp::new(scp_identity())
        .with_service(Find::new(records()).with_transfer_syntaxes([deflated]));
    let mut find = InMemory::start(scp, 64 * 1024, vec![(study_root(), deflated)]).await;
    let query = Query::new(Model::StudyRoot, Level::Series)
        .with_key(single(tags::STUDY_INSTANCE_UID, Vr::Ui, &made_up("1")))
        .with_key(universal(tags::SERIES_INSTANCE_UID, Vr::Ui))
        .with_key(universal(tags::MODALITY, Vr::Cs));
    let mut run = soon(query_retrieve::find(&mut find.association, &query))
        .await
        .expect("sent");
    assert_eq!(run.transfer_syntax(), deflated);
    let mut series = Vec::new();
    while let Some(found) = soon(run.next()).await.expect("a response") {
        series.push(text(&found.identifier, tags::SERIES_INSTANCE_UID));
        assert_eq!(text(&found.identifier, tags::MODALITY), "CT");
    }
    assert_eq!(series, [made_up("1.1"), made_up("1.2")]);
    assert_eq!(
        run.response().map(|response| response.status),
        Some(Status::SUCCESS)
    );
    find.release().await;
}

#[tokio::test]
async fn a_context_only_in_a_transfer_syntax_the_scp_cannot_read_is_not_accepted() {
    let private = uid(&made_up("99"));
    let scp = Scp::new(scp_identity())
        .with_service(Find::new(records()).with_transfer_syntaxes([private, explicit()]));
    // Patient Root only in the private syntax; Study Root in Explicit VR Little Endian.
    let mut find = InMemory::start(
        scp,
        64 * 1024,
        vec![(patient_root(), private), (study_root(), explicit())],
    )
    .await;
    let ids: Vec<u8> = find.association.contexts().iter().map(|c| c.id).collect();
    assert_eq!(ids, [3], "the private syntax's context is refused");
    let query = Query::new(Model::PatientRoot, Level::Patient)
        .with_key(universal(tags::PATIENT_ID, Vr::Lo));
    let error = query_retrieve::find(&mut find.association, &query)
        .await
        .expect_err("no context");
    assert!(matches!(error, FindError::NotAccepted { .. }));
    find.release().await;
}

/// Accepts every context of a served SOP Class with the first transfer syntax it proposes,
/// whatever the service's.
struct FirstProposed;

impl ContextSelector for FirstProposed {
    fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult {
        if ours.is_none() {
            return ContextResult::AbstractSyntaxNotSupported;
        }
        context
            .transfer_syntaxes
            .iter()
            .find_map(dcmkit::net::negotiation::Name::uid)
            .map_or(
                ContextResult::TransferSyntaxesNotSupported,
                ContextResult::accepted,
            )
    }
}

#[tokio::test]
async fn a_request_in_a_transfer_syntax_the_library_cannot_read_is_unable_to_process() {
    let private = uid(&made_up("99"));
    let scp = find_scp(records()).with_selector(FirstProposed);
    let mut find = InMemory::start(scp, 64 * 1024, vec![(study_root(), private)]).await;
    assert_eq!(find.association.contexts()[0].transfer_syntax, private);
    let response = raw_find(&mut find.association, 1, b"\x08\x00\x52\x00").await;
    assert_eq!(response.status, UNABLE_TO_PROCESS);
    assert_eq!(
        comment_of(&response),
        "the transfer syntax is not supported"
    );
    // The association goes on: the next request is answered the same way.
    let response = raw_find(&mut find.association, 1, b"\x08\x00\x52\x00").await;
    assert_eq!(response.status, UNABLE_TO_PROCESS);
    find.release().await;
}

// Covers: REQ-SVC-0003
#[tokio::test]
async fn a_request_from_the_peer_during_a_find_is_refused_with_0211_and_the_run_goes_on() {
    let scp = Arc::new(find_scp(records()));
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let options = AssociationOptions::new();
    let accepting = {
        let scp = Arc::clone(&scp);
        async move {
            let incoming = Incoming::receive(server_end, &options)
                .await
                .expect("a request");
            let Answer::Accept(accept) = scp.answer(&connection(), incoming.request()).await else {
                panic!("rejected");
            };
            incoming.accept(accept).await.expect("accepted")
        }
    };
    let contexts = ProposedContext::numbered([(study_root(), [explicit()])]).expect("contexts");
    let request = AssociationRequest::new(
        "FIND_SCP".parse().expect("a title"),
        "FIND_SCU".parse().expect("a title"),
        Implementation::new("1.2.3", "ACME_SCU").expect("an identity"),
        contexts,
    );
    let (requested, mut peer) = tokio::join!(
        Association::request(client_end, request, &options),
        accepting
    );
    let mut association = requested.expect("requested");

    let peer = tokio::spawn(async move {
        let Ok(Received::Message(Message {
            context_id,
            command: Ok(Command::CFindRq(request)),
            ..
        })) = peer.receive().await
        else {
            panic!("a C-FIND-RQ");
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
        let done = CFindRsp::answering(&request, Status::SUCCESS);
        peer.send(context_id, &done.into(), None::<&[u8]>)
            .await
            .expect("sent");
        (peer, refusal)
    });

    let mut run = soon(query_retrieve::find(&mut association, &study_query()))
        .await
        .expect("sent");
    let first = soon(run.next()).await;
    assert!(
        matches!(first, Err(FindError::Unexpected(CommandField::C_ECHO_RQ))),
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
