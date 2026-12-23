//! The server of associations over real TCP connections on 127.0.0.1: many at once, the limit,
//! the timeouts, the shutdown, and handlers that panic.
//!
//! The timers are real, and short: a paused clock would run ahead while the runtime waits for a
//! socket.

// Under Miri, which runs code many times slower, the real timers of these tests would run out
// before what they wait for; the server has no `unsafe` for it to check.
#![cfg(all(feature = "tokio", not(miri)))]

use std::future::{Future, pending};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{
    AssociateError, Association, AssociationError, AssociationOptions, Message, Received, Timer,
};
use dcmkit::net::dimse::{CEchoRq, CEchoRsp, Command, Status};
use dcmkit::net::negotiation::{Acceptor, AeTitle, Answer, AssociationRequest, ProposedContext};
use dcmkit::net::pdu::{
    self, Abort, AssociateRj, Decoded, Pdu, PduLimits, PduType, PresentationRejectReason,
    RejectResult, RejectSource, UserRejectReason,
};
use dcmkit::net::server::{
    Connection, EndReason, Handler, RejectReason, Server, ServerEvent, ServerOptions, Shutdown,
};
use dcmkit::parser::Implementation;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(10);

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn identity() -> Implementation {
    Implementation::new("1.2.3", "ACME_1").expect("an identity")
}

fn title(title: &str) -> AeTitle {
    title.parse().expect("an AE title")
}

/// A request for Verification, from `calling`, which tells the handler what to do.
fn request(calling: &str) -> AssociationRequest {
    let contexts = ProposedContext::numbered([(
        uid(uids::VERIFICATION),
        [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
    )])
    .unwrap();
    AssociationRequest::new(title("SCP"), title(calling), identity(), contexts)
}

/// The policy of the handler: Verification, for the called AE title SCP.
fn acceptor() -> Acceptor {
    Acceptor::new(identity())
        .with_abstract_syntax(
            uid(uids::VERIFICATION),
            [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
        )
        .with_called_ae_titles([title("SCP")])
}

/// What a test sees of an event: the events themselves cannot be cloned.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
    Opened(u64, String),
    Rejected(u64, RejectReason),
    Ended(u64, End),
    Failed(u64, String),
    AcceptFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum End {
    Released,
    PeerReleased,
    PeerAborted(Abort),
    Aborted,
    Failed(String),
    Panicked,
    ShutDown,
}

fn seen(event: &ServerEvent) -> Seen {
    match event {
        ServerEvent::Opened {
            connection,
            calling_ae_title,
            ..
        } => Seen::Opened(*connection, calling_ae_title.to_string()),
        ServerEvent::Rejected {
            connection, reason, ..
        } => Seen::Rejected(*connection, *reason),
        ServerEvent::Ended {
            connection, reason, ..
        } => Seen::Ended(
            *connection,
            match reason {
                EndReason::Released => End::Released,
                EndReason::PeerReleased => End::PeerReleased,
                EndReason::PeerAborted(abort) => End::PeerAborted(*abort),
                EndReason::Aborted => End::Aborted,
                EndReason::Failed(error) => End::Failed(format!("{error:?}")),
                EndReason::Panicked => End::Panicked,
                EndReason::ShutDown => End::ShutDown,
                other => panic!("{other:?}"),
            },
        ),
        ServerEvent::ConnectionFailed {
            connection, error, ..
        } => Seen::Failed(*connection, format!("{error:?}")),
        ServerEvent::AcceptFailed { .. } => Seen::AcceptFailed,
        other => panic!("{other:?}"),
    }
}

/// A handler that does what the calling AE title says:
///
/// - `SLOW_ANSWER`: never answers.
/// - `PANIC_ANSWER`: panics while it answers.
/// - `STUCK`: serves the association by waiting for ever, deaf to the shutdown.
/// - `PANIC`: panics when a C-ECHO request comes.
/// - `PANIC_CALL_ANS`: panics when `answer` is called, before it returns its future.
/// - `PANIC_CALL`: panics when `serve` is called, before it returns its future.
/// - `PANIC_DROP`: serves the association by waiting for ever, deaf to the shutdown, and panics
///   when its future is dropped.
/// - `FLOOD`: sends C-ECHO responses for ever, deaf to the shutdown.
/// - `RETURN`: returns at once.
/// - `ABORT`: aborts the association in place at once, checks that every later call finds it
///   ended, and returns; it panics if they do not.
/// - `SHUTDOWN_ABORT`: aborts the association in place when the shutdown is requested, and
///   returns. It records a call `abort` as it begins.
/// - `CANCEL_ABORT`: aborts the association in place at once, gives up waiting for the peer to
///   close after 50 ms, and returns.
/// - anything else: answers C-ECHO requests, and returns when the shutdown is requested.
///
/// It records the connection of each call.
struct TestHandler {
    acceptor: Acceptor,
    events: Arc<Mutex<Vec<Seen>>>,
    answering: Arc<Notify>,
    calls: Arc<Mutex<Vec<Call>>>,
}

/// A call of the handler: the method, and the connection it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    method: &'static str,
    connection: Connection,
    calling: String,
}

impl Handler for TestHandler {
    fn answer(
        &self,
        connection: &Connection,
        request: &AssociationRequest,
    ) -> impl Future<Output = Answer> + Send {
        let calling = request.calling_ae_title;
        self.calls.lock().unwrap().push(Call {
            method: "answer",
            connection: *connection,
            calling: calling.to_string(),
        });
        assert_ne!(calling, title("PANIC_CALL_ANS"), "a handler that panics");
        async move {
            if calling == title("SLOW_ANSWER") {
                self.answering.notify_one();
                pending::<()>().await;
            }
            assert_ne!(calling, title("PANIC_ANSWER"), "a handler that panics");
            self.acceptor.answer(request)
        }
    }

    fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) -> impl Future<Output = ()> + Send
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let calling = association.proposal().calling_ae_title;
        self.calls.lock().unwrap().push(Call {
            method: "serve",
            connection: *connection,
            calling: calling.to_string(),
        });
        assert_ne!(calling, title("PANIC_CALL"), "a handler that panics");
        let calls = Arc::clone(&self.calls);
        let connection = *connection;
        async move {
            if calling == title("SHUTDOWN_ABORT") {
                shutdown.requested().await;
                calls.lock().unwrap().push(Call {
                    method: "abort",
                    connection,
                    calling: calling.to_string(),
                });
                let _ = association.abort_in_place().await;
                return;
            }
            echo_until_shutdown(calling, association, shutdown).await;
        }
    }

    fn event(&self, event: &ServerEvent) {
        self.events.lock().unwrap().push(seen(event));
    }
}

