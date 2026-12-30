//! What `find`, `move` and `get` share: the options of the association, the selection of what is
//! queried or retrieved (the information model, the level and the keys, read into a
//! `dcmkit::query::Query`), how a run ends and the exit status it gives, where its lines go, and
//! the cancel at a signal.
//!
//! A key is `-k KEY[=VALUE]`: `KEY` a keyword of the dictionary (`PatientName`) or a tag
//! (`0010,0010`, `(0010,0010)` or `00100010`), and `VALUE` the text the key matches, the kind of
//! matching read from it as PS3.4 §C.2.2.2 tells: none, Universal Matching; several UIDs
//! separated by `\`, List of UID Matching; a `*` or `?` in a VR that allows them, Wild Card
//! Matching; a `-` in a DA, TM or DT, Range Matching; any other, Single Value Matching. The keys
//! go into an Identifier with the Query/Retrieve Level (0008,0052), read back with
//! `Query::from_identifier`, which checks the hierarchical rules of the baseline behavior (PS3.4
//! §C.4.1.2.1): a query that breaks them is a usage error, and nothing is sent. A value that is
//! not ASCII makes the Identifier's Specific Character Set (0008,0005) `ISO_IR 192`, UTF-8.
//! Query/Retrieve View (0008,0053) is refused: it needs Enhanced Multi-Frame Image Conversion
//! negotiated (PS3.4 §C.4.1.1.3.1), which none of the commands proposes.
//!
//! The Identifier of a C-MOVE or C-GET names what is retrieved by Unique Keys alone (PS3.4
//! §C.4.2.1.4.1, §C.4.3.1.3.1, §C.4.2.2.1, §C.4.3.2.1): those of the query level and of each
//! level above it. For `move` and `get`, any other key is a usage error; the Unique Key of the
//! query level is needed, with one value, or for STUDY, SERIES and IMAGE a list of UIDs; and
//! those of the levels above with one value each.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use dcmkit::core::{CharacterRepertoire, Tag, Uid, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::net::association::{
    AssociateError, Association, AssociationError, AssociationOptions, Timer,
};
use dcmkit::net::dimse::{
    DimseService, Priority, Status, StatusClass, StatusDetail, SubOperations,
};
use dcmkit::net::negotiation::{AeTitle, AssociationRequest, Name, ProposedContext};
use dcmkit::net::pdu::{Abort, AssociateRj};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::parser::Implementation;
use dcmkit::query::{Level, Matching, Model, Query};
use tokio::net::TcpStream;

use crate::json::Object;
use crate::network::{self, Format, Interrupts};
use crate::out::Stdout;

/// The called AE title unless `--called-ae` gives another.
const DEFAULT_CALLED_AE: AeTitle = match AeTitle::new("ANY-SCP") {
    Ok(title) => title,
    Err(_) => panic!("not an AE title"),
};

/// The default `--connect-timeout`.
const DEFAULT_CONNECT_TIMEOUT: Duration = AssociationOptions::DEFAULT_CONNECT_TIMEOUT;

/// The name `--model` knows a model by, and the name of the model for people.
const MODELS: [(&str, Model, &str); 2] = [
    ("study", Model::StudyRoot, "Study Root"),
    ("patient", Model::PatientRoot, "Patient Root"),
];

/// The name `--model` knows `model` by: `study` or `patient`.
pub(crate) fn model_token(model: Model) -> &'static str {
    MODELS
        .iter()
        .find(|(_, known, _)| *known == model)
        .map_or("study", |(token, _, _)| token)
}

/// The name of `model` for people: `Study Root` or `Patient Root`.
fn model_name(model: Model) -> &'static str {
    MODELS
        .iter()
        .find(|(_, known, _)| *known == model)
        .map_or("Study Root", |(_, _, name)| name)
}

/// A key as `-k` gives it: an attribute, and the text its value matches, empty for Universal
/// Matching.
#[derive(Debug, Clone, PartialEq, Eq)]
struct KeyArg {
    tag: Tag,
    vr: Vr,
    value: String,
}

/// The tag `name` names: a keyword of the dictionary, or a tag as `gggg,eeee`, `(gggg,eeee)` or
/// `ggggeeee` in hexadecimal digits.
pub(crate) fn parse_attribute(name: &str) -> Option<Tag> {
    let hex = |digits: &str| {
        (digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| u16::from_str_radix(digits, 16).ok())
            .flatten()
    };
    let bare = name
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(name);
    if let Some((group, element)) = bare.split_once(',') {
        return Some(Tag::new(hex(group)?, hex(element)?));
    }
    if bare.len() == 8 && bare.is_ascii() {
        let (group, element) = bare.split_at(4);
        if let (Some(group), Some(element)) = (hex(group), hex(element)) {
            return Some(Tag::new(group, element));
        }
    }
    dcmkit::dictionary::by_keyword(name).map(|entry| entry.tag)
}

/// The key `text` of `-k` gives, `KEY[=VALUE]`, or the message of the usage error.
fn parse_key(text: &str) -> Result<KeyArg, String> {
    let (name, value) = text.split_once('=').unwrap_or((text, ""));
    if name.is_empty() {
        return Err("-k needs a key: a keyword or a tag, and =VALUE".to_owned());
    }
    let tag = parse_attribute(name)
        .ok_or_else(|| format!("-k {name}: neither a keyword of the dictionary nor a tag"))?;
    if tag == tags::QUERY_RETRIEVE_LEVEL {
        return Err(format!("-k {name}: the level is chosen with --level"));
    }
    if tag == tags::SPECIFIC_CHARACTER_SET {
        return Err(format!(
            "-k {name}: the character set is chosen by the command: ISO_IR 192 where a value \
             is not ASCII"
        ));
    }
    if tag == tags::QUERY_RETRIEVE_VIEW {
        return Err(format!(
            "-k {name}: Query/Retrieve View needs Enhanced Multi-Frame Image Conversion \
             negotiated (PS3.4 §C.4.1.1.3.1), which this command does not propose"
        ));
    }
    if matches!(tag.group, 0x0000 | 0x0002 | 0xFFFE) || tag.element == 0x0000 {
        return Err(format!("-k {name}: {tag} is no attribute of an Identifier"));
    }
    let entry = dcmkit::dictionary::get(tag).ok_or_else(|| {
        format!("-k {name}: {tag} is not in the dictionary, so its VR is unknown")
    })?;
    let vr = match entry.vrs {
        [vr] => *vr,
        [] => {
            return Err(format!(
                "-k {name}: the dictionary gives {tag} no VR, so it cannot be encoded"
            ));
        }
        // US or SS, OB or OW: which one depends on the instance. Universal Matching has no
        // value to encode, and is sent with the first.
        [first, ..] if value.is_empty() => *first,
        several => {
            let names: Vec<String> = several.iter().map(ToString::to_string).collect();
            return Err(format!(
                "-k {name}: {tag} has a VR of {} by the instance, so a value cannot be \
                 encoded; only Universal Matching",
                names.join(" or ")
            ));
        }
    };
    if !value.is_empty() {
        if vr == Vr::Sq {
            return Err(format!(
                "-k {name}: a sequence key takes no value here; only Universal Matching"
            ));
        }
        if vr.repertoire() == CharacterRepertoire::NotApplicable {
            return Err(format!(
                "-k {name}: a value of VR {vr} cannot be given here; only Universal Matching"
            ));
        }
        if !vr.uses_specific_character_set() && !value.is_ascii() {
            return Err(format!("-k {name}: a value of VR {vr} is ASCII"));
        }
    }
    Ok(KeyArg {
        tag,
        vr,
        value: value.to_owned(),
    })
}

