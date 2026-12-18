//! `dcmkit probe` — tell what a peer accepts: the presentation contexts and negotiation items it
//! answers, its implementation, and whether it answers a C-ECHO.
//!
//! Usage: `dcmkit probe [options] [--] <host> <port>`. It requests associations with the
//! application entity at `<host>` and `<port>` (PS3.8 §7.1), proposing the presentation contexts
//! the options give (PS3.8 §9.3.2.2) and the negotiation items of the User Information (PS3.7
//! Annex D.3.3), and reports the answer to each: accepted, with the transfer syntax chosen, or
//! rejected, with the reason (PS3.8 §9.3.3.2); the peer's Implementation Class UID and Version
//! Name, its Maximum Length, and its answers to the negotiation items; or the A-ASSOCIATE-RJ of a
//! rejected association (PS3.8 §9.3.4). Every accepted association is released.
//!
//! The options `echo` has are the same here: `--ae-title` (our AE title, `DCMKIT` by default),
//! `--called-ae` (`ANY-SCP`), `--connect-timeout`, `--acse-timeout`, `--dimse-timeout`, and
//! `--format text|json`.
//!
//! # Presentation contexts
//!
//! `--context AS[:TS[,TS...]]`, repeatable, proposes one presentation context: the abstract
//! syntax `AS` with the transfer syntaxes `TS`, each a UID or a keyword of the registry (PS3.6
//! Annex A), such as `CTImageStorage` or `ExplicitVRLittleEndian`. Without transfer syntaxes it
//! proposes the default list, Implicit VR Little Endian and Explicit VR Little Endian, which
//! `--transfer-syntaxes TS[,TS...]` replaces. `--storage` adds a context for every Storage SOP
//! Class of the registry that is not retired, with the default list. `--contexts-file F` adds one
//! context for each line of `F` in the syntax of `--context`; blank lines and lines that start
//! with `#` are skipped. The contexts keep the order of the options, and one given twice is
//! proposed twice. `--each-transfer-syntax` splits every context into one per transfer syntax,
//! as an acceptor chooses one transfer syntax of each context (PS3.8 §9.3.3.2).
//!
//! The Verification SOP Class, in Implicit VR Little Endian and Explicit VR Little Endian, is the
//! first context of the first association, for the C-ECHO, unless the contexts given propose it;
//! without a context option it is the only one. `--no-echo` proposes it only if given, and sends
//! no C-ECHO.
//!
//! An association has at most 128 presentation contexts (PS3.8 §9.3.2.2): more go to as many
//! associations as they need, one after the other, 128 to each but the last, each numbered 1, 3,
//! 5 and so on. Their answers are one report.
//!
//! # Negotiation items
//!
//! `--max-pdu N` is our Maximum Length (PS3.8 Annex D.1), from 1 to 4294967295 (1048576 by
//! default). `--role AS:scu|scp|both` proposes our roles for `AS` (PS3.7 Annex D.3.3.4),
//! `--async INVOKED:PERFORMED` an Asynchronous Operations Window (PS3.7 Annex D.3.3.3),
//! `--extended AS:HEX` a SOP Class Extended Negotiation with the application information in
//! hexadecimal (PS3.7 Annex D.3.3.5), and `--common-extended AS:SERVICE_CLASS[:RELATED,...]` a
//! SOP Class Common Extended Negotiation (PS3.7 Annex D.3.3.6); each of `--role`, `--extended`
//! and `--common-extended` is repeatable, once for each SOP Class, and goes with the
//! associations that propose a context for it. A user identity (PS3.7 Annex D.3.3.7) is
//! `--user NAME`, with `--passcode-file F` for a user name and passcode, or `--jwt-file F`,
//! `--saml-file F` or `--kerberos-file F`, one of them only; `--positive-response` asks for the
//! server's response. A secret comes only from a file, of which a passcode or a JSON Web Token
//! loses one line ending at its end, and never appears in the report or a message. Our
//! implementation identity is the library's.
//!
//! # Report
//!
//! `--format text`, the default, prints for each association a line with its number and result,
//! the peer's answers to the negotiation items, a line per presentation context as `echo` prints
//! it, the C-ECHO status, `released`, and a summary; it is for people to read, not a stable
//! format to parse. A failure is reported on stderr as
//! `dcmkit probe: <kind>: association <n>: <detail>`, the kind one of `aborted`, `refused` or
//! `timed out`. `--format json` prints one JSON object (RFC
//! 8259) on one line, on failure too, and nothing on stderr: `result` (`completed`, `aborted`,
//! `refused` or `timeout`), `peer`, `ae_title`, `called_ae`, `echo`, and `associations`, a list
//! of objects of `result` (`accepted`, `rejected`, `aborted`, `timeout`, `refused`, `not-tried`),
//! `rejection`, `abort`, `message`, `implementation`, `max_pdu_length`,
//! `asynchronous_operations`, `roles`, `extended`, `user_identity`, and `contexts`; the guide
//! tells them all. A key is absent where it does not apply.
//!
//! `--` ends the options: the arguments after it are the host and the port.
//!
//! Output goes through [`crate::out`]; a closed stdout does not change the exit status.
//!
//! Exit status: the outcome of the probe, not the peer's answers. 0 when every association was
//! answered, accepted and released or rejected; rejected contexts and associations and a C-ECHO
//! answered with another status than Success, or wrongly, are only in the report. 2 for a usage
//! error; 4 when an association was aborted, the peer broke the protocol, or the connection
//! failed, a release that fails included; 5 when the connection could not be opened (refused,
//! unreachable, or a host name that does not resolve); 6 when a timeout ran out. After a 4, 5
//! or 6 the associations left are not tried; after a rejection the next one is.

use std::collections::BTreeSet;
use std::ffi::OsString;
// Writing to a `String` cannot fail: the results of `write!` are dropped.
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read as _;
use std::num::NonZeroU32;
use std::process::ExitCode;
use std::time::Duration;

use dcmkit_core::Uid;
use dcmkit_dictionary::uids;
use dcmkit_net::association::{
    AssociateError, Association, AssociationError, AssociationOptions, Timer,
};
use dcmkit_net::dimse::CEchoRsp;
use dcmkit_net::negotiation::{
    AeTitle, AssociationAccept, AssociationRequest, AsynchronousOperations,
    CommonExtendedNegotiation, ContextResult, Credentials, ExtendedNegotiation, Name,
    ProposedContext, RoleSelection, Roles, UserIdentity,
};
use dcmkit_net::pdu::{Abort, AssociateRj};
use dcmkit_parser::Implementation;
use dcmkit_services::verification::{self, EchoError};

use crate::args;
use crate::json::{self, Object};
use crate::network::{self, Format};
use crate::out::Stdout;

const USAGE: &str =
    "usage: dcmkit probe [--context AS[:TS[,TS...]]]... [--storage] [--contexts-file F]
                   [--transfer-syntaxes TS[,TS...]] [--each-transfer-syntax] [--no-echo]
                   [--max-pdu N] [--role AS:scu|scp|both]... [--async INVOKED:PERFORMED]
                   [--extended AS:HEX]... [--common-extended AS:SERVICE_CLASS[:RELATED,...]]...
                   [--user NAME [--passcode-file F] | --jwt-file F | --saml-file F |
                    --kerberos-file F] [--positive-response]
                   [--ae-title T] [--called-ae T] [--connect-timeout S] [--acse-timeout S]
                   [--dimse-timeout S] [--format text|json] [--] <host> <port>

