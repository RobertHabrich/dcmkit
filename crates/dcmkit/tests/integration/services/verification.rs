//! The Verification Service Class: the SCU's `echo` against the default `Scp` on a real server
//! over 127.0.0.1, the SCP's refusals, and the SCP's loop and the SCU's errors over connections
//! in memory.
//!
//! The timers are real, and short: a paused clock would run ahead while the runtime waits for a
//! socket.

// Under Miri, which runs code many times slower, the real timers of these tests would run out
// before what they wait for; the library has no `unsafe` for it to check.
#![cfg(not(miri))]

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{
    AssociateError, Association, AssociationOptions, Incoming, Message, Received,
};
use dcmkit::net::dimse::{
    CCancelRq, CEchoRq, CEchoRsp, CFindRq, CStoreRq, Command, CommandField, CommandSet, Priority,
    Status,
};
use dcmkit::net::negotiation::{
    Answer, AssociationRequest, ContextResult, ProposedContext, RoleSelection, Roles,
};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions, Shutdown};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::{ContextSelector, Operation, OursFirst, Scp, Service, SopClass};
use dcmkit::services::verification::{self, EchoError, EchoHandler, Success, Verification};
use tokio::io::DuplexStream;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(10);

const NO_DATA: Option<&[u8]> = None;

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn identity() -> Implementation {
    Implementation::new("1.2.3", "ACME_1").expect("an identity")
}

/// A request that proposes these abstract syntaxes, numbered 1, 3, 5 and so on, in Implicit VR
/// Little Endian.
fn request(abstract_syntaxes: &[&str]) -> AssociationRequest {
    let contexts = ProposedContext::numbered(
        abstract_syntaxes
            .iter()
            .map(|syntax| (uid(syntax), [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)])),
    )
    .expect("contexts");
    AssociationRequest::new(
        "ECHO_SCP".parse().unwrap(),
        "ECHO_SCU".parse().unwrap(),
        identity(),
        contexts,
    )
}

/// Runs `future`, failing the test if it takes longer than [`PATIENCE`].
async fn soon<F: Future>(future: F) -> F::Output {
    timeout(PATIENCE, future).await.expect("in time")
}

/// A server running `handler` on 127.0.0.1, until the sender is used or dropped.
struct Running {
    address: SocketAddr,
    stop: oneshot::Sender<()>,
    serving: JoinHandle<()>,
}

impl Running {
    async fn start(handler: impl Handler) -> Self {
        let server = Server::bind("127.0.0.1:0", ServerOptions::new())
            .await
            .expect("a port");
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

    async fn connect(&self, abstract_syntaxes: &[&str]) -> Association<tokio::net::TcpStream> {
        let options = AssociationOptions::new();
        soon(Association::connect(
            self.address,
            request(abstract_syntaxes),
            &options,
        ))
        .await
        .expect("an association")
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        soon(self.serving).await.expect("the server ends");
    }
}

/// Sends `command` with `data` on `context_id`, and returns the command of the response.
async fn exchange<S>(
    association: &mut Association<S>,
    context_id: u8,
    set: &CommandSet,
    data: Option<&[u8]>,
) -> Command
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    soon(association.send_command_set(context_id, set, data))
        .await
        .expect("sent");
    let received = soon(association.receive()).await.expect("received");
    let Received::Message(Message { command, data, .. }) = received else {
        panic!("a response");
    };
    assert!(data.is_none(), "a response without a data set");
    command.expect("a well-formed response")
}

fn set(command: impl Into<Command>) -> CommandSet {
    command.into().to_set().expect("a command set")
}

/// Answers the request that comes on `stream` as `scp` does.
async fn accept(
    scp: &Scp,
    stream: DuplexStream,
) -> Result<Association<DuplexStream>, AssociateError> {
    let incoming = Incoming::receive(stream, &AssociationOptions::new()).await?;
    let connection = Connection::new(1, SocketAddr::from(([127, 0, 0, 1], 104)));
    match scp.answer(&connection, incoming.request()).await {
        Answer::Accept(accept) => incoming.accept(accept).await,
        Answer::Reject(rejection) => {
            incoming.reject(rejection).await?;
            Err(AssociateError::Rejected(rejection))
        }
    }
}

