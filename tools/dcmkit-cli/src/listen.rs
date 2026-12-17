//! `dcmkit listen` — be the peer that answers: a Verification SCP that answers C-ECHO.
//!
//! Usage: `dcmkit listen [--ae-title T] [--require-called-ae] [--bind ADDR] [--acse-timeout S]
//! [--dimse-timeout S] [--format text|json] [--] <port>`. It listens on `<port>` of `--bind`
//! (`0.0.0.0` by default; port 0 lets the operating system choose one) with the server of
//! `dcmkit_net::server`, accepts associations that propose the Verification SOP Class (PS3.4
//! Annex A) in Implicit VR Little Endian or Explicit VR Little Endian, and answers each C-ECHO
//! request with Success (PS3.7 §9.1.5), refusing any other request, as
//! `dcmkit_services::scp::Scp` does with its defaults. Our AE title is `--ae-title`
//! (`DCMKIT` by default), 1 to 16 characters of printable ASCII without a backslash (PS3.8
//! §9.3.2). It answers to any called AE title, unless `--require-called-ae` is given: then a
//! request that calls another title than ours is rejected as rejected-permanent by the
//! service-user, called-AE-title-not-recognized (PS3.8 §9.3.4).
//!
//! The timeouts are positive decimal numbers of seconds: `--acse-timeout` (30 by default), the
//! ARTIM timer of each association, for the request to come and for the peer to close the
//! connection (PS3.8 §9.1.5), and `--dimse-timeout` (60) for the peer while the association is
//! established (`AssociationOptions::idle_timeout`).
//!
//! It prints a line per event, as it happens: `listening on <address> as <AE title>` first,
//! with the address bound, then for each connection, by its number, `[n] <peer> opened:
//! <calling> -> <called>`, `[n] C-ECHO: Success`, `[n] ended: <how>`, or `[n] <peer> rejected:
//! <why>`, `[n] <peer> connection failed: <why>`, and `accept failed: <why>` for a connection
//! that could not be accepted; and `shutting down (<signal>)` once asked to stop. The text is
//! for people to read, not a stable format to parse; for that, `--format json` prints a JSON
//! object (RFC 8259) per line, JSON Lines, with `event` one of `listening`, `opened`, `echo`,
//! `rejected`, `ended`, `connection_failed`, `accept_failed` and `shutdown`, the connection's
//! `connection` and `peer`, and the event's own fields. An event or a reason that a later
//! version of `dcmkit_net` adds, which this command does not know, is printed as `other` (in
//! text, its `Debug` form; in JSON, `"event":"other"` or `"reason":"other"` with a `message`).
//!
//! Ctrl-C stops it, everywhere; and SIGTERM on Unix, Ctrl-Break and closing the console on
//! Windows. It then stops accepting connections, lets the associations still open end, for at
//! most 10 seconds, after which it aborts them, and exits with status 0, as
//! `dcmkit_net::server::Server::serve` shuts down. Closing the console on Windows gives the
//! process only about 5 seconds before Windows ends it, so associations still open then may not
//! get the 10 seconds.
//!
//! `--` ends the options: the argument after it is the port.
//!
//! Output goes through [`crate::out`]; a closed stdout does not stop the server.
//!
//! Exit status: 0 after a shutdown asked for by a signal; 1 when it cannot listen (the address
//! cannot be bound or resolved, or the signals cannot be handled), or a write to stdout failed
//! otherwise than for a closed pipe; 2 for a usage error.

use std::ffi::OsString;
use std::io;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};

use dcmkit_net::association::{Association, AssociationOptions};
use dcmkit_net::dimse::{CEchoRq, Status};
use dcmkit_net::negotiation::{AeTitle, Answer, AssociationRequest};
use dcmkit_net::server::{
    Connection, EndReason, Handler, RejectReason, Server, ServerEvent, ServerOptions, Shutdown,
};
use dcmkit_parser::Implementation;
use dcmkit_services::scp::Scp;
use dcmkit_services::verification::{EchoHandler, Verification};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::args;
use crate::json::Object;
use crate::network::{self, Format};
use crate::out::Stdout;

const USAGE: &str = "usage: dcmkit listen [--ae-title T] [--require-called-ae] [--bind ADDR]
                    [--acse-timeout S] [--dimse-timeout S] [--format text|json]
                    [--] <port>

