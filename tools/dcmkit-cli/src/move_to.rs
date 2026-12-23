//! `dcmkit move` — have a peer send the instances a query selects to an application entity by
//! C-MOVE, as a Query/Retrieve SCU of the Patient Root or Study Root Information Model (PS3.4
//! §C.4.2, §C.6.1, §C.6.2).
//!
//! Usage: `dcmkit move --destination T [--model study|patient] [--level L] [-k KEY[=VALUE]]...
//! [--ae-title T] [--called-ae T] [--priority low|medium|high] [--connect-timeout S]
//! [--acse-timeout S] [--dimse-timeout S] [--format text|json] [--] <host> <port>`. It requests
//! an association with the application entity at `<host>` and `<port>`, proposing the MOVE SOP
//! Class of the model (the Study Root one by default) in Explicit VR Little Endian and Implicit
//! VR Little Endian, sends a C-MOVE request with `dcmkit::services::query_retrieve::move_to_with`
//! whose Move Destination (0000,0600) is `--destination`, the AE title of a Storage SCP the peer
//! knows, prints the progress of each Pending response, then the final status and the numbers of
//! sub-operations, and releases the association. The instances go to the destination, over
//! associations of the peer's own: to receive them here, run `dcmkit listen --output-dir` under
//! an AE title the peer knows, or use `dcmkit get`.
//!
//! The query is selected as for `find` ([`crate::query_retrieve`]), but it names what is moved
//! by Unique Keys alone (PS3.4 §C.4.2.1.4.1, §C.4.2.2.1): that of the level, with one value, or
//! at the STUDY, SERIES and IMAGE levels a list of UIDs, and those of the levels above it, with
//! one value each. Any other key, or a value that names no entity, such as a wild card, is a
//! usage error, and nothing is added to the query.
//!
//! The options of the association are those of `store`, but for `--dimse-timeout`, which has no
//! limit by default: Pending responses are optional (PS3.4 §C.4.2.3.1), and a peer may send none
//! while it stores a long study at the destination. `--dimse-timeout S` sets one.
//!
//! `--format text`, the default, prints a line per Pending response, `<n> remaining, <n>
//! completed, <n> failed, <n> warning`, a number the response lacks as `?`, then the final
//! status, as `Success` or its class, code and name (PS3.4 Table C.4-2), with its Error Comment,
//! and the numbers of sub-operations, and a line `failed: <SOP Instance UID>` for each instance
//! of the Failed SOP Instance UID List (0008,0058). It is for people to read, not a stable format
//! to parse. A failure is on stderr as `dcmkit move: <kind>: <detail>`. `--format json` prints a
//! JSON object per line, JSON Lines, and nothing on stderr: a `progress` event per Pending
//! response, `cancel` and `error` events, and a `summary` event.
//!
//! Ctrl-C (and SIGTERM on Unix, Ctrl-Break or closing the console on Windows) sends a
//! C-CANCEL-MOVE request (PS3.7 §9.3.4.3): the peer lets the C-STORE in flight end, and answers
//! Cancel with the numbers of the sub-operations performed, and of those not initiated as
//! Remaining. A peer that had sent its final response before it took the C-CANCEL answers as it
//! would have, Success too, and the exit status follows it: 0 then. A signal that comes while
//! the Identifier of the final response is read loses its Failed SOP Instance UID List. A second
//! signal aborts the association; the abort waits up to `--acse-timeout` for the peer to close
//! the connection, and a third signal closes it at once. A signal before the association is
//! established gives up at once, and one while the release waits for the peer closes the
//! connection.
//!
//! `--` ends the options: the arguments after it are the host and the port.
//!
//! Output goes through [`crate::out`]; a closed stdout does not change the exit status.
//!
//! Exit status: 0 when the final response is Success, or a Warning without a failed
//! sub-operation; 1 when a sub-operation failed, as the numbers or the Failed SOP Instance UID
//! List say, whatever the status, when the status is another, when the C-MOVE was cancelled, or
//! when the peer sent a message that is no response to the request; 2 for a usage error; and as
//! for `find`: 3 when the association was rejected, or accepted without the MOVE SOP Class; 4
//! when it was aborted, the peer broke the protocol or closed the connection, or the connection
//! failed; 5 when the connection could not be opened; 6 when a timeout ran out.

