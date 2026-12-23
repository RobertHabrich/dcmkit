//! `dcmkit find` — query a peer by C-FIND, as a Query/Retrieve SCU of the Patient Root or Study
//! Root Information Model (PS3.4 §C.4.1, §C.6.1, §C.6.2).
//!
//! Usage: `dcmkit find [--model study|patient] [--level L] [-k KEY[=VALUE]]... [--ae-title T]
//! [--called-ae T] [--priority low|medium|high] [--connect-timeout S] [--acse-timeout S]
//! [--dimse-timeout S] [--format text|json] [--] <host> <port>`. It requests an association with
//! the application entity at `<host>` and `<port>`, proposing the FIND SOP Class of the model
//! (the Study Root one by default) in Explicit VR Little Endian and Implicit VR Little Endian,
//! sends the query the options select with `dcmkit::services::query_retrieve::find_with`, prints
//! each match as its Pending response arrives, and releases the association.
//!
//! The query is `--level` (`STUDY` by default) and the keys of `-k`, read as
//! [`crate::query_retrieve`] tells. The Unique Key of the level is added, for Universal Matching,
//! unless a key gives it, so that each match says which entity it is. A query that breaks the
//! hierarchical rules of the baseline behavior (PS3.4 §C.4.1.2.1) is a usage error.
//!
//! The options of the association are those of `store`: `--ae-title` (`DCMKIT` by default),
//! `--called-ae` (`ANY-SCP`), `--priority` (`medium`), the timeouts, and `--format`.
//!
//! `--format text`, the default, prints each match as `# match <n>` and the listing of its
//! Identifier, as `dcmkit dump` lists a data set, then `<n> matches; <status>`, the status of the
//! final response as `Success` or as its class, code and name (PS3.4 Table C.4-1), with its Error
//! Comment. It is for people to read, not a stable format to parse. A failure is on stderr as
//! `dcmkit find: <kind>: <detail>`. `--format json` prints a JSON object (RFC 8259) per line,
//! JSON Lines, and nothing on stderr: a `match` event per match, with `number`, `status` and the
//! Identifier as the DICOM JSON Model (PS3.18 Annex F) in `identifier`; `cancel` and `error`
//! events; and a `summary` event.
//!
//! Ctrl-C (and SIGTERM on Unix, Ctrl-Break or closing the console on Windows) sends a
//! C-CANCEL-FIND request (PS3.7 §9.3.2.3): the matches the peer sent before it took it are still
//! printed, but for one whose Identifier is being read when the signal comes, which is lost; the
//! final response is Cancel. A peer that had sent its final response before it took the C-CANCEL
//! answers as it would have, Success too, and the exit status follows it: 0 then. A second
//! signal aborts the association; the abort waits up to `--acse-timeout` for the peer to close
//! the connection, and a third signal closes it at once. A signal before the association is
//! established gives up at once, and one while the release waits for the peer closes the
//! connection.
//!
//! `--` ends the options: the arguments after it are the host and the port.
//!
//! Output goes through [`crate::out`]; a closed stdout does not change the exit status.
//!
//! Exit status: 0 when the final response is Success, whatever the number of matches, none
//! included; 1 when it is another status, when the C-FIND was cancelled, or when the peer sent
//! a match that cannot be read or a message that is no response to the request; 2 for a usage
//! error; and as for `store`: 3 when the association was rejected, or accepted without the FIND
//! SOP Class; 4 when it was aborted, the peer broke the protocol or closed the connection, or the
//! connection failed; 5 when the connection could not be opened; 6 when a timeout ran out.

use std::ffi::OsString;
use std::process::ExitCode;

use dcmkit::net::association::Association;
use dcmkit::net::dimse::{CFindRsp, DimseService, Status, StatusClass};
use dcmkit::object::json::Json;
use dcmkit::object::listing::Listing;
use dcmkit::services::query_retrieve::{self, FindError, FindOptions, Match};
use tokio::net::TcpStream;