Listens on <port> as a Verification SCP: accepts associations that propose the Verification SOP
Class and answers each C-ECHO request with Success (PS3.7 §9.1.5). It prints a line per event,
the first one the address it listens on; the text is for people to read, not a stable format to
parse; for that, `--format json` prints a JSON object per line. Ctrl-C stops it (and SIGTERM on
Unix, Ctrl-Break or closing the console on Windows): the associations still open get 10 seconds
to end (a closed console on Windows gives only about 5 before Windows ends the process).

  --ae-title T         our AE title (DCMKIT by default)
  --require-called-ae  reject a request that calls another AE title than ours; by default any
                       called AE title is answered
  --bind ADDR          the address to listen on (0.0.0.0 by default); port 0 lets the
                       operating system choose a port
  --acse-timeout S     seconds to wait for the association request, and for the peer to close
                       the connection after the association (30 by default)
  --dimse-timeout S    seconds to wait for the peer while the association is established (60
                       by default)
  --format text        a line per event, such as `[1] C-ECHO: Success` (the default)
  --format json        a JSON object per event and line: event (listening, opened, echo,
                       rejected, ended, connection_failed, accept_failed, shutdown),
                       connection, peer, and the event's own fields
  -h, --help           print this help
  --                   end of options: what follows is the port

An AE title is 1 to 16 characters of printable ASCII without a backslash; a timeout is a
positive decimal number of seconds, such as 0.5.

Exit status: 0 after a shutdown by a signal; 1 when it cannot listen on the address, or cannot
handle the signals; 2 for a usage error.";

/// The address listened on unless `--bind` gives another.
const DEFAULT_BIND: &str = "0.0.0.0";

/// What the command line asks for.
struct Args {
    port: u16,
    bind: String,
    ae_title: AeTitle,
    require_called_ae: bool,
    options: AssociationOptions,
    format: Format,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit listen: {message}\n{USAGE}"))
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut ae_title = network::DEFAULT_AE_TITLE;
    let mut require_called_ae = false;
    let mut bind = DEFAULT_BIND.to_owned();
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
        } else if option == "--require-called-ae" {
            require_called_ae = true;
        } else if let Some(value) = network::option_value(option, "--ae-title", &mut args) {
            ae_title = network::parse_ae_title("--ae-title", &value).map_err(usage)?;
        } else if let Some(value) = network::option_value(option, "--bind", &mut args) {
            if value.is_empty() {
                return Err(usage_error("--bind needs an address"));
            }
            bind = value;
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
    let [port] = operands.as_slice() else {
        return Err(usage_error("needs a port"));
    };
    let port = network::parse_port(&port.to_string_lossy(), true).map_err(usage)?;
    // An IPv6 address may come in brackets, as in a URL (RFC 3986 §3.2.2).
    let bind = bind
        .strip_prefix('[')
        .and_then(|bind| bind.strip_suffix(']'))
        .map_or_else(|| bind.clone(), str::to_owned);
    Ok(Args {
        port,
        bind,
        ae_title,
        require_called_ae,
        options,
        format,
    })
}

/// Where the events go: stdout, a line each, shared by the tasks of the server.
struct Log {
    stdout: Mutex<Stdout>,
    format: Format,
}

impl Log {
    /// Writes `text` or `json` as a line, by the format.
    fn line(&self, text: impl FnOnce() -> String, json: impl FnOnce() -> String) {
        let mut line = match self.format {
            Format::Text => text(),
            Format::Json => json(),
        };
        line.push('\n');
        // A panic while the lock was held leaves the output as it was: write on.
        self.stdout
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(&line);
    }

    /// Whether a write to stdout failed otherwise than for a closed pipe.
    fn failed(&self) -> bool {
        self.stdout
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failed()
    }
}

/// A JSON object for an event of connection `id` with `peer`.
fn event_object(event: &str, connection: &Connection) -> Object {
    let mut object = Object::new();
    object
        .string("event", event)
        .number("connection", connection.id)
        .string("peer", &connection.peer.to_string());
    object
}

/// Answers each C-ECHO request with Success, and logs it.
struct Echoes {
    log: Arc<Log>,
}

impl EchoHandler for Echoes {
    async fn echo(&self, connection: &Connection, request: &CEchoRq) -> Status {
        let status = Status::SUCCESS;
        self.log.line(
            || {
                format!(
                    "[{}] C-ECHO: {}",
                    connection.id,
                    network::status_name(status)
                )
            },
            || {
                event_object("echo", connection)
                    .number("message_id", u64::from(request.message_id))
                    .number("status", u64::from(status.code()))
                    .finish()
            },
        );
        status
    }
}

/// The server's handler: the Verification SCP, with its events logged.
struct Listener {
    scp: Scp,
    log: Arc<Log>,
}

impl Handler for Listener {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        self.scp.answer(connection, request).await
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

    fn event(&self, event: &ServerEvent) {
        log_event(&self.log, event);
    }
}

