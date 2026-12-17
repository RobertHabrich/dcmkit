//! `dcmkit echo` — verify that a peer answers: an association, a C-ECHO, and its release.
//!
//! Usage: `dcmkit echo [--ae-title T] [--called-ae T] [--connect-timeout S] [--acse-timeout S]
//! [--dimse-timeout S] [--format text|json] [--] <host> <port>`. It opens a TCP connection to
//! `<host>` (a name or an address) at `<port>`, requests an association with one presentation
//! context, the Verification SOP Class (PS3.4 Annex A) in Implicit VR Little Endian or Explicit
//! VR Little Endian, sends a C-ECHO request (PS3.7 §9.1.5) on it with
//! `dcmkit_services::verification::echo`, and releases the association (PS3.8 §7.2). Our AE
//! title, the calling one, is `--ae-title` (`DCMKIT` by default), the peer's, the called one,
//! `--called-ae` (`ANY-SCP` by default); each is 1 to 16 characters of printable ASCII without a
//! backslash (PS3.8 §9.3.2).
//!
//! The timeouts are positive decimal numbers of seconds, `0.5` for half a second:
//! `--connect-timeout` (30 by default) for the TCP connection, `--acse-timeout` (30) for each
//! answer to the association request and to its release, the ARTIM timer of the association
//! (`AssociationOptions::artim_timeout`, PS3.8 §9.1.5), and `--dimse-timeout` (60) for the
//! response while the association is established (`AssociationOptions::idle_timeout`).
//!
//! `--format text`, the default, prints a line per proposed presentation context (its ID,
//! abstract syntax, and transfer syntax if accepted or the reason if not, PS3.8 §9.3.3.2), the
//! status of the C-ECHO response with its name (PS3.7 §9.1.5.1.4) and Error Comment, and
//! `released`; it is for people to read, not a stable format to parse. A failure is reported on
//! stderr as `dcmkit echo: <kind>: <detail>`, the kind one of `failed`, `rejected`, `aborted`,
//! `refused` or `timed out`. `--format json` prints one JSON object (RFC 8259) on one line, on
//! failure too, and nothing on stderr: `result` (`success`, `failed`, `rejected`, `aborted`,
//! `refused` or `timeout`), `peer` (`host:port`), `ae_title`, `called_ae`, `contexts` (once the
//! association is established: `id`, `abstract_syntax`, `result` as `accepted`, the reason, or
//! `no-answer` when the acceptance has none for it, and `transfer_syntax` if accepted), `status` (an integer) and `error_comment` (once a response
//! has come), `rejection` (`result`, `source`, `reason` of an A-ASSOCIATE-RJ PDU, PS3.8 §9.3.4),
//! `abort` (`source`, and `reason` but for the service-user, of an A-ABORT PDU, PS3.8 §9.3.8),
//! and `message` (on failure); a key is absent where it does not apply.
//!
//! `--` ends the options: the arguments after it are the host and the port.
//!
//! Output goes through [`crate::out`]; a closed stdout does not change the exit status.
//!
//! Exit status: 0 when the peer answered the C-ECHO with Success (0000H) and the association
//! was released; 1 when it answered with another status, or with a message that is no answer to
//! the request (another command, another Message ID, a faulty one); 2 for a usage error; 3 when
//! the association was rejected (A-ASSOCIATE-RJ), or accepted without the Verification SOP
//! Class; 4 when it was aborted (A-ABORT), the peer broke the protocol, closed the connection or
//! released the association before it answered, or the connection failed; 5 when the
//! connection could not be opened (refused, unreachable, or a host name that does not resolve);
//! 6 when a timeout ran out. A release that fails after a C-ECHO answered with Success gives
//! the status of its failure, 4 or 6.

use std::ffi::OsString;
// Writing to a `String` cannot fail: the results of `write!` are dropped.
use std::fmt::Write as _;
use std::process::ExitCode;
use std::time::Duration;