#[tokio::test]
async fn an_echo_is_answered_with_success() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server.connect(&[uids::VERIFICATION]).await;
    let message_id = 1;
    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    assert_eq!(response.message_id_being_responded_to, message_id);
    assert_eq!(
        response.sop_class.and_then(|name| name.uid()),
        Some(uid(uids::VERIFICATION))
    );
    soon(association.release()).await.expect("released");
    server.stop().await;
}

#[tokio::test]
async fn the_scp_accepts_both_little_endian_transfer_syntaxes() {
    // Covers: REQ-SVC-0001
    let scp = Scp::new(identity());
    for transfer_syntax in [
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    ] {
        let contexts =
            ProposedContext::numbered([(uid(uids::VERIFICATION), [uid(transfer_syntax)])])
                .expect("contexts");
        let request = AssociationRequest::new(
            "ECHO_SCP".parse().unwrap(),
            "ECHO_SCU".parse().unwrap(),
            identity(),
            contexts,
        );
        let (client_end, server_end) = tokio::io::duplex(64 * 1024);
        let options = AssociationOptions::new();
        let (requested, answered) = tokio::join!(
            Association::request(client_end, request, &options),
            accept(&scp, server_end),
        );
        let (requested, _accepted) = (requested.expect("requested"), answered.expect("answered"));
        assert_eq!(requested.contexts().len(), 1, "{transfer_syntax}");
        assert_eq!(requested.contexts()[0].transfer_syntax, transfer_syntax);
    }
}

#[tokio::test]
async fn several_echoes_on_one_association_have_their_own_message_ids() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server.connect(&[uids::VERIFICATION]).await;
    let mut responded_to = Vec::new();
    for _ in 0..5 {
        let response = soon(verification::echo(&mut association))
            .await
            .expect("a response");
        assert_eq!(response.status, Status::SUCCESS);
        responded_to.push(response.message_id_being_responded_to);
    }
    assert_eq!(responded_to, [1, 2, 3, 4, 5]);
    soon(association.release()).await.expect("released");
    server.stop().await;
}

#[tokio::test]
async fn an_echo_without_an_accepted_context_sends_nothing() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    // The SCP accepts the association, but not the context for another SOP Class.
    let mut association = server.connect(&[uids::CT_IMAGE_STORAGE]).await;
    assert!(association.contexts().is_empty());
    let error = soon(verification::echo(&mut association))
        .await
        .expect_err("no context");
    assert!(matches!(error, EchoError::NotAccepted), "{error:?}");
    // Nothing was sent, not even a Message ID taken, and the association goes on.
    assert_eq!(association.next_message_id(), 1);
    soon(association.release()).await.expect("released");
    server.stop().await;
}

#[tokio::test]
async fn an_operation_the_scp_does_not_perform_is_refused_and_the_association_goes_on() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server.connect(&[uids::VERIFICATION]).await;
    let context_id = association.contexts()[0].id;

    // A C-STORE-RQ, with a data set, which the SCP skips.
    let ct = uid(uids::CT_IMAGE_STORAGE);
    let id = association.next_message_id();
    let store = set(CStoreRq::new(id, ct, uid("1.2.3.4"), Priority::Medium));
    let data = vec![0_u8; 40_000];
    let Command::CStoreRsp(response) =
        exchange(&mut association, context_id, &store, Some(&data)).await
    else {
        panic!("a C-STORE-RSP");
    };
    assert_eq!(response.status, Status::UNRECOGNIZED_OPERATION);
    assert_eq!(response.message_id_being_responded_to, id);

    // A C-FIND-RQ, with its Identifier, and a C-CANCEL-RQ for it, which has no response.
    let find_model = uid(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND);
    let id = association.next_message_id();
    let find = set(CFindRq::new(id, find_model, Priority::Medium));
    let cancel = set(CCancelRq::new(id));
    soon(association.send_command_set(context_id, &cancel, NO_DATA))
        .await
        .expect("sent");
    let Command::CFindRsp(response) = exchange(
        &mut association,
        context_id,
        &find,
        Some(b"\x08\x00\x52\x00\x06\x00\x00\x00STUDY "),
    )
    .await
    else {
        panic!("a C-FIND-RSP");
    };
    assert_eq!(response.status, Status::UNRECOGNIZED_OPERATION);
    assert_eq!(response.message_id_being_responded_to, id);

    // A response, which is ignored: the next answer is that of the echo.
    let stray = set(CEchoRsp::answering(
        &CEchoRq::new(999, uid(uids::VERIFICATION)),
        Status::SUCCESS,
    ));
    soon(association.send_command_set(context_id, &stray, NO_DATA))
        .await
        .expect("sent");

    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    assert_eq!(response.message_id_being_responded_to, 3);
    soon(association.release()).await.expect("released");
    server.stop().await;
}

