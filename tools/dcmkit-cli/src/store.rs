//! `dcmkit store` — send files to a peer by C-STORE, as a Storage SCU (PS3.4 Annex B).
//!
//! Usage: `dcmkit store [--ae-title T] [--called-ae T] [--priority low|medium|high]
//! [--stop-on-failure] [--transfer-syntaxes TS[,TS...] [--allow-lossy] [--jpeg-quality 1-100]]
//! [--connect-timeout S] [--acse-timeout S] [--dimse-timeout S] [--format text|json] [--] <host>
//! <port> <path>...`. Each path is a file or a directory. A
//! file is opened with `dcmkit::services::storage::Instance::open`, which reads its File Meta
//! Information (PS3.10 §7.1) and nothing of its data set; the instances are sent with
//! `dcmkit::services::storage::StoreScu`, over as many associations with the application entity at
//! `<host>` and `<port>` as their presentation contexts need (PS3.8 §9.3.2.2), one context per SOP
//! Class and transfer syntax. Each data set is sent as it is stored, byte for byte, in its own
//! transfer syntax (REQ-SVC-0007): an instance whose transfer syntax the peer does not accept for
//! its SOP Class is not sent, unless `--transfer-syntaxes` says what to transcode it into. Every
//! association is released.
//!
//! `--transfer-syntaxes TS[,TS...]` are transfer syntaxes, by UID or registry keyword, the preferred
//! one first (REQ-TOOL-0012): they are proposed for every SOP Class too, and an instance whose own is
//! not accepted is sent as a copy in the first of them that is accepted and can hold its image, as
//! `dcmkit::services::storage::Transcoding` does it; the file is never changed. One that compresses with
//! a loss is taken only with `--allow-lossy`, and the copy then has a new SOP Instance UID.
//! `--jpeg-quality` is the quality of JPEG Baseline, as in `dcmkit conv`. A transfer syntax that is
//! unknown or has no encoder, and either of the other two options without this one, are usage errors.
//! What was sent as a copy is told on the file's line, after its status: `; sent in <transfer
//! syntax>`, for a lossy copy `, compressed with loss, as new SOP Instance UID <uid>`, and then what the
//! conversion noted (`; note: ...`) and the writer warned of (`; warning: ...`). Where the sending
//! of such a copy began, but no valid response to it came, the line is `<path>: no response: <why>; the
//! copy it began to send is in <transfer syntax>`: the association ended, the time ran out, or the peer
//! sent another message or a faulty one instead.
//!
//! A directory is walked, its subdirectories too, the entries of each in the order of their
//! names; a symbolic link to a directory is not followed, one to a file is. A file in a directory
//! without `DICM` after the File Preamble (PS3.10 §7.1), and a DICOMDIR (Media Storage Directory
//! Storage), are skipped: reported, and no failure. A file in a directory that has the prefix but
//! whose File Meta Information cannot be read, an entry or a subdirectory that cannot be read, a
//! file named on the command line that cannot be opened, and a path that cannot be read, are
//! failures (`unreadable`). A file named on the command line is sent whatever it is, if it can be
//! opened.
//!
//! The options `echo` has are the same here: `--ae-title` (our AE title, the calling one,
//! `DCMKIT` by default), `--called-ae` (`ANY-SCP`), `--connect-timeout`, `--acse-timeout`,
//! `--dimse-timeout`, and `--format text|json`. `--priority` is the Priority (0000,0700) of the
//! requests (PS3.7 §9.1.1.1), `medium` by default. `--stop-on-failure` stops at the first
//! instance that is not stored, and reports the rest as not sent (`stopped`); a file that cannot
//! be opened, named or in a directory, stops the run before anything is sent.
//!
//! `--format text`, the default, prints a line per file as it goes, `<path>: <what became of
//! it>`: the status of the C-STORE response as `Success`, or as its class, code and name (PS3.4
//! Table B.2-1), such as `Failure A700H Refused: Out of resources`, with its Error Comment after a
//! colon; `not sent: <why>`; or `skipped: <why>`. A last line counts them: `<n> stored, <n>
//! failed, <n> not sent, <n> skipped`, the stored with `(<n> with a warning)` where some have one.
//! A file whose Media Storage SOP Instance UID (0002,0003) is malformed (PS3.5 §9.1), but still
//! digits and periods, 64 at most, is sent with it as it is stored (REQ-SVC-0007), and its line
//! ends with `; with malformed SOP Instance UID <uid> as stored: <why>`. Another
//! malformed UID is a file that cannot be opened (`unreadable`).
//! It is for people to read, not a stable format to parse. Unless every instance was stored, the
//! failure is on stderr as `dcmkit store: <kind>: <detail>`, the kind one of `failed`,
//! `rejected`, `aborted`, `refused` or `timed out`. `--format json` prints a JSON object (RFC
//! 8259) per line, JSON Lines, and nothing on stderr: for each file as it goes an `instance`
//! event, then a `summary` event; the guide and [`USAGE`] tell their members.
//!
//! `--` ends the options: the arguments after it are the host, the port, and the paths.
//!
//! Output goes through [`crate::out`]; a closed stdout does not change the exit status.
//!
//! Exit status: 0 when every instance was stored, with Success or a Warning (skipped files do not
//! count); 1 when one was not: answered with a Failure, not accepted, not transcoded, not readable,
//! or not sent after `--stop-on-failure`; 2 for a usage error; and as for `echo` when an association could
//! not be established or was lost, before 1, the first one met: 3 when it was rejected; 4 when
//! it was aborted, the peer broke the protocol or closed the connection, or the connection
//! failed; 5 when the connection could not be opened (refused, unreachable, or a host name that
//! does not resolve); 6 when a timeout ran out.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use dcmkit::codecs::Transcoder;
use dcmkit::core::{Uid, UidError};
use dcmkit::dictionary::uids;
use dcmkit::encoding::TransferSyntax;
use dcmkit::net::association::{AssociateError, AssociationError, AssociationOptions, Timer};
use dcmkit::net::dimse::{CStoreRsp, Priority, StatusClass};
use dcmkit::net::negotiation::AeTitle;
use dcmkit::net::pdu::{Abort, AssociateRj};
use dcmkit::parser::Implementation;
use dcmkit::services::storage::{
    Instance, NotSent, StoreError, StoreScu, TranscodeRefusal, TranscodedCopy, Transcoding,
};

use crate::args;
use crate::conv;
use crate::json::Object;
use crate::network::{self, Format};
use crate::out::Stdout;

const USAGE: &str =
    "usage: dcmkit store [--ae-title T] [--called-ae T] [--priority low|medium|high]
                   [--stop-on-failure]
                   [--transfer-syntaxes TS[,TS...] [--allow-lossy] [--jpeg-quality 1-100]]
                   [--connect-timeout S] [--acse-timeout S] [--dimse-timeout S]
                   [--format text|json] [--] <host> <port> <path>...

