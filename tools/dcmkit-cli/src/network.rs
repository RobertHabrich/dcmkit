//! What the network commands, `echo`, `listen`, `probe`, `store`, `find`, `move` and `get`,
//! share: their options, the runtime they run on, the signals that stop them, and how they tell
//! the codes of the DICOM Upper Layer (PS3.8 §9.3) and of DIMSE (PS3.7 Annex C) to people and in
//! JSON.

use std::ffi::OsString;
use std::io;
use std::time::Duration;

use dcmkit::core::Uid;
use dcmkit::net::dimse::{DimseService, Priority, Status};
use dcmkit::net::negotiation::{AeTitle, ContextResult, Name};
use dcmkit::net::pdu::{
    Abort, AbortReason, AcseRejectReason, AssociateRj, PresentationRejectReason, RejectResult,
    RejectSource, UserRejectReason,
};

use crate::json::Object;

/// Our own AE title unless `--ae-title` gives another.
pub(crate) const DEFAULT_AE_TITLE: AeTitle = match AeTitle::new("DCMKIT") {
    Ok(title) => title,
    Err(_) => panic!("not an AE title"),
};

/// What a network command prints.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    /// For people to read.
    Text,
    /// JSON: an object, or a line of one per event.
    Json,
}

/// The format named `name`, or the message of the usage error for it.
pub(crate) fn parse_format(name: &str) -> Result<Format, String> {
    match name {
        "text" => Ok(Format::Text),
        "json" => Ok(Format::Json),
        "" => Err("--format needs text or json".to_owned()),
        other => Err(format!("unknown format {other}")),
    }
}