/// Panics when dropped.
struct PanicOnDrop;

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("a handler that panics when it is dropped");
    }
}

/// What [`TestHandler::serve`] does, once called.
async fn echo_until_shutdown<S>(
    calling: AeTitle,
    association: &mut Association<S>,
    shutdown: &Shutdown,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    if calling == title("STUCK") {
        pending::<()>().await;
    }
    if calling == title("PANIC_DROP") {
        let _guard = PanicOnDrop;
        pending::<()>().await;
    }
    if calling == title("RETURN") {
        return;
    }
    if calling == title("ABORT") {
        association.abort_in_place().await.expect("aborted");
        assert!(matches!(
            association.receive().await,
            Err(AssociationError::Ended)
        ));
        let request = CEchoRq::new(1, uid(uids::VERIFICATION));
        let response = CEchoRsp::answering(&request, Status::SUCCESS).into();
        assert!(matches!(
            association.send(1, &response, None::<&[u8]>).await,
            Err(AssociationError::Ended)
        ));
        assert!(association.data().is_none());
        // Again: nothing to do.
        association.abort_in_place().await.expect("aborted again");
        return;
    }
    if calling == title("CANCEL_ABORT") {
        let _ = timeout(Duration::from_millis(50), association.abort_in_place()).await;
        return;
    }
    if calling == title("FLOOD") {
        let request = CEchoRq::new(1, uid(uids::VERIFICATION));
        let response = CEchoRsp::answering(&request, Status::SUCCESS).into();
        while association.send(1, &response, None::<&[u8]>).await.is_ok() {}
        pending::<()>().await;
    }
    loop {
        let received = tokio::select! {
            received = association.receive() => received,
            () = shutdown.requested() => return,
        };
        let Ok(Received::Message(Message {
            context_id,
            command,
            ..
        })) = received
        else {
            return;
        };
        let Ok(Command::CEchoRq(echo)) = command else {
            continue;
        };
        assert_ne!(calling, title("PANIC"), "a handler that panics");
        let response = CEchoRsp::answering(&echo, Status::SUCCESS);
        if association
            .send(context_id, &response.into(), None::<&[u8]>)
            .await
            .is_err()
        {
            return;
        }
    }
}

/// A server that runs.
struct Running {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    at_once: oneshot::Sender<()>,
    serving: JoinHandle<()>,
    events: Arc<Mutex<Vec<Seen>>>,
    answering: Arc<Notify>,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl Running {
    async fn start(options: ServerOptions) -> Self {
        let server = Server::bind("127.0.0.1:0", options).await.unwrap();
        let address = server.local_addr().unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let answering = Arc::new(Notify::new());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let handler = TestHandler {
            acceptor: acceptor(),
            events: Arc::clone(&events),
            answering: Arc::clone(&answering),
            calls: Arc::clone(&calls),
        };
        let (stop, stopped) = oneshot::channel();
        // Through the implementation for `Arc`.
        let (at_once, hurried) = oneshot::channel();
        let serving = tokio::spawn(server.serve_with_abort(
            Arc::new(handler),
            async {
                let _ = stopped.await;
            },
            async {
                // Dropping the sender is no call to hurry.
                if hurried.await.is_err() {
                    pending::<()>().await;
                }
            },
        ));
        Self {
            address,
            stop,
            at_once,
            serving,
            events,
            answering,
            calls,
        }
    }

    fn events(&self) -> Vec<Seen> {
        self.events.lock().unwrap().clone()
    }

    /// Waits until an event is `wanted`.
    async fn wait_for(&self, wanted: &Seen) {
        let start = Instant::now();
        while !self.events().contains(wanted) {
            assert!(
                start.elapsed() < PATIENCE,
                "no {wanted:?} in {:?}",
                self.events()
            );
            sleep(Duration::from_millis(5)).await;
        }
    }

    /// Requests the shutdown, without waiting for it.
    fn request_shutdown(self) -> Stopping {
        let _ = self.stop.send(());
        Stopping {
            serving: self.serving,
            at_once: self.at_once,
            events: self.events,
        }
    }

    /// Shuts down, and gives the events.
    async fn shut_down(self) -> Vec<Seen> {
        self.request_shutdown().done().await
    }

    async fn connect(&self, calling: &str) -> Result<Association<TcpStream>, AssociateError> {
        Association::connect(self.address, request(calling), &AssociationOptions::new()).await
    }
}

/// A server shutting down.
struct Stopping {
    serving: JoinHandle<()>,
    at_once: oneshot::Sender<()>,
    events: Arc<Mutex<Vec<Seen>>>,
}

impl Stopping {
    /// Brings the deadline forward.
    fn hurry(self) -> Self {
        let Self {
            serving,
            at_once,
            events,
        } = self;
        let _ = at_once.send(());
        let (kept, _) = oneshot::channel();
        Self {
            serving,
            at_once: kept,
            events,
        }
    }