#[tokio::test]
async fn an_echo_of_another_sop_class_is_refused() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server.connect(&[uids::VERIFICATION]).await;
    let context_id = association.contexts()[0].id;
    let id = association.next_message_id();
    let echo = set(CEchoRq::new(id, uid(uids::CT_IMAGE_STORAGE)));
    let Command::CEchoRsp(response) = exchange(&mut association, context_id, &echo, None).await
    else {
        panic!("a C-ECHO-RSP");
    };
    assert_eq!(response.status, Status::SOP_CLASS_NOT_SUPPORTED);
    assert_eq!(response.message_id_being_responded_to, id);

    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");
    server.stop().await;
}

#[tokio::test]
async fn a_faulty_request_is_refused_as_a_processing_failure() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server.connect(&[uids::VERIFICATION]).await;
    let context_id = association.contexts()[0].id;
    // A C-ECHO-RQ without its Affected SOP Class UID, Message ID 7.
    let faulty = CommandSet::decode(
        b"\x00\x00\x00\x00\x04\x00\x00\x00\x1E\x00\x00\x00\
          \x00\x00\x00\x01\x02\x00\x00\x00\x30\x00\
          \x00\x00\x10\x01\x02\x00\x00\x00\x07\x00\
          \x00\x00\x00\x08\x02\x00\x00\x00\x01\x01",
    )
    .expect("a command set");
    let Command::CEchoRsp(response) = exchange(&mut association, context_id, &faulty, None).await
    else {
        panic!("a C-ECHO-RSP");
    };
    assert_eq!(response.status, Status::PROCESSING_FAILURE);
    assert_eq!(response.message_id_being_responded_to, 7);
    soon(association.release()).await.expect("released");
    server.stop().await;
}

#[tokio::test]
async fn the_server_shutdown_ends_the_scp_while_it_waits() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server.connect(&[uids::VERIFICATION]).await;
    soon(verification::echo(&mut association))
        .await
        .expect("a response");
    // Well before the shutdown deadline of 10 seconds: the SCP returns, and the server releases
    // the association.
    let stopping = tokio::spawn(server.stop());
    let received = timeout(Duration::from_secs(5), association.receive())
        .await
        .expect("the release in time")
        .expect("no error");
    assert!(matches!(received, Received::Released), "{received:?}");
    timeout(Duration::from_secs(5), stopping)
        .await
        .expect("the server ends in time")
        .expect("no panic");
}

/// A handler that answers with the status it has.
struct Answering(Status);

impl EchoHandler for Answering {
    async fn echo(&self, connection: &Connection, request: &CEchoRq) -> Status {
        assert_eq!(connection.id, 42);
        assert_eq!(request.sop_class.uid(), Some(uid(uids::VERIFICATION)));
        self.0
    }
}