/// The level `name` names, in any case, or the message of the usage error.
fn parse_level(name: &str) -> Result<Level, String> {
    Level::from_code(&name.to_ascii_uppercase()).ok_or_else(|| {
        if name.is_empty() {
            "--level needs PATIENT, STUDY, SERIES or IMAGE".to_owned()
        } else {
            format!("unknown level {name}")
        }
    })
}

/// The model `name` names, or the message of the usage error.
fn parse_model(name: &str) -> Result<Model, String> {
    match MODELS.iter().find(|(token, _, _)| *token == name) {
        Some((_, model, _)) => Ok(*model),
        None if name.is_empty() => Err("--model needs study or patient".to_owned()),
        None => Err(format!("unknown model {name}")),
    }
}

/// An element of text `value` for `tag` of `vr`, padded to an even length (PS3.5 §6.2).
fn text_element(tag: Tag, vr: Vr, value: &str) -> DataElement<'static> {
    let mut bytes = value.as_bytes().to_vec();
    if !bytes.len().is_multiple_of(2) {
        bytes.push(vr.padding().unwrap_or(b' '));
    }
    DataElement::bytes(tag, vr, bytes)
}

/// What a query is for: a C-FIND, or a C-MOVE or C-GET, whose Identifier has Unique Keys alone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Purpose {
    /// `find`.
    Find,
    /// `move` and `get`.
    Retrieve,
}

/// The name of the attribute `tag` for people: its keyword and its tag, such as
/// `StudyInstanceUID (0020,000D)`.
fn attribute_name(tag: Tag) -> String {
    match dcmkit::dictionary::get(tag).map(|entry| entry.keyword) {
        Some(keyword) if !keyword.is_empty() => format!("{keyword} {tag}"),
        _ => tag.to_string(),
    }
}

/// Checks that `keys` are those a C-MOVE or C-GET at `level` of `model` may have: Unique Keys of
/// the level and of the levels above it alone (PS3.4 §C.4.2.1.4.1, §C.4.3.1.3.1), that of the
/// level among them; or gives the message of the usage error.
fn retrieve_keys(model: Model, level: Level, keys: &[KeyArg]) -> Result<(), String> {
    let unique: Vec<Tag> = model
        .levels()
        .iter()
        .filter(|known| **known <= level)
        .filter_map(|known| model.unique_key(*known))
        .collect();
    if let Some(key) = keys.iter().find(|key| !unique.contains(&key.tag)) {
        return Err(format!(
            "-k {}: not a Unique Key of the {} level or of a level above it; a C-MOVE or C-GET \
             names what it retrieves by those alone (PS3.4 §C.4.2.1.4.1, §C.4.3.1.3.1)",
            attribute_name(key.tag),
            level.as_str()
        ));
    }
    match model.unique_key(level) {
        Some(tag) if !keys.iter().any(|key| key.tag == tag) => Err(format!(
            "needs -k {}=..., the Unique Key of the {} level, which names what is retrieved \
             (PS3.4 §C.4.2.2.1, §C.4.3.2.1)",
            dcmkit::dictionary::get(tag)
                .map_or_else(|| tag.to_string(), |entry| entry.keyword.to_owned()),
            level.as_str()
        )),
        _ => Ok(()),
    }
}

/// Checks that the Unique Keys of `query` name entities to retrieve (PS3.4 §C.4.2.2.1,
/// §C.4.3.2.1): one value for each level above the query level, and for the query level one
/// value, or a list of UIDs at the STUDY, SERIES and IMAGE levels; or gives the message of the
/// usage error.
fn retrievable(query: &Query) -> Result<(), String> {
    let (model, level) = (query.model(), query.level());
    for known in model
        .levels()
        .iter()
        .copied()
        .filter(|known| *known <= level)
    {
        let Some(tag) = model.unique_key(known) else {
            continue;
        };
        let Some(key) = query.key(tag) else {
            continue;
        };
        let list = known == level && known != Level::Patient;
        match key.matching() {
            Matching::Single(_) => {}
            Matching::UidList(_) if list => {}
            other => {
                let wanted = if list {
                    "one value, or UIDs separated by \\,"
                } else {
                    "one value"
                };
                return Err(format!(
                    "-k {}: the Unique Key of the {} level needs {wanted} to name what is \
                     retrieved, not {} Matching (PS3.4 §C.4.2.2.1, §C.4.3.2.1)",
                    attribute_name(tag),
                    known.as_str(),
                    other.kind().as_str()
                ));
            }
        }
    }
    Ok(())
}

/// What a C-FIND, C-MOVE or C-GET asks for of whom, as the command line says.
pub(crate) struct Args {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) ae_title: AeTitle,
    pub(crate) called_ae: AeTitle,
    /// The connect, ARTIM and idle timeouts.
    pub(crate) options: AssociationOptions,
    pub(crate) format: Format,
    pub(crate) priority: Priority,
    pub(crate) query: Query,
}

impl Args {
    /// The peer as the operands name it: `host:port`, an IPv6 address in brackets.
    pub(crate) fn peer(&self) -> String {
        network::peer_text(&self.host, self.port)
    }

    /// A JSON object with the members every `summary` event begins with: `event`, `result`,
    /// `peer`, `ae_title`, `called_ae`, `model` and `level`.
    pub(crate) fn summary_object(&self, kind: Kind) -> Object {
        let mut object = Object::new();
        object
            .string("event", "summary")
            .string("result", kind.token())
            .string("peer", &self.peer())
            .string("ae_title", self.ae_title.as_str())
            .string("called_ae", self.called_ae.as_str())
            .string("model", model_token(self.query.model()))
            .string("level", self.query.level().as_str());
        object
    }
}

