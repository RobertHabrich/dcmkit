//! `dcmkit echo` and `dcmkit listen`: an echo against `listen`, and each failure of `echo` with
//! its exit status, against peers in the test process: a Verification SCP whose status the test
//! chooses, an acceptor without the Verification SOP Class, and raw TCP peers that abort or never
//! answer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use dcmkit::dictionary::uids;
use dcmkit::net::association::{Association, Message, Received};
use dcmkit::net::dimse::{CEchoRq, CEchoRsp, Command as Dimse, Status};
use dcmkit::net::negotiation::{Acceptor, Answer, AssociationRequest};
use dcmkit::net::server::{Connection, Handler, Server, ServerOptions, Shutdown};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::Scp;
use dcmkit::services::verification::{EchoHandler, Verification};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};

/// How long a test waits for a line of `listen`, or for it to exit.
const PATIENCE: Duration = Duration::from_secs(20);

/// The timeouts of every `echo` of the tests, so that none hangs.
const TIMEOUTS: [&str; 6] = [
    "--connect-timeout",
    "10",
    "--acse-timeout",
    "10",
    "--dimse-timeout",
    "10",
];

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Runs `dcmkit echo` with the test timeouts first, then `args`.
fn echo(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("echo")
        .args(TIMEOUTS)
        .args(args)
        .output()
        .expect("runs dcmkit echo")
}

/// The JSON object `echo --format json` printed.
fn json(output: &Output) -> Value {
    let stdout = text(&output.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout}"))
}

/// A running `dcmkit listen`, killed when dropped, and its lines of stdout as they come.
struct Listen {
    child: Child,
    lines: mpsc::Receiver<String>,
    port: u16,
}

impl Listen {
    /// Starts `dcmkit listen --bind 127.0.0.1 <args> 0`, and reads the port from its first line.
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .args(["listen", "--bind", "127.0.0.1"])
            .args(args)
            .arg("0")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("runs dcmkit listen");
        let stdout = child.stdout.take().expect("stdout is piped");
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut listen = Self {
            child,
            lines,
            port: 0,
        };
        let first = listen.line();
        let address = if args.contains(&"json") {
            let event: Value = serde_json::from_str(&first).expect("JSON");
            assert_eq!(event["event"], "listening", "{first}");
            event["address"].as_str().expect("address").to_owned()
        } else {
            let rest = first.strip_prefix("listening on ").expect(&first);
            rest.split(' ').next().expect("address").to_owned()
        };
        listen.port = address
            .rsplit(':')
            .next()
            .and_then(|port| port.parse().ok())
            .expect(&first);
        listen
    }

    /// The next line it prints.
    fn line(&self) -> String {
        self.lines
            .recv_timeout(PATIENCE)
            .expect("a line from dcmkit listen")
    }

    fn port(&self) -> String {
        self.port.to_string()
    }
}

impl Drop for Listen {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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

/// Answers every C-ECHO with Refused: SOP Class not supported, 0122H.
struct Refusing;

impl EchoHandler for Refusing {
    async fn echo(&self, _: &Connection, _: &CEchoRq) -> Status {
        Status::SOP_CLASS_NOT_SUPPORTED
    }
}

/// Answers every C-ECHO with Success, two seconds late.
struct Slow;

impl EchoHandler for Slow {
    async fn echo(&self, _: &Connection, _: &CEchoRq) -> Status {
        tokio::time::sleep(Duration::from_secs(2)).await;
        Status::SUCCESS
    }
}

/// How a [`Misbehaving`] peer answers the first message.
#[derive(Clone, Copy)]
enum Misbehavior {
    /// Not at all: the handler returns, and the server releases the association.
    Release,
    /// With a C-ECHO-RSP to another Message ID.
    WrongMessageId,
    /// With Success, and then it reads nothing more, so that a release is never answered.
    Silent,
}

/// A Verification SCP that misbehaves on the first message of each association.
struct Misbehaving(Scp, Misbehavior);

impl Handler for Misbehaving {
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
            Misbehavior::Release => return,
            Misbehavior::WrongMessageId => {
                response.message_id_being_responded_to = request.message_id.wrapping_add(1);
            }
            Misbehavior::Silent => {}
        }
        if association
            .send(context_id, &response.into(), None::<&[u8]>)
            .await
            .is_err()
        {
            return;
        }
        match self.1 {
            Misbehavior::Silent => tokio::time::sleep(PATIENCE).await,
            _ => {
                let _ = association.receive().await;
            }
        }
    }
}