Sends DICOM files to the application entity at <host> and <port> by C-STORE (PS3.4
Annex B), each data set as it is stored, in its own transfer syntax; one the peer does not
accept is not sent, unless --transfer-syntaxes says what to transcode it into. A malformed SOP
Instance UID that is still digits and periods is sent as it is stored, and reported. A path is
a file or a directory, walked with its subdirectories in the order of the names; in a directory,
a file without the DICM prefix, or a DICOMDIR, is skipped.
It prints a line per file as it goes, and the counts; the text is for people to read, not a
stable format to parse; for that, `--format json` prints a JSON object per line.

  --ae-title T         our AE title, the calling one (DCMKIT by default)
  --called-ae T        the peer's AE title, the called one (ANY-SCP by default)
  --priority P         the priority of the requests: low, medium or high (medium by default)
  --stop-on-failure    stop at the first instance not stored; the rest are not sent
  --transfer-syntaxes TS[,TS...]
                       transcode an instance whose own transfer syntax the peer does not accept
                       into the first of these it accepts that can hold the image; each a UID or
                       a keyword such as JPEGLosslessSV1 or ExplicitVRLittleEndian, the preferred
                       one first; the file is not changed
  --allow-lossy        with --transfer-syntaxes: also into one that compresses with a loss, such
                       as JPEGBaseline8Bit; the copy sent is a new instance with a new SOP
                       Instance UID
  --jpeg-quality 1-100
                       with --transfer-syntaxes: the quality of JPEG Baseline
  --connect-timeout S  seconds to wait for the TCP connection (30 by default)
  --acse-timeout S     seconds to wait for the answer to the association request and to its
                       release (30 by default)
  --dimse-timeout S    seconds to wait for each response, while the association is established
                       (60 by default)
  --format text        a line per file, `<path>: <status>`, `<path>: not sent: <why>`,
                       `<path>: skipped: <why>` or, for a transcoded copy that was being sent
                       but got no valid response, `<path>: no response: <why>`; then the
                       counts; a failure on stderr as `dcmkit store: <kind>: <detail>` (the
                       default)
  --format json        a JSON object per line: per file {\"event\":\"instance\"} with path,
                       sop_class, sop_instance, transfer_syntax, result (stored, warning,
                       failed, not-sent, skipped), status, error_comment, offending_elements,
                       malformed_sop_instance, reason, rejection, abort, message, and of a
                       transcoded one sent_transfer_syntax, sent_sop_instance (a lossy copy's
                       new UID), issues, warnings; then {\"event\":\"summary\"} with
                       result, peer, ae_title, called_ae, counts, message
  -h, --help           print this help
  --                   end of options: what follows are the host, the port and the paths

The reason of a file not sent or skipped is one of not-accepted, unreadable, rejected,
aborted, refused, timeout, association-lost, stopped, protocol, error, not-part-10 and dicomdir;
with --transfer-syntaxes also no-target-accepted, lossy-not-allowed, not-decodable and
transcoding-failed.
An AE title is 1 to 16 characters of printable ASCII without a backslash; a timeout is a
positive decimal number of seconds, such as 0.5.

Exit status: 0 when every instance was stored, with Success or a Warning; 1 when one was not; 2
for a usage error; before 1, the first met of: 3 when an association was rejected; 4 when one
was aborted, the peer broke the protocol or closed the connection, or the connection failed; 5
when the connection could not be opened (refused, unreachable, or the host not found); 6 when a
timeout ran out.";

/// The called AE title unless `--called-ae` gives another.
const DEFAULT_CALLED_AE: AeTitle = match AeTitle::new("ANY-SCP") {
    Ok(title) => title,
    Err(_) => panic!("not an AE title"),
};

/// The default `--connect-timeout`.
const DEFAULT_CONNECT_TIMEOUT: Duration = AssociationOptions::DEFAULT_CONNECT_TIMEOUT;

/// The length of the File Preamble and the `DICM` prefix after it (PS3.10 §7.1).
const PREFIX_LEN: usize = 132;

/// What the command line asks for.
struct Args {
    host: String,
    port: u16,
    ae_title: AeTitle,
    called_ae: AeTitle,
    /// The connect, ARTIM and idle timeouts.
    options: AssociationOptions,
    format: Format,
    priority: Priority,
    stop_on_failure: bool,
    /// `--transfer-syntaxes`, with what goes with it.
    transcoding: Option<Transcoding>,
    /// The files and directories, as given.
    paths: Vec<PathBuf>,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit store: {message}\n{USAGE}"))
}

/// The transcoding `--transfer-syntaxes`, `--allow-lossy` and `--jpeg-quality` ask for, or the message
/// of the usage error.
fn transcoding(
    transfer_syntaxes: Option<&[Uid]>,
    allow_lossy: bool,
    jpeg_quality: Option<u8>,
) -> Result<Option<Transcoding>, String> {
    let Some(transfer_syntaxes) = transfer_syntaxes else {
        let without = |option| Err(format!("{option} needs --transfer-syntaxes"));
        return match (allow_lossy, jpeg_quality) {
            (true, _) => without("--allow-lossy"),
            (_, Some(_)) => without("--jpeg-quality"),
            _ => Ok(None),
        };
    };
    let targets = transfer_syntaxes
        .iter()
        .map(|uid| {
            TransferSyntax::from_uid(uid.as_str())
                .ok_or_else(|| format!("--transfer-syntaxes: unknown transfer syntax {uid}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let transcoder = Transcoder::new(conv::codecs_for(jpeg_quality)?);
    let transcoding = Transcoding::new(transcoder, targets)
        .map_err(|error| format!("--transfer-syntaxes: {error}"))?;
    Ok(Some(transcoding.with_lossy(allow_lossy)))
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut ae_title = network::DEFAULT_AE_TITLE;
    let mut called_ae = DEFAULT_CALLED_AE;
    let mut connect_timeout = DEFAULT_CONNECT_TIMEOUT;
    let mut options = AssociationOptions::new();
    let mut format = Format::Text;
    let mut priority = Priority::Medium;
    let mut stop_on_failure = false;
    let mut transfer_syntaxes = None;
    let mut allow_lossy = false;
    let mut jpeg_quality = None;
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
        } else if option == "--stop-on-failure" {
            stop_on_failure = true;
        } else if option == "--allow-lossy" {
            allow_lossy = true;
        } else if let Some(list) = network::option_value(option, "--transfer-syntaxes", &mut args) {
            let uids = network::parse_uids(&list)
                .map_err(|error| usage_error(&format!("--transfer-syntaxes: {error}")))?;
            transfer_syntaxes = Some(uids);
        } else if let Some(value) = network::option_value(option, "--jpeg-quality", &mut args) {
            jpeg_quality = Some(conv::parse_jpeg_quality(&value).map_err(usage)?);
        } else if let Some(value) = network::option_value(option, "--ae-title", &mut args) {
            ae_title = network::parse_ae_title("--ae-title", &value).map_err(usage)?;
        } else if let Some(value) = network::option_value(option, "--called-ae", &mut args) {
            called_ae = network::parse_ae_title("--called-ae", &value).map_err(usage)?;
        } else if let Some(value) = network::option_value(option, "--priority", &mut args) {
            priority = network::parse_priority(&value).map_err(usage)?;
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
    let transcoding =
        transcoding(transfer_syntaxes.as_deref(), allow_lossy, jpeg_quality).map_err(usage)?;
    if operands.len() < 2 {
        return Err(usage_error("needs a host, a port, and a file or directory"));
    }
    let paths: Vec<PathBuf> = operands
        .split_off(2)
        .into_iter()
        .map(PathBuf::from)
        .collect();
    if paths.is_empty() {
        return Err(usage_error("needs a file or directory to send"));
    }
    if let Some(empty) = paths.iter().find(|path| path.as_os_str().is_empty()) {
        return Err(usage_error(&format!("not a path: {:?}", empty.display())));
    }
    let (host, port) = network::parse_peer(&operands).map_err(usage)?;
    Ok(Args {
        host,
        port,
        ae_title,
        called_ae,
        options: options.with_connect_timeout(Some(connect_timeout)),
        format,
        priority,
        stop_on_failure,
        transcoding,
        paths,
    })
}

/// How the run ended, as the exit status tells it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Every instance stored.
    Success,
    /// An instance not stored.
    Failed,
    /// An association rejected.
    Rejected,
    /// An association aborted or failed.
    Aborted,
    /// A connection that could not be opened.
    Refused,
    /// A timeout that ran out.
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

    /// `result` of the summary in JSON.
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

    /// Whether it is about an association, which comes before [`Kind::Failed`].
    const fn is_association(self) -> bool {
        matches!(
            self,
            Self::Rejected | Self::Aborted | Self::Refused | Self::Timeout
        )
    }
}

/// What became of a file: `result` in JSON.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileResult {
    /// Stored, with Success.
    Stored,
    /// Stored, with a Warning.
    Warning,
    /// Answered with a Failure, or another status that does not say it was stored.
    Failed,
    /// Not sent.
    NotSent,
    /// Skipped: in a directory, and without the `DICM` prefix, or a DICOMDIR.
    Skipped,
}

impl FileResult {
    const fn token(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Warning => "warning",
            Self::Failed => "failed",
            Self::NotSent => "not-sent",
            Self::Skipped => "skipped",
        }
    }
}

/// The report of one file.
struct Entry<'a> {
    path: &'a Path,
    /// The instance, once the file was opened.
    instance: Option<&'a Instance>,
    result: FileResult,
    /// The response, if one came.
    response: Option<&'a CStoreRsp>,
    /// Why it was not sent, or skipped: a token.
    reason: Option<&'static str>,
    /// What went wrong, for people.
    message: Option<String>,
    rejection: Option<AssociateRj>,
    abort: Option<Abort>,
    /// What it makes of the run: `None` for an instance stored or a file skipped.
    kind: Option<Kind>,
    /// Why the SOP Instance UID the request was sent with is malformed, where it is
    /// ([`Outcome::malformed_sop_instance`](dcmkit::services::storage::Outcome::malformed_sop_instance)).
    malformed_sop_instance: Option<UidError>,
    /// The transfer syntax of the transcoded copy that was sent, and what was made of it, where one
    /// was ([`Outcome::transcoded`](dcmkit::services::storage::Outcome::transcoded)).
    copy: Option<(Uid, &'a TranscodedCopy)>,
}

impl<'a> Entry<'a> {
    fn new(path: &'a Path, result: FileResult) -> Self {
        Self {
            path,
            instance: None,
            result,
            response: None,
            reason: None,
            message: None,
            rejection: None,
            abort: None,
            kind: None,
            malformed_sop_instance: None,
            copy: None,
        }
    }

    /// A file not sent, for `reason`, as `message` says, making the run `kind`.
    fn not_sent(path: &'a Path, reason: &'static str, message: String, kind: Kind) -> Self {
        let mut entry = Self::new(path, FileResult::NotSent);
        entry.reason = Some(reason);
        entry.message = Some(message);
        entry.kind = Some(kind);
        entry
    }

    /// A file skipped, for `reason`, as `message` says.
    fn skipped(path: &'a Path, reason: &'static str, message: String) -> Self {
        let mut entry = Self::new(path, FileResult::Skipped);
        entry.reason = Some(reason);
        entry.message = Some(message);
        entry
    }

    /// This entry, of `instance`.
    const fn of(mut self, instance: &'a Instance) -> Self {
        self.instance = Some(instance);
        self
    }
}

/// How many files had each result.
#[derive(Default)]
struct Counts {
    stored: u64,
    warning: u64,
    failed: u64,
    not_sent: u64,
    skipped: u64,
}

/// Where a [`Report`] writes its lines.
enum Sink {
    /// Standard output.
    Stdout(Stdout),
    /// A list, for the tests.
    #[cfg(test)]
    Lines(Vec<String>),
}

impl Sink {
    /// Writes `text`.
    fn write(&mut self, text: &str) {
        match self {
            Self::Stdout(stdout) => stdout.write(text),
            #[cfg(test)]
            Self::Lines(lines) => lines.push(text.to_owned()),
        }
    }

    /// Whether a write failed otherwise than for a closed pipe.
    fn failed(&self) -> bool {
        match self {
            Self::Stdout(stdout) => stdout.failed(),
            #[cfg(test)]
            Self::Lines(_) => false,
        }
    }
}

/// The output of the run, as it goes, and what it adds up to.
struct Report {
    stdout: Sink,
    format: Format,
    counts: Counts,
    /// The first association that failed: what it makes of the run, and why.
    association: Option<(Kind, String)>,
}

impl Report {
    fn new(format: Format) -> Self {
        Self {
            stdout: Sink::Stdout(Stdout::new("dcmkit store")),
            format,
            counts: Counts::default(),
            association: None,
        }
    }

    /// A report that keeps its lines, in text, for the tests.
    #[cfg(test)]
    fn quiet() -> Self {
        Self {
            stdout: Sink::Lines(Vec::new()),
            format: Format::Text,
            counts: Counts::default(),
            association: None,
        }
    }

    /// The lines written so far, for the tests.
    #[cfg(test)]
    fn lines(&self) -> &[String] {
        match &self.stdout {
            Sink::Lines(lines) => lines,
            Sink::Stdout(_) => &[],
        }
    }

    /// Prints `entry`, and counts it.
    fn file(&mut self, entry: &Entry<'_>) {
        let count = match entry.result {
            FileResult::Stored => &mut self.counts.stored,
            FileResult::Warning => &mut self.counts.warning,
            FileResult::Failed => &mut self.counts.failed,
            FileResult::NotSent => &mut self.counts.not_sent,
            FileResult::Skipped => &mut self.counts.skipped,
        };
        *count += 1;
        if let Some(kind) = entry.kind
            && kind.is_association()
            && self.association.is_none()
        {
            let message = entry.message.clone().unwrap_or_default();
            self.association = Some((kind, message));
        }
        let mut line = match self.format {
            Format::Text => entry_text(entry),
            Format::Json => entry_json(entry),
        };
        line.push('\n');
        self.stdout.write(&line);
    }

    /// What the run comes to, and why if it is no success.
    fn outcome(&self) -> (Kind, Option<String>) {
        if let Some((kind, message)) = &self.association {
            return (*kind, Some(message.clone()));
        }
        let not_stored = self.counts.failed + self.counts.not_sent;
        if not_stored > 0 {
            let total = not_stored + self.counts.stored + self.counts.warning;
            let message = format!("{not_stored} of {total} not stored");
            return (Kind::Failed, Some(message));
        }
        (Kind::Success, None)
    }

    /// Prints the summary, and the failure on stderr in text; returns the exit status.
    fn finish(mut self, args: &Args) -> ExitCode {
        let (kind, message) = self.outcome();
        match self.format {
            Format::Text => {
                let counts = &self.counts;
                let stored = counts.stored + counts.warning;
                let warnings = if counts.warning > 0 {
                    format!(" ({} with a warning)", counts.warning)
                } else {
                    String::new()
                };
                self.stdout.write(&format!(
                    "{stored} stored{warnings}, {} failed, {} not sent, {} skipped\n",
                    counts.failed, counts.not_sent, counts.skipped
                ));
                if let Some(message) = &message {
                    eprintln!("dcmkit store: {}: {message}", kind.text());
                }
            }
            Format::Json => {
                let counts = &self.counts;
                let counts = Object::new()
                    .number("stored", counts.stored)
                    .number("warning", counts.warning)
                    .number("failed", counts.failed)
                    .number("not_sent", counts.not_sent)
                    .number("skipped", counts.skipped)
                    .finish();
                let mut object = Object::new();
                object
                    .string("event", "summary")
                    .string("result", kind.token())
                    .string("peer", &network::peer_text(&args.host, args.port))
                    .string("ae_title", args.ae_title.as_str())
                    .string("called_ae", args.called_ae.as_str())
                    .raw("counts", &counts);
                if let Some(message) = &message {
                    object.string("message", message);
                }
                let mut line = object.finish();
                line.push('\n');
                self.stdout.write(&line);
            }
        }
        let status = kind.status();
        if status == 0 && self.stdout.failed() {
            ExitCode::FAILURE
        } else {
            ExitCode::from(status)
        }
    }
}

/// The text of a response: its status and Error Comment.
fn response_text(response: &CStoreRsp) -> String {
    let mut text = network::store_status_text(response.status);
    if let Some(comment) = &response.detail.error_comment {
        text.push_str(": ");
        text.push_str(&comment.to_string());
    }
    text
}

/// An entry as a line of text, without its newline.
fn entry_text(entry: &Entry<'_>) -> String {
    let path = entry.path.display();
    let message = entry.message.as_deref().unwrap_or("");
    let mut text = match (entry.result, entry.response) {
        (_, Some(response)) => format!("{path}: {}", response_text(response)),
        (FileResult::Skipped, _) => format!("{path}: skipped: {message}"),
        // Its request went out, or began to: no telling what the peer has of it.
        _ if entry.copy.is_some() => format!("{path}: no response: {message}"),
        _ => format!("{path}: not sent: {message}"),
    };
    if let (Some(why), Some(instance)) = (entry.malformed_sop_instance, entry.instance) {
        let uid = sop_instance_text(instance);
        text = format!("{text}; with malformed SOP Instance UID {uid} as stored: {why}");
    }
    if let Some((transfer_syntax, copy)) = entry.copy {
        text.push_str(match entry.response {
            Some(_) => "; sent in ",
            None => "; the copy it began to send is in ",
        });
        text.push_str(&conv::syntax_name(transfer_syntax.as_str()));
        if let Some(new) = copy.sop_instance {
            text.push_str(", compressed with loss, as new SOP Instance UID ");
            text.push_str(new.as_str());
        }
        for issue in &copy.issues {
            text.push_str("; note: ");
            text.push_str(&issue.to_string());
        }
        for warning in &copy.warnings {
            text.push_str("; warning: ");
            text.push_str(&warning.to_string());
        }
    }
    text
}

/// The SOP Instance UID of `instance` as text: a malformed one too is digits and periods.
fn sop_instance_text(instance: &Instance) -> String {
    String::from_utf8_lossy(instance.sop_instance().as_bytes()).into_owned()
}

/// `values` as a JSON array of strings.
fn json_strings<T: ToString>(values: &[T]) -> String {
    let values: Vec<String> = values
        .iter()
        .map(|value| {
            let mut text = String::new();
            crate::json::string(&mut text, &value.to_string());
            text
        })
        .collect();
    format!("[{}]", values.join(","))
}

/// An entry as a JSON object, on one line, without its newline.
fn entry_json(entry: &Entry<'_>) -> String {
    let mut object = Object::new();
    object
        .string("event", "instance")
        .string("path", &entry.path.to_string_lossy());
    if let Some(instance) = entry.instance {
        object
            .string("sop_class", instance.sop_class().as_str())
            .string("sop_instance", &sop_instance_text(instance))
            .string("transfer_syntax", instance.transfer_syntax().as_str());
    }
    object.string("result", entry.result.token());
    if let Some(response) = entry.response {
        object.number("status", u64::from(response.status.code()));
        if let Some(comment) = &response.detail.error_comment {
            object.string("error_comment", &comment.to_string());
        }
        if let Some(tags) = response
            .detail
            .offending_elements
            .as_ref()
            .and_then(|tags| tags.valid())
        {
            object.raw("offending_elements", &json_strings(tags));
        }
    }
    if let Some((transfer_syntax, copy)) = entry.copy {
        object.string("sent_transfer_syntax", transfer_syntax.as_str());
        if let Some(new) = copy.sop_instance {
            object.string("sent_sop_instance", new.as_str());
        }
        if !copy.issues.is_empty() {
            object.raw("issues", &json_strings(&copy.issues));
        }
        if !copy.warnings.is_empty() {
            object.raw("warnings", &json_strings(&copy.warnings));
        }
    }
    if let Some(why) = entry.malformed_sop_instance {
        object.string("malformed_sop_instance", &why.to_string());
    }
    if let Some(reason) = entry.reason {
        object.string("reason", reason);
    }
    if let Some(rejection) = entry.rejection {
        object.raw("rejection", &network::rejection_json(rejection));
    }
    if let Some(abort) = entry.abort {
        object.raw("abort", &network::abort_json(abort));
    }
    if let Some(message) = &entry.message {
        object.string("message", message);
    }
    object.finish()
}

/// Whether the file at `path` has `DICM` after a File Preamble (PS3.10 §7.1).
fn has_dicm_prefix(path: &Path) -> io::Result<bool> {
    let mut prefix = Vec::with_capacity(PREFIX_LEN);
    File::open(path)?
        .take(PREFIX_LEN as u64)
        .read_to_end(&mut prefix)?;
    Ok(prefix.get(128..PREFIX_LEN) == Some(b"DICM".as_slice()))
}

/// The entries of directory `dir`, in the order of their names.
fn sorted_entries(dir: &Path) -> io::Result<Vec<fs::DirEntry>> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

/// The files to send, each with its path, as [`gather`] finds them.
struct Found {
    instances: Vec<(PathBuf, Instance)>,
    /// Whether a path given could not be read.
    unreadable: bool,
}

/// Opens the files the paths given name, and walks the directories; reports what will not be
/// sent.
async fn gather(paths: &[PathBuf], report: &mut Report) -> Found {
    let mut found = Found {
        instances: Vec::new(),
        unreadable: false,
    };
    for path in paths {
        let unreadable =
            |message: String| Entry::not_sent(path, "unreadable", message, Kind::Failed);
        match fs::metadata(path) {
            Err(error) => {
                report.file(&unreadable(format!("cannot read: {error}")));
                found.unreadable = true;
            }
            Ok(metadata) if metadata.is_dir() => {
                if let Err(error) = walk(path, report, &mut found).await {
                    report.file(&unreadable(format!("cannot read the directory: {error}")));
                    found.unreadable = true;
                }
            }
            Ok(_) => match Instance::open(path).await {
                Ok(instance) => found.instances.push((path.clone(), instance)),
                Err(error) => {
                    report.file(&unreadable(format!(
                        "cannot open as a Part-10 file: {error}"
                    )));
                    found.unreadable = true;
                }
            },
        }
    }
    found
}

/// Walks directory `root` and its subdirectories, the entries of each in the order of their
/// names, without following a symbolic link to a directory; adds the Part-10 files that are no
/// DICOMDIR to `found`. A file without the `DICM` prefix, or a DICOMDIR, is reported as skipped;
/// a file with the prefix that cannot be opened, or an entry or a subdirectory that cannot be
/// read, as not sent, and `found` records that. Fails if `root` cannot be read.
async fn walk(root: &Path, report: &mut Report, found: &mut Found) -> io::Result<()> {
    let mut stack = vec![sorted_entries(root)?.into_iter()];
    while let Some(entries) = stack.last_mut() {
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        let path = entry.path();
        let mut unreadable = |message: String| {
            report.file(&Entry::not_sent(&path, "unreadable", message, Kind::Failed));
            found.unreadable = true;
        };
        let is_file = match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => {
                match sorted_entries(&path) {
                    Ok(entries) => stack.push(entries.into_iter()),
                    Err(error) => unreadable(format!("cannot read the directory: {error}")),
                }
                continue;
            }
            // A link is followed to a file, not to a directory.
            Ok(file_type) if file_type.is_symlink() => match fs::metadata(&path) {
                Ok(metadata) => metadata.is_file(),
                Err(error) => {
                    unreadable(format!("cannot read: {error}"));
                    continue;
                }
            },
            Ok(file_type) => file_type.is_file(),
            Err(error) => {
                unreadable(format!("cannot read: {error}"));
                continue;
            }
        };
        if !is_file {
            continue;
        }
        match has_dicm_prefix(&path) {
            Ok(true) => {}
            Ok(false) => {
                report.file(&Entry::skipped(
                    &path,
                    "not-part-10",
                    "not a Part-10 file: no DICM prefix".to_owned(),
                ));
                continue;
            }
            Err(error) => {
                unreadable(format!("cannot read: {error}"));
                continue;
            }
        }
        match Instance::open(&path).await {
            Ok(instance)
                if instance.sop_class().as_str() == uids::MEDIA_STORAGE_DIRECTORY_STORAGE =>
            {
                report.file(
                    &Entry::skipped(&path, "dicomdir", "a DICOMDIR".to_owned()).of(&instance),
                );
            }
            Ok(instance) => found.instances.push((path, instance)),
            Err(error) => unreadable(format!("cannot open as a Part-10 file: {error}")),
        }
    }
    Ok(())
}

/// The entry of a file whose instance was answered with `response`.
fn answered<'a>(path: &'a Path, instance: &'a Instance, response: &'a CStoreRsp) -> Entry<'a> {
    let result = match response.status.class() {
        StatusClass::Success => FileResult::Stored,
        StatusClass::Warning => FileResult::Warning,
        _ => FileResult::Failed,
    };
    let mut entry = Entry::new(path, result).of(instance);
    entry.response = Some(response);
    if result == FileResult::Failed {
        entry.kind = Some(Kind::Failed);
    }
    entry
}