use crate::args;
use crate::json::Object;
use crate::network::{self, Interrupts};
use crate::out::Stdout;
use crate::query_retrieve::{
    self as qr, Args, Common, End, Ending, Failure, Kind, Log, Purpose, RunError, Step,
};

const USAGE: &str = "usage: dcmkit find [--model study|patient] [--level L] [-k KEY[=VALUE]]...
                  [--ae-title T] [--called-ae T] [--priority low|medium|high]
                  [--connect-timeout S] [--acse-timeout S] [--dimse-timeout S]
                  [--format text|json] [--] <host> <port>

Queries the application entity at <host> and <port> by C-FIND (PS3.4 §C.4.1), and prints each
match as it comes, then the number of matches and the final status. The text is for people to
read, not a stable format to parse; for that, `--format json` prints a JSON object per line,
each match's Identifier as the DICOM JSON Model. Ctrl-C sends a C-CANCEL: the matches that came
before it are printed, but for one being read when it comes. A peer that had sent its final
response before it took the C-CANCEL answers as it would have, Success too, and the exit status
follows it. A second signal aborts the association, waiting up to --acse-timeout for the peer to
close the connection; a third closes it at once.

  --model M            the information model: study (Study Root, the default) or patient
                       (Patient Root)
  --level L            the Query/Retrieve Level: PATIENT, STUDY (the default), SERIES or IMAGE
  -k, --key KEY[=VALUE]
                       a key: KEY is a keyword (PatientName) or a tag (0010,0010); VALUE the
                       value it matches, none for Universal Matching, with * and ? for Wild
                       Card Matching, a - between dates or times for Range Matching, and UIDs
                       separated by \\ for List of UID Matching; repeatable. The Unique Key of
                       the level is asked for unless given
  --ae-title T         our AE title, the calling one (DCMKIT by default)
  --called-ae T        the peer's AE title, the called one (ANY-SCP by default)
  --priority P         the priority of the request: low, medium or high (medium by default)
  --connect-timeout S  seconds to wait for the TCP connection (30 by default)
  --acse-timeout S     seconds to wait for the answer to the association request and to its
                       release (30 by default)
  --dimse-timeout S    seconds to wait for each response, while the association is established
                       (60 by default)
  --format text        each match as `# match <n>` and the listing of its Identifier, then
                       `<n> matches; <status>`; a failure on stderr as
                       `dcmkit find: <kind>: <detail>` (the default)
  --format json        a JSON object per line: {\"event\":\"match\"} with number, status and
                       identifier (DICOM JSON); {\"event\":\"cancel\"} with signal;
                       {\"event\":\"error\"} with message; then {\"event\":\"summary\"} with result,
                       peer, ae_title, called_ae, model, level, matches, status, error_comment,
                       rejection, abort, message
  -h, --help           print this help
  --                   end of options: what follows are the host and the port

A query that breaks the hierarchical rules of PS3.4 §C.4.1.2.1 is a usage error. An AE title is
1 to 16 characters of printable ASCII without a backslash; a timeout is a positive decimal
number of seconds, such as 0.5.

Exit status: 0 when the final status is Success, with or without matches; 1 when it is another,
when the C-FIND was cancelled, or a match could not be read; 2 for a usage error; 3 when the
association was rejected, or accepted without the FIND SOP Class; 4 when it was aborted, the
peer broke the protocol or closed the connection, or the connection failed; 5 when the
connection could not be opened (refused, unreachable, or the host not found); 6 when a timeout
ran out.";

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit find: {message}\n{USAGE}"))
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut common = Common::new();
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
        match common.read(option, &mut args) {
            Some(result) => result.map_err(usage)?,
            None => return Err(usage_error(&format!("unknown option {option}"))),
        }
    }
    common.finish(&operands, Purpose::Find).map_err(usage)
}

/// What the run found.
#[derive(Default)]
struct Found {
    /// How many matches came.
    matches: u64,
    /// The final response, if it came.
    response: Option<CFindRsp>,
    /// Whether the C-FIND was sent.
    sent: bool,
    /// Whether a C-CANCEL was sent.
    cancelled: bool,
}

/// What a [`FindError`] makes of the run, and whether the association is over.
fn failure(error: &FindError) -> (Failure, bool) {
    let kind = match error {
        FindError::NotAccepted { .. } => RunError::NotAccepted,
        FindError::Association(error) => RunError::Association(error),
        FindError::Released => RunError::Released,
        FindError::Aborted(abort) => RunError::Aborted(*abort),
        _ => RunError::Other,
    };
    kind.failure("C-FIND", error.to_string())
}

/// Prints match `number`, `found`.
fn print_match(log: &Log, number: u64, found: &Match, ending: &mut Ending) {
    match log.format {
        network::Format::Text => {
            log.text(&format!(
                "# match {number}\n{}",
                Listing::dataset(&found.identifier)
            ));
        }
        network::Format::Json => match Json::dataset(&found.identifier).to_json() {
            Ok(identifier) => log.line(String::new, || {
                Object::new()
                    .string("event", "match")
                    .number("number", number)
                    .number("status", u64::from(found.response.status.code()))
                    .raw("identifier", &identifier)
                    .finish()
            }),
            Err(error) => {
                let message = format!("match {number} cannot be written as DICOM JSON: {error}");
                log.problem(&message);
                ending.fail(Failure::new(Kind::Failed, message));
            }
        },
    }
}

/// Sends the query on `association`, and prints the matches as they come, until the final
/// response; a signal sends a C-CANCEL, a second one gives up.
async fn query(
    association: &mut Association<TcpStream>,
    args: &Args,
    log: &Log,
    interrupts: &mut Interrupts,
    found: &mut Found,
    ending: &mut Ending,
) -> End {
    let options = FindOptions::new().with_priority(args.priority);
    let mut run = match query_retrieve::find_with(association, &args.query, &options).await {
        Ok(run) => run,
        Err(error) => {
            let (failure, over) = failure(&error);
            ending.fail(failure);
            return if over { End::Over } else { End::Release };
        }
    };
    found.sent = true;
    loop {
        // Waiting for a response is cancel safe; reading the Identifier of a match is not quite,
        // which loses that match only, to a signal.
        let step = tokio::select! {
            biased;
            signal = interrupts.next() => Step::Signal(signal),
            next = run.next() => Step::Next(next),
        };
        match step {
            Step::Signal(_) if found.cancelled => return End::Abort,
            Step::Signal(signal) => {
                log.cancelling(signal, "C-FIND");
                found.cancelled = true;
                if let Err(error) = run.cancel().await {
                    let (failure, over) = failure(&error);
                    ending.fail(failure);
                    if over {
                        return End::Over;
                    }
                }
            }
            Step::Next(Ok(Some(next))) => {
                found.matches += 1;
                print_match(log, found.matches, &next, ending);
            }
            Step::Next(Ok(None)) => {
                found.response = run.response().cloned();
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
                    return End::Release;
                }
            }
        }
    }
}