/// Accepts every association, without any of its presentation contexts, and waits for its end.
struct NoContexts(Acceptor);

impl Handler for NoContexts {
    async fn answer(&self, _: &Connection, request: &AssociationRequest) -> Answer {
        self.0.answer(request)
    }

    async fn serve<S>(&self, _: &Connection, association: &mut Association<S>, _: &Shutdown)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        // The release of the requestor, which ends the association.
        let _ = association.receive().await;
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

/// A raw peer that reads the A-ASSOCIATE-RQ PDU and answers it with an A-ABORT PDU of the
/// service-provider, reason unexpected-PDU (PS3.8 §9.3.8).
fn aborting_peer() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
    let port = listener
        .local_addr()
        .expect("an address")
        .port()
        .to_string();
    let peer = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a connection");
        stream.set_read_timeout(Some(PATIENCE)).expect("a timeout");
        let mut header = [0; 6];
        stream.read_exact(&mut header).expect("a PDU header");
        assert_eq!(header[0], 0x01, "an A-ASSOCIATE-RQ PDU");
        let length = u32::from_be_bytes([header[2], header[3], header[4], header[5]]);
        let mut body = vec![0; usize::try_from(length).expect("fits")];
        stream.read_exact(&mut body).expect("the PDU");
        stream
            .write_all(&[0x07, 0, 0, 0, 0, 4, 0, 0, 2, 2])
            .expect("writes the A-ABORT PDU");
        // Until the requestor closes the connection, so that the abort is read before a reset.
        let _ = stream.read_to_end(&mut Vec::new());
    });
    (port, peer)
}