    /// Waits until `serve` returns, and gives the events.
    async fn done(self) -> Vec<Seen> {
        timeout(PATIENCE, self.serving)
            .await
            .expect("serve returns")
            .unwrap();
        self.events.lock().unwrap().clone()
    }
}

/// A C-ECHO on `association`.
async fn echo(association: &mut Association<TcpStream>) {
    let id = association.next_message_id();
    let request = CEchoRq::new(id, uid(uids::VERIFICATION)).into();
    association.send(1, &request, None::<&[u8]>).await.unwrap();
    match association.receive().await.unwrap() {
        Received::Message(message) => {
            assert!(matches!(message.command, Ok(Command::CEchoRsp(_))));
        }
        other => panic!("{other:?}"),
    }
}

/// What the requestor gets when the server rejects it itself.
fn rejected_by_provider(reason: PresentationRejectReason) -> AssociateRj {
    AssociateRj {
        result: RejectResult::Transient,
        source: RejectSource::ProviderPresentation(reason),
    }
}

#[track_caller]
fn rejection(result: Result<Association<TcpStream>, AssociateError>) -> AssociateRj {
    match result {
        Err(AssociateError::Rejected(rejection)) => rejection,
        Err(error) => panic!("{error}"),
        Ok(_) => panic!("accepted"),
    }
}

/// Requests an association of the server at `address` by hand, from `calling`.
async fn raw_request(address: SocketAddr, calling: &str) -> TcpStream {
    let mut bytes = Vec::new();
    pdu::encode(
        &Pdu::AssociateRq(request(calling).to_pdu().unwrap()),
        &mut bytes,
    )
    .unwrap();
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(&bytes).await.unwrap();
    stream
}

/// The bytes of the next PDU on `stream`, `None` once it is closed. `buf` keeps what has been
/// read of the PDUs after it.
async fn next_pdu(stream: &mut TcpStream, buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let limits = PduLimits::new().with_max_data_len(u32::MAX);
    loop {
        if let Decoded::Pdu { len, .. } = pdu::decode(buf, &limits).unwrap() {
            return Some(buf.drain(..len).collect());
        }
        let mut chunk = [0; 4096];
        match timeout(PATIENCE, stream.read(&mut chunk)).await.unwrap() {
            Ok(0) | Err(_) => return None,
            Ok(read) => buf.extend_from_slice(&chunk[..read]),
        }
    }
}

fn decoded(bytes: &[u8]) -> Pdu<'_> {
    let limits = PduLimits::new().with_max_data_len(u32::MAX);
    match pdu::decode(bytes, &limits).unwrap() {
        Decoded::Pdu { pdu, .. } => pdu,
        Decoded::Incomplete { .. } => panic!("not whole"),
    }
}

/// Whether the server closes `stream` within `within`.
async fn closed_within(stream: &mut TcpStream, within: Duration) -> bool {
    let mut buf = [0; 64];
    loop {
        match timeout(within, stream.read(&mut buf)).await {
            Err(_) => return false,
            Ok(Ok(0) | Err(_)) => return true,
            Ok(Ok(_)) => {}
        }
    }
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn serves_many_associations_at_once() {
    const COUNT: usize = 20;
    // All of them from 127.0.0.1: one peer, which may hold no more than 8 by default.
    let server = Running::start(ServerOptions::new().with_max_associations_per_peer(0)).await;
    let barrier = Arc::new(tokio::sync::Barrier::new(COUNT));
    let clients: Vec<_> = (0..COUNT)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let address = server.address;
            tokio::spawn(async move {
                let mut association =
                    Association::connect(address, request("ECHO"), &AssociationOptions::new())
                        .await
                        .unwrap();
                // All of them are open at once here.
                barrier.wait().await;
                echo(&mut association).await;
                echo(&mut association).await;
                association.release().await.unwrap();
            })
        })
        .collect();
    for client in clients {
        timeout(PATIENCE, client).await.unwrap().unwrap();
    }

    let events = server.shut_down().await;
    let opened = events
        .iter()
        .filter(|event| matches!(event, Seen::Opened(_, calling) if calling == "ECHO"))
        .count();
    let released = events
        .iter()
        .filter(|event| matches!(event, Seen::Ended(_, End::PeerReleased)))
        .count();
    assert_eq!((opened, released), (COUNT, COUNT), "{events:?}");
    let mut connections: Vec<u64> = events
        .iter()
        .filter_map(|event| match event {
            Seen::Opened(connection, _) => Some(*connection),
            _ => None,
        })
        .collect();
    connections.sort_unstable();
    assert_eq!(connections, (1..=COUNT as u64).collect::<Vec<_>>());
}