/// The SCP's loop with `handler` over a connection in memory, and the SCU's association.
async fn scp_in_memory<H: EchoHandler>(
    handler: H,
) -> (
    Association<DuplexStream>,
    oneshot::Receiver<()>,
    dcmkit::net::server::ShutdownTrigger,
    JoinHandle<()>,
) {
    let scp = Scp::new(identity()).with_service(Verification::new().with_handler(handler));
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let options = AssociationOptions::new();
    let (requested, answered) = tokio::join!(
        Association::request(client_end, request(&[uids::VERIFICATION]), &options),
        accept(&scp, server_end),
    );
    let (requested, mut answered) = (requested.expect("requested"), answered.expect("answered"));
    let (trigger, shutdown) = Shutdown::channel();
    let (done, served) = oneshot::channel();
    let serving = tokio::spawn(async move {
        let connection = Connection::new(42, SocketAddr::from(([127, 0, 0, 1], 104)));
        scp.serve(&connection, &mut answered, &shutdown).await;
        let _ = done.send(());
        // The association is still open: the server would release it.
        drop(answered);
    });
    (requested, served, trigger, serving)
}

#[tokio::test]
async fn the_status_of_the_handler_is_relayed() {
    // Covers: REQ-SVC-0001
    let (mut association, _served, trigger, serving) =
        scp_in_memory(Answering(Status::DUPLICATE_INVOCATION)).await;
    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::DUPLICATE_INVOCATION);
    trigger.trigger();
    soon(serving).await.expect("no panic");
}

#[tokio::test]
async fn a_status_that_cannot_be_sent_is_a_processing_failure() {
    // Covers: REQ-SVC-0001
    let (mut association, _served, _trigger, _serving) =
        scp_in_memory(Answering(Status::from_code(0x0300))).await;
    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::PROCESSING_FAILURE);
}

#[tokio::test]
async fn the_shutdown_ends_the_loop() {
    // Covers: REQ-SVC-0001
    let (mut association, mut served, trigger, serving) = scp_in_memory(Success).await;
    soon(verification::echo(&mut association))
        .await
        .expect("a response");
    // It waits for the next request…
    assert!(
        timeout(Duration::from_millis(50), &mut served)
            .await
            .is_err()
    );
    // …until the shutdown.
    trigger.trigger();
    soon(served).await.expect("returned");
    soon(serving).await.expect("no panic");
}

#[tokio::test]
async fn the_loop_ends_with_the_association() {
    // Covers: REQ-SVC-0001
    let (mut association, served, _trigger, serving) = scp_in_memory(Arc::new(Success)).await;
    soon(verification::echo(&mut association))
        .await
        .expect("a response");
    soon(association.release()).await.expect("released");
    soon(served).await.expect("returned");
    soon(serving).await.expect("no panic");
}

/// An SCU's association to a peer that `peer` plays by hand.
async fn scu_against<F, Fut>(peer: F) -> (Association<DuplexStream>, JoinHandle<()>)
where
    F: FnOnce(Association<DuplexStream>) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send,
{
    let scp = Scp::new(identity());
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let options = AssociationOptions::new();
    let (requested, answered) = tokio::join!(
        Association::request(client_end, request(&[uids::VERIFICATION]), &options),
        accept(&scp, server_end),
    );
    let answered = answered.expect("answered");
    (
        requested.expect("requested"),
        tokio::spawn(async move { peer(answered).await }),
    )
}

/// Receives the C-ECHO-RQ on `association`: its context and request.
async fn echo_request(association: &mut Association<DuplexStream>) -> (u8, CEchoRq) {
    let received = association.receive().await.expect("received");
    let Received::Message(Message {
        context_id,
        command: Ok(Command::CEchoRq(request)),
        ..
    }) = received
    else {
        panic!("a C-ECHO-RQ: {received:?}");
    };
    (context_id, request)
}

#[tokio::test]
async fn a_release_in_place_of_the_response_is_told() {
    // Covers: REQ-SVC-0001
    let (mut association, peer) = scu_against(|mut peer| async move {
        echo_request(&mut peer).await;
        peer.release().await.expect("released");
    })
    .await;
    let error = soon(verification::echo(&mut association))
        .await
        .expect_err("no response");
    assert!(matches!(error, EchoError::Released), "{error:?}");
    soon(peer).await.expect("no panic");
}

