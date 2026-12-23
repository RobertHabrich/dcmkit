//! `dcmkit probe` against peers in the test process: an SCP whose policy the tests know, which
//! records the requests it receives, SCPs that answer a C-ECHO strangely or never answer a
//! release, a closed port, and raw peers that reject or abort.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::association::{Association, Message, Received};
use dcmkit::net::dimse::{CEchoRsp, Command as Dimse, ErrorComment, Status, StatusDetail};
use dcmkit::net::negotiation::{
    Acceptor, AeTitle, Answer, AssociationRequest, AsynchronousOperations, ContextResult,
    Credentials, Name, Roles, ServerResponse,
};
use dcmkit::net::pdu::{AssociateRj, PresentationRejectReason, RejectResult, RejectSource};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions, Shutdown};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::Scp;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};

/// How long a raw peer waits for the probe.
const PATIENCE: Duration = Duration::from_secs(20);

/// The timeouts of every probe of the tests, so that none hangs.
const TIMEOUTS: [&str; 6] = [
    "--connect-timeout",
    "10",
    "--acse-timeout",
    "10",
    "--dimse-timeout",
    "10",
];

/// The passcode of the tests, which must never be printed.
const PASSCODE: &str = "s3cret-Passcode-549";

/// The JSON Web Token of the tests, which must never be printed.
const TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.e30.secret-token-549";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn uid(text: &str) -> Uid {
    Uid::new(text).expect("a UID")
}

/// Runs `dcmkit probe` with the test timeouts first, then `args`.
fn probe(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("probe")
        .args(TIMEOUTS)
        .args(args)
        .output()
        .expect("runs dcmkit probe")
}

/// The JSON object `probe --format json` printed, which is all it printed.
fn json(output: &Output) -> Value {
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = text(&output.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout}"))
}

/// A file of the test with `content`, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, content: &str) -> Self {
        // Unique in the process too: the tests run in parallel.
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "dcmkit-probe-{}-{count}-{name}",
            std::process::id()
        ));
        std::fs::write(&path, content).expect("writes the file");
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("a Unicode path")
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A server in the test process, on a runtime of its own, which stops when dropped.
struct InProcess {
    runtime: Option<tokio::runtime::Runtime>,
    port: u16,
}

impl InProcess {
    fn start(handler: impl Handler) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let server = runtime
            .block_on(Server::bind((Ipv4Addr::LOCALHOST, 0), ServerOptions::new()))
            .expect("binds");
        let port = server.local_addr().expect("an address").port();
        runtime.spawn(server.serve(handler, std::future::pending()));
        Self {
            runtime: Some(runtime),
            port,
        }
    }

    fn port(&self) -> String {
        self.port.to_string()
    }
}

impl Drop for InProcess {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// The Maximum Length the [`Policy`] announces.
const SCP_MAXIMUM_LENGTH: u32 = 65536;

/// An SCP with a known policy, which records every request it receives:
///
/// - Verification in Implicit or Explicit VR Little Endian, CT Image Storage in Explicit VR
///   Little Endian only, MR Image Storage rejected by the user, anything else not supported;
/// - only the called AE title `ANY-SCP`, and the association numbered `reject` rejected
///   (rejected-transient by the service-provider, local-limit-exceeded);
/// - the requestor may be SCU and SCP of CT Image Storage; SOP Class Extended Negotiations
///   answered with the information proposed; the server response to a user identity given when
///   asked for; a C-ECHO answered with Success.
#[derive(Clone)]
struct Policy {
    acceptor: Acceptor,
    scp: Arc<Scp>,
    requests: Arc<Mutex<Vec<AssociationRequest>>>,
    count: Arc<AtomicUsize>,
    reject: Option<usize>,
}

impl Policy {
    fn new(reject: Option<usize>) -> Self {
        let implicit = uid(uids::IMPLICIT_VR_LITTLE_ENDIAN);
        let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let ct = uid(uids::CT_IMAGE_STORAGE);
        let acceptor = Acceptor::new(Implementation::LIBRARY)
            .with_called_ae_titles([AeTitle::new("ANY-SCP").expect("a title")])
            .with_maximum_length(NonZeroU32::new(SCP_MAXIMUM_LENGTH))
            .with_abstract_syntax(uid(uids::VERIFICATION), [implicit, explicit])
            .with_abstract_syntax(ct, [explicit])
            .with_abstract_syntax(uid(uids::MR_IMAGE_STORAGE), [implicit, explicit])
            .with_requestor_roles(ct, Roles::BOTH);
        Self {
            acceptor,
            scp: Arc::new(Scp::new(Implementation::LIBRARY)),
            requests: Arc::new(Mutex::new(Vec::new())),
            count: Arc::new(AtomicUsize::new(0)),
            reject,
        }
    }

