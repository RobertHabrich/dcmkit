//! `dcmkit listen` — be the peer that answers: a Verification SCP that answers C-ECHO, and with
//! `--output-dir` a Storage SCP that writes what it receives into a directory.
//!
//! Usage: `dcmkit listen [--ae-title T] [--require-called-ae] [--bind ADDR] [--acse-timeout S]
//! [--dimse-timeout S] [--shutdown-deadline S] [--max-associations-per-peer N]
//! [--max-association-duration S] [--output-dir DIR [--sop-classes AS[,AS...]]
//! [--transfer-syntaxes TS[,TS...]] [--on-collision replace|keep|unique]
//! [--naming LAYOUT]] [--format text|json]
//! [--] <port>`. It listens on `<port>` of `--bind`
//! (`0.0.0.0` by default; port 0 lets the operating system choose one) with the server of
//! `dcmkit::net::server`, accepts associations that propose the Verification SOP Class (PS3.4
//! Annex A) in Implicit VR Little Endian or Explicit VR Little Endian, and answers each C-ECHO
//! request with Success (PS3.7 §9.1.5), refusing any other request, as
//! `dcmkit::services::scp::Scp` does with its defaults. Our AE title is `--ae-title`
//! (`DCMKIT` by default), 1 to 16 characters of printable ASCII without a backslash (PS3.8
//! §9.3.2). It answers to any called AE title, unless `--require-called-ae` is given: then a
//! request that calls another title than ours is rejected as rejected-permanent by the
//! service-user, called-AE-title-not-recognized (PS3.8 §9.3.4).
//!
//! `--output-dir DIR` adds the Storage SCP (PS3.4 Annex B), `dcmkit::services::storage::Storage`
//! with its default handler, `dcmkit::services::storage::Directory`: it accepts the Storage SOP
//! Classes of the registry, retired ones included, in every transfer syntax of the registry, and
//! writes each instance received into `DIR`, made if it does not exist, as a Part-10 file named
//! `<SOP Instance UID>.dcm`, with a File Meta Information (PS3.10 §7.1) and the data set as it
//! arrived, byte for byte. A SOP Instance UID that is malformed (PS3.5 §9.1) but still digits and
//! periods, 64 at most (PS3.5 Table 6.2-1), names its file by its bytes as received, `.dcm`
//! after them, whatever the layout of `--naming`; any other malformed one is refused with
//! Invalid SOP Instance, 0117H, and nothing is written. `--sop-classes` accepts only the SOP
//! Classes it names, and `--transfer-syntaxes` only the transfer syntaxes it names, the preferred
//! one first; each is a UID or a keyword of the registry (PS3.6 Annex A). A UID the registry
//! names as something else, such as the Verification SOP Class among the SOP Classes, is a usage
//! error; one it does not name, a private one, is taken as it is. A presentation context of
//! another SOP Class or in other transfer syntaxes is not accepted (PS3.8 §9.3.3.2), so the
//! peer cannot send such an instance. `--on-collision` says what is done when the file exists
//! already: `replace` it (the default), `keep` it and drop the instance received (answered with
//! Success all the same), or write a `unique` name, `<name>-1.dcm` and so on. `--naming` says
//! where under `DIR` a file goes: `flat` (the default, `<SOP Instance UID>.dcm`), `sop-class`
//! (`<SOP Class UID>/<uid>.dcm`), `calling-ae`, `called-ae` (`<AE title>/<uid>.dcm`) or
//! `calling-ae-sop-class` (`<calling AE title>/<SOP Class UID>/<uid>.dcm`), `study`
//! (`<Study Instance UID>/<uid>.dcm`) or `patient` (`<Patient's Name>/<uid>.dcm`); an AE title
//! or a Patient's Name is escaped to a safe directory name, and the last two read the start of
//! the data set, at most 1 MiB, to find the attribute: where it is absent, not a UID for
//! `study`, blank or too long a name for `patient`, or the read ran past the 1 MiB, the file goes
//! to `unsorted/` (see `listen_naming`). These four options need `--output-dir`. Without it,
//! `listen` is the Verification SCP alone.
//!
//! The timeouts are positive decimal numbers of seconds: `--acse-timeout` (30 by default), the
//! ARTIM timer of each association, for the request to come and for the peer to close the
//! connection (PS3.8 §9.1.5), and `--dimse-timeout` (60) for the peer while the association is
//! established (`AssociationOptions::idle_timeout`).
//!
//! Each peer, by its IP address, may hold 8 associations at once, `--max-associations-per-peer`
//! if given, `0` for no limit of its own (`ServerOptions::max_associations_per_peer`); a
//! connection beyond that is rejected as rejected-transient by the service-provider,
//! local-limit-exceeded (PS3.8 §9.3.4), as one beyond the 32 associations of the server is. Hosts
//! behind one NAT gateway share an address, and so the limit. `--max-association-duration`, a
//! positive number of seconds, aborts an association that has lasted as long since it was
//! established (`ServerOptions::max_association_duration`); by default an association may last
//! for ever.
//!
//! It prints a line per event, as it happens: `listening on <address> as <AE title>` first,
//! with the address bound (and `, storing into <DIR>` with `--output-dir`), then for each
//! connection, by its number, `[n] <peer> opened: <calling> -> <called>`, `[n] C-ECHO: Success`,
//! `[n] C-STORE <SOP Instance UID>: <status>` (the status as `dcmkit store` prints it, and the
//! Error Comment; for an instance stored, `, stored in <file>` follows, or `, kept the existing
//! <file>` where `--on-collision keep` kept the file that was there and dropped the instance,
//! with `, with malformed SOP Instance UID (<why>)` before it where the UID is malformed),
//! `[n] ended: <how>`, or `[n] <peer> rejected: <why>`, `[n] <peer> connection
//! failed: <why>`, and `accept failed: <why>` for a connection that could not be accepted; and
//! `shutting down (<signal>)` once asked to stop, and `shutting down at once (<signal>)` when
//! asked again. The text is for people to read, not a stable format to parse; for that,
//! `--format json` prints a JSON object (RFC 8259) per line, JSON Lines, with `event` one of
//! `listening`, `opened`, `echo`, `stored`, `rejected`, `ended`, `connection_failed`,
//! `accept_failed`, `shutdown` and `shutdown_at_once`, the connection's `connection` and
//! `peer`, and the event's own fields. A `stored` event of an instance stored has `path`, the
//! file, and `kept`, `true` where it was there already and was kept, and, where its SOP Instance
//! UID is malformed, `malformed_sop_instance`, why; one that was not stored has none of them.
//! A malformed SOP Instance UID that is digits and periods is printed as it is, in text and in
//! `sop_instance`; any other is escaped, in quotes. The file is `DIR`, as it was given, joined
//! with the path `--naming` gives, or the numbered name `--on-collision unique` took; separators
//! are the platform's, and `DIR`'s own stay as given. What is not Unicode in it is printed as
//! U+FFFD. An event or a reason that a later version of `dcmkit::net` adds, which this command
//! does not know, is printed as `other` (in text, its `Debug` form; in JSON, `"event":"other"`
//! or `"reason":"other"` with a `message`).
//!
//! Ctrl-C stops it, everywhere; and SIGTERM on Unix, Ctrl-Break and closing the console on
//! Windows. It then stops accepting connections, lets the associations still open end, for at
//! most the shutdown deadline, 10 seconds unless `--shutdown-deadline` gives another, after
//! which it aborts them, and exits with status 0, as
//! `dcmkit::net::server::Server::serve_with_abort` shuts down. `--shutdown-deadline` is a number
//! of seconds, `0` included, which aborts the associations at once, without waiting for any.
//! A second signal while it waits ends the wait: every association still open is aborted
//! with an A-ABORT at once, as at the deadline, and the exit status is 1, whenever a second
//! signal was received during the shutdown. The second signal is logged as
//! `shutting down at once (<signal>)`, whatever the first was. Closing the console on Windows
//! gives the process only about 5 seconds before Windows ends it, whatever the deadline, and
//! there is no second signal to give then: associations still open may not get their time.
//!
//! `--` ends the options: the argument after it is the port.
//!
//! Output goes through [`crate::out`]; a closed stdout does not stop the server.
//!
//! Exit status: 0 after a shutdown asked for by a signal; 1 when a second signal was received during the
//! shutdown, when it cannot listen (the address cannot be bound or resolved, or the signals cannot
//! be handled), the output directory cannot be made, or a write to stdout failed
//! otherwise than for a closed pipe; 2 for a usage error.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::dictionary::UidEntry;
use dcmkit::net::association::{Association, AssociationOptions};
use dcmkit::net::dimse::{CEchoRq, Status};
use dcmkit::net::negotiation::{AeTitle, Answer, AssociationRequest, Name};
use dcmkit::net::server::{
    Connection, EndReason, Handler, RejectReason, Server, ServerEvent, ServerOptions, Shutdown,
};
use dcmkit::parser::Implementation;
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{
    Collision, Directory, Placement, Received, Storage, StoreHandler, StoreResponse, Stored,
};
use dcmkit::services::verification::{EchoHandler, Verification};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::args;
use crate::json::Object;
use crate::listen_naming::Layout;
use crate::network::{self, Format};
use crate::out::Stdout;