#[tokio::test]
async fn an_abort_in_place_of_the_response_is_told() {
    // Covers: REQ-SVC-0001
    let (mut association, peer) = scu_against(|mut peer| async move {
        echo_request(&mut peer).await;
        peer.abort().await.expect("aborted");
    })
    .await;
    let error = soon(verification::echo(&mut association))
        .await
        .expect_err("no response");
    assert!(matches!(error, EchoError::Aborted(_)), "{error:?}");
    soon(peer).await.expect("no panic");
}

#[tokio::test]
async fn a_response_to_another_message_id_is_told() {
    // Covers: REQ-SVC-0001
    let (mut association, peer) = scu_against(|mut peer| async move {
        let (context_id, mut request) = echo_request(&mut peer).await;
        request.message_id += 1;
        let response = CEchoRsp::answering(&request, Status::SUCCESS);
        peer.send(context_id, &response.into(), NO_DATA)
            .await
            .expect("sent");
        let _ = peer.receive().await;
    })
    .await;
    let error = soon(verification::echo(&mut association))
        .await
        .expect_err("not the response");
    assert!(
        matches!(
            error,
            EchoError::MessageIdMismatch {
                sent: 1,
                received: 2
            }
        ),
        "{error:?}"
    );
    soon(association.release()).await.expect("released");
    soon(peer).await.expect("no panic");
}

#[tokio::test]
async fn a_request_in_place_of_the_response_is_told() {
    // Covers: REQ-SVC-0001
    let (mut association, peer) = scu_against(|mut peer| async move {
        let (context_id, _) = echo_request(&mut peer).await;
        let echo = CEchoRq::new(1, uid(uids::VERIFICATION));
        peer.send(context_id, &echo.into(), NO_DATA)
            .await
            .expect("sent");
        let _ = peer.receive().await;
    })
    .await;
    let error = soon(verification::echo(&mut association))
        .await
        .expect_err("not the response");
    assert!(
        matches!(error, EchoError::Unexpected(CommandField::C_ECHO_RQ)),
        "{error:?}"
    );
    soon(association.release()).await.expect("released");
    soon(peer).await.expect("no panic");
}

#[tokio::test]
async fn a_faulty_response_is_told() {
    // Covers: REQ-SVC-0001
    let (mut association, peer) = scu_against(|mut peer| async move {
        let (context_id, _) = echo_request(&mut peer).await;
        // A C-ECHO-RSP that says a data set follows (PS3.7 §9.3.5.2), with one.
        let mut response = set(CEchoRsp::answering(
            &CEchoRq::new(1, uid(uids::VERIFICATION)),
            Status::SUCCESS,
        ))
        .into_bytes();
        // The Command Data Set Type (0000,0800), from 0101H to 0102H.
        let header = b"\x00\x00\x00\x08\x02\x00\x00\x00";
        let at = response
            .windows(header.len())
            .position(|window| window == header)
            .expect("a Command Data Set Type")
            + header.len();
        response[at..at + 2].copy_from_slice(&[0x02, 0x01]);
        let response = CommandSet::decode(&response).expect("a command set");
        peer.send_command_set(
            context_id,
            &response,
            Some(&b"\x08\x00\x52\x00\x00\x00\x00\x00"[..]),
        )
        .await
        .expect("sent");
        let _ = peer.receive().await;
    })
    .await;
    let error = soon(verification::echo(&mut association))
        .await
        .expect_err("not the response");
    assert!(matches!(error, EchoError::Malformed(_)), "{error:?}");
    // The data set was skipped: the association goes on.
    soon(association.release()).await.expect("released");
    soon(peer).await.expect("no panic");
}

/// Accepts CT Image Storage, for which no service is registered, and the rest as `OursFirst`.
struct AlsoCt;

impl ContextSelector for AlsoCt {
    fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult {
        if context.abstract_syntax.uid() == Some(uid(uids::CT_IMAGE_STORAGE)) {
            ContextResult::accepted(uid(uids::IMPLICIT_VR_LITTLE_ENDIAN))
        } else {
            OursFirst.select(context, ours)
        }
    }
}