/// The options `find`, `move` and `get` share, as they are read.
pub(crate) struct Common {
    ae_title: AeTitle,
    called_ae: AeTitle,
    connect_timeout: Duration,
    options: AssociationOptions,
    format: Format,
    priority: Priority,
    model: Model,
    level: Level,
    keys: Vec<KeyArg>,
}

impl Common {
    /// The defaults: our AE title `DCMKIT`, the peer's `ANY-SCP`, the default timeouts, text,
    /// medium priority, the Study Root model, the STUDY level, and no key.
    pub(crate) fn new() -> Self {
        Self {
            ae_title: network::DEFAULT_AE_TITLE,
            called_ae: DEFAULT_CALLED_AE,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            options: AssociationOptions::new(),
            format: Format::Text,
            priority: Priority::Medium,
            model: Model::StudyRoot,
            level: Level::Study,
            keys: Vec::new(),
        }
    }

    /// These options, with `timeout` as the default `--dimse-timeout`, the idle timeout of the
    /// association; `None` waits as long as it takes.
    pub(crate) fn with_dimse_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.options = self.options.with_idle_timeout(timeout);
        self
    }

    /// Reads `option`, and its value from `args`, if it is one of those shared: `None` if it is
    /// not, the message of the usage error if its value is wrong.
    pub(crate) fn read(
        &mut self,
        option: &str,
        args: &mut impl Iterator<Item = OsString>,
    ) -> Option<Result<(), String>> {
        let result = if let Some(value) = network::option_value(option, "-k", args)
            .or_else(|| network::option_value(option, "--key", args))
        {
            parse_key(&value).map(|key| {
                // A key given again replaces the one before.
                self.keys.retain(|known| known.tag != key.tag);
                self.keys.push(key);
            })
        } else if let Some(value) = network::option_value(option, "--model", args) {
            parse_model(&value).map(|model| self.model = model)
        } else if let Some(value) = network::option_value(option, "--level", args) {
            parse_level(&value).map(|level| self.level = level)
        } else if let Some(value) = network::option_value(option, "--ae-title", args) {
            network::parse_ae_title("--ae-title", &value).map(|title| self.ae_title = title)
        } else if let Some(value) = network::option_value(option, "--called-ae", args) {
            network::parse_ae_title("--called-ae", &value).map(|title| self.called_ae = title)
        } else if let Some(value) = network::option_value(option, "--priority", args) {
            network::parse_priority(&value).map(|priority| self.priority = priority)
        } else if let Some(value) = network::option_value(option, "--connect-timeout", args) {
            network::parse_timeout("--connect-timeout", &value)
                .map(|timeout| self.connect_timeout = timeout)
        } else if let Some(value) = network::option_value(option, "--acse-timeout", args) {
            network::parse_timeout("--acse-timeout", &value)
                .map(|timeout| self.options = self.options.with_artim_timeout(timeout))
        } else if let Some(value) = network::option_value(option, "--dimse-timeout", args) {
            network::parse_timeout("--dimse-timeout", &value)
                .map(|timeout| self.options = self.options.with_idle_timeout(Some(timeout)))
        } else if let Some(value) = network::option_value(option, "--format", args) {
            network::parse_format(&value).map(|format| self.format = format)
        } else {
            return None;
        };
        Some(result)
    }

    /// The query the options select, for `purpose`. For `find`, the Unique Key of the query
    /// level is added, for Universal Matching, unless a key gives it: a C-FIND has it (PS3.4
    /// §C.4.1.2.1), and asking for it is what a query is for. For a C-MOVE or C-GET, the keys
    /// are checked against what its Identifier may have ([`retrieve_keys`], [`retrievable`]).
    fn query(&self, purpose: Purpose) -> Result<Query, String> {
        let (model, level) = (self.model, self.level);
        if !model.has_level(level) {
            return Err(format!(
                "the {} model has no {} level",
                model_name(model),
                level.as_str()
            ));
        }
        if purpose == Purpose::Retrieve {
            retrieve_keys(model, level, &self.keys)?;
        }
        let mut identifier = Dataset::new();
        if self.keys.iter().any(|key| !key.value.is_ascii()) {
            identifier.insert(text_element(
                tags::SPECIFIC_CHARACTER_SET,
                Vr::Cs,
                "ISO_IR 192",
            ));
        }
        identifier.insert(text_element(
            tags::QUERY_RETRIEVE_LEVEL,
            Vr::Cs,
            level.as_str(),
        ));
        for key in &self.keys {
            let element = if key.vr == Vr::Sq {
                DataElement::sequence(key.tag, Vec::new())
            } else {
                text_element(key.tag, key.vr, &key.value)
            };
            identifier.insert(element);
        }
        if purpose == Purpose::Find
            && let Some(tag) = model.unique_key(level)
            && identifier.get(tag).is_none()
        {
            let vr = dcmkit::dictionary::get(tag)
                .and_then(dcmkit::dictionary::Entry::vr)
                .unwrap_or(Vr::Ui);
            identifier.insert(DataElement::bytes(tag, vr, Vec::new()));
        }
        let wrong = |error: dcmkit::query::QueryError| {
            format!(
                "not a query of the {} model at the {} level: {error}",
                model_name(model),
                level.as_str()
            )
        };
        let query = Query::from_identifier(model, &identifier).map_err(wrong)?;
        // What cannot be written cannot be sent: say so before anything is.
        query.to_identifier().map_err(wrong)?;
        if purpose == Purpose::Retrieve {
            retrievable(&query)?;
        }
        Ok(query)
    }

    /// The arguments, with the peer `operands` name, `<host> <port>`, and the query for
    /// `purpose`; or the message of the usage error.
    pub(crate) fn finish(self, operands: &[OsString], purpose: Purpose) -> Result<Args, String> {
        let (host, port) = network::parse_peer(operands)?;
        let query = self.query(purpose)?;
        Ok(Args {
            host,
            port,
            ae_title: self.ae_title,
            called_ae: self.called_ae,
            options: self
                .options
                .with_connect_timeout(Some(self.connect_timeout)),
            format: self.format,
            priority: self.priority,
            query,
        })
    }
}