Tells what the DICOM application entity at <host> and <port> accepts: it requests associations
proposing the presentation contexts and negotiation items the options give, reports the answer
to each, sends a C-ECHO request (PS3.7 §9.1.5) on the first association that accepts the
Verification SOP Class, and releases each association. The text is for people to read, not a
stable format to parse; for that, `--format json` prints one JSON object.

Presentation contexts (PS3.8 §9.3.2.2):
  --context AS[:TS[,TS...]]   propose abstract syntax AS with transfer syntaxes TS (repeatable);
                              each a UID or a registry keyword such as CTImageStorage or
                              ExplicitVRLittleEndian; without TS, the default list
  --storage                   propose every Storage SOP Class that is not retired
  --contexts-file F           propose a context for each line of F, in the syntax of --context;
                              blank lines and lines starting with # are skipped
  --transfer-syntaxes TS,...  the default list (Implicit VR Little Endian, Explicit VR Little
                              Endian unless given)
  --each-transfer-syntax      one context per abstract syntax and transfer syntax
  --no-echo                   neither propose the Verification SOP Class unless given nor send
                              a C-ECHO

The Verification SOP Class is the first context unless the contexts given propose it, and alone
without a context option. More than 128 contexts go to several associations, 128 to each.

Negotiation items (PS3.7 Annex D.3.3):
  --max-pdu N                 our Maximum Length, 1 to 4294967295 (1048576 by default)
  --role AS:scu|scp|both      our roles for AS (repeatable)
  --async INVOKED:PERFORMED   the Asynchronous Operations Window, numbers to 65535, 0 unlimited
  --extended AS:HEX           a SOP Class Extended Negotiation, the information in hexadecimal
                              (repeatable)
  --common-extended AS:SERVICE_CLASS[:RELATED,...]
                              a SOP Class Common Extended Negotiation (repeatable)
  --user NAME                 a user identity: a user name
  --passcode-file F           with --user: a user name and the passcode in F
  --jwt-file F                a user identity: the JSON Web Token in F
  --saml-file F               a user identity: the SAML assertion in F
  --kerberos-file F           a user identity: the Kerberos service ticket in F
  --positive-response         ask for the server's response to the user identity

--role, --extended and --common-extended go with the associations that propose a context for
their AS. A secret comes from a file only; a passcode or a JSON Web Token loses one line ending
at its end. It never appears in the report.

  --ae-title T         our AE title, the calling one (DCMKIT by default)
  --called-ae T        the peer's AE title, the called one (ANY-SCP by default)
  --connect-timeout S  seconds to wait for each TCP connection (30 by default)
  --acse-timeout S     seconds to wait for the answer to each association request and to its
                       release (30 by default)
  --dimse-timeout S    seconds to wait for the C-ECHO response (60 by default)
  --format text        per association its answers, a line per presentation context, the C-ECHO
                       status, and a summary; a failure on stderr as
                       `dcmkit probe: <kind>: association <n>: <detail>` (the default)
  --format json        one JSON object on one line, on failure too: result, peer, ae_title,
                       called_ae, echo, associations
  -h, --help           print this help
  --                   end of options: what follows are the host and the port

An AE title is 1 to 16 characters of printable ASCII without a backslash; a timeout is a
positive decimal number of seconds, such as 0.5.

Exit status: 0 when every association was answered, accepted and released or rejected, whatever
the peer accepted and whatever the C-ECHO status; 2 for a usage error; 4 when an association was
aborted, the peer broke the protocol, or the connection failed or a release did; 5 when the
connection could not be opened (refused, unreachable, or the host not found); 6 when a timeout
ran out. After a 4, 5 or 6 the associations left are not tried.";

/// The called AE title unless `--called-ae` gives another.
const DEFAULT_CALLED_AE: AeTitle = match AeTitle::new("ANY-SCP") {
    Ok(title) => title,
    Err(_) => panic!("not an AE title"),
};

/// The default `--connect-timeout`.
const DEFAULT_CONNECT_TIMEOUT: Duration = AssociationOptions::DEFAULT_CONNECT_TIMEOUT;

/// The longest field of a user identity: its length is a 2-byte number (PS3.7 Table D.3-14).
const MAX_SECRET_LEN: u64 = 0xFFFF;

/// A UID of the registry. Evaluated at compile time: an invalid one fails the build.
const fn standard_uid(uid: &str) -> Uid {
    match Uid::new(uid) {
        Ok(uid) => uid,
        Err(_) => panic!("not a UID"),
    }
}

/// The Verification SOP Class (PS3.4 Annex A).
const VERIFICATION: Uid = standard_uid(uids::VERIFICATION);

/// The transfer syntaxes of a context that names none, unless `--transfer-syntaxes` gives
/// others, and those of the Verification SOP Class.
const DEFAULT_TRANSFER_SYNTAXES: [Uid; 2] = [
    standard_uid(uids::IMPLICIT_VR_LITTLE_ENDIAN),
    standard_uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
];

/// A presentation context as the options give it.
struct Spec {
    abstract_syntax: Uid,
    /// `None` for the default list.
    transfer_syntaxes: Option<Vec<Uid>>,
}

/// What the command line asks for.
struct Args {
    host: String,
    port: u16,
    ae_title: AeTitle,
    called_ae: AeTitle,
    /// The connect, ARTIM and idle timeouts.
    options: AssociationOptions,
    format: Format,
    /// The request of each association, in order.
    requests: Vec<AssociationRequest>,
    /// Whether to send a C-ECHO.
    echo: bool,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit probe: {message}\n{USAGE}"))
}

/// The UID `text` names: a UID, or a keyword of the registry (PS3.6 Annex A).
fn parse_uid(text: &str) -> Result<Uid, String> {
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        return Uid::new(text).map_err(|error| format!("not a UID: {text:?}: {error}"));
    }
    dcmkit_dictionary::uid_by_keyword(text)
        .and_then(|entry| Uid::new(entry.value).ok())
        .ok_or_else(|| format!("neither a UID nor a keyword of the registry: {text:?}"))
}

/// The UIDs of a comma-separated list, none of them empty.
fn parse_uids(text: &str) -> Result<Vec<Uid>, String> {
    text.split(',').map(parse_uid).collect()
}

/// A presentation context, `AS[:TS[,TS...]]`.
fn parse_spec(text: &str) -> Result<Spec, String> {
    let (abstract_syntax, transfer_syntaxes) = match text.split_once(':') {
        Some((abstract_syntax, list)) => (abstract_syntax, Some(parse_uids(list)?)),
        None => (text, None),
    };
    Ok(Spec {
        abstract_syntax: parse_uid(abstract_syntax)?,
        transfer_syntaxes,
    })
}

/// The presentation contexts of a contexts file: one for each line that is neither blank nor a
/// comment.
fn parse_contexts_file(path: &str) -> Result<Vec<Spec>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read --contexts-file {path}: {error}"))?;
    let mut specs = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let spec = parse_spec(line)
            .map_err(|error| format!("--contexts-file {path}, line {}: {error}", index + 1))?;
        specs.push(spec);
    }
    Ok(specs)
}

/// The value of `option` split at its first colon, or the message of the usage error.
fn split_pair<'a>(option: &str, value: &'a str, form: &str) -> Result<(&'a str, &'a str), String> {
    value
        .split_once(':')
        .ok_or_else(|| format!("{option} needs {form}, not {value:?}"))
}