// Covers: REQ-NET-0006
// PS3.8 §9.3.4: rejected-transient, by the service-provider (Presentation related function),
// local-limit-exceeded.
#[tokio::test]
async fn the_limit_rejects_as_a_transient_local_limit() {
    let server = Running::start(ServerOptions::new().with_max_associations(2)).await;
    let mut first = server.connect("ECHO").await.unwrap();
    let second = server.connect("ECHO").await.unwrap();

    let over = server.connect("ECHO").await;
    assert_eq!(
        rejection(over),
        rejected_by_provider(PresentationRejectReason::LocalLimitExceeded)
    );
    server
        .wait_for(&Seen::Rejected(3, RejectReason::LimitExceeded))
        .await;

    // The associations held go on, and one that ends frees its place.
    echo(&mut first).await;
    first.release().await.unwrap();
    server.wait_for(&Seen::Ended(1, End::PeerReleased)).await;
    let mut fourth = server.connect("ECHO").await.unwrap();
    echo(&mut fourth).await;
    fourth.release().await.unwrap();
    second.release().await.unwrap();

    let events = server.shut_down().await;
    assert!(!events.contains(&Seen::Opened(3, "ECHO".into())));
    assert!(
        events.contains(&Seen::Opened(4, "ECHO".into())),
        "{events:?}"
    );
}

// Covers: REQ-NET-0006
// Beyond the limit, and beyond as many connections waiting for that rejection, a connection is
// closed at once, unread.
#[tokio::test]
async fn beyond_the_rejections_a_connection_is_closed_unread() {
    let server = Running::start(ServerOptions::new().with_max_associations(1)).await;
    let held = server.connect("ECHO").await.unwrap();
    // Waits to be rejected, as it sends no request.
    let mut waiting = TcpStream::connect(server.address).await.unwrap();
    let mut third = TcpStream::connect(server.address).await.unwrap();
    assert!(closed_within(&mut third, PATIENCE).await);
    server
        .wait_for(&Seen::Rejected(3, RejectReason::Overloaded))
        .await;
    assert!(!closed_within(&mut waiting, Duration::from_millis(100)).await);

    held.release().await.unwrap();
    drop(waiting);
    let events = server.shut_down().await;
    // The one that waited sent nothing before it closed.
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Seen::Failed(2, _))),
        "{events:?}"
    );
}

// Covers: REQ-NET-0006
// PS3.8 §9.1.5: the ARTIM timer ends a connection without a request, and its place is free again.
#[tokio::test]
async fn a_connection_without_a_request_ends_with_artim_and_frees_its_place() {
    let artim = Duration::from_millis(300);
    let options = ServerOptions::new()
        .with_max_associations(1)
        .with_association(AssociationOptions::new().with_artim_timeout(artim));
    let server = Running::start(options).await;
    let start = Instant::now();
    let mut silent = TcpStream::connect(server.address).await.unwrap();

    // It holds the one place meanwhile.
    let over = server.connect("ECHO").await;
    assert_eq!(
        rejection(over),
        rejected_by_provider(PresentationRejectReason::LocalLimitExceeded)
    );

    assert!(closed_within(&mut silent, PATIENCE).await);
    assert!(start.elapsed() >= artim);
    server
        .wait_for(&Seen::Failed(
            1,
            format!("{:?}", AssociateError::Timeout(Timer::Artim)),
        ))
        .await;

    let mut association = server.connect("ECHO").await.unwrap();
    echo(&mut association).await;
    association.release().await.unwrap();
    server.shut_down().await;
}