    fn requests(&self) -> Vec<AssociationRequest> {
        self.requests.lock().expect("not poisoned").clone()
    }
}

impl Handler for Policy {
    async fn answer(&self, _: &Connection, request: &AssociationRequest) -> Answer {
        self.requests
            .lock()
            .expect("not poisoned")
            .push(request.clone());
        let number = self.count.fetch_add(1, Ordering::SeqCst) + 1;
        if self.reject == Some(number) {
            return Answer::Reject(AssociateRj {
                result: RejectResult::Transient,
                source: RejectSource::ProviderPresentation(
                    PresentationRejectReason::LocalLimitExceeded,
                ),
            });
        }
        let mr = Name::from(uid(uids::MR_IMAGE_STORAGE));
        let answer = self.acceptor.answer_with(request, |context| {
            if context.abstract_syntax == mr {
                ContextResult::UserRejection
            } else {
                self.acceptor.choose(context)
            }
        });
        let Ok(Answer::Accept(mut accept)) = answer else {
            return answer.expect("chosen from the proposal");
        };
        let proposed = &request.user_information;
        accept
            .user_information
            .extended
            .clone_from(&proposed.extended);
        if proposed
            .user_identity
            .as_ref()
            .is_some_and(|identity| identity.positive_response_requested)
        {
            accept.user_information.server_response = Some(ServerResponse(Vec::new()));
        }
        Answer::Accept(accept)
    }

    async fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.scp.serve(connection, association, shutdown).await;
    }
}

/// A TCP port on 127.0.0.1 with nothing listening on it, as far as one can tell.
fn closed_port() -> String {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
    listener
        .local_addr()
        .expect("an address")
        .port()
        .to_string()
}

/// An A-ABORT PDU of the service-provider, reason unexpected-PDU (PS3.8 §9.3.8).
const ABORT_PDU: [u8; 10] = [0x07, 0, 0, 0, 0, 4, 0, 0, 2, 2];

/// An A-ASSOCIATE-RJ PDU: rejected-permanent by the service-user, no-reason-given (PS3.8
/// §9.3.4).
const REJECT_PDU: [u8; 10] = [0x03, 0, 0, 0, 0, 4, 0, 1, 1, 1];

/// A raw peer that answers the A-ASSOCIATE-RQ PDU of each connection, one after the other, with
/// the PDU `answers` has for it, and then stops listening.
fn raw_peer(answers: Vec<[u8; 10]>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
    let port = listener
        .local_addr()
        .expect("an address")
        .port()
        .to_string();
    let peer = thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().expect("a connection");
            stream.set_read_timeout(Some(PATIENCE)).expect("a timeout");
            let mut header = [0; 6];
            stream.read_exact(&mut header).expect("a PDU header");
            assert_eq!(header[0], 0x01, "an A-ASSOCIATE-RQ PDU");
            let length = u32::from_be_bytes([header[2], header[3], header[4], header[5]]);
            let mut body = vec![0; usize::try_from(length).expect("fits")];
            stream.read_exact(&mut body).expect("the PDU");
            stream.write_all(&answer).expect("writes the answer");
            // Until the requestor closes the connection, so that the answer is read before a
            // reset.
            let _ = stream.read_to_end(&mut Vec::new());
        }
    });
    (port, peer)
}

/// A raw peer that answers one A-ASSOCIATE-RQ PDU with an A-ABORT PDU.
fn aborting_peer() -> (String, thread::JoinHandle<()>) {
    raw_peer(vec![ABORT_PDU])
}

/// How an [`Answering`] SCP answers the C-ECHO request of each association.
#[derive(Clone, Copy)]
enum Reply {
    /// With Processing failure (0110H) and an Error Comment.
    FailureWithComment,
    /// With Success, to another Message ID.
    WrongMessageId,
    /// With Success, and then it reads nothing more, so that a release is never answered.
    SilentAfterSuccess,
}

/// The Error Comment of [`Reply::FailureWithComment`].
const ERROR_COMMENT: &str = "disk full";

/// A Verification SCP that answers the C-ECHO request as [`Reply`] says.
struct Answering(Scp, Reply);

impl Handler for Answering {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        self.0.answer(connection, request).await
    }

    async fn serve<S>(&self, _: &Connection, association: &mut Association<S>, _: &Shutdown)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let Ok(Received::Message(Message {
            context_id,
            command,
            ..
        })) = association.receive().await
        else {
            return;
        };
        let Ok(Dimse::CEchoRq(request)) = command else {
            return;
        };
        let mut response = CEchoRsp::answering(&request, Status::SUCCESS);
        match self.1 {
            Reply::FailureWithComment => {
                response.status = Status::PROCESSING_FAILURE;
                response.detail = StatusDetail::new()
                    .with_error_comment(ErrorComment::new(ERROR_COMMENT).expect("a comment"));
            }
            Reply::WrongMessageId => {
                response.message_id_being_responded_to = request.message_id.wrapping_add(1);
            }
            Reply::SilentAfterSuccess => {}
        }
        if association
            .send(context_id, &response.into(), None::<&[u8]>)
            .await
            .is_err()
        {
            return;
        }
        match self.1 {
            Reply::SilentAfterSuccess => tokio::time::sleep(PATIENCE).await,
            _ => {
                let _ = association.receive().await;
            }
        }
    }
}

/// The Storage SOP Classes of the registry that are not retired, which `--storage` proposes.
fn storage_sop_classes() -> Vec<&'static str> {
    dcmkit::dictionary::uid_entries()
        .iter()
        .filter(|entry| entry.is_storage_sop_class() && !entry.retired)
        .map(|entry| entry.value)
        .collect()
}

/// The contexts of a JSON report, in the order of their associations.
fn all_contexts(report: &Value) -> Vec<&Value> {
    report["associations"]
        .as_array()
        .expect("associations")
        .iter()
        .flat_map(|association| association["contexts"].as_array().expect("contexts"))
        .collect()
}