/// The reason of an instance that was not transcoded, a token, and the message.
fn refused(refusal: &TranscodeRefusal) -> (&'static str, String) {
    let message = refusal.to_string();
    match refusal {
        TranscodeRefusal::NoTargetAccepted { .. } => ("no-target-accepted", message),
        TranscodeRefusal::LossyNotAllowed { .. } => (
            "lossy-not-allowed",
            format!("{message}; --allow-lossy allows it"),
        ),
        TranscodeRefusal::NotDecodable { .. } => ("not-decodable", message),
        TranscodeRefusal::Failed { .. } => ("transcoding-failed", message),
        _ => ("error", message),
    }
}

/// The entry of a file whose instance was not sent, for `why`.
fn not_sent<'a>(path: &'a Path, instance: &'a Instance, why: &NotSent, args: &Args) -> Entry<'a> {
    let peer = || network::peer_text(&args.host, args.port);
    let entry =
        |reason, message: String, kind| Entry::not_sent(path, reason, message, kind).of(instance);
    match why {
        NotSent::Store(error) => match error {
            StoreError::NotAccepted { .. } => {
                entry("not-accepted", error.to_string(), Kind::Failed)
            }
            // The data set could not be opened; or it could not be read as it was sent, the
            // file changed or its disk failed, and the association has been aborted, which the
            // instances after it say.
            StoreError::Open(_)
            | StoreError::Association(
                AssociationError::Source(_) | AssociationError::Fragment(_),
            ) => entry("unreadable", error.to_string(), Kind::Failed),
            StoreError::Association(AssociationError::Timeout(_)) => {
                entry("timeout", error.to_string(), Kind::Timeout)
            }
            StoreError::Association(AssociationError::Aborted(abort))
            | StoreError::Aborted(abort) => {
                let mut entry = entry(
                    "aborted",
                    format!(
                        "the peer aborted the association {} before it responded",
                        network::abort_text(*abort)
                    ),
                    Kind::Aborted,
                );
                entry.abort = Some(*abort);
                entry
            }
            // Nothing was sent, and the association goes on.
            StoreError::Association(
                AssociationError::ContextNotAccepted { .. }
                | AssociationError::DataSetMismatch { .. }
                | AssociationError::Command(_),
            ) => entry("error", error.to_string(), Kind::Failed),
            StoreError::Association(_) | StoreError::Released => {
                entry("aborted", error.to_string(), Kind::Aborted)
            }
            StoreError::Unexpected(_)
            | StoreError::MessageIdMismatch { .. }
            | StoreError::Malformed(_) => entry("protocol", error.to_string(), Kind::Failed),
            _ => entry("error", error.to_string(), Kind::Failed),
        },
        // Nothing was sent, and the association goes on.
        NotSent::Transcode(refusal) => {
            let (reason, message) = refused(refusal);
            entry(reason, message, Kind::Failed)
        }
        NotSent::Associate(error) => match error.as_ref() {
            AssociateError::Connect(cause) => entry(
                "refused",
                format!("cannot connect to {}: {cause}", peer()),
                Kind::Refused,
            ),
            AssociateError::Timeout(Timer::Connect) => entry(
                "timeout",
                format!(
                    "connect timeout: no connection to {} within {} s",
                    peer(),
                    args.options
                        .connect_timeout
                        .unwrap_or(DEFAULT_CONNECT_TIMEOUT)
                        .as_secs_f64()
                ),
                Kind::Timeout,
            ),
            AssociateError::Timeout(_) => entry("timeout", error.to_string(), Kind::Timeout),
            AssociateError::Rejected(rejection) => {
                let mut entry = entry(
                    "rejected",
                    network::rejection_text(*rejection),
                    Kind::Rejected,
                );
                entry.rejection = Some(*rejection);
                entry
            }
            AssociateError::Aborted(abort) => {
                let mut entry = entry(
                    "aborted",
                    format!(
                        "the peer aborted the association {}",
                        network::abort_text(*abort)
                    ),
                    Kind::Aborted,
                );
                entry.abort = Some(*abort);
                entry
            }
            // The connection is open: what fails now is the association, or the connection
            // under it.
            other => entry("aborted", other.to_string(), Kind::Aborted),
        },
        // The instance that ended the association has said why, and what it makes of the run.
        NotSent::AssociationLost => entry("association-lost", why.to_string(), Kind::Failed),
        NotSent::Stopped => entry("stopped", why.to_string(), Kind::Failed),
        _ => entry("error", why.to_string(), Kind::Failed),
    }
}