// Covers: REQ-NET-0006
// A handler that does not answer in time: rejected-transient, by the service-provider,
// temporary-congestion (PS3.8 §9.3.4).
#[tokio::test]
async fn the_negotiation_timeout_rejects_with_temporary_congestion() {
    let options = ServerOptions::new().with_negotiation_timeout(Duration::from_millis(200));
    let server = Running::start(options).await;
    let start = Instant::now();
    let slow = server.connect("SLOW_ANSWER").await;
    assert_eq!(
        rejection(slow),
        rejected_by_provider(PresentationRejectReason::TemporaryCongestion)
    );
    assert!(start.elapsed() >= Duration::from_millis(200));
    server
        .wait_for(&Seen::Rejected(1, RejectReason::NegotiationTimeout))
        .await;
    server.shut_down().await;
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn a_rejection_of_the_handler_is_sent() {
    let server = Running::start(ServerOptions::new()).await;
    let mut other = request("ECHO");
    other.called_ae_title = title("OTHER");
    let Answer::Reject(expected) = acceptor().answer(&other) else {
        panic!("the acceptor answers SCP only");
    };
    let rejected = Association::connect(server.address, other, &AssociationOptions::new()).await;
    assert_eq!(rejection(rejected), expected);
    let events = server.shut_down().await;
    assert_eq!(events, [Seen::Rejected(1, RejectReason::Handler(expected))]);
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn a_shutdown_without_associations_returns_promptly_and_frees_the_port() {
    let server = Running::start(ServerOptions::new()).await;
    let address = server.address;
    let start = Instant::now();
    let events = server.shut_down().await;
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );
    assert!(events.is_empty(), "{events:?}");
    // The port is free.
    drop(TcpListener::bind(address).await.unwrap());
}

// Covers: REQ-NET-0006
// A handler that returns on the shutdown has its association released; one that does not is
// stopped at the deadline, and its association aborted (AA-1 of PS3.8 Table 9-9).
#[tokio::test]
async fn a_shutdown_releases_what_ends_and_aborts_the_rest_at_the_deadline() {
    let deadline = Duration::from_millis(300);
    let server = Running::start(ServerOptions::new().with_shutdown_deadline(deadline)).await;
    let address = server.address;
    let mut cooperative = server.connect("ECHO").await.unwrap();
    let mut stuck = server.connect("STUCK").await.unwrap();
    echo(&mut cooperative).await;

    let start = Instant::now();
    let stopping = server.request_shutdown();
    // The cooperative handler returns, and the server releases its association.
    assert!(matches!(
        timeout(PATIENCE, cooperative.receive()).await.unwrap(),
        Ok(Received::Released)
    ));
    // The stuck one is aborted at the deadline.
    match timeout(PATIENCE, stuck.receive()).await.unwrap() {
        Ok(Received::Aborted(abort)) => assert_eq!(abort, Abort::ServiceUser),
        other => panic!("{other:?}"),
    }
    assert!(start.elapsed() >= deadline);
    let events = stopping.done().await;
    assert!(
        events.contains(&Seen::Ended(1, End::Released)),
        "{events:?}"
    );
    assert!(
        events.contains(&Seen::Ended(2, End::ShutDown)),
        "{events:?}"
    );
    drop(TcpListener::bind(address).await.unwrap());
}

// Covers: REQ-NET-0006
// The second future of `serve_with_abort` brings the deadline forward: a handler that does not
// return is stopped at once, with the A-ABORT, and ends as a shutdown.
#[tokio::test]
async fn a_second_call_aborts_the_associations_before_the_deadline() {
    let deadline = Duration::from_secs(30);
    let server = Running::start(ServerOptions::new().with_shutdown_deadline(deadline)).await;
    let address = server.address;
    let mut stuck = server.connect("STUCK").await.unwrap();
    let start = Instant::now();
    let stopping = server.request_shutdown();
    // Not aborted while the deadline is far.
    assert!(
        timeout(Duration::from_millis(200), stuck.receive())
            .await
            .is_err()
    );
    let stopping = stopping.hurry();
    match timeout(PATIENCE, stuck.receive()).await.unwrap() {
        Ok(Received::Aborted(abort)) => assert_eq!(abort, Abort::ServiceUser),
        other => panic!("{other:?}"),
    }
    let events = stopping.done().await;
    assert!(start.elapsed() < deadline / 2, "{:?}", start.elapsed());
    assert!(
        events.contains(&Seen::Ended(1, End::ShutDown)),
        "{events:?}"
    );
    drop(TcpListener::bind(address).await.unwrap());
}

// Covers: REQ-NET-0006
// The second future completing before the first shuts the server down at once, and is not polled
// again after it completed.
#[tokio::test]
async fn the_second_call_before_the_shutdown_shuts_down_at_once() {
    let deadline = Duration::from_secs(30);
    let server = Running::start(ServerOptions::new().with_shutdown_deadline(deadline)).await;
    let address = server.address;
    let mut stuck = server.connect("STUCK").await.unwrap();
    let start = Instant::now();
    let Running {
        stop,
        at_once,
        serving,
        events,
        ..
    } = server;
    let _ = at_once.send(());
    match timeout(PATIENCE, stuck.receive()).await.unwrap() {
        Ok(Received::Aborted(abort)) => assert_eq!(abort, Abort::ServiceUser),
        other => panic!("{other:?}"),
    }
    timeout(PATIENCE, serving)
        .await
        .expect("serve returns")
        .expect("without a panic");
    assert!(start.elapsed() < deadline / 2, "{:?}", start.elapsed());
    assert!(
        events
            .lock()
            .unwrap()
            .contains(&Seen::Ended(1, End::ShutDown)),
        "{:?}",
        events.lock().unwrap()
    );
    drop(stop);
    drop(TcpListener::bind(address).await.unwrap());
}

// Covers: REQ-NET-0006
// A request still to be answered at the shutdown is rejected: rejected-transient, by the
// service-provider, temporary-congestion (PS3.8 §9.3.4).
#[tokio::test]
async fn a_shutdown_rejects_the_requests_being_answered() {
    let server = Running::start(ServerOptions::new()).await;
    let address = server.address;
    let answering = Arc::clone(&server.answering);
    let waiting = tokio::spawn(async move {
        Association::connect(address, request("SLOW_ANSWER"), &AssociationOptions::new()).await
    });
    answering.notified().await;
    let events = server.shut_down().await;
    assert_eq!(
        rejection(waiting.await.unwrap()),
        rejected_by_provider(PresentationRejectReason::TemporaryCongestion)
    );
    assert_eq!(events, [Seen::Rejected(1, RejectReason::ShuttingDown)]);
}

// Covers: REQ-NET-0006
// A handler that panics ends its own association only, with an A-ABORT PDU.
#[tokio::test]
async fn a_panicking_handler_ends_only_its_association() {
    let server = Running::start(ServerOptions::new()).await;
    let mut before = server.connect("ECHO").await.unwrap();
    let mut panicking = server.connect("PANIC").await.unwrap();
    let request = CEchoRq::new(1, uid(uids::VERIFICATION)).into();
    panicking.send(1, &request, None::<&[u8]>).await.unwrap();
    match timeout(PATIENCE, panicking.receive()).await.unwrap() {
        Ok(Received::Aborted(abort)) => assert_eq!(abort, Abort::ServiceUser),
        other => panic!("{other:?}"),
    }
    server.wait_for(&Seen::Ended(2, End::Panicked)).await;

    // The others go on, and new ones come.
    echo(&mut before).await;
    let mut after = server.connect("ECHO").await.unwrap();
    echo(&mut after).await;
    after.release().await.unwrap();
    before.release().await.unwrap();

    // A panic while answering rejects the request, as the service-user.
    let rejected = server.connect("PANIC_ANSWER").await;
    assert_eq!(
        rejection(rejected),
        AssociateRj {
            result: RejectResult::Transient,
            source: RejectSource::ServiceUser(UserRejectReason::NoReasonGiven),
        }
    );
    let events = server.shut_down().await;
    assert!(
        events.contains(&Seen::Ended(1, End::PeerReleased)),
        "{events:?}"
    );
    assert!(
        events.contains(&Seen::Ended(3, End::PeerReleased)),
        "{events:?}"
    );
    assert!(
        events.contains(&Seen::Rejected(4, RejectReason::Panicked)),
        "{events:?}"
    );
}

// Covers: REQ-NET-0006
// A peer that sends its request a byte at a time, and then stops, holds up no one else.
#[tokio::test]
async fn a_slow_peer_does_not_hold_up_the_others() {
    let server =
        Running::start(ServerOptions::new().with_shutdown_deadline(Duration::from_millis(200)))
            .await;
    let mut bytes = Vec::new();
    pdu::encode(
        &Pdu::AssociateRq(request("SLOW").to_pdu().unwrap()),
        &mut bytes,
    )
    .unwrap();
    let mut slow = TcpStream::connect(server.address).await.unwrap();
    for byte in bytes.iter().take(10) {
        slow.write_all(&[*byte]).await.unwrap();
        sleep(Duration::from_millis(10)).await;
    }

    let start = Instant::now();
    let clients: Vec<_> = (0..5)
        .map(|_| {
            let address = server.address;
            tokio::spawn(async move {
                let mut association =
                    Association::connect(address, request("ECHO"), &AssociationOptions::new())
                        .await
                        .unwrap();
                echo(&mut association).await;
                association.release().await.unwrap();
            })
        })
        .collect();
    for client in clients {
        timeout(PATIENCE, client).await.unwrap().unwrap();
    }
    // Far less than the 30 seconds the slow peer may take for its request.
    assert!(start.elapsed() < Duration::from_secs(5));

    // At the shutdown deadline, the slow peer is cut off.
    let events = server.shut_down().await;
    assert!(closed_within(&mut slow, PATIENCE).await);
    assert!(
        events.contains(&Seen::Rejected(1, RejectReason::ShuttingDown)),
        "{events:?}"
    );
}

// Covers: REQ-NET-0006
// A handler that panics as it is called, before it returns its future, is caught as well.
#[tokio::test]
async fn a_handler_that_panics_when_called_is_caught() {
    let server = Running::start(ServerOptions::new()).await;
    let rejected = server.connect("PANIC_CALL_ANS").await;
    assert_eq!(
        rejection(rejected),
        AssociateRj {
            result: RejectResult::Transient,
            source: RejectSource::ServiceUser(UserRejectReason::NoReasonGiven),
        }
    );
    let mut aborted = server.connect("PANIC_CALL").await.unwrap();
    match timeout(PATIENCE, aborted.receive()).await.unwrap() {
        Ok(Received::Aborted(abort)) => assert_eq!(abort, Abort::ServiceUser),
        other => panic!("{other:?}"),
    }
    let mut after = server.connect("ECHO").await.unwrap();
    echo(&mut after).await;
    after.release().await.unwrap();
    let events = server.shut_down().await;
    assert!(
        events.contains(&Seen::Rejected(1, RejectReason::Panicked)),
        "{events:?}"
    );
    assert!(
        events.contains(&Seen::Ended(2, End::Panicked)),
        "{events:?}"
    );
    assert!(
        events.contains(&Seen::Ended(3, End::PeerReleased)),
        "{events:?}"
    );
}

// Covers: REQ-NET-0006
// A panic in the task of a connection outside the handler's calls, here as the handler's future
// is dropped at the shutdown deadline, still ends the connection with an event.
#[tokio::test]
async fn a_panic_outside_the_handler_calls_is_told() {
    let deadline = Duration::from_millis(200);
    let server = Running::start(ServerOptions::new().with_shutdown_deadline(deadline)).await;
    let _held = server.connect("PANIC_DROP").await.unwrap();
    let events = server.shut_down().await;
    assert_eq!(
        events,
        [
            Seen::Opened(1, "PANIC_DROP".into()),
            Seen::Ended(1, End::Panicked)
        ]
    );
}

// Covers: REQ-NET-0006
#[tokio::test]
async fn an_abort_of_the_peer_is_told() {
    let server = Running::start(ServerOptions::new()).await;
    let mut association = server.connect("ECHO").await.unwrap();
    echo(&mut association).await;
    association.abort().await.unwrap();
    server
        .wait_for(&Seen::Ended(1, End::PeerAborted(Abort::ServiceUser)))
        .await;
    server.shut_down().await;
}

// Covers: REQ-NET-0006
// A peer that drops its connection in the middle of the association: the association failed.
#[tokio::test]
async fn a_connection_dropped_by_the_peer_is_a_failure() {
    let server = Running::start(ServerOptions::new()).await;
    let mut association = server.connect("ECHO").await.unwrap();
    echo(&mut association).await;
    drop(association);
    let start = Instant::now();
    let ended = loop {
        let ended = server.events().into_iter().find_map(|event| match event {
            Seen::Ended(1, end) => Some(end),
            _ => None,
        });
        if let Some(ended) = ended {
            break ended;
        }
        assert!(start.elapsed() < PATIENCE, "{:?}", server.events());
        sleep(Duration::from_millis(5)).await;
    };
    match ended {
        End::Failed(error) => {
            assert!(
                error.starts_with("Closed") || error.starts_with("Io"),
                "{error}"
            );
        }
        other => panic!("{other:?}"),
    }
    server.shut_down().await;
}

// Covers: REQ-NET-0006
// The handler is given the connection the events name: its number and the peer's address.
#[tokio::test]
async fn the_handler_is_given_the_connection_of_the_events() {
    let server = Running::start(ServerOptions::new()).await;
    for _ in 0..3 {
        let association = server.connect("ECHO").await.unwrap();
        association.release().await.unwrap();
    }
    let events = server.events.lock().unwrap().clone();
    let calls = server.calls.lock().unwrap().clone();
    let _ = server.shut_down().await;
    assert_eq!(calls.len(), 6, "{calls:?}");
    for id in 1..=3 {
        assert!(
            events.contains(&Seen::Opened(id, "ECHO".into())),
            "{events:?}"
        );
        let given: Vec<_> = calls
            .iter()
            .filter(|call| call.connection.id == id)
            .map(|call| call.method)
            .collect();
        assert_eq!(given, ["answer", "serve"]);
    }
    for call in &calls {
        assert_eq!(call.calling, "ECHO");
        assert!(call.connection.peer.ip().is_loopback(), "{call:?}");
        assert_ne!(call.connection.peer.port(), 0);
    }
}

// Covers: REQ-NET-0006
// The shutdown deadline bounds the whole shutdown: peers that never read and never close, a
// release never answered, and connections still waiting for their request, in the pool of the
// associations and of the rejections, cannot hold it.
#[tokio::test]
async fn peers_cannot_hold_the_shutdown_past_its_deadline() {
    let deadline = Duration::from_millis(300);
    let options = ServerOptions::new()
        .with_max_associations(3)
        .with_shutdown_deadline(deadline);
    let server = Running::start(options).await;

    // Requests an association by hand, and then neither reads nor closes.
    let raw_request = |calling: &'static str| {
        let address = server.address;
        async move {
            let mut bytes = Vec::new();
            pdu::encode(
                &Pdu::AssociateRq(request(calling).to_pdu().unwrap()),
                &mut bytes,
            )
            .unwrap();
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream.write_all(&bytes).await.unwrap();
            stream
        }
    };
    // The handler sends until the connection is full.
    let _flooded = raw_request("FLOOD").await;
    server.wait_for(&Seen::Opened(1, "FLOOD".into())).await;
    // The handler returns, and the release is never answered.
    let _unanswered = raw_request("RETURN").await;
    server.wait_for(&Seen::Opened(2, "RETURN".into())).await;
    // No request, in the last place and over the limit.
    let _silent = TcpStream::connect(server.address).await.unwrap();
    let _over = TcpStream::connect(server.address).await.unwrap();
    // Time for the connection of the flood to fill up.
    sleep(Duration::from_millis(300)).await;

    let start = Instant::now();
    let events = server.shut_down().await;
    let took = start.elapsed();
    assert!(took >= deadline, "{took:?}");
    // The deadline, a tenth of a second for the A-ABORT PDUs, and generous slack.
    assert!(took < deadline + Duration::from_secs(3), "{took:?}");
    for expected in [
        Seen::Ended(1, End::ShutDown),
        Seen::Ended(2, End::ShutDown),
        Seen::Rejected(3, RejectReason::ShuttingDown),
        Seen::Rejected(4, RejectReason::ShuttingDown),
    ] {
        assert!(events.contains(&expected), "{expected:?} not in {events:?}");
    }
}