#[tokio::test]
async fn an_echo_on_a_context_for_another_sop_class_is_a_mistyped_argument() {
    // Covers: REQ-SVC-0001
    // An application's own selector, which accepts CT Image Storage too, without a service.
    let ct = uids::CT_IMAGE_STORAGE;
    let scp = Scp::new(identity()).with_selector(AlsoCt);
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let options = AssociationOptions::new();
    let (requested, answered) = tokio::join!(
        Association::request(client_end, request(&[uids::VERIFICATION, ct]), &options),
        accept(&scp, server_end),
    );
    let (mut association, mut answered) =
        (requested.expect("requested"), answered.expect("answered"));
    let serving = tokio::spawn(async move {
        let connection = Connection::new(1, SocketAddr::from(([127, 0, 0, 1], 104)));
        scp.serve(&connection, &mut answered, &Shutdown::never())
            .await;
    });
    let ct_context = association
        .contexts()
        .iter()
        .find(|context| context.abstract_syntax == ct)
        .expect("CT accepted")
        .id;
    let id = association.next_message_id();
    let echo = set(CEchoRq::new(id, uid(uids::VERIFICATION)));
    let Command::CEchoRsp(response) = exchange(&mut association, ct_context, &echo, None).await
    else {
        panic!("a C-ECHO-RSP");
    };
    // PS3.7 §9.1.5.1.4: not agreed for use on the association.
    assert_eq!(response.status, Status::MISTYPED_ARGUMENT);
    assert_eq!(response.message_id_being_responded_to, id);
    // A C-ECHO for CT on the same context is of a SOP Class no service serves.
    let id = association.next_message_id();
    let echo = set(CEchoRq::new(id, uid(ct)));
    let Command::CEchoRsp(response) = exchange(&mut association, ct_context, &echo, None).await
    else {
        panic!("a C-ECHO-RSP");
    };
    assert_eq!(response.status, Status::SOP_CLASS_NOT_SUPPORTED);
    // On the Verification context, the Verification request is performed.
    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");
    soon(serving).await.expect("no panic");
}

#[tokio::test]
async fn the_acceptor_is_no_scu_of_verification_by_default() {
    // Covers: REQ-SVC-0001
    // The requestor proposes no roles: it is the SCU, the acceptor the SCP (PS3.7 Annex D.3.3.4).
    let (_association, peer) = scu_against(|mut peer| async move {
        let error = verification::echo(&mut peer).await.expect_err("no context");
        assert!(matches!(error, EchoError::NotAccepted), "{error:?}");
    })
    .await;
    soon(peer).await.expect("no panic");
}

/// A command set of these elements, each a tag (of group 0000) and its value, in order, with its
/// Command Group Length in front.
fn command_set(elements: &[(u16, &[u8])]) -> CommandSet {
    let mut body = Vec::new();
    for (element, value) in elements {
        body.extend_from_slice(&0_u16.to_le_bytes());
        body.extend_from_slice(&element.to_le_bytes());
        body.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        body.extend_from_slice(value);
    }
    let mut bytes = vec![0, 0, 0, 0, 4, 0, 0, 0];
    bytes.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(&body);
    CommandSet::decode(&bytes).expect("a command set")
}

#[tokio::test]
async fn a_command_without_a_type_here_is_an_unrecognized_operation() {
    // Covers: REQ-SVC-0001
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server.connect(&[uids::VERIFICATION]).await;
    let context_id = association.contexts()[0].id;
    // An N-GET-RQ (PS3.7 §10.3.2), Message ID 10, and a command the standard does not define,
    // 0FF0H, Message ID 11: Command Field (0000,0100), Message ID (0000,0110), Command Data Set
    // Type (0000,0800), and for the N-GET-RQ its Requested SOP Class and Instance UIDs (0000,0003)
    // and (0000,1001).
    let n_get = command_set(&[
        (0x0003, b"1.2.3\0"),
        (0x0100, &0x0110_u16.to_le_bytes()),
        (0x0110, &10_u16.to_le_bytes()),
        (0x0800, &0x0101_u16.to_le_bytes()),
        (0x1001, b"1.2.4\0"),
    ]);
    let undefined = command_set(&[
        (0x0100, &0x0FF0_u16.to_le_bytes()),
        (0x0110, &11_u16.to_le_bytes()),
        (0x0800, &0x0101_u16.to_le_bytes()),
    ]);
    for (request, message_id, response_field) in [(n_get, 10, 0x8110), (undefined, 11, 0x8FF0)] {
        assert!(matches!(Command::from_set(&request), Ok(Command::Other(_))));
        let Command::Other(response) = exchange(&mut association, context_id, &request, None).await
        else {
            panic!("a response without a type here");
        };
        assert_eq!(
            response.command_field(),
            CommandField::from_code(response_field)
        );
        assert_eq!(response.message_id_being_responded_to(), Some(message_id));
        assert_eq!(
            response.get(tags::STATUS),
            Some(&Status::UNRECOGNIZED_OPERATION.code().to_le_bytes()[..])
        );
    }
    // The association goes on.
    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");
    server.stop().await;
}