/// The roles of `--role`.
fn parse_roles(value: &str) -> Result<Roles, String> {
    match value {
        "scu" => Ok(Roles::SCU),
        "scp" => Ok(Roles::SCP),
        "both" => Ok(Roles::BOTH),
        other => Err(format!("--role needs scu, scp or both, not {other:?}")),
    }
}

/// A number of `--async`, 0 to 65535.
fn parse_u16(option: &str, value: &str) -> Result<u16, String> {
    value
        .parse()
        .ok()
        .filter(|_| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| format!("{option} needs numbers from 0 to 65535, not {value:?}"))
}

/// The Asynchronous Operations Window of `--async`, `INVOKED:PERFORMED`.
fn parse_window(value: &str) -> Result<AsynchronousOperations, String> {
    let (invoked, performed) = split_pair("--async", value, "INVOKED:PERFORMED")?;
    Ok(AsynchronousOperations {
        invoked: parse_u16("--async", invoked)?,
        performed: parse_u16("--async", performed)?,
    })
}

/// The Maximum Length of `--max-pdu`, 1 to 4294967295.
fn parse_max_pdu(value: &str) -> Result<NonZeroU32, String> {
    let digits = !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    match value.parse::<u32>().ok().filter(|_| digits) {
        // The library always bounds what it receives (`AssociateError::NoMaximumLength`).
        Some(0) => Err(
            "--max-pdu 0, no maximum, cannot be proposed: the PDUs received are always bounded"
                .to_owned(),
        ),
        Some(length) => NonZeroU32::new(length)
            .ok_or_else(|| format!("--max-pdu needs a number from 1 to 4294967295, not {value:?}")),
        None => Err(format!(
            "--max-pdu needs a number from 1 to 4294967295, not {value:?}"
        )),
    }
}

/// The bytes of hexadecimal `text`, two digits for each.
fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    let message = || format!("--extended needs pairs of hexadecimal digits, not {text:?}");
    if !text.len().is_multiple_of(2) {
        return Err(message());
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .filter(|pair| pair.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(message)
        })
        .collect()
}

/// The content of the secret file `path` of `option`, which never appears in a message: at most
/// 65535 bytes, not empty, and without one line ending at its end where `text` says so.
fn read_secret(option: &str, path: &str, text: bool) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_SECRET_LEN + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("cannot read {option} {path}: {error}"))?;
    if bytes.len() as u64 > MAX_SECRET_LEN {
        return Err(format!("{option} {path} is longer than 65535 bytes"));
    }
    if text {
        if bytes.ends_with(b"\r\n") {
            bytes.truncate(bytes.len() - 2);
        } else if bytes.ends_with(b"\n") {
            bytes.truncate(bytes.len() - 1);
        }
    }
    if bytes.is_empty() {
        return Err(format!("{option} {path} is empty"));
    }
    Ok(bytes)
}

/// The user identity options, as given.
#[derive(Default)]
struct IdentityOptions {
    user: Option<String>,
    passcode_file: Option<String>,
    /// The option of a token file, and the file.
    token: Option<(&'static str, String)>,
    positive_response: bool,
}

impl IdentityOptions {
    /// The message of the usage error for a second user identity.
    fn twice(option: &str) -> String {
        format!("one user identity only: {option} is given twice")
    }

    fn set_user(&mut self, user: String) -> Result<(), String> {
        if user.is_empty() {
            return Err("--user needs a user name".to_owned());
        }
        if self.user.replace(user).is_some() {
            return Err(Self::twice("--user"));
        }
        Ok(())
    }

    fn set_passcode_file(&mut self, path: String) -> Result<(), String> {
        if self.passcode_file.replace(path).is_some() {
            return Err(Self::twice("--passcode-file"));
        }
        Ok(())
    }

    fn set_token(&mut self, token: (&'static str, String)) -> Result<(), String> {
        let second = token.0;
        match self.token.replace(token) {
            Some((first, _)) if first == second => Err(Self::twice(first)),
            Some((first, _)) => Err(format!(
                "one user identity only: {first} and {second} cannot go together"
            )),
            None => Ok(()),
        }
    }

    /// The user identity, its files read, or the message of the usage error.
    fn identity(self) -> Result<Option<UserIdentity>, String> {
        let credentials = match (self.user, self.passcode_file, self.token) {
            (None, None, None) => {
                if self.positive_response {
                    return Err("--positive-response needs a user identity".to_owned());
                }
                return Ok(None);
            }
            (Some(_), _, Some((option, _))) => {
                return Err(format!(
                    "one user identity only: --user and {option} cannot go together"
                ));
            }
            (None, Some(_), _) => return Err("--passcode-file needs --user".to_owned()),
            (Some(user), None, None) => Credentials::Username(user.into_bytes()),
            (Some(user), Some(path), None) => Credentials::UsernameAndPasscode {
                username: user.into_bytes(),
                passcode: read_secret("--passcode-file", &path, true)?,
            },
            (None, None, Some((option, path))) => match option {
                "--jwt-file" => Credentials::JsonWebToken(read_secret(option, &path, true)?),
                "--saml-file" => Credentials::SamlAssertion(read_secret(option, &path, false)?),
                _ => Credentials::KerberosTicket(read_secret(option, &path, false)?),
            },
        };
        Ok(Some(UserIdentity {
            credentials,
            positive_response_requested: self.positive_response,
        }))
    }
}

/// The negotiation items for each SOP Class, as given.
#[derive(Default)]
struct PerSopClass {
    roles: Vec<RoleSelection>,
    extended: Vec<ExtendedNegotiation>,
    common_extended: Vec<CommonExtendedNegotiation>,
}

/// Fails if `sop_class` already has an item of `option` in `items`.
fn once<T>(
    option: &str,
    items: &[T],
    sop_class: Uid,
    of: impl Fn(&T) -> &Name,
) -> Result<(), String> {
    if items.iter().any(|item| of(item).uid() == Some(sop_class)) {
        return Err(format!("{option} is given twice for {sop_class}"));
    }
    Ok(())
}

impl PerSopClass {
    fn role(&mut self, value: &str) -> Result<(), String> {
        let (sop_class, roles) = split_pair("--role", value, "AS:scu|scp|both")?;
        let sop_class = parse_uid(sop_class).map_err(|error| format!("--role: {error}"))?;
        once("--role", &self.roles, sop_class, |item| &item.sop_class)?;
        self.roles.push(RoleSelection {
            sop_class: sop_class.into(),
            roles: parse_roles(roles)?,
        });
        Ok(())
    }

    fn extended(&mut self, value: &str) -> Result<(), String> {
        let (sop_class, hex) = split_pair("--extended", value, "AS:HEX")?;
        let sop_class = parse_uid(sop_class).map_err(|error| format!("--extended: {error}"))?;
        once("--extended", &self.extended, sop_class, |item| {
            &item.sop_class
        })?;
        self.extended.push(ExtendedNegotiation {
            sop_class: sop_class.into(),
            information: parse_hex(hex)?,
        });
        Ok(())
    }

    fn common_extended(&mut self, value: &str) -> Result<(), String> {
        let option = "--common-extended";
        let (sop_class, rest) = split_pair(option, value, "AS:SERVICE_CLASS[:RELATED,...]")?;
        let (service_class, related) = match rest.split_once(':') {
            Some((service_class, related)) => (service_class, parse_uids(related)),
            None => (rest, Ok(Vec::new())),
        };
        let error = |error| format!("{option}: {error}");
        let sop_class = parse_uid(sop_class).map_err(error)?;
        once(option, &self.common_extended, sop_class, |item| {
            &item.sop_class
        })?;
        self.common_extended.push(CommonExtendedNegotiation::new(
            sop_class,
            parse_uid(service_class).map_err(error)?,
            related.map_err(error)?,
        ));
        Ok(())
    }