/// Logs a server event.
fn log_event(log: &Log, event: &ServerEvent) {
    match event {
        ServerEvent::Opened {
            connection,
            peer,
            calling_ae_title,
            called_ae_title,
            ..
        } => {
            let connection = Connection::new(*connection, *peer);
            log.line(
                || {
                    format!(
                        "[{}] {peer} opened: {calling_ae_title} -> {called_ae_title}",
                        connection.id
                    )
                },
                || {
                    event_object("opened", &connection)
                        .string("calling_ae", calling_ae_title.as_str())
                        .string("called_ae", called_ae_title.as_str())
                        .finish()
                },
            );
        }
        ServerEvent::Rejected {
            connection,
            peer,
            reason,
            ..
        } => {
            let connection = Connection::new(*connection, *peer);
            let (token, text) = reject_reason(*reason);
            log.line(
                || format!("[{}] {peer} rejected: {text}", connection.id),
                || {
                    let mut object = event_object("rejected", &connection);
                    object.string("reason", token);
                    if let RejectReason::Handler(rejection) = reason {
                        object.raw("rejection", &network::rejection_json(*rejection));
                    }
                    object.string("message", &text).finish()
                },
            );
        }
        ServerEvent::Ended {
            connection,
            peer,
            reason,
            ..
        } => {
            let connection = Connection::new(*connection, *peer);
            let (token, text) = end_reason(reason);
            log.line(
                || format!("[{}] ended: {text}", connection.id),
                || {
                    let mut object = event_object("ended", &connection);
                    object.string("reason", token);
                    if let EndReason::PeerAborted(abort) = reason {
                        object.raw("abort", &network::abort_json(*abort));
                    }
                    object.string("message", &text).finish()
                },
            );
        }
        ServerEvent::ConnectionFailed {
            connection,
            peer,
            error,
            ..
        } => {
            let connection = Connection::new(*connection, *peer);
            log.line(
                || format!("[{}] {peer} connection failed: {error}", connection.id),
                || {
                    event_object("connection_failed", &connection)
                        .string("message", &error.to_string())
                        .finish()
                },
            );
        }
        ServerEvent::AcceptFailed { error, .. } => log.line(
            || format!("accept failed: {error}"),
            || {
                Object::new()
                    .string("event", "accept_failed")
                    .string("message", &error.to_string())
                    .finish()
            },
        ),
        other => log.line(
            || format!("{other:?}"),
            || {
                Object::new()
                    .string("event", "other")
                    .string("message", &format!("{other:?}"))
                    .finish()
            },
        ),
    }
}

/// Why a request was rejected: a token for JSON, and the text.
fn reject_reason(reason: RejectReason) -> (&'static str, String) {
    match reason {
        RejectReason::Handler(rejection) => ("policy", network::rejection_text(rejection)),
        RejectReason::LimitExceeded => (
            "limit_exceeded",
            "too many associations at once (local-limit-exceeded)".to_owned(),
        ),
        RejectReason::Overloaded => (
            "overloaded",
            "too many associations at once, closed unread".to_owned(),
        ),
        RejectReason::NegotiationTimeout => (
            "negotiation_timeout",
            "not answered in time (temporary-congestion)".to_owned(),
        ),
        RejectReason::ShuttingDown => (
            "shutting_down",
            "shutting down (temporary-congestion)".to_owned(),
        ),
        RejectReason::Panicked => ("panicked", "the answer failed".to_owned()),
        _ => ("other", format!("{reason:?}")),
    }
}

/// How an association ended: a token for JSON, and the text.
fn end_reason(reason: &EndReason) -> (&'static str, String) {
    match reason {
        EndReason::Released => ("released", "released".to_owned()),
        EndReason::PeerReleased => ("peer_released", "released by the peer".to_owned()),
        EndReason::PeerAborted(abort) => (
            "peer_aborted",
            format!("aborted by the peer, {}", network::abort_text(*abort)),
        ),
        EndReason::Failed(error) => ("failed", format!("failed: {error}")),
        EndReason::Panicked => ("panicked", "aborted: the handler failed".to_owned()),
        EndReason::ShutDown => ("shut_down", "aborted at the shutdown".to_owned()),
        _ => ("other", format!("{reason:?}")),
    }
}

/// The signals that stop the server, registered before it listens, so that none that comes once
/// it says so is missed.
struct Signals {
    #[cfg(unix)]
    interrupt: tokio::signal::unix::Signal,
    #[cfg(unix)]
    terminate: tokio::signal::unix::Signal,
    #[cfg(windows)]
    interrupt: tokio::signal::windows::CtrlC,
    #[cfg(windows)]
    break_key: tokio::signal::windows::CtrlBreak,
    #[cfg(windows)]
    close: tokio::signal::windows::CtrlClose,
}