use dcmkit_core::Uid;
use dcmkit_dictionary::uids;
use dcmkit_net::association::{AssociateError, Association, AssociationError, AssociationOptions};
use dcmkit_net::dimse::{CEchoRsp, Status};
use dcmkit_net::negotiation::{AeTitle, AssociationRequest, ContextResult, Name, ProposedContext};
use dcmkit_net::pdu::{Abort, AssociateRj};
use dcmkit_parser::Implementation;
use dcmkit_services::verification::{self, EchoError};
use tokio::net::TcpStream;

use crate::args;
use crate::json::Object;
use crate::network::{self, Format};
use crate::out::Stdout;

const USAGE: &str = "usage: dcmkit echo [--ae-title T] [--called-ae T] [--connect-timeout S]
                  [--acse-timeout S] [--dimse-timeout S] [--format text|json]
                  [--] <host> <port>

Opens an association with the DICOM application entity at <host> and <port>, proposing the
Verification SOP Class, sends a C-ECHO request (PS3.7 §9.1.5), and releases the association.
It prints the presentation contexts negotiated and the status of the response; the text is for
people to read, not a stable format to parse; for that, `--format json` prints one JSON object.

  --ae-title T         our AE title, the calling one (DCMKIT by default)
  --called-ae T        the peer's AE title, the called one (ANY-SCP by default)
  --connect-timeout S  seconds to wait for the TCP connection (30 by default)
  --acse-timeout S     seconds to wait for the answer to the association request and to its
                       release (30 by default)
  --dimse-timeout S    seconds to wait for the response, while the association is established
                       (60 by default)
  --format text        a line per presentation context, the status, and `released`; a
                       failure on stderr as `dcmkit echo: <kind>: <detail>` (the default)
  --format json        one JSON object on one line, on failure too: result, peer, ae_title,
                       called_ae, contexts, status, error_comment, rejection, abort, message
  -h, --help           print this help
  --                   end of options: what follows are the host and the port

An AE title is 1 to 16 characters of printable ASCII without a backslash; a timeout is a
positive decimal number of seconds, such as 0.5.

Exit status: 0 when the peer answered with Success and the association was released; 1 when it
answered with another status, or not with the response to the request; 2 for a usage error; 3
when the association was rejected, or accepted without the Verification SOP Class; 4 when it was
aborted, the peer broke the protocol or closed the connection, or the connection failed; 5 when
the connection could not be opened (refused, unreachable, or the host not found); 6 when a
timeout ran out.";

/// The called AE title unless `--called-ae` gives another.
const DEFAULT_CALLED_AE: AeTitle = match AeTitle::new("ANY-SCP") {
    Ok(title) => title,
    Err(_) => panic!("not an AE title"),
};

/// The default `--connect-timeout`.
const DEFAULT_CONNECT_TIMEOUT: Duration = AssociationOptions::DEFAULT_CONNECT_TIMEOUT;