    /// Fails for an item whose SOP Class no context proposes.
    fn check(&self, proposed: &BTreeSet<Uid>) -> Result<(), String> {
        let names = (self.roles.iter().map(|item| ("--role", &item.sop_class)))
            .chain(
                self.extended
                    .iter()
                    .map(|item| ("--extended", &item.sop_class)),
            )
            .chain(
                self.common_extended
                    .iter()
                    .map(|item| ("--common-extended", &item.sop_class)),
            );
        for (option, name) in names {
            if name.uid().is_none_or(|uid| !proposed.contains(&uid)) {
                return Err(format!("{option} names {name}, which no context proposes"));
            }
        }
        Ok(())
    }

    /// The items of these for the SOP Classes of `contexts`.
    fn of(&self, contexts: &[ProposedContext]) -> PerSopClass {
        let proposes = |name: &Name| {
            contexts
                .iter()
                .any(|context| &context.abstract_syntax == name)
        };
        PerSopClass {
            roles: (self.roles.iter())
                .filter(|item| proposes(&item.sop_class))
                .cloned()
                .collect(),
            extended: (self.extended.iter())
                .filter(|item| proposes(&item.sop_class))
                .cloned()
                .collect(),
            common_extended: (self.common_extended.iter())
                .filter(|item| proposes(&item.sop_class))
                .cloned()
                .collect(),
        }
    }
}

/// Everything the options give, before the requests are made from it.
struct Proposal {
    specs: Vec<Spec>,
    transfer_syntaxes: Vec<Uid>,
    each_transfer_syntax: bool,
    echo: bool,
    maximum_length: Option<NonZeroU32>,
    asynchronous_operations: Option<AsynchronousOperations>,
    per_sop_class: PerSopClass,
    identity: IdentityOptions,
}

impl Proposal {
    /// The request of each association, or the message of the usage error.
    fn requests(
        self,
        called: AeTitle,
        calling: AeTitle,
    ) -> Result<Vec<AssociationRequest>, String> {
        let identity = self.identity.identity()?;
        let defaults = &self.transfer_syntaxes;
        let mut contexts: Vec<(Uid, Vec<Uid>)> = Vec::new();
        let has_verification = self
            .specs
            .iter()
            .any(|spec| spec.abstract_syntax == VERIFICATION);
        if self.echo && !has_verification {
            contexts.push((VERIFICATION, DEFAULT_TRANSFER_SYNTAXES.to_vec()));
        }
        contexts.extend(self.specs.into_iter().map(|spec| {
            let syntaxes = spec.transfer_syntaxes.unwrap_or_else(|| defaults.clone());
            (spec.abstract_syntax, syntaxes)
        }));
        if self.each_transfer_syntax {
            contexts = contexts
                .into_iter()
                .flat_map(|(abstract_syntax, syntaxes)| {
                    syntaxes
                        .into_iter()
                        .map(move |syntax| (abstract_syntax, vec![syntax]))
                })
                .collect();
        }
        if contexts.is_empty() {
            return Err("nothing to propose: --no-echo needs a context".to_owned());
        }
        let proposed = contexts.iter().map(|(uid, _)| *uid).collect();
        self.per_sop_class.check(&proposed)?;
        let batches = ProposedContext::batched(contexts);
        let count = batches.len();
        let mut requests = Vec::with_capacity(count);
        for (index, batch) in batches.into_iter().enumerate() {
            let items = self.per_sop_class.of(&batch);
            let mut request =
                AssociationRequest::new(called, calling, Implementation::LIBRARY, batch);
            let user = &mut request.user_information;
            user.maximum_length = self.maximum_length;
            user.asynchronous_operations = self.asynchronous_operations;
            user.roles = items.roles;
            user.extended = items.extended;
            user.common_extended = items.common_extended;
            user.user_identity.clone_from(&identity);
            // What cannot be sent is a usage error, before anything is.
            if let Err(error) = request.to_pdu() {
                return Err(if count == 1 {
                    format!("cannot propose this: {error}")
                } else {
                    format!("cannot propose association {}: {error}", index + 1)
                });
            }
            requests.push(request);
        }
        Ok(requests)
    }

    /// The proposal without options: the Verification SOP Class alone, and the library's
    /// Maximum Length.
    fn new() -> Self {
        Self {
            specs: Vec::new(),
            transfer_syntaxes: DEFAULT_TRANSFER_SYNTAXES.to_vec(),
            each_transfer_syntax: false,
            echo: true,
            maximum_length: AssociationRequest::new(
                DEFAULT_CALLED_AE,
                DEFAULT_CALLED_AE,
                Implementation::LIBRARY,
                Vec::new(),
            )
            .user_information
            .maximum_length,
            asynchronous_operations: None,
            per_sop_class: PerSopClass::default(),
            identity: IdentityOptions::default(),
        }
    }

    /// Takes `option`, with its value from `args` if it has one: `None` if it is none of the
    /// proposal's, else whether it is valid, or the message of the usage error.
    fn option(
        &mut self,
        option: &str,
        args: &mut impl Iterator<Item = OsString>,
    ) -> Option<Result<(), String>> {
        let mut value = |name: &str| network::option_value(option, name, args);
        let result = match option {
            "--storage" => {
                self.specs.extend(storage_sop_classes());
                Ok(())
            }
            "--each-transfer-syntax" => {
                self.each_transfer_syntax = true;
                Ok(())
            }
            "--no-echo" => {
                self.echo = false;
                Ok(())
            }
            "--positive-response" => {
                self.identity.positive_response = true;
                Ok(())
            }
            _ => {
                if let Some(value) = value("--context") {
                    parse_spec(&value)
                        .map(|spec| self.specs.push(spec))
                        .map_err(|error| format!("--context: {error}"))
                } else if let Some(path) = value("--contexts-file") {
                    parse_contexts_file(&path).map(|specs| self.specs.extend(specs))
                } else if let Some(value) = value("--transfer-syntaxes") {
                    parse_uids(&value)
                        .map(|syntaxes| self.transfer_syntaxes = syntaxes)
                        .map_err(|error| format!("--transfer-syntaxes: {error}"))
                } else if let Some(value) = value("--max-pdu") {
                    parse_max_pdu(&value).map(|length| self.maximum_length = Some(length))
                } else if let Some(value) = value("--role") {
                    self.per_sop_class.role(&value)
                } else if let Some(value) = value("--async") {
                    parse_window(&value).map(|window| self.asynchronous_operations = Some(window))
                } else if let Some(value) = value("--extended") {
                    self.per_sop_class.extended(&value)
                } else if let Some(value) = value("--common-extended") {
                    self.per_sop_class.common_extended(&value)
                } else if let Some(user) = value("--user") {
                    self.identity.set_user(user)
                } else if let Some(path) = value("--passcode-file") {
                    self.identity.set_passcode_file(path)
                } else if let Some(token) = ["--jwt-file", "--saml-file", "--kerberos-file"]
                    .into_iter()
                    .find_map(|name| value(name).map(|path| (name, path)))
                {
                    self.identity.set_token(token)
                } else {
                    return None;
                }
            }
        };
        Some(result)
    }
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut ae_title = network::DEFAULT_AE_TITLE;
    let mut called_ae = DEFAULT_CALLED_AE;
    let mut connect_timeout = DEFAULT_CONNECT_TIMEOUT;
    let mut options = AssociationOptions::new();
    let mut format = Format::Text;
    let mut proposal = Proposal::new();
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
        } else if let Some(result) = proposal.option(option, &mut args) {
            result.map_err(usage)?;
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
    let (host, port) = network::parse_peer(&operands).map_err(usage)?;
    let echo = proposal.echo;
    let requests = proposal.requests(called_ae, ae_title).map_err(usage)?;
    Ok(Args {
        host,
        port,
        ae_title,
        called_ae,
        options: options.with_connect_timeout(Some(connect_timeout)),
        format,
        requests,
        echo,
    })
}

/// A context for every Storage SOP Class of the registry that is not retired (PS3.6 Annex A,
/// PS3.4 Annex B), in the order of their UIDs, with the default list.
fn storage_sop_classes() -> impl Iterator<Item = Spec> {
    dcmkit_dictionary::uid_entries()
        .iter()
        .filter(|entry| entry.is_storage_sop_class() && !entry.retired)
        .filter_map(|entry| Uid::new(entry.value).ok())
        .map(|abstract_syntax| Spec {
            abstract_syntax,
            transfer_syntaxes: None,
        })
}

/// How the probe ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Every association was answered.
    Completed,
    /// An association was aborted or failed.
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
            Self::Completed => 0,
            Self::Aborted => 4,
            Self::Refused => 5,
            Self::Timeout => 6,
        }
    }

    /// `result` in JSON.
    const fn token(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Aborted => "aborted",
            Self::Refused => "refused",
            Self::Timeout => "timeout",
        }
    }

    /// The kind in a message on stderr.
    const fn text(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Aborted => "aborted",
            Self::Refused => "refused",
            Self::Timeout => "timed out",
        }
    }
}