impl Signals {
    /// Registers the handlers. Needs the runtime.
    fn new() -> io::Result<Self> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            Ok(Self {
                interrupt: signal(SignalKind::interrupt())?,
                terminate: signal(SignalKind::terminate())?,
            })
        }
        #[cfg(windows)]
        {
            use tokio::signal::windows;
            Ok(Self {
                interrupt: windows::ctrl_c()?,
                break_key: windows::ctrl_break()?,
                close: windows::ctrl_close()?,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(Self {})
        }
    }

    /// Waits for one of the signals, and names it.
    async fn recv(&mut self) -> &'static str {
        #[cfg(unix)]
        {
            tokio::select! {
                _ = self.interrupt.recv() => "SIGINT",
                _ = self.terminate.recv() => "SIGTERM",
            }
        }
        #[cfg(windows)]
        {
            tokio::select! {
                _ = self.interrupt.recv() => "Ctrl-C",
                _ = self.break_key.recv() => "Ctrl-Break",
                _ = self.close.recv() => "console closed",
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = tokio::signal::ctrl_c().await;
            "Ctrl-C"
        }
    }
}

/// Listens and serves until a signal; returns the exit status.
async fn run(args: &Args) -> u8 {
    let mut signals = match Signals::new() {
        Ok(signals) => signals,
        Err(error) => {
            eprintln!("dcmkit listen: cannot handle signals: {error}");
            return 1;
        }
    };
    let options = ServerOptions::new().with_association(args.options);
    let server = match Server::bind((args.bind.as_str(), args.port), options).await {
        Ok(server) => server,
        Err(error) => {
            eprintln!(
                "dcmkit listen: cannot listen on {}: {error}",
                shown_address(&args.bind, args.port)
            );
            return 1;
        }
    };
    let address = match server.local_addr() {
        Ok(address) => address,
        Err(error) => {
            eprintln!("dcmkit listen: cannot tell the address listened on: {error}");
            return 1;
        }
    };
    let log = Arc::new(Log {
        stdout: Mutex::new(Stdout::new("dcmkit listen")),
        format: args.format,
    });
    log.line(
        || format!("listening on {address} as {}", args.ae_title),
        || {
            Object::new()
                .string("event", "listening")
                .string("address", &address.to_string())
                .string("ae_title", args.ae_title.as_str())
                .finish()
        },
    );
    let scp =
        Scp::new(Implementation::LIBRARY).with_service(Verification::new().with_handler(Echoes {
            log: Arc::clone(&log),
        }));
    let scp = if args.require_called_ae {
        scp.with_called_ae_titles([args.ae_title])
    } else {
        scp
    };
    let listener = Listener {
        scp,
        log: Arc::clone(&log),
    };
    let shutdown_log = Arc::clone(&log);
    server
        .serve(listener, async move {
            let signal = signals.recv().await;
            shutdown_log.line(
                || format!("shutting down ({signal})"),
                || {
                    Object::new()
                        .string("event", "shutdown")
                        .string("signal", signal)
                        .finish()
                },
            );
        })
        .await;
    u8::from(log.failed())
}

/// `address` and `port` as one, an IPv6 address in brackets.
fn shown_address(address: &str, port: u16) -> String {
    if address.contains(':') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit listen");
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
    match network::runtime() {
        Ok(runtime) => {
            let status = runtime.block_on(run(&args));
            // Not dropped, which would wait for blocking threads, such as a name lookup of
            // `--bind`: the process ends now.
            runtime.shutdown_background();
            ExitCode::from(status)
        }
        Err(error) => {
            eprintln!("dcmkit listen: cannot start the runtime: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::parse_args;

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn the_defaults_are_those_documented() {
        let args = parse(&["0"]).unwrap_or_else(|(_, message)| panic!("{message}"));
        assert_eq!(args.port, 0);
        assert_eq!(args.bind, "0.0.0.0");
        assert_eq!(args.ae_title.as_str(), "DCMKIT");
        assert!(!args.require_called_ae);
        assert_eq!(args.options.artim_timeout.as_secs(), 30);
        assert_eq!(args.options.idle_timeout.map(|t| t.as_secs()), Some(60));
    }

    #[test]
    fn options_are_read() {
        let args = parse(&[
            "--ae-title=SCP",
            "--require-called-ae",
            "--bind",
            "[::1]",
            "--acse-timeout",
            "0.5",
            "--dimse-timeout=2",
            "--format",
            "json",
            "--",
            "11112",
        ])
        .unwrap_or_else(|(_, message)| panic!("{message}"));
        assert_eq!(args.port, 11112);
        assert_eq!(args.bind, "::1");
        assert_eq!(super::shown_address(&args.bind, args.port), "[::1]:11112");
        assert_eq!(args.ae_title.as_str(), "SCP");
        assert!(args.require_called_ae);
        assert_eq!(args.options.artim_timeout.as_millis(), 500);
        assert_eq!(args.options.idle_timeout.map(|t| t.as_secs()), Some(2));
    }
}