/// What the command line asks for.
struct Args {
    host: String,
    port: u16,
    ae_title: AeTitle,
    called_ae: AeTitle,
    connect_timeout: Duration,
    /// The ARTIM and idle timeouts; the connect timeout is `connect_timeout`.
    options: AssociationOptions,
    format: Format,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit echo: {message}\n{USAGE}"))
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut ae_title = network::DEFAULT_AE_TITLE;
    let mut called_ae = DEFAULT_CALLED_AE;
    let mut connect_timeout = DEFAULT_CONNECT_TIMEOUT;
    let mut options = AssociationOptions::new();
    let mut format = Format::Text;
    let mut operands = Vec::new();
    let mut args = args.into_iter();
    let usage = |message: String| usage_error(&message);
    while let Some(arg) = args.next() {
        if args::is_end_of_options(&arg) {
            operands.extend(args::operands_after(&mut args));
            break;
        }
        let Some(option) = arg
            .to_str()
            .filter(|arg| arg.starts_with('-') && arg.len() > 1)
        else {
            operands.push(arg);
            continue;
        };
        if matches!(option, "-h" | "--help") {
            return Err((0, USAGE.to_owned()));
        } else if let Some(value) = network::option_value(option, "--ae-title", &mut args) {
            ae_title = network::parse_ae_title("--ae-title", &value).map_err(usage)?;
        } else if let Some(value) = network::option_value(option, "--called-ae", &mut args) {
            called_ae = network::parse_ae_title("--called-ae", &value).map_err(usage)?;
        } else if let Some(value) = network::option_value(option, "--connect-timeout", &mut args) {
            connect_timeout = network::parse_timeout("--connect-timeout", &value).map_err(usage)?;
        } else if let Some(value) = network::option_value(option, "--acse-timeout", &mut args) {
            let timeout = network::parse_timeout("--acse-timeout", &value).map_err(usage)?;
            options = options.with_artim_timeout(timeout);
        } else if let Some(value) = network::option_value(option, "--dimse-timeout", &mut args) {
            let timeout = network::parse_timeout("--dimse-timeout", &value).map_err(usage)?;
            options = options.with_idle_timeout(Some(timeout));
        } else if let Some(name) = network::option_value(option, "--format", &mut args) {
            format = network::parse_format(&name).map_err(usage)?;
        } else {
            return Err(usage_error(&format!("unknown option {option}")));
        }
    }
    let [host, port] = operands.as_slice() else {
        return Err(usage_error("needs a host and a port"));
    };
    let Some(host) = host.to_str().filter(|host| !host.is_empty()) else {
        return Err(usage_error(&format!(
            "not a host name or address: {}",
            host.to_string_lossy()
        )));
    };
    // An IPv6 address may come in brackets, as in a URL (RFC 3986 §3.2.2).
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
        .to_owned();
    if host.is_empty() {
        return Err(usage_error("not a host name or address: []"));
    }
    let port = network::parse_port(&port.to_string_lossy(), false).map_err(usage)?;
    Ok(Args {
        host,
        port,
        ae_title,
        called_ae,
        connect_timeout,
        options: options.with_connect_timeout(Some(connect_timeout)),
        format,
    })
}

/// How the echo ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Success, and released.
    Success,
    /// Another status, or no answer to the request.
    Failed,
    /// The association was rejected, or accepted without the Verification SOP Class.
    Rejected,
    /// The association was aborted or failed.
    Aborted,
    /// The connection could not be opened.
    Refused,
    /// A timeout ran out.
    Timeout,
}

impl Kind {
    /// The exit status.
    const fn status(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Failed => 1,
            Self::Rejected => 3,
            Self::Aborted => 4,
            Self::Refused => 5,
            Self::Timeout => 6,
        }
    }

    /// `result` in JSON.
    const fn token(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
            Self::Aborted => "aborted",
            Self::Refused => "refused",
            Self::Timeout => "timeout",
        }
    }

    /// The kind in a message on stderr.
    const fn text(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
            Self::Aborted => "aborted",
            Self::Refused => "refused",
            Self::Timeout => "timed out",
        }
    }
}

/// A proposed presentation context and its answer.
struct Context {
    id: u8,
    abstract_syntax: Name,
    /// `None` if the acceptance has no answer for it.
    result: Option<ContextResult>,
}

/// What became of the echo.
struct Report {
    kind: Kind,
    /// The presentation contexts, once the association is established.
    contexts: Option<Vec<Context>>,
    /// The response, if one came.
    response: Option<CEchoRsp>,
    rejection: Option<AssociateRj>,
    abort: Option<Abort>,
    /// What went wrong, unless it is a success.
    message: Option<String>,
    /// Whether the association was released.
    released: bool,
}