/// Verification, with the requestor allowed these roles.
struct Roled(Roles);

impl Service for Roled {
    fn sop_classes(&self) -> Vec<SopClass> {
        Verification::new()
            .sop_classes()
            .into_iter()
            .map(|sop_class| sop_class.with_requestor_roles(self.0))
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_ECHO_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        Verification::new().perform(operation).await;
    }
}

/// A request for Verification that proposes these roles for it (PS3.7 Annex D.3.3.4), and an
/// acceptor that allows the requestor `allowed`: the requestor's association, and the acceptor's.
async fn pair_with_roles(
    proposed: Roles,
    allowed: Roles,
) -> (Association<DuplexStream>, Association<DuplexStream>) {
    let mut request = request(&[uids::VERIFICATION]);
    request.user_information.roles.push(RoleSelection {
        sop_class: uid(uids::VERIFICATION).into(),
        roles: proposed,
    });
    let scp = Scp::new(identity()).with_service(Roled(allowed));
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let options = AssociationOptions::new();
    let (requested, answered) = tokio::join!(
        Association::request(client_end, request, &options),
        accept(&scp, server_end),
    );
    (requested.expect("requested"), answered.expect("answered"))
}

#[tokio::test]
async fn the_acceptor_echoes_where_the_requestor_is_scp() {
    // Covers: REQ-SVC-0001
    for roles in [Roles::SCP, Roles::BOTH] {
        let (mut requestor, mut acceptor) = pair_with_roles(roles, roles).await;
        assert_eq!(acceptor.contexts()[0].requestor_roles, roles);
        // The requestor serves as SCP: the frame checks the acceptor's role, which is SCU.
        let serving = tokio::spawn(async move {
            let connection = Connection::new(1, SocketAddr::from(([127, 0, 0, 1], 104)));
            Scp::new(identity())
                .serve(&connection, &mut requestor, &Shutdown::never())
                .await;
        });
        let response = soon(verification::echo(&mut acceptor))
            .await
            .expect("a response");
        assert_eq!(response.status, Status::SUCCESS, "{roles:?}");
        soon(acceptor.release()).await.expect("released");
        soon(serving).await.expect("no panic");
    }
}

#[tokio::test]
async fn a_requestor_whose_scu_role_was_declined_sends_nothing() {
    // Covers: REQ-SVC-0001
    // It proposes both roles, the acceptor allows it SCP only: it is no SCU.
    let (mut requestor, mut acceptor) = pair_with_roles(Roles::BOTH, Roles::SCP).await;
    assert_eq!(requestor.contexts()[0].requestor_roles, Roles::SCP);
    let error = soon(verification::echo(&mut requestor))
        .await
        .expect_err("no context");
    assert!(matches!(error, EchoError::NotAccepted), "{error:?}");
    assert_eq!(requestor.next_message_id(), 1);
    // Nothing was sent: the acceptor's next message is the release.
    let releasing = tokio::spawn(async move { requestor.release().await });
    let received = soon(acceptor.receive()).await.expect("received");
    assert!(matches!(received, Received::Released), "{received:?}");
    soon(releasing).await.expect("no panic").expect("released");
}
