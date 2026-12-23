//! `dcmkit get` — retrieve the instances a query selects from a peer by C-GET, as a
//! Query/Retrieve SCU of the Patient Root or Study Root Information Model (PS3.4 §C.4.3, §C.6.1,
//! §C.6.2), and write them into a directory.
//!
//! Usage: `dcmkit get [--model study|patient] [--level L] [-k KEY[=VALUE]]... [--output-dir DIR]
//! [--sop-classes AS[,AS...]] [--transfer-syntaxes TS[,TS...]]
//! [--on-collision replace|keep|unique] [--naming LAYOUT] [--ae-title T] [--called-ae T]
//! [--priority low|medium|high] [--connect-timeout S] [--acse-timeout S] [--dimse-timeout S]
//! [--format text|json] [--] <host> <port>`. It requests an association with the application
//! entity at `<host>` and `<port>` with the presentation contexts and SCP/SCU Role Selections of
//! `dcmkit::services::query_retrieve::GetContexts` (PS3.4 §C.5.3, PS3.7 Annex D.3.3.4): the GET
//! SOP Class of the model, the Study Root one by default, and the Storage SOP Classes of the
//! instances to receive, on which this side is the SCP. It sends a C-GET request with
//! `dcmkit::services::query_retrieve::get_with`, and the peer sends the instances back on the same
//! association, by C-STORE sub-operations, each answered and written into the output directory
//! as `dcmkit listen --output-dir` writes it, with `dcmkit::services::storage::Directory`: a
//! Part-10 file with the data set as it arrived, byte for byte. Then it releases the
//! association.
//!
//! The query is selected as for `move`: it names what is retrieved by Unique Keys alone (PS3.4
//! §C.4.3.1.3.1, §C.4.3.2.1), that of the level with one value, or at the STUDY, SERIES and IMAGE
//! levels a list of UIDs, and those of the levels above it with one value each; any other key,
//! or a value that names no entity, is a usage error.
//!
//! The options of the directory are those of `listen`: `--output-dir` (the current directory by
//! default, made if it does not exist), `--on-collision` and `--naming`. This side requested the
//! association: `--naming calling-ae` files the instances under this side's AE title,
//! `--ae-title`, and `called-ae` under the peer's, `--called-ae`. `--sop-classes` names
//! the Storage SOP Classes proposed, `GetContexts::DEFAULT_STORAGE_SOP_CLASSES` by default, each
//! in a context with Explicit VR Little Endian and Implicit VR Little Endian, of which the peer
//! accepts one. `--transfer-syntaxes` proposes each of those SOP Classes in each of its
//! transfer syntaxes, a context each, for instances the peer has in them, compressed ones too.
//! An association has at most 128 contexts (PS3.8 §9.3.2.2): more is a usage error. An instance
//! of a SOP Class not proposed, or that the peer cannot send in a transfer syntax accepted for
//! its SOP Class, fails at the peer, and counts as a failed sub-operation.
//!
//! The options of the association are those of `store`.
//!
//! `--format text`, the default, prints a line per instance received, `C-STORE <SOP Instance
//! UID>: <status>`, the status this side answered as `dcmkit store` prints it, and for an
//! instance stored `, stored in <file>`, or `, kept the existing <file>` where
//! `--on-collision keep` kept the file that was there and dropped the instance, with
//! `, with malformed SOP Instance UID (<why>)` before it where the UID is malformed but still
//! digits and periods, which names the file as `dcmkit listen` has it, and a line per
//! Pending response, `<n> remaining, <n> completed, <n> failed, <n> warning`, then the final
//! status, as `Success` or its class, code and name (PS3.4 Table C.4-3), with its Error Comment,
//! and the numbers of sub-operations, and a line `failed: <SOP Instance UID>` for each instance of
//! the Failed SOP Instance UID List (0008,0058). It is for people to read, not a stable format to
//! parse. A failure is on stderr as `dcmkit get: <kind>: <detail>`. `--format json` prints a JSON
//! object per line, JSON Lines, and nothing on stderr: a `stored` event per instance received, a
//! `progress` event per Pending response, `cancel` and `error` events, and a `summary` event. A
//! `stored` event of an instance stored has `path`, the file, and `kept`, `true` where it was
//! there already and was kept, and `malformed_sop_instance` where its SOP Instance UID is
//! malformed; one that was not stored has none of them. The file is printed as `dcmkit listen`
//! prints it.
//!
//! Ctrl-C (and SIGTERM on Unix, Ctrl-Break or closing the console on Windows) sends a
//! C-CANCEL-GET request (PS3.7 §9.3.3.3): at once while `get` waits for a message, and once it
//! is written while an instance is in hand, which is never cut off halfway. The peer lets the
//! C-STORE in flight end, and answers Cancel with the numbers of the sub-operations performed,
//! and of those not initiated as Remaining. A peer that had sent its final response before it
//! took the C-CANCEL answers as it would have, Success too, and the exit status follows it: 0
//! then. A second signal aborts the association, the instance in hand too, which leaves no file;
//! the abort waits up to `--acse-timeout` for the peer to close the connection, and a third
//! signal closes it at once. A signal before the association is established gives up at once,
//! and one while the release waits for the peer closes the connection.
//!
//! `--` ends the options: the arguments after it are the host and the port.
//!
//! Output goes through [`crate::out`]; a closed stdout does not change the exit status.
//!
//! Exit status: as for `move`: 0 when the final response is Success, or a Warning without a failed
//! sub-operation; 1 when a sub-operation failed (an instance not proposed, not accepted, or not
//! written here), the status is another, the C-GET was cancelled, the peer sent a message that is
//! no response to the request, or the output directory cannot be made; 2 for a usage error; 3
//! when the association was rejected, or accepted without the GET SOP Class; 4 when it was
//! aborted, the peer broke the protocol or closed the connection, or the connection failed; 5
//! when the connection could not be opened; 6 when a timeout ran out.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use dcmkit::core::Uid;
use dcmkit::net::association::Association;
use dcmkit::net::dimse::{CGetRsp, DimseService};
use dcmkit::net::negotiation::{Name, ProposedContext};
use dcmkit::parser::Implementation;
use dcmkit::services::query_retrieve::{self, GetContexts, GetError, GetOptions};
use dcmkit::services::storage::{Directory, Received, StoreHandler, StoreResponse};
use tokio::net::TcpStream;