impl Report {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            contexts: None,
            response: None,
            rejection: None,
            abort: None,
            message: None,
            released: false,
        }
    }

    /// A failure of `kind`, for `message`.
    fn failure(kind: Kind, message: String) -> Self {
        let mut report = Self::new(kind);
        report.message = Some(message);
        report
    }

    /// The failure of an association that could not be established.
    fn not_established(error: &AssociateError) -> Self {
        let (kind, message) = match error {
            AssociateError::Rejected(rejection) => {
                (Kind::Rejected, network::rejection_text(*rejection))
            }
            AssociateError::Aborted(abort) => (
                Kind::Aborted,
                format!(
                    "the peer aborted the association {}",
                    network::abort_text(*abort)
                ),
            ),
            AssociateError::Timeout(_) => (Kind::Timeout, error.to_string()),
            // The connection is open: what fails now is the association, or the connection
            // under it.
            _ => (Kind::Aborted, error.to_string()),
        };
        let mut report = Self::failure(kind, message);
        match error {
            AssociateError::Rejected(rejection) => report.rejection = Some(*rejection),
            AssociateError::Aborted(abort) => report.abort = Some(*abort),
            _ => {}
        }
        report
    }

    /// Records that the established association failed with `error`, as `what` says.
    fn association_failed(&mut self, what: &str, error: &AssociationError) {
        self.kind = match error {
            AssociationError::Timeout(_) => Kind::Timeout,
            _ => Kind::Aborted,
        };
        self.message = Some(match error {
            AssociationError::Aborted(abort) => {
                self.abort = Some(*abort);
                format!(
                    "{what}: the peer aborted the association {}",
                    network::abort_text(*abort)
                )
            }
            error => format!("{what}: {error}"),
        });
    }

    /// Records the result of the C-ECHO; whether the association goes on, to be released.
    fn record_echo(&mut self, result: Result<CEchoRsp, EchoError>) -> bool {
        match result {
            Ok(response) => {
                if response.status != Status::SUCCESS {
                    self.kind = Kind::Failed;
                    self.message = Some(format!(
                        "C-ECHO answered with status {} ({})",
                        response.status,
                        network::status_name(response.status)
                    ));
                }
                self.response = Some(response);
                true
            }
            Err(error @ EchoError::NotAccepted) => {
                self.kind = Kind::Rejected;
                self.message = Some(error.to_string());
                true
            }
            Err(
                error @ (EchoError::Unexpected(_)
                | EchoError::MessageIdMismatch { .. }
                | EchoError::Malformed(_)),
            ) => {
                self.kind = Kind::Failed;
                self.message = Some(error.to_string());
                true
            }
            // The association is over after the others.
            Err(EchoError::Association(error)) => {
                self.association_failed("C-ECHO", &error);
                false
            }
            Err(EchoError::Aborted(abort)) => {
                self.kind = Kind::Aborted;
                self.abort = Some(abort);
                self.message = Some(format!(
                    "the peer aborted the association {} before it responded",
                    network::abort_text(abort)
                ));
                false
            }
            Err(error) => {
                self.kind = Kind::Aborted;
                self.message = Some(error.to_string());
                false
            }
        }
    }
}

/// The Verification SOP Class, in the two transfer syntaxes proposed for it.
fn proposed_contexts() -> Result<Vec<ProposedContext>, String> {
    let uid = |uid: &str| Uid::new(uid).map_err(|error| format!("{uid}: {error}"));
    let verification = uid(uids::VERIFICATION)?;
    let syntaxes = [
        uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)?,
        uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)?,
    ];
    ProposedContext::numbered([(verification, syntaxes)]).map_err(|error| error.to_string())
}

/// The peer as the operands name it: `host:port`, an IPv6 address in brackets.
fn peer(args: &Args) -> String {
    if args.host.contains(':') {
        format!("[{}]:{}", args.host, args.port)
    } else {
        format!("{}:{}", args.host, args.port)
    }
}

/// The presentation contexts of `association` as proposed, each with its answer.
fn contexts_of<S>(association: &Association<S>) -> Vec<Context> {
    let answers = &association.acceptance().contexts;
    association
        .proposal()
        .contexts
        .iter()
        .map(|proposed| Context {
            id: proposed.id,
            abstract_syntax: proposed.abstract_syntax.clone(),
            result: answers
                .iter()
                .find(|answer| answer.id == proposed.id)
                .map(|answer| answer.result.clone()),
        })
        .collect()
}