#[test]
fn echo_against_listen_prints_the_contexts_the_status_and_the_release() {
    // Covers: REQ-TOOL-0005
    let listen = Listen::start(&[]);
    let output = echo(&["--ae-title", "ECHOSCU", "127.0.0.1", &listen.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = text(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    let context = format!(
        "context 1: Verification SOP Class ({}): accepted, ",
        uids::VERIFICATION
    );
    assert!(lines[0].starts_with(&context), "{stdout}");
    // Implicit VR Little Endian, the first one proposed, which the SCP prefers.
    let implicit = format!("({})", uids::IMPLICIT_VR_LITTLE_ENDIAN);
    assert!(lines[0].ends_with(&implicit), "{stdout}");
    assert_eq!(lines[1], "C-ECHO status 0000H (Success)");
    assert_eq!(lines[2], "released");

    let opened = listen.line();
    assert!(opened.starts_with("[1] 127.0.0.1:"), "{opened}");
    assert!(opened.ends_with(" opened: ECHOSCU -> ANY-SCP"), "{opened}");
    assert_eq!(listen.line(), "[1] C-ECHO: Success");
    assert_eq!(listen.line(), "[1] ended: released by the peer");
}

#[test]
fn echo_and_listen_print_json() {
    // Covers: REQ-TOOL-0005
    let listen = Listen::start(&["--format", "json", "--ae-title", "SCP"]);
    let port = listen.port();
    let output = echo(&[
        "--format",
        "json",
        "--called-ae",
        "SCP",
        "--",
        "127.0.0.1",
        &port,
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "success");
    assert_eq!(report["peer"], format!("127.0.0.1:{port}"));
    assert_eq!(report["ae_title"], "DCMKIT");
    assert_eq!(report["called_ae"], "SCP");
    assert_eq!(report["status"], 0);
    let contexts = report["contexts"].as_array().expect("contexts");
    assert_eq!(contexts.len(), 1);
    assert_eq!(contexts[0]["id"], 1);
    assert_eq!(contexts[0]["abstract_syntax"], uids::VERIFICATION);
    assert_eq!(contexts[0]["result"], "accepted");
    let transfer_syntax = contexts[0]["transfer_syntax"].as_str().expect("a UID");
    assert!(
        [
            uids::IMPLICIT_VR_LITTLE_ENDIAN,
            uids::EXPLICIT_VR_LITTLE_ENDIAN
        ]
        .contains(&transfer_syntax),
        "{transfer_syntax}"
    );
    for absent in ["error_comment", "rejection", "abort", "message"] {
        assert!(report.get(absent).is_none(), "{absent}: {report}");
    }

    let events: Vec<Value> = (0..3)
        .map(|_| serde_json::from_str(&listen.line()).expect("JSON"))
        .collect();
    assert_eq!(events[0]["event"], "opened");
    assert_eq!(events[0]["connection"], 1);
    assert_eq!(events[0]["calling_ae"], "DCMKIT");
    assert_eq!(events[0]["called_ae"], "SCP");
    assert!(
        events[0]["peer"]
            .as_str()
            .expect("peer")
            .starts_with("127.0.0.1:")
    );
    assert_eq!(events[1]["event"], "echo");
    assert_eq!(events[1]["connection"], 1);
    assert_eq!(events[1]["message_id"], 1);
    assert_eq!(events[1]["status"], 0);
    assert_eq!(events[2]["event"], "ended");
    assert_eq!(events[2]["reason"], "peer_released");
}

#[test]
fn a_rejected_association_exits_with_3() {
    // Covers: REQ-TOOL-0005
    let listen = Listen::start(&["--require-called-ae", "--ae-title", "SCP"]);
    let output = echo(&["--called-ae", "OTHER", "127.0.0.1", &listen.port()]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(
        text(&output.stderr),
        "dcmkit echo: rejected: rejected-permanent by the service-user: \
         called-AE-title-not-recognized\n"
    );
    let rejected = listen.line();
    assert!(
        rejected.ends_with(
            " rejected: rejected-permanent by the service-user: called-AE-title-not-recognized"
        ),
        "{rejected}"
    );

    let output = echo(&[
        "--format",
        "json",
        "--called-ae",
        "OTHER",
        "127.0.0.1",
        &listen.port(),
    ]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "rejected");
    assert_eq!(report["rejection"]["result"], "rejected-permanent");
    assert_eq!(report["rejection"]["source"], "service-user");
    assert_eq!(
        report["rejection"]["reason"],
        "called-AE-title-not-recognized"
    );
    assert!(report.get("contexts").is_none(), "{report}");

    // The title it requires is answered.
    let output = echo(&["--called-ae", "SCP", "127.0.0.1", &listen.port()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[test]
fn an_association_without_the_verification_sop_class_exits_with_3() {
    // Covers: REQ-TOOL-0005
    let peer = InProcess::start(NoContexts(Acceptor::new(Implementation::LIBRARY)));
    let output = echo(&["127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let stdout = text(&output.stdout);
    assert_eq!(
        stdout,
        format!(
            "context 1: Verification SOP Class ({}): rejected: abstract-syntax-not-supported\n\
             released\n",
            uids::VERIFICATION
        )
    );
    assert!(
        text(&output.stderr).starts_with("dcmkit echo: rejected: no presentation context"),
        "{output:?}"
    );

    let output = echo(&["--format", "json", "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "rejected");
    assert_eq!(
        report["contexts"][0]["result"],
        "abstract-syntax-not-supported"
    );
    assert!(report["contexts"][0].get("transfer_syntax").is_none());
    assert!(report.get("status").is_none(), "{report}");
}

#[test]
fn a_status_other_than_success_exits_with_1() {
    // Covers: REQ-TOOL-0005
    let peer = InProcess::start(
        Scp::new(Implementation::LIBRARY).with_service(Verification::new().with_handler(Refusing)),
    );
    let output = echo(&["127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("\nC-ECHO status 0122H (Refused: SOP Class not supported)\nreleased\n"),
        "{stdout}"
    );
    assert_eq!(
        text(&output.stderr),
        "dcmkit echo: failed: C-ECHO answered with status 0122H (Refused: SOP Class not \
         supported)\n"
    );

    let output = echo(&["--format", "json", "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "failed");
    assert_eq!(report["status"], 0x0122);
    assert!(
        report["message"]
            .as_str()
            .expect("message")
            .contains("0122H")
    );
}

#[test]
fn a_response_to_another_message_id_exits_with_1() {
    // Covers: REQ-TOOL-0005
    let scp = Scp::new(Implementation::LIBRARY);
    let peer = InProcess::start(Misbehaving(scp, Misbehavior::WrongMessageId));
    let output = echo(&["--format", "json", "127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "failed");
    assert!(report.get("status").is_none(), "{report}");
    assert!(
        report["message"]
            .as_str()
            .expect("message")
            .contains("Message ID 2"),
        "{report}"
    );
}

#[test]
fn a_response_too_late_for_the_dimse_timeout_exits_with_6() {
    // Covers: REQ-TOOL-0005
    let peer = InProcess::start(
        Scp::new(Implementation::LIBRARY).with_service(Verification::new().with_handler(Slow)),
    );
    let output = echo(&[
        "--dimse-timeout",
        "0.5",
        "--format",
        "json",
        "127.0.0.1",
        &peer.port(),
    ]);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "timeout");
    assert!(report["contexts"].is_array(), "{report}");
    assert!(
        report["message"]
            .as_str()
            .expect("message")
            .contains("idle timeout"),
        "{report}"
    );
}

#[test]
fn a_release_in_place_of_the_response_exits_with_4() {
    // Covers: REQ-TOOL-0005
    let scp = Scp::new(Implementation::LIBRARY);
    let peer = InProcess::start(Misbehaving(scp, Misbehavior::Release));
    let output = echo(&["127.0.0.1", &peer.port()]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert_eq!(
        text(&output.stderr),
        "dcmkit echo: aborted: the peer released the association before it responded\n"
    );
}

#[test]
fn a_release_not_answered_after_success_exits_with_6() {
    // Covers: REQ-TOOL-0005
    let scp = Scp::new(Implementation::LIBRARY);
    let peer = InProcess::start(Misbehaving(scp, Misbehavior::Silent));
    // The ACSE timeout bounds the establishment too: long enough for a loaded runner, short
    // against the silent peer's patience.
    let output = echo(&[
        "--acse-timeout",
        "2",
        "--format",
        "json",
        "127.0.0.1",
        &peer.port(),
    ]);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "timeout");
    assert_eq!(report["status"], 0);
    assert!(
        report["message"]
            .as_str()
            .expect("message")
            .starts_with("release: "),
        "{report}"
    );
}

#[test]
fn an_abort_exits_with_4() {
    // Covers: REQ-TOOL-0005
    let (port, peer) = aborting_peer();
    let output = echo(&["127.0.0.1", &port]);
    peer.join().expect("the peer");
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(
        text(&output.stderr),
        "dcmkit echo: aborted: the peer aborted the association by the service-provider: \
         unexpected-PDU\n"
    );

    let (port, peer) = aborting_peer();
    let output = echo(&["--format", "json", "127.0.0.1", &port]);
    peer.join().expect("the peer");
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "aborted");
    assert_eq!(report["abort"]["source"], "service-provider");
    assert_eq!(report["abort"]["reason"], "unexpected-PDU");
}

#[test]
fn a_refused_connection_exits_with_5() {
    // Covers: REQ-TOOL-0005
    let port = closed_port();
    let output = echo(&["--format", "json", "127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let report = json(&output);
    assert_eq!(report["result"], "refused");
    assert_eq!(report["peer"], format!("127.0.0.1:{port}"));
    assert!(
        report["message"]
            .as_str()
            .expect("message")
            .starts_with(&format!("cannot connect to 127.0.0.1:{port}: ")),
        "{report}"
    );

    let output = echo(&["127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    assert!(
        text(&output.stderr).starts_with("dcmkit echo: refused: cannot connect to "),
        "{output:?}"
    );
}

#[test]
fn a_peer_that_does_not_answer_times_out_with_6() {
    // Covers: REQ-TOOL-0005
    // The operating system accepts the connection into the backlog; nothing ever answers.
    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
    let port = silent.local_addr().expect("an address").port().to_string();
    let output = echo(&[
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
    assert!(
        report["message"]
            .as_str()
            .expect("message")
            .contains("ARTIM"),
        "{report}"
    );

    let output = echo(&["--acse-timeout", ".5", "127.0.0.1", &port]);
    assert_eq!(output.status.code(), Some(6), "{output:?}");
    assert!(
        text(&output.stderr).starts_with("dcmkit echo: timed out: "),
        "{output:?}"
    );
    drop(silent);
}

#[test]
fn usage_errors_exit_with_2() {
    // Covers: REQ-TOOL-0005
    for (args, message) in [
        (&["echo"][..], "dcmkit echo: needs a host and a port\n"),
        (
            &["echo", "localhost"],
            "dcmkit echo: needs a host and a port\n",
        ),
        (
            &["echo", "a", "104", "c"],
            "dcmkit echo: needs a host and a port\n",
        ),
        (&["echo", "localhost", "0"], "dcmkit echo: the port must be"),
        (
            &["echo", "localhost", "65536"],
            "dcmkit echo: the port must be",
        ),
        (&["echo", "localhost", "x"], "dcmkit echo: the port must be"),
        (
            &[
                "echo",
                "--ae-title",
                "SEVENTEEN-LETTERS",
                "localhost",
                "104",
            ],
            "dcmkit echo: --ae-title needs an AE title",
        ),
        (
            &["echo", "--called-ae", "  ", "localhost", "104"],
            "dcmkit echo: --called-ae needs an AE title",
        ),
        (
            &["echo", "--called-ae=A\\B", "localhost", "104"],
            "dcmkit echo: --called-ae needs an AE title",
        ),
        (
            &["echo", "--connect-timeout", "0", "localhost", "104"],
            "dcmkit echo: --connect-timeout needs a positive number of seconds",
        ),
        (
            &["echo", "--acse-timeout=-1", "localhost", "104"],
            "dcmkit echo: --acse-timeout needs a positive number of seconds",
        ),
        (
            &["echo", "--dimse-timeout", "inf", "localhost", "104"],
            "dcmkit echo: --dimse-timeout needs a positive number of seconds",
        ),
        (
            &["echo", "--format", "xml", "localhost", "104"],
            "dcmkit echo: unknown format xml",
        ),
        (
            &["echo", "--verbose", "localhost", "104"],
            "dcmkit echo: unknown option --verbose",
        ),
        // A listen option is none of echo's.
        (
            &["echo", "--require-called-ae", "localhost", "104"],
            "dcmkit echo: unknown option --require-called-ae",
        ),
        (&["listen"], "dcmkit listen: needs a port\n"),
        (&["listen", "1", "2"], "dcmkit listen: needs a port\n"),
        (&["listen", "65536"], "dcmkit listen: the port must be"),
        (
            &["listen", "--ae-title", "", "104"],
            "dcmkit listen: --ae-title needs an AE title",
        ),
        (
            &["listen", "--bind", "", "104"],
            "dcmkit listen: --bind needs an address",
        ),
        (
            &["listen", "--acse-timeout", "1e3", "104"],
            "dcmkit listen: --acse-timeout needs a positive number of seconds",
        ),
        // An echo option is none of listen's.
        (
            &["listen", "--called-ae", "SCP", "104"],
            "dcmkit listen: unknown option --called-ae",
        ),
        (
            &["listen", "--connect-timeout", "1", "104"],
            "dcmkit listen: unknown option --connect-timeout",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .args(args)
            .output()
            .expect("runs dcmkit");
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.starts_with(message), "{args:?}: {stderr}");
        assert!(
            stderr.contains(&format!("usage: dcmkit {} ", args[0])),
            "{args:?}"
        );
    }
}

#[test]
fn help_is_printed_on_stdout() {
    for command in ["echo", "listen"] {
        let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .args([command, "--help"])
            .output()
            .expect("runs dcmkit");
        assert_eq!(output.status.code(), Some(0), "{command}");
        let stdout = text(&output.stdout);
        assert!(
            stdout.starts_with(&format!("usage: dcmkit {command} ")),
            "{stdout}"
        );
        assert!(stdout.contains("Exit status: 0 "), "{stdout}");
    }
}

#[test]
fn listen_exits_with_1_when_it_cannot_listen() {
    // Covers: REQ-TOOL-0005
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
    let port = taken.local_addr().expect("an address").port().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(["listen", "--bind", "127.0.0.1", &port])
        .output()
        .expect("runs dcmkit listen");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        text(&output.stderr).starts_with(&format!(
            "dcmkit listen: cannot listen on 127.0.0.1:{port}: "
        )),
        "{output:?}"
    );
    drop(taken);
}

#[cfg(unix)]
#[test]
fn listen_shuts_down_cleanly_on_sigint_and_sigterm() {
    // Covers: REQ-TOOL-0005
    for (format, signal) in [("text", "INT"), ("json", "TERM")] {
        let mut listen = Listen::start(&["--format", format]);
        // An association first, so that the server has served one when it stops.
        let output = echo(&["127.0.0.1", &listen.port()]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        for _ in 0..3 {
            listen.line();
        }
        let status = Command::new("kill")
            .args([&format!("-{signal}"), &listen.child.id().to_string()])
            .status()
            .expect("runs kill");
        assert!(status.success());
        let shutdown = listen.line();
        let name = format!("SIG{signal}");
        if format == "json" {
            let event: Value = serde_json::from_str(&shutdown).expect("JSON");
            assert_eq!(event["event"], "shutdown");
            assert_eq!(event["signal"], name.as_str());
        } else {
            assert_eq!(shutdown, format!("shutting down ({name})"));
        }
        let start = std::time::Instant::now();
        let exit = loop {
            if let Some(exit) = listen.child.try_wait().expect("waits") {
                break exit;
            }
            assert!(start.elapsed() < PATIENCE, "dcmkit listen did not exit");
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(exit.code(), Some(0), "{signal}: {exit:?}");
    }
}

/// An association that stays open and idle against `127.0.0.1:port`, held by a thread of its
/// own, which reports on the channel that it is `connected`; it never answers the server.
#[cfg(unix)]
fn hold_association(port: &str) -> mpsc::Receiver<String> {
    use dcmkit::core::Uid;
    use dcmkit::net::association::AssociationOptions;
    use dcmkit::net::negotiation::{AeTitle, AssociationRequest, ProposedContext};

    let port: u16 = port.parse().expect("a port");
    let (sender, report) = mpsc::channel();
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            let uid = |text: &str| Uid::new(text).expect("a UID");
            let title = |text: &str| text.parse::<AeTitle>().expect("an AE title");
            let contexts = ProposedContext::numbered([(
                uid(uids::VERIFICATION),
                [uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)],
            )])
            .expect("contexts");
            let request = AssociationRequest::new(
                title("DCMKIT"),
                title("HOLDER"),
                Implementation::LIBRARY,
                contexts,
            );
            let options = AssociationOptions::new();
            let _association = Association::connect((Ipv4Addr::LOCALHOST, port), request, &options)
                .await
                .expect("connects");
            let _ = sender.send("connected".to_owned());
            // It reads nothing more: the release the server asks for at the shutdown stays
            // unanswered, and the association open until the server aborts it, which the
            // server's log tells.
            tokio::time::sleep(PATIENCE).await;
        });
    });
    report
}

/// Sends SIGINT to `listen`.
#[cfg(unix)]
fn sigint(listen: &Listen) {
    let status = Command::new("kill")
        .args(["-INT", &listen.child.id().to_string()])
        .status()
        .expect("runs kill");
    assert!(status.success());
}

/// Waits for `listen` to exit; its status and how long it took.
#[cfg(unix)]
fn exit_of(listen: &mut Listen, since: std::time::Instant) -> (Option<i32>, Duration) {
    loop {
        if let Some(exit) = listen.child.try_wait().expect("waits") {
            return (exit.code(), since.elapsed());
        }
        assert!(since.elapsed() < PATIENCE, "dcmkit listen did not exit");
        thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
#[test]
fn a_second_sigint_aborts_the_associations_at_once_and_exits_with_1() {
    // Covers: REQ-TOOL-0005
    for format in ["text", "json"] {
        let mut listen = Listen::start(&["--shutdown-deadline", "60", "--format", format]);
        let held = hold_association(&listen.port());
        assert_eq!(held.recv_timeout(PATIENCE).expect("connected"), "connected");
        // The association is open: its event came.
        let opened = listen.line();
        assert!(opened.contains("opened"), "{opened}");

        let start = std::time::Instant::now();
        sigint(&listen);
        let first = listen.line();
        if format == "json" {
            let event: Value = serde_json::from_str(&first).expect("JSON");
            assert_eq!(event["event"], "shutdown");
        } else {
            assert_eq!(first, "shutting down (SIGINT)");
        }
        // The deadline is far: the association is not aborted, and the process runs on.
        assert!(
            listen
                .lines
                .recv_timeout(Duration::from_millis(500))
                .is_err()
        );
        assert!(listen.child.try_wait().expect("waits").is_none());

        sigint(&listen);
        let second = listen.line();
        if format == "json" {
            let event: Value = serde_json::from_str(&second).expect("JSON");
            assert_eq!(event["event"], "shutdown_at_once");
            assert_eq!(event["signal"], "SIGINT");
        } else {
            assert_eq!(second, "shutting down at once (SIGINT)");
        }
        let ended = listen.line();
        assert!(ended.contains("ended"), "{ended}");
        assert!(
            ended.contains("shut_down") || ended.contains("at the shutdown"),
            "{ended}"
        );
        let (code, took) = exit_of(&mut listen, start);
        assert_eq!(code, Some(1), "{format}");
        assert!(took < Duration::from_secs(30), "{took:?}");
    }
}

#[cfg(unix)]
#[test]
fn the_shutdown_deadline_is_honored() {
    // Covers: REQ-TOOL-0005
    let mut listen = Listen::start(&["--shutdown-deadline", "1"]);
    let held = hold_association(&listen.port());
    assert_eq!(held.recv_timeout(PATIENCE).expect("connected"), "connected");
    let opened = listen.line();
    assert!(opened.contains("opened"), "{opened}");

    let start = std::time::Instant::now();
    sigint(&listen);
    assert_eq!(listen.line(), "shutting down (SIGINT)");
    let ended = listen.line();
    assert!(ended.contains("aborted at the shutdown"), "{ended}");
    let (code, took) = exit_of(&mut listen, start);
    assert_eq!(code, Some(0));
    assert!(took >= Duration::from_millis(900), "{took:?}");
    assert!(took < Duration::from_secs(8), "{took:?}");
}