/// What became of one association.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Accepted,
    Rejected,
    Aborted,
    Timeout,
    Refused,
    NotTried,
}

impl Outcome {
    /// `result` in JSON, and in text.
    const fn token(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Aborted => "aborted",
            Self::Timeout => "timeout",
            Self::Refused => "refused",
            Self::NotTried => "not-tried",
        }
    }

    /// How the probe ends after this outcome, unless it goes on.
    const fn kind(self) -> Option<Kind> {
        match self {
            Self::Accepted | Self::Rejected | Self::NotTried => None,
            Self::Aborted => Some(Kind::Aborted),
            Self::Timeout => Some(Kind::Timeout),
            Self::Refused => Some(Kind::Refused),
        }
    }
}

/// The request of one association and what became of it.
struct AssociationReport {
    request: AssociationRequest,
    outcome: Outcome,
    rejection: Option<AssociateRj>,
    abort: Option<Abort>,
    /// What went wrong, for a failure.
    message: Option<String>,
    /// The acceptance, once accepted.
    acceptance: Option<AssociationAccept>,
    /// Whether the association was released.
    released: bool,
}

impl AssociationReport {
    fn new(request: AssociationRequest, outcome: Outcome) -> Self {
        Self {
            request,
            outcome,
            rejection: None,
            abort: None,
            message: None,
            acceptance: None,
            released: false,
        }
    }

    /// Records that the established association failed with `error`, as `what` says.
    fn failed(&mut self, what: &str, error: &AssociationError) {
        self.outcome = match error {
            AssociationError::Timeout(_) => Outcome::Timeout,
            _ => Outcome::Aborted,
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
}

/// What became of the C-ECHO.
enum Echo {
    /// The response came.
    Response(CEchoRsp),
    /// No association accepted the Verification SOP Class.
    NotAccepted,
    /// It was answered wrongly, or the association failed before it was.
    Failed(String),
}

/// What became of the probe.
struct Report {
    kind: Kind,
    associations: Vec<AssociationReport>,
    /// The C-ECHO, and the index of the association it was sent on, if any.
    echo: Option<(Option<usize>, Echo)>,
}

/// The A-ASSOCIATE-RQ of an association that could not be established, and why.
fn not_established(
    request: AssociationRequest,
    error: &AssociateError,
    args: &Args,
) -> AssociationReport {
    let peer = network::peer_text(&args.host, args.port);
    let (outcome, message) = match error {
        AssociateError::Rejected(rejection) => {
            (Outcome::Rejected, network::rejection_text(*rejection))
        }
        AssociateError::Aborted(abort) => (
            Outcome::Aborted,
            format!(
                "the peer aborted the association {}",
                network::abort_text(*abort)
            ),
        ),
        // The connection could not be opened: the messages name the peer.
        AssociateError::Connect(error) => (
            Outcome::Refused,
            format!("cannot connect to {peer}: {error}"),
        ),
        AssociateError::Timeout(Timer::Connect) => (
            Outcome::Timeout,
            format!(
                "connect timeout: no connection to {peer} within {} s",
                args.options
                    .connect_timeout
                    .unwrap_or(DEFAULT_CONNECT_TIMEOUT)
                    .as_secs_f64()
            ),
        ),
        AssociateError::Timeout(_) => (Outcome::Timeout, error.to_string()),
        // The connection is open: what fails now is the association, or the connection under
        // it.
        _ => (Outcome::Aborted, error.to_string()),
    };
    let mut report = AssociationReport::new(request, outcome);
    match error {
        AssociateError::Rejected(rejection) => report.rejection = Some(*rejection),
        AssociateError::Aborted(abort) => report.abort = Some(*abort),
        _ => {}
    }
    // A rejection is an answer, not a failure: it is in the report alone.
    if outcome != Outcome::Rejected {
        report.message = Some(message);
    }
    report
}

/// Sends the C-ECHO on `association`, and records what became of it; `None` when the
/// association did not accept the Verification SOP Class, so that it was not sent.
async fn echo<S>(association: &mut Association<S>, report: &mut AssociationReport) -> Option<Echo>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    match verification::echo(association).await {
        Ok(response) => Some(Echo::Response(response)),
        Err(EchoError::NotAccepted) => None,
        // A wrong answer: the association goes on.
        Err(
            error @ (EchoError::Unexpected(_)
            | EchoError::MessageIdMismatch { .. }
            | EchoError::Malformed(_)),
        ) => Some(Echo::Failed(error.to_string())),
        // The association is over after the others.
        Err(EchoError::Association(error)) => {
            report.failed("C-ECHO", &error);
            Some(Echo::Failed(error.to_string()))
        }
        Err(EchoError::Aborted(abort)) => {
            let message = format!(
                "the peer aborted the association {} before it responded",
                network::abort_text(abort)
            );
            report.outcome = Outcome::Aborted;
            report.abort = Some(abort);
            report.message = Some(format!("C-ECHO: {message}"));
            Some(Echo::Failed(message))
        }
        Err(error) => {
            report.outcome = Outcome::Aborted;
            report.message = Some(format!("C-ECHO: {error}"));
            Some(Echo::Failed(error.to_string()))
        }
    }
}

/// Requests each association in turn, sends the C-ECHO on the first that accepts the
/// Verification SOP Class, and releases each.
async fn run(args: &Args) -> Report {
    let address = (args.host.as_str(), args.port);
    let mut associations: Vec<AssociationReport> = Vec::with_capacity(args.requests.len());
    let mut stopped = None;
    let mut sent_echo = None;
    for (index, request) in args.requests.iter().enumerate() {
        if stopped.is_some() {
            associations.push(AssociationReport::new(request.clone(), Outcome::NotTried));
            continue;
        }
        let mut association =
            match Association::connect(address, request.clone(), &args.options).await {
                Ok(association) => association,
                Err(error) => {
                    let report = not_established(request.clone(), &error, args);
                    stopped = report.outcome.kind();
                    associations.push(report);
                    continue;
                }
            };
        let mut report = AssociationReport::new(request.clone(), Outcome::Accepted);
        report.acceptance = Some(association.acceptance().clone());
        if args.echo && sent_echo.is_none() {
            sent_echo = echo(&mut association, &mut report)
                .await
                .map(|echo| (Some(index), echo));
        }
        if report.outcome == Outcome::Accepted {
            match association.release().await {
                Ok(()) => report.released = true,
                Err(error) => report.failed("release", &error),
            }
        }
        stopped = report.outcome.kind();
        associations.push(report);
    }
    // Not accepted once every association that proposes the Verification SOP Class has been
    // answered, accepted or rejected, without it; not reached otherwise.
    let answered = associations
        .iter()
        .filter(|association| {
            let verification = Name::from(VERIFICATION);
            (association.request.contexts.iter())
                .any(|context| context.abstract_syntax == verification)
        })
        .all(|association| {
            association.acceptance.is_some() || association.outcome == Outcome::Rejected
        });
    let echo = match sent_echo {
        None if args.echo && answered => Some((None, Echo::NotAccepted)),
        echo => echo,
    };
    Report {
        kind: stopped.unwrap_or(Kind::Completed),
        associations,
        echo,
    }
}

/// The ID, abstract syntax and transfer syntaxes of each proposed context of `association`,
/// with its result: `None` where the association was not negotiated, and `Some(None)` where the
/// acceptance has no answer for it.
fn contexts_of(
    association: &AssociationReport,
) -> impl Iterator<Item = (&ProposedContext, Option<Option<&ContextResult>>)> {
    association.request.contexts.iter().map(|proposed| {
        let result = association.acceptance.as_ref().map(|acceptance| {
            acceptance
                .contexts
                .iter()
                .find(|answer| answer.id == proposed.id)
                .map(|answer| &answer.result)
        });
        (proposed, result)
    })
}

/// The roles of a requestor as people read them.
fn roles_text(roles: Roles) -> &'static str {
    match (roles.scu, roles.scp) {
        (true, true) => "SCU and SCP",
        (true, false) => "SCU",
        (false, true) => "SCP",
        (false, false) => "neither SCU nor SCP",
    }
}