use std::ffi::OsString;
use std::process::ExitCode;
use std::time::Duration;

use dcmkit::net::association::Association;
use dcmkit::net::dimse::{CMoveRsp, DimseService};
use dcmkit::net::negotiation::{AeTitle, Name};
use dcmkit::services::query_retrieve::{self, MoveError, MoveOptions};
use tokio::net::TcpStream;

use crate::args;
use crate::network::{self, Interrupts};
use crate::out::Stdout;
use crate::query_retrieve::{
    self as qr, Common, End, Ending, Failure, Kind, Log, Purpose, Retrieved, RunError, Step,
};

const USAGE: &str = "usage: dcmkit move --destination T [--model study|patient] [--level L]
                  [-k KEY[=VALUE]]... [--ae-title T] [--called-ae T]
                  [--priority low|medium|high] [--connect-timeout S] [--acse-timeout S]
                  [--dimse-timeout S] [--format text|json] [--] <host> <port>

Asks the application entity at <host> and <port> by C-MOVE (PS3.4 §C.4.2) to send the instances
the query selects to the application entity titled --destination, a Storage SCP it knows. It
prints the progress as it comes, then the final status and the numbers of sub-operations. The
text is for people to read, not a stable format to parse; for that, `--format json` prints a
JSON object per line. Ctrl-C sends a C-CANCEL. A peer that had sent its final response before it
took the C-CANCEL answers as it would have, Success too, and the exit status follows it. A
second signal aborts the association, waiting up to --acse-timeout for the peer to close the
connection; a third closes it at once.

  --destination T      the Move Destination: the AE title the peer sends the instances to
                       (required)
  --model M            the information model: study (Study Root, the default) or patient
                       (Patient Root)
  --level L            the Query/Retrieve Level: PATIENT, STUDY (the default), SERIES or IMAGE
  -k, --key KEY=VALUE  a key: KEY is a keyword (StudyInstanceUID) or a tag (0020,000D); VALUE
                       the value it matches, one UID, or for the Unique Key of the level UIDs
                       separated by \\; repeatable. The Unique Key of the level and of each
                       level above it is needed, and no other key
  --ae-title T         our AE title, the calling one (DCMKIT by default)
  --called-ae T        the peer's AE title, the called one (ANY-SCP by default)
  --priority P         the priority of the request and of its sub-operations: low, medium or
                       high (medium by default)
  --connect-timeout S  seconds to wait for the TCP connection (30 by default)
  --acse-timeout S     seconds to wait for the answer to the association request and to its
                       release (30 by default)
  --dimse-timeout S    seconds to wait for each response, while the association is established
                       (no limit by default: a peer need not send Pending responses)
  --format text        a line per Pending response, `<n> remaining, <n> completed, <n> failed,
                       <n> warning`, then `<status>; <numbers>` and `failed: <UID>` lines; a
                       failure on stderr as `dcmkit move: <kind>: <detail>` (the default)
  --format json        a JSON object per line: {\"event\":\"progress\"} with remaining,
                       completed, failed, warning; {\"event\":\"cancel\"} with signal;
                       {\"event\":\"error\"} with message; then {\"event\":\"summary\"} with result,
                       peer, ae_title, called_ae, model, level, destination, status,
                       error_comment, counts, failed_instances, rejection, abort, message
  -h, --help           print this help
  --                   end of options: what follows are the host and the port

A query that breaks the hierarchical rules of PS3.4 §C.4.1.2.1 is a usage error, and so is a
key other than the Unique Keys of the level and of the levels above it, which alone name what
is retrieved (PS3.4 §C.4.2.1.4.1, §C.4.3.1.3.1). An AE title is 1 to 16 characters of
printable ASCII without a backslash; a timeout is a positive decimal number of seconds, such
as 0.5.

Exit status: 0 when the final status is Success, or a Warning without a failed sub-operation; 1
when a sub-operation failed, the status is another, or the C-MOVE was cancelled; 2 for a usage
error; 3 when the association was rejected, or accepted without the MOVE SOP Class; 4 when it
was aborted, the peer broke the protocol or closed the connection, or the connection failed; 5
when the connection could not be opened (refused, unreachable, or the host not found); 6 when a
timeout ran out.";

/// The default `--dimse-timeout`, how long to wait for each response: no limit. Pending
/// responses are optional (PS3.4 §C.4.2.3.1): a peer may send none while it stores a long study
/// at the destination, the final response only, and any limit would give up on it. `USAGE` says
/// it too.
const DEFAULT_DIMSE_TIMEOUT: Option<Duration> = None;

/// What the command line asks for.
struct Args {
    /// The association and the query.
    common: qr::Args,
    /// The Move Destination.
    destination: AeTitle,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit move: {message}\n{USAGE}"))
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut common = Common::new().with_dimse_timeout(DEFAULT_DIMSE_TIMEOUT);
    let mut destination = None;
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
        }
        if let Some(value) = network::option_value(option, "--destination", &mut args) {
            destination = Some(network::parse_ae_title("--destination", &value).map_err(usage)?);
            continue;
        }
        match common.read(option, &mut args) {
            Some(result) => result.map_err(usage)?,
            None => return Err(usage_error(&format!("unknown option {option}"))),
        }
    }
    let common = common.finish(&operands, Purpose::Retrieve).map_err(usage)?;
    let destination =
        destination.ok_or_else(|| usage_error("needs --destination, the AE title to move to"))?;
    Ok(Args {
        common,
        destination,
    })
}

/// What became of the C-MOVE.
#[derive(Default)]
struct Moved {
    /// The final response, if it came.
    response: Option<CMoveRsp>,
    /// Its Failed SOP Instance UID List.
    failed: Vec<Name>,
    /// Whether a C-CANCEL was sent.
    cancelled: bool,
}

/// What a [`MoveError`] makes of the run, and whether the association is over.
fn failure(error: &MoveError) -> (Failure, bool) {
    let kind = match error {
        MoveError::NotAccepted { .. } => RunError::NotAccepted,
        MoveError::Association(error) => RunError::Association(error),
        MoveError::Released => RunError::Released,
        MoveError::Aborted(abort) => RunError::Aborted(*abort),
        _ => RunError::Other,
    };
    kind.failure("C-MOVE", error.to_string())
}

/// Sends the C-MOVE on `association`, and prints the progress as it comes, until the final
/// response; a signal sends a C-CANCEL, a second one gives up.
async fn retrieve(
    association: &mut Association<TcpStream>,
    args: &Args,
    log: &Log,
    interrupts: &mut Interrupts,
    moved: &mut Moved,
    ending: &mut Ending,
) -> End {
    let options = MoveOptions::new().with_priority(args.common.priority);
    let query = &args.common.query;
    let mut run =
        match query_retrieve::move_to_with(association, query, args.destination, &options).await {
            Ok(run) => run,
            Err(error) => {
                let (failure, over) = failure(&error);
                ending.fail(failure);
                return if over { End::Over } else { End::Release };
            }
        };
    loop {
        // Waiting for a response is cancel safe.
        let step = tokio::select! {
            biased;
            signal = interrupts.next() => Step::Signal(signal),
            next = run.next() => Step::Next(next),
        };
        match step {
            Step::Signal(_) if moved.cancelled => return End::Abort,
            Step::Signal(signal) => {
                log.cancelling(signal, "C-MOVE");
                moved.cancelled = true;
                if let Err(error) = run.cancel().await {
                    let (failure, over) = failure(&error);
                    ending.fail(failure);
                    if over {
                        return End::Over;
                    }
                }
            }
            Step::Next(Ok(Some(counts))) => qr::progress(log, &counts),
            Step::Next(Ok(None)) => {
                moved.response = run.response().cloned();
                moved.failed = run.failed_instances().to_vec();
                return End::Release;
            }
            Step::Next(Err(error)) => {
                let (failure, over) = failure(&error);
                if over {
                    ending.fail(failure);
                    return End::Over;
                }
                log.problem(&failure.message);
                ending.fail(failure);
                if run.is_over() {
                    // A final response whose Identifier cannot be had is a final response still.
                    moved.response = run.response().cloned();
                    return End::Release;
                }
            }
        }
    }
}

/// Connects, moves, and releases the association; prints what comes, and returns the exit
/// status.
async fn run(args: &Args, log: &Log, interrupts: &mut Interrupts) -> u8 {
    let common = &args.common;
    let mut ending = Ending::default();
    let mut moved = Moved::default();
    let model = common.query.model();
    match query_retrieve::move_sop_class(model).map(qr::query_context) {
        Some(Ok(contexts)) => {
            match qr::connect(common, qr::request(common, contexts), interrupts).await {
                Ok(mut association) => {
                    let end = retrieve(
                        &mut association,
                        args,
                        log,
                        interrupts,
                        &mut moved,
                        &mut ending,
                    )
                    .await;
                    if let Some(response) = &moved.response {
                        let retrieved = retrieved(response, &moved.failed);
                        log.text(&retrieved.text(DimseService::Move));
                        retrieved.judge(DimseService::Move, moved.cancelled, &mut ending);
                    }
                    qr::end(association, end, interrupts, &mut ending).await;
                }
                Err(failure) => ending.fail(failure),
            }
        }
        Some(Err(message)) => ending.fail(Failure::new(Kind::Failed, message)),
        None => ending.fail(Failure::new(
            Kind::Failed,
            format!("the {model:?} model is not served"),
        )),
    }
    log.finish(&ending, || {
        let mut object = common.summary_object(ending.kind());
        object.string("destination", args.destination.as_str());
        if let Some(response) = &moved.response {
            retrieved(response, &moved.failed).add_to(&mut object);
        }
        ending.add_to(&mut object);
        object.finish()
    })
}

/// The final response `response` and its Failed SOP Instance UID List `failed`, as the run reads
/// them.
fn retrieved<'a>(response: &'a CMoveRsp, failed: &'a [Name]) -> Retrieved<'a> {
    Retrieved {
        status: response.status,
        detail: &response.detail,
        counts: &response.sub_operations,
        failed,
    }
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit move");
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
    let log = Log::new("dcmkit move", args.common.format);
    ExitCode::from(qr::block_on("dcmkit move", async |interrupts| {
        run(&args, &log, interrupts).await
    }))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use dcmkit::core::Uid;
    use dcmkit::dictionary::tags;
    use dcmkit::net::dimse::{DimseService, ErrorComment, Status, StatusDetail, SubOperations};
    use dcmkit::net::negotiation::Name;

    use std::net::Ipv4Addr;
    use std::sync::Arc;

    use dcmkit::net::server::{Server, ServerOptions};
    use dcmkit::parser::Implementation;
    use dcmkit::services::query_retrieve::{
        AeRegistry, Move, RetrieveFailure, RetrieveHandler, RetrieveRequest,
    };
    use dcmkit::services::scp::Scp;
    use dcmkit::services::storage::{Instance, Received, Storage, StoreHandler, StoreResponse};
    use tokio::sync::Notify;

    use crate::network::{Format, Interrupts};
    use crate::query_retrieve::{Ending, Kind, Log, Retrieved};

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        super::parse_args(args.iter().map(OsString::from))
    }

    /// Selects the instances of no request: it waits until the request is cancelled, and tells
    /// the test, once, that it has been asked.
    struct Waiting(Arc<Notify>);

    impl RetrieveHandler for Waiting {
        async fn instances(&self, _: &RetrieveRequest) -> Result<Vec<Instance>, RetrieveFailure> {
            self.0.notify_one();
            std::future::pending().await
        }
    }

    /// Answers every C-STORE with Success.
    struct Accept;

    impl StoreHandler for Accept {
        async fn store(&self, _: &mut Received<'_>) -> StoreResponse {
            Status::SUCCESS.into()
        }
    }

    /// The summary, the last line of `log`, as JSON.
    fn summary(log: &Log) -> serde_json::Value {
        let lines = log.lines();
        serde_json::from_str(lines.last().expect("a summary")).expect("JSON")
    }

    #[test]
    fn a_signal_sends_a_c_cancel_and_a_second_one_aborts() {
        // Covers: REQ-TOOL-0006
        if cfg!(miri) {
            return; // Miri cannot open sockets.
        }
        let runtime = crate::network::runtime().expect("a runtime");
        runtime.block_on(async {
            let bind = || Server::bind((Ipv4Addr::LOCALHOST, 0), ServerOptions::new());
            let destination = bind().await.expect("binds");
            let destination_port = destination.local_addr().expect("an address").port();
            let storage = Scp::new(Implementation::LIBRARY).with_service(Storage::new(Accept));
            let storing = tokio::spawn(destination.serve(storage, std::future::pending()));
            let server = bind().await.expect("binds");
            let port = server.local_addr().expect("an address").port().to_string();
            let asked = Arc::new(Notify::new());
            let registry = AeRegistry::new().with(
                "VIEWER".parse().expect("an AE title"),
                format!("127.0.0.1:{destination_port}"),
            );
            let scp = Scp::new(Implementation::LIBRARY)
                .with_service(Move::new(Waiting(Arc::clone(&asked)), registry));
            let serving = tokio::spawn(server.serve(scp, std::future::pending()));
            let args = parse(&[
                "--dimse-timeout",
                "10",
                "--destination",
                "VIEWER",
                "-k",
                "StudyInstanceUID=1.2.3",
                "127.0.0.1",
                &port,
            ])
            .expect("arguments");

            for (signals_sent, result) in [(1, "C-CANCEL"), (2, "abort")] {
                let log = Log::kept("dcmkit move", Format::Json);
                let (signals, mut interrupts) = Interrupts::manual();
                let run = super::run(&args, &log, &mut interrupts);
                let signal = async {
                    asked.notified().await;
                    signals.send_modify(|(count, name)| {
                        *count += signals_sent;
                        *name = "Ctrl-C";
                    });
                };
                let (status, ()) = tokio::join!(run, signal);
                assert_eq!(status, 1, "{result}");
                let lines = log.lines();
                assert!(lines[0].contains(r#""event":"cancel""#), "{lines:?}");
                let summary = summary(&log);
                assert_eq!(summary["result"], "cancelled", "{summary}");
                if signals_sent == 1 {
                    // The peer answers Cancel, with no sub-operations.
                    assert_eq!(summary["status"], 0xFE00, "{summary}");
                } else {
                    assert!(
                        summary["message"]
                            .as_str()
                            .is_some_and(|message| message.contains("second signal")),
                        "{summary}"
                    );
                }
            }
            serving.abort();
            storing.abort();
        });
        runtime.shutdown_background();
    }

    #[test]
    fn the_destination_and_the_unique_key_are_needed() {
        // Covers: REQ-TOOL-0006
        let args = parse(&[
            "--destination",
            "VIEWER",
            "-k",
            "StudyInstanceUID=1.2.3",
            "h",
            "104",
        ])
        .expect("arguments");
        assert_eq!(args.destination.as_str(), "VIEWER");
        // No limit on the wait for a response unless --dimse-timeout sets one.
        assert_eq!(args.common.options.idle_timeout, None);
        let limited = parse(&[
            "--dimse-timeout",
            "5",
            "--destination",
            "VIEWER",
            "-k",
            "StudyInstanceUID=1.2.3",
            "h",
            "104",
        ])
        .expect("arguments");
        assert_eq!(
            limited.common.options.idle_timeout,
            Some(std::time::Duration::from_secs(5))
        );
        assert!(args.common.query.key(tags::STUDY_INSTANCE_UID).is_some());
        for (args, message) in [
            (
                &["-k", "StudyInstanceUID=1.2.3", "h", "1"][..],
                "needs --destination",
            ),
            (
                &["--destination", "VIEWER", "h", "1"][..],
                "needs -k StudyInstanceUID=...",
            ),
            (
                &[
                    "--destination",
                    "VIEWER",
                    "-k",
                    "StudyInstanceUID",
                    "h",
                    "1",
                ][..],
                "-k StudyInstanceUID (0020,000D): the Unique Key of the STUDY level needs",
            ),
            (
                &["--destination", "", "h", "1"][..],
                "--destination needs an AE title",
            ),
        ] {
            let (status, text) = parse(args).err().expect("a usage error");
            assert_eq!(status, 2, "{args:?}");
            assert!(
                text.starts_with(&format!("dcmkit move: {message}")),
                "{args:?}: {text}"
            );
        }
    }

    fn counts(completed: u16, failed: u16, warning: u16, remaining: Option<u16>) -> SubOperations {
        SubOperations {
            remaining,
            completed: Some(completed),
            failed: Some(failed),
            warning: Some(warning),
        }
    }

    /// What a final response of `code` with `counts` and `failed` makes of a run.
    fn judged(code: u16, counts: &SubOperations, failed: &[Name], cancelled: bool) -> Ending {
        let detail = StatusDetail::new()
            .with_error_comment(ErrorComment::new("comment").expect("a comment"));
        let retrieved = Retrieved {
            status: Status::from_code(code),
            detail: &detail,
            counts,
            failed,
        };
        let mut ending = Ending::default();
        retrieved.judge(DimseService::Move, cancelled, &mut ending);
        ending
    }

    #[test]
    fn a_failed_sub_operation_fails_the_move() {
        // Covers: REQ-TOOL-0006
        let none: &[Name] = &[];
        let uid = Name::from(Uid::new("1.2.826.0.1.3680043.9.9999.548.9").expect("a UID"));
        for (code, counts, failed, cancelled, kind) in [
            (0x0000, counts(2, 0, 0, None), none, false, Kind::Success),
            // Warnings without a failure.
            (0xB000, counts(1, 0, 1, None), none, false, Kind::Success),
            (0xB000, counts(1, 1, 0, None), none, false, Kind::Failed),
            // A Success that says one failed, all the same.
            (0x0000, counts(1, 1, 0, None), none, false, Kind::Failed),
            (
                0xB000,
                counts(1, 0, 0, None),
                &[uid][..],
                false,
                Kind::Failed,
            ),
            (0xA801, SubOperations::default(), none, false, Kind::Failed),
            (0xC000, counts(0, 2, 0, None), none, false, Kind::Failed),
            (
                0xFE00,
                counts(1, 0, 0, Some(3)),
                none,
                true,
                Kind::Cancelled,
            ),
            // A Cancel this side did not ask for.
            (0xFE00, counts(1, 0, 0, Some(3)), none, false, Kind::Failed),
        ] {
            let ending = judged(code, &counts, failed, cancelled);
            assert_eq!(ending.kind(), kind, "{code:04X} {counts:?}");
        }
        let ending = judged(0xFE00, &counts(1, 0, 0, Some(3)), none, true);
        assert_eq!(
            ending.message().as_deref(),
            Some(
                "C-MOVE answered with Cancel FE00H Sub-operations terminated due to Cancel \
                 Indication: comment; 3 remaining, 1 completed, 0 failed, 0 warning"
            )
        );
    }
}