/// The value of option `name`, given as the next argument (`--ae-title X`) or after `=` in this
/// one (`--ae-title=X`); empty when it is missing or not Unicode. `None` when `option` is not
/// `name`.
pub(crate) fn option_value(
    option: &str,
    name: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Option<String> {
    if option == name {
        let value = args.next().and_then(|value| value.into_string().ok());
        return Some(value.unwrap_or_default());
    }
    option
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='))
        .map(str::to_owned)
}

/// The AE title `value` of option `option`, 1 to 16 characters of printable ASCII without a
/// backslash, spaces around them not counted (PS3.8 §9.3.2), or the message of the usage error.
pub(crate) fn parse_ae_title(option: &str, value: &str) -> Result<AeTitle, String> {
    AeTitle::new(value).map_err(|error| format!("{option} needs an AE title: {error}"))
}

/// The duration `value` of option `option` gives, a positive decimal number of seconds such as
/// `30` or `0.5`, or the message of the usage error.
pub(crate) fn parse_timeout(option: &str, value: &str) -> Result<Duration, String> {
    let message = || format!("{option} needs a positive number of seconds, not {value:?}");
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    // Digits only, so that neither a sign, an exponent, nor `inf` or `NaN` passes.
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.len() + fraction.len() == 0 || !digits(whole) || !digits(fraction) {
        return Err(message());
    }
    let seconds: f64 = value.parse().map_err(|_| message())?;
    match Duration::try_from_secs_f64(seconds) {
        Ok(duration) if !duration.is_zero() => Ok(duration),
        _ => Err(message()),
    }
}

/// The port `value` names, 1 to 65535, or 0 too where `zero` allows it, or the message of the
/// usage error.
pub(crate) fn parse_port(value: &str, zero: bool) -> Result<u16, String> {
    // Digits only: `u16::from_str` takes a leading `+` too.
    let digits = value.bytes().all(|byte| byte.is_ascii_digit());
    match value.parse::<u16>().ok().filter(|_| digits) {
        Some(port) if port > 0 || zero => Ok(port),
        _ => Err(format!(
            "the port must be a number from {} to 65535, not {value:?}",
            u8::from(!zero)
        )),
    }
}

/// The host and the port the operands of a requestor name, `<host> <port>`, an IPv6 address
/// possibly in brackets, or the message of the usage error.
pub(crate) fn parse_peer(operands: &[OsString]) -> Result<(String, u16), String> {
    let [host, port] = operands else {
        return Err("needs a host and a port".to_owned());
    };
    let Some(host) = host.to_str().filter(|host| !host.is_empty()) else {
        return Err(format!(
            "not a host name or address: {}",
            host.to_string_lossy()
        ));
    };
    // An IPv6 address may come in brackets, as in a URL (RFC 3986 §3.2.2).
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
        .to_owned();
    if host.is_empty() {
        return Err("not a host name or address: []".to_owned());
    }
    let port = parse_port(&port.to_string_lossy(), false)?;
    Ok((host, port))
}

/// The peer as the operands name it: `host:port`, an IPv6 address in brackets.
pub(crate) fn peer_text(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The UID `text` names: a UID, or a keyword of the registry (PS3.6 Annex A), such as
/// `CTImageStorage` or `ExplicitVRLittleEndian`; or the message of the usage error.
pub(crate) fn parse_uid(text: &str) -> Result<Uid, String> {
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        return Uid::new(text).map_err(|error| format!("not a UID: {text:?}: {error}"));
    }
    dcmkit::dictionary::uid_by_keyword(text)
        .and_then(|entry| Uid::new(entry.value).ok())
        .ok_or_else(|| format!("neither a UID nor a keyword of the registry: {text:?}"))
}

/// The UIDs of a comma-separated list, each as [`parse_uid`] reads it, none of them empty; or the
/// message of the usage error.
pub(crate) fn parse_uids(text: &str) -> Result<Vec<Uid>, String> {
    text.split(',').map(parse_uid).collect()
}

/// The priority named `name`, or the message of the usage error.
pub(crate) fn parse_priority(name: &str) -> Result<Priority, String> {
    match name {
        "low" => Ok(Priority::Low),
        "medium" => Ok(Priority::Medium),
        "high" => Ok(Priority::High),
        "" => Err("--priority needs low, medium or high".to_owned()),
        other => Err(format!("unknown priority {other}")),
    }
}

/// The signals that stop a network command, registered before it starts, so that none that comes
/// once it has started is missed: Ctrl-C everywhere, and SIGTERM on Unix, Ctrl-Break and closing
/// the console on Windows.
pub(crate) struct Signals {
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
    pub(crate) fn new() -> io::Result<Self> {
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
    pub(crate) async fn recv(&mut self) -> &'static str {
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

/// The signals a requestor has received, counted by a task that waits for them: the first asks
/// the command to cancel its operation, the second to give up at once.
pub(crate) struct Interrupts {
    /// How many signals have come, and the name of the last.
    received: tokio::sync::watch::Receiver<(u32, &'static str)>,
    /// How many of them [`next`](Self::next) has given.
    seen: u32,
}

impl Interrupts {
    /// Registers the [`Signals`], and waits for them in a task of the runtime, which it gives.
    /// Needs the runtime.
    pub(crate) fn listen() -> io::Result<(Self, tokio::task::JoinHandle<()>)> {
        let mut signals = Signals::new()?;
        let (sender, received) = tokio::sync::watch::channel((0, ""));
        let waiting = tokio::spawn(async move {
            loop {
                let name = signals.recv().await;
                sender.send_modify(|(count, last)| {
                    *count += 1;
                    *last = name;
                });
            }
        });
        Ok((Self { received, seen: 0 }, waiting))
    }

    /// Interrupts that come from the sender, for the tests: each call of `send_modify` that adds
    /// one to the count is a signal.
    #[cfg(test)]
    pub(crate) fn manual() -> (tokio::sync::watch::Sender<(u32, &'static str)>, Self) {
        let (sender, received) = tokio::sync::watch::channel((0, ""));
        (sender, Self { received, seen: 0 })
    }

    /// Waits for the next signal not given yet, and names it; for ever once no more can come.
    ///
    /// # Cancel safety
    ///
    /// Cancelled, it loses no signal: the next call gives it.
    pub(crate) async fn next(&mut self) -> &'static str {
        loop {
            let (count, name) = *self.received.borrow_and_update();
            if count > self.seen {
                self.seen += 1;
                return name;
            }
            if self.received.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    /// Waits until `count` signals have come, given by [`next`](Self::next) or not; for ever if
    /// they never do.
    ///
    /// # Cancel safety
    ///
    /// Cancelled, it loses nothing.
    pub(crate) async fn until(&mut self, count: u32) {
        loop {
            if self.received.borrow_and_update().0 >= count {
                return;
            }
            if self.received.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    /// How many signals have come so far, given by [`next`](Self::next) or not.
    pub(crate) fn count(&self) -> u32 {
        self.received.borrow().0
    }
}

/// The runtime a network command runs on: one thread, with the I/O and time drivers.
pub(crate) fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

/// A UID as people read it: its name in the registry (PS3.6 Annex A) and the UID, or the UID
/// alone, or the bytes of a malformed one.
pub(crate) fn uid_text(name: &Name) -> String {
    match name.uid() {
        Some(uid) => match dcmkit::dictionary::uid(uid.as_str()) {
            Some(entry) => format!("{} ({uid})", entry.name),
            None => uid.to_string(),
        },
        None => name.to_string(),
    }
}

/// The name of a C-ECHO status (PS3.7 §9.1.5.1.4), or of its class (PS3.7 Annex C) for a code
/// the C-ECHO service does not name.
pub(crate) fn status_name(status: Status) -> &'static str {
    status.name(DimseService::Echo)
}

/// A C-STORE status as people read it: `Success`, or its class, its code and its name, such as
/// `Failure A700H Refused: Out of resources`, the name left out where it is only that of the
/// class.
pub(crate) fn store_status_text(status: Status) -> String {
    status_text(DimseService::Store, status)
}

/// A status of `service` as people read it: `Success`, or its class, its code and its name for
/// the service (PS3.7 Annex C, PS3.4 Table B.2-1, Table C.4-1 to Table C.4-3), such as
/// `Failure A801H Refused: Move Destination unknown`, the name left out where it is only that of
/// the class.
pub(crate) fn status_text(service: DimseService, status: Status) -> String {
    if status == Status::SUCCESS {
        return "Success".to_owned();
    }
    let class = status.class().name();
    match status.name(service) {
        name if name == class => format!("{class} {status}"),
        name => format!("{class} {status} {name}"),
    }
}

/// The result of a presentation context (PS3.8 §9.3.3.2): `accepted`, or why it was not.
pub(crate) fn context_result(result: &ContextResult) -> String {
    match result {
        ContextResult::Accepted(_) => "accepted".to_owned(),
        ContextResult::UserRejection => "user-rejection".to_owned(),
        ContextResult::NoReason => "no-reason".to_owned(),
        ContextResult::AbstractSyntaxNotSupported => "abstract-syntax-not-supported".to_owned(),
        ContextResult::TransferSyntaxesNotSupported => "transfer-syntaxes-not-supported".to_owned(),
        ContextResult::Other(code) => format!("result {code}"),
    }
}

/// The Result of an A-ASSOCIATE-RJ PDU (PS3.8 §9.3.4).
fn reject_result(result: RejectResult) -> String {
    match result {
        RejectResult::Permanent => "rejected-permanent".to_owned(),
        RejectResult::Transient => "rejected-transient".to_owned(),
        RejectResult::Other(code) => format!("result {code}"),
    }
}

/// The Source of an A-ASSOCIATE-RJ PDU as a token, and as people read it, and its Reason/Diag.
/// (PS3.8 §9.3.4).
fn reject_source(source: RejectSource) -> (String, String, String) {
    let reason = |code| format!("reason {code}");
    match source {
        RejectSource::ServiceUser(why) => (
            "service-user".to_owned(),
            "the service-user".to_owned(),
            match why {
                UserRejectReason::NoReasonGiven => "no-reason-given".to_owned(),
                UserRejectReason::ApplicationContextNameNotSupported => {
                    "application-context-name-not-supported".to_owned()
                }
                UserRejectReason::CallingAeTitleNotRecognized => {
                    "calling-AE-title-not-recognized".to_owned()
                }
                UserRejectReason::CalledAeTitleNotRecognized => {
                    "called-AE-title-not-recognized".to_owned()
                }
                UserRejectReason::Other(code) => reason(code),
            },
        ),
        RejectSource::ProviderAcse(why) => (
            "service-provider-acse".to_owned(),
            "the service-provider (ACSE related function)".to_owned(),
            match why {
                AcseRejectReason::NoReasonGiven => "no-reason-given".to_owned(),
                AcseRejectReason::ProtocolVersionNotSupported => {
                    "protocol-version-not-supported".to_owned()
                }
                AcseRejectReason::Other(code) => reason(code),
            },
        ),
        RejectSource::ProviderPresentation(why) => (
            "service-provider-presentation".to_owned(),
            "the service-provider (Presentation related function)".to_owned(),
            match why {
                PresentationRejectReason::TemporaryCongestion => "temporary-congestion".to_owned(),
                PresentationRejectReason::LocalLimitExceeded => "local-limit-exceeded".to_owned(),
                PresentationRejectReason::Other(code) => reason(code),
            },
        ),
        RejectSource::Other {
            source,
            reason: code,
        } => (
            format!("source {source}"),
            format!("source {source}"),
            reason(code),
        ),
    }
}

/// An A-ASSOCIATE-RJ PDU as people read it, such as `rejected-permanent by the service-user:
/// called-AE-title-not-recognized`.
pub(crate) fn rejection_text(rejection: AssociateRj) -> String {
    let (_, source, reason) = reject_source(rejection.source);
    format!("{} by {source}: {reason}", reject_result(rejection.result))
}

/// An A-ASSOCIATE-RJ PDU as a JSON object: `{"result":…,"source":…,"reason":…}`.
pub(crate) fn rejection_json(rejection: AssociateRj) -> String {
    let (source, _, reason) = reject_source(rejection.source);
    Object::new()
        .string("result", &reject_result(rejection.result))
        .string("source", &source)
        .string("reason", &reason)
        .finish()
}

/// The Source and Reason/Diag. of an A-ABORT PDU (PS3.8 §9.3.8); no reason for the
/// service-user, whose reason is not significant.
fn abort_parts(abort: Abort) -> (String, Option<String>) {
    match abort {
        Abort::ServiceUser => ("service-user".to_owned(), None),
        Abort::ServiceProvider(why) => (
            "service-provider".to_owned(),
            Some(match why {
                AbortReason::NotSpecified => "reason-not-specified".to_owned(),
                AbortReason::UnrecognizedPdu => "unrecognized-PDU".to_owned(),
                AbortReason::UnexpectedPdu => "unexpected-PDU".to_owned(),
                AbortReason::UnrecognizedPduParameter => "unrecognized-PDU parameter".to_owned(),
                AbortReason::UnexpectedPduParameter => "unexpected-PDU parameter".to_owned(),
                AbortReason::InvalidPduParameterValue => "invalid-PDU-parameter value".to_owned(),
                AbortReason::Other(code) => format!("reason {code}"),
            }),
        ),
        Abort::Other { source, reason } => {
            (format!("source {source}"), Some(format!("reason {reason}")))
        }
    }
}

/// An A-ABORT PDU as people read it, such as `by the service-provider: unexpected-PDU`.
pub(crate) fn abort_text(abort: Abort) -> String {
    match abort_parts(abort) {
        (source, Some(reason)) => format!("by the {source}: {reason}"),
        (source, None) => format!("by the {source}"),
    }
}

/// An A-ABORT PDU as a JSON object: `{"source":…,"reason":…}`, without a reason for the
/// service-user.
pub(crate) fn abort_json(abort: Abort) -> String {
    let (source, reason) = abort_parts(abort);
    let mut object = Object::new();
    object.string("source", &source);
    if let Some(reason) = reason {
        object.string("reason", &reason);
    }
    object.finish()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use dcmkit::net::dimse::Status;
    use dcmkit::net::pdu::{
        Abort, AbortReason, AssociateRj, RejectResult, RejectSource, UserRejectReason,
    };

    use dcmkit::core::Uid;
    use dcmkit::dictionary::uids;

    use super::{
        abort_json, abort_text, parse_ae_title, parse_port, parse_timeout, parse_uid, parse_uids,
        rejection_json, rejection_text, status_name, store_status_text,
    };

    #[test]
    fn store_statuses_are_told_by_their_names_in_table_b_2_1() {
        let text = |code| store_status_text(Status::from_code(code));
        assert_eq!(text(0x0000), "Success");
        assert_eq!(text(0xA700), "Failure A700H Refused: Out of resources");
        assert_eq!(text(0xA7FF), "Failure A7FFH Refused: Out of resources");
        assert_eq!(
            text(0xA901),
            "Failure A901H Error: Data Set does not match SOP Class"
        );
        assert_eq!(text(0xC123), "Failure C123H Error: Cannot understand");
        assert_eq!(text(0xB000), "Warning B000H Coercion of Data Elements");
        assert_eq!(text(0xB006), "Warning B006H Elements Discarded");
        assert_eq!(
            text(0xB007),
            "Warning B007H Data Set does not match SOP Class"
        );
        assert_eq!(
            text(0x0122),
            "Failure 0122H Refused: SOP Class not supported"
        );
        assert_eq!(text(0x0117), "Failure 0117H Invalid SOP Instance");
        assert_eq!(text(0x0124), "Failure 0124H Refused: Not authorized");
        assert_eq!(text(0x0110), "Failure 0110H Processing failure");
        // A code no table names: its class alone.
        assert_eq!(text(0xB123), "Warning B123H");
        assert_eq!(text(0xA800), "Failure A800H");
    }

    #[test]
    fn uids_are_named_by_value_or_registry_keyword() {
        let uid = |text: &str| Uid::new(text).expect("a UID");
        assert_eq!(parse_uid("CTImageStorage"), Ok(uid(uids::CT_IMAGE_STORAGE)));
        assert_eq!(parse_uid("1.2.3"), Ok(uid("1.2.3")));
        for text in ["", "ctimagestorage", "NoSuchThing", "1.2.", "1..2", "01.2"] {
            assert!(parse_uid(text).is_err(), "{text:?}");
        }
        assert_eq!(
            parse_uids(&format!(
                "ExplicitVRLittleEndian,{}",
                uids::IMPLICIT_VR_LITTLE_ENDIAN
            )),
            Ok(vec![
                uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)
            ])
        );
        assert!(parse_uids("ExplicitVRLittleEndian,").is_err());
    }

    #[test]
    fn timeouts_are_positive_decimal_seconds() {
        for (value, millis) in [("30", 30_000), ("0.5", 500), (".25", 250), ("2.", 2000)] {
            assert_eq!(
                parse_timeout("--acse-timeout", value),
                Ok(Duration::from_millis(millis)),
                "{value}"
            );
        }
        for value in [
            "",
            ".",
            "0",
            "0.0",
            "-1",
            "+1",
            "1e3",
            "inf",
            "NaN",
            "1,5",
            " 1",
            "1s",
            "1.2.3",
            "0.0000000001",
        ] {
            let error = parse_timeout("--acse-timeout", value).expect_err(value);
            assert!(error.starts_with("--acse-timeout needs"), "{error}");
        }
        // More seconds than a `Duration` holds.
        assert!(parse_timeout("--acse-timeout", &"9".repeat(40)).is_err());
    }

    #[test]
    fn ports_are_16_bit_and_zero_only_where_allowed() {
        assert_eq!(parse_port("104", false), Ok(104));
        assert_eq!(parse_port("65535", false), Ok(65535));
        assert_eq!(parse_port("0", true), Ok(0));
        for value in ["0", "65536", "-1", "", "x", "+104"] {
            assert!(parse_port(value, false).is_err(), "{value}");
        }
    }

    #[test]
    fn ae_titles_are_checked() {
        assert_eq!(
            parse_ae_title("--ae-title", " SCU ").map(|t| t.to_string()),
            Ok("SCU".to_owned())
        );
        for value in ["", "   ", "SEVENTEEN-LETTERS", "A\\B", "\u{e9}"] {
            assert!(parse_ae_title("--ae-title", value).is_err(), "{value}");
        }
    }

    #[test]
    fn codes_are_told_by_their_names_in_the_standard() {
        let rejection = AssociateRj {
            result: RejectResult::Permanent,
            source: RejectSource::ServiceUser(UserRejectReason::CalledAeTitleNotRecognized),
        };
        assert_eq!(
            rejection_text(rejection),
            "rejected-permanent by the service-user: called-AE-title-not-recognized"
        );
        assert_eq!(
            rejection_json(rejection),
            "{\"result\":\"rejected-permanent\",\"source\":\"service-user\",\
             \"reason\":\"called-AE-title-not-recognized\"}"
        );
        let abort = Abort::ServiceProvider(AbortReason::UnexpectedPdu);
        assert_eq!(abort_text(abort), "by the service-provider: unexpected-PDU");
        assert_eq!(
            abort_json(abort),
            "{\"source\":\"service-provider\",\"reason\":\"unexpected-PDU\"}"
        );
        assert_eq!(
            abort_json(Abort::ServiceUser),
            "{\"source\":\"service-user\"}"
        );
        assert_eq!(status_name(Status::SUCCESS), "Success");
        assert_eq!(
            status_name(Status::SOP_CLASS_NOT_SUPPORTED),
            "Refused: SOP Class not supported"
        );
        assert_eq!(status_name(Status::from_code(0xC123)), "Failure");
    }
}