/// Bytes in lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// A Maximum Length as people read it.
fn maximum_text(maximum: Option<NonZeroU32>) -> String {
    maximum.map_or_else(|| "no maximum".to_owned(), |length| length.to_string())
}

/// The C-ECHO as text: one line.
fn echo_text(echo: &Echo) -> String {
    match echo {
        Echo::Response(response) => {
            let mut line = format!(
                "C-ECHO status {} ({})",
                response.status,
                network::status_name(response.status)
            );
            if let Some(comment) = &response.detail.error_comment {
                let _ = write!(line, ", error comment {:?}", comment.to_string());
            }
            line
        }
        Echo::NotAccepted => {
            "C-ECHO not sent: no association accepted the Verification SOP Class with us as its SCU"
                .to_owned()
        }
        Echo::Failed(message) => format!("C-ECHO failed: {message}"),
    }
}

/// The answers to the negotiation items of an accepted association, a line each.
fn acceptance_text(
    out: &mut String,
    association: &AssociationReport,
    acceptance: &AssociationAccept,
) {
    let answer = &acceptance.user_information;
    let proposal = &association.request.user_information;
    if let Some(window) = answer.asynchronous_operations {
        let _ = writeln!(
            out,
            "  asynchronous operations: {} invoked, {} performed",
            window.invoked, window.performed
        );
    }
    for selection in &proposal.roles {
        let answered = answer
            .roles
            .iter()
            .find(|answered| answered.sop_class == selection.sop_class);
        let _ = writeln!(
            out,
            "  role {}: {}",
            network::uid_text(&selection.sop_class),
            answered.map_or("not answered (SCU)", |answered| roles_text(answered.roles))
        );
    }
    for negotiation in &proposal.extended {
        let answered = answer
            .extended
            .iter()
            .find(|answered| answered.sop_class == negotiation.sop_class);
        let _ = writeln!(
            out,
            "  extended negotiation {}: {}",
            network::uid_text(&negotiation.sop_class),
            answered.map_or_else(
                || "not answered".to_owned(),
                |answered| hex(&answered.information)
            )
        );
    }
    if proposal.user_identity.is_some() {
        out.push_str(if answer.server_response.is_some() {
            "  user identity: server response received\n"
        } else {
            "  user identity: no server response\n"
        });
    }
}

/// The report as text: the lines for stdout, and the message for stderr.
fn text(report: &Report) -> (String, Option<String>) {
    let mut out = String::new();
    let mut error = None;
    let (mut proposed, mut accepted) = (0, 0);
    for (index, association) in report.associations.iter().enumerate() {
        let number = index + 1;
        let _ = write!(out, "association {number}: ");
        match (&association.acceptance, association.rejection) {
            (Some(acceptance), _) => {
                let identity = &acceptance.user_information.implementation;
                out.push_str("accepted");
                // Accepted, and then lost, in the C-ECHO or the release.
                match association.outcome {
                    Outcome::Aborted => out.push_str(", then aborted"),
                    Outcome::Timeout => out.push_str(", then timed out"),
                    _ => {}
                }
                let _ = write!(out, ", implementation {}", identity.class_uid);
                if let Some(name) = &identity.version_name {
                    let _ = write!(out, " ({})", String::from_utf8_lossy(name).escape_debug());
                }
                let _ = writeln!(
                    out,
                    ", max PDU length {}",
                    maximum_text(acceptance.user_information.maximum_length)
                );
                acceptance_text(&mut out, association, acceptance);
            }
            (None, Some(rejection)) => {
                let _ = writeln!(out, "rejected: {}", network::rejection_text(rejection));
            }
            (None, None) => {
                let _ = writeln!(out, "{}", association.outcome.token().replace('-', " "));
            }
        }
        for (context, result) in contexts_of(association) {
            proposed += 1;
            let result = match result {
                Some(Some(ContextResult::Accepted(transfer_syntax))) => {
                    accepted += 1;
                    format!("accepted, {}", network::uid_text(transfer_syntax))
                }
                Some(Some(result)) => format!("rejected: {}", network::context_result(result)),
                Some(None) => "no-answer".to_owned(),
                None => "not-negotiated".to_owned(),
            };
            let _ = writeln!(
                out,
                "context {}: {}: {result}",
                context.id,
                network::uid_text(&context.abstract_syntax)
            );
        }
        if let Some((Some(on), echo)) = &report.echo
            && *on == index
        {
            let _ = writeln!(out, "{}", echo_text(echo));
        }
        if association.released {
            out.push_str("released\n");
        }
        if let (Some(message), Some(kind)) = (&association.message, association.outcome.kind()) {
            error = Some(format!(
                "dcmkit probe: {}: association {number}: {message}",
                kind.text()
            ));
        }
    }
    if let Some((None, echo)) = &report.echo {
        let _ = writeln!(out, "{}", echo_text(echo));
    }
    let count = report.associations.len();
    let _ = writeln!(
        out,
        "{accepted} of {proposed} presentation contexts accepted, in {count} association{}",
        if count == 1 { "" } else { "s" }
    );
    (out, error)
}

/// A list of JSON values.
fn array(values: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", values.into_iter().collect::<Vec<_>>().join(","))
}