/// Finds the files, sends them, and reports each.
async fn run(args: &Args, report: &mut Report) {
    let found = gather(&args.paths, report).await;
    if found.unreadable && args.stop_on_failure {
        for (path, instance) in &found.instances {
            report.file(&not_sent(path, instance, &NotSent::Stopped, args));
        }
        return;
    }
    let mut scu = StoreScu::new(Implementation::LIBRARY, args.ae_title, args.called_ae)
        .with_priority(args.priority)
        .with_stop_on_failure(args.stop_on_failure)
        .with_association_options(args.options);
    if let Some(transcoding) = &args.transcoding {
        scu = scu.with_transcoding(transcoding.clone());
    }
    let paths: Vec<&Path> = found
        .instances
        .iter()
        .map(|(path, _)| path.as_path())
        .collect();
    let instances = found.instances.iter().map(|(_, instance)| instance.clone());
    let mut run = scu.run((args.host.as_str(), args.port), instances);
    while let Some(outcome) = run.next().await {
        let Some(path) = paths.get(outcome.index) else {
            continue; // every index is one of the instances given
        };
        let mut entry = match &outcome.result {
            Ok(response) => answered(path, &outcome.instance, response),
            Err(why) => not_sent(path, &outcome.instance, why, args),
        };
        entry.malformed_sop_instance = outcome.malformed_sop_instance;
        entry.copy = outcome.transfer_syntax.zip(outcome.transcoded.as_ref());
        report.file(&entry);
    }
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit store");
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
    let mut report = Report::new(args.format);
    match network::runtime() {
        Ok(runtime) => {
            runtime.block_on(run(&args, &mut report));
            // Not dropped: dropping the runtime waits for its blocking threads, and a name lookup
            // that `--connect-timeout` gave up on may still hang in one (`getaddrinfo` cannot be
            // cancelled). The process ends soon anyway, and that thread with it.
            runtime.shutdown_background();
        }
        Err(error) => {
            eprintln!("dcmkit store: cannot start the runtime: {error}");
            return ExitCode::FAILURE;
        }
    }
    report.finish(&args)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use std::fs;
    use std::path::{Path, PathBuf};

    use dcmkit::core::{Tag, Uid};
    use dcmkit::dictionary::{tags, uids};
    use dcmkit::net::association::{AssociateError, AssociationError, Timer};
    use dcmkit::net::dimse::{
        CStoreRq, CStoreRsp, CommandField, ErrorComment, Priority, Status, StatusDetail,
    };
    use dcmkit::net::pdu::{Abort, AssociateRj, RejectResult, RejectSource, UserRejectReason};
    use dcmkit::services::storage::{Instance, NotSent, StoreError};

    use super::{Entry, FileResult, Kind, Report, answered, entry_json, entry_text, not_sent};

    fn associate(error: AssociateError) -> NotSent {
        NotSent::Associate(std::sync::Arc::new(error))
    }

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        super::parse_args(args.iter().map(OsString::from))
    }

    fn parsed(args: &[&str]) -> super::Args {
        parse(args).unwrap_or_else(|(_, message)| panic!("{message}"))
    }

    fn instance() -> Instance {
        let uid = |text: &str| Uid::new(text).expect("a UID");
        Instance::from_encoded(
            uid(uids::CT_IMAGE_STORAGE),
            uid("1.2.826.0.1.3680043.9.9999.545.1"),
            uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
            vec![0; 8],
        )
        .expect("an instance")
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
    fn the_defaults_are_those_documented() {
        // Covers: REQ-TOOL-0006
        let args = parsed(&["localhost", "11112", "a.dcm"]);
        assert_eq!(args.ae_title.as_str(), "DCMKIT");
        assert_eq!(args.called_ae.as_str(), "ANY-SCP");
        assert_eq!(args.priority, Priority::Medium);
        assert!(!args.stop_on_failure);
        assert!(args.transcoding.is_none());
        assert_eq!(args.options.connect_timeout.map(|t| t.as_secs()), Some(30));
        assert_eq!(args.options.artim_timeout.as_secs(), 30);
        assert_eq!(args.options.idle_timeout.map(|t| t.as_secs()), Some(60));
        assert_eq!(args.host, "localhost");
        assert_eq!(args.port, 11112);
        assert_eq!(args.paths, [std::path::PathBuf::from("a.dcm")]);
    }

    #[test]
    fn options_are_read_anywhere_and_paths_after_the_port() {
        // Covers: REQ-TOOL-0006
        let args = parsed(&[
            "--ae-title=SCU",
            "[::1]",
            "--called-ae",
            "SCP",
            "104",
            "--priority",
            "high",
            "--stop-on-failure",
            "a.dcm",
            "--acse-timeout=2",
            "--format",
            "json",
            "--",
            "-b.dcm",
            "dir",
        ]);
        assert_eq!(args.ae_title.as_str(), "SCU");
        assert_eq!(args.called_ae.as_str(), "SCP");
        assert_eq!(args.host, "::1");
        assert_eq!(args.port, 104);
        assert_eq!(args.priority, Priority::High);
        assert!(args.stop_on_failure);
        assert_eq!(args.options.artim_timeout.as_secs(), 2);
        let paths: Vec<_> = args.paths.iter().map(|p| p.to_string_lossy()).collect();
        assert_eq!(paths, ["a.dcm", "-b.dcm", "dir"]);
        assert_eq!(
            parsed(&["--priority=low", "h", "1", "f"]).priority,
            Priority::Low
        );
    }

    #[test]
    fn usage_errors_exit_with_2() {
        // Covers: REQ-TOOL-0006, REQ-TOOL-0012
        for (args, message) in [
            (&[][..], "needs a host, a port, and a file or directory"),
            (
                &["host"][..],
                "needs a host, a port, and a file or directory",
            ),
            (&["host", "104"][..], "needs a file or directory to send"),
            (
                &["host", "0", "f"][..],
                "the port must be a number from 1 to 65535",
            ),
            (&["", "104", "f"][..], "not a host name or address"),
            (&["host", "104", ""][..], "not a path"),
            (
                &["--priority", "urgent", "h", "1", "f"][..],
                "unknown priority urgent",
            ),
            (&["--priority", "h", "1", "f"][..], "unknown priority h"),
            (&["--lossy-uid", "new", "h", "1", "f"][..], "unknown option"),
            (
                &["--transfer-syntaxes", "x", "h", "1", "f"][..],
                "--transfer-syntaxes: neither a UID nor a keyword of the registry: \"x\"",
            ),
            (
                &["--transfer-syntaxes=", "h", "1", "f"][..],
                "--transfer-syntaxes: ",
            ),
            (
                &["--transfer-syntaxes=RLELossless,", "h", "1", "f"][..],
                "--transfer-syntaxes: ",
            ),
            (
                &["--transfer-syntaxes=CTImageStorage", "h", "1", "f"][..],
                "--transfer-syntaxes: unknown transfer syntax 1.2.840.10008.",
            ),
            (
                &["--transfer-syntaxes=RLELossless,JPEG2000", "h", "1", "f"][..],
                "--transfer-syntaxes: there is no encoder for the transfer syntax \
                 1.2.840.10008.",
            ),
            (
                &["--allow-lossy", "h", "1", "f"][..],
                "--allow-lossy needs --transfer-syntaxes",
            ),
            (
                &["--jpeg-quality", "90", "h", "1", "f"][..],
                "--jpeg-quality needs --transfer-syntaxes",
            ),
            (
                &[
                    "--transfer-syntaxes=JPEGBaseline8Bit",
                    "--jpeg-quality=0",
                    "h",
                    "1",
                    "f",
                ][..],
                "JPEG quality 0 is not one of 1 to 100",
            ),
            (
                &["--format", "xml", "h", "1", "f"][..],
                "unknown format xml",
            ),
        ] {
            let (status, text) = parse(args).err().expect("a usage error");
            assert_eq!(status, 2, "{args:?}");
            assert!(
                text.starts_with(&format!("dcmkit store: {message}")),
                "{args:?}: {text}"
            );
        }
        let (status, text) = parse(&["-h"]).err().expect("help");
        assert_eq!(status, 0);
        assert!(text.starts_with("usage: dcmkit store "), "{text}");
    }

    #[test]
    fn a_response_tells_whether_the_instance_was_stored() {
        // Covers: REQ-TOOL-0006
        let instance = instance();
        let path = std::path::Path::new("ct.dcm");
        let sop_instance = instance.sop_instance().uid().expect("a UID");
        let request = CStoreRq::new(1, instance.sop_class(), sop_instance, Priority::Medium);
        for (code, result, kind) in [
            (0x0000, FileResult::Stored, None),
            (0xB000, FileResult::Warning, None),
            (0xA700, FileResult::Failed, Some(Kind::Failed)),
            (0xFF00, FileResult::Failed, Some(Kind::Failed)),
        ] {
            let response = CStoreRsp::answering(&request, Status::from_code(code));
            let entry = answered(path, &instance, &response);
            assert_eq!(entry.result, result, "{code:04X}");
            assert_eq!(entry.kind, kind, "{code:04X}");
        }
        let mut response = CStoreRsp::answering(&request, Status::from_code(0xA700));
        response.detail = StatusDetail::new()
            .with_error_comment(ErrorComment::new("disk full").expect("a comment"))
            .with_offending_elements([dcmkit::dictionary::tags::PIXEL_DATA]);
        let entry = answered(path, &instance, &response);
        assert_eq!(
            entry_text(&entry),
            "ct.dcm: Failure A700H Refused: Out of resources: disk full"
        );
        let json: serde_json::Value = serde_json::from_str(&entry_json(&entry)).expect("JSON");
        assert_eq!(json["event"], "instance");
        assert_eq!(json["path"], "ct.dcm");
        assert_eq!(json["sop_class"], uids::CT_IMAGE_STORAGE);
        assert_eq!(json["transfer_syntax"], uids::EXPLICIT_VR_LITTLE_ENDIAN);
        assert_eq!(json["result"], "failed");
        assert_eq!(json["status"], 0xA700);
        assert_eq!(json["error_comment"], "disk full");
        assert_eq!(
            json["offending_elements"],
            serde_json::json!(["(7FE0,0010)"])
        );
        assert!(json.get("reason").is_none(), "{json}");
        assert!(json.get("malformed_sop_instance").is_none(), "{json}");
    }

    #[test]
    fn a_malformed_sop_instance_uid_sent_as_stored_is_reported() {
        // Covers: REQ-TOOL-0006, REQ-SVC-0007
        let dir = scratch("malformed");
        let path = dir.join("ct.dcm");
        let malformed = "1.2.826.0.1.3680043.9.9999.545..1";
        fs::write(&path, part10_of(uids::CT_IMAGE_STORAGE, malformed)).expect("writes");
        let runtime = crate::network::runtime().expect("a runtime");
        let instance = runtime
            .block_on(Instance::open(&path))
            .expect("an instance");
        let why = instance.malformed_sop_instance().expect("malformed");
        let sop_class = instance.sop_class();
        let request = CStoreRq::new(1, sop_class, sop_class, Priority::Medium);
        let response = CStoreRsp::answering(&request, Status::SUCCESS);
        let mut entry = answered(Path::new("ct.dcm"), &instance, &response);
        entry.malformed_sop_instance = Some(why);
        assert_eq!(
            entry_text(&entry),
            format!(
                "ct.dcm: Success; with malformed SOP Instance UID {malformed} as stored: \
                 empty component at offset 31"
            )
        );
        // Sent, but no response came.
        let mut lost = Entry::not_sent(
            Path::new("ct.dcm"),
            "aborted",
            "the peer released the association before it responded".to_owned(),
            Kind::Aborted,
        )
        .of(&instance);
        lost.malformed_sop_instance = Some(why);
        assert_eq!(
            entry_text(&lost),
            format!(
                "ct.dcm: not sent: the peer released the association before it responded; with \
                 malformed SOP Instance UID {malformed} as stored: empty component at offset 31"
            )
        );
        let json: serde_json::Value = serde_json::from_str(&entry_json(&entry)).expect("JSON");
        assert_eq!(json["sop_instance"], malformed);
        assert_eq!(json["result"], "stored");
        assert_eq!(
            json["malformed_sop_instance"],
            "empty component at offset 31"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn why_an_instance_was_not_sent_has_a_reason_and_an_exit_status() {
        // Covers: REQ-TOOL-0006
        let instance = instance();
        let path = std::path::Path::new("ct.dcm");
        let args = parsed(&["127.0.0.1", "104", "ct.dcm"]);
        let rejection = AssociateRj {
            result: RejectResult::Permanent,
            source: RejectSource::ServiceUser(UserRejectReason::CalledAeTitleNotRecognized),
        };
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        for (why, reason, kind) in [
            (NotSent::Stopped, "stopped", Kind::Failed),
            (NotSent::AssociationLost, "association-lost", Kind::Failed),
            (
                associate(AssociateError::Rejected(rejection)),
                "rejected",
                Kind::Rejected,
            ),
            (
                associate(AssociateError::Connect(refused)),
                "refused",
                Kind::Refused,
            ),
            (
                associate(AssociateError::Timeout(Timer::Connect)),
                "timeout",
                Kind::Timeout,
            ),
            (
                associate(AssociateError::Timeout(Timer::Artim)),
                "timeout",
                Kind::Timeout,
            ),
        ] {
            let entry = not_sent(path, &instance, &why, &args);
            assert_eq!(entry.result, FileResult::NotSent);
            assert_eq!(entry.reason, Some(reason));
            assert_eq!(entry.kind, Some(kind), "{reason}");
        }
        let entry = not_sent(
            path,
            &instance,
            &associate(AssociateError::Rejected(rejection)),
            &args,
        );
        assert_eq!(
            entry_text(&entry),
            "ct.dcm: not sent: rejected-permanent by the service-user: \
             called-AE-title-not-recognized"
        );
        let json: serde_json::Value = serde_json::from_str(&entry_json(&entry)).expect("JSON");
        assert_eq!(json["result"], "not-sent");
        assert_eq!(json["reason"], "rejected");
        assert_eq!(
            json["rejection"]["reason"],
            "called-AE-title-not-recognized"
        );
        assert!(json.get("status").is_none(), "{json}");

        let skipped = Entry::skipped(path, "not-part-10", "no DICM prefix".to_owned());
        assert_eq!(entry_text(&skipped), "ct.dcm: skipped: no DICM prefix");
        assert_eq!(skipped.kind, None);
    }

    /// What a run whose instances were not sent, each for its reason in `whys`, comes to.
    fn outcome_of(whys: &[NotSent]) -> Kind {
        let instance = instance();
        let args = parsed(&["127.0.0.1", "104", "ct.dcm"]);
        let mut report = Report::quiet();
        for why in whys {
            report.file(&not_sent(Path::new("ct.dcm"), &instance, why, &args));
        }
        report.outcome().0
    }

    fn unexpected() -> NotSent {
        NotSent::Store(StoreError::Unexpected(CommandField::C_STORE_RQ))
    }

    #[test]
    fn the_instance_that_ends_an_association_decides_the_exit_status() {
        // Covers: REQ-TOOL-0006
        // The peer sent another message than the response: the run aborts the association, and
        // the instances after it are lost with it, which makes no abort of the peer's.
        assert_eq!(outcome_of(&[unexpected()]), Kind::Failed);
        assert_eq!(
            outcome_of(&[
                unexpected(),
                NotSent::AssociationLost,
                NotSent::AssociationLost
            ]),
            outcome_of(&[unexpected()])
        );
        let aborted = Abort::ServiceUser;
        for (why, kind) in [
            (associate(AssociateError::Aborted(aborted)), Kind::Aborted),
            (NotSent::Store(StoreError::Aborted(aborted)), Kind::Aborted),
            (NotSent::Store(StoreError::Released), Kind::Aborted),
            (
                NotSent::Store(StoreError::Association(AssociationError::Closed)),
                Kind::Aborted,
            ),
            (
                NotSent::Store(StoreError::Association(AssociationError::Timeout(
                    Timer::Idle,
                ))),
                Kind::Timeout,
            ),
        ] {
            let kind_alone = outcome_of(&[why]);
            assert_eq!(kind_alone, kind);
        }
        // An association lost after a real failure has the failure's status.
        assert_eq!(
            outcome_of(&[
                NotSent::Store(StoreError::Released),
                NotSent::AssociationLost
            ]),
            Kind::Aborted
        );
    }

    #[test]
    fn the_first_association_failure_comes_before_a_failed_instance() {
        // Covers: REQ-TOOL-0006
        let rejection = AssociateRj {
            result: RejectResult::Transient,
            source: RejectSource::ServiceUser(UserRejectReason::NoReasonGiven),
        };
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        let whys = vec![
            NotSent::Stopped,
            associate(AssociateError::Rejected(rejection)),
            associate(AssociateError::Connect(refused)),
        ];
        assert_eq!(outcome_of(&whys), Kind::Rejected);
        assert_eq!(Kind::Rejected.status(), 3);
    }

    /// A data element in Explicit VR Little Endian with a 2-byte length (PS3.5 §7.1.2).
    fn explicit(tag: Tag, vr: [u8; 2], value: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&tag.group.to_le_bytes());
        bytes.extend_from_slice(&tag.element.to_le_bytes());
        bytes.extend_from_slice(&vr);
        let len = u16::try_from(value.len()).expect("fits");
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(value);
        bytes
    }

    /// A Part-10 file of SOP Class `sop_class` (PS3.10 §7.1), with a small data set.
    fn part10(sop_class: &str) -> Vec<u8> {
        part10_of(sop_class, "1.2.826.0.1.3680043.9.9999.545.1")
    }

    /// [`part10`], of SOP Instance `sop_instance`, as it is stored.
    fn part10_of(sop_class: &str, sop_instance: &str) -> Vec<u8> {
        let mut meta = Vec::new();
        for (tag, uid) in [
            (tags::MEDIA_STORAGE_SOP_CLASS_UID, sop_class),
            (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, sop_instance),
            (tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN),
        ] {
            let mut value = uid.as_bytes().to_vec();
            if value.len() % 2 == 1 {
                value.push(0);
            }
            meta.extend(explicit(tag, *b"UI", &value));
        }
        let length = u32::try_from(meta.len()).expect("fits").to_le_bytes();
        let mut bytes = vec![0; 128];
        bytes.extend_from_slice(b"DICM");
        bytes.extend(explicit(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            *b"UL",
            &length,
        ));
        bytes.extend(meta);
        bytes.extend(explicit(tags::PATIENT_ID, *b"LO", b"ID42"));
        bytes
    }

    /// An empty directory of its own for test `name`.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("dcmkit-store-unit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("makes the directory");
        dir
    }

    /// What walking `root` finds: the files to send, relative to `root` with `/` between the
    /// components, the lines it reports, and whether a file could not be read.
    fn walked(root: &Path) -> (Vec<String>, Vec<String>, bool) {
        let runtime = crate::network::runtime().expect("a runtime");
        let mut report = Report::quiet();
        let found = runtime.block_on(super::gather(&[root.to_path_buf()], &mut report));
        let relative = |path: &Path| {
            path.strip_prefix(root)
                .expect("in the tree")
                .to_string_lossy()
                .replace('\\', "/")
        };
        let sent = found
            .instances
            .iter()
            .map(|(path, _)| relative(path))
            .collect();
        let lines = report
            .lines()
            .iter()
            .map(|line| {
                line.replace(&*root.to_string_lossy(), "")
                    .replace('\\', "/")
            })
            .collect();
        (sent, lines, found.unreadable)
    }

    #[test]
    fn a_walk_skips_files_without_the_prefix_and_dicomdirs_only() {
        // Covers: REQ-TOOL-0006
        let root = scratch("walk");
        fs::create_dir_all(root.join("a")).expect("makes the directory");
        fs::write(root.join("a").join("1.dcm"), part10(uids::CT_IMAGE_STORAGE)).expect("writes");
        fs::write(root.join("b.txt"), b"not DICOM").expect("writes");
        fs::write(
            root.join("DICOMDIR"),
            part10(uids::MEDIA_STORAGE_DIRECTORY_STORAGE),
        )
        .expect("writes");
        fs::write(root.join("z.dcm"), part10(uids::CT_IMAGE_STORAGE)).expect("writes");
        let (sent, lines, unreadable) = walked(&root);
        assert_eq!(sent, ["a/1.dcm", "z.dcm"]);
        assert_eq!(
            lines,
            [
                "/DICOMDIR: skipped: a DICOMDIR\n",
                "/b.txt: skipped: not a Part-10 file: no DICM prefix\n"
            ]
        );
        assert!(!unreadable);

        // `DICM`, and a File Meta Information that cannot be read: a failure.
        let mut broken = vec![0; 128];
        broken.extend_from_slice(b"DICM\x02\x00");
        fs::write(root.join("d.dcm"), broken).expect("writes");
        let (sent, lines, unreadable) = walked(&root);
        assert_eq!(sent, ["a/1.dcm", "z.dcm"]);
        assert!(
            lines[2].starts_with("/d.dcm: not sent: cannot open as a Part-10 file: "),
            "{lines:?}"
        );
        assert!(unreadable);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_walk_follows_links_to_files_not_to_directories() {
        // Covers: REQ-TOOL-0006
        use std::os::unix::fs::symlink;

        let root = scratch("links");
        fs::write(root.join("ct.dcm"), part10(uids::CT_IMAGE_STORAGE)).expect("writes");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).expect("makes the directory");
        symlink("..", sub.join("loop")).expect("links");
        symlink("../ct.dcm", sub.join("link.dcm")).expect("links");
        let (sent, lines, unreadable) = walked(&sub);
        assert_eq!(sent, ["link.dcm"]);
        assert!(lines.is_empty(), "{lines:?}");
        assert!(!unreadable);
        let (sent, _, _) = walked(&root);
        assert_eq!(sent, ["ct.dcm", "sub/link.dcm"]);
        let _ = fs::remove_dir_all(&root);
    }
}