/// Connects, requests the association, sends the C-ECHO request, and releases the association.
async fn run(args: &Args) -> Report {
    let contexts = match proposed_contexts() {
        Ok(contexts) => contexts,
        Err(message) => return Report::failure(Kind::Failed, message),
    };
    // The connection is opened here, not by `Association::connect`, so that a connection that
    // cannot be opened is told apart from one that fails afterwards.
    let connect = TcpStream::connect((args.host.as_str(), args.port));
    let stream = match tokio::time::timeout(args.connect_timeout, connect).await {
        Err(_) => {
            return Report::failure(
                Kind::Timeout,
                format!(
                    "connect timeout: no connection to {} within {} s",
                    peer(args),
                    args.connect_timeout.as_secs_f64()
                ),
            );
        }
        Ok(Err(error)) => {
            return Report::failure(
                Kind::Refused,
                format!("cannot connect to {}: {error}", peer(args)),
            );
        }
        Ok(Ok(stream)) => stream,
    };
    // Each PDU goes out at once, as `Association::connect` has it. Without, it goes out a little
    // later.
    let _ = stream.set_nodelay(true);
    let request = AssociationRequest::new(
        args.called_ae,
        args.ae_title,
        Implementation::LIBRARY,
        contexts,
    );
    let mut association = match Association::request(stream, request, &args.options).await {
        Ok(association) => association,
        Err(error) => return Report::not_established(&error),
    };
    let mut report = Report::new(Kind::Success);
    report.contexts = Some(contexts_of(&association));
    let result = verification::echo(&mut association).await;
    if !report.record_echo(result) {
        return report; // the association is over
    }
    match association.release().await {
        Ok(()) => report.released = true,
        // After a success, the release decides.
        Err(error) if report.kind == Kind::Success => report.association_failed("release", &error),
        Err(error) => {
            if let Some(message) = &mut report.message {
                let _ = write!(message, "; release: {error}");
            }
        }
    }
    report
}

/// The report as text: the lines for stdout, and the message for stderr.
fn text(report: &Report) -> (String, Option<String>) {
    let mut out = String::new();
    for context in report.contexts.iter().flatten() {
        let result = match &context.result {
            Some(ContextResult::Accepted(transfer_syntax)) => {
                format!("accepted, {}", network::uid_text(transfer_syntax))
            }
            Some(result) => format!("rejected: {}", network::context_result(result)),
            None => "no-answer".to_owned(),
        };
        let _ = writeln!(
            out,
            "context {}: {}: {result}",
            context.id,
            network::uid_text(&context.abstract_syntax)
        );
    }
    if let Some(response) = &report.response {
        let _ = write!(
            out,
            "C-ECHO status {} ({})",
            response.status,
            network::status_name(response.status)
        );
        if let Some(comment) = &response.detail.error_comment {
            let _ = write!(out, ", error comment {:?}", comment.to_string());
        }
        out.push('\n');
    }
    if report.released {
        out.push_str("released\n");
    }
    let error = report
        .message
        .as_ref()
        .map(|message| format!("dcmkit echo: {}: {message}", report.kind.text()));
    (out, error)
}