// Covers: REQ-NET-0006
// A handler aborts its association in place, as the service-user (PS3.8 §7.3, AA-1 of PS3.8
// Table 9-9): the A-ABORT PDU has the source 0, the server makes no release after the handler
// returns, and tells the abort.
#[tokio::test]
async fn a_handler_aborts_its_association_in_place() {
    let server = Running::start(ServerOptions::new()).await;
    let mut stream = raw_request(server.address, "ABORT").await;
    let mut buf = Vec::new();
    let accept = next_pdu(&mut stream, &mut buf)
        .await
        .expect("the acceptance");
    assert_eq!(decoded(&accept).pdu_type(), PduType::AssociateAc);
    let abort = next_pdu(&mut stream, &mut buf).await.expect("an A-ABORT");
    assert_eq!(decoded(&abort), Pdu::Abort(Abort::ServiceUser));
    // PS3.8 §9.3.8: the Source field, byte 9.
    assert_eq!(abort[8], 0, "{abort:?}");
    // The peer closes its side, and the server closes the connection in turn, with nothing more
    // sent: no A-RELEASE-RQ.
    stream.shutdown().await.unwrap();
    assert_eq!(next_pdu(&mut stream, &mut buf).await, None);

    server.wait_for(&Seen::Ended(1, End::Aborted)).await;
    let events = server.shut_down().await;
    // The handler's checks of the calls after the abort held: it did not panic.
    assert_eq!(
        events,
        [
            Seen::Opened(1, "ABORT".into()),
            Seen::Ended(1, End::Aborted)
        ]
    );
}