/// The contexts the policy answers each in its own way.
const CONTEXTS: [&str; 8] = [
    "--context",
    "CTImageStorage:ExplicitVRLittleEndian",
    "--context",
    "CTImageStorage:ImplicitVRLittleEndian",
    "--context",
    "MRImageStorage",
    "--context",
    "UltrasoundImageStorage",
];

#[test]
fn each_context_is_reported_accepted_or_rejected_with_its_reason() {
    // Covers: REQ-TOOL-0007
    let policy = Policy::new(None);
    let peer = InProcess::start(policy.clone());
    let port = peer.port();
    let mut args = vec!["--format", "json"];
    args.extend(CONTEXTS);
    args.extend(["127.0.0.1", &port]);
    let output = probe(&args);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "completed");
    assert_eq!(report["peer"], format!("127.0.0.1:{}", peer.port()));
    assert_eq!(report["ae_title"], "DCMKIT");
    assert_eq!(report["called_ae"], "ANY-SCP");
    assert_eq!(report["echo"], serde_json::json!({"status": 0}));
    let associations = report["associations"].as_array().expect("associations");
    assert_eq!(associations.len(), 1);
    let association = &associations[0];
    assert_eq!(association["result"], "accepted");
    assert_eq!(
        association["implementation"]["class_uid"],
        Implementation::LIBRARY.class_uid().as_str()
    );
    assert_eq!(
        association["implementation"]["version_name"],
        Implementation::LIBRARY.version_name()
    );
    assert_eq!(association["max_pdu_length"], SCP_MAXIMUM_LENGTH);
    for absent in [
        "rejection",
        "abort",
        "message",
        "asynchronous_operations",
        "roles",
        "extended",
        "user_identity",
    ] {
        assert!(association.get(absent).is_none(), "{absent}: {association}");
    }
    let contexts = all_contexts(&report);
    let summary: Vec<(u64, &str, &str, Option<&str>)> = contexts
        .iter()
        .map(|context| {
            (
                context["id"].as_u64().expect("an ID"),
                context["abstract_syntax"].as_str().expect("a UID"),
                context["result"].as_str().expect("a result"),
                context["transfer_syntax"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                1,
                uids::VERIFICATION,
                "accepted",
                Some(uids::IMPLICIT_VR_LITTLE_ENDIAN)
            ),
            (
                3,
                uids::CT_IMAGE_STORAGE,
                "accepted",
                Some(uids::EXPLICIT_VR_LITTLE_ENDIAN)
            ),
            (
                5,
                uids::CT_IMAGE_STORAGE,
                "transfer-syntaxes-not-supported",
                None
            ),
            (7, uids::MR_IMAGE_STORAGE, "user-rejection", None),
            (
                9,
                uids::ULTRASOUND_IMAGE_STORAGE,
                "abstract-syntax-not-supported",
                None
            ),
        ]
    );
    // The transfer syntaxes proposed, the default list where none is given.
    let default = [
        uids::IMPLICIT_VR_LITTLE_ENDIAN,
        uids::EXPLICIT_VR_LITTLE_ENDIAN,
    ];
    assert_eq!(contexts[0]["transfer_syntaxes"], serde_json::json!(default));
    assert_eq!(
        contexts[1]["transfer_syntaxes"],
        serde_json::json!([uids::EXPLICIT_VR_LITTLE_ENDIAN])
    );
    assert_eq!(contexts[3]["transfer_syntaxes"], serde_json::json!(default));
    assert_eq!(policy.requests().len(), 1);
}

#[test]
fn the_text_report_has_a_line_per_context() {
    // Covers: REQ-TOOL-0007
    let peer = InProcess::start(Policy::new(None));
    let port = peer.port();
    let mut args = CONTEXTS.to_vec();
    args.extend(["127.0.0.1", &port]);
    let output = probe(&args);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 9, "{stdout}");
    assert_eq!(
        lines[0],
        format!(
            "association 1: accepted, implementation {} ({}), max PDU length 65536",
            Implementation::LIBRARY.class_uid(),
            Implementation::LIBRARY.version_name()
        )
    );
    assert!(
        lines[1].starts_with(&format!(
            "context 1: Verification SOP Class ({}): accepted, ",
            uids::VERIFICATION
        )),
        "{stdout}"
    );
    assert!(
        lines[2].starts_with("context 3: CT Image Storage (") && lines[2].contains(": accepted, "),
        "{stdout}"
    );
    assert!(
        lines[3].ends_with("): rejected: transfer-syntaxes-not-supported"),
        "{stdout}"
    );
    assert_eq!(
        lines[4],
        format!(
            "context 7: MR Image Storage ({}): rejected: user-rejection",
            uids::MR_IMAGE_STORAGE
        )
    );
    assert!(
        lines[5].ends_with("): rejected: abstract-syntax-not-supported"),
        "{stdout}"
    );
    assert_eq!(lines[6], "C-ECHO status 0000H (Success)");
    assert_eq!(lines[7], "released");
    assert_eq!(
        lines[8],
        "2 of 5 presentation contexts accepted, in 1 association"
    );
}