/// The answers to the negotiation items of an accepted association, in `object`.
fn acceptance_json(
    object: &mut Object,
    association: &AssociationReport,
    acceptance: &AssociationAccept,
) {
    let answer = &acceptance.user_information;
    let proposal = &association.request.user_information;
    let identity = &answer.implementation;
    let mut implementation = Object::new();
    implementation.string("class_uid", &identity.class_uid.to_string());
    if let Some(name) = &identity.version_name {
        implementation.string("version_name", &String::from_utf8_lossy(name));
    }
    object.raw("implementation", &implementation.finish());
    object.number(
        "max_pdu_length",
        u64::from(answer.maximum_length.map_or(0, NonZeroU32::get)),
    );
    if let Some(window) = answer.asynchronous_operations {
        object.raw(
            "asynchronous_operations",
            &Object::new()
                .number("invoked", u64::from(window.invoked))
                .number("performed", u64::from(window.performed))
                .finish(),
        );
    }
    if !proposal.roles.is_empty() {
        object.raw(
            "roles",
            &array(answer.roles.iter().map(|selection| {
                let mut entry = Object::new();
                entry
                    .string("sop_class", &selection.sop_class.to_string())
                    .raw("scu", if selection.roles.scu { "true" } else { "false" })
                    .raw("scp", if selection.roles.scp { "true" } else { "false" })
                    .finish()
            })),
        );
    }
    if !proposal.extended.is_empty() {
        object.raw(
            "extended",
            &array(answer.extended.iter().map(|negotiation| {
                Object::new()
                    .string("sop_class", &negotiation.sop_class.to_string())
                    .string("information", &hex(&negotiation.information))
                    .finish()
            })),
        );
    }
    if proposal.user_identity.is_some() {
        let response = if answer.server_response.is_some() {
            "true"
        } else {
            "false"
        };
        object.raw(
            "user_identity",
            &Object::new().raw("server_response", response).finish(),
        );
    }
}

/// One association as a JSON object.
fn association_json(association: &AssociationReport) -> String {
    let mut object = Object::new();
    object.string("result", association.outcome.token());
    if let Some(rejection) = association.rejection {
        object.raw("rejection", &network::rejection_json(rejection));
    }
    if let Some(abort) = association.abort {
        object.raw("abort", &network::abort_json(abort));
    }
    if let Some(message) = &association.message {
        object.string("message", message);
    }
    if let Some(acceptance) = &association.acceptance {
        acceptance_json(&mut object, association, acceptance);
    }
    let contexts = contexts_of(association).map(|(context, result)| {
        let mut entry = Object::new();
        entry
            .number("id", u64::from(context.id))
            .string("abstract_syntax", &context.abstract_syntax.to_string())
            .raw(
                "transfer_syntaxes",
                &array(context.transfer_syntaxes.iter().map(|syntax| {
                    let mut text = String::new();
                    json::string(&mut text, &syntax.to_string());
                    text
                })),
            );
        match result {
            Some(Some(ContextResult::Accepted(transfer_syntax))) => {
                entry
                    .string("result", "accepted")
                    .string("transfer_syntax", &transfer_syntax.to_string());
            }
            Some(Some(result)) => {
                entry.string("result", &network::context_result(result));
            }
            Some(None) => {
                entry.string("result", "no-answer");
            }
            None => {
                entry.string("result", "not-negotiated");
            }
        }
        entry.finish()
    });
    object.raw("contexts", &array(contexts));
    object.finish()
}