// Covers: REQ-NET-0006
// A handler that aborts at the shutdown, while the peer never closes the connection: the wait
// for the peer is cut off at the shutdown deadline, which ends the association as a shutdown.
#[tokio::test]
async fn a_handler_abort_cut_off_at_the_shutdown_deadline_is_a_shutdown() {
    let deadline = Duration::from_millis(300);
    let server = Running::start(ServerOptions::new().with_shutdown_deadline(deadline)).await;
    let mut stream = raw_request(server.address, "SHUTDOWN_ABORT").await;
    let mut buf = Vec::new();
    let accept = next_pdu(&mut stream, &mut buf)
        .await
        .expect("the acceptance");
    assert_eq!(decoded(&accept).pdu_type(), PduType::AssociateAc);
    server
        .wait_for(&Seen::Opened(1, "SHUTDOWN_ABORT".into()))
        .await;
    let calls = Arc::clone(&server.calls);

    let start = Instant::now();
    let events = server.shut_down().await;
    assert!(start.elapsed() >= deadline, "{:?}", start.elapsed());
    assert_eq!(
        events,
        [
            Seen::Opened(1, "SHUTDOWN_ABORT".into()),
            Seen::Ended(1, End::ShutDown)
        ]
    );
    // The handler was in its abort when the deadline came.
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call.method == "abort"),
        "{:?}",
        calls.lock().unwrap()
    );
    // One A-ABORT PDU, the handler's, and no release.
    let abort = next_pdu(&mut stream, &mut buf).await.expect("an A-ABORT");
    assert_eq!(decoded(&abort), Pdu::Abort(Abort::ServiceUser));
    assert_eq!(next_pdu(&mut stream, &mut buf).await, None);
}