/// The presentation context of `sop_class`, a FIND, MOVE or GET SOP Class, in Explicit VR Little
/// Endian and Implicit VR Little Endian.
pub(crate) fn query_context(sop_class: Uid) -> Result<Vec<ProposedContext>, String> {
    let uid = |uid: &str| Uid::new(uid).map_err(|error| format!("{uid}: {error}"));
    let syntaxes = [
        uid(uids::EXPLICIT_VR_LITTLE_ENDIAN)?,
        uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)?,
    ];
    ProposedContext::numbered([(sop_class, syntaxes)]).map_err(|error| error.to_string())
}

/// The association request of `args` with `contexts`, of this library's implementation.
pub(crate) fn request(args: &Args, contexts: Vec<ProposedContext>) -> AssociationRequest {
    AssociationRequest::new(
        args.called_ae,
        args.ae_title,
        Implementation::LIBRARY,
        contexts,
    )
}

/// How a run ended, as the exit status tells it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// The operation succeeded.
    Success,
    /// The operation failed, or sub-operations did, or the peer broke the protocol.
    Failed,
    /// The operation was cancelled at a signal.
    Cancelled,
    /// The association was rejected, or accepted without the SOP Class of the operation.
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
    pub(crate) const fn status(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Failed | Self::Cancelled => 1,
            Self::Rejected => 3,
            Self::Aborted => 4,
            Self::Refused => 5,
            Self::Timeout => 6,
        }
    }

    /// `result` of the summary in JSON.
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Rejected => "rejected",
            Self::Aborted => "aborted",
            Self::Refused => "refused",
            Self::Timeout => "timeout",
        }
    }

    /// The kind in a message on stderr.
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Rejected => "rejected",
            Self::Aborted => "aborted",
            Self::Refused => "refused",
            Self::Timeout => "timed out",
        }
    }
}

/// Why a run failed: what it makes of it, and the detail.
#[derive(Debug)]
pub(crate) struct Failure {
    pub(crate) kind: Kind,
    pub(crate) message: String,
    pub(crate) rejection: Option<AssociateRj>,
    pub(crate) abort: Option<Abort>,
}

impl Failure {
    /// A failure of `kind`, for `message`.
    pub(crate) fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            rejection: None,
            abort: None,
        }
    }

    /// The peer aborted the association with `abort`, `when` (such as `before the final
    /// response`).
    pub(crate) fn peer_aborted(abort: Abort, when: &str) -> Self {
        let mut failure = Self::new(
            Kind::Aborted,
            format!(
                "the peer aborted the association {} {when}",
                network::abort_text(abort)
            ),
        );
        failure.abort = Some(abort);
        failure
    }

    /// The failure of an association that could not be established with the peer of `args`.
    pub(crate) fn not_established(error: &AssociateError, args: &Args) -> Self {
        match error {
            AssociateError::Connect(cause) => Self::new(
                Kind::Refused,
                format!("cannot connect to {}: {cause}", args.peer()),
            ),
            AssociateError::Timeout(Timer::Connect) => Self::new(
                Kind::Timeout,
                format!(
                    "connect timeout: no connection to {} within {} s",
                    args.peer(),
                    args.options
                        .connect_timeout
                        .unwrap_or(DEFAULT_CONNECT_TIMEOUT)
                        .as_secs_f64()
                ),
            ),
            AssociateError::Timeout(_) => Self::new(Kind::Timeout, error.to_string()),
            AssociateError::Rejected(rejection) => {
                let mut failure = Self::new(Kind::Rejected, network::rejection_text(*rejection));
                failure.rejection = Some(*rejection);
                failure
            }
            AssociateError::Aborted(abort) => {
                let mut failure = Self::new(
                    Kind::Aborted,
                    format!(
                        "the peer aborted the association {}",
                        network::abort_text(*abort)
                    ),
                );
                failure.abort = Some(*abort);
                failure
            }
            // The connection is open: what fails now is the association, or the connection
            // under it.
            other => Self::new(Kind::Aborted, other.to_string()),
        }
    }

    /// The failure of the association with `error`, as `what` (such as `C-FIND`) went on; and
    /// whether the association is over.
    pub(crate) fn association(what: &str, error: &AssociationError) -> (Self, bool) {
        match error {
            AssociationError::Timeout(_) => {
                (Self::new(Kind::Timeout, format!("{what}: {error}")), true)
            }
            AssociationError::Aborted(abort) => (
                Self::peer_aborted(*abort, &format!("during the {what}")),
                true,
            ),
            // Nothing was sent, and the association goes on.
            AssociationError::ContextNotAccepted { .. }
            | AssociationError::DataSetMismatch { .. }
            | AssociationError::Command(_) => {
                (Self::new(Kind::Failed, format!("{what}: {error}")), false)
            }
            _ => (Self::new(Kind::Aborted, format!("{what}: {error}")), true),
        }
    }
}

/// What an error of a C-FIND, C-MOVE or C-GET run is, whose error types are alike.
pub(crate) enum RunError<'a> {
    /// No presentation context was accepted for the SOP Class: nothing was sent.
    NotAccepted,
    /// The association failed.
    Association(&'a AssociationError),
    /// The peer released the association before the final response.
    Released,
    /// The peer aborted the association before the final response.
    Aborted(Abort),
    /// Anything else: the request could not be written, or the peer sent what is no response
    /// to it. The association goes on.
    Other,
}

impl RunError<'_> {
    /// The failure the error `message` tells of makes of the run of `what` (such as `C-FIND`),
    /// and whether the association is over.
    pub(crate) fn failure(self, what: &str, message: String) -> (Failure, bool) {
        match self {
            // Accepted without the SOP Class: as `echo` tells it, a rejection.
            Self::NotAccepted => (Failure::new(Kind::Rejected, message), false),
            Self::Association(error) => Failure::association(what, error),
            Self::Released => (Failure::new(Kind::Aborted, message), true),
            Self::Aborted(abort) => (
                Failure::peer_aborted(abort, "before the final response"),
                true,
            ),
            Self::Other => (Failure::new(Kind::Failed, message), false),
        }
    }
}

/// What came first while a run waited: the next thing of the run, or a signal, named.
pub(crate) enum Step<T> {
    /// The next response, match or progress of the run.
    Next(T),
    /// A signal.
    Signal(&'static str),
}

/// How the run on an association ended, which says what becomes of the association.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum End {
    /// The association goes on, to be released.
    Release,
    /// The association is over.
    Over,
    /// A second signal asks to give up: the association is aborted.
    Abort,
}