#[test]
fn a_rejected_association_is_a_result_not_a_failure() {
    // Covers: REQ-TOOL-0007
    let peer = InProcess::start(Policy::new(None));
    let output = probe(&[
        "--format",
        "json",
        "--called-ae",
        "OTHER",
        "--context",
        "CTImageStorage",
        "127.0.0.1",
        &peer.port(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "completed");
    assert_eq!(report["called_ae"], "OTHER");
    assert_eq!(
        report["echo"],
        serde_json::json!({"result": "not-accepted"})
    );
    let association = &report["associations"][0];
    assert_eq!(association["result"], "rejected");
    assert_eq!(
        association["rejection"],
        serde_json::json!({
            "result": "rejected-permanent",
            "source": "service-user",
            "reason": "called-AE-title-not-recognized",
        })
    );
    for absent in ["message", "implementation", "max_pdu_length", "abort"] {
        assert!(association.get(absent).is_none(), "{absent}: {association}");
    }
    let contexts = all_contexts(&report);
    assert_eq!(contexts.len(), 2);
    for context in contexts {
        assert_eq!(context["result"], "not-negotiated", "{context}");
        assert!(context.get("transfer_syntax").is_none(), "{context}");
    }

    let output = probe(&["--called-ae", "OTHER", "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        text(&output.stdout),
        format!(
            "association 1: rejected: rejected-permanent by the service-user: \
             called-AE-title-not-recognized\n\
             context 1: Verification SOP Class ({}): not-negotiated\n\
             C-ECHO not sent: no association accepted the Verification SOP Class with us as \
             its SCU\n\
             0 of 1 presentation contexts accepted, in 1 association\n",
            uids::VERIFICATION
        )
    );
}

#[test]
fn more_than_128_contexts_go_to_several_associations_in_one_report() {
    // Covers: REQ-TOOL-0007
    let policy = Policy::new(None);
    let peer = InProcess::start(policy.clone());
    let storage = storage_sop_classes();
    assert!(storage.len() > 128, "{}", storage.len());
    let output = probe(&["--format", "json", "--storage", "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "completed");
    assert_eq!(report["echo"]["status"], 0);
    let associations = report["associations"].as_array().expect("associations");
    // Verification first, then every Storage SOP Class.
    let total = storage.len() + 1;
    assert_eq!(associations.len(), total.div_ceil(128));
    let contexts = all_contexts(&report);
    assert_eq!(contexts.len(), total);
    let proposed: Vec<&str> = contexts
        .iter()
        .map(|context| context["abstract_syntax"].as_str().expect("a UID"))
        .collect();
    assert_eq!(proposed[0], uids::VERIFICATION);
    assert_eq!(proposed[1..], storage[..]);
    for association in associations {
        assert_eq!(association["result"], "accepted", "{association}");
        let ids: Vec<u64> = association["contexts"]
            .as_array()
            .expect("contexts")
            .iter()
            .map(|context| context["id"].as_u64().expect("an ID"))
            .collect();
        let expected: Vec<u64> = (1..=255).step_by(2).take(ids.len()).collect();
        assert_eq!(ids, expected);
    }
    let accepted: Vec<&str> = contexts
        .iter()
        .filter(|context| context["result"] == "accepted")
        .map(|context| context["abstract_syntax"].as_str().expect("a UID"))
        .collect();
    assert_eq!(
        accepted,
        [
            uids::VERIFICATION,
            uids::CT_IMAGE_STORAGE,
            uids::MR_IMAGE_STORAGE
        ]
        .into_iter()
        .filter(|uid| *uid != uids::MR_IMAGE_STORAGE)
        .collect::<Vec<_>>()
    );
    let requests = policy.requests();
    assert_eq!(requests.len(), associations.len());
    assert!(requests.iter().all(|request| request.contexts.len() <= 128));

    // A contexts file of 129 lines, with a comment and a blank line, in the order given.
    let mut lines = vec!["# every one of them".to_owned(), String::new()];
    lines.extend(
        storage
            .iter()
            .take(129)
            .map(|uid| format!("{uid}:ExplicitVRLittleEndian")),
    );
    let file = TempFile::new("contexts.txt", &lines.join("\n"));
    let output = probe(&[
        "--format",
        "json",
        "--no-echo",
        "--contexts-file",
        file.path(),
        "127.0.0.1",
        &peer.port(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert!(report.get("echo").is_none(), "{report}");
    assert_eq!(report["associations"].as_array().map(Vec::len), Some(2));
    let contexts = all_contexts(&report);
    assert_eq!(contexts.len(), 129);
    assert_eq!(contexts[128]["id"], 1);
    assert_eq!(contexts[0]["abstract_syntax"], storage[0]);
}

#[test]
fn the_associations_after_a_rejected_one_are_still_tried() {
    // Covers: REQ-TOOL-0007
    let peer = InProcess::start(Policy::new(Some(1)));
    let output = probe(&["--format", "json", "--storage", "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "completed");
    // Verification was proposed on the first association only.
    assert_eq!(
        report["echo"],
        serde_json::json!({"result": "not-accepted"})
    );
    let associations = report["associations"].as_array().expect("associations");
    assert_eq!(associations[0]["result"], "rejected");
    assert_eq!(
        associations[0]["rejection"],
        serde_json::json!({
            "result": "rejected-transient",
            "source": "service-provider-presentation",
            "reason": "local-limit-exceeded",
        })
    );
    assert_eq!(associations[1]["result"], "accepted");
}

/// The options of the negotiation items of the tests, with the passcode in `passcode`.
fn negotiation_options(passcode: &str) -> Vec<String> {
    [
        "--max-pdu",
        "32768",
        "--context",
        "CTImageStorage:ExplicitVRLittleEndian",
        "--context",
        "MRImageStorage",
        "--role",
        "CTImageStorage:both",
        "--role",
        &format!("{}:scp", uids::MR_IMAGE_STORAGE),
        "--async",
        "4:2",
        "--extended",
        "CTImageStorage:0A0b",
        "--common-extended",
        &format!(
            "CTImageStorage:Storage:{}",
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE
        ),
        "--user",
        "alice",
        "--passcode-file",
        passcode,
        "--positive-response",
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Runs `dcmkit probe` with the negotiation options, in `format`, against `port`.
fn probe_negotiation(format: &str, port: &str) -> Output {
    let passcode = TempFile::new(&format!("passcode-{format}.txt"), &format!("{PASSCODE}\n"));
    let mut args = vec!["--format".to_owned(), format.to_owned()];
    args.extend(negotiation_options(passcode.path()));
    args.extend(["127.0.0.1".to_owned(), port.to_owned()]);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = probe(&args);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!text(&output.stdout).contains(PASSCODE), "{output:?}");
    assert!(!text(&output.stderr).contains(PASSCODE), "{output:?}");
    output
}

#[test]
fn the_negotiation_items_reach_the_peer() {
    // Covers: REQ-TOOL-0007
    let policy = Policy::new(None);
    let peer = InProcess::start(policy.clone());
    probe_negotiation("json", &peer.port());
    let requests = policy.requests();
    let [request] = requests.as_slice() else {
        panic!("one request: {requests:?}");
    };
    let ct = Name::from(uid(uids::CT_IMAGE_STORAGE));
    let mr = Name::from(uid(uids::MR_IMAGE_STORAGE));
    let user = &request.user_information;
    assert_eq!(user.maximum_length, NonZeroU32::new(32768));
    assert_eq!(
        user.implementation.class_uid,
        Name::from(Implementation::LIBRARY.class_uid())
    );
    assert_eq!(
        user.asynchronous_operations,
        Some(AsynchronousOperations {
            invoked: 4,
            performed: 2
        })
    );
    let roles: Vec<(&Name, Roles)> = user
        .roles
        .iter()
        .map(|selection| (&selection.sop_class, selection.roles))
        .collect();
    assert_eq!(roles, [(&ct, Roles::BOTH), (&mr, Roles::SCP)]);
    let [extended] = user.extended.as_slice() else {
        panic!("one extended negotiation");
    };
    assert_eq!(
        (&extended.sop_class, &extended.information[..]),
        (&ct, &[0x0A, 0x0B][..])
    );
    let [common] = user.common_extended.as_slice() else {
        panic!("one common extended negotiation");
    };
    assert_eq!(common.sop_class, ct);
    assert_eq!(common.service_class, Name::from(uid(uids::STORAGE)));
    assert_eq!(
        common.related_general_sop_classes,
        [Name::from(uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE))]
    );
    let identity = user.user_identity.as_ref().expect("a user identity");
    assert!(identity.positive_response_requested);
    assert_eq!(
        identity.credentials,
        Credentials::UsernameAndPasscode {
            username: b"alice".to_vec(),
            passcode: PASSCODE.as_bytes().to_vec(),
        }
    );
}

#[test]
fn the_answers_to_the_negotiation_items_are_reported() {
    // Covers: REQ-TOOL-0007
    let peer = InProcess::start(Policy::new(None));
    let port = peer.port();
    let report = json(&probe_negotiation("json", &port));
    let association = &report["associations"][0];
    assert_eq!(association["result"], "accepted");
    assert_eq!(association["max_pdu_length"], SCP_MAXIMUM_LENGTH);
    // The acceptor allows one operation at a time.
    assert_eq!(
        association["asynchronous_operations"],
        serde_json::json!({"invoked": 1, "performed": 1})
    );
    // Roles are answered for CT, whose context is accepted, not for MR.
    assert_eq!(
        association["roles"],
        serde_json::json!([{"sop_class": uids::CT_IMAGE_STORAGE, "scu": true, "scp": true}])
    );
    assert_eq!(
        association["extended"],
        serde_json::json!([{"sop_class": uids::CT_IMAGE_STORAGE, "information": "0a0b"}])
    );
    assert_eq!(
        association["user_identity"],
        serde_json::json!({"server_response": true})
    );

    // The same as text.
    let output = probe_negotiation("text", &port);
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = text(&output.stdout);
    for line in [
        "  asynchronous operations: 1 invoked, 1 performed\n".to_owned(),
        format!(
            "  role CT Image Storage ({}): SCU and SCP\n",
            uids::CT_IMAGE_STORAGE
        ),
        format!(
            "  role MR Image Storage ({}): not answered (SCU)\n",
            uids::MR_IMAGE_STORAGE
        ),
        format!(
            "  extended negotiation CT Image Storage ({}): 0a0b\n",
            uids::CT_IMAGE_STORAGE
        ),
        "  user identity: server response received\n".to_owned(),
    ] {
        assert!(stdout.contains(&line), "{line}: {stdout}");
    }
}

#[test]
fn a_token_from_a_file_is_sent_and_never_printed() {
    // Covers: REQ-TOOL-0007
    let policy = Policy::new(None);
    let peer = InProcess::start(policy.clone());
    let token = TempFile::new("token.jwt", &format!("{TOKEN}\r\n"));
    for format in ["text", "json"] {
        let output = probe(&[
            "--format",
            format,
            "--jwt-file",
            token.path(),
            "--each-transfer-syntax",
            "127.0.0.1",
            &peer.port(),
        ]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(!text(&output.stdout).contains(TOKEN), "{output:?}");
        assert!(!text(&output.stderr).contains(TOKEN), "{output:?}");
        if format == "json" {
            let report = json(&output);
            let association = &report["associations"][0];
            assert_eq!(
                association["user_identity"],
                serde_json::json!({"server_response": false})
            );
            // Verification in one context for each transfer syntax.
            let contexts = all_contexts(&report);
            assert_eq!(contexts.len(), 2);
            assert_eq!(
                contexts[1]["transfer_syntaxes"],
                serde_json::json!([uids::EXPLICIT_VR_LITTLE_ENDIAN])
            );
            assert_eq!(contexts[1]["result"], "accepted");
        }
    }
    let requests = policy.requests();
    let identity = requests[0]
        .user_information
        .user_identity
        .as_ref()
        .expect("a user identity");
    // The line ending at the end of the file is not part of the token.
    assert_eq!(
        identity.credentials,
        Credentials::JsonWebToken(TOKEN.as_bytes().to_vec())
    );
    assert!(!identity.positive_response_requested);

    // A SAML assertion is sent byte for byte, its line ending included.
    let assertion = format!("<Assertion>{TOKEN}</Assertion>\n");
    let saml = TempFile::new("assertion.xml", &assertion);
    let output = probe(&["--saml-file", saml.path(), "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!text(&output.stdout).contains(TOKEN), "{output:?}");
    assert!(!text(&output.stderr).contains(TOKEN), "{output:?}");
    let requests = policy.requests();
    let identity = requests
        .last()
        .and_then(|request| request.user_information.user_identity.as_ref());
    assert_eq!(
        identity.map(|identity| &identity.credentials),
        Some(&Credentials::SamlAssertion(assertion.into_bytes()))
    );
}

#[test]
fn no_listener_exits_with_5_and_leaves_the_rest_untried() {
    // Covers: REQ-TOOL-0007
    let port = closed_port();
    let output = probe(&["--format", "json", "--storage", "127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "refused");
    // Never reached.
    assert!(report.get("echo").is_none(), "{report}");
    let associations = report["associations"].as_array().expect("associations");
    assert!(associations.len() > 1);
    assert_eq!(associations[0]["result"], "refused");
    assert!(
        associations[0]["message"]
            .as_str()
            .expect("a message")
            .starts_with(&format!("cannot connect to 127.0.0.1:{port}: ")),
        "{report}"
    );
    for association in &associations[1..] {
        assert_eq!(association["result"], "not-tried", "{association}");
        assert!(association.get("message").is_none(), "{association}");
    }
    let contexts = all_contexts(&report);
    assert_eq!(contexts.len(), storage_sop_classes().len() + 1);
    assert!(
        contexts
            .iter()
            .all(|context| context["result"] == "not-negotiated")
    );

    let output = probe(&["127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(
        text(&output.stderr).starts_with(&format!(
            "dcmkit probe: refused: association 1: cannot connect to 127.0.0.1:{port}: "
        )),
        "{output:?}"
    );
    let stdout = text(&output.stdout);
    assert!(stdout.starts_with("association 1: refused\n"), "{stdout}");
}

#[test]
fn an_abort_exits_with_4() {
    // Covers: REQ-TOOL-0007
    let (port, peer) = aborting_peer();
    let output = probe(&["--format", "json", "127.0.0.1", &port]);
    peer.join().expect("the peer");
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "aborted");
    let association = &report["associations"][0];
    assert_eq!(association["result"], "aborted");
    assert_eq!(
        association["abort"],
        serde_json::json!({"source": "service-provider", "reason": "unexpected-PDU"})
    );

    let (port, peer) = aborting_peer();
    let output = probe(&["127.0.0.1", &port]);
    peer.join().expect("the peer");
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(
        text(&output.stderr),
        "dcmkit probe: aborted: association 1: the peer aborted the association by the \
         service-provider: unexpected-PDU\n"
    );
}

#[test]
fn a_peer_that_does_not_answer_times_out_with_6() {
    // Covers: REQ-TOOL-0007
    // The operating system accepts the connection into the backlog; nothing ever answers.
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
    let port = silent.local_addr().expect("an address").port().to_string();
    let output = probe(&[
        "--acse-timeout",
        "0.5",
        "--format",
        "json",
        "127.0.0.1",
        &port,
    ]);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "timeout");
    assert_eq!(report["associations"][0]["result"], "timeout");
    drop(silent);
}

/// Runs `dcmkit probe` with `options`, a host and a port, and checks that it fails with a usage
/// error whose message contains `message`, without the passcode in it.
fn assert_usage_error(options: &[&str], message: &str) {
    let mut args = vec!["probe"];
    args.extend(options);
    if !options.is_empty() {
        args.extend(["localhost", "104"]);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(&args)
        .output()
        .expect("runs dcmkit");
    assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    assert!(output.stdout.is_empty(), "{args:?}");
    let stderr = text(&output.stderr);
    assert!(stderr.contains(message), "{args:?}: {stderr}");
    assert!(stderr.starts_with("dcmkit probe: "), "{args:?}: {stderr}");
    assert!(stderr.contains("usage: dcmkit probe "), "{args:?}");
    assert!(!stderr.contains(PASSCODE), "{args:?}: {stderr}");
}

#[test]
fn bad_contexts_are_usage_errors() {
    // Covers: REQ-TOOL-0007
    let bad_line = TempFile::new(
        "usage-contexts.txt",
        "# comment\n\nCTImageStorage\nNoSuchSop\n",
    );
    let missing = std::env::temp_dir().join("dcmkit-probe-no-such-file");
    let missing = missing.to_str().expect("a Unicode path");
    let cases: [(&[&str], &str); 9] = [
        (&[], "dcmkit probe: needs a host and a port\n"),
        (
            &["--context", "NoSuchStorage"],
            "--context: neither a UID nor a keyword of the registry: \"NoSuchStorage\"",
        ),
        (
            &["--context", "CTImageStorage:"],
            "dcmkit probe: --context: neither a UID nor a keyword",
        ),
        (
            &["--context", "1.2..3"],
            "dcmkit probe: --context: not a UID: \"1.2..3\"",
        ),
        (
            &["--transfer-syntaxes", "ExplicitVRLittleEndian,Nope"],
            "dcmkit probe: --transfer-syntaxes: neither a UID nor a keyword",
        ),
        (
            &["--contexts-file", bad_line.path()],
            "line 4: neither a UID nor a keyword of the registry: \"NoSuchSop\"",
        ),
        (
            &["--contexts-file", missing],
            "dcmkit probe: cannot read --contexts-file ",
        ),
        (
            &["--no-echo"],
            "dcmkit probe: nothing to propose: --no-echo needs a context",
        ),
        (&["--storage=1"], "dcmkit probe: unknown option --storage=1"),
    ];
    for (options, message) in cases {
        assert_usage_error(options, message);
    }
}

#[test]
fn bad_negotiation_items_are_usage_errors() {
    // Covers: REQ-TOOL-0007
    let secret = TempFile::new("usage-secret.txt", PASSCODE);
    let empty = TempFile::new("usage-empty.txt", "\n");
    let missing = std::env::temp_dir().join("dcmkit-probe-no-such-file");
    let missing = missing.to_str().expect("a Unicode path");
    let cases: [(&[&str], &str); 17] = [
        (
            &[
                "--context",
                "CTImageStorage",
                "--extended",
                "CTImageStorage:abc",
            ],
            "dcmkit probe: --extended needs pairs of hexadecimal digits, not \"abc\"",
        ),
        (
            &[
                "--context",
                "CTImageStorage",
                "--extended",
                "CTImageStorage:zz",
            ],
            "dcmkit probe: --extended needs pairs of hexadecimal digits",
        ),
        (
            &["--extended", "CTImageStorage"],
            "dcmkit probe: --extended needs AS:HEX",
        ),
        (
            &["--role", "CTImageStorage:admin"],
            "dcmkit probe: --role needs scu, scp or both",
        ),
        (
            &["--role", "CTImageStorage:scp"],
            "dcmkit probe: --role names ",
        ),
        (
            &[
                "--context",
                "CTImageStorage",
                "--role",
                "CTImageStorage:scp",
                "--role",
                "CTImageStorage:scu",
            ],
            "dcmkit probe: --role is given twice for ",
        ),
        (
            &["--async", "1"],
            "dcmkit probe: --async needs INVOKED:PERFORMED",
        ),
        (
            &["--async", "1:65536"],
            "dcmkit probe: --async needs numbers from 0 to 65535",
        ),
        (&["--max-pdu", "0"], "dcmkit probe: --max-pdu 0, no maximum"),
        (
            &["--max-pdu", "4294967296"],
            "dcmkit probe: --max-pdu needs a number from 1 to 4294967295",
        ),
        (
            &["--user", "a", "--jwt-file", secret.path()],
            "dcmkit probe: one user identity only: --user and --jwt-file cannot go together",
        ),
        (
            &[
                "--saml-file",
                secret.path(),
                "--kerberos-file",
                secret.path(),
            ],
            "dcmkit probe: one user identity only: --saml-file and --kerberos-file",
        ),
        (
            &["--passcode-file", secret.path()],
            "dcmkit probe: --passcode-file needs --user",
        ),
        (
            &["--positive-response"],
            "dcmkit probe: --positive-response needs a user identity",
        ),
        (
            &["--jwt-file", missing],
            "dcmkit probe: cannot read --jwt-file ",
        ),
        (
            &["--user", "a", "--passcode-file", empty.path()],
            "is empty",
        ),
        (&["--user", ""], "dcmkit probe: --user needs a user name"),
    ];
    for (options, message) in cases {
        assert_usage_error(options, message);
    }
}

#[test]
fn help_is_printed_on_stdout() {
    let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(["help", "probe"])
        .output()
        .expect("runs dcmkit");
    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.starts_with("usage: dcmkit probe "), "{stdout}");
    assert!(stdout.contains("Exit status: 0 "), "{stdout}");
}

#[test]
fn a_failure_part_way_leaves_the_rest_untried_and_keeps_what_came_before() {
    // Covers: REQ-TOOL-0007
    // Verification and every Storage SOP Class, one context for each transfer syntax: more than
    // three associations.
    let (port, peer) = raw_peer(vec![REJECT_PDU, ABORT_PDU]);
    let output = probe(&[
        "--format",
        "json",
        "--storage",
        "--each-transfer-syntax",
        "127.0.0.1",
        &port,
    ]);
    peer.join().expect("the peer");
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "aborted");
    // Verification was proposed on the first association, which was rejected; the probe
    // stopped after the second, so Verification was answered: not accepted.
    assert_eq!(
        report["echo"],
        serde_json::json!({"result": "not-accepted"})
    );
    let associations = report["associations"].as_array().expect("associations");
    assert!(associations.len() >= 3, "{}", associations.len());
    let results: Vec<&str> = associations
        .iter()
        .map(|association| association["result"].as_str().expect("a result"))
        .collect();
    assert_eq!(results[..3], ["rejected", "aborted", "not-tried"]);
    assert!(results[3..].iter().all(|result| *result == "not-tried"));
    assert_eq!(
        associations[0]["rejection"],
        serde_json::json!({
            "result": "rejected-permanent",
            "source": "service-user",
            "reason": "no-reason-given",
        })
    );
    assert_eq!(
        associations[1]["abort"],
        serde_json::json!({"source": "service-provider", "reason": "unexpected-PDU"})
    );
    assert!(associations[1]["message"].is_string(), "{report}");
    let contexts = all_contexts(&report);
    assert_eq!(contexts.len(), 2 * (storage_sop_classes().len() + 1));
    assert!(
        contexts
            .iter()
            .all(|context| context["result"] == "not-negotiated")
    );
}

#[test]
fn a_release_never_answered_times_out_and_keeps_the_acceptance() {
    // Covers: REQ-TOOL-0007
    let scp = Scp::new(Implementation::LIBRARY);
    let peer = InProcess::start(Answering(scp, Reply::SilentAfterSuccess));
    // The ACSE timeout bounds the establishment too: long enough for a loaded runner, short
    // against the silent peer's patience.
    let args = ["--acse-timeout", "5", "127.0.0.1", &peer.port()];
    let mut json_args = vec!["--format", "json"];
    json_args.extend(args);
    let output = probe(&json_args);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "timeout");
    assert_eq!(report["echo"], serde_json::json!({"status": 0}));
    let association = &report["associations"][0];
    assert_eq!(association["result"], "timeout");
    assert!(
        association["message"]
            .as_str()
            .expect("a message")
            .starts_with("release: "),
        "{report}"
    );
    assert_eq!(
        association["implementation"]["class_uid"],
        Implementation::LIBRARY.class_uid().as_str()
    );
    assert!(association["max_pdu_length"].is_u64(), "{report}");
    assert_eq!(association["contexts"][0]["result"], "accepted");

    let output = probe(&args);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.starts_with("association 1: accepted, then timed out, implementation "),
        "{stdout}"
    );
    assert!(!stdout.contains("released"), "{stdout}");
    assert!(
        text(&output.stderr).starts_with("dcmkit probe: timed out: association 1: release: "),
        "{output:?}"
    );
}

#[test]
fn the_c_echo_goes_on_the_first_association_that_accepts_verification() {
    // Covers: REQ-TOOL-0007
    let peer = InProcess::start(Policy::new(None));
    // Given last, Verification is in the second association; the first is accepted without it.
    let args = [
        "--storage",
        "--context",
        "Verification",
        "127.0.0.1",
        &peer.port(),
    ];
    let mut json_args = vec!["--format", "json"];
    json_args.extend(args);
    let output = probe(&json_args);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert_eq!(report["echo"], serde_json::json!({"status": 0}));
    let associations = report["associations"].as_array().expect("associations");
    assert_eq!(associations.len(), 2);
    assert_eq!(associations[0]["result"], "accepted");
    let last = associations[1]["contexts"]
        .as_array()
        .and_then(|contexts| contexts.last())
        .expect("a context");
    assert_eq!(last["abstract_syntax"], uids::VERIFICATION);
    assert_eq!(last["result"], "accepted");

    let output = probe(&args);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = text(&output.stdout);
    let second = stdout
        .find("association 2: ")
        .expect("a second association");
    let echo = stdout
        .find("C-ECHO status 0000H (Success)")
        .expect("the C-ECHO");
    assert!(second < echo, "{stdout}");
}

#[test]
fn the_c_echo_status_and_error_comment_are_reported() {
    // Covers: REQ-TOOL-0007
    let scp = Scp::new(Implementation::LIBRARY);
    let peer = InProcess::start(Answering(scp, Reply::FailureWithComment));
    let output = probe(&["--format", "json", "127.0.0.1", &peer.port()]);
    // The peer's answer is in the report only.
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "completed");
    assert_eq!(
        report["echo"],
        serde_json::json!({"status": 0x0110, "error_comment": ERROR_COMMENT})
    );
    assert_eq!(report["associations"][0]["result"], "accepted");

    let output = probe(&["127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains(&format!(
            "\nC-ECHO status 0110H (Processing failure), error comment \"{ERROR_COMMENT}\"\n\
             released\n"
        )),
        "{stdout}"
    );
}

#[test]
fn a_wrong_answer_to_the_c_echo_is_reported_as_failed() {
    // Covers: REQ-TOOL-0007
    let scp = Scp::new(Implementation::LIBRARY);
    let peer = InProcess::start(Answering(scp, Reply::WrongMessageId));
    let output = probe(&["--format", "json", "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "completed");
    assert_eq!(report["echo"]["result"], "failed");
    assert!(
        report["echo"]["message"]
            .as_str()
            .expect("a message")
            .contains("Message ID 2"),
        "{report}"
    );
    assert!(report["echo"].get("status").is_none(), "{report}");
    // The association goes on, and is released.
    assert_eq!(report["associations"][0]["result"], "accepted");
    assert!(
        report["associations"][0].get("message").is_none(),
        "{report}"
    );
}