const USAGE: &str = "usage: dcmkit listen [--ae-title T] [--require-called-ae] [--bind ADDR]
                    [--acse-timeout S] [--dimse-timeout S] [--shutdown-deadline S]
                    [--max-associations-per-peer N] [--max-association-duration S]
                    [--output-dir DIR [--sop-classes AS[,AS...]]
                    [--transfer-syntaxes TS[,TS...]] [--on-collision replace|keep|unique]
                    [--naming LAYOUT]] [--format text|json] [--] <port>

Listens on <port> as a Verification SCP: accepts associations that propose the Verification SOP
Class and answers each C-ECHO request with Success (PS3.7 §9.1.5). With --output-dir it is a
Storage SCP too (PS3.4 Annex B): it accepts the Storage SOP Classes and writes each instance it
receives into DIR as a Part-10 file, <SOP Instance UID>.dcm, its data set as it arrived; a
malformed SOP Instance UID that is still digits and periods names the file as it is, and is
reported. It prints a line per event, the first one the address it listens on; the text is for
people to read, not a stable format to parse; for that, `--format json` prints a JSON object per
line. The line of a stored instance names its file, and says when an existing file was kept.
Ctrl-C stops it (and SIGTERM on Unix, Ctrl-Break or closing the console on Windows): the
associations still open get 10 seconds to end (a closed console on Windows gives only about 5
before Windows ends the process); a second signal aborts them at once, and the status is 1.

  --ae-title T         our AE title (DCMKIT by default)
  --require-called-ae  reject a request that calls another AE title than ours; by default any
                       called AE title is answered
  --bind ADDR          the address to listen on (0.0.0.0 by default); port 0 lets the
                       operating system choose a port
  --acse-timeout S     seconds to wait for the association request, and for the peer to close
                       the connection after the association (30 by default)
  --dimse-timeout S    seconds to wait for the peer while the association is established (60
                       by default)
  --shutdown-deadline S
                       seconds the associations still open get to end after Ctrl-C or SIGTERM
                       before they are aborted (10 by default); 0 aborts them at once
  --max-associations-per-peer N
                       associations one peer address may hold at once (8 by default); 0 for
                       no limit, as hosts behind one NAT gateway share an address
  --max-association-duration S
                       seconds an association may last once established, after which it is
                       aborted (no limit by default)
  --output-dir DIR     be a Storage SCP too, and write what is received into DIR, made if it
                       does not exist
  --sop-classes AS,... with --output-dir: accept only these SOP Classes, UIDs or keywords of
                       the registry, such as CTImageStorage (every Storage SOP Class of the
                       registry by default); a UID the registry names that is no Storage SOP
                       Class is refused, a private one is taken
  --transfer-syntaxes TS,...
                       with --output-dir: accept the SOP Classes only in these transfer
                       syntaxes, the preferred one first (every one of the registry by default);
                       a UID the registry names that is no transfer syntax is refused
  --on-collision C     with --output-dir, where the file exists already: replace it, keep it
                       and drop the instance, or write a unique name (replace by default)
  --naming L           with --output-dir, where under DIR a file goes: flat (the default,
                       <SOP Instance UID>.dcm), sop-class (<SOP Class UID>/), calling-ae or
                       called-ae (<AE title>/, the title escaped: every character but letters,
                       digits, _ and - becomes %XX), calling-ae-sop-class
                       (<calling AE title>/<SOP Class UID>/), study (<Study Instance UID>/),
                       or patient (<Patient's Name>/, the whole value escaped as a title is,
                       but letters and digits of any script stay); study and patient read the
                       start of the data set, and use unsorted/ where the attribute is absent
                       or unusable, or not found within 1 MiB
  --format text        a line per event, such as `[1] C-ECHO: Success` (the default)
  --format json        a JSON object per event and line: event (listening, opened, echo,
                       stored, rejected, ended, connection_failed, accept_failed, shutdown,
                       shutdown_at_once),
                       connection, peer, and the event's own fields; a stored instance has
                       path, its file, and kept, true where the existing file was kept, and
                       malformed_sop_instance, why its SOP Instance UID is malformed, if it is
  -h, --help           print this help
  --                   end of options: what follows is the port