/// Ends `association` as `end` says: releases it, aborts it, or leaves it; a failure of the
/// release, or the abort, is recorded in `ending`. A signal that comes while the release waits
/// for the peer gives it up, and closes the connection.
pub(crate) async fn end(
    association: Association<TcpStream>,
    end: End,
    interrupts: &mut Interrupts,
    ending: &mut Ending,
) {
    match end {
        End::Release => {
            let after = interrupts.count() + 1;
            tokio::select! {
                biased;
                () = interrupts.until(after) => ending.fail(Failure::new(
                    Kind::Cancelled,
                    "gave up the release of the association at a signal",
                )),
                result = association.release() => {
                    if let Err(error) = result {
                        let (failure, _) = Failure::association("release", &error);
                        ending.fail(failure);
                    }
                }
            }
        }
        End::Over => {}
        End::Abort => {
            // The peer may be gone already: the abort is all that is left to do. It sends the
            // A-ABORT PDU, then waits up to the ARTIM timeout for the peer to close the
            // connection; a third signal cuts that wait short. The abort is polled first, so its
            // PDU goes out on the first poll even when three signals have come already; only a
            // connection that cannot take it at once is closed without it.
            tokio::select! {
                biased;
                _ = association.abort() => {}
                () = interrupts.until(3) => {}
            }
            ending.fail(Failure::new(
                Kind::Cancelled,
                "aborted the association at a second signal",
            ));
        }
    }
}

/// What a run comes to: its failure, the first one met, if any, and whether a signal cancelled it.
#[derive(Debug, Default)]
pub(crate) struct Ending {
    /// The failure that decides the exit status.
    pub(crate) failure: Option<Failure>,
    /// Further failures, such as a release that failed after a failure.
    pub(crate) notes: Vec<String>,
}

impl Ending {
    /// Records `failure`; the first one about the association (rejected, aborted, refused, timed
    /// out) decides, else the first one.
    pub(crate) fn fail(&mut self, failure: Failure) {
        let is_association = |kind: Kind| {
            matches!(
                kind,
                Kind::Rejected | Kind::Aborted | Kind::Refused | Kind::Timeout
            )
        };
        match &self.failure {
            None => self.failure = Some(failure),
            Some(known) if !is_association(known.kind) && is_association(failure.kind) => {
                if let Some(known) = self.failure.replace(failure) {
                    self.notes.push(known.message);
                }
            }
            Some(_) => self.notes.push(failure.message),
        }
    }

    /// What the run comes to.
    pub(crate) fn kind(&self) -> Kind {
        self.failure
            .as_ref()
            .map_or(Kind::Success, |failure| failure.kind)
    }

    /// The message of the failure, with the notes after it, if the run failed.
    pub(crate) fn message(&self) -> Option<String> {
        let failure = self.failure.as_ref()?;
        let mut message = failure.message.clone();
        for note in &self.notes {
            message.push_str("; ");
            message.push_str(note);
        }
        Some(message)
    }

    /// Adds the members of the failure to the JSON `object`: `rejection`, `abort` and `message`.
    pub(crate) fn add_to(&self, object: &mut Object) {
        if let Some(failure) = &self.failure {
            if let Some(rejection) = failure.rejection {
                object.raw("rejection", &network::rejection_json(rejection));
            }
            if let Some(abort) = failure.abort {
                object.raw("abort", &network::abort_json(abort));
            }
        }
        if let Some(message) = self.message() {
            object.string("message", &message);
        }
    }
}

/// The numbers of sub-operations of a C-MOVE or C-GET response, as people read them, such as
/// `3 remaining, 1 completed, 0 failed, 0 warning`, a number the response lacks as `?`; without
/// Remaining if `remaining` is false.
pub(crate) fn counts_text(counts: &SubOperations, remaining: bool) -> String {
    let number = |count: Option<u16>| count.map_or("?".to_owned(), |count| count.to_string());
    let done = format!(
        "{} completed, {} failed, {} warning",
        number(counts.completed),
        number(counts.failed),
        number(counts.warning)
    );
    if remaining {
        format!("{} remaining, {done}", number(counts.remaining))
    } else {
        done
    }
}

/// The numbers of sub-operations of a C-MOVE or C-GET response as the members of a JSON object:
/// `remaining`, `completed`, `failed` and `warning`, each absent where the response lacks it.
pub(crate) fn add_counts(object: &mut Object, counts: &SubOperations) {
    for (key, count) in [
        ("remaining", counts.remaining),
        ("completed", counts.completed),
        ("failed", counts.failed),
        ("warning", counts.warning),
    ] {
        if let Some(count) = count {
            object.number(key, u64::from(count));
        }
    }
}

/// Prints the progress of a Pending response of a C-MOVE or C-GET, with a `progress` event.
pub(crate) fn progress(log: &Log, counts: &SubOperations) {
    log.line(
        || counts_text(counts, true),
        || {
            let mut object = Object::new();
            object.string("event", "progress");
            add_counts(&mut object, counts);
            object.finish()
        },
    );
}

/// The final response of a C-MOVE or C-GET, as the run reads it.
pub(crate) struct Retrieved<'a> {
    /// The status.
    pub(crate) status: Status,
    /// What explains it.
    pub(crate) detail: &'a StatusDetail,
    /// The numbers of the sub-operations performed.
    pub(crate) counts: &'a SubOperations,
    /// The SOP Instances whose sub-operations failed, as the Identifier lists them.
    pub(crate) failed: &'a [Name],
}

impl Retrieved<'_> {
    /// The status as people read it, with its Error Comment, for `service`.
    pub(crate) fn status_text(&self, service: DimseService) -> String {
        let mut text = network::status_text(service, self.status);
        if let Some(comment) = &self.detail.error_comment {
            text.push_str(": ");
            text.push_str(&comment.to_string());
        }
        text
    }

    /// What the final response makes of the run of `service`, cancelled or not: a failure if
    /// a sub-operation failed, as its numbers or the Failed SOP Instance UID List say, whatever
    /// the status; else if the status is neither Success nor Warning (PS3.4 Table C.4-2, Table
    /// C.4-3). A Warning whose sub-operations all succeeded, some with a warning, is no failure.
    pub(crate) fn judge(&self, service: DimseService, cancelled: bool, ending: &mut Ending) {
        let failed = self.counts.failed.unwrap_or(0) > 0 || !self.failed.is_empty();
        let class = self.status.class();
        let kind = match class {
            StatusClass::Cancel if cancelled => Kind::Cancelled,
            StatusClass::Success | StatusClass::Warning if !failed => return,
            _ => Kind::Failed,
        };
        let operation = match service {
            DimseService::Get => "C-GET",
            _ => "C-MOVE",
        };
        ending.fail(Failure::new(
            kind,
            format!(
                "{operation} answered with {}; {}",
                self.status_text(service),
                counts_text(self.counts, class == StatusClass::Cancel)
            ),
        ));
    }

    /// The members of the final response in a JSON `summary`: `status`, `error_comment`,
    /// `counts` and `failed_instances`.
    pub(crate) fn add_to(&self, object: &mut Object) {
        object.number("status", u64::from(self.status.code()));
        if let Some(comment) = &self.detail.error_comment {
            object.string("error_comment", &comment.to_string());
        }
        let mut counts = Object::new();
        add_counts(&mut counts, self.counts);
        object.raw("counts", &counts.finish());
        let failed: Vec<String> = self
            .failed
            .iter()
            .map(|uid| {
                let mut text = String::new();
                crate::json::string(&mut text, &uid.to_string());
                text
            })
            .collect();
        object.raw("failed_instances", &format!("[{}]", failed.join(",")));
    }

    /// The final response as text: `<status>; <counts>`, then a line `failed: <SOP Instance
    /// UID>` for each instance that failed.
    pub(crate) fn text(&self, service: DimseService) -> String {
        let remaining = self.counts.remaining.is_some_and(|count| count > 0);
        let mut text = format!(
            "{}; {}\n",
            self.status_text(service),
            counts_text(self.counts, remaining)
        );
        for uid in self.failed {
            // Writing to a `String` cannot fail.
            let _ = writeln!(text, "failed: {uid}");
        }
        text
    }
}