/// What the final response makes of the run.
fn judge(response: &CFindRsp, cancelled: bool, ending: &mut Ending) {
    if response.status == Status::SUCCESS {
        return;
    }
    let mut message = format!(
        "C-FIND answered with {}",
        network::status_text(DimseService::Find, response.status)
    );
    if let Some(comment) = &response.detail.error_comment {
        message.push_str(": ");
        message.push_str(&comment.to_string());
    }
    let kind = if cancelled && response.status.class() == StatusClass::Cancel {
        Kind::Cancelled
    } else {
        Kind::Failed
    };
    ending.fail(Failure::new(kind, message));
}

/// Connects, queries, and releases the association; prints what comes, and returns the exit
/// status.
async fn run(args: &Args, log: &Log, interrupts: &mut Interrupts) -> u8 {
    let mut ending = Ending::default();
    let mut found = Found::default();
    let model = args.query.model();
    match query_retrieve::find_sop_class(model).map(qr::query_context) {
        Some(Ok(contexts)) => {
            match qr::connect(args, qr::request(args, contexts), interrupts).await {
                Ok(mut association) => {
                    let end = query(
                        &mut association,
                        args,
                        log,
                        interrupts,
                        &mut found,
                        &mut ending,
                    )
                    .await;
                    if let Some(response) = &found.response {
                        judge(response, found.cancelled, &mut ending);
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
    if found.sent {
        let noun = if found.matches == 1 {
            "match"
        } else {
            "matches"
        };
        let status = found.response.as_ref().map_or(String::new(), |response| {
            let mut text = format!(
                "; {}",
                network::status_text(DimseService::Find, response.status)
            );
            if let Some(comment) = &response.detail.error_comment {
                text.push_str(": ");
                text.push_str(&comment.to_string());
            }
            text
        });
        log.text(&format!("{} {noun}{status}\n", found.matches));
    }
    log.finish(&ending, || {
        let mut object = args.summary_object(ending.kind());
        object.number("matches", found.matches);
        if let Some(response) = &found.response {
            object.number("status", u64::from(response.status.code()));
            if let Some(comment) = &response.detail.error_comment {
                object.string("error_comment", &comment.to_string());
            }
        }
        ending.add_to(&mut object);
        object.finish()
    })
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit find");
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
    let log = Log::new("dcmkit find", args.format);
    ExitCode::from(qr::block_on("dcmkit find", async |interrupts| {
        run(&args, &log, interrupts).await
    }))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::net::Ipv4Addr;

    use dcmkit::core::Vr;
    use dcmkit::dictionary::tags;
    use dcmkit::net::server::{Server, ServerOptions};
    use dcmkit::object::{DataElement, Dataset};
    use dcmkit::parser::Implementation;
    use dcmkit::services::query_retrieve::{Find, FindFailure, FindHandler, FindRequest, Matches};
    use dcmkit::services::scp::Scp;

    use crate::network::{Format, Interrupts};
    use crate::query_retrieve::Log;

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        super::parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn usage_errors_exit_with_2() {
        // Covers: REQ-TOOL-0006
        for (args, message) in [
            (&[][..], "needs a host and a port"),
            (&["host"][..], "needs a host and a port"),
            (&["host", "104", "extra"][..], "needs a host and a port"),
            (&["--store", "h", "1"][..], "unknown option --store"),
            (&["-k", "Nobody", "h", "1"][..], "-k Nobody"),
            (
                &["--model", "patient", "-k", "PatientName=X", "h", "1"][..],
                "not a query",
            ),
        ] {
            let (status, text) = parse(args).err().expect("a usage error");
            assert_eq!(status, 2, "{args:?}");
            assert!(
                text.starts_with(&format!("dcmkit find: {message}")),
                "{args:?}: {text}"
            );
        }
        let (status, text) = parse(&["--help"]).err().expect("help");
        assert_eq!(status, 0);
        assert!(text.starts_with("usage: dcmkit find "), "{text}");
    }

    /// Sends one match, then waits until it is cancelled.
    struct OneThenWait;

    impl FindHandler for OneThenWait {
        async fn find(
            &self,
            _: &FindRequest,
            matches: &mut Matches<'_>,
        ) -> Result<(), FindFailure> {
            let mut study = Dataset::new();
            study.insert(DataElement::bytes(
                tags::PATIENT_NAME,
                Vr::Pn,
                b"DOE^JANE".to_vec(),
            ));
            study
                .set_uid(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.548.1")
                .expect("a UID");
            study.insert(DataElement::bytes(
                tags::QUERY_RETRIEVE_LEVEL,
                Vr::Cs,
                b"STUDY ".to_vec(),
            ));
            matches
                .send(&study)
                .await
                .map_err(|_| FindFailure::out_of_resources())?;
            std::future::pending::<()>().await;
            Ok(())
        }
    }

    #[test]
    fn a_signal_sends_a_c_cancel_and_a_second_one_aborts() {
        // Covers: REQ-TOOL-0006
        if cfg!(miri) {
            return; // Miri cannot open sockets.
        }
        let runtime = crate::network::runtime().expect("a runtime");
        runtime.block_on(async {
            let server = Server::bind((Ipv4Addr::LOCALHOST, 0), ServerOptions::new())
                .await
                .expect("binds");
            let port = server.local_addr().expect("an address").port().to_string();
            let scp = Scp::new(Implementation::LIBRARY).with_service(Find::new(OneThenWait));
            let serving = tokio::spawn(server.serve(scp, std::future::pending()));
            let args = parse(&["--dimse-timeout", "10", "127.0.0.1", &port]).expect("arguments");

            // One signal: the C-CANCEL, which the SCP answers with Cancel.
            let log = Log::kept("dcmkit find", Format::Json);
            let (signals, mut interrupts) = Interrupts::manual();
            let run = super::run(&args, &log, &mut interrupts);
            let signal = async {
                // After the match has come.
                while log.lines().is_empty() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                signals.send_modify(|(count, name)| {
                    *count += 1;
                    *name = "Ctrl-C";
                });
            };
            let (status, ()) = tokio::join!(run, signal);
            assert_eq!(status, 1);
            let lines: Vec<serde_json::Value> = log
                .lines()
                .iter()
                .map(|line| serde_json::from_str(line).expect("JSON"))
                .collect();
            assert_eq!(lines[0]["event"], "match");
            assert_eq!(
                lines[0]["identifier"]["00100010"]["Value"][0]["Alphabetic"],
                "DOE^JANE"
            );
            assert_eq!(lines[1]["event"], "cancel");
            assert_eq!(lines[1]["signal"], "Ctrl-C");
            let summary = &lines[2];
            assert_eq!(summary["event"], "summary");
            assert_eq!(summary["result"], "cancelled");
            assert_eq!(summary["matches"], 1);
            assert_eq!(summary["status"], 0xFE00);

            // Two signals at once, after the match: the C-CANCEL, then the abort, whatever the
            // SCP answers.
            let log = Log::kept("dcmkit find", Format::Json);
            let (signals, mut interrupts) = Interrupts::manual();
            let run = super::run(&args, &log, &mut interrupts);
            let signal = async {
                while log.lines().is_empty() {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                signals.send_modify(|(count, name)| {
                    *count += 2;
                    *name = "SIGINT";
                });
            };
            let (status, ()) = tokio::join!(run, signal);
            assert_eq!(status, 1);
            let summary: serde_json::Value =
                serde_json::from_str(log.lines().last().expect("a summary")).expect("JSON");
            assert_eq!(summary["result"], "cancelled");
            assert!(
                summary["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("second signal")),
                "{summary}"
            );
            serving.abort();
        });
        runtime.shutdown_background();
    }

    #[test]
    fn a_signal_before_the_association_gives_up_at_once() {
        // Covers: REQ-TOOL-0006
        if cfg!(miri) {
            return; // Miri cannot open sockets.
        }
        // A peer that takes the connection, and never answers the association request.
        let silent = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("binds");
        let port = silent.local_addr().expect("an address").port().to_string();
        let args = parse(&["--acse-timeout", "30", "127.0.0.1", &port]).expect("arguments");
        let runtime = crate::network::runtime().expect("a runtime");
        let log = Log::kept("dcmkit find", Format::Json);
        let (signals, mut interrupts) = Interrupts::manual();
        signals.send_modify(|(count, name)| {
            *count += 1;
            *name = "Ctrl-C";
        });
        let status = runtime.block_on(super::run(&args, &log, &mut interrupts));
        assert_eq!(status, 1);
        let lines = log.lines();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let summary: serde_json::Value = serde_json::from_str(&lines[0]).expect("JSON");
        assert_eq!(summary["result"], "cancelled");
        assert_eq!(
            summary["message"],
            "Ctrl-C: gave up before the association was established"
        );
        assert!(summary.get("matches").is_some_and(|matches| matches == 0));
        runtime.shutdown_background();
    }
}