use crate::args;
use crate::json::Object;
use crate::listen::{
    StorageArgs, StorageOptions, add_stored, push_stored, sop_instance_text, write_instance,
};
use crate::listen_naming::Layout;
use crate::network::{self, Interrupts};
use crate::out::Stdout;
use crate::query_retrieve::{
    self as qr, Common, End, Ending, Failure, Kind, Log, Purpose, Retrieved, RunError,
};

const USAGE: &str = "usage: dcmkit get [--model study|patient] [--level L] [-k KEY[=VALUE]]...
                 [--output-dir DIR] [--sop-classes AS[,AS...]]
                 [--transfer-syntaxes TS[,TS...]] [--on-collision replace|keep|unique]
                 [--naming LAYOUT] [--ae-title T] [--called-ae T]
                 [--priority low|medium|high] [--connect-timeout S] [--acse-timeout S]
                 [--dimse-timeout S] [--format text|json] [--] <host> <port>

Retrieves the instances the query selects from the application entity at <host> and <port> by
C-GET (PS3.4 §C.4.3): they come back on the same association, and each is written into DIR as a
Part-10 file, <SOP Instance UID>.dcm, its data set as it arrived. It prints each instance and
the progress as they come, then the final status and the numbers of sub-operations. The text is
for people to read, not a stable format to parse; for that, `--format json` prints a JSON object
per line. Ctrl-C sends a C-CANCEL, once the instance in hand, if any, is written. A peer that
had sent its final response before it took the C-CANCEL answers as it would have, Success too,
and the exit status follows it. A second signal aborts the association, waiting up to
--acse-timeout for the peer to close the connection; a third closes it at once.

  --model M            the information model: study (Study Root, the default) or patient
                       (Patient Root)
  --level L            the Query/Retrieve Level: PATIENT, STUDY (the default), SERIES or IMAGE
  -k, --key KEY=VALUE  a key: KEY is a keyword (StudyInstanceUID) or a tag (0020,000D); VALUE
                       the value it matches, one UID, or for the Unique Key of the level UIDs
                       separated by \\; repeatable. The Unique Key of the level and of each
                       level above it is needed, and no other key
  --output-dir DIR     where the instances go, made if it does not exist (the current
                       directory by default)
  --sop-classes AS,... the Storage SOP Classes to receive, UIDs or keywords of the registry,
                       such as CTImageStorage (63 common ones by default)
  --transfer-syntaxes TS,...
                       propose each SOP Class in each of these transfer syntaxes, a context
                       each, for instances stored in them (by default one context in Explicit
                       and Implicit VR Little Endian); at most 127 SOP Classes times transfer
                       syntaxes
  --on-collision C     where the file exists already: replace it, keep it and drop the
                       instance, or write a unique name (replace by default)
  --naming L           where under DIR a file goes: flat (the default, <SOP Instance UID>.dcm),
                       sop-class (<SOP Class UID>/), calling-ae or called-ae (<AE title>/, the
                       title escaped), calling-ae-sop-class, study (<Study Instance UID>/), or
                       patient (<Patient's Name>/, escaped; unsorted/ where the study or the
                       name is absent or unusable); the calling AE title is ours, --ae-title,
                       the called one the peer's, --called-ae
  --ae-title T         our AE title, the calling one (DCMKIT by default)
  --called-ae T        the peer's AE title, the called one (ANY-SCP by default)
  --priority P         the priority of the request and of its sub-operations: low, medium or
                       high (medium by default)
  --connect-timeout S  seconds to wait for the TCP connection (30 by default)
  --acse-timeout S     seconds to wait for the answer to the association request and to its
                       release (30 by default)
  --dimse-timeout S    seconds to wait for each message, while the association is established
                       (60 by default)
  --format text        a line per instance, `C-STORE <UID>: <status>`, then for one stored
                       `, stored in <file>` or `, kept the existing <file>`; a line per Pending
                       response, `<n> remaining, <n> completed, <n> failed, <n> warning`, then
                       `<status>; <numbers>` and `failed: <UID>` lines; a failure on stderr as
                       `dcmkit get: <kind>: <detail>` (the default)
  --format json        a JSON object per line: {\"event\":\"stored\"} with sop_class,
                       sop_instance, transfer_syntax, status, error_comment, and for a
                       stored instance path, its file, kept, true where the existing file
                       was kept, and malformed_sop_instance, why its UID is malformed;
                       {\"event\":\"progress\"} with remaining, completed, failed, warning;
                       {\"event\":\"cancel\"} with signal; {\"event\":\"error\"} with message; then
                       {\"event\":\"summary\"} with result, peer, ae_title, called_ae, model,
                       level, output_dir, received, status, error_comment, counts,
                       failed_instances, refused_sop_classes, rejection, abort, message
  -h, --help           print this help
  --                   end of options: what follows are the host and the port

A query that breaks the hierarchical rules of PS3.4 §C.4.1.2.1 is a usage error, and so is a
key other than the Unique Keys of the level and of the levels above it, which alone name what
is retrieved (PS3.4 §C.4.2.1.4.1, §C.4.3.1.3.1). An AE title is 1 to 16 characters of
printable ASCII without a backslash; a timeout is a positive decimal number of seconds, such
as 0.5.

Exit status: 0 when the final status is Success, or a Warning without a failed sub-operation; 1
when a sub-operation failed, the status is another, the C-GET was cancelled, or the output
directory cannot be made; 2 for a usage error; 3 when the association was rejected, or accepted
without the GET SOP Class; 4 when it was aborted, the peer broke the protocol or closed the
connection, or the connection failed; 5 when the connection could not be opened (refused,
unreachable, or the host not found); 6 when a timeout ran out.";

/// The most presentation contexts an association has (PS3.8 §9.3.2.2).
const MAX_CONTEXTS: usize = ProposedContext::MAX_CONTEXTS;

/// What the command line asks for.
struct Args {
    /// The association and the query.
    common: qr::Args,
    /// The directory, and what is received.
    storage: StorageArgs,
    /// The presentation contexts and roles to propose.
    contexts: GetContexts,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit get: {message}\n{USAGE}"))
}

/// The presentation contexts and roles `storage` asks for, for the C-GET of the `common` query,
/// or the message of the usage error for more than an association can have.
fn contexts(common: &qr::Args, storage: &StorageArgs) -> Result<GetContexts, String> {
    let mut contexts = GetContexts::new().with_models([common.query.model()]);
    let sop_classes: Vec<Uid> = storage
        .sop_classes
        .clone()
        .unwrap_or_else(|| GetContexts::DEFAULT_STORAGE_SOP_CLASSES.to_vec());
    contexts = match &storage.transfer_syntaxes {
        None => contexts.with_storage_sop_classes(sop_classes),
        Some(transfer_syntaxes) => {
            let wanted = 1 + sop_classes.len() * transfer_syntaxes.len();
            if wanted > MAX_CONTEXTS {
                return Err(format!(
                    "{} SOP Classes in {} transfer syntaxes need {wanted} presentation \
                     contexts, more than the {MAX_CONTEXTS} of an association: name fewer with \
                     --sop-classes",
                    sop_classes.len(),
                    transfer_syntaxes.len()
                ));
            }
            let mut contexts = contexts.with_storage_sop_classes([]);
            for sop_class in &sop_classes {
                for transfer_syntax in transfer_syntaxes {
                    contexts = contexts.with_storage_context(*sop_class, [*transfer_syntax]);
                }
            }
            contexts
        }
    };
    match contexts.contexts() {
        Ok(_) => Ok(contexts),
        Err(error) => Err(format!("cannot propose the presentation contexts: {error}")),
    }
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut common = Common::new();
    let mut storage = StorageOptions::default();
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
        if let Some(result) = storage.read(option, &mut args) {
            result.map_err(usage)?;
            continue;
        }
        match common.read(option, &mut args) {
            Some(result) => result.map_err(usage)?,
            None => return Err(usage_error(&format!("unknown option {option}"))),
        }
    }
    let common = common.finish(&operands, Purpose::Retrieve).map_err(usage)?;
    let storage = storage.finish_or(PathBuf::from("."));
    let contexts = contexts(&common, &storage).map_err(usage)?;
    Ok(Args {
        common,
        storage,
        contexts,
    })
}

/// Writes each instance received with the directory's handler, and prints it.
struct Store {
    directory: Directory<Layout>,
    log: Arc<Log>,
    /// Whether an instance is in hand: true while the handler runs.
    in_hand: tokio::sync::watch::Sender<bool>,
}

impl StoreHandler for Store {
    async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
        self.in_hand.send_replace(true);
        let response = self.store_and_log(received).await;
        self.in_hand.send_replace(false);
        response
    }
}

impl Store {
    /// Writes the instance `received`, and prints it; gives the response.
    async fn store_and_log(&self, received: &mut Received<'_>) -> StoreResponse {
        let (response, stored) = write_instance(&self.directory, received).await;
        let request = received.request();
        let comment = response
            .detail
            .error_comment
            .as_ref()
            .map(ToString::to_string);
        self.log.line(
            || {
                let mut line = format!(
                    "C-STORE {}: {}",
                    sop_instance_text(&request.sop_instance),
                    network::store_status_text(response.status)
                );
                if let Some(comment) = &comment {
                    line.push_str(": ");
                    line.push_str(comment);
                }
                if let Some(stored) = &stored {
                    push_stored(&mut line, stored);
                }
                line
            },
            || {
                let mut object = Object::new();
                object
                    .string("event", "stored")
                    .string("sop_class", &request.sop_class.to_string())
                    .string("sop_instance", &sop_instance_text(&request.sop_instance))
                    .string("transfer_syntax", received.transfer_syntax().as_str())
                    .number("status", u64::from(response.status.code()));
                if let Some(comment) = &comment {
                    object.string("error_comment", comment);
                }
                if let Some(stored) = &stored {
                    add_stored(&mut object, stored);
                }
                object.finish()
            },
        );
        response
    }
}

/// What became of the C-GET.
#[derive(Default)]
struct Got {
    /// The final response, if it came.
    response: Option<CGetRsp>,
    /// Its Failed SOP Instance UID List.
    failed: Vec<Name>,
    /// The Storage SOP Classes whose SCP role the peer did not agree.
    refused: Vec<Uid>,
    /// How many instances came.
    received: usize,
    /// Whether a C-CANCEL was sent.
    cancelled: bool,
}

/// What a [`GetError`] makes of the run, and whether the association is over.
fn failure(error: &GetError) -> (Failure, bool) {
    let kind = match error {
        GetError::NotAccepted { .. } => RunError::NotAccepted,
        GetError::Association(error) => RunError::Association(error),
        GetError::Released => RunError::Released,
        GetError::Aborted(abort) => RunError::Aborted(*abort),
        _ => RunError::Other,
    };
    kind.failure("C-GET", error.to_string())
}

/// What comes first while the C-GET runs: a signal, or the next response.
enum Step<T> {
    /// The first signal, once no instance is in hand: send the C-CANCEL.
    Cancel,
    /// A second signal: give up at once.
    Abort,
    /// What `GetRun::next` gave.
    Next(T),
}

/// Waits for a signal that asks something of the run, as [`Step::Cancel`] or [`Step::Abort`]:
/// the first, unless `cancelled` says it was acted on, once no instance is `in_hand`; a second
/// at once. Gives no signal up: the caller takes the first with [`Interrupts::next`].
async fn signal<T>(
    interrupts: &mut Interrupts,
    in_hand: &mut tokio::sync::watch::Receiver<bool>,
    cancelled: bool,
) -> Step<T> {
    if !cancelled {
        interrupts.until(1).await;
        tokio::select! {
            biased;
            () = interrupts.until(2) => return Step::Abort,
            // A handler that is gone has nothing in hand.
            _ = in_hand.wait_for(|busy| !*busy) => return Step::Cancel,
        }
    }
    interrupts.until(2).await;
    Step::Abort
}

/// Sends the C-GET on `association`, writes the instances and prints the progress as they come,
/// until the final response; a signal sends a C-CANCEL, once the instance in hand, if any, is
/// written; a second one gives up at once.
async fn retrieve(
    association: &mut Association<TcpStream>,
    args: &Args,
    store: &Store,
    interrupts: &mut Interrupts,
    in_hand: &mut tokio::sync::watch::Receiver<bool>,
    got: &mut Got,
    ending: &mut Ending,
) -> End {
    let options = GetOptions::new().with_priority(args.common.priority);
    let query = &args.common.query;
    let log = &store.log;
    let mut run = match query_retrieve::get_with(association, query, store, &options).await {
        Ok(run) => run,
        Err(error) => {
            let (failure, over) = failure(&error);
            ending.fail(failure);
            return if over { End::Over } else { End::Release };
        }
    };
    got.refused = run.refused_storage_sop_classes().to_vec();
    loop {
        // `next` is cancel safe while it waits for a message, not while the handler stores an
        // instance, nor while its response is sent: the first signal waits for the handler to
        // end. The response is sent right after it, within the same poll unless the connection
        // cannot take it at once. A second signal gives up at once, the instance in hand too.
        let step = tokio::select! {
            biased;
            step = signal(interrupts, in_hand, got.cancelled) => step,
            next = run.next() => Step::Next(next),
        };
        got.received = run.received();
        match step {
            Step::Abort => return End::Abort,
            Step::Cancel => {
                let signal = interrupts.next().await;
                log.cancelling(signal, "C-GET");
                got.cancelled = true;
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
                got.response = run.response().cloned();
                got.failed = run.failed_instances().to_vec();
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
                    got.response = run.response().cloned();
                    return End::Release;
                }
            }
        }
    }
}

/// Connects, retrieves, and releases the association; prints what comes, and returns the exit
/// status.
async fn run(args: &Args, log: &Arc<Log>, interrupts: &mut Interrupts) -> u8 {
    let common = &args.common;
    let mut ending = Ending::default();
    let mut got = Got::default();
    let output_dir = &args.storage.output_dir;
    let request = args
        .contexts
        .request(common.called_ae, common.ae_title, Implementation::LIBRARY);
    if let Err(error) = std::fs::create_dir_all(output_dir) {
        ending.fail(Failure::new(
            Kind::Failed,
            format!(
                "cannot make the output directory {}: {error}",
                output_dir.display()
            ),
        ));
    } else {
        match request {
            Ok(request) => match qr::connect(common, request, interrupts).await {
                Ok(mut association) => {
                    let (in_hand, mut in_hand_now) = tokio::sync::watch::channel(false);
                    let store = Store {
                        directory: Directory::new(output_dir)
                            .with_collision(args.storage.collision)
                            .with_naming(args.storage.naming)
                            .with_attributes(args.storage.naming.attributes().iter().copied()),
                        log: Arc::clone(log),
                        in_hand,
                    };
                    let end = retrieve(
                        &mut association,
                        args,
                        &store,
                        interrupts,
                        &mut in_hand_now,
                        &mut got,
                        &mut ending,
                    )
                    .await;
                    if let Some(response) = &got.response {
                        let retrieved = retrieved(response, &got.failed);
                        log.text(&retrieved.text(DimseService::Get));
                        retrieved.judge(DimseService::Get, got.cancelled, &mut ending);
                    }
                    qr::end(association, end, interrupts, &mut ending).await;
                }
                Err(failure) => ending.fail(failure),
            },
            Err(error) => ending.fail(Failure::new(Kind::Failed, error.to_string())),
        }
    }
    log.finish(&ending, || {
        let mut object = common.summary_object(ending.kind());
        object
            .string("output_dir", &output_dir.to_string_lossy())
            .number("received", u64::try_from(got.received).unwrap_or(u64::MAX));
        if let Some(response) = &got.response {
            retrieved(response, &got.failed).add_to(&mut object);
        }
        let refused: Vec<String> = got
            .refused
            .iter()
            .map(|uid| {
                let mut text = String::new();
                crate::json::string(&mut text, uid.as_str());
                text
            })
            .collect();
        object.raw("refused_sop_classes", &format!("[{}]", refused.join(",")));
        ending.add_to(&mut object);
        object.finish()
    })
}

/// The final response `response` and its Failed SOP Instance UID List `failed`, as the run reads
/// them.
fn retrieved<'a>(response: &'a CGetRsp, failed: &'a [Name]) -> Retrieved<'a> {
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
            let mut stdout = Stdout::new("dcmkit get");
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
    let log = Arc::new(Log::new("dcmkit get", args.common.format));
    ExitCode::from(qr::block_on("dcmkit get", async |interrupts| {
        run(&args, &log, interrupts).await
    }))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    use dcmkit::net::server::{Server, ServerOptions};
    use dcmkit::parser::Implementation;
    use dcmkit::services::query_retrieve::{
        Get, RetrieveFailure, RetrieveHandler, RetrieveRequest,
    };
    use dcmkit::services::scp::Scp;
    use dcmkit::services::storage::Instance;
    use tokio::sync::Notify;

    use crate::network::{Format, Interrupts};
    use crate::query_retrieve::Log;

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

    /// The summary, the last line of `log`, as JSON.
    fn summary(log: &Log) -> serde_json::Value {
        let lines = log.lines();
        serde_json::from_str(lines.last().expect("a summary")).expect("JSON")
    }

    #[test]
    fn usage_errors_exit_with_2() {
        // Covers: REQ-TOOL-0006
        for (args, message) in [
            (&["h", "1"][..], "needs -k StudyInstanceUID=..."),
            (
                &[
                    "-k",
                    "StudyInstanceUID=1.2.3",
                    "-k",
                    "PatientName",
                    "h",
                    "1",
                ][..],
                "-k PatientName (0010,0010): not a Unique Key",
            ),
        ] {
            let (status, text) = parse(args).err().expect("a usage error");
            assert_eq!(status, 2, "{args:?}");
            assert!(
                text.starts_with(&format!("dcmkit get: {message}")),
                "{args:?}: {text}"
            );
        }
    }

    #[test]
    fn each_sop_class_is_proposed_in_each_transfer_syntax_asked_for() {
        // Covers: REQ-TOOL-0006
        let args = parse(&[
            "--sop-classes",
            "CTImageStorage,MRImageStorage",
            "--transfer-syntaxes",
            "JPEGBaseline8Bit,ExplicitVRLittleEndian",
            "-k",
            "StudyInstanceUID=1.2.3",
            "h",
            "1",
        ])
        .expect("arguments");
        // A context per SOP Class and transfer syntax, and the GET SOP Class's.
        let contexts = args.contexts.contexts().expect("contexts");
        assert_eq!(contexts.len(), 5);
    }

    #[test]
    fn a_signal_sends_a_c_cancel_at_once_and_a_second_one_aborts() {
        // Covers: REQ-TOOL-0006
        if cfg!(miri) {
            return; // Miri cannot open sockets.
        }
        let dir = std::env::temp_dir().join(format!("dcmkit-get-cancel-{}", std::process::id()));
        let runtime = crate::network::runtime().expect("a runtime");
        runtime.block_on(async {
            let server = Server::bind((Ipv4Addr::LOCALHOST, 0), ServerOptions::new())
                .await
                .expect("binds");
            let port = server.local_addr().expect("an address").port().to_string();
            let asked = Arc::new(Notify::new());
            let scp = Scp::new(Implementation::LIBRARY)
                .with_service(Get::new(Waiting(Arc::clone(&asked))));
            let serving = tokio::spawn(server.serve(scp, std::future::pending()));
            let output_dir = dir.to_string_lossy().into_owned();
            let args = parse(&[
                "--dimse-timeout",
                "10",
                "--output-dir",
                &output_dir,
                "-k",
                "StudyInstanceUID=1.2.3",
                "127.0.0.1",
                &port,
            ])
            .expect("arguments");

            for signals_sent in [1, 2] {
                // While it waits for a message, with no instance in hand, the C-CANCEL goes at
                // once: the peer is still selecting the instances.
                let log = Arc::new(Log::kept("dcmkit get", Format::Json));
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
                assert_eq!(status, 1);
                let summary = summary(&log);
                assert_eq!(summary["result"], "cancelled", "{summary}");
                if signals_sent == 1 {
                    let lines = log.lines();
                    assert!(lines[0].contains(r#""event":"cancel""#), "{lines:?}");
                    assert_eq!(summary["status"], 0xFE00, "{summary}");
                    assert_eq!(summary["received"], 0);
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
        });
        runtime.shutdown_background();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