/// Connects to the peer of `args`, and requests the association `request`.
/// A signal while it waits gives up at once: there is nothing to cancel yet.
pub(crate) async fn connect(
    args: &Args,
    request: AssociationRequest,
    interrupts: &mut Interrupts,
) -> Result<Association<TcpStream>, Failure> {
    let connecting = Association::connect((args.host.as_str(), args.port), request, &args.options);
    tokio::select! {
        biased;
        signal = interrupts.next() => Err(Failure::new(
            Kind::Cancelled,
            format!("{signal}: gave up before the association was established"),
        )),
        result = connecting => result.map_err(|error| Failure::not_established(&error, args)),
    }
}

/// Where the lines of a run go.
enum Sink {
    /// Standard output.
    Stdout(Stdout),
    /// A list, for the tests.
    #[cfg(test)]
    Lines(Vec<String>),
}

/// The lines of a run, in text or in JSON, shared with a handler that runs in it.
pub(crate) struct Log {
    /// The command, such as `dcmkit find`, in a message on stderr.
    command: &'static str,
    sink: Mutex<Sink>,
    pub(crate) format: Format,
}

impl Log {
    /// The lines of `command`, such as `dcmkit find`, on stdout, in `format`.
    pub(crate) fn new(command: &'static str, format: Format) -> Self {
        Self {
            command,
            sink: Mutex::new(Sink::Stdout(Stdout::new(command))),
            format,
        }
    }

    /// Lines kept in a list, for the tests.
    #[cfg(test)]
    pub(crate) fn kept(command: &'static str, format: Format) -> Self {
        Self {
            command,
            sink: Mutex::new(Sink::Lines(Vec::new())),
            format,
        }
    }

    /// The lines kept so far, for the tests.
    #[cfg(test)]
    pub(crate) fn lines(&self) -> Vec<String> {
        match &*self.sink.lock().unwrap_or_else(PoisonError::into_inner) {
            Sink::Lines(lines) => lines.clone(),
            Sink::Stdout(_) => Vec::new(),
        }
    }

    /// Writes `text`, whole.
    fn write(&self, text: &str) {
        // A panic while the lock was held leaves the output as it was: write on.
        match &mut *self.sink.lock().unwrap_or_else(PoisonError::into_inner) {
            Sink::Stdout(stdout) => stdout.write(text),
            #[cfg(test)]
            Sink::Lines(lines) => lines.push(text.to_owned()),
        }
    }

    /// Writes `text` or `json`, by the format, as a line.
    pub(crate) fn line(&self, text: impl FnOnce() -> String, json: impl FnOnce() -> String) {
        let mut line = match self.format {
            Format::Text => text(),
            Format::Json => json(),
        };
        line.push('\n');
        self.write(&line);
    }

    /// Writes `text`, which may span lines, in text only.
    pub(crate) fn text(&self, text: &str) {
        if self.format == Format::Text {
            self.write(text);
        }
    }

    /// Tells something that is not the output proper: in text on stderr, as `<command>:
    /// <text>`; in JSON as a line on stdout.
    pub(crate) fn note(&self, text: impl FnOnce() -> String, json: impl FnOnce() -> String) {
        match self.format {
            Format::Text => eprintln!("{}: {}", self.command, text()),
            Format::Json => {
                let mut line = json();
                line.push('\n');
                self.write(&line);
            }
        }
    }

    /// Tells that a signal, `signal`, asks to cancel the operation `what`, with a `cancel` event.
    pub(crate) fn cancelling(&self, signal: &str, what: &str) {
        self.note(
            || format!("{signal}: cancelling the {what}; again to abort the association"),
            || {
                Object::new()
                    .string("event", "cancel")
                    .string("signal", signal)
                    .finish()
            },
        );
    }

    /// Tells a problem met during the run, that does not end it but fails it, with an `error`
    /// event in JSON. In text it is told once, with the failure at the end ([`Self::finish`]).
    pub(crate) fn problem(&self, message: &str) {
        if self.format == Format::Json {
            self.line(String::new, || {
                Object::new()
                    .string("event", "error")
                    .string("message", message)
                    .finish()
            });
        }
    }

    /// Ends the run: in text, the failure of `ending` on stderr, as `<command>: <kind>:
    /// <message>`; in JSON, the summary `json` gives. Returns the exit status: that of the run,
    /// or 1 if the run succeeded but a write to stdout failed otherwise than for a closed pipe.
    pub(crate) fn finish(&self, ending: &Ending, json: impl FnOnce() -> String) -> u8 {
        let kind = ending.kind();
        match self.format {
            Format::Text => {
                if let Some(message) = ending.message() {
                    eprintln!("{}: {}: {message}", self.command, kind.text());
                }
            }
            Format::Json => {
                let mut line = json();
                line.push('\n');
                self.write(&line);
            }
        }
        let status = kind.status();
        let failed = match &*self.sink.lock().unwrap_or_else(PoisonError::into_inner) {
            Sink::Stdout(stdout) => stdout.failed(),
            #[cfg(test)]
            Sink::Lines(_) => false,
        };
        if status == 0 && failed { 1 } else { status }
    }
}