// Covers: REQ-NET-0006
// A handler that cancels its abort in place, while the peer keeps the connection open, has still
// aborted the association: the A-ABORT PDU goes out once, the server makes no release, and it
// tells the abort.
#[tokio::test]
async fn a_cancelled_abort_of_a_handler_is_still_an_abort() {
    let server = Running::start(ServerOptions::new()).await;
    let mut stream = raw_request(server.address, "CANCEL_ABORT").await;
    let mut buf = Vec::new();
    let accept = next_pdu(&mut stream, &mut buf)
        .await
        .expect("the acceptance");
    assert_eq!(decoded(&accept).pdu_type(), PduType::AssociateAc);
    let abort = next_pdu(&mut stream, &mut buf).await.expect("an A-ABORT");
    assert_eq!(decoded(&abort), Pdu::Abort(Abort::ServiceUser));
    // The peer does not close: the server closes the connection once the handler has returned,
    // with nothing more sent.
    assert_eq!(next_pdu(&mut stream, &mut buf).await, None);

    server.wait_for(&Seen::Ended(1, End::Aborted)).await;
    let events = server.shut_down().await;
    assert_eq!(
        events,
        [
            Seen::Opened(1, "CANCEL_ABORT".into()),
            Seen::Ended(1, End::Aborted)
        ]
    );
}