/// The report as one JSON object, on one line.
fn json(report: &Report, args: &Args) -> String {
    let mut object = Object::new();
    object
        .string("result", report.kind.token())
        .string("peer", &network::peer_text(&args.host, args.port))
        .string("ae_title", args.ae_title.as_str())
        .string("called_ae", args.called_ae.as_str());
    if let Some((_, echo)) = &report.echo {
        let mut entry = Object::new();
        match echo {
            Echo::Response(response) => {
                entry.number("status", u64::from(response.status.code()));
                if let Some(comment) = &response.detail.error_comment {
                    entry.string("error_comment", &comment.to_string());
                }
            }
            Echo::NotAccepted => {
                entry.string("result", "not-accepted");
            }
            Echo::Failed(message) => {
                entry.string("result", "failed").string("message", message);
            }
        }
        object.raw("echo", &entry.finish());
    }
    object.raw(
        "associations",
        &array(report.associations.iter().map(association_json)),
    );
    let mut line = object.finish();
    line.push('\n');
    line
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit probe");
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
        Err(error) => {
            let mut associations: Vec<AssociationReport> = (args.requests.iter())
                .map(|request| AssociationReport::new(request.clone(), Outcome::NotTried))
                .collect();
            if let Some(first) = associations.first_mut() {
                first.outcome = Outcome::Aborted;
                first.message = Some(format!("cannot start the runtime: {error}"));
            }
            Report {
                kind: Kind::Aborted,
                associations,
                echo: None,
            }
        }
    };
    let mut stdout = Stdout::new("dcmkit probe");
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

    use dcmkit_core::Uid;
    use dcmkit_dictionary::uids;
    use dcmkit_net::negotiation::{Name, Roles};

    use super::{Kind, parse_args, parse_hex, parse_max_pdu, parse_spec, parse_uid, parse_window};

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        parse_args(args.iter().map(OsString::from))
    }

    fn parsed(args: &[&str]) -> super::Args {
        parse(args).unwrap_or_else(|(_, message)| panic!("{message}"))
    }

    fn uid(text: &str) -> Uid {
        Uid::new(text).expect("a UID")
    }

    /// The abstract syntax and transfer syntaxes of each context of each association.
    fn contexts(args: &super::Args) -> Vec<Vec<(String, Vec<String>)>> {
        args.requests
            .iter()
            .map(|request| {
                request
                    .contexts
                    .iter()
                    .map(|context| {
                        (
                            context.abstract_syntax.to_string(),
                            (context.transfer_syntaxes.iter())
                                .map(ToString::to_string)
                                .collect(),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_exit_statuses_are_those_documented() {
        let statuses =
            [Kind::Completed, Kind::Aborted, Kind::Refused, Kind::Timeout].map(Kind::status);
        assert_eq!(statuses, [0, 4, 5, 6]);
    }

    #[test]
    fn uids_are_named_by_value_or_registry_keyword() {
        assert_eq!(parse_uid("CTImageStorage"), Ok(uid(uids::CT_IMAGE_STORAGE)));
        assert_eq!(parse_uid("1.2.3"), Ok(uid("1.2.3")));
        for text in ["", "ctimagestorage", "NoSuchThing", "1.2.", "1..2", "01.2"] {
            assert!(parse_uid(text).is_err(), "{text:?}");
        }
        let text = format!(
            "CTImageStorage:ExplicitVRLittleEndian,{}",
            uids::IMPLICIT_VR_LITTLE_ENDIAN
        );
        let spec = parse_spec(&text).expect("a context");
        assert_eq!(spec.abstract_syntax, uid(uids::CT_IMAGE_STORAGE));
        assert_eq!(
            spec.transfer_syntaxes,
            Some(vec![
                uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
                uid(uids::IMPLICIT_VR_LITTLE_ENDIAN)
            ])
        );
        assert_eq!(
            parse_spec("CTImageStorage").map(|spec| spec.transfer_syntaxes),
            Ok(None)
        );
        for text in [
            "CTImageStorage:",
            "CTImageStorage:,",
            ":ExplicitVRLittleEndian",
        ] {
            assert!(parse_spec(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn values_of_the_negotiation_items_are_checked() {
        assert_eq!(parse_hex(""), Ok(Vec::new()));
        assert_eq!(parse_hex("00fF7a"), Ok(vec![0x00, 0xFF, 0x7A]));
        for text in ["0", "0g", "+1", " 1", "éé"] {
            assert!(parse_hex(text).is_err(), "{text:?}");
        }
        assert_eq!(
            parse_max_pdu("16384").map(std::num::NonZeroU32::get),
            Ok(16384)
        );
        assert_eq!(
            parse_max_pdu("4294967295").map(std::num::NonZeroU32::get),
            Ok(u32::MAX)
        );
        for text in ["0", "", "-1", "+1", "4294967296", "1k"] {
            assert!(parse_max_pdu(text).is_err(), "{text:?}");
        }
        let window = parse_window("0:65535").expect("a window");
        assert_eq!((window.invoked, window.performed), (0, 65535));
        for text in ["1", "1:", ":1", "1:2:3", "65536:1", "-1:1"] {
            assert!(parse_window(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn verification_alone_is_proposed_without_a_context_option() {
        let args = parsed(&["localhost", "104"]);
        assert!(args.echo);
        let both = vec![
            uids::IMPLICIT_VR_LITTLE_ENDIAN.to_owned(),
            uids::EXPLICIT_VR_LITTLE_ENDIAN.to_owned(),
        ];
        assert_eq!(contexts(&args), [[(uids::VERIFICATION.to_owned(), both)]]);
        let request = &args.requests[0];
        assert_eq!(request.contexts[0].id, 1);
        assert_eq!(request.calling_ae_title.as_str(), "DCMKIT");
        assert_eq!(request.called_ae_title.as_str(), "ANY-SCP");
        let user = &request.user_information;
        assert_eq!(
            user.maximum_length.map(std::num::NonZeroU32::get),
            Some(1024 * 1024)
        );
        assert!(user.roles.is_empty() && user.user_identity.is_none());
        assert_eq!(args.options.connect_timeout.map(|t| t.as_secs()), Some(30));
    }

    #[test]
    fn contexts_keep_their_order_and_verification_comes_first_unless_given() {
        let args = parsed(&[
            "--transfer-syntaxes",
            "ExplicitVRLittleEndian",
            "--context",
            "MRImageStorage",
            "--context",
            "CTImageStorage:JPEGBaseline8Bit",
            "--context",
            "MRImageStorage",
            "localhost",
            "104",
        ]);
        let explicit = vec![uids::EXPLICIT_VR_LITTLE_ENDIAN.to_owned()];
        let [contexts] = contexts(&args).try_into().expect("one association");
        assert_eq!(contexts.len(), 4);
        assert_eq!(contexts[0].0, uids::VERIFICATION);
        // Verification keeps its own transfer syntaxes.
        assert_eq!(contexts[0].1.len(), 2);
        assert_eq!(
            contexts[1],
            (uids::MR_IMAGE_STORAGE.to_owned(), explicit.clone())
        );
        assert_eq!(
            contexts[2],
            (
                uids::CT_IMAGE_STORAGE.to_owned(),
                vec![uids::JPEG_BASELINE8_BIT.to_owned()]
            )
        );
        // A context given twice is proposed twice.
        assert_eq!(contexts[3], contexts[1]);

        // Given, it is where it is given; with --no-echo, it is not added.
        let args = parsed(&[
            "--context",
            "CTImageStorage",
            "--context",
            "Verification",
            "a",
            "1",
        ]);
        let [contexts] = super::tests::contexts(&args).try_into().expect("one");
        assert_eq!(contexts[1].0, uids::VERIFICATION);
        assert_eq!(contexts.len(), 2);
        let args = parsed(&["--no-echo", "--context", "CTImageStorage", "a", "1"]);
        assert!(!args.echo);
        assert_eq!(args.requests[0].contexts.len(), 1);
    }

    #[test]
    fn each_transfer_syntax_splits_every_context() {
        let args = parsed(&[
            "--each-transfer-syntax",
            "--context",
            "CTImageStorage:ExplicitVRLittleEndian,ImplicitVRLittleEndian,JPEGBaseline8Bit",
            "a",
            "1",
        ]);
        let [contexts] = contexts(&args).try_into().expect("one association");
        let pairs: Vec<(&str, &str)> = contexts
            .iter()
            .map(|(abstract_syntax, syntaxes)| {
                let [syntax] = syntaxes.as_slice() else {
                    panic!("one transfer syntax");
                };
                (abstract_syntax.as_str(), syntax.as_str())
            })
            .collect();
        assert_eq!(
            pairs,
            [
                (uids::VERIFICATION, uids::IMPLICIT_VR_LITTLE_ENDIAN),
                (uids::VERIFICATION, uids::EXPLICIT_VR_LITTLE_ENDIAN),
                (uids::CT_IMAGE_STORAGE, uids::EXPLICIT_VR_LITTLE_ENDIAN),
                (uids::CT_IMAGE_STORAGE, uids::IMPLICIT_VR_LITTLE_ENDIAN),
                (uids::CT_IMAGE_STORAGE, uids::JPEG_BASELINE8_BIT),
            ]
        );
    }

    #[test]
    fn storage_needs_several_associations_and_items_go_with_their_sop_class() {
        let args = parsed(&[
            "--storage",
            "--role",
            "CTImageStorage:both",
            "--extended",
            "ImplantTemplateGroupStorage:01",
            "--async",
            "2:3",
            "--user",
            "bob",
            "a",
            "1",
        ]);
        let storage = dcmkit_dictionary::uid_entries()
            .iter()
            .filter(|entry| entry.is_storage_sop_class() && !entry.retired)
            .count();
        assert_eq!(args.requests.len(), (storage + 1).div_ceil(128));
        let ct = Name::from(uid(uids::CT_IMAGE_STORAGE));
        let template = Name::from(uid(uids::IMPLANT_TEMPLATE_GROUP_STORAGE));
        for request in &args.requests {
            let proposes =
                |name: &Name| request.contexts.iter().any(|c| &c.abstract_syntax == name);
            let user = &request.user_information;
            assert_eq!(user.roles.len(), usize::from(proposes(&ct)));
            assert_eq!(user.extended.len(), usize::from(proposes(&template)));
            // Those not of a SOP Class go with every association.
            assert!(user.asynchronous_operations.is_some());
            assert!(user.user_identity.is_some());
        }
        assert!(
            args.requests[0]
                .user_information
                .roles
                .iter()
                .all(|r| r.roles == Roles::BOTH)
        );
    }

    #[test]
    fn user_identities_exclude_each_other() {
        for args in [
            &["--user", "a", "--user", "b"][..],
            &["--jwt-file", "x", "--jwt-file", "y"],
            &["--jwt-file", "x", "--kerberos-file", "y"],
            &["--kerberos-file", "x", "--user", "a"],
            &["--passcode-file", "x"],
            &["--positive-response"],
            &[
                "--user",
                "a",
                "--passcode-file",
                "x",
                "--passcode-file",
                "y",
            ],
        ] {
            let mut args = args.to_vec();
            args.extend(["localhost", "104"]);
            let error = parse(&args).err().expect("refused");
            assert_eq!(error.0, 2, "{args:?}");
        }
        let args = parsed(&["--user", "alice", "--positive-response", "localhost", "104"]);
        let identity = args.requests[0].user_information.user_identity.as_ref();
        let identity = identity.expect("a user identity");
        assert!(identity.positive_response_requested);
        assert_eq!(identity.credentials.identity_type(), 1);
    }
}