/// Runs `run` on the runtime of a network command, with the signals counted as interrupts;
/// returns its exit status. `command` names the command in a message on stderr.
pub(crate) fn block_on<F>(command: &str, run: F) -> u8
where
    F: AsyncFnOnce(&mut network::Interrupts) -> u8,
{
    let runtime = match network::runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("{command}: cannot start the runtime: {error}");
            return 1;
        }
    };
    let status = runtime.block_on(async {
        let (mut interrupts, waiting) = match network::Interrupts::listen() {
            Ok(listening) => listening,
            Err(error) => {
                eprintln!("{command}: cannot handle signals: {error}");
                return 1;
            }
        };
        let status = run(&mut interrupts).await;
        waiting.abort();
        status
    });
    // Not dropped: dropping the runtime waits for its blocking threads, and a name lookup that
    // `--connect-timeout` gave up on may still hang in one (`getaddrinfo` cannot be cancelled).
    // The process ends soon anyway, and that thread with it.
    runtime.shutdown_background();
    status
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use dcmkit::core::Vr;
    use dcmkit::dictionary::tags;
    use dcmkit::query::{KeyValue, Level, Matching, Model};

    use super::{Common, Ending, Failure, Kind, Purpose, parse_attribute, parse_key};

    fn read(args: &[&str]) -> Result<Common, String> {
        let mut common = Common::new();
        let mut args = args.iter().map(OsString::from);
        while let Some(arg) = args.next() {
            let arg = arg.into_string().expect("Unicode");
            match common.read(&arg, &mut args) {
                Some(result) => result?,
                None => return Err(format!("not shared: {arg}")),
            }
        }
        Ok(common)
    }

    #[test]
    fn attributes_are_named_by_keyword_or_tag() {
        // Covers: REQ-TOOL-0006
        for name in [
            "PatientName",
            "0010,0010",
            "(0010,0010)",
            "00100010",
            "(00100010)",
        ] {
            assert_eq!(parse_attribute(name), Some(tags::PATIENT_NAME), "{name}");
        }
        for name in [
            "patientname",
            "0010,001",
            "(0010,0010",
            "0010+0010",
            "+010,0010",
            "",
        ] {
            assert_eq!(parse_attribute(name), None, "{name}");
        }
    }

    #[test]
    fn keys_are_checked_against_the_dictionary() {
        // Covers: REQ-TOOL-0006
        let key = parse_key("PatientName=DOE^*").expect("a key");
        assert_eq!(
            (key.tag, key.vr, key.value.as_str()),
            (tags::PATIENT_NAME, Vr::Pn, "DOE^*")
        );
        let key = parse_key("0020,000D").expect("a key");
        assert_eq!(
            (key.tag, key.vr, key.value.as_str()),
            (tags::STUDY_INSTANCE_UID, Vr::Ui, "")
        );
        assert!(parse_key("ReferencedStudySequence").is_ok());
        // Of several VRs, Universal Matching is sent with the first.
        let key = parse_key("ZeroVelocityPixelValue").expect("a key");
        assert_eq!(key.vr, Vr::Us);
        for (text, message) in [
            ("=DOE", "-k needs a key"),
            ("Nobody=1", "neither a keyword"),
            ("QueryRetrieveLevel=STUDY", "--level"),
            ("SpecificCharacterSet=ISO_IR 100", "chosen by the command"),
            ("0009,1001=X", "not in the dictionary"),
            ("0028,0020", "gives (0028,0020) no VR"),
            (
                "ZeroVelocityPixelValue=0",
                "a VR of US or SS by the instance",
            ),
            (
                "QueryRetrieveView=CLASSIC",
                "Enhanced Multi-Frame Image Conversion",
            ),
            ("0010,0000", "no attribute of an Identifier"),
            ("CommandField", "no attribute of an Identifier"),
            ("ReferencedStudySequence=1", "a sequence key"),
            ("Rows=512", "VR US"),
            ("Modality=\u{e9}", "is ASCII"),
        ] {
            let error = parse_key(text).expect_err(text);
            assert!(error.contains(message), "{text}: {error}");
        }
    }

    #[test]
    fn the_defaults_are_a_study_query_of_study_root() {
        // Covers: REQ-TOOL-0006
        let common = read(&[]).expect("no options");
        let args = common
            .finish(&["host".into(), "104".into()], Purpose::Find)
            .expect("arguments");
        assert_eq!(args.query.model(), Model::StudyRoot);
        assert_eq!(args.query.level(), Level::Study);
        assert_eq!(args.ae_title.as_str(), "DCMKIT");
        assert_eq!(args.called_ae.as_str(), "ANY-SCP");
        assert_eq!(args.options.connect_timeout.map(|t| t.as_secs()), Some(30));
        assert_eq!(args.options.artim_timeout.as_secs(), 30);
        assert_eq!(args.options.idle_timeout.map(|t| t.as_secs()), Some(60));
        // The Unique Key of the level, added for Universal Matching.
        let key = args
            .query
            .key(tags::STUDY_INSTANCE_UID)
            .expect("the Unique Key");
        assert_eq!(key.matching(), &Matching::Universal);
        assert_eq!(args.query.keys().len(), 1);
    }

    #[test]
    fn the_kind_of_matching_is_read_from_the_value() {
        // Covers: REQ-TOOL-0006
        let common = read(&[
            "--model",
            "patient",
            "--level=series",
            "-k",
            "PatientID=P1",
            "--key",
            "StudyInstanceUID=1.2.3",
            "-k",
            "SeriesInstanceUID=1.2.3.1\\1.2.3.2",
            "-k",
            "Modality=C?",
            "-k",
            "SeriesDate=20240101-",
            "-k",
            "SeriesDescription",
            "-k",
            "SeriesNumber=4",
            "-k",
            "SeriesNumber=5",
        ])
        .expect("options");
        let query = common
            .finish(&["host".into(), "104".into()], Purpose::Find)
            .expect("arguments")
            .query;
        assert_eq!(
            (query.model(), query.level()),
            (Model::PatientRoot, Level::Series)
        );
        let matching = |tag| query.key(tag).expect("a key").matching().clone();
        assert_eq!(
            matching(tags::PATIENT_ID),
            Matching::Single(KeyValue::Text("P1".into()))
        );
        assert!(
            matches!(matching(tags::SERIES_INSTANCE_UID), Matching::UidList(uids) if uids.len() == 2)
        );
        assert_eq!(matching(tags::MODALITY), Matching::WildCard("C?".into()));
        assert!(matches!(
            matching(tags::SERIES_DATE),
            Matching::Range { .. }
        ));
        assert_eq!(matching(tags::SERIES_DESCRIPTION), Matching::Universal);
        // The last of a key given twice.
        assert_eq!(
            matching(tags::SERIES_NUMBER),
            Matching::Single(KeyValue::Text("5".into()))
        );
    }

    #[test]
    fn a_value_that_is_not_ascii_is_sent_in_utf_8() {
        // Covers: REQ-TOOL-0006
        let common = read(&["-k", "PatientName=M\u{fc}ller"]).expect("options");
        let query = common
            .finish(&["host".into(), "104".into()], Purpose::Find)
            .expect("arguments")
            .query;
        let identifier = query.to_identifier().expect("an Identifier");
        let charset = identifier
            .get(tags::SPECIFIC_CHARACTER_SET)
            .expect("a character set");
        assert_eq!(charset.strings().expect("text"), ["ISO_IR 192"]);
        let name = identifier.get(tags::PATIENT_NAME).expect("the key");
        let text = name.text_in(identifier.character_set()).expect("UTF-8");
        assert_eq!(text.trim_end(), "M\u{fc}ller");
    }

    #[test]
    fn a_query_that_breaks_the_hierarchical_rules_is_a_usage_error() {
        // Covers: REQ-TOOL-0006
        let finish = |args: &[&str], find: bool| {
            let purpose = if find {
                Purpose::Find
            } else {
                Purpose::Retrieve
            };
            read(args)
                .and_then(|common| common.finish(&["host".into(), "104".into()], purpose))
                .map(|_| ())
        };
        // The study level of Patient Root: Patient's Name is a key of the patient level, above.
        let error =
            finish(&["--model", "patient", "-k", "PatientName=DOE"], true).expect_err("above");
        assert!(
            error.starts_with("not a query of the Patient Root model at the STUDY level"),
            "{error}"
        );
        // A key of a level below.
        assert!(finish(&["-k", "SOPInstanceUID"], true).is_err());
        // A retrieve needs the Unique Key of its level.
        assert!(finish(&[], false).is_err());
        assert!(finish(&["-k", "StudyInstanceUID=1.2.3"], false).is_ok());
        let error = finish(&["--model", "study", "--level", "patient"], true).expect_err("level");
        assert_eq!(error, "the Study Root model has no PATIENT level");
        for (args, message) in [
            (&["--model", "worklist"][..], "unknown model worklist"),
            (&["--level", "frame"][..], "unknown level frame"),
            (&["--level", ""][..], "--level needs"),
            (&["--model="][..], "--model needs"),
        ] {
            assert_eq!(
                finish(args, true).expect_err(message).split(' ').next(),
                message.split(' ').next()
            );
        }
    }

    #[test]
    fn a_retrieve_names_its_entities_by_unique_keys_alone() {
        // Covers: REQ-TOOL-0006
        let retrieve = |args: &[&str]| {
            read(args)
                .and_then(|common| common.finish(&["host".into(), "104".into()], Purpose::Retrieve))
                .map(|args| args.query)
        };
        // One UID, or a list of them, at STUDY, SERIES and IMAGE.
        assert!(retrieve(&["-k", "StudyInstanceUID=1.2.3"]).is_ok());
        assert!(retrieve(&["-k", "StudyInstanceUID=1.2.3\\1.2.4"]).is_ok());
        assert!(
            retrieve(&[
                "--model",
                "patient",
                "--level",
                "image",
                "-k",
                "PatientID=P1",
                "-k",
                "StudyInstanceUID=1.2.3",
                "-k",
                "SeriesInstanceUID=1.2.3.1",
                "-k",
                "SOPInstanceUID=1.2.3.1.1\\1.2.3.1.2",
            ])
            .is_ok()
        );
        let query = retrieve(&[
            "--model",
            "patient",
            "--level",
            "patient",
            "-k",
            "PatientID=P1",
        ])
        .expect("one Patient ID");
        assert_eq!(query.keys().len(), 1);
        for (args, message) in [
            // The Unique Key of the level, missing, or not naming entities.
            (
                &[][..],
                "needs -k StudyInstanceUID=..., the Unique Key of the STUDY level",
            ),
            (
                &["-k", "StudyInstanceUID"][..],
                "-k StudyInstanceUID (0020,000D): the Unique Key of the STUDY level needs one \
                 value, or UIDs separated by \\, to name what is retrieved, not Universal \
                 Matching",
            ),
            (
                &[
                    "--model",
                    "patient",
                    "--level",
                    "patient",
                    "-k",
                    "PatientID=P*",
                ][..],
                "-k PatientID (0010,0020): the Unique Key of the PATIENT level needs one value \
                 to name what is retrieved, not Wild Card Matching",
            ),
            // Any other key.
            (
                &["-k", "StudyInstanceUID=1.2.3", "-k", "PatientName=X*"][..],
                "-k PatientName (0010,0010): not a Unique Key of the STUDY level or of a level \
                 above it",
            ),
            (
                &["-k", "StudyInstanceUID=1.2.3", "-k", "StudyDate"][..],
                "-k StudyDate (0008,0020): not a Unique Key",
            ),
            (
                &["--level", "series", "-k", "SeriesInstanceUID=1.2.3.1"][..],
                "not a query of the Study Root model at the SERIES level",
            ),
            (
                &[
                    "-k",
                    "StudyInstanceUID=1.2.3",
                    "-k",
                    "SeriesInstanceUID=1.2.3.1",
                ][..],
                "-k SeriesInstanceUID (0020,000E): not a Unique Key of the STUDY level",
            ),
            (
                &[
                    "-k",
                    "StudyInstanceUID=1.2.3",
                    "-k",
                    "TimezoneOffsetFromUTC=+0100",
                ][..],
                "-k TimezoneOffsetFromUTC (0008,0201): not a Unique Key",
            ),
        ] {
            let error = retrieve(args).expect_err(message);
            assert!(error.starts_with(message), "{args:?}: {error}");
        }
    }

    #[test]
    fn the_first_association_failure_decides() {
        let mut ending = Ending::default();
        assert_eq!(ending.kind(), Kind::Success);
        ending.fail(Failure::new(Kind::Failed, "one"));
        ending.fail(Failure::new(Kind::Timeout, "two"));
        ending.fail(Failure::new(Kind::Aborted, "three"));
        assert_eq!(ending.kind(), Kind::Timeout);
        assert_eq!(ending.message().as_deref(), Some("two; one; three"));
        let statuses = [
            Kind::Success,
            Kind::Failed,
            Kind::Cancelled,
            Kind::Rejected,
            Kind::Aborted,
            Kind::Refused,
            Kind::Timeout,
        ]
        .map(Kind::status);
        assert_eq!(statuses, [0, 1, 1, 3, 4, 5, 6]);
    }
}