An AE title is 1 to 16 characters of printable ASCII without a backslash; a timeout is a
positive decimal number of seconds, such as 0.5 (--shutdown-deadline may be 0 too).

Exit status: 0 after a shutdown by a signal; 1 when a second signal was received during the
shutdown, or when it cannot listen on the address, cannot handle the signals, or cannot make the output directory;
2 for a usage error.";

/// The address listened on unless `--bind` gives another.
const DEFAULT_BIND: &str = "0.0.0.0";

/// What the command line asks for.
struct Args {
    port: u16,
    bind: String,
    ae_title: AeTitle,
    require_called_ae: bool,
    options: AssociationOptions,
    /// How long the associations still open get at the shutdown.
    shutdown_deadline: Duration,
    /// How many associations one peer address may hold at once, 0 for no limit.
    max_associations_per_peer: usize,
    /// How long an association may last once established, `None` for ever.
    max_association_duration: Option<Duration>,
    format: Format,
    /// The Storage SCP, with `--output-dir`.
    storage: Option<StorageArgs>,
}

/// What the command line asks of the Storage SCP; of `get` too, which is one.
pub(crate) struct StorageArgs {
    /// Where the files go.
    pub(crate) output_dir: PathBuf,
    /// The SOP Classes accepted, unless every Storage SOP Class of the registry.
    pub(crate) sop_classes: Option<Vec<Uid>>,
    /// The transfer syntaxes accepted, the preferred one first, unless every one of the registry.
    pub(crate) transfer_syntaxes: Option<Vec<Uid>>,
    pub(crate) collision: Collision,
    /// How the files are laid out under `output_dir`.
    pub(crate) naming: Layout,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit listen: {message}\n{USAGE}"))
}

