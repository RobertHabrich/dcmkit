//! The frame of an SCP: each hook replaced (the acceptance policy, the context selection, the
//! services), the defaults, the refusals, C-CANCEL, sub-operations, the shutdown, and a service
//! that aborts the association, over connections in memory and on a real server over 127.0.0.1.
//!
//! The timers are real, and short: a paused clock would run ahead while the runtime waits for a
//! socket.

// Under Miri, which runs code many times slower, the real timers of these tests would run out
// before what they wait for; the library has no `unsafe` for it to check.
#![cfg(not(miri))]

use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{
    AssociateError, Association, AssociationError, AssociationOptions, Incoming, Message, Received,
};
use dcmkit::net::dimse::{
    CCancelRq, CEchoRq, CFindRq, CFindRsp, CGetRq, CGetRsp, CStoreRq, CStoreRsp, Command,
    CommandEncodeError, CommandField, CommandSet, Priority, Status, SubOperations,
};
use dcmkit::net::negotiation::{
    Answer, AssociationAccept, AssociationRequest, ContextResult, Credentials, Name,
    ProposedContext, RoleSelection, Roles, ServerResponse, UserIdentity,
};
use dcmkit::net::pdu::{
    Abort, AcseRejectReason, AssociateRj, RejectResult, RejectSource, UserRejectReason,
};
use dcmkit::net::server::{
    Connection, Handler, Server, ServerEvent, ServerOptions, Shutdown, ShutdownTrigger,
};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::{
    AcceptancePolicy, ContextSelector, Operation, OperationError, OursFirst, Rejection, Scp,
    Service, SopClass,
};
use dcmkit::services::verification::{self, Verification};
use tokio::io::{AsyncReadExt, DuplexStream};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::timeout;

/// How long a test waits for what must happen soon, before it fails.
const PATIENCE: Duration = Duration::from_secs(10);

const NO_DATA: Option<&[u8]> = None;

/// An Identifier of a query: Query/Retrieve Level (0008,0052) STUDY.
const IDENTIFIER: &[u8] = b"\x08\x00\x52\x00\x06\x00\x00\x00STUDY ";

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn identity() -> Implementation {
    Implementation::new("1.2.3", "ACME_1").expect("an identity")
}

fn connection() -> Connection {
    Connection::new(7, SocketAddr::from(([127, 0, 0, 1], 104)))
}

/// Runs `future`, failing the test if it takes longer than [`PATIENCE`].
async fn soon<F: Future>(future: F) -> F::Output {
    timeout(PATIENCE, future).await.expect("in time")
}

/// A request that proposes these abstract syntaxes, numbered 1, 3, 5 and so on, each in these
/// transfer syntaxes.
fn request_with(abstract_syntaxes: &[&str], transfer_syntaxes: &[&str]) -> AssociationRequest {
    let contexts = ProposedContext::numbered(abstract_syntaxes.iter().map(|syntax| {
        (
            uid(syntax),
            transfer_syntaxes
                .iter()
                .map(|syntax| uid(syntax))
                .collect::<Vec<_>>(),
        )
    }))
    .expect("contexts");
    AssociationRequest::new(
        "STORE_SCP".parse().unwrap(),
        "STORE_SCU".parse().unwrap(),
        identity(),
        contexts,
    )
}

/// [`request_with`] in Implicit VR Little Endian.
fn request(abstract_syntaxes: &[&str]) -> AssociationRequest {
    request_with(abstract_syntaxes, &[uids::IMPLICIT_VR_LITTLE_ENDIAN])
}

/// The accepted context for `abstract_syntax`.
fn context_for<S>(association: &Association<S>, abstract_syntax: &str) -> u8 {
    association
        .contexts()
        .iter()
        .find(|context| context.abstract_syntax == abstract_syntax)
        .expect("an accepted context")
        .id
}

/// An association served by `scp` over a connection in memory: the requestor's association,
/// the trigger of the SCP's shutdown, and the task that serves.
struct InMemory {
    association: Association<DuplexStream>,
    trigger: ShutdownTrigger,
    /// Gives the SCP's association back once the SCP has returned.
    serving: JoinHandle<Association<DuplexStream>>,
}

impl InMemory {
    async fn start(scp: Scp, request: AssociationRequest) -> Self {
        let scp = Arc::new(scp);
        let (client_end, server_end) = tokio::io::duplex(64 * 1024);
        let options = AssociationOptions::new();
        let accepting = {
            let scp = Arc::clone(&scp);
            async move {
                let incoming = Incoming::receive(server_end, &options)
                    .await
                    .expect("a request");
                let Answer::Accept(accept) = scp.answer(&connection(), incoming.request()).await
                else {
                    panic!("rejected");
                };
                incoming.accept(accept).await.expect("accepted")
            }
        };
        let (requested, mut accepted) = tokio::join!(
            Association::request(client_end, request, &options),
            accepting
        );
        let (trigger, shutdown) = Shutdown::channel();
        let serving = tokio::spawn(async move {
            scp.serve(&connection(), &mut accepted, &shutdown).await;
            accepted
        });
        Self {
            association: requested.expect("requested"),
            trigger,
            serving,
        }
    }

    /// Releases the association, and waits for the SCP to return.
    async fn release(self) {
        soon(self.association.release()).await.expect("released");
        soon(self.serving).await.expect("no panic");
        drop(self.trigger);
    }
}

/// Sends `set` with `data` on `context_id`, and returns the command of the next message.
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
    next(association).await
}

/// The command of the next message, its data set skipped.
async fn next<S>(association: &mut Association<S>) -> Command
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let received = soon(association.receive()).await.expect("received");
    let Received::Message(Message { command, .. }) = received else {
        panic!("a message, not the end of the association");
    };
    command.expect("a well-formed message")
}

fn set(command: impl Into<Command>) -> CommandSet {
    command.into().to_set().expect("a command set")
}

/// The status of a response that has a type here.
fn status_of(command: &Command) -> Status {
    match command {
        Command::CEchoRsp(response) => response.status,
        Command::CStoreRsp(response) => response.status,
        Command::CFindRsp(response) => response.status,
        Command::CGetRsp(response) => response.status,
        other => panic!("not a response: {other:?}"),
    }
}

// --- The defaults ---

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

    async fn connect(&self, request: AssociationRequest) -> Association<tokio::net::TcpStream> {
        soon(Association::connect(
            self.address,
            request,
            &AssociationOptions::new(),
        ))
        .await
        .expect("an association")
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        soon(self.serving).await.expect("the server ends");
    }
}