/// The report as one JSON object, on one line.
fn json(report: &Report, args: &Args) -> String {
    let mut object = Object::new();
    object
        .string("result", report.kind.token())
        .string("peer", &peer(args))
        .string("ae_title", args.ae_title.as_str())
        .string("called_ae", args.called_ae.as_str());
    if let Some(contexts) = &report.contexts {
        let entries: Vec<String> = contexts
            .iter()
            .map(|context| {
                let mut entry = Object::new();
                entry.number("id", u64::from(context.id));
                entry.string("abstract_syntax", &context.abstract_syntax.to_string());
                match &context.result {
                    Some(ContextResult::Accepted(transfer_syntax)) => {
                        entry.string("result", "accepted");
                        entry.string("transfer_syntax", &transfer_syntax.to_string());
                    }
                    Some(result) => {
                        entry.string("result", &network::context_result(result));
                    }
                    None => {
                        entry.string("result", "no-answer");
                    }
                }
                entry.finish()
            })
            .collect();
        object.raw("contexts", &format!("[{}]", entries.join(",")));
    }
    if let Some(response) = &report.response {
        object.number("status", u64::from(response.status.code()));
        if let Some(comment) = &response.detail.error_comment {
            object.string("error_comment", &comment.to_string());
        }
    }
    if let Some(rejection) = report.rejection {
        object.raw("rejection", &network::rejection_json(rejection));
    }
    if let Some(abort) = report.abort {
        object.raw("abort", &network::abort_json(abort));
    }
    if let Some(message) = &report.message {
        object.string("message", message);
    }
    let mut line = object.finish();
    line.push('\n');
    line
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit echo");
            stdout.write(&format!("{message}\n"));
            return if stdout.failed() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
        Err((status, message)) => {
            eprintln!("{message}");
            return ExitCode::from(status);
        }
    };
    let report = match network::runtime() {
        Ok(runtime) => {
            let report = runtime.block_on(run(&args));
            // Not dropped: dropping the runtime waits for its blocking threads, and a name lookup
            // that `--connect-timeout` gave up on may still hang in one (`getaddrinfo` cannot be
            // cancelled). The process ends soon anyway, and that thread with it.
            runtime.shutdown_background();
            report
        }
        Err(error) => Report::failure(Kind::Failed, format!("cannot start the runtime: {error}")),
    };
    let mut stdout = Stdout::new("dcmkit echo");
    match args.format {
        Format::Text => {
            let (out, error) = text(&report);
            stdout.write(&out);
            if let Some(error) = error {
                eprintln!("{error}");
            }
        }
        Format::Json => stdout.write(&json(&report, &args)),
    }
    let status = report.kind.status();
    if status == 0 && stdout.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::from(status)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::{Kind, parse_args};

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn the_exit_statuses_are_those_documented() {
        let statuses = [
            Kind::Success,
            Kind::Failed,
            Kind::Rejected,
            Kind::Aborted,
            Kind::Refused,
            Kind::Timeout,
        ]
        .map(Kind::status);
        assert_eq!(statuses, [0, 1, 3, 4, 5, 6]);
    }

    #[test]
    fn options_take_their_value_after_a_space_or_an_equals_sign() {
        let args = parse(&[
            "--ae-title=SCU",
            "--called-ae",
            "SCP",
            "--connect-timeout",
            "1.5",
            "--acse-timeout=2",
            "--dimse-timeout",
            "3",
            "--format=json",
            "[::1]",
            "104",
        ])
        .unwrap_or_else(|(_, message)| panic!("{message}"));
        assert_eq!(args.ae_title.as_str(), "SCU");
        assert_eq!(args.called_ae.as_str(), "SCP");
        assert_eq!(args.connect_timeout.as_millis(), 1500);
        assert_eq!(
            args.options.connect_timeout.map(|t| t.as_millis()),
            Some(1500)
        );
        assert_eq!(args.options.artim_timeout.as_secs(), 2);
        assert_eq!(args.options.idle_timeout.map(|t| t.as_secs()), Some(3));
        assert_eq!(args.host, "::1");
        assert_eq!(super::peer(&args), "[::1]:104");
    }

    #[test]
    fn an_empty_host_is_a_usage_error() {
        for host in ["", "[]"] {
            let error = parse(&[host, "104"]).err().expect("refused");
            assert_eq!(error.0, 2, "{host:?}");
            assert!(
                error
                    .1
                    .starts_with("dcmkit echo: not a host name or address: "),
                "{}",
                error.1
            );
        }
    }

    #[test]
    fn the_defaults_are_those_documented() {
        let args =
            parse(&["localhost", "11112"]).unwrap_or_else(|(_, message)| panic!("{message}"));
        assert_eq!(args.ae_title.as_str(), "DCMKIT");
        assert_eq!(args.called_ae.as_str(), "ANY-SCP");
        assert_eq!(args.connect_timeout.as_secs(), 30);
        assert_eq!(args.options.artim_timeout.as_secs(), 30);
        assert_eq!(args.options.idle_timeout.map(|t| t.as_secs()), Some(60));
        assert_eq!(super::peer(&args), "localhost:11112");
    }
}