/// The options of the Storage SCP, as they are read: `--output-dir`, `--sop-classes`,
/// `--transfer-syntaxes`, `--on-collision` and `--naming`, which `get` shares.
#[derive(Default)]
pub(crate) struct StorageOptions {
    output_dir: Option<PathBuf>,
    sop_classes: Option<Vec<Uid>>,
    transfer_syntaxes: Option<Vec<Uid>>,
    collision: Option<Collision>,
    naming: Option<Layout>,
}

impl StorageOptions {
    /// Reads `option`, and its value from `args`, if it is one of the Storage SCP: `None` if it
    /// is not, the message of the usage error if its value is wrong.
    pub(crate) fn read(
        &mut self,
        option: &str,
        args: &mut impl Iterator<Item = OsString>,
    ) -> Option<Result<(), String>> {
        let needs_directory = || Err("--output-dir needs a directory".to_owned());
        if option == "--output-dir" {
            // A path need not be Unicode.
            return Some(match args.next().filter(|value| !value.is_empty()) {
                Some(value) => {
                    self.output_dir = Some(PathBuf::from(value));
                    Ok(())
                }
                None => needs_directory(),
            });
        }
        if let Some(value) = option.strip_prefix("--output-dir=") {
            if value.is_empty() {
                return Some(needs_directory());
            }
            self.output_dir = Some(PathBuf::from(value));
            return Some(Ok(()));
        }
        if let Some(value) = network::option_value(option, "--sop-classes", args) {
            let uids = registry_kind(
                "--sop-classes",
                &value,
                UidEntry::is_storage_sop_class,
                "Storage SOP Class",
            );
            return Some(uids.map(|uids| self.sop_classes = Some(uids)));
        }
        if let Some(value) = network::option_value(option, "--transfer-syntaxes", args) {
            let uids = registry_kind(
                "--transfer-syntaxes",
                &value,
                UidEntry::is_transfer_syntax,
                "transfer syntax",
            );
            return Some(uids.map(|uids| self.transfer_syntaxes = Some(uids)));
        }
        if let Some(value) = network::option_value(option, "--naming", args) {
            return Some(Layout::parse(&value).map(|layout| self.naming = Some(layout)));
        }
        let value = network::option_value(option, "--on-collision", args)?;
        Some(parse_collision(&value).map(|collision| self.collision = Some(collision)))
    }

    /// The Storage SCP asked for, if `--output-dir` was given, or the message of the usage error
    /// for an option of it given without.
    fn finish(mut self) -> Result<Option<StorageArgs>, String> {
        let Some(output_dir) = self.output_dir.take() else {
            let storage_only = [
                ("--sop-classes", self.sop_classes.is_some()),
                ("--transfer-syntaxes", self.transfer_syntaxes.is_some()),
                ("--on-collision", self.collision.is_some()),
                ("--naming", self.naming.is_some()),
            ];
            return match storage_only.iter().find(|(_, given)| *given) {
                Some((option, _)) => Err(format!("{option} needs --output-dir")),
                None => Ok(None),
            };
        };
        Ok(Some(self.finish_in(output_dir)))
    }

    /// The Storage SCP asked for, writing into `--output-dir` if given, else into `output_dir`.
    pub(crate) fn finish_or(mut self, output_dir: PathBuf) -> StorageArgs {
        let output_dir = self.output_dir.take().unwrap_or(output_dir);
        self.finish_in(output_dir)
    }

    /// The Storage SCP asked for, writing into `output_dir`.
    fn finish_in(self, output_dir: PathBuf) -> StorageArgs {
        StorageArgs {
            output_dir,
            sop_classes: self.sop_classes,
            transfer_syntaxes: self.transfer_syntaxes,
            collision: self.collision.unwrap_or_default(),
            naming: self.naming.unwrap_or_default(),
        }
    }
}

/// The UIDs of the list `value` of option `option`, as [`network::parse_uids`] reads them, each
/// one the registry names (PS3.6 Annex A) a `kind`, as `is_kind` tells; one it does not name, a
/// private one, is taken as it is. Otherwise the message of the usage error.
fn registry_kind(
    option: &str,
    value: &str,
    is_kind: fn(&UidEntry) -> bool,
    kind: &str,
) -> Result<Vec<Uid>, String> {
    let uids = network::parse_uids(value).map_err(|error| format!("{option}: {error}"))?;
    for uid in &uids {
        if let Some(entry) = dcmkit::dictionary::uid(uid.as_str())
            && !is_kind(entry)
        {
            return Err(format!(
                "{option}: {uid} is the {}, not a {kind}",
                entry.name
            ));
        }
    }
    Ok(uids)
}

/// What `--on-collision` names, or the message of the usage error.
fn parse_collision(name: &str) -> Result<Collision, String> {
    match name {
        "replace" => Ok(Collision::Replace),
        "keep" => Ok(Collision::Keep),
        "unique" => Ok(Collision::Unique),
        "" => Err("--on-collision needs replace, keep or unique".to_owned()),
        other => Err(format!("unknown collision policy {other}")),
    }
}