#[tokio::test]
async fn a_c_echo_scp_is_built_with_the_defaults_only() {
    // Covers: REQ-SVC-0006
    let server = Running::start(Scp::new(identity())).await;
    let mut association = server
        .connect(request_with(
            &[uids::VERIFICATION],
            &[uids::EXPLICIT_VR_LITTLE_ENDIAN],
        ))
        .await;
    assert_eq!(
        association.contexts()[0].transfer_syntax,
        uids::EXPLICIT_VR_LITTLE_ENDIAN
    );
    let response = soon(verification::echo(&mut association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    soon(association.release()).await.expect("released");
    server.stop().await;
}

#[tokio::test]
async fn the_defaults_prefer_our_transfer_syntax_and_answer_one_operation_at_a_time() {
    // Covers: REQ-SVC-0006
    let scp = Scp::new(identity());
    let mut request = request_with(
        &[uids::VERIFICATION, uids::CT_IMAGE_STORAGE],
        &[
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            uids::IMPLICIT_VR_LITTLE_ENDIAN,
        ],
    );
    request.user_information.asynchronous_operations =
        Some(dcmkit::net::negotiation::AsynchronousOperations {
            invoked: 5,
            performed: 5,
        });
    let Answer::Accept(accept) = scp.answer(&connection(), &request).await else {
        panic!("rejected");
    };
    // Verification prefers Implicit VR Little Endian, whatever the requestor's order.
    assert_eq!(
        accept.contexts[0].result,
        ContextResult::accepted(uid(uids::IMPLICIT_VR_LITTLE_ENDIAN))
    );
    // No service serves CT Image Storage.
    assert_eq!(
        accept.contexts[1].result,
        ContextResult::AbstractSyntaxNotSupported
    );
    assert_eq!(
        accept.user_information.asynchronous_operations,
        Some(dcmkit::net::negotiation::AsynchronousOperations::SYNCHRONOUS)
    );
    assert_eq!(
        scp.sop_classes()
            .map(|sop_class| sop_class.abstract_syntax)
            .collect::<Vec<_>>(),
        [uid(uids::VERIFICATION)]
    );
}

#[tokio::test]
async fn without_verification_nothing_is_accepted() {
    // Covers: REQ-SVC-0006
    let scp = Scp::new(identity()).without_verification();
    assert_eq!(scp.sop_classes().count(), 0);
    let Answer::Accept(accept) = scp
        .answer(&connection(), &request(&[uids::VERIFICATION]))
        .await
    else {
        panic!("rejected");
    };
    assert_eq!(
        accept.contexts[0].result,
        ContextResult::AbstractSyntaxNotSupported
    );
}

#[tokio::test]
async fn a_called_ae_title_not_ours_is_rejected() {
    // Covers: REQ-SVC-0006
    let scp = Scp::new(identity()).with_called_ae_titles(["ECHO_SCP".parse().unwrap()]);
    let answer = scp
        .answer(&connection(), &request(&[uids::VERIFICATION]))
        .await;
    assert_eq!(answer, Answer::Reject(Rejection::called_ae_title()));
}

// --- The acceptance policy ---

/// Rejects every calling AE title but `known`; answers a user identity that asks for a
/// response with one; rejects other user identities, as unauthorized.
struct Gatekeeper {
    known: &'static str,
    calls: Mutex<Vec<(u64, Vec<ContextResult>)>>,
}

impl AcceptancePolicy for Gatekeeper {
    async fn decide(
        &self,
        connection: &Connection,
        request: &AssociationRequest,
        accept: &mut AssociationAccept,
    ) -> Result<(), AssociateRj> {
        // It waits, as a look-up in a directory would.
        tokio::task::yield_now().await;
        self.calls.lock().unwrap().push((
            connection.id,
            accept
                .contexts
                .iter()
                .map(|context| context.result.clone())
                .collect(),
        ));
        if request.calling_ae_title.as_str() != self.known {
            return Err(Rejection::calling_ae_title());
        }
        match &request.user_information.user_identity {
            None => Ok(()),
            Some(identity) if identity.positive_response_requested => {
                accept.user_information.server_response = Some(ServerResponse(b"ok".to_vec()));
                Ok(())
            }
            Some(_) => Err(Rejection::user_identity()),
        }
    }
}

fn user_identity(positive_response_requested: bool) -> UserIdentity {
    UserIdentity {
        credentials: Credentials::Username(b"alice".to_vec()),
        positive_response_requested,
    }
}

#[tokio::test]
async fn the_policy_sees_the_acceptance_and_rejects_with_its_own_reason() {
    // Covers: REQ-SVC-0006
    let policy = Arc::new(Gatekeeper {
        known: "STORE_SCU",
        calls: Mutex::new(Vec::new()),
    });
    let scp = Scp::new(identity()).with_policy(Arc::clone(&policy));
    let mut stranger = request(&[uids::VERIFICATION, uids::CT_IMAGE_STORAGE]);
    stranger.calling_ae_title = "STRANGER".parse().unwrap();
    let answer = scp.answer(&connection(), &stranger).await;
    assert_eq!(
        answer,
        Answer::Reject(AssociateRj {
            result: RejectResult::Permanent,
            source: RejectSource::ServiceUser(UserRejectReason::CallingAeTitleNotRecognized),
        })
    );
    // It ran after the contexts were chosen, and saw them.
    assert_eq!(
        policy.calls.lock().unwrap().as_slice(),
        [(
            7,
            vec![
                ContextResult::accepted(uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)),
                ContextResult::AbstractSyntaxNotSupported
            ]
        )]
    );
}

#[tokio::test]
async fn a_user_identity_is_answered_or_rejected_by_the_policy() {
    // Covers: REQ-SVC-0006
    let scp = Scp::new(identity()).with_policy(Gatekeeper {
        known: "STORE_SCU",
        calls: Mutex::new(Vec::new()),
    });
    let server = Running::start(scp).await;

    // A positive response asked for: the policy adds it to the acceptance.
    let mut asking = request(&[uids::VERIFICATION]);
    asking.user_information.user_identity = Some(user_identity(true));
    let association = server.connect(asking).await;
    assert_eq!(
        association.acceptance().user_information.server_response,
        Some(ServerResponse(b"ok".to_vec()))
    );
    soon(association.release()).await.expect("released");

    // Not authorized: rejected as PS3.7 Annex D.3.3.7.3 says.
    let mut refused = request(&[uids::VERIFICATION]);
    refused.user_information.user_identity = Some(user_identity(false));
    let error = soon(Association::connect(
        server.address,
        refused,
        &AssociationOptions::new(),
    ))
    .await
    .expect_err("rejected");
    let AssociateError::Rejected(rejection) = error else {
        panic!("a rejection: {error:?}");
    };
    assert_eq!(rejection, Rejection::user_identity());
    assert_eq!(rejection.result, RejectResult::Permanent);
    assert_eq!(
        rejection.source,
        RejectSource::ProviderAcse(AcseRejectReason::NoReasonGiven)
    );
    assert_eq!(rejection.source.codes(), (2, 1));
    server.stop().await;
}

#[test]
fn the_rejections_have_their_fields() {
    // Covers: REQ-SVC-0006
    let user = |reason| RejectSource::ServiceUser(reason);
    for (rejection, result, source) in [
        (
            Rejection::calling_ae_title(),
            RejectResult::Permanent,
            user(UserRejectReason::CallingAeTitleNotRecognized),
        ),
        (
            Rejection::called_ae_title(),
            RejectResult::Permanent,
            user(UserRejectReason::CalledAeTitleNotRecognized),
        ),
        (
            Rejection::permanent(UserRejectReason::NoReasonGiven),
            RejectResult::Permanent,
            user(UserRejectReason::NoReasonGiven),
        ),
        (
            Rejection::transient(UserRejectReason::NoReasonGiven),
            RejectResult::Transient,
            user(UserRejectReason::NoReasonGiven),
        ),
    ] {
        assert_eq!(rejection, AssociateRj { result, source });
    }
}

// --- The context selection ---

/// Accepts in the requestor's order of preference, and CT Image Storage without a service.
struct Theirs;

impl ContextSelector for Theirs {
    fn select(&self, context: &ProposedContext, ours: Option<&[Uid]>) -> ContextResult {
        if context.abstract_syntax.uid() == Some(uid(uids::CT_IMAGE_STORAGE)) {
            assert!(ours.is_none());
            return ContextResult::accepted(uid(uids::IMPLICIT_VR_LITTLE_ENDIAN));
        }
        let Some(ours) = ours else {
            return ContextResult::AbstractSyntaxNotSupported;
        };
        context
            .transfer_syntaxes
            .iter()
            .filter_map(Name::uid)
            .find(|uid| ours.contains(uid))
            .map_or(
                ContextResult::TransferSyntaxesNotSupported,
                ContextResult::accepted,
            )
    }
}

#[tokio::test]
async fn the_selector_chooses_the_contexts() {
    // Covers: REQ-SVC-0006
    let request = request_with(
        &[uids::VERIFICATION, uids::CT_IMAGE_STORAGE],
        &[
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
            uids::IMPLICIT_VR_LITTLE_ENDIAN,
        ],
    );
    let Answer::Accept(accept) = Scp::new(identity())
        .with_selector(Theirs)
        .answer(&connection(), &request)
        .await
    else {
        panic!("rejected");
    };
    assert_eq!(
        accept.contexts[0].result,
        ContextResult::accepted(uid(uids::EXPLICIT_VR_LITTLE_ENDIAN))
    );
    assert_eq!(
        accept.contexts[1].result,
        ContextResult::accepted(uid(uids::IMPLICIT_VR_LITTLE_ENDIAN))
    );
    // `OursFirst` is the default, and can be named.
    let Answer::Accept(accept) = Scp::new(identity())
        .with_selector(OursFirst)
        .answer(&connection(), &request)
        .await
    else {
        panic!("rejected");
    };
    assert_eq!(
        accept.contexts[0].result,
        ContextResult::accepted(uid(uids::IMPLICIT_VR_LITTLE_ENDIAN))
    );
}

/// Accepts every context with a transfer syntax nobody proposed.
struct Faulty;

impl ContextSelector for Faulty {
    fn select(&self, _: &ProposedContext, _: Option<&[Uid]>) -> ContextResult {
        ContextResult::accepted(uid(uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN))
    }
}

#[tokio::test]
async fn a_selector_that_chooses_an_unproposed_transfer_syntax_gets_the_request_rejected() {
    // Covers: REQ-SVC-0006
    let answer = Scp::new(identity())
        .with_selector(Faulty)
        .answer(&connection(), &request(&[uids::VERIFICATION]))
        .await;
    assert_eq!(
        answer,
        Answer::Reject(AssociateRj {
            result: RejectResult::Transient,
            source: RejectSource::ServiceUser(UserRejectReason::NoReasonGiven),
        })
    );
}

#[tokio::test]
async fn a_request_for_a_sop_class_no_service_serves_is_refused_not_dropped() {
    // Covers: REQ-SVC-0006
    let ct = uids::CT_IMAGE_STORAGE;
    let mut peer = InMemory::start(
        Scp::new(identity()).with_selector(Theirs),
        request(&[uids::VERIFICATION, ct]),
    )
    .await;
    let association = &mut peer.association;
    let ct_context = context_for(association, ct);
    let id = association.next_message_id();
    let store = set(CStoreRq::new(id, uid(ct), uid("1.2.3.4"), Priority::Medium));
    let response = exchange(association, ct_context, &store, Some(&[0; 1000])).await;
    let Command::CStoreRsp(response) = response else {
        panic!("a C-STORE-RSP: {response:?}");
    };
    assert_eq!(response.status, Status::SOP_CLASS_NOT_SUPPORTED);
    assert_eq!(response.message_id_being_responded_to, id);
    // The association goes on.
    let response = soon(verification::echo(association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    peer.release().await;
}

// --- A service of the application's own ---

/// Stores CT images: reads each data set, counts its bytes, and answers with Success; a data
/// set of 13 bytes is answered before it is read to its end, and then read on.
#[derive(Default)]
struct Store {
    received: Mutex<Vec<usize>>,
}

impl Service for Store {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(
            uid(uids::CT_IMAGE_STORAGE),
            [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
        )]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_STORE_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CStoreRq(request) = operation.command().clone() else {
            panic!("a C-STORE-RQ");
        };
        assert_eq!(operation.connection().id, 7);
        assert_eq!(operation.proposal().calling_ae_title.as_str(), "STORE_SCU");
        assert_eq!(operation.context().abstract_syntax, uids::CT_IMAGE_STORAGE);
        assert_eq!(operation.message_id(), request.message_id);
        let mut data = Vec::new();
        let mut first = [0; 4];
        operation
            .data()
            .expect("a data set")
            .read_exact(&mut first)
            .await
            .expect("read");
        data.extend_from_slice(&first);
        let response = CStoreRsp::answering(&request, Status::SUCCESS);
        operation
            .respond(&response.clone().into(), NO_DATA)
            .await
            .expect("sent");
        // The final response is out: no other.
        assert!(matches!(
            operation.respond(&response.into(), NO_DATA).await,
            Err(OperationError::Finished)
        ));
        operation
            .data()
            .expect("the rest")
            .read_to_end(&mut data)
            .await
            .expect("read");
        self.received.lock().unwrap().push(data.len());
    }
}

#[tokio::test]
async fn a_service_of_the_application_performs_its_requests() {
    // Covers: REQ-SVC-0006
    let ct = uids::CT_IMAGE_STORAGE;
    let store = Arc::new(Store::default());
    let mut peer = InMemory::start(
        Scp::new(identity()).with_service(Arc::clone(&store)),
        request(&[uids::VERIFICATION, ct]),
    )
    .await;
    let association = &mut peer.association;
    let ct_context = context_for(association, ct);
    for size in [100_000, 14] {
        let id = association.next_message_id();
        let request = set(CStoreRq::new(id, uid(ct), uid("1.2.3.4"), Priority::Medium));
        let data = vec![0x42; size];
        let response = exchange(association, ct_context, &request, Some(&data)).await;
        assert_eq!(status_of(&response), Status::SUCCESS);
    }
    // Verification is still there beside it.
    let response = soon(verification::echo(association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    peer.release().await;
    assert_eq!(store.received.lock().unwrap().as_slice(), [100_000, 14]);
}

#[tokio::test]
async fn requests_the_service_does_not_perform_or_for_another_sop_class_are_refused() {
    // Covers: REQ-SVC-0006
    let ct = uids::CT_IMAGE_STORAGE;
    let mr = uids::MR_IMAGE_STORAGE;
    let mut peer = InMemory::start(
        Scp::new(identity()).with_service(Store::default()),
        request(&[uids::VERIFICATION, ct]),
    )
    .await;
    let association = &mut peer.association;
    let ct_context = context_for(association, ct);
    // A C-FIND on the CT context: not an operation of the service.
    let id = association.next_message_id();
    let find = set(CFindRq::new(id, uid(ct), Priority::Medium));
    let response = exchange(association, ct_context, &find, Some(IDENTIFIER)).await;
    assert_eq!(status_of(&response), Status::UNRECOGNIZED_OPERATION);
    // A C-STORE of MR on the CT context: another SOP Class.
    let id = association.next_message_id();
    let store = set(CStoreRq::new(id, uid(mr), uid("1.2.3.4"), Priority::Medium));
    let response = exchange(association, ct_context, &store, Some(&[0; 10])).await;
    assert_eq!(status_of(&response), Status::SOP_CLASS_NOT_SUPPORTED);
    peer.release().await;
}

/// Performs C-ECHO wrongly: it answers another Message ID, which `respond` refuses, or not at
/// all.
struct Silent;

impl Service for Silent {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(
            uid(uids::VERIFICATION),
            [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
        )]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_ECHO_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CEchoRq(mut request) = operation.command().clone() else {
            panic!("a C-ECHO-RQ");
        };
        request.message_id = request.message_id.wrapping_add(1);
        let response = dcmkit::net::dimse::CEchoRsp::answering(&request, Status::SUCCESS);
        let error = operation
            .respond(&response.into(), NO_DATA)
            .await
            .expect_err("not the response");
        assert!(
            matches!(
                error,
                OperationError::NotTheResponse {
                    command: CommandField::C_ECHO_RSP
                }
            ),
            "{error:?}"
        );
        // A C-STORE-RSP is no response to a C-ECHO-RQ either.
        let store = CStoreRq::new(
            operation.message_id(),
            uid(uids::CT_IMAGE_STORAGE),
            uid("1.2.3.4"),
            Priority::Medium,
        );
        let response = CStoreRsp::answering(&store, Status::SUCCESS);
        assert!(matches!(
            operation.respond(&response.into(), NO_DATA).await,
            Err(OperationError::NotTheResponse { .. })
        ));
    }
}

#[tokio::test]
async fn an_operation_without_a_final_response_is_a_processing_failure() {
    // Covers: REQ-SVC-0006
    let mut peer = InMemory::start(
        Scp::new(identity()).with_service(Silent),
        request(&[uids::VERIFICATION]),
    )
    .await;
    for _ in 0..2 {
        let response = soon(verification::echo(&mut peer.association))
            .await
            .expect("a response");
        assert_eq!(response.status, Status::PROCESSING_FAILURE);
    }
    peer.release().await;
}

// --- Roles ---

/// Verification, with the requestor allowed both roles.
struct BothRoles;

impl Service for BothRoles {
    fn sop_classes(&self) -> Vec<SopClass> {
        Verification::new()
            .sop_classes()
            .into_iter()
            .map(|sop_class| sop_class.with_requestor_roles(Roles::BOTH))
            .collect()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_ECHO_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        Verification::new().perform(operation).await;
    }
}

/// A request for Verification that proposes `roles` for it.
fn request_with_roles(roles: Roles) -> AssociationRequest {
    let mut request = request(&[uids::VERIFICATION]);
    request.user_information.roles.push(RoleSelection {
        sop_class: uid(uids::VERIFICATION).into(),
        roles,
    });
    request
}

#[tokio::test]
async fn a_request_of_a_peer_that_is_not_scu_on_its_context_is_refused() {
    // Covers: REQ-SVC-0006
    let mut peer = InMemory::start(
        Scp::new(identity()).with_service(BothRoles),
        request_with_roles(Roles::SCP),
    )
    .await;
    let association = &mut peer.association;
    assert_eq!(association.contexts()[0].requestor_roles, Roles::SCP);
    // `echo` would not send it: by hand.
    let id = association.next_message_id();
    let echo = set(CEchoRq::new(id, uid(uids::VERIFICATION)));
    let response = exchange(association, 1, &echo, None).await;
    assert_eq!(status_of(&response), Status::SOP_CLASS_NOT_SUPPORTED);
    peer.release().await;

    // As SCU and SCP, it is served.
    let mut peer = InMemory::start(
        Scp::new(identity()).with_service(BothRoles),
        request_with_roles(Roles::BOTH),
    )
    .await;
    let response = soon(verification::echo(&mut peer.association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    peer.release().await;
}

// --- C-CANCEL ---

/// A C-FIND that finds nothing, until it is cancelled or the server shuts down.
struct Endless {
    started: Arc<Notify>,
}

impl Service for Endless {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(
            uid(uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND),
            [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
        )]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_FIND_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CFindRq(request) = operation.command().clone() else {
            panic!("a C-FIND-RQ");
        };
        let mut identifier = Vec::new();
        operation
            .data()
            .expect("an Identifier")
            .read_to_end(&mut identifier)
            .await
            .expect("read");
        assert_eq!(identifier, IDENTIFIER);
        // Two matches first, each answered as soon as the peer takes it.
        for _ in 0..2 {
            let mut pending = CFindRsp::answering(&request, Status::from_code(0xFF00));
            pending.has_identifier = true;
            operation
                .respond(&pending.into(), Some(IDENTIFIER))
                .await
                .expect("sent");
        }
        self.started.notify_one();
        let shutdown = operation.shutdown().clone();
        let cancelled = tokio::select! {
            () = operation.cancelled() => true,
            () = shutdown.requested() => false,
        };
        assert_eq!(operation.is_cancelled(), cancelled);
        if cancelled {
            // Once cancelled, it stays so.
            operation.cancelled().await;
        }
        let response = CFindRsp::answering(&request, Status::CANCEL);
        operation
            .respond(&response.into(), NO_DATA)
            .await
            .expect("sent");
    }
}

const FIND: &str = uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_FIND;

#[tokio::test]
async fn a_c_cancel_is_delivered_to_the_running_operation() {
    // Covers: REQ-SVC-0006
    let started = Arc::new(Notify::new());
    let scp = Scp::new(identity()).with_service(Endless {
        started: Arc::clone(&started),
    });
    let mut peer = InMemory::start(scp, request(&[uids::VERIFICATION, FIND])).await;
    let association = &mut peer.association;
    let find_context = context_for(association, FIND);
    let id = association.next_message_id();
    let find = set(CFindRq::new(id, uid(FIND), Priority::Medium));
    soon(association.send_command_set(find_context, &find, Some(IDENTIFIER)))
        .await
        .expect("sent");
    for _ in 0..2 {
        let received = soon(association.receive()).await.expect("received");
        let Received::Message(Message {
            command: Ok(Command::CFindRsp(response)),
            data: Some(mut data),
            ..
        }) = received
        else {
            panic!("a pending C-FIND-RSP");
        };
        assert_eq!(response.status, Status::from_code(0xFF00));
        let mut identifier = Vec::new();
        data.read_to_end(&mut identifier).await.expect("read");
        assert_eq!(identifier, IDENTIFIER);
    }
    soon(started.notified()).await;

    // A C-ECHO meanwhile, beyond the window of one operation: refused, its operation untouched.
    let echo_id = association.next_message_id();
    let echo = set(CEchoRq::new(echo_id, uid(uids::VERIFICATION)));
    let verification_context = context_for(association, uids::VERIFICATION);
    soon(association.send_command_set(verification_context, &echo, NO_DATA))
        .await
        .expect("sent");
    // A C-CANCEL for another Message ID, which changes nothing, and the one for the C-FIND.
    for cancelled in [id.wrapping_add(100), id] {
        soon(association.send_command_set(find_context, &set(CCancelRq::new(cancelled)), NO_DATA))
            .await
            .expect("sent");
    }
    let Command::CEchoRsp(refusal) = next(association).await else {
        panic!("the refusal of the C-ECHO");
    };
    assert_eq!(refusal.status, Status::PROCESSING_FAILURE);
    assert_eq!(refusal.message_id_being_responded_to, echo_id);
    let Command::CFindRsp(last) = next(association).await else {
        panic!("the last C-FIND-RSP");
    };
    assert_eq!(last.status, Status::CANCEL);
    assert_eq!(last.message_id_being_responded_to, id);

    // The association goes on, and a C-CANCEL now belongs to no operation.
    soon(association.send_command_set(find_context, &set(CCancelRq::new(id)), NO_DATA))
        .await
        .expect("sent");
    let response = soon(verification::echo(association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    peer.release().await;
}

#[tokio::test]
async fn the_shutdown_lets_a_running_operation_end() {
    // Covers: REQ-SVC-0006
    let started = Arc::new(Notify::new());
    let scp = Scp::new(identity()).with_service(Endless {
        started: Arc::clone(&started),
    });
    let server = Running::start(scp).await;
    let mut association = server.connect(request(&[FIND])).await;
    let find_context = context_for(&association, FIND);
    let id = association.next_message_id();
    let find = set(CFindRq::new(id, uid(FIND), Priority::Medium));
    soon(association.send_command_set(find_context, &find, Some(IDENTIFIER)))
        .await
        .expect("sent");
    for _ in 0..2 {
        assert_eq!(
            status_of(&next(&mut association).await),
            Status::from_code(0xFF00)
        );
    }
    soon(started.notified()).await;
    // Well before the deadline of 10 seconds: the operation ends with its final response, the
    // SCP takes no new request, and the server releases the association.
    let stopping = tokio::spawn(server.stop());
    assert_eq!(status_of(&next(&mut association).await), Status::CANCEL);
    let received = soon(association.receive()).await.expect("no error");
    assert!(matches!(received, Received::Released), "{received:?}");
    soon(stopping).await.expect("no panic");
}

// --- Sub-operations ---

const GET: &str = uids::STUDY_ROOT_QUERY_RETRIEVE_INFORMATION_MODEL_GET;

/// A C-GET that sends one CT image back on the same association.
struct Get {
    outcomes: Mutex<Vec<String>>,
}

impl Service for Get {
    fn sop_classes(&self) -> Vec<SopClass> {
        let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
        vec![
            SopClass::new(uid(GET), [implicit]),
            SopClass::new(uid(uids::CT_IMAGE_STORAGE), [implicit])
                .with_requestor_roles(Roles::BOTH),
        ]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_GET_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CGetRq(request) = operation.command().clone() else {
            panic!("a C-GET-RQ");
        };
        let ct = uid(uids::CT_IMAGE_STORAGE);
        let store_id = operation.next_message_id();
        let store: Command = CStoreRq::new(store_id, ct, uid("1.2.3.4"), Priority::Medium).into();
        // Not on the context of the C-GET, where the peer is no SCP.
        let get_context = operation.context().id;
        let refused = operation
            .request(get_context, &store, Some(&b"\0\0"[..]))
            .await;
        self.note(format!("{refused:?}"));
        // Nor a response.
        let response: Command = CStoreRsp::answering(
            &CStoreRq::new(store_id, ct, uid("1.2.3.4"), Priority::Medium),
            Status::SUCCESS,
        )
        .into();
        let refused = operation.request(1, &response, NO_DATA).await;
        self.note(format!("{refused:?}"));
        // Neither has received: the Identifier is still there, unread.
        self.note(format!("data {}", operation.data().is_some()));
        let ct_context = operation
            .contexts()
            .iter()
            .find(|context| context.abstract_syntax == ct)
            .expect("a CT context")
            .id;
        let image = vec![0x42; 50_000];
        let stored = operation
            .request(ct_context, &store, Some(&image[..]))
            .await
            .expect("a response");
        self.note(format!("{}", status_of(&stored)));
        // Waiting for the response skipped it.
        self.note(format!("data {}", operation.data().is_some()));
        let mut response = CGetRsp::answering(&request, Status::SUCCESS);
        response.sub_operations = SubOperations {
            completed: Some(1),
            failed: Some(0),
            warning: Some(0),
            remaining: None,
        };
        operation
            .respond(&response.into(), NO_DATA)
            .await
            .expect("sent");
    }
}

impl Get {
    fn note(&self, outcome: String) {
        self.outcomes.lock().unwrap().push(outcome);
    }
}

#[tokio::test]
async fn a_sub_operation_goes_on_the_same_association() {
    // Covers: REQ-SVC-0006
    let get = Arc::new(Get {
        outcomes: Mutex::new(Vec::new()),
    });
    let ct = uids::CT_IMAGE_STORAGE;
    let mut request = request(&[GET, ct]);
    request.user_information.roles.push(RoleSelection {
        sop_class: uid(ct).into(),
        roles: Roles::BOTH,
    });
    let mut peer =
        InMemory::start(Scp::new(identity()).with_service(Arc::clone(&get)), request).await;
    let association = &mut peer.association;
    assert_eq!(association.contexts()[1].requestor_roles, Roles::BOTH);
    let get_context = context_for(association, GET);
    let ct_context = context_for(association, ct);
    let id = association.next_message_id();
    let get_request = set(CGetRq::new(id, uid(GET), Priority::Medium));
    soon(association.send_command_set(get_context, &get_request, Some(IDENTIFIER)))
        .await
        .expect("sent");

    // The C-STORE sub-operation, which the requestor performs as SCP.
    let received = soon(association.receive()).await.expect("received");
    let Received::Message(Message {
        context_id,
        command: Ok(Command::CStoreRq(store)),
        data: Some(mut data),
        ..
    }) = received
    else {
        panic!("a C-STORE-RQ");
    };
    assert_eq!(context_id, ct_context);
    let mut image = Vec::new();
    data.read_to_end(&mut image).await.expect("read");
    assert_eq!(image.len(), 50_000);
    // A stray response first, which the operation drops, then the response.
    let stray = CStoreRsp::answering(
        &CStoreRq::new(999, uid(ct), uid("1.2.3.4"), Priority::Medium),
        Status::SUCCESS,
    );
    soon(association.send(context_id, &stray.into(), NO_DATA))
        .await
        .expect("sent");
    let response = CStoreRsp::answering(&store, Status::SUCCESS);
    soon(association.send(context_id, &response.into(), NO_DATA))
        .await
        .expect("sent");

    let Command::CGetRsp(last) = next(association).await else {
        panic!("the C-GET-RSP");
    };
    assert_eq!(last.status, Status::SUCCESS);
    assert_eq!(last.sub_operations.completed, Some(1));
    peer.release().await;
    let outcomes = get.outcomes.lock().unwrap();
    assert!(outcomes[0].contains("NotScu"), "{outcomes:?}");
    assert!(outcomes[1].contains("NotARequest"), "{outcomes:?}");
    assert_eq!(outcomes[2], "data true");
    assert_eq!(outcomes[3], "0000H");
    assert_eq!(outcomes[4], "data false");
}

// --- Faulty requests ---

#[tokio::test]
async fn a_faulty_request_is_a_processing_failure_and_the_association_goes_on() {
    // Covers: REQ-SVC-0006
    let mut peer = InMemory::start(Scp::new(identity()), request(&[uids::VERIFICATION])).await;
    // A C-ECHO-RQ without its Affected SOP Class UID, Message ID 7.
    let faulty = CommandSet::decode(
        b"\x00\x00\x00\x00\x04\x00\x00\x00\x1E\x00\x00\x00\
          \x00\x00\x00\x01\x02\x00\x00\x00\x30\x00\
          \x00\x00\x10\x01\x02\x00\x00\x00\x07\x00\
          \x00\x00\x00\x08\x02\x00\x00\x00\x01\x01",
    )
    .expect("a command set");
    let response = exchange(&mut peer.association, 1, &faulty, None).await;
    assert_eq!(status_of(&response), Status::PROCESSING_FAILURE);
    let response = soon(verification::echo(&mut peer.association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    peer.release().await;
}

#[tokio::test]
async fn the_shutdown_takes_no_new_request() {
    // Covers: REQ-SVC-0006
    let peer = InMemory::start(Scp::new(identity()), request(&[uids::VERIFICATION])).await;
    let InMemory {
        mut association,
        trigger,
        serving,
    } = peer;
    trigger.trigger();
    // A request after the shutdown was requested: the SCP returns, and leaves it unread.
    let id = association.next_message_id();
    let echo = set(CEchoRq::new(id, uid(uids::VERIFICATION)));
    soon(association.send_command_set(1, &echo, NO_DATA))
        .await
        .expect("sent");
    let mut accepted = soon(serving).await.expect("no panic");
    let Command::CEchoRq(unread) = next(&mut accepted).await else {
        panic!("the C-ECHO-RQ");
    };
    assert_eq!(unread.message_id, id);
}

// --- After the final response, and beyond the window ---

/// A C-FIND that does not read its Identifier, waits a little in `cancelled()`, answers with
/// Success, then waits in `cancelled()` again and tries a sub-operation.
#[derive(Default)]
struct Idle {
    outcomes: Mutex<Vec<String>>,
}

impl Service for Idle {
    fn sop_classes(&self) -> Vec<SopClass> {
        vec![SopClass::new(
            uid(FIND),
            [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
        )]
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_FIND_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CFindRq(request) = operation.command().clone() else {
            panic!("a C-FIND-RQ");
        };
        let note = |outcome: String| self.outcomes.lock().unwrap().push(outcome);
        note(format!("data {}", operation.data().is_some()));
        // The wait receives, which skips the unread Identifier.
        tokio::select! {
            () = operation.cancelled() => note("cancelled".to_owned()),
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        note(format!("data {}", operation.data().is_some()));
        let response = CFindRsp::answering(&request, Status::SUCCESS);
        operation
            .respond(&response.into(), NO_DATA)
            .await
            .expect("sent");
        // No longer outstanding: the wait reads nothing, and the peer's next request is its own.
        tokio::select! {
            () = operation.cancelled() => note("cancelled".to_owned()),
            () = tokio::time::sleep(Duration::from_millis(300)) => note("waited".to_owned()),
        }
        let echo: Command =
            CEchoRq::new(operation.next_message_id(), uid(uids::VERIFICATION)).into();
        let refused = operation.request(1, &echo, NO_DATA).await;
        note(format!("{refused:?}"));
    }
}

#[tokio::test]
async fn after_the_final_response_the_peers_next_request_is_its_own() {
    // Covers: REQ-SVC-0006
    let idle = Arc::new(Idle::default());
    let mut peer = InMemory::start(
        Scp::new(identity()).with_service(Arc::clone(&idle)),
        request(&[uids::VERIFICATION, FIND]),
    )
    .await;
    let association = &mut peer.association;
    let find_context = context_for(association, FIND);
    let id = association.next_message_id();
    let find = set(CFindRq::new(id, uid(FIND), Priority::Medium));
    let response = exchange(association, find_context, &find, Some(IDENTIFIER)).await;
    assert_eq!(status_of(&response), Status::SUCCESS);
    // At once, while the operation still waits in `cancelled()`: performed, not refused.
    let response = soon(verification::echo(association))
        .await
        .expect("a response");
    assert_eq!(response.status, Status::SUCCESS);
    peer.release().await;
    let outcomes = idle.outcomes.lock().unwrap();
    assert_eq!(
        outcomes[..3],
        ["data true", "data false", "waited"],
        "{outcomes:?}"
    );
    assert!(outcomes[3].contains("Finished"), "{outcomes:?}");
}

/// A C-FIND that reads its Identifier, and waits in `cancelled()` until the test lets it answer
/// with Success.
struct Held {
    started: Arc<Notify>,
    go: Arc<Notify>,
}

impl Service for Held {
    fn sop_classes(&self) -> Vec<SopClass> {
        Idle::default().sop_classes()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_FIND_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CFindRq(request) = operation.command().clone() else {
            panic!("a C-FIND-RQ");
        };
        let mut identifier = Vec::new();
        operation
            .data()
            .expect("an Identifier")
            .read_to_end(&mut identifier)
            .await
            .expect("read");
        self.started.notify_one();
        tokio::select! {
            () = operation.cancelled() => panic!("no C-CANCEL comes"),
            () = self.go.notified() => {}
        }
        let response = CFindRsp::answering(&request, Status::SUCCESS);
        operation
            .respond(&response.into(), NO_DATA)
            .await
            .expect("sent");
    }
}

// The clock is paused: the pause below ends only once every task waits, the SCP's parked after
// 16 refusals. Nothing in it waits for a socket, and no other timer is due that early: the
// association's idle timeout is a minute, `soon`'s patience ten seconds.
#[tokio::test(start_paused = true)]
async fn at_most_16_refusals_are_held_and_the_rest_waits_for_the_operation() {
    // Covers: REQ-SVC-0006
    let started = Arc::new(Notify::new());
    let go = Arc::new(Notify::new());
    let scp = Scp::new(identity()).with_service(Held {
        started: Arc::clone(&started),
        go: Arc::clone(&go),
    });
    let mut peer = InMemory::start(scp, request(&[uids::VERIFICATION, FIND])).await;
    let association = &mut peer.association;
    let find_context = context_for(association, FIND);
    let verification_context = context_for(association, uids::VERIFICATION);
    let id = association.next_message_id();
    let find = set(CFindRq::new(id, uid(FIND), Priority::Medium));
    soon(association.send_command_set(find_context, &find, Some(IDENTIFIER)))
        .await
        .expect("sent");
    soon(started.notified()).await;
    let mut echoes = Vec::new();
    for _ in 0..21 {
        let echo_id = association.next_message_id();
        echoes.push(echo_id);
        let echo = set(CEchoRq::new(echo_id, uid(uids::VERIFICATION)));
        soon(association.send_command_set(verification_context, &echo, NO_DATA))
            .await
            .expect("sent");
    }
    // Ends once the operation has read what it may, and waits.
    tokio::time::sleep(Duration::from_millis(500)).await;
    go.notify_one();
    for (n, echo_id) in echoes.iter().enumerate() {
        if n == 16 {
            let Command::CFindRsp(last) = next(association).await else {
                panic!("the C-FIND-RSP after 16 refusals");
            };
            assert_eq!(last.status, Status::SUCCESS);
        }
        let Command::CEchoRsp(response) = next(association).await else {
            panic!("a C-ECHO-RSP");
        };
        assert_eq!(response.message_id_being_responded_to, *echo_id);
        let expected = if n < 16 {
            Status::PROCESSING_FAILURE
        } else {
            Status::SUCCESS
        };
        assert_eq!(response.status, expected, "C-ECHO {n}");
    }
    peer.release().await;
}

// --- A service that aborts ---

/// When [`Aborting`] aborts the association.
#[derive(Clone, Copy, Debug)]
enum AbortWhen {
    /// At once, with the Identifier unread.
    AtOnce,
    /// After its final response, Success.
    AfterTheFinalResponse,
    /// Once a C-CANCEL comes: requests that come before it are held, to be refused.
    OnTheCancel,
    /// Once a C-CANCEL comes, after responses that cannot be sent, which send nothing, the
    /// refusals held neither.
    AfterUnsendableResponses,
    /// At once, the call dropped after its first poll, while it waits for the peer to close the
    /// connection.
    Cancelled,
}

/// A C-FIND that aborts the association, and checks that the operation has ended.
struct Aborting {
    when: AbortWhen,
}

impl Service for Aborting {
    fn sop_classes(&self) -> Vec<SopClass> {
        Idle::default().sop_classes()
    }

    fn operations(&self) -> &[CommandField] {
        &[CommandField::C_FIND_RQ]
    }

    async fn perform(&self, operation: &mut Operation<'_>) {
        let Command::CFindRq(request) = operation.command().clone() else {
            panic!("a C-FIND-RQ");
        };
        let response: Command = CFindRsp::answering(&request, Status::SUCCESS).into();
        match self.when {
            AbortWhen::AtOnce => assert!(operation.data().is_some()),
            AbortWhen::AfterTheFinalResponse => {
                operation.respond(&response, NO_DATA).await.expect("sent");
            }
            AbortWhen::OnTheCancel => operation.cancelled().await,
            AbortWhen::AfterUnsendableResponses => {
                operation.cancelled().await;
                // Pending, without the Identifier that belongs to it (PS3.7 §9.1.2.1.6).
                let mut pending = CFindRsp::answering(&request, Status::from_code(0xFF00));
                pending.has_identifier = false;
                // The same, answering another Message ID: that it cannot be sent comes first.
                let mut elsewhere = pending.clone();
                elsewhere.message_id_being_responded_to = request.message_id.wrapping_add(1);
                for unsendable in [pending, elsewhere] {
                    let responded = operation.respond(&unsendable.into(), NO_DATA).await;
                    assert!(
                        matches!(
                            responded,
                            Err(OperationError::Command(
                                CommandEncodeError::MissingIdentifier { .. }
                            ))
                        ),
                        "{responded:?}"
                    );
                }
            }
            AbortWhen::Cancelled => {
                let completed = tokio::select! {
                    biased;
                    () = operation.abort() => true,
                    () = std::future::ready(()) => false,
                };
                // The peer cannot have closed the connection yet: the call was pending.
                assert!(!completed, "the abort completed in one poll");
                // Ended all the same: the response is not sent.
                let responded = operation.respond(&response, NO_DATA).await;
                assert!(
                    matches!(
                        responded,
                        Err(OperationError::Association(AssociationError::Ended))
                    ),
                    "{responded:?}"
                );
            }
        }
        operation.abort().await;
        // Again: nothing more happens.
        operation.abort().await;
        assert!(operation.data().is_none());
        // At once, though no C-CANCEL came: the operation has ended.
        operation.cancelled().await;
        let responded = operation.respond(&response, NO_DATA).await;
        assert!(
            matches!(
                responded,
                Err(OperationError::Association(AssociationError::Ended))
            ),
            "{responded:?}"
        );
        let echo: Command =
            CEchoRq::new(operation.next_message_id(), uid(uids::VERIFICATION)).into();
        let requested = operation.request(1, &echo, NO_DATA).await;
        assert!(
            matches!(
                requested,
                Err(OperationError::Association(AssociationError::Ended))
            ),
            "{requested:?}"
        );
    }
}

/// An [`Scp`] whose server tells how each association ended, as the `Debug` of its
/// [`EndReason`].
struct Watched {
    scp: Scp,
    ended: tokio::sync::mpsc::UnboundedSender<String>,
}

impl Handler for Watched {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        self.scp.answer(connection, request).await
    }

    async fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    {
        self.scp.serve(connection, association, shutdown).await;
    }

    fn event(&self, event: &ServerEvent) {
        if let ServerEvent::Ended { reason, .. } = event {
            let _ = self.ended.send(format!("{reason:?}"));
        }
    }
}

/// Has an SCP with [`Aborting`] serve one C-FIND, the peer sending `before_the_cancel` and a
/// C-CANCEL after it: what the peer receives, the commands first, and how the server says the
/// association ended.
async fn aborted_by_the_service(
    when: AbortWhen,
    before_the_cancel: bool,
) -> (Vec<Command>, String) {
    let (sender, mut ended) = tokio::sync::mpsc::unbounded_channel();
    let scp = Scp::new(identity()).with_service(Aborting { when });
    let server = Running::start(Watched { scp, ended: sender }).await;
    let mut association = server.connect(request(&[uids::VERIFICATION, FIND])).await;
    let find_context = context_for(&association, FIND);
    let verification_context = context_for(&association, uids::VERIFICATION);
    let id = association.next_message_id();
    let find = set(CFindRq::new(id, uid(FIND), Priority::Medium));
    soon(association.send_command_set(find_context, &find, Some(IDENTIFIER)))
        .await
        .expect("sent");
    if before_the_cancel {
        // Beyond the window of one operation: its refusal is held while the operation runs.
        let echo = set(CEchoRq::new(
            association.next_message_id(),
            uid(uids::VERIFICATION),
        ));
        soon(association.send_command_set(verification_context, &echo, NO_DATA))
            .await
            .expect("sent");
        soon(association.send_command_set(find_context, &set(CCancelRq::new(id)), NO_DATA))
            .await
            .expect("sent");
    }
    let mut commands = Vec::new();
    loop {
        match soon(association.receive()).await {
            Ok(Received::Message(Message { command, .. })) => {
                commands.push(command.expect("a well-formed message"));
            }
            Ok(Received::Aborted(abort)) => {
                // PS3.8 §7.3: the A-ABORT of the service-user.
                assert_eq!(abort, Abort::ServiceUser);
                break;
            }
            other => panic!("an A-ABORT, not {other:?}"),
        }
    }
    drop(association);
    let reason = soon(ended.recv()).await.expect("an ended event");
    server.stop().await;
    (commands, reason)
}

#[tokio::test]
async fn a_service_aborts_the_association() {
    // Covers: REQ-SVC-0006
    let (commands, reason) = aborted_by_the_service(AbortWhen::AtOnce, false).await;
    // No response: no Processing failure for the request the service did not answer.
    assert!(commands.is_empty(), "{commands:?}");
    assert_eq!(reason, "Aborted");
}

#[tokio::test]
async fn a_service_aborts_the_association_after_the_final_response() {
    // Covers: REQ-SVC-0006
    let (commands, reason) = aborted_by_the_service(AbortWhen::AfterTheFinalResponse, false).await;
    assert_eq!(commands.len(), 1, "{commands:?}");
    assert_eq!(status_of(&commands[0]), Status::SUCCESS);
    assert_eq!(reason, "Aborted");
}

#[tokio::test]
async fn the_refusals_held_are_dropped_when_a_service_aborts() {
    // Covers: REQ-SVC-0006
    let (commands, reason) = aborted_by_the_service(AbortWhen::OnTheCancel, true).await;
    // Neither the C-ECHO's refusal, 0110H, nor a response to the C-FIND: only the A-ABORT.
    assert!(commands.is_empty(), "{commands:?}");
    assert_eq!(reason, "Aborted");
}

#[tokio::test]
async fn a_response_that_cannot_be_sent_sends_no_refusal_before_it() {
    // Covers: REQ-SVC-0006
    let (commands, reason) =
        aborted_by_the_service(AbortWhen::AfterUnsendableResponses, true).await;
    // The C-ECHO's refusal waits for a response that goes out, which never comes.
    assert!(commands.is_empty(), "{commands:?}");
    assert_eq!(reason, "Aborted");
}

#[tokio::test]
async fn a_cancelled_abort_aborts_the_association_all_the_same() {
    // Covers: REQ-SVC-0006
    let (commands, reason) = aborted_by_the_service(AbortWhen::Cancelled, false).await;
    // The server gives the A-ABORT its grace to go out once the SCP has returned.
    assert!(commands.is_empty(), "{commands:?}");
    assert_eq!(reason, "Aborted");
}