/// The shutdown deadline `value` gives: a number of seconds as [`network::parse_timeout`] reads
/// it, or zero, which aborts the associations at once. Otherwise the message of the usage error.
fn parse_deadline(value: &str) -> Result<Duration, String> {
    if let Ok(timeout) = network::parse_timeout("--shutdown-deadline", value) {
        return Ok(timeout);
    }
    // Zero is spelled with digits and at most one point, all of them zeros.
    let zero = value.bytes().any(|byte| byte == b'0')
        && value.bytes().all(|byte| byte == b'0' || byte == b'.')
        && value.bytes().filter(|byte| *byte == b'.').count() <= 1;
    if zero {
        Ok(Duration::ZERO)
    } else {
        Err(format!(
            "--shutdown-deadline needs a number of seconds, 0 or more, not {value:?}"
        ))
    }
}

/// The number of associations `value` gives for `--max-associations-per-peer`: digits, 0 too.
/// Otherwise the message of the usage error.
fn parse_per_peer(value: &str) -> Result<usize, String> {
    // Digits only: `usize::from_str` takes a leading `+` too.
    let digits = !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    value.parse().ok().filter(|_| digits).ok_or_else(|| {
        format!("--max-associations-per-peer needs a number, 0 or more, not {value:?}")
    })
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut ae_title = network::DEFAULT_AE_TITLE;
    let mut require_called_ae = false;
    let mut bind = DEFAULT_BIND.to_owned();
    let mut options = AssociationOptions::new();
    let defaults = ServerOptions::new();
    let mut shutdown_deadline = defaults.shutdown_deadline;
    let mut max_associations_per_peer = defaults.max_associations_per_peer;
    let mut max_association_duration = defaults.max_association_duration;
    let mut format = Format::Text;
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
        } else if let Some(read) = storage.read(option, &mut args) {
            read.map_err(usage)?;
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
        } else if let Some(value) = network::option_value(option, "--shutdown-deadline", &mut args)
        {
            shutdown_deadline = parse_deadline(&value).map_err(usage)?;
        } else if let Some(value) =
            network::option_value(option, "--max-associations-per-peer", &mut args)
        {
            max_associations_per_peer = parse_per_peer(&value).map_err(usage)?;
        } else if let Some(value) =
            network::option_value(option, "--max-association-duration", &mut args)
        {
            let duration =
                network::parse_timeout("--max-association-duration", &value).map_err(usage)?;
            max_association_duration = Some(duration);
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
    let storage = storage.finish().map_err(usage)?;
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
        shutdown_deadline,
        max_associations_per_peer,
        max_association_duration,
        format,
        storage,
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

/// Writes the instance `received` into `directory`: the response, the one `Directory`'s own
/// `store` gives, and, for an instance stored, the file.
pub(crate) async fn write_instance(
    directory: &Directory<Layout>,
    received: &mut Received<'_>,
) -> (StoreResponse, Option<Stored>) {
    match directory.write(received).await {
        Ok(stored) => (StoreResponse::from(Status::SUCCESS), Some(stored)),
        Err(response) => (response, None),
    }
}

/// Ends the text `line` of an instance stored with its file, and says whether it was kept, and
/// why its SOP Instance UID is malformed, where it is.
pub(crate) fn push_stored(line: &mut String, stored: &Stored) {
    if let Some(why) = stored.malformed_sop_instance {
        let _ = write!(line, ", with malformed SOP Instance UID ({why})");
    }
    let what = if stored.placement == Placement::Kept {
        "kept the existing"
    } else {
        "stored in"
    };
    // The path last: it may hold spaces and commas.
    let _ = write!(line, ", {what} {}", stored.path.display());
}

/// Adds `path`, `kept` and, where the SOP Instance UID is malformed, `malformed_sop_instance` to
/// the JSON `stored` event of an instance stored.
pub(crate) fn add_stored(object: &mut Object, stored: &Stored) {
    object.string("path", &stored.path.to_string_lossy()).raw(
        "kept",
        if stored.placement == Placement::Kept {
            "true"
        } else {
            "false"
        },
    );
    if let Some(why) = stored.malformed_sop_instance {
        object.string("malformed_sop_instance", &why.to_string());
    }
}

/// The Affected SOP Instance UID of a request as text: a UID, or a malformed one that is UI text,
/// digits and periods, as it is; anything else escaped, in quotes, as `Name` shows it.
pub(crate) fn sop_instance_text(name: &Name) -> String {
    if name.is_ui_text() {
        String::from_utf8_lossy(name.as_bytes()).into_owned()
    } else {
        name.to_string()
    }
}

/// Stores each instance with the default handler, and logs it.
struct Stores {
    directory: Directory<Layout>,
    log: Arc<Log>,
}

impl StoreHandler for Stores {
    async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
        let (response, stored) = write_instance(&self.directory, received).await;
        let connection = received.connection();
        let request = received.request();
        let comment = response
            .detail
            .error_comment
            .as_ref()
            .map(ToString::to_string);
        self.log.line(
            || {
                let mut line = format!(
                    "[{}] C-STORE {}: {}",
                    connection.id,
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
                let mut object = event_object("stored", connection);
                object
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

/// The server's handler: the Verification SCP, and the Storage SCP if asked for, with their
/// events logged.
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
        RejectReason::PeerLimitExceeded => (
            "peer_limit_exceeded",
            "too many associations from this peer at once (local-limit-exceeded)".to_owned(),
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
        EndReason::Aborted => ("aborted", "aborted by the handler".to_owned()),
        EndReason::PeerAborted(abort) => (
            "peer_aborted",
            format!("aborted by the peer, {}", network::abort_text(*abort)),
        ),
        EndReason::Failed(error) => ("failed", format!("failed: {error}")),
        EndReason::Panicked => ("panicked", "aborted: the handler failed".to_owned()),
        EndReason::ShutDown => ("shut_down", "aborted at the shutdown".to_owned()),
        EndReason::DurationExceeded => (
            "duration_exceeded",
            "aborted: it lasted as long as an association may".to_owned(),
        ),
        _ => ("other", format!("{reason:?}")),
    }
}

/// The signals are waited for in a task of their own: the first asks the server to shut down, the
/// second to abort at once. Returns what completes at each, whether the second came, and the task.
fn wait_for_signals(
    mut signals: network::Signals,
    log: &Arc<Log>,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Receiver<()>,
    Arc<AtomicBool>,
    tokio::task::JoinHandle<()>,
) {
    let (first_sent, first) = tokio::sync::oneshot::channel::<()>();
    let (second_sent, second) = tokio::sync::oneshot::channel::<()>();
    let forced = Arc::new(AtomicBool::new(false));
    let signals_log = Arc::clone(log);
    let signals_forced = Arc::clone(&forced);
    let waiting = tokio::spawn(async move {
        let signal = signals.recv().await;
        signals_log.line(
            || format!("shutting down ({signal})"),
            || {
                Object::new()
                    .string("event", "shutdown")
                    .string("signal", signal)
                    .finish()
            },
        );
        let _ = first_sent.send(());
        let signal = signals.recv().await;
        signals_forced.store(true, Ordering::SeqCst);
        signals_log.line(
            || format!("shutting down at once ({signal})"),
            || {
                Object::new()
                    .string("event", "shutdown_at_once")
                    .string("signal", signal)
                    .finish()
            },
        );
        let _ = second_sent.send(());
    });
    (first, second, forced, waiting)
}

/// Listens and serves until a signal; returns the exit status.
async fn run(args: &Args) -> u8 {
    let signals = match network::Signals::new() {
        Ok(signals) => signals,
        Err(error) => {
            eprintln!("dcmkit listen: cannot handle signals: {error}");
            return 1;
        }
    };
    let options = ServerOptions::new()
        .with_association(args.options)
        .with_shutdown_deadline(args.shutdown_deadline)
        .with_max_associations_per_peer(args.max_associations_per_peer)
        .with_max_association_duration(args.max_association_duration);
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
    if let Some(storage) = &args.storage
        && let Err(error) = std::fs::create_dir_all(&storage.output_dir)
    {
        eprintln!(
            "dcmkit listen: cannot make the output directory {}: {error}",
            storage.output_dir.display()
        );
        return 1;
    }
    let log = Arc::new(Log {
        stdout: Mutex::new(Stdout::new("dcmkit listen")),
        format: args.format,
    });
    log_listening(&log, args, address);
    let mut scp =
        Scp::new(Implementation::LIBRARY).with_service(Verification::new().with_handler(Echoes {
            log: Arc::clone(&log),
        }));
    if let Some(storage) = &args.storage {
        scp = scp.with_service(storage_service(storage, &log));
    }
    let scp = if args.require_called_ae {
        scp.with_called_ae_titles([args.ae_title])
    } else {
        scp
    };
    let listener = Listener {
        scp,
        log: Arc::clone(&log),
    };
    let (first, second, forced, waiting) = wait_for_signals(signals, &log);
    server
        .serve_with_abort(
            listener,
            async move {
                // A task that ended without a signal is a shutdown as well, not a hang.
                let _ = first.await;
            },
            async move {
                if second.await.is_err() {
                    std::future::pending::<()>().await;
                }
            },
        )
        .await;
    waiting.abort();
    if forced.load(Ordering::SeqCst) {
        return 1;
    }
    u8::from(log.failed())
}

/// Logs the `listening` event: the address bound, and the output directory and layout if any.
fn log_listening(log: &Log, args: &Args, address: std::net::SocketAddr) {
    let storage = args.storage.as_ref();
    let output_dir = storage.map(|storage| &storage.output_dir);
    let naming = storage.map_or(Layout::Flat, |storage| storage.naming);
    log.line(
        || {
            let line = format!("listening on {address} as {}", args.ae_title);
            match output_dir {
                Some(dir) if naming == Layout::Flat => {
                    format!("{line}, storing into {}", dir.display())
                }
                Some(dir) => format!(
                    "{line}, storing into {} named by {}",
                    dir.display(),
                    naming.name()
                ),
                None => line,
            }
        },
        || {
            let mut object = Object::new();
            object
                .string("event", "listening")
                .string("address", &address.to_string())
                .string("ae_title", args.ae_title.as_str());
            if let Some(dir) = output_dir {
                object
                    .string("output_dir", &dir.to_string_lossy())
                    .string("naming", naming.name());
            }
            object.finish()
        },
    );
}

/// The Storage SCP `storage` asks for, logging to `log`.
fn storage_service(storage: &StorageArgs, log: &Arc<Log>) -> Storage<Stores> {
    let directory = Directory::new(&storage.output_dir)
        .with_collision(storage.collision)
        .with_naming(storage.naming)
        .with_attributes(storage.naming.attributes().iter().copied());
    let mut service = Storage::new(Stores {
        directory,
        log: Arc::clone(log),
    });
    if let Some(sop_classes) = &storage.sop_classes {
        service = service.with_sop_classes(sop_classes.iter().copied());
    }
    if let Some(transfer_syntaxes) = &storage.transfer_syntaxes {
        service = service.with_transfer_syntaxes(transfer_syntaxes.iter().copied());
    }
    service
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

    use dcmkit::core::Uid;
    use dcmkit::dictionary::uids;
    use dcmkit::services::storage::Collision;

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
        assert_eq!(args.shutdown_deadline.as_secs(), 10);
        assert_eq!(args.max_associations_per_peer, 8);
        assert_eq!(args.max_association_duration, None);
        assert!(args.storage.is_none());
    }

    #[test]
    fn the_storage_options_are_read_with_the_output_dir() {
        // Covers: REQ-TOOL-0006
        let args = parse(&["--output-dir", "in", "0"]).unwrap_or_else(|(_, m)| panic!("{m}"));
        let storage = args.storage.expect("a Storage SCP");
        assert_eq!(storage.output_dir, std::path::PathBuf::from("in"));
        assert!(storage.sop_classes.is_none());
        assert!(storage.transfer_syntaxes.is_none());
        assert_eq!(storage.collision, Collision::Replace);

        let args = parse(&[
            "--sop-classes",
            &format!("CTImageStorage,{}", uids::MR_IMAGE_STORAGE),
            "--transfer-syntaxes=ExplicitVRLittleEndian",
            "--on-collision",
            "unique",
            "--output-dir=in",
            "0",
        ])
        .unwrap_or_else(|(_, message)| panic!("{message}"));
        let storage = args.storage.expect("a Storage SCP");
        let uid = |text: &str| Uid::new(text).expect("a UID");
        assert_eq!(
            storage.sop_classes,
            Some(vec![
                uid(uids::CT_IMAGE_STORAGE),
                uid(uids::MR_IMAGE_STORAGE)
            ])
        );
        assert_eq!(
            storage.transfer_syntaxes,
            Some(vec![uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)])
        );
        assert_eq!(storage.collision, Collision::Unique);
        // A UID the registry does not name, a private SOP Class or transfer syntax, is taken.
        let private = "1.2.826.0.1.3680043.9.9999.545";
        let args = parse(&[
            "--output-dir",
            "in",
            "--sop-classes",
            private,
            "--transfer-syntaxes",
            private,
            "0",
        ])
        .unwrap_or_else(|(_, message)| panic!("{message}"));
        let storage = args.storage.expect("a Storage SCP");
        assert_eq!(storage.sop_classes, Some(vec![uid(private)]));
        assert_eq!(storage.transfer_syntaxes, Some(vec![uid(private)]));
        for (name, collision) in [("replace", Collision::Replace), ("keep", Collision::Keep)] {
            let args = parse(&["--output-dir", "in", "--on-collision", name, "0"])
                .unwrap_or_else(|(_, message)| panic!("{message}"));
            assert_eq!(
                args.storage.map(|storage| storage.collision),
                Some(collision)
            );
        }
    }

    #[test]
    fn registry_uids_of_another_kind_are_refused() {
        // Covers: REQ-TOOL-0006
        for (option, value, uid, name, kind) in [
            (
                "--sop-classes",
                "CTImageStorage,Verification",
                uids::VERIFICATION,
                "Verification SOP Class",
                "Storage SOP Class",
            ),
            (
                "--sop-classes",
                "ExplicitVRLittleEndian",
                uids::EXPLICIT_VR_LITTLE_ENDIAN,
                "Explicit VR Little Endian",
                "Storage SOP Class",
            ),
            (
                "--transfer-syntaxes",
                "CTImageStorage",
                uids::CT_IMAGE_STORAGE,
                "CT Image Storage",
                "transfer syntax",
            ),
        ] {
            let (status, text) = parse(&["--output-dir", "in", option, value, "0"])
                .err()
                .expect("a usage error");
            assert_eq!(status, 2, "{option} {value}");
            let message = format!("dcmkit listen: {option}: {uid} is the {name}, not a {kind}\n");
            assert!(text.starts_with(&message), "{text}");
        }
    }

    #[test]
    fn the_storage_options_need_the_output_dir() {
        // Covers: REQ-TOOL-0006
        for (args, message) in [
            (
                &["--sop-classes", "CTImageStorage", "0"][..],
                "--sop-classes needs --output-dir",
            ),
            (
                &["--transfer-syntaxes", "ExplicitVRLittleEndian", "0"][..],
                "--transfer-syntaxes needs --output-dir",
            ),
            (
                &["--on-collision", "keep", "0"][..],
                "--on-collision needs --output-dir",
            ),
            (
                &["--output-dir", "", "0"][..],
                "--output-dir needs a directory",
            ),
            (&["--output-dir="][..], "--output-dir needs a directory"),
            (&["0", "--output-dir"][..], "--output-dir needs a directory"),
            (
                &["--output-dir", "in", "--on-collision", "rename", "0"][..],
                "unknown collision policy rename",
            ),
            (
                &["--output-dir", "in", "--sop-classes", "NoSuchThing", "0"][..],
                "--sop-classes: neither a UID nor a keyword of the registry",
            ),
            (
                &["--output-dir", "in", "--transfer-syntaxes", "1.2.", "0"][..],
                "--transfer-syntaxes: not a UID",
            ),
        ] {
            let (status, text) = parse(args).err().expect("a usage error");
            assert_eq!(status, 2, "{args:?}");
            assert!(
                text.starts_with(&format!("dcmkit listen: {message}")),
                "{args:?}: {text}"
            );
        }
    }

    #[test]
    fn the_shutdown_deadline_is_read() {
        // Covers: REQ-TOOL-0005
        for (value, millis) in [("3", 3000), ("0.25", 250), ("0", 0), ("0.0", 0), ("00", 0)] {
            let args = parse(&["--shutdown-deadline", value, "0"])
                .unwrap_or_else(|(_, message)| panic!("{message}"));
            assert_eq!(args.shutdown_deadline.as_millis(), millis, "{value}");
        }
        let args = parse(&["--shutdown-deadline=2", "0"]).expect("parses");
        assert_eq!(args.shutdown_deadline.as_secs(), 2);
        for value in [
            "", ".", "-1", "1e3", "inf", "NaN", "1.2.3", "..", "0..0", "x",
        ] {
            let (status, text) = parse(&["--shutdown-deadline", value, "0"])
                .err()
                .expect("a usage error");
            assert_eq!(status, 2, "{value:?}");
            assert!(
                text.starts_with("dcmkit listen: --shutdown-deadline needs a number of seconds"),
                "{value:?}: {text}"
            );
        }
        let (status, text) = parse(&["--shutdown-deadline"])
            .err()
            .expect("a usage error");
        assert_eq!(status, 2);
        assert!(text.contains("--shutdown-deadline"), "{text}");
    }

    #[test]
    fn the_limits_of_a_peer_are_read() {
        // Covers: REQ-TOOL-0005
        for (value, count) in [("3", 3), ("0", 0), ("00", 0), ("1000", 1000)] {
            let args = parse(&["--max-associations-per-peer", value, "0"])
                .unwrap_or_else(|(_, message)| panic!("{message}"));
            assert_eq!(args.max_associations_per_peer, count, "{value}");
        }
        let args = parse(&["--max-associations-per-peer=2", "0"]).expect("parses");
        assert_eq!(args.max_associations_per_peer, 2);
        for value in ["", "-1", "+1", "1.5", "x", "99999999999999999999999"] {
            let (status, text) = parse(&["--max-associations-per-peer", value, "0"])
                .err()
                .expect("a usage error");
            assert_eq!(status, 2, "{value:?}");
            assert!(
                text.starts_with("dcmkit listen: --max-associations-per-peer needs a number"),
                "{value:?}: {text}"
            );
        }

        for (value, millis) in [("3", 3000), ("0.25", 250), ("3600", 3_600_000)] {
            let args = parse(&["--max-association-duration", value, "0"])
                .unwrap_or_else(|(_, message)| panic!("{message}"));
            assert_eq!(
                args.max_association_duration.map(|d| d.as_millis()),
                Some(millis),
                "{value}"
            );
        }
        let args = parse(&["--max-association-duration=2", "0"]).expect("parses");
        assert_eq!(args.max_association_duration.map(|d| d.as_secs()), Some(2));
        for value in ["", "0", "0.0", "-1", "inf", "x"] {
            let (status, text) = parse(&["--max-association-duration", value, "0"])
                .err()
                .expect("a usage error");
            assert_eq!(status, 2, "{value:?}");
            assert!(
                text.starts_with(
                    "dcmkit listen: --max-association-duration needs a positive number of seconds"
                ),
                "{value:?}: {text}"
            );
        }
        for option in ["--max-associations-per-peer", "--max-association-duration"] {
            let (status, text) = parse(&[option]).err().expect("a usage error");
            assert_eq!(status, 2);
            assert!(text.contains(option), "{text}");
        }
    }

    #[test]
    fn an_association_the_handler_aborted_has_its_own_reason() {
        // Covers: REQ-TOOL-0005
        let (token, text) = super::end_reason(&super::EndReason::Aborted);
        assert_eq!(token, "aborted");
        assert_eq!(text, "aborted by the handler");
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
