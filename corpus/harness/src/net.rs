//! Network interoperability (`cargo xtask corpus net`, #5, #550): the `dcmkit` binary's `echo`,
//! `listen` and `probe`, and the storage services (`services`), against other toolkits, each side
//! its own process.
//!
//! Every [`Case`] of [`CASES`] pairs a [`Peer`] toolkit with a role and an [`Act`]:
//! - the peer as the SCP: it listens on 127.0.0.1, and `dcmkit echo` requests an association,
//!   sends a C-ECHO and releases the association, or is rejected or aborted, as the act has it;
//! - the peer as the SCU: `dcmkit listen --require-called-ae` listens on 127.0.0.1, at a port the
//!   operating system chooses, and the peer's SCU requests an association with it, sends a C-ECHO
//!   and releases the association, calls a wrong AE title, or aborts after the response.
//!
//! `dcmkit probe` (#658) runs only against a peer's SCP, and the peer is configured for the probe
//! to find what it accepts: an [`Act::ProbeStorage`] proposes every Storage SOP Class of the
//! registry, one context for each transfer syntax (`--storage --each-transfer-syntax`, more than
//! 128 contexts, so several associations), and the peer accepts four SOP Classes in the two
//! uncompressed little-endian transfer syntaxes ([`probe_accepts`]); an [`Act::ProbeRoles`]
//! proposes role selection (`--role`), which the peer grants, narrows or ignores; an
//! [`Act::ProbeUserIdentity`] proposes a JSON Web Token with a request for a positive response,
//! which only pynetdicom answers; an [`Act::ProbeUserIgnored`] a user name and passcode, which
//! every peer here ignores. `dcmkit probe --format json`'s report is asserted against what the
//! peer is configured to accept ([`judge_probe`]), and the peer's own log or events against what
//! `dcmkit probe` proposed: the number of associations, and the role selection and user identity
//! it saw. The report is as the peer answers: what it cannot answer is listed in [`UNSUPPORTED`].
//! The remaining options of `dcmkit probe` have a case each: an [`Act::ProbeContextsFile`]
//! proposes contexts from a file (`--contexts-file`, with a comment and a blank line in it), some
//! of which the peer accepts and some it rejects, and the peer's own log or events show the
//! contexts it was proposed; an [`Act::ProbeExtended`] proposes SOP Class Extended Negotiation
//! items (`--extended`, PS3.7 Annex D.3.3.5) of which the peer answers one, and the report's
//! `extended` is that answer; an [`Act::ProbeAsync`] an Asynchronous Operations Window (`--async`,
//! PS3.7 Annex D.3.3.3), which pynetdicom answers with a window of its own and DCMTK ignores (the
//! report has no `asynchronous_operations`); an [`Act::ProbeCommonExtended`] SOP Class Common
//! Extended Negotiation items (`--common-extended`, PS3.7 Annex D.3.3.6), which no peer answers
//! and the report carries no answer to, so that only pynetdicom shows what it was proposed.
//!
//! A peer that rejects or aborts is a case of its own (#727, #549 D4): an [`Act::ProbeRefused`]
//! (`storescp --refuse`) and an [`Act::ProbeWrongCalledAe`] (`dcmrecv --aetitle`, pynetdicom's
//! `require_called_aet`) run `--storage --each-transfer-syntax` against an SCP that rejects every
//! association. A rejection is an answer, not a failure: every association is tried and reported
//! `rejected` with its A-ASSOCIATE-RJ fields, the C-ECHO is `not-accepted`, and the exit status
//! is 0. An [`Act::ProbeAborted`] (pynetdicom's `--abort-on-echo`) aborts the first association
//! at the C-ECHO: exit status 4, `aborted`, the C-ECHO `failed`, and the associations left
//! `not-tried`, which the peer never sees (see [`judge_probe_failed`]).
//!
//! Both sides are judged: `dcmkit echo`'s exit status and its `--format json` object, the events
//! `dcmkit listen --format json` prints, and the peer's exit status and output. Each process runs
//! with a timeout, after which it is killed and the case fails, so a hanging peer cannot hang the
//! run. `dcmkit listen` is stopped as an operator stops it: SIGINT on Unix, after which it must
//! exit with status 0 having printed its `shutdown` event; on Windows, where a console control
//! event cannot be sent to it alone without `unsafe` code, it is killed.
//!
//! Each case keeps the standard output and standard error of each of its processes, and the
//! commands it ran with its verdict (`case.txt`), in a directory of its own under
//! `$NET_INTEROP_DIR`, else `target/net-interop/` under the workspace; a run clears the directory
//! of each case it runs first.
//!
//! The peers:
//! - DCMTK: `echoscu`, `storescp` (DCMTK 3.7.0 has no `echoscp`; `storescp` answers C-ECHO) and
//!   `dcmrecv`, which checks the called AE title, from `$DCMTK_ECHOSCU`, `$DCMTK_STORESCP` and
//!   `$DCMTK_DCMRECV`, else beside `$DCMTK_DCMDUMP`, else on the PATH. The probe cases write an
//!   association configuration file (`--config-file`, which names the presentation contexts,
//!   transfer syntaxes and role selection the SCP accepts) and run `storescp`, or `dcmrecv` for
//!   [`Act::ProbeUserIgnored`]. Its `+v` dump of the association request shows the contexts and
//!   the SOP Class Extended Negotiation items proposed; it shows neither the Asynchronous
//!   Operations Window nor the SOP Class Common Extended Negotiation items, which it ignores;
//! - pynetdicom: `net_peer.py` beside this crate's manifest, run by the Python of `--interop`
//!   (`$PYTHON`, else `python3` or `python`), which must import pynetdicom.
//!
//! A peer that is not there is skipped, and the run says so; with `--require-peers` a missing peer
//! fails the run.
//!
//! What a peer cannot do is no case: no DCMTK SCP aborts a C-ECHO (`storescp` aborts only around
//! a C-STORE, `--abort-after` and `--abort-during`). DCMTK's SCP rejects a request in two ways,
//! both run: `storescp --refuse` rejects every request, `dcmrecv --aetitle` one that calls another
//! AE title. pynetdicom's SCP rejects by the called AE title (`require_called_aet`). An SCU does
//! not refuse. Neither `storescp` nor `dcmrecv` has any user identity negotiation (no option, and
//! no answer in the configuration file), so no DCMTK SCP answers a positive response request:
//! the run asks DCMTK only to ignore the item, as pynetdicom does without a handler.
//! [`UNSUPPORTED`] lists these, and the run prints them.
//!
//! Adding a case (another peer) is a row of [`CASES`], an [`Act`] where the behavior is new, and
//! the commands of each [`Peer`] that can produce it.
//!
//! The storage services (#550), C-STORE, C-FIND, C-MOVE and C-GET with DCMTK, Orthanc and
//! pynetdicom, are the cases of `services`, which this run runs with these, its corpus files read
//! from the corpus cache ([`Setup::corpus`]). The C-ECHO and probe cases run first, one after the
//! other, with nothing else running, as before the services came (under load, pynetdicom's
//! requestor can take a rejection that comes fast for an abort); then the services' cases, several
//! at once ([`parallel_jobs`]), each on ports of its own.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use dcmkit_dictionary::uids;
use serde_json::{Value, json};

use crate::interop;

mod services;

/// Every address bound and called: the loopback interface only.
const LOCALHOST: &str = "127.0.0.1";

/// The AE title of `dcmkit listen`, and the calling one of `dcmkit echo`.
const OUR_AE_TITLE: &str = "DCMKIT";

/// The called AE title of a request that must be rejected: no title of the SCP.
const WRONG_AE_TITLE: &str = "WRONG-AE";

/// How long a process that ends by itself (an SCU) may take.
const PROCESS_TIMEOUT: Duration = Duration::from_secs(60);

/// How long an SCP may take to listen.
const READY_TIMEOUT: Duration = Duration::from_secs(20);

/// How long an SCP may take to log the end of the association, once the SCU has exited.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long `dcmkit listen` may take to exit once asked to stop: its 10 seconds for the
/// associations still open, and some.
#[cfg(unix)]
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(20);

/// The timeouts given to `dcmkit` itself, in seconds: shorter than [`PROCESS_TIMEOUT`], so that
/// a peer that does not answer is reported by `dcmkit` before the harness kills it.
const DCMKIT_TIMEOUT: &str = "10";

/// How often a process and its logs are looked at while waiting.
const POLL: Duration = Duration::from_millis(20);

/// A toolkit `dcmkit` is run against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerKind {
    /// DCMTK: `echoscu` and `storescp`, and the tools of the services (`services`).
    Dcmtk,
    /// pynetdicom, through `net_peer.py`.
    Pynetdicom,
    /// Orthanc, in a Docker container: the services only (`services`).
    Orthanc,
}

impl PeerKind {
    /// The peer's name in case names.
    fn slug(self) -> &'static str {
        match self {
            Self::Dcmtk => "dcmtk",
            Self::Pynetdicom => "pynetdicom",
            Self::Orthanc => "orthanc",
        }
    }

    /// The start of the Implementation Version Name the peer announces (PS3.7 Annex D.3.3.2).
    fn version_prefix(self) -> &'static str {
        match self {
            Self::Dcmtk => "OFFIS_DCMTK",
            Self::Pynetdicom => "PYNETDICOM",
            Self::Orthanc => "ORTHANC",
        }
    }

    /// The peer's name in messages.
    fn name(self) -> &'static str {
        match self {
            Self::Dcmtk => "DCMTK",
            Self::Pynetdicom => "pynetdicom",
            Self::Orthanc => "Orthanc",
        }
    }
}

/// The role of the peer; `dcmkit` takes the other one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The peer listens, `dcmkit echo` requests.
    Scp,
    /// `dcmkit listen` listens, the peer requests.
    Scu,
}

impl Role {
    fn slug(self) -> &'static str {
        match self {
            Self::Scp => "scp",
            Self::Scu => "scu",
        }
    }
}

/// What happens in a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// An association, a C-ECHO answered with Success, and the release.
    Echo,
    /// The SCP rejects every request: rejected-permanent, by the service-user, no-reason-given
    /// (PS3.8 §9.3.4).
    Refuse,
    /// The SCU calls an AE title the SCP does not have, which rejects it: rejected-permanent, by
    /// the service-user, called-AE-title-not-recognized (PS3.8 §9.3.4).
    WrongCalledAe,
    /// The peer aborts the association (an A-ABORT of the service-user, PS3.8 §9.3.8): as the
    /// SCP, on the C-ECHO request, instead of answering it; as the SCU, after the response,
    /// instead of releasing it.
    Abort,
    /// `dcmkit probe --storage --each-transfer-syntax`, against an SCP that accepts some Storage
    /// SOP Classes in two transfer syntaxes: more than 128 contexts, so several associations.
    ProbeStorage,
    /// `dcmkit probe --role`, against an SCP that grants, narrows or does not answer the roles
    /// proposed (PS3.7 Annex D.3.3.4).
    ProbeRoles,
    /// `dcmkit probe --jwt-file --positive-response`, against an SCP that answers it (PS3.7
    /// Annex D.3.3.7).
    ProbeUserIdentity,
    /// `dcmkit probe --user --passcode-file --positive-response`, against an SCP that has no
    /// answer to give for it: the association is accepted, with no server response.
    ProbeUserIgnored,
    /// `dcmkit probe --contexts-file`, against an SCP that accepts some of the contexts of the
    /// file and rejects others (PS3.8 §9.3.3.2).
    ProbeContextsFile,
    /// `dcmkit probe --extended`, against an SCP that answers the SOP Class Extended Negotiation
    /// of one SOP Class and not of the other (PS3.7 Annex D.3.3.5).
    ProbeExtended,
    /// `dcmkit probe --common-extended` (PS3.7 Annex D.3.3.6): the SCP is shown the items, and
    /// answers none.
    ProbeCommonExtended,
    /// `dcmkit probe --async` (PS3.7 Annex D.3.3.3), against an SCP that answers with a window of
    /// its own, or none.
    ProbeAsync,
    /// `dcmkit probe --storage --each-transfer-syntax`, against an SCP that rejects every request
    /// (`storescp --refuse`): rejected-permanent, by the service-user, no-reason-given (PS3.8
    /// §9.3.4). A rejection is an answer: every association is tried and reported `rejected`,
    /// and the exit status is 0.
    ProbeRefused,
    /// `dcmkit probe --storage --each-transfer-syntax`, calling an AE title the SCP does not
    /// have: rejected-permanent, by the service-user, called-AE-title-not-recognized (PS3.8
    /// §9.3.4), for every association, as with [`Act::ProbeRefused`].
    ProbeWrongCalledAe,
    /// `dcmkit probe --storage --each-transfer-syntax`, against an SCP that aborts the
    /// association (an A-ABORT of the service-user, PS3.8 §9.3.8) instead of answering the
    /// C-ECHO: exit status 4, the associations left reported `not-tried`.
    ProbeAborted,
}

impl Act {
    /// Whether the act is a run of `dcmkit probe`, not of `dcmkit echo`.
    const fn is_probe(self) -> bool {
        matches!(
            self,
            Self::ProbeStorage
                | Self::ProbeRoles
                | Self::ProbeUserIdentity
                | Self::ProbeUserIgnored
                | Self::ProbeContextsFile
                | Self::ProbeExtended
                | Self::ProbeCommonExtended
                | Self::ProbeAsync
                | Self::ProbeRefused
                | Self::ProbeWrongCalledAe
                | Self::ProbeAborted
        )
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Echo => "echo",
            Self::Refuse => "refused",
            Self::WrongCalledAe => "wrong-called-ae",
            Self::Abort => "abort",
            Self::ProbeStorage => "probe-storage",
            Self::ProbeRoles => "probe-roles",
            Self::ProbeUserIdentity => "probe-user-identity",
            Self::ProbeUserIgnored => "probe-user-ignored",
            Self::ProbeContextsFile => "probe-contexts-file",
            Self::ProbeExtended => "probe-extended",
            Self::ProbeCommonExtended => "probe-common-extended",
            Self::ProbeAsync => "probe-async",
            Self::ProbeRefused => "probe-refused",
            Self::ProbeWrongCalledAe => "probe-wrong-called-ae",
            Self::ProbeAborted => "probe-aborted",
        }
    }

    /// What both sides must see; for a probe, that it completed (what else, [`judge_probe`]).
    fn expect(self) -> Expect {
        match self {
            Self::Echo => Expect::Success,
            Self::ProbeStorage
            | Self::ProbeRoles
            | Self::ProbeUserIdentity
            | Self::ProbeUserIgnored
            | Self::ProbeContextsFile
            | Self::ProbeExtended
            | Self::ProbeCommonExtended
            | Self::ProbeAsync => Expect::Success,
            Self::Refuse | Self::ProbeRefused => Expect::Rejected("no-reason-given"),
            Self::WrongCalledAe | Self::ProbeWrongCalledAe => {
                Expect::Rejected("called-AE-title-not-recognized")
            }
            Self::Abort | Self::ProbeAborted => Expect::Aborted,
        }
    }
}

/// How a case must end, on both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// The C-ECHO answered with Success (0000H), and the association released.
    Success,
    /// The association rejected, permanently, by the service-user, for this reason, as
    /// `dcmkit` names it.
    Rejected(&'static str),
    /// The association aborted by the peer, a service-user's A-ABORT.
    Aborted,
}

/// One case: a peer, its role, and what happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Case {
    pub peer: PeerKind,
    pub role: Role,
    pub act: Act,
}

impl Case {
    const fn new(peer: PeerKind, role: Role, act: Act) -> Self {
        Self { peer, role, act }
    }

    /// The case's name, and the name of its directory of logs: `<peer>-<role>-<act>`, the role
    /// the peer's.
    pub fn name(&self) -> String {
        format!(
            "{}-{}-{}",
            self.peer.slug(),
            self.role.slug(),
            self.act.slug()
        )
    }
}

/// The cases, each peer in each role, with what it can produce (see [`UNSUPPORTED`]).
pub const CASES: [Case; 31] = [
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Echo),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Refuse),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::WrongCalledAe),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Echo),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::WrongCalledAe),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Abort),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeStorage),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeRoles),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeUserIgnored),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeContextsFile),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeExtended),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeCommonExtended),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeAsync),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeRefused),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeWrongCalledAe),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::Echo),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::WrongCalledAe),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::Abort),
    Case::new(PeerKind::Pynetdicom, Role::Scu, Act::Echo),
    Case::new(PeerKind::Pynetdicom, Role::Scu, Act::WrongCalledAe),
    Case::new(PeerKind::Pynetdicom, Role::Scu, Act::Abort),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeStorage),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeRoles),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeUserIdentity),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeUserIgnored),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeContextsFile),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeExtended),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeCommonExtended),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeAsync),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeWrongCalledAe),
    Case::new(PeerKind::Pynetdicom, Role::Scp, Act::ProbeAborted),
];

/// What a peer cannot produce, and why, for the run to say so.
pub const UNSUPPORTED: [(PeerKind, Role, Act, &str); 5] = [
    (
        PeerKind::Dcmtk,
        Role::Scp,
        Act::Abort,
        "storescp aborts only around a C-STORE (--abort-after, --abort-during), never on a C-ECHO",
    ),
    (
        PeerKind::Pynetdicom,
        Role::Scp,
        Act::Refuse,
        "its SCP rejects a request by the called AE title (require_called_aet), the rejection \
         it is run with",
    ),
    (
        PeerKind::Dcmtk,
        Role::Scp,
        Act::ProbeUserIdentity,
        "storescp and dcmrecv have no user identity negotiation: they ignore the item and send no \
         server response (probe-user-ignored)",
    ),
    (
        PeerKind::Pynetdicom,
        Role::Scp,
        Act::ProbeRefused,
        "its SCP rejects a request by the called AE title (require_called_aet), the rejection \
         probe-wrong-called-ae is run with",
    ),
    (
        PeerKind::Dcmtk,
        Role::Scp,
        Act::ProbeAborted,
        "storescp aborts only around a C-STORE (--abort-after, --abort-during), never on a C-ECHO, \
         which dcmkit probe sends",
    ),
];

/// The Maximum Length (PS3.8 Annex D.1) the peers of the probe cases announce: not the default of
/// either, so that the report is seen to carry the peer's own.
const PEER_MAX_PDU: u32 = 32768;

/// The transfer syntaxes every SOP Class of a probe case's peer accepts: the uncompressed
/// little-endian ones.
const PEER_SYNTAXES: [&str; 2] = [
    uids::IMPLICIT_VR_LITTLE_ENDIAN,
    uids::EXPLICIT_VR_LITTLE_ENDIAN,
];

/// The roles a peer grants the requestor for a SOP Class (PS3.7 Annex D.3.3.4): the requestor's
/// SCU role, its SCP role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Grant {
    scu: bool,
    scp: bool,
}

/// A SOP Class the SCP of a probe case accepts, besides the Verification SOP Class, and what
/// `dcmkit probe` proposes for it.
#[derive(Debug, Clone, Copy)]
struct Accept {
    abstract_syntax: &'static str,
    /// The role `dcmkit probe --role` proposes for it (`scu`, `scp`, `both`), if any.
    proposes: Option<&'static str>,
    /// What the peer grants of the roles proposed, `None` when it is not configured to answer.
    grant: Option<Grant>,
    /// The SOP Class Extended Negotiation `dcmkit probe --extended` proposes for it, if any.
    extended: Option<Extended>,
}

/// A SOP Class Extended Negotiation item (PS3.7 Annex D.3.3.5): the application information
/// `dcmkit probe --extended` proposes for a SOP Class, and the information the peer answers with.
#[derive(Debug, Clone, Copy)]
struct Extended {
    /// The information proposed, in hexadecimal (lowercase, as `dcmkit probe` reports it).
    proposes: &'static str,
    /// The information the peer answers with, `None` when it answers nothing for this SOP Class.
    answers: Option<&'static str>,
}

/// A SOP Class Common Extended Negotiation item (PS3.7 Annex D.3.3.6) `dcmkit probe
/// --common-extended` proposes.
#[derive(Debug, Clone, Copy)]
struct CommonExtended {
    sop_class: &'static str,
    service_class: &'static str,
    /// The related general SOP Classes, none for an item with no list.
    related: &'static [&'static str],
}

impl Accept {
    const fn new(abstract_syntax: &'static str) -> Self {
        Self {
            abstract_syntax,
            proposes: None,
            grant: None,
            extended: None,
        }
    }

    const fn extended(
        abstract_syntax: &'static str,
        proposes: &'static str,
        answers: Option<&'static str>,
    ) -> Self {
        Self {
            abstract_syntax,
            proposes: None,
            grant: None,
            extended: Some(Extended { proposes, answers }),
        }
    }

    const fn role(
        abstract_syntax: &'static str,
        proposes: &'static str,
        scu: bool,
        scp: bool,
    ) -> Self {
        Self {
            abstract_syntax,
            proposes: Some(proposes),
            grant: Some(Grant { scu, scp }),
            extended: None,
        }
    }

    /// Whether `peer` answers a role proposal it grants none of by rejecting the context (result
    /// 1, user-rejection, PS3.8 §9.3.3.2) instead of accepting it with both roles refused
    /// (PS3.7 Annex D.3.3.4), as pynetdicom does and DCMTK does not; both are the acceptor's to
    /// choose, and `dcmkit probe` reports each as it is.
    fn rejected_for_roles(&self, peer: PeerKind) -> bool {
        peer == PeerKind::Pynetdicom
            && self.answered()
                == Some(Grant {
                    scu: false,
                    scp: false,
                })
    }

    /// The roles of this SOP Class `dcmkit probe` reports, if it does: what is granted of what
    /// was proposed, the peer's answer being at most the proposal (PS3.7 Annex D.3.3.4).
    fn answered(&self) -> Option<Grant> {
        let (proposes, grant) = (self.proposes?, self.grant?);
        Some(Grant {
            scu: grant.scu && matches!(proposes, "scu" | "both"),
            scp: grant.scp && matches!(proposes, "scp" | "both"),
        })
    }
}

/// The SOP Classes the peer of a probe case accepts, in transfer syntaxes [`PEER_SYNTAXES`].
fn probe_accepts(act: Act) -> Vec<Accept> {
    match act {
        // Four of the registry's Storage SOP Classes, of which the first associations the probe
        // needs hold some, the last ones none: accepted contexts and rejected ones in each.
        Act::ProbeStorage => vec![
            Accept::new(uids::CT_IMAGE_STORAGE),
            Accept::new(uids::MR_IMAGE_STORAGE),
            Accept::new(uids::VL_PHOTOGRAPHIC_IMAGE_STORAGE),
            Accept::new(uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE),
        ],
        // Granted as proposed; narrowed to the SCP role; proposed as SCU, with only SCP granted,
        // so refused; and proposed with no role configured, so not answered.
        Act::ProbeRoles => vec![
            Accept::role(uids::CT_IMAGE_STORAGE, "both", true, true),
            Accept::role(uids::MR_IMAGE_STORAGE, "both", false, true),
            Accept::role(uids::ULTRASOUND_IMAGE_STORAGE, "scu", false, true),
            Accept {
                abstract_syntax: uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE,
                proposes: Some("scp"),
                grant: None,
                extended: None,
            },
        ],
        // Accepted, as the contexts of the file that name them are; the file's others are not
        // the peer's.
        Act::ProbeContextsFile => vec![
            Accept::new(uids::CT_IMAGE_STORAGE),
            Accept::new(uids::MR_IMAGE_STORAGE),
        ],
        // Proposed for both SOP Classes, answered for the first, with other information than
        // was proposed, and not for the second.
        Act::ProbeExtended => vec![
            Accept::extended(uids::CT_IMAGE_STORAGE, "0001", Some("0102")),
            Accept::extended(uids::MR_IMAGE_STORAGE, "aabb", None),
        ],
        Act::ProbeCommonExtended => vec![
            Accept::new(uids::CT_IMAGE_STORAGE),
            Accept::new(uids::MR_IMAGE_STORAGE),
        ],
        _ => Vec::new(),
    }
}

/// The transfer syntaxes `dcmkit probe` proposes for a context that names none, in this order.
const DEFAULT_PROPOSED: [&str; 2] = [
    uids::IMPLICIT_VR_LITTLE_ENDIAN,
    uids::EXPLICIT_VR_LITTLE_ENDIAN,
];

/// The contexts of the file of an [`Act::ProbeContextsFile`], in order, as `dcmkit probe` reports
/// them, with the transfer syntaxes it proposes for each (none given: [`DEFAULT_PROPOSED`]); and
/// the line each is written as. The peer accepts the first two, knows the SOP Class of the last
/// but not its transfer syntax, and does not know the third.
fn file_contexts() -> [(&'static str, Vec<&'static str>, String); 4] {
    [
        (
            uids::CT_IMAGE_STORAGE,
            DEFAULT_PROPOSED.to_vec(),
            uids::CT_IMAGE_STORAGE.to_owned(),
        ),
        (
            uids::MR_IMAGE_STORAGE,
            vec![uids::EXPLICIT_VR_LITTLE_ENDIAN],
            format!(
                "{}:{}",
                uids::MR_IMAGE_STORAGE,
                uids::EXPLICIT_VR_LITTLE_ENDIAN
            ),
        ),
        // A UID the registry does not name.
        (
            "1.2.3.4.5",
            DEFAULT_PROPOSED.to_vec(),
            "1.2.3.4.5".to_owned(),
        ),
        // A transfer syntax by its keyword.
        (
            uids::CT_IMAGE_STORAGE,
            vec![uids::JPEG_BASELINE8_BIT],
            format!("{}:JPEGBaseline8Bit", uids::CT_IMAGE_STORAGE),
        ),
    ]
}

/// The text of the file of an [`Act::ProbeContextsFile`]: a comment, a blank line, an indented
/// comment, and a context on each of the other lines ([`file_contexts`]).
fn contexts_file_text() -> String {
    let mut text = String::from("# the contexts of the probe\n\n");
    for (n, (_, _, line)) in file_contexts().iter().enumerate() {
        if n == 2 {
            text.push_str("\n   # a SOP Class the peer does not know\n");
        }
        let _ = writeln!(text, "{line}");
    }
    text
}

/// The window `dcmkit probe --async` proposes: invoked and performed.
const ASYNC_PROPOSED: (u16, u16) = (4, 2);

/// The window the peer answers an [`Act::ProbeAsync`] with, if it answers one: pynetdicom's is one
/// operation of each, whatever its handler returns; DCMTK has no answer.
fn async_answered(act: Act, peer: PeerKind) -> Option<(u16, u16)> {
    (act == Act::ProbeAsync && peer == PeerKind::Pynetdicom).then_some((1, 1))
}

/// The items `dcmkit probe --common-extended` proposes.
const COMMON_EXTENDED: [CommonExtended; 2] = [
    CommonExtended {
        sop_class: uids::CT_IMAGE_STORAGE,
        service_class: uids::STORAGE,
        related: &[uids::MR_IMAGE_STORAGE, uids::ULTRASOUND_IMAGE_STORAGE],
    },
    CommonExtended {
        sop_class: uids::MR_IMAGE_STORAGE,
        service_class: uids::STORAGE,
        related: &[],
    },
];

/// Whether the peer answers the user identity `act` proposes with a server response; `None` for
/// an act that proposes none.
fn user_identity_answered(act: Act, peer: PeerKind) -> Option<bool> {
    match act {
        // Only pynetdicom, which answers the Kerberos, SAML and JWT kinds.
        Act::ProbeUserIdentity => Some(peer == PeerKind::Pynetdicom),
        Act::ProbeUserIgnored => Some(false),
        _ => None,
    }
}

/// A program to run, and the name of its logs.
struct Program {
    /// The stem of its log files, `<name>.out` and `<name>.err`.
    name: &'static str,
    command: Command,
}

/// How a peer listens.
struct Scp {
    program: Program,
    /// Its AE title, the called one of `dcmkit echo`.
    ae_title: &'static str,
    /// The port it listens on, as given; `None` when it chooses one and prints it, as the first
    /// line of its output (`{"event": "listening", "port": N}`).
    port: Option<u16>,
}

/// A toolkit `dcmkit` is run against: the commands that make it do each [`Act`], and how its
/// output tells how the case went.
trait Peer {
    fn kind(&self) -> PeerKind;

    /// The SCP for `act`, at `port` unless it announces its own; files it needs go to `dir`.
    fn scp(&self, act: Act, port: u16, dir: &Path) -> Result<Scp, String>;

    /// The SCU for `act`, calling `called_ae` at `port`.
    fn scu(&self, act: Act, port: u16, called_ae: &str) -> Result<Program, String>;

    /// Whether the SCP's logs show `associations` associations over.
    fn scp_settled(&self, log: &Logs, associations: usize) -> bool;

    /// What is wrong with how the SCP saw the case.
    fn judge_scp(&self, expect: Expect, log: &Logs) -> Vec<String>;

    /// What is wrong with how the SCP saw a probe of `act`: `associations` associations, each
    /// accepted and released, and what the peer saw of the negotiation items.
    fn judge_probe_scp(&self, act: Act, associations: usize, log: &Logs) -> Vec<String>;

    /// What is wrong with how the SCU saw the case.
    fn judge_scu(&self, expect: Expect, finished: &Finished) -> Vec<String>;
}

/// DCMTK's `echoscu`, `storescp` and `dcmrecv`.
struct Dcmtk {
    echoscu: String,
    storescp: String,
    dcmrecv: String,
}

/// The AE title `storescp` is given.
const STORESCP_AE_TITLE: &str = "STORESCP";

/// The AE title `dcmrecv` is given, the only one it answers to.
const DCMRECV_AE_TITLE: &str = "DCMRECV";

/// What a DCMTK SCP logs for each connection it accepts, the readiness probe's included.
const DCMTK_RECEIVED: &str = "Association Received";

/// The part of a DCMTK SCP's log about the association of `dcmkit echo`: from its second
/// [`DCMTK_RECEIVED`], the first being that of the connection `wait_accepting` made to see it
/// listen, of which it logs as much (`storescp --refuse` refuses it, `dcmrecv` refuses it for
/// its application context). `None` until `dcmkit echo`'s connection is logged.
fn after_probe(text: &str) -> Option<&str> {
    text.match_indices(DCMTK_RECEIVED)
        .nth(1)
        .and_then(|(at, _)| text.get(at..))
}

/// How DCMTK's `+v` dump names a UID: `=` and its name for the UIDs of its dictionary that the
/// probe cases propose, the UID as it is for the others.
fn dcmtk_name(uid: &str) -> String {
    let name = match uid {
        uids::VERIFICATION => "VerificationSOPClass",
        uids::CT_IMAGE_STORAGE => "CTImageStorage",
        uids::MR_IMAGE_STORAGE => "MRImageStorage",
        uids::IMPLICIT_VR_LITTLE_ENDIAN => "LittleEndianImplicit",
        uids::EXPLICIT_VR_LITTLE_ENDIAN => "LittleEndianExplicit",
        uids::JPEG_BASELINE8_BIT => "JPEGBaseline",
        other => return other.to_owned(),
    };
    format!("={name}")
}

/// The presentation contexts a DCMTK dump of an association request lists: the abstract syntax
/// and the transfer syntaxes of each, as the dump names them.
fn dcmtk_contexts(request: &str) -> Vec<(String, Vec<String>)> {
    let mut contexts: Vec<(String, Vec<String>)> = Vec::new();
    let mut in_syntaxes = false;
    for line in request.lines() {
        let line = line.trim_start_matches("I:").trim();
        if line.starts_with("Context ID:") {
            contexts.push((String::new(), Vec::new()));
            in_syntaxes = false;
        } else if let Some(name) = line.strip_prefix("Abstract Syntax:") {
            if let Some(context) = contexts.last_mut() {
                context.0 = name.trim().to_owned();
            }
        } else if line.starts_with("Proposed Transfer Syntax(es):") {
            in_syntaxes = true;
        } else if in_syntaxes && !line.is_empty() && !line.contains(':') {
            if let Some(context) = contexts.last_mut() {
                context.1.push(line.to_owned());
            }
        } else {
            in_syntaxes = false;
        }
    }
    contexts
}

/// The SOP Class Extended Negotiation items a DCMTK dump lists under `header`: the SOP Class
/// UID, in parentheses after its name, and the application information as the bytes of the
/// line below it, in lowercase hexadecimal.
fn dcmtk_extended(dump: &str, header: &str) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = Vec::new();
    let mut lines = dump.lines().skip_while(|line| !line.contains(header));
    // The header, then the items, which are indented more than it.
    lines.next();
    for line in lines {
        let Some(item) = line.strip_prefix("I:  ") else {
            break;
        };
        let item = item.trim();
        if let Some(bytes) = item
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            let hex: String = bytes
                .split(',')
                .filter_map(|byte| byte.trim().strip_prefix("0x"))
                .collect();
            if let Some(last) = items.last_mut() {
                last.1 = hex;
            }
        } else if let Some((_, uid)) = item.rsplit_once('(') {
            items.push((uid.trim_end_matches(')').to_owned(), String::new()));
        }
    }
    items
}

/// The name of the profile of the configuration file of a DCMTK SCP of a probe case.
const DCMTK_PROFILE: &str = "Probe";

/// The configuration file of a DCMTK SCP (`--config-file`) that accepts the Verification SOP Class
/// and `accepts` in [`PEER_SYNTAXES`], and grants the roles of `accepts` (PS3.7 Annex D.3.3.4); or
/// why it cannot be one. The file's sections are those of DCMTK's own sample configuration files
/// (`etc/storescp.cfg`, `etc/dcmqrprf.cfg`).
fn dcmtk_config(accepts: &[Accept]) -> Result<String, String> {
    let mut text = String::from(
        "[[TransferSyntaxes]]\n[Uncompressed]\nTransferSyntax1 = LittleEndianExplicit\n\
         TransferSyntax2 = LittleEndianImplicit\n[[PresentationContexts]]\n[Contexts]\n",
    );
    let verification = std::iter::once(uids::VERIFICATION);
    let syntaxes = verification.chain(accepts.iter().map(|accept| accept.abstract_syntax));
    for (n, syntax) in syntaxes.enumerate() {
        let _ = writeln!(
            text,
            "PresentationContext{} = {syntax}\\Uncompressed",
            n + 1
        );
    }
    let mut roles = String::new();
    for accept in accepts {
        let Some(grant) = accept.grant else { continue };
        // DCMTK's roles are those the requestor may take; none is not a role.
        let role = match (grant.scu, grant.scp) {
            (true, true) => "BOTH",
            (true, false) => "SCU",
            (false, true) => "SCP",
            (false, false) => {
                return Err("a DCMTK configuration file cannot grant no role".to_owned());
            }
        };
        let _ = writeln!(
            roles,
            "Role{} = {}\\{role}",
            roles.lines().count() + 1,
            accept.abstract_syntax
        );
    }
    if !roles.is_empty() {
        let _ = write!(text, "[[SCPSCURoleSelection]]\n[Roles]\n{roles}");
    }
    // The information the SCP answers a SOP Class Extended Negotiation with: hexadecimal, after
    // the SOP Class and a backslash (DCMTK's `asconfig.txt`, 2.4).
    let mut extended = String::new();
    for (uid, answer) in accepts
        .iter()
        .filter_map(|a| Some((a.abstract_syntax, a.extended?.answers?)))
    {
        let _ = writeln!(
            extended,
            "ExtendedNegotiation{} = {uid}\\{answer}",
            extended.lines().count() + 1
        );
    }
    if !extended.is_empty() {
        let _ = write!(text, "[[ExtendedNegotiation]]\n[Extended]\n{extended}");
    }
    let _ = write!(
        text,
        "[[Profiles]]\n[{DCMTK_PROFILE}]\nPresentationContexts = Contexts\n"
    );
    if !roles.is_empty() {
        text.push_str("SCPSCURoleSelection = Roles\n");
    }
    if !extended.is_empty() {
        text.push_str("ExtendedNegotiation = Extended\n");
    }
    Ok(text)
}

/// The DCMTK tool `name`: `$<variable>`, else beside `$DCMTK_DCMDUMP`, else on the PATH; or why
/// it does not run.
fn dcmtk_tool(variable: &str, name: &str) -> Result<String, String> {
    let program = std::env::var(variable).unwrap_or_else(|_| {
        std::env::var("DCMTK_DCMDUMP").map_or_else(
            |_| name.to_owned(),
            |dcmdump| interop::beside_dcmdump(&dcmdump, name),
        )
    });
    let program = interop::absolute_program(&program);
    match Command::new(&program).arg("--version").output() {
        Ok(output) if output.status.success() => Ok(program),
        Ok(output) => Err(format!("{program} --version exits with {}", output.status)),
        Err(e) => Err(format!("{program} does not start: {e}")),
    }
}

impl Dcmtk {
    /// From the environment: `$DCMTK_ECHOSCU`, `$DCMTK_STORESCP` and `$DCMTK_DCMRECV`, else
    /// beside `$DCMTK_DCMDUMP`, else on the PATH; or why they do not run.
    fn find() -> Result<Self, String> {
        let tool = dcmtk_tool;
        let echoscu = tool("DCMTK_ECHOSCU", "echoscu");
        let storescp = tool("DCMTK_STORESCP", "storescp");
        let dcmrecv = tool("DCMTK_DCMRECV", "dcmrecv");
        match (echoscu, storescp, dcmrecv) {
            (Ok(echoscu), Ok(storescp), Ok(dcmrecv)) => Ok(Self {
                echoscu,
                storescp,
                dcmrecv,
            }),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(format!(
                "{e} (set DCMTK_ECHOSCU, DCMTK_STORESCP and DCMTK_DCMRECV, or DCMTK_DCMDUMP to \
                 the dcmdump beside them, or put them on the PATH)"
            )),
        }
    }
}

impl Peer for Dcmtk {
    fn kind(&self) -> PeerKind {
        PeerKind::Dcmtk
    }

    fn scp(&self, act: Act, port: u16, dir: &Path) -> Result<Scp, String> {
        // storescp and dcmrecv listen on every interface: neither has an option to bind one
        // address.
        let (name, ae_title, mut command) = match act {
            Act::Echo | Act::Refuse | Act::ProbeRefused => {
                let mut command = Command::new(&self.storescp);
                command.args(["--verbose", "--ignore", "--aetitle", STORESCP_AE_TITLE]);
                if act != Act::Echo {
                    command.arg("--refuse");
                }
                ("storescp", STORESCP_AE_TITLE, command)
            }
            // dcmrecv rejects a request that calls another AE title than its own.
            Act::WrongCalledAe | Act::ProbeWrongCalledAe => {
                let mut command = Command::new(&self.dcmrecv);
                command.args(["--verbose", "--aetitle", DCMRECV_AE_TITLE]);
                ("dcmrecv", DCMRECV_AE_TITLE, command)
            }
            Act::Abort | Act::ProbeUserIdentity | Act::ProbeAborted => {
                return Err(unsupported(self.kind(), Role::Scp, act));
            }
            // The contexts, transfer syntaxes and roles it accepts are those of a configuration
            // file, which the SCP reads from its working directory, the case's.
            Act::ProbeStorage
            | Act::ProbeRoles
            | Act::ProbeUserIgnored
            | Act::ProbeContextsFile
            | Act::ProbeExtended
            | Act::ProbeCommonExtended
            | Act::ProbeAsync => {
                const CONFIG: &str = "association.cfg";
                let config = dcmtk_config(&probe_accepts(act))?;
                fs::write(dir.join(CONFIG), config)
                    .map_err(|e| format!("cannot write {CONFIG}: {e}"))?;
                let (name, ae_title, program) = if act == Act::ProbeUserIgnored {
                    ("dcmrecv", DCMRECV_AE_TITLE, &self.dcmrecv)
                } else {
                    ("storescp", STORESCP_AE_TITLE, &self.storescp)
                };
                let mut command = Command::new(program);
                command.args(["--verbose", "+v", "--ignore", "--max-pdu"]);
                command.arg(PEER_MAX_PDU.to_string());
                command.args(["--config-file", CONFIG, DCMTK_PROFILE]);
                if name == "storescp" {
                    command.args(["--aetitle", ae_title]);
                }
                (name, ae_title, command)
            }
        };
        command.arg(port.to_string());
        Ok(Scp {
            program: Program { name, command },
            ae_title,
            port: Some(port),
        })
    }

    fn scu(&self, act: Act, port: u16, called_ae: &str) -> Result<Program, String> {
        let mut command = Command::new(&self.echoscu);
        command.args(["--verbose", "--call", called_ae]);
        command.args([
            "--timeout",
            DCMKIT_TIMEOUT,
            "--acse-timeout",
            DCMKIT_TIMEOUT,
        ]);
        command.args(["--dimse-timeout", DCMKIT_TIMEOUT]);
        match act {
            Act::Echo | Act::WrongCalledAe => {}
            Act::Abort => {
                command.arg("--abort");
            }
            Act::Refuse
            | Act::ProbeStorage
            | Act::ProbeRoles
            | Act::ProbeUserIdentity
            | Act::ProbeUserIgnored
            | Act::ProbeContextsFile
            | Act::ProbeExtended
            | Act::ProbeCommonExtended
            | Act::ProbeAsync
            | Act::ProbeRefused
            | Act::ProbeWrongCalledAe
            | Act::ProbeAborted => return Err(unsupported(self.kind(), Role::Scu, act)),
        }
        command.args([LOCALHOST, &port.to_string()]);
        Ok(Program {
            name: "echoscu",
            command,
        })
    }

    fn scp_settled(&self, log: &Logs, associations: usize) -> bool {
        let text = log.text();
        after_probe(&text).is_some_and(|text| {
            let ended = [
                "Association Release",
                "Refusing Association",
                "Association Aborted",
            ]
            .iter()
            .map(|line| text.matches(line).count())
            .sum::<usize>();
            ended >= associations
        })
    }

    fn judge_probe_scp(&self, act: Act, associations: usize, log: &Logs) -> Vec<String> {
        let text = log.text();
        let Some(text) = after_probe(&text) else {
            return vec![format!(
                "the DCMTK SCP did not log the associations of dcmkit probe (a second \
                 {DCMTK_RECEIVED:?}, after the readiness probe's)"
            )];
        };
        let mut problems = Vec::new();
        let count = |line: &str| text.lines().filter(|l| l.contains(line)).count();
        if let Expect::Rejected(reason) = act.expect() {
            // Every association received and refused, none acknowledged or released.
            let refusing = if reason == "called-AE-title-not-recognized" {
                "Refusing Association (called AE title not recognized)"
            } else {
                "Refusing Association"
            };
            for (what, found, wanted) in [
                ("Association Received", count(DCMTK_RECEIVED), associations),
                (refusing, count(refusing), associations),
                (
                    "Association Acknowledged",
                    count("Association Acknowledged"),
                    0,
                ),
                ("Association Release", count("Association Release"), 0),
            ] {
                if found != wanted {
                    problems.push(format!(
                        "the DCMTK SCP logged {what:?} {found} times, expected {wanted}"
                    ));
                }
            }
            return problems;
        }
        for (what, found) in [
            ("Association Received", count(DCMTK_RECEIVED)),
            (
                "Association Acknowledged",
                count("Association Acknowledged"),
            ),
            ("Association Release", count("Association Release")),
        ] {
            if found != associations {
                problems.push(format!(
                    "the DCMTK SCP logged {what:?} {found} times, expected {associations}"
                ));
            }
        }
        // What it saw proposed, in the dump of the first request: the roles, in the order of the
        // contexts (the Verification SOP Class first, whose role is the default), and the user
        // identity.
        let request = text
            .split_once("END A-ASSOCIATE-RQ")
            .map_or(text, |(request, _)| request);
        if act == Act::ProbeRoles {
            let seen: Vec<&str> = request
                .lines()
                .filter_map(|line| line.split_once("Proposed SCP/SCU Role: "))
                .map(|(_, role)| role.trim())
                .collect();
            let wanted: Vec<&str> = std::iter::once("Default")
                .chain(probe_accepts(act).iter().filter_map(|accept| {
                    accept.proposes.map(|role| match role {
                        "scu" => "SCU",
                        "scp" => "SCP",
                        _ => "SCP/SCU",
                    })
                }))
                .collect();
            if seen != wanted {
                problems.push(format!(
                    "the DCMTK SCP saw the roles {seen:?} proposed, expected {wanted:?}"
                ));
            }
        }
        if act == Act::ProbeUserIgnored {
            problems.extend(missing_lines(
                "the DCMTK SCP",
                request,
                &[
                    "Authentication mode 2: Username/Password",
                    "Username: [alice]",
                    "Positive Response requested: Yes",
                ],
            ));
        }
        if act == Act::ProbeContextsFile {
            let mut wanted = vec![(
                dcmtk_name(uids::VERIFICATION),
                DEFAULT_PROPOSED.map(dcmtk_name).to_vec(),
            )];
            wanted.extend(file_contexts().map(|(uid, syntaxes, _)| {
                (
                    dcmtk_name(uid),
                    syntaxes.into_iter().map(dcmtk_name).collect::<Vec<_>>(),
                )
            }));
            let seen = dcmtk_contexts(request);
            if seen != wanted {
                problems.push(format!(
                    "the DCMTK SCP saw the contexts {seen:?} proposed, expected {wanted:?}"
                ));
            }
        }
        if act == Act::ProbeExtended {
            // What it was proposed, and what it answered, in the dumps of the request and of the
            // acceptance.
            let proposed: Vec<(String, String)> = probe_accepts(act)
                .iter()
                .filter_map(|a| {
                    Some((
                        a.abstract_syntax.to_owned(),
                        a.extended?.proposes.to_owned(),
                    ))
                })
                .collect();
            let answered: Vec<(String, String)> = probe_accepts(act)
                .iter()
                .filter_map(|a| {
                    Some((
                        a.abstract_syntax.to_owned(),
                        a.extended?.answers?.to_owned(),
                    ))
                })
                .collect();
            let acknowledged = text
                .split_once("END A-ASSOCIATE-RQ")
                .map_or("", |(_, rest)| rest);
            for (what, seen, wanted) in [
                (
                    "proposed",
                    dcmtk_extended(request, "Requested Extended Negotiation:"),
                    proposed,
                ),
                (
                    "answered",
                    dcmtk_extended(acknowledged, "Accepted Extended Negotiation:"),
                    answered,
                ),
            ] {
                if seen != wanted {
                    problems.push(format!(
                        "the DCMTK SCP saw the SOP Class Extended Negotiation {seen:?} {what}, \
                         expected {wanted:?}"
                    ));
                }
            }
        }
        problems
    }

    fn judge_scp(&self, expect: Expect, log: &Logs) -> Vec<String> {
        let text = log.text();
        let Some(text) = after_probe(&text) else {
            return vec![format!(
                "the DCMTK SCP did not log the association of dcmkit echo (a second \
                 {DCMTK_RECEIVED:?}, after the readiness probe's)"
            )];
        };
        let wanted: &[&str] = match expect {
            Expect::Success => &["Received Echo Request", "Association Release"],
            Expect::Rejected("called-AE-title-not-recognized") => {
                &["Refusing Association (called AE title not recognized)"]
            }
            Expect::Rejected(_) => &["Refusing Association"],
            Expect::Aborted => &["Association Aborted"],
        };
        missing_lines("the DCMTK SCP", text, wanted)
    }

    fn judge_scu(&self, expect: Expect, finished: &Finished) -> Vec<String> {
        let text = finished.logs.text();
        let mut problems = Vec::new();
        let (success, wanted): (bool, Vec<&str>) = match expect {
            Expect::Success => (
                true,
                vec!["Received Echo Response (Success)", "Releasing Association"],
            ),
            Expect::Rejected(reason) => (
                false,
                vec!["Association Rejected", dcmtk_reject_reason(reason)],
            ),
            Expect::Aborted => (
                true,
                vec!["Received Echo Response (Success)", "Aborting Association"],
            ),
        };
        if finished.status.success() != success {
            problems.push(format!(
                "echoscu exited with {}, expected {}",
                finished.status,
                if success { "success" } else { "a failure" }
            ));
        }
        problems.extend(missing_lines("echoscu", &text, &wanted));
        problems
    }
}

/// How DCMTK's log names the reason of a rejection that `dcmkit` names `reason`.
fn dcmtk_reject_reason(reason: &str) -> &str {
    match reason {
        "no-reason-given" => "No Reason Given",
        "called-AE-title-not-recognized" => "Called AE Title Not Recognized",
        other => other,
    }
}

/// pynetdicom, through `net_peer.py`.
struct Pynetdicom {
    python: String,
    script: PathBuf,
}

/// The AE title of the pynetdicom peer, as the SCP and as the SCU.
const PYNETDICOM_AE_TITLE: &str = "PYNETDICOM";

impl Pynetdicom {
    /// The Python of `--interop`, which must import pynetdicom, and `net_peer.py`; or why there
    /// is none.
    fn find(root: &Path) -> Result<Self, String> {
        let python = interop::python()?;
        let imports = Command::new(&python)
            .args(["-I", "-c", "import pynetdicom"])
            .output();
        match imports {
            Ok(output) if output.status.success() => Ok(Self {
                python,
                script: interop::absolute(&root.join("corpus").join("harness").join("net_peer.py")),
            }),
            Ok(_) => Err(format!(
                "{python} does not import pynetdicom (pip install --require-hashes \
                 --only-binary :all: -r corpus/interop-requirements.txt)"
            )),
            Err(e) => Err(format!("{python} does not start: {e}")),
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.python);
        command.arg("-I").arg(&self.script);
        command
    }
}

impl Peer for Pynetdicom {
    fn kind(&self) -> PeerKind {
        PeerKind::Pynetdicom
    }

    fn scp(&self, act: Act, _: u16, _: &Path) -> Result<Scp, String> {
        let mut command = self.command();
        command.args(["scp", "--ae-title", PYNETDICOM_AE_TITLE]);
        match act {
            Act::Echo => {}
            Act::ProbeStorage
            | Act::ProbeRoles
            | Act::ProbeUserIdentity
            | Act::ProbeUserIgnored
            | Act::ProbeContextsFile
            | Act::ProbeExtended
            | Act::ProbeCommonExtended
            | Act::ProbeAsync => {
                for accept in probe_accepts(act) {
                    let mut context = json!({
                        "uid": accept.abstract_syntax,
                        "ts": PEER_SYNTAXES,
                    });
                    if let Some(grant) = accept.grant {
                        context["scu"] = json!(grant.scu);
                        context["scp"] = json!(grant.scp);
                    }
                    command.arg("--context").arg(context.to_string());
                    if let Some(answer) = accept.extended.and_then(|e| e.answers) {
                        command
                            .arg("--extended-answer")
                            .arg(format!("{}={answer}", accept.abstract_syntax));
                    }
                }
                match act {
                    Act::ProbeAsync => command.arg("--async-ops"),
                    Act::ProbeCommonExtended => command.arg("--common-extended"),
                    _ => &mut command,
                };
                command.arg("--max-pdu").arg(PEER_MAX_PDU.to_string());
                if act == Act::ProbeUserIdentity {
                    command.arg("--user-identity-response");
                }
            }
            Act::WrongCalledAe | Act::ProbeWrongCalledAe => {
                command.arg("--require-called-ae");
            }
            Act::Abort | Act::ProbeAborted => {
                command.arg("--abort-on-echo");
            }
            Act::Refuse | Act::ProbeRefused => {
                return Err(unsupported(self.kind(), Role::Scp, act));
            }
        }
        Ok(Scp {
            program: Program {
                name: "pynetdicom-scp",
                command,
            },
            ae_title: PYNETDICOM_AE_TITLE,
            port: None,
        })
    }

    fn scu(&self, act: Act, port: u16, called_ae: &str) -> Result<Program, String> {
        let mut command = self.command();
        command.args(["scu", "--port", &port.to_string()]);
        command.args(["--ae-title", PYNETDICOM_AE_TITLE, "--called-ae", called_ae]);
        match act {
            Act::Echo | Act::WrongCalledAe => {}
            Act::Abort => {
                command.arg("--abort");
            }
            Act::Refuse
            | Act::ProbeStorage
            | Act::ProbeRoles
            | Act::ProbeUserIdentity
            | Act::ProbeUserIgnored
            | Act::ProbeContextsFile
            | Act::ProbeExtended
            | Act::ProbeCommonExtended
            | Act::ProbeAsync
            | Act::ProbeRefused
            | Act::ProbeWrongCalledAe
            | Act::ProbeAborted => return Err(unsupported(self.kind(), Role::Scu, act)),
        }
        Ok(Program {
            name: "pynetdicom-scu",
            command,
        })
    }

    fn scp_settled(&self, log: &Logs, associations: usize) -> bool {
        let ended = json_lines(&log.stdout)
            .iter()
            .filter(|event| {
                matches!(
                    str_at(event, "event"),
                    Some("released" | "rejected" | "aborted")
                )
            })
            .count();
        ended >= associations
    }

    fn judge_probe_scp(&self, act: Act, associations: usize, log: &Logs) -> Vec<String> {
        let events = json_lines(&log.stdout);
        let named = |name: &str| -> Vec<&Value> {
            events
                .iter()
                .filter(|event| str_at(event, "event") == Some(name))
                .collect()
        };
        let mut problems = Vec::new();
        if let Expect::Rejected(reason) = act.expect() {
            // Every association rejected as it was configured to, none accepted.
            let rejected = named("rejected");
            if rejected.len() != associations {
                problems.push(format!(
                    "the pynetdicom SCP reports {} \"rejected\" events, expected {associations}",
                    rejected.len()
                ));
            }
            for event in rejected {
                problems.extend(rejection_problems("the pynetdicom SCP", event, reason));
            }
            for name in ["accepted", "released", "aborted"] {
                if !named(name).is_empty() {
                    problems.push(format!("the pynetdicom SCP reports a {name:?} event"));
                }
            }
            return problems;
        }
        if act == Act::ProbeAborted {
            // The first association accepted and aborted at the C-ECHO, and no other requested.
            for (name, wanted) in [
                ("requested", 1),
                ("accepted", 1),
                ("echo", 1),
                ("aborted", 1),
                ("released", 0),
                ("rejected", 0),
            ] {
                let found = named(name).len();
                if found != wanted {
                    problems.push(format!(
                        "the pynetdicom SCP reports {found} {name:?} events, expected {wanted}"
                    ));
                }
            }
            return problems;
        }
        for name in ["requested", "accepted", "released"] {
            let found = named(name).len();
            if found != associations {
                problems.push(format!(
                    "the pynetdicom SCP reports {found} {name:?} events, expected {associations}"
                ));
            }
        }
        for name in ["rejected", "aborted"] {
            if !named(name).is_empty() {
                problems.push(format!("the pynetdicom SCP reports a {name:?} event"));
            }
        }
        if act == Act::ProbeRoles {
            // What it saw proposed: each role of `probe_accepts`, as the SCU and SCP roles.
            let wanted: Vec<(&str, [bool; 2])> = probe_accepts(act)
                .iter()
                .filter_map(|accept| {
                    let roles = match accept.proposes? {
                        "scu" => [true, false],
                        "scp" => [false, true],
                        _ => [true, true],
                    };
                    Some((accept.abstract_syntax, roles))
                })
                .collect();
            let seen: Vec<&Value> = named("requested")
                .into_iter()
                .filter_map(|event| event.get("roles"))
                .collect();
            let as_wanted = seen.iter().any(|roles| {
                roles.as_object().is_some_and(|roles| {
                    roles.len() == wanted.len()
                        && wanted
                            .iter()
                            .all(|(uid, [scu, scp])| roles.get(*uid) == Some(&json!([scu, scp])))
                })
            });
            if !as_wanted {
                problems.push(format!(
                    "the pynetdicom SCP saw the roles {seen:?}, expected {wanted:?}"
                ));
            }
        }
        if act == Act::ProbeUserIdentity {
            // A JSON Web Token (type 5), with a request for a positive response.
            let identities = named("user_identity");
            let as_wanted = identities.len() == associations
                && identities.iter().all(|event| {
                    event.get("user_id_type").and_then(Value::as_u64) == Some(5)
                        && event.get("positive_response_requested") == Some(&json!(true))
                });
            if !as_wanted {
                problems.push(format!(
                    "the pynetdicom SCP saw the user identities {identities:?}, expected one \
                     of type 5 (JSON Web Token) with a positive response requested"
                ));
            }
        }
        // What the handlers of the negotiation items saw proposed, in each association.
        let once = |name: &str, wanted: Value| -> Option<String> {
            let seen: Vec<&Value> = named(name);
            (seen.len() != associations || seen.iter().any(|event| !same_fields(event, &wanted)))
                .then(|| {
                    format!(
                        "the pynetdicom SCP reports the {name:?} events {seen:?}, expected \
                         {associations} of {wanted}"
                    )
                })
        };
        match act {
            Act::ProbeContextsFile => {
                let mut contexts = vec![json!([uids::VERIFICATION, DEFAULT_PROPOSED])];
                contexts.extend(file_contexts().map(|(uid, syntaxes, _)| json!([uid, syntaxes])));
                let seen: Vec<&Value> = named("requested")
                    .into_iter()
                    .filter_map(|event| event.get("contexts"))
                    .collect();
                if seen != [&json!(contexts)] {
                    problems.push(format!(
                        "the pynetdicom SCP saw the contexts {seen:?} proposed, expected {contexts:?}"
                    ));
                }
            }
            Act::ProbeExtended => problems.extend(once(
                "extended",
                json!({"app_info": probe_accepts(act)
                    .iter()
                    .filter_map(|a| Some((a.abstract_syntax, a.extended?.proposes)))
                    .collect::<std::collections::BTreeMap<_, _>>()}),
            )),
            Act::ProbeAsync => problems.extend(once(
                "async_ops",
                json!({"invoked": ASYNC_PROPOSED.0, "performed": ASYNC_PROPOSED.1}),
            )),
            Act::ProbeCommonExtended => problems.extend(once(
                "common_extended",
                json!({"items": COMMON_EXTENDED
                    .iter()
                    .map(|item| (item.sop_class, json!({
                        "service_class": item.service_class,
                        "related": item.related,
                    })))
                    .collect::<std::collections::BTreeMap<_, _>>()}),
            )),
            _ => {}
        }
        problems
    }

    fn judge_scp(&self, expect: Expect, log: &Logs) -> Vec<String> {
        let events: Vec<Value> = json_lines(&log.stdout)
            .into_iter()
            .filter(|event| !matches!(str_at(event, "event"), Some("listening" | "requested")))
            .collect();
        let names: Vec<&str> = events
            .iter()
            .map(|event| str_at(event, "event").unwrap_or("?"))
            .collect();
        let (wanted, rejection): (&[&str], _) = match expect {
            Expect::Success => (&["accepted", "echo", "released"], None),
            Expect::Rejected(reason) => (&["rejected"], Some(reason)),
            Expect::Aborted => (&["accepted", "echo", "aborted"], None),
        };
        let mut problems = Vec::new();
        if names != wanted {
            problems.push(format!(
                "the pynetdicom SCP's events are {names:?}, expected {wanted:?}"
            ));
        }
        if let (Some(reason), Some(event)) = (rejection, events.first()) {
            problems.extend(rejection_problems("the pynetdicom SCP", event, reason));
        }
        problems
    }

    fn judge_scu(&self, expect: Expect, finished: &Finished) -> Vec<String> {
        let mut problems = Vec::new();
        if !finished.status.success() {
            problems.push(format!("net_peer.py scu exited with {}", finished.status));
        }
        let Some(report) = json_lines(&finished.logs.stdout).pop() else {
            problems.push("net_peer.py scu printed no JSON object".to_owned());
            return problems;
        };
        let (result, status) = match expect {
            Expect::Success => ("success", Some(0)),
            Expect::Rejected(_) => ("rejected", None),
            Expect::Aborted => ("aborted", Some(0)),
        };
        if str_at(&report, "result") != Some(result) {
            problems.push(format!(
                "the pynetdicom SCU reports {report}, expected {result}"
            ));
        }
        if status.is_some() && report.get("status").and_then(Value::as_u64) != status {
            problems.push(format!(
                "the pynetdicom SCU reports {report}, expected status 0"
            ));
        }
        if let Expect::Rejected(reason) = expect {
            match report.get("rejection") {
                Some(rejection) => {
                    problems.extend(rejection_problems("the pynetdicom SCU", rejection, reason));
                }
                None => problems.push(format!("the pynetdicom SCU reports {report}, no rejection")),
            }
        }
        problems
    }
}

/// Why a case is no case of `peer`.
fn unsupported(peer: PeerKind, role: Role, act: Act) -> String {
    UNSUPPORTED
        .iter()
        .find(|(p, r, a, _)| (*p, *r, *a) == (peer, role, act))
        .map_or_else(
            || {
                format!(
                    "{} cannot {} as the {}",
                    peer.name(),
                    act.slug(),
                    role.slug()
                )
            },
            |(.., why)| format!("{}: {why}", peer.name()),
        )
}

/// What is wrong with a rejection's `result`, `source` and `reason`, as `dcmkit` and
/// `net_peer.py` name them, for a rejected-permanent of the service-user for `reason`.
fn rejection_problems(who: &str, rejection: &Value, reason: &str) -> Vec<String> {
    let wanted = [
        ("result", "rejected-permanent"),
        ("source", "service-user"),
        ("reason", reason),
    ];
    wanted
        .iter()
        .filter(|(key, value)| str_at(rejection, key) != Some(*value))
        .map(|(key, value)| {
            format!("{who} reports the rejection {rejection}, expected {key} {value}")
        })
        .collect()
}

/// The lines of `wanted` missing from `text`, as problems of `who`.
fn missing_lines(who: &str, text: &str, wanted: &[&str]) -> Vec<String> {
    wanted
        .iter()
        .filter(|line| !text.contains(*line))
        .map(|line| format!("{who} did not log {line:?}"))
        .collect()
}

/// Whether the object `event` has the fields of the object `wanted`, with the same values (and
/// perhaps more fields).
fn same_fields(event: &Value, wanted: &Value) -> bool {
    wanted.as_object().is_some_and(|wanted| {
        wanted
            .iter()
            .all(|(name, value)| event.get(name) == Some(value))
    })
}

/// The JSON objects of `text`, one per line, skipping the lines that are none.
fn json_lines(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .filter(Value::is_object)
        .collect()
}

/// The string at `key` of `value`.
fn str_at<'v>(value: &'v Value, key: &str) -> Option<&'v str> {
    value.get(key).and_then(Value::as_str)
}

/// What a process wrote.
#[derive(Debug, Default)]
struct Logs {
    stdout: String,
    stderr: String,
}

impl Logs {
    /// Both, as one text to search.
    fn text(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr)
    }
}

/// A process that has exited.
struct Finished {
    status: ExitStatus,
    logs: Logs,
}

/// A process started, its output going to files; killed when dropped while it runs.
struct Running {
    name: &'static str,
    child: Child,
    stdout: PathBuf,
    stderr: PathBuf,
}

impl Running {
    /// Starts `program`, its output into `<dir>/<name>.out` and `<name>.err`, its input closed.
    fn start(program: Program, dir: &Path, record: &mut String) -> Result<Self, String> {
        let Program { name, mut command } = program;
        let _ = writeln!(record, "{name}: {command:?}");
        let stdout = dir.join(format!("{name}.out"));
        let stderr = dir.join(format!("{name}.err"));
        let file = |path: &Path| {
            File::create(path).map_err(|e| format!("cannot create {}: {e}", path.display()))
        };
        let child = command
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(file(&stdout)?)
            .stderr(file(&stderr)?)
            .spawn()
            .map_err(|e| format!("{name} does not start: {e}"))?;
        Ok(Self {
            name,
            child,
            stdout,
            stderr,
        })
    }

    /// What it has written so far.
    fn logs(&self) -> Logs {
        let read = |path: &Path| {
            fs::read(path)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default()
        };
        Logs {
            stdout: read(&self.stdout),
            stderr: read(&self.stderr),
        }
    }

    /// Waits for it to exit, for at most `timeout`, after which it is killed.
    fn wait(&mut self, timeout: Duration) -> Result<ExitStatus, String> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) if Instant::now() >= deadline => {
                    self.kill();
                    return Err(format!(
                        "{} did not exit within {} s: killed",
                        self.name,
                        timeout.as_secs()
                    ));
                }
                Ok(None) => std::thread::sleep(POLL),
                Err(e) => return Err(format!("cannot wait for {}: {e}", self.name)),
            }
        }
    }

    /// Waits for it to exit, for at most `timeout`, and gives its status and logs.
    fn finish(mut self, timeout: Duration) -> Result<Finished, String> {
        let status = self.wait(timeout)?;
        Ok(Finished {
            status,
            logs: self.logs(),
        })
    }

    /// Waits until its logs satisfy `settled`, for at most `timeout`; whether they do.
    fn wait_for(&mut self, timeout: Duration, settled: impl Fn(&Logs) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if settled(&self.logs()) {
                return true;
            }
            if Instant::now() >= deadline || matches!(self.child.try_wait(), Ok(Some(_))) {
                return settled(&self.logs());
            }
            std::thread::sleep(POLL);
        }
    }

    /// The first line it writes, once it has written it whole, within `timeout`.
    fn first_line(&mut self, timeout: Duration) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let logs = self.logs();
            if let Some((line, _)) = logs.stdout.split_once('\n') {
                return Ok(line.trim_end().to_owned());
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(format!(
                    "{} exited with {status} before it listened: {}",
                    self.name,
                    logs.stderr.trim()
                ));
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "{} did not listen within {} s",
                    self.name,
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(POLL);
        }
    }

    /// Kills it, if it still runs, and reaps it.
    fn kill(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill();
    }
}

/// A port of 127.0.0.1 that is free now: bound, and let go.
fn free_port() -> Result<u16, String> {
    TcpListener::bind((LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|e| format!("cannot find a free port: {e}"))
}

/// Waits until `server` accepts connections at `port`, within `timeout`.
fn wait_accepting(server: &mut Running, port: u16, timeout: Duration) -> Result<(), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + timeout;
    loop {
        if TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok() {
            return Ok(());
        }
        if let Ok(Some(status)) = server.child.try_wait() {
            return Err(format!(
                "{} exited with {status} before it listened: {}",
                server.name,
                server.logs().text().trim()
            ));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{} did not listen on port {port} within {} s",
                server.name,
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The port of a JSON `listening` line: `port`, as `net_peer.py` prints it, or the port of
/// `address`, as `dcmkit listen` does.
fn listening_port(line: &str) -> Result<u16, String> {
    let value: Value = serde_json::from_str(line)
        .map_err(|e| format!("the first line {line:?} is no JSON object: {e}"))?;
    if str_at(&value, "event") != Some("listening") {
        return Err(format!("the first line {line:?} is no listening event"));
    }
    if let Some(port) = value.get("port").and_then(Value::as_u64) {
        return u16::try_from(port).map_err(|_| format!("no port: {line}"));
    }
    str_at(&value, "address")
        .and_then(|address| address.parse::<SocketAddr>().ok())
        .map(|address| address.port())
        .ok_or_else(|| format!("the first line {line:?} names no address"))
}

/// The paths of the run.
pub struct Setup {
    /// The `dcmkit` binary.
    pub dcmkit: PathBuf,
    /// Where each case keeps its logs, in a directory of its own.
    pub dir: PathBuf,
    /// The corpus cache, which holds the files the services send (`services`).
    pub corpus: PathBuf,
}

/// How `dcmkit listen` ended.
enum Stopped {
    /// It exited, with this status, once asked to stop.
    #[cfg_attr(not(unix), allow(dead_code))]
    Exited(ExitStatus),
    /// It was killed.
    #[cfg_attr(unix, allow(dead_code))]
    Killed,
}

/// A case of a run: one of C-ECHO and `dcmkit probe`, or one of the services.
#[derive(Debug, Clone, Copy)]
enum Job {
    Echo(Case),
    Service(services::Case),
}

impl Job {
    fn name(&self) -> String {
        match self {
            Self::Echo(case) => case.name(),
            Self::Service(case) => case.name(),
        }
    }
}

/// How a case of a run went.
enum Outcome {
    /// Not run: what it needs is missing.
    Skipped,
    /// Run, with these problems, none when it passed.
    Ran(Vec<String>),
}

/// How many of the services' cases run at once: `$NET_INTEROP_JOBS`, else as many as the machine
/// runs threads at once, from 4 to 8, as the processes of a case mostly wait for one another.
fn parallel_jobs() -> usize {
    std::env::var("NET_INTEROP_JOBS")
        .ok()
        .and_then(|jobs| jobs.parse().ok())
        .filter(|&jobs| jobs > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get().clamp(4, 8)))
}

/// Runs the cases `filter` selects (those whose name contains it), against the peers found: the
/// C-ECHO and probe cases one after the other, then the services' cases several at once
/// ([`parallel_jobs`]). Fails when a case fails, and, with `require_peers`, when a peer, or what
/// the services need, is missing.
pub fn run(root: &Path, setup: &Setup, require_peers: bool, filter: Option<&str>) -> ExitCode {
    // Covers: REQ-SVC-0001, REQ-TOOL-0005
    let selected = |name: String| filter.is_none_or(|filter| name.contains(filter));
    let cases: Vec<Case> = CASES
        .iter()
        .copied()
        .filter(|case| selected(case.name()))
        .collect();
    let service_cases: Vec<services::Case> = services::CASES
        .iter()
        .copied()
        .filter(|case| selected(case.name()))
        .collect();
    if cases.is_empty() && service_cases.is_empty() {
        eprintln!("net: no case matches {filter:?}");
        return ExitCode::FAILURE;
    }
    let dcmtk = Dcmtk::find();
    let pynetdicom = Pynetdicom::find(root);
    let peer = |kind: PeerKind| -> Result<&dyn Peer, String> {
        match kind {
            PeerKind::Dcmtk => dcmtk
                .as_ref()
                .map(|peer| peer as &dyn Peer)
                .map_err(Clone::clone),
            PeerKind::Pynetdicom => pynetdicom
                .as_ref()
                .map(|peer| peer as &dyn Peer)
                .map_err(Clone::clone),
            PeerKind::Orthanc => Err("Orthanc runs no C-ECHO case".to_owned()),
        }
    };
    let peers = services::Peers::find(&setup.corpus, &pynetdicom, &service_cases);
    println!("net: logs under {}", setup.dir.display());

    let mut missing: Vec<String> = Vec::new();
    for kind in [PeerKind::Dcmtk, PeerKind::Pynetdicom] {
        if let Err(why) = peer(kind)
            && cases.iter().any(|case| case.peer == kind)
        {
            missing.push(format!("{}: {why}", kind.name()));
        }
    }
    for case in &service_cases {
        if let Some(why) = peers.missing(*case)
            && !missing.contains(&why)
        {
            missing.push(why);
        }
    }
    for why in &missing {
        println!("net: skipping the cases of {why}");
    }

    let run_job = |job: &Job| {
        let name = job.name();
        let started = Instant::now();
        let outcome = match job {
            Job::Echo(case) => match peer(case.peer) {
                Ok(peer) => Some(run_in_dir(&name, setup, |dir, record| {
                    run_case(*case, peer, setup, dir, record)
                })),
                Err(_) => None,
            },
            Job::Service(case) => peers.missing(*case).is_none().then(|| {
                run_in_dir(&name, setup, |dir, record| {
                    services::run_case(*case, &peers, setup, dir, record)
                })
            }),
        };
        let outcome = match outcome {
            None => {
                println!("skip {name}");
                Outcome::Skipped
            }
            Some(problems) => {
                let took = started.elapsed().as_secs_f64();
                let verdict = if problems.is_empty() { "ok  " } else { "FAIL" };
                println!("{verdict} {name} ({took:.1} s)");
                Outcome::Ran(problems)
            }
        };
        (name, outcome)
    };
    // The C-ECHO and probe cases first, one after the other, with nothing else running: under
    // load, pynetdicom's requestor can take a rejection that comes fast for an abort.
    let mut outcomes: Vec<(String, Outcome)> = cases
        .iter()
        .map(|case| run_job(&Job::Echo(*case)))
        .collect();
    // Then the services, several at once.
    let jobs: Vec<Job> = service_cases
        .iter()
        .map(|case| Job::Service(*case))
        .collect();
    let next = AtomicUsize::new(0);
    let parallel: Mutex<Vec<(String, Outcome)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..parallel_jobs().min(jobs.len()) {
            scope.spawn(|| {
                while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let done = run_job(job);
                    if let Ok(mut parallel) = parallel.lock() {
                        parallel.push(done);
                    }
                }
            });
        }
    });
    outcomes.extend(parallel.into_inner().unwrap_or_default());
    outcomes.sort_by(|a, b| a.0.cmp(&b.0));

    println!("net: what a peer cannot produce, which no case runs:");
    for (peer, role, act, why) in UNSUPPORTED {
        println!(
            "  {} as the {}, {}: {why}",
            peer.name(),
            role.slug().to_uppercase(),
            act.slug()
        );
    }
    println!("net: the services with a peer, or in a way, that no case runs:");
    for (peer, role, what, why) in services::LEFT_OUT {
        println!(
            "  {} as the {}, {what}: {why}",
            peer.name(),
            role.slug().to_uppercase()
        );
    }
    let (mut passed, mut skipped) = (0, 0);
    let mut failures: Vec<(String, Vec<String>)> = Vec::new();
    for (name, outcome) in outcomes {
        match outcome {
            Outcome::Skipped => skipped += 1,
            Outcome::Ran(problems) if problems.is_empty() => passed += 1,
            Outcome::Ran(problems) => failures.push((name, problems)),
        }
    }
    if require_peers && !missing.is_empty() {
        failures.push(("--require-peers".to_owned(), missing));
    }
    if failures.is_empty() {
        println!("net OK: {passed} case(s) passed, {skipped} skipped");
        ExitCode::SUCCESS
    } else {
        eprintln!("\nnet failures ({}):", failures.len());
        for (name, problems) in &failures {
            eprintln!("  {name}");
            for problem in problems {
                eprintln!("    - {problem}");
            }
        }
        eprintln!("logs: {}", setup.dir.display());
        ExitCode::FAILURE
    }
}

/// Runs a case named `name` with `run`, in a directory of its own, cleared first, where it keeps
/// its logs, and a record of what ran and of its verdict (`case.txt`); its problems, none when it
/// passed.
fn run_in_dir(
    name: &str,
    setup: &Setup,
    run: impl FnOnce(&Path, &mut String) -> Result<Vec<String>, String>,
) -> Vec<String> {
    let dir = setup.dir.join(name);
    let _ = fs::remove_dir_all(&dir);
    if let Err(e) = fs::create_dir_all(&dir) {
        return vec![format!("cannot create {}: {e}", dir.display())];
    }
    let mut record = format!("case {name}\n");
    let problems = run(&dir, &mut record).unwrap_or_else(|problem| vec![problem]);
    if problems.is_empty() {
        record.push_str("passed\n");
    } else {
        record.push_str("failed:\n");
        for problem in &problems {
            let _ = writeln!(record, "  - {problem}");
        }
    }
    let _ = fs::write(dir.join("case.txt"), record);
    problems
}

/// Runs one C-ECHO or probe case with `peer`, in `dir`; its problems, none when it passed.
fn run_case(
    case: Case,
    peer: &dyn Peer,
    setup: &Setup,
    dir: &Path,
    record: &mut String,
) -> Result<Vec<String>, String> {
    match case.role {
        Role::Scp if case.act.is_probe() => against_scp_probe(case.act, peer, setup, dir, record),
        Role::Scp => against_scp(case.act, peer, setup, dir, record),
        Role::Scu => against_scu(case.act, peer, setup, dir, record),
    }
}

/// `dcmkit echo` against the peer's SCP.
fn against_scp(
    act: Act,
    peer: &dyn Peer,
    setup: &Setup,
    dir: &Path,
    record: &mut String,
) -> Result<Vec<String>, String> {
    let (mut server, port, ae_title) = start_scp(act, peer, dir, record)?;
    let called_ae = if act == Act::WrongCalledAe {
        WRONG_AE_TITLE
    } else {
        ae_title
    };
    let mut command = Command::new(&setup.dcmkit);
    command.args(["echo", "--format", "json", "--called-ae", called_ae]);
    command.args(["--connect-timeout", DCMKIT_TIMEOUT]);
    command.args(["--acse-timeout", DCMKIT_TIMEOUT]);
    command.args(["--dimse-timeout", DCMKIT_TIMEOUT]);
    command.args([LOCALHOST, &port.to_string()]);
    let echo = Running::start(
        Program {
            name: "dcmkit-echo",
            command,
        },
        dir,
        record,
    )?;
    let expect = act.expect();
    let mut problems = match echo.finish(PROCESS_TIMEOUT) {
        Ok(finished) => judge_echo(expect, &finished),
        Err(problem) => vec![problem],
    };
    if !server.wait_for(SETTLE_TIMEOUT, |logs| peer.scp_settled(logs, 1)) {
        problems.push(format!(
            "the {} SCP did not log the end of the association within {} s",
            peer.kind().name(),
            SETTLE_TIMEOUT.as_secs()
        ));
    }
    server.kill();
    problems.extend(peer.judge_scp(expect, &server.logs()));
    Ok(problems)
}

/// `dcmkit probe` against the peer's SCP.
fn against_scp_probe(
    act: Act,
    peer: &dyn Peer,
    setup: &Setup,
    dir: &Path,
    record: &mut String,
) -> Result<Vec<String>, String> {
    // Covers: REQ-TOOL-0007
    let (mut server, port, ae_title) = start_scp(act, peer, dir, record)?;
    let called_ae = if act == Act::ProbeWrongCalledAe {
        WRONG_AE_TITLE
    } else {
        ae_title
    };
    let mut command = Command::new(&setup.dcmkit);
    command.args(["probe", "--format", "json", "--called-ae", called_ae]);
    command.args(["--connect-timeout", DCMKIT_TIMEOUT]);
    command.args(["--acse-timeout", DCMKIT_TIMEOUT]);
    command.args(["--dimse-timeout", DCMKIT_TIMEOUT]);
    command.args(probe_args(act, dir)?);
    command.args([LOCALHOST, &port.to_string()]);
    let probe = Running::start(
        Program {
            name: "dcmkit-probe",
            command,
        },
        dir,
        record,
    )?;
    let finished = match probe.finish(PROCESS_TIMEOUT) {
        Ok(finished) => finished,
        Err(problem) => return Ok(vec![problem]),
    };
    let mut problems = judge_probe(act, peer.kind(), &finished);
    // The peer-side judge is told how many associations the peer should have seen, as a
    // cross-check: those the report holds, but for the ones after an abort, which are not tried.
    // The fallback of 1 is harmless: `judge_probe` has already failed on a report that does not
    // parse.
    let associations = if act == Act::ProbeAborted {
        1
    } else {
        serde_json::from_str::<Value>(finished.logs.stdout.trim())
            .ok()
            .and_then(|report| {
                report
                    .get("associations")
                    .and_then(Value::as_array)
                    .map(Vec::len)
            })
            .unwrap_or(1)
    };
    if !server.wait_for(SETTLE_TIMEOUT, |logs| peer.scp_settled(logs, associations)) {
        problems.push(format!(
            "the {} SCP did not log the end of {associations} association(s) within {} s",
            peer.kind().name(),
            SETTLE_TIMEOUT.as_secs()
        ));
    }
    server.kill();
    problems.extend(peer.judge_probe_scp(act, associations, &server.logs()));
    Ok(problems)
}

/// The options of `dcmkit probe` for `act`, before the operands; the files they name, written
/// to `dir`, where the command runs.
fn probe_args(act: Act, dir: &Path) -> Result<Vec<String>, String> {
    let write = |name: &str, text: &str| {
        fs::write(dir.join(name), text).map_err(|e| format!("cannot write {name}: {e}"))
    };
    let mut args: Vec<String> = Vec::new();
    match act {
        // The same, for a peer that rejects or aborts: the associations the probe must go on
        // with, or not.
        Act::ProbeRefused | Act::ProbeWrongCalledAe | Act::ProbeAborted => {
            args.extend(["--storage".to_owned(), "--each-transfer-syntax".to_owned()]);
        }
        Act::ProbeStorage => {
            // Every Storage SOP Class of the registry in each of the default transfer syntaxes,
            // one context each, and one that proposes a transfer syntax the peer does not
            // accept, for a SOP Class it does.
            args.extend(["--storage".to_owned(), "--each-transfer-syntax".to_owned()]);
            args.extend([
                "--context".to_owned(),
                format!("{}:{}", uids::CT_IMAGE_STORAGE, uids::JPEG_BASELINE8_BIT),
            ]);
        }
        Act::ProbeRoles => {
            for accept in probe_accepts(act) {
                args.extend(["--context".to_owned(), accept.abstract_syntax.to_owned()]);
                if let Some(role) = accept.proposes {
                    args.extend([
                        "--role".to_owned(),
                        format!("{}:{role}", accept.abstract_syntax),
                    ]);
                }
            }
        }
        Act::ProbeUserIdentity => {
            // A JSON Web Token in form only: three base64url parts, none of them a credential.
            write("identity.jwt", "e30.e30.c2lnbmF0dXJl\n")?;
            args.extend(["--jwt-file", "identity.jwt", "--positive-response"].map(str::to_owned));
        }
        Act::ProbeUserIgnored => {
            write("passcode.txt", "not-a-secret\n")?;
            args.extend(
                [
                    "--user",
                    "alice",
                    "--passcode-file",
                    "passcode.txt",
                    "--positive-response",
                ]
                .map(str::to_owned),
            );
        }
        Act::ProbeContextsFile => {
            write("contexts.txt", &contexts_file_text())?;
            args.extend(["--contexts-file", "contexts.txt"].map(str::to_owned));
        }
        Act::ProbeExtended | Act::ProbeCommonExtended => {
            for accept in probe_accepts(act) {
                args.extend(["--context".to_owned(), accept.abstract_syntax.to_owned()]);
            }
            for accept in probe_accepts(act) {
                if let Some(extended) = accept.extended {
                    args.extend([
                        "--extended".to_owned(),
                        format!("{}:{}", accept.abstract_syntax, extended.proposes),
                    ]);
                }
            }
            if act == Act::ProbeCommonExtended {
                for item in COMMON_EXTENDED {
                    let mut value = format!("{}:{}", item.sop_class, item.service_class);
                    if !item.related.is_empty() {
                        let _ = write!(value, ":{}", item.related.join(","));
                    }
                    args.extend(["--common-extended".to_owned(), value]);
                }
            }
        }
        Act::ProbeAsync => {
            args.extend([
                "--async".to_owned(),
                format!("{}:{}", ASYNC_PROPOSED.0, ASYNC_PROPOSED.1),
            ]);
        }
        Act::Echo | Act::Refuse | Act::WrongCalledAe | Act::Abort => {}
    }
    Ok(args)
}

/// How many times an SCP that listens on a port given to it is started, each time on another
/// free port, while it exits before it listens: another process may take the port
/// [`free_port`] found between the moment it is let go and the SCP binding it.
const SCP_ATTEMPTS: usize = 3;

/// Starts the peer's SCP for `act` and waits until it listens; it, its port, and its AE title.
fn start_scp(
    act: Act,
    peer: &dyn Peer,
    dir: &Path,
    record: &mut String,
) -> Result<(Running, u16, &'static str), String> {
    let mut attempt = 1;
    loop {
        let scp = peer.scp(act, free_port()?, dir)?;
        let mut server = Running::start(scp.program, dir, record)?;
        let ready = match scp.port {
            Some(port) => wait_accepting(&mut server, port, READY_TIMEOUT).map(|()| port),
            None => listening_port(&server.first_line(READY_TIMEOUT)?),
        };
        match ready {
            Ok(port) => return Ok((server, port, scp.ae_title)),
            Err(e)
                if scp.port.is_some()
                    && attempt < SCP_ATTEMPTS
                    && matches!(server.child.try_wait(), Ok(Some(_))) =>
            {
                let _ = writeln!(record, "attempt {attempt}: {e}; again on another port");
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// The peer's SCU against `dcmkit listen`.
fn against_scu(
    act: Act,
    peer: &dyn Peer,
    setup: &Setup,
    dir: &Path,
    record: &mut String,
) -> Result<Vec<String>, String> {
    let mut command = Command::new(&setup.dcmkit);
    command.args(["listen", "--format", "json", "--bind", LOCALHOST]);
    command.args(["--ae-title", OUR_AE_TITLE, "--require-called-ae"]);
    command.args(["--acse-timeout", DCMKIT_TIMEOUT]);
    command.args(["--dimse-timeout", DCMKIT_TIMEOUT]);
    command.arg("0");
    let mut listen = Running::start(
        Program {
            name: "dcmkit-listen",
            command,
        },
        dir,
        record,
    )?;
    let port = listening_port(&listen.first_line(READY_TIMEOUT)?)?;
    let called_ae = if act == Act::WrongCalledAe {
        WRONG_AE_TITLE
    } else {
        OUR_AE_TITLE
    };
    let scu = Running::start(peer.scu(act, port, called_ae)?, dir, record)?;
    let expect = act.expect();
    let mut problems = match scu.finish(PROCESS_TIMEOUT) {
        Ok(finished) => peer.judge_scu(expect, &finished),
        Err(problem) => vec![problem],
    };
    if !listen.wait_for(SETTLE_TIMEOUT, |logs| listen_settled(&logs.stdout)) {
        problems.push(format!(
            "dcmkit listen did not log the end of the association within {} s",
            SETTLE_TIMEOUT.as_secs()
        ));
    }
    let stopped = stop(&mut listen);
    let logs = listen.logs();
    problems.extend(judge_listen(expect, &logs.stdout));
    match stopped {
        Ok(Stopped::Exited(status)) => problems.extend(judge_shutdown(status, &logs.stdout)),
        Ok(Stopped::Killed) => {}
        Err(problem) => problems.push(problem),
    }
    Ok(problems)
}

/// Stops `dcmkit listen` as an operator does: SIGINT, and waits for it to exit.
#[cfg(unix)]
fn stop(listen: &mut Running) -> Result<Stopped, String> {
    let pid = listen.child.id().to_string();
    let sent = Command::new("kill").args(["-INT", &pid]).status();
    match sent {
        Ok(status) if status.success() => {}
        Ok(status) => return Err(format!("kill -INT {pid} exited with {status}")),
        Err(e) => return Err(format!("cannot run kill: {e}")),
    }
    listen.wait(SHUTDOWN_TIMEOUT).map(Stopped::Exited)
}

/// Stops `dcmkit listen`: killed, as a console control event cannot be sent to it alone
/// without `unsafe` code (`GenerateConsoleCtrlEvent`).
#[cfg(not(unix))]
fn stop(listen: &mut Running) -> Result<Stopped, String> {
    listen.kill();
    Ok(Stopped::Killed)
}

/// Whether `dcmkit listen`'s events show the association over.
fn listen_settled(stdout: &str) -> bool {
    json_lines(stdout).iter().any(|event| {
        matches!(
            str_at(event, "event"),
            Some("ended" | "rejected" | "connection_failed")
        )
    })
}

/// What is wrong with `dcmkit echo`'s exit status and JSON object.
fn judge_echo(expect: Expect, finished: &Finished) -> Vec<String> {
    let (code, result) = match expect {
        Expect::Success => (0, "success"),
        Expect::Rejected(_) => (3, "rejected"),
        Expect::Aborted => (4, "aborted"),
    };
    let mut problems = Vec::new();
    if finished.status.code() != Some(code) {
        problems.push(format!(
            "dcmkit echo exited with {}, expected exit status {code}",
            finished.status
        ));
    }
    let Ok(report) = serde_json::from_str::<Value>(finished.logs.stdout.trim()) else {
        problems.push(format!(
            "dcmkit echo printed no JSON object: {:?}",
            finished.logs.text().trim()
        ));
        return problems;
    };
    if str_at(&report, "result") != Some(result) {
        problems.push(format!("dcmkit echo reports {report}, expected {result}"));
    }
    match expect {
        Expect::Success => {
            let accepted = report
                .get("contexts")
                .and_then(Value::as_array)
                .is_some_and(|contexts| {
                    contexts
                        .iter()
                        .any(|context| str_at(context, "result") == Some("accepted"))
                });
            if report.get("status").and_then(Value::as_u64) != Some(0) || !accepted {
                problems.push(format!(
                    "dcmkit echo reports {report}, expected an accepted context and status 0"
                ));
            }
        }
        Expect::Rejected(reason) => match report.get("rejection") {
            Some(rejection) => {
                problems.extend(rejection_problems("dcmkit echo", rejection, reason))
            }
            None => problems.push(format!("dcmkit echo reports {report}, no rejection")),
        },
        Expect::Aborted => {
            let source = report
                .get("abort")
                .and_then(|abort| str_at(abort, "source"));
            if source != Some("service-user") {
                problems.push(format!(
                    "dcmkit echo reports {report}, expected an abort by the service-user"
                ));
            }
        }
    }
    problems
}

/// What is wrong with `dcmkit probe`'s exit status and JSON report of `act`, against what the
/// `peer` is configured to accept ([`probe_accepts`], [`PEER_SYNTAXES`], [`PEER_MAX_PDU`]):
/// every association accepted, with the peer's Maximum Length and implementation; every context
/// with the result the peer's configuration gives it, and the transfer syntax chosen one of
/// those proposed and accepted; the associations as many as 128 contexts each need; the C-ECHO
/// answered; and what `act` adds: the Storage SOP Classes accepted in every association that
/// holds them, the answers to role selection, the server response to a user identity.
fn judge_probe(act: Act, peer: PeerKind, finished: &Finished) -> Vec<String> {
    if matches!(
        act,
        Act::ProbeRefused | Act::ProbeWrongCalledAe | Act::ProbeAborted
    ) {
        return judge_probe_failed(act, finished);
    }
    let mut problems = Vec::new();
    if finished.status.code() != Some(0) {
        problems.push(format!(
            "dcmkit probe exited with {}, expected exit status 0",
            finished.status
        ));
    }
    let Ok(report) = serde_json::from_str::<Value>(finished.logs.stdout.trim()) else {
        problems.push(format!(
            "dcmkit probe printed no JSON object: {:?}",
            finished.logs.text().trim()
        ));
        return problems;
    };
    if str_at(&report, "result") != Some("completed") {
        problems.push(format!(
            "dcmkit probe reports {:?}, expected completed",
            report.get("result")
        ));
    }
    if report.pointer("/echo/status").and_then(Value::as_u64) != Some(0) {
        problems.push(format!(
            "dcmkit probe reports the echo {:?}, expected status 0",
            report.get("echo")
        ));
    }
    let associations = report
        .get("associations")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if associations.is_empty() {
        problems.push("dcmkit probe reports no association".to_owned());
        return problems;
    }
    let accepts = probe_accepts(act);
    let mut contexts: Vec<&Value> = Vec::new();
    for (n, association) in associations.iter().enumerate() {
        let who = format!("association {}", n + 1);
        if str_at(association, "result") != Some("accepted") {
            problems.push(format!(
                "{who} is {:?}, expected accepted",
                association.get("result")
            ));
        }
        if association.get("max_pdu_length").and_then(Value::as_u64)
            != Some(u64::from(PEER_MAX_PDU))
        {
            problems.push(format!(
                "{who} reports the maximum PDU length {:?}, expected {PEER_MAX_PDU}",
                association.get("max_pdu_length")
            ));
        }
        let implementation = association.get("implementation");
        let class = implementation.and_then(|i| str_at(i, "class_uid"));
        let version = implementation.and_then(|i| str_at(i, "version_name"));
        if class.is_none_or(|class| class.is_empty())
            || !version.is_some_and(|version| version.starts_with(peer.version_prefix()))
        {
            problems.push(format!(
                "{who} reports the implementation {implementation:?}, expected a class UID and \
                 a version name starting with {:?}",
                peer.version_prefix()
            ));
        }
        let here = association
            .get("contexts")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if here.len() > 128 || (n + 1 < associations.len() && here.len() != 128) {
            problems.push(format!(
                "{who} has {} contexts, expected 128 but for the last one's, at most 128",
                here.len()
            ));
        }
        let ids: Vec<Option<u64>> = here
            .iter()
            .map(|c| c.get("id").and_then(Value::as_u64))
            .collect();
        if ids
            .iter()
            .enumerate()
            .any(|(i, id)| *id != Some(2 * i as u64 + 1))
        {
            problems.push(format!(
                "{who} numbers its contexts {ids:?}, expected 1, 3, 5, ..."
            ));
        }
        contexts.extend(here);
        if let Some(problem) = judge_roles_and_identity(act, peer, n, association, &accepts) {
            problems.push(format!("{who}: {problem}"));
        }
        if let Some(problem) = judge_negotiation_items(act, peer, n, association, &accepts) {
            problems.push(format!("{who}: {problem}"));
        }
    }
    for context in &contexts {
        if let Some(problem) = judge_context(peer, context, &accepts) {
            problems.push(problem);
        }
    }
    if act == Act::ProbeStorage {
        problems.extend(judge_storage(&contexts, associations, &accepts));
    }
    if act == Act::ProbeContextsFile {
        // The Verification SOP Class first, then the contexts of the file in their order, the
        // comment and the blank lines skipped.
        let proposed: Vec<(&str, Vec<&str>)> = contexts
            .iter()
            .map(|c| {
                let syntaxes = c
                    .get("transfer_syntaxes")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                (str_at(c, "abstract_syntax").unwrap_or(""), syntaxes)
            })
            .collect();
        let mut wanted = vec![(uids::VERIFICATION, DEFAULT_PROPOSED.to_vec())];
        wanted.extend(file_contexts().map(|(uid, syntaxes, _)| (uid, syntaxes)));
        if proposed != wanted {
            problems.push(format!(
                "dcmkit probe proposed the contexts {proposed:?}, expected {wanted:?}"
            ));
        }
    }
    problems
}

/// What is wrong with the exit status and JSON report of `dcmkit probe --storage
/// --each-transfer-syntax` against a peer that rejects every request ([`Act::ProbeRefused`],
/// [`Act::ProbeWrongCalledAe`]) or aborts the first association ([`Act::ProbeAborted`]); the
/// shared shape: nothing on stderr, nothing negotiated, more than one association.
///
/// A rejection is the peer's answer, not a failure of the probe: exit status 0, `completed`,
/// every association tried and `rejected` with the A-ASSOCIATE-RJ fields (PS3.8 §9.3.4), no
/// C-ECHO (`not-accepted`: no association accepted the Verification SOP Class). An abort stops
/// it: exit status 4, `aborted`, the C-ECHO `failed`, the first association `aborted` with the
/// A-ABORT's source (PS3.8 §9.3.8), the others `not-tried`, and no message of theirs (#549, D4).
fn judge_probe_failed(act: Act, finished: &Finished) -> Vec<String> {
    let aborted = act == Act::ProbeAborted;
    let (code, result) = if aborted {
        (4, "aborted")
    } else {
        (0, "completed")
    };
    let mut problems = Vec::new();
    if finished.status.code() != Some(code) {
        problems.push(format!(
            "dcmkit probe exited with {}, expected exit status {code}",
            finished.status
        ));
    }
    if !finished.logs.stderr.trim().is_empty() {
        problems.push(format!(
            "dcmkit probe --format json printed on stderr: {:?}",
            finished.logs.stderr.trim()
        ));
    }
    let Ok(report) = serde_json::from_str::<Value>(finished.logs.stdout.trim()) else {
        problems.push(format!(
            "dcmkit probe printed no JSON object: {:?}",
            finished.logs.text().trim()
        ));
        return problems;
    };
    if str_at(&report, "result") != Some(result) {
        problems.push(format!(
            "dcmkit probe reports {:?}, expected {result}",
            report.get("result")
        ));
    }
    let echo = report.get("echo");
    if aborted {
        if echo.and_then(|echo| str_at(echo, "result")) != Some("failed") {
            problems.push(format!(
                "dcmkit probe reports the echo {echo:?}, expected failed"
            ));
        }
    } else if echo != Some(&json!({"result": "not-accepted"})) {
        problems.push(format!(
            "dcmkit probe reports the echo {echo:?}, expected not-accepted"
        ));
    }
    let associations = report
        .get("associations")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if associations.len() < 2 {
        problems.push(format!(
            "dcmkit probe reports {} association(s), expected several",
            associations.len()
        ));
    }
    for (n, association) in associations.iter().enumerate() {
        let who = format!("association {}", n + 1);
        let wanted = match (aborted, n) {
            (false, _) => "rejected",
            (true, 0) => "aborted",
            (true, _) => "not-tried",
        };
        if str_at(association, "result") != Some(wanted) {
            problems.push(format!(
                "{who} is {:?}, expected {wanted}",
                association.get("result")
            ));
        }
        match (wanted, act.expect()) {
            ("rejected", Expect::Rejected(reason)) => match association.get("rejection") {
                Some(rejection) => problems.extend(rejection_problems(&who, rejection, reason)),
                None => problems.push(format!("{who} reports no rejection")),
            },
            ("aborted", _) => {
                let source = association
                    .get("abort")
                    .and_then(|abort| str_at(abort, "source"));
                if source != Some("service-user") {
                    problems.push(format!(
                        "{who} reports the abort {:?}, expected one by the service-user",
                        association.get("abort")
                    ));
                }
            }
            _ => {}
        }
        // Whatever the peer answered, only an accepted association has these.
        for key in ["implementation", "max_pdu_length"] {
            if association.get(key).is_some() && wanted != "aborted" {
                problems.push(format!(
                    "{who} reports {key}, which it was not accepted for"
                ));
            }
        }
        if wanted == "not-tried" && association.get("message").is_some() {
            problems.push(format!("{who} is not tried and reports a message"));
        }
        let contexts = association
            .get("contexts")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if contexts.is_empty() || (n + 1 < associations.len() && contexts.len() != 128) {
            problems.push(format!(
                "{who} has {} contexts, expected 128 but for the last one's",
                contexts.len()
            ));
        }
        // Not tried, or not accepted: nothing was negotiated. The aborted association was
        // accepted, so its contexts are the peer's answers.
        if wanted != "aborted"
            && contexts
                .iter()
                .any(|context| str_at(context, "result") != Some("not-negotiated"))
        {
            problems.push(format!("{who} reports a context that was negotiated"));
        }
    }
    problems
}

/// What is wrong with the answers to the negotiation items of one association of `act`'s report:
/// the SOP Class Extended Negotiation the peer answers, and its Asynchronous Operations Window;
/// both absent where the act does not propose them, or the peer does not answer.
fn judge_negotiation_items(
    act: Act,
    peer: PeerKind,
    n: usize,
    association: &Value,
    accepts: &[Accept],
) -> Option<String> {
    let reported = association.get("extended").and_then(Value::as_array);
    if act == Act::ProbeExtended && n == 0 {
        let mut reported: Vec<(&str, String)> = reported
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|e| {
                Some((
                    str_at(e, "sop_class")?,
                    str_at(e, "information")?.to_ascii_lowercase(),
                ))
            })
            .collect();
        let mut wanted: Vec<(&str, String)> = accepts
            .iter()
            .filter_map(|a| Some((a.abstract_syntax, a.extended?.answers?.to_owned())))
            .collect();
        wanted.sort_unstable();
        reported.sort_unstable();
        if reported != wanted {
            return Some(format!(
                "the SOP Class Extended Negotiation is {reported:?}, expected {wanted:?}"
            ));
        }
    } else if act != Act::ProbeExtended && reported.is_some() {
        return Some(format!(
            "the report has the extended negotiation {reported:?}, none was proposed"
        ));
    }
    let window = association
        .get("asynchronous_operations")
        .map(|w| (w.get("invoked"), w.get("performed")));
    let answered = window.map(|(invoked, performed)| {
        (
            invoked.and_then(Value::as_u64),
            performed.and_then(Value::as_u64),
        )
    });
    let expected = async_answered(act, peer)
        .map(|(invoked, performed)| (Some(u64::from(invoked)), Some(u64::from(performed))));
    if answered != expected {
        return Some(format!(
            "the asynchronous operations window is {answered:?}, expected {expected:?}"
        ));
    }
    None
}

/// What is wrong with the result of one context: the one the peer's configuration gives it.
fn judge_context(peer: PeerKind, context: &Value, accepts: &[Accept]) -> Option<String> {
    let syntax = str_at(context, "abstract_syntax")?;
    let proposed: Vec<&str> = context
        .get("transfer_syntaxes")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let accepted: Vec<&str> = proposed
        .iter()
        .copied()
        .filter(|syntax| PEER_SYNTAXES.contains(syntax))
        .collect();
    let known = syntax == uids::VERIFICATION || accepts.iter().any(|a| a.abstract_syntax == syntax);
    let rejected = accepts
        .iter()
        .any(|a| a.abstract_syntax == syntax && a.rejected_for_roles(peer));
    let expected = if rejected {
        "user-rejection"
    } else if !known {
        "abstract-syntax-not-supported"
    } else if accepted.is_empty() {
        "transfer-syntaxes-not-supported"
    } else {
        "accepted"
    };
    let chosen = str_at(context, "transfer_syntax");
    if str_at(context, "result") != Some(expected)
        || (expected == "accepted") != chosen.is_some_and(|chosen| accepted.contains(&chosen))
        || (expected != "accepted" && chosen.is_some())
    {
        return Some(format!(
            "the context {context} has not the result {expected} with one of {accepted:?}"
        ));
    }
    None
}

/// What is wrong with the contexts of a storage probe as a whole: more than 128 of them, in as
/// many associations as that needs, and the SOP Classes the peer accepts accepted in both
/// transfer syntaxes, in more than one association.
fn judge_storage(contexts: &[&Value], associations: &[Value], accepts: &[Accept]) -> Vec<String> {
    let mut problems = Vec::new();
    if contexts.len() <= 2 * 128 || associations.len() != contexts.len().div_ceil(128) {
        problems.push(format!(
            "{} contexts in {} associations, expected more than 256, 128 to each association",
            contexts.len(),
            associations.len()
        ));
    }
    for accept in accepts {
        let results: Vec<(&str, &str)> = contexts
            .iter()
            .filter(|c| {
                str_at(c, "abstract_syntax") == Some(accept.abstract_syntax)
                    && c.get("transfer_syntaxes")
                        .and_then(Value::as_array)
                        .is_some_and(|t| t.len() == 1 && t[0] != json!(uids::JPEG_BASELINE8_BIT))
            })
            .filter_map(|c| Some((str_at(c, "result")?, str_at(c, "transfer_syntax")?)))
            .collect();
        let mut syntaxes: Vec<&str> = results.iter().map(|(_, syntax)| *syntax).collect();
        syntaxes.sort_unstable();
        let mut wanted = PEER_SYNTAXES.to_vec();
        wanted.sort_unstable();
        if syntaxes != wanted {
            problems.push(format!(
                "{} is accepted in {syntaxes:?}, expected {wanted:?}",
                accept.abstract_syntax
            ));
        }
    }
    let with_accepted = associations
        .iter()
        .filter(|association| {
            association
                .get("contexts")
                .and_then(Value::as_array)
                .is_some_and(|contexts| {
                    contexts.iter().any(|c| {
                        str_at(c, "result") == Some("accepted")
                            && str_at(c, "abstract_syntax") != Some(uids::VERIFICATION)
                    })
                })
        })
        .count();
    if with_accepted < 2 {
        problems.push(format!(
            "{with_accepted} association(s) hold an accepted Storage SOP Class, expected several"
        ));
    }
    let jpeg = contexts.iter().find(|c| {
        str_at(c, "abstract_syntax") == Some(uids::CT_IMAGE_STORAGE)
            && c.get("transfer_syntaxes") == Some(&json!([uids::JPEG_BASELINE8_BIT]))
    });
    if jpeg.is_none_or(|c| str_at(c, "result") != Some("transfer-syntaxes-not-supported")) {
        problems.push(format!(
            "the context of CT Image Storage in JPEG Baseline is {jpeg:?}, expected \
             transfer-syntaxes-not-supported"
        ));
    }
    problems
}

/// What is wrong with the role selection and user identity of one association of `act`'s report.
fn judge_roles_and_identity(
    act: Act,
    peer: PeerKind,
    n: usize,
    association: &Value,
    accepts: &[Accept],
) -> Option<String> {
    if act == Act::ProbeRoles && n == 0 {
        let reported: Vec<(&str, bool, bool)> = association
            .get("roles")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|r| {
                Some((
                    str_at(r, "sop_class")?,
                    r.get("scu")?.as_bool()?,
                    r.get("scp")?.as_bool()?,
                ))
            })
            .collect();
        let mut wanted: Vec<(&str, bool, bool)> = accepts
            .iter()
            .filter(|a| !a.rejected_for_roles(peer))
            .filter_map(|a| a.answered().map(|g| (a.abstract_syntax, g.scu, g.scp)))
            .collect();
        let mut reported = reported;
        wanted.sort_unstable();
        reported.sort_unstable();
        if reported != wanted {
            return Some(format!("the roles are {reported:?}, expected {wanted:?}"));
        }
    }
    if let Some(answered) = user_identity_answered(act, peer) {
        let response = association
            .pointer("/user_identity/server_response")
            .and_then(Value::as_bool);
        if response != Some(answered) {
            return Some(format!(
                "the user identity server response is {response:?}, expected {answered}"
            ));
        }
    }
    None
}

/// What is wrong with the events of `dcmkit listen`, one association's.
fn judge_listen(expect: Expect, stdout: &str) -> Vec<String> {
    let lines: Vec<&str> = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let events = json_lines(stdout);
    let mut problems = Vec::new();
    if events.len() != lines.len() {
        problems.push(format!(
            "dcmkit listen printed a line that is no JSON object: {stdout:?}"
        ));
    }
    let events: Vec<&Value> = events
        .iter()
        .filter(|event| !matches!(str_at(event, "event"), Some("listening" | "shutdown")))
        .collect();
    let names: Vec<&str> = events
        .iter()
        .map(|event| str_at(event, "event").unwrap_or("?"))
        .collect();
    let wanted: &[&str] = match expect {
        Expect::Success | Expect::Aborted => &["opened", "echo", "ended"],
        Expect::Rejected(_) => &["rejected"],
    };
    if names != wanted {
        problems.push(format!(
            "dcmkit listen's events are {names:?}, expected {wanted:?}"
        ));
        return problems;
    }
    let event = |name: &str| {
        events
            .iter()
            .find(|event| str_at(event, "event") == Some(name))
    };
    match expect {
        Expect::Success | Expect::Aborted => {
            if let Some(opened) = event("opened")
                && str_at(opened, "called_ae") != Some(OUR_AE_TITLE)
            {
                problems.push(format!(
                    "dcmkit listen: {opened}, expected called_ae {OUR_AE_TITLE}"
                ));
            }
            if let Some(echo) = event("echo")
                && echo.get("status").and_then(Value::as_u64) != Some(0)
            {
                problems.push(format!("dcmkit listen: {echo}, expected status 0"));
            }
            let reason = if expect == Expect::Success {
                "peer_released"
            } else {
                "peer_aborted"
            };
            if let Some(ended) = event("ended") {
                if str_at(ended, "reason") != Some(reason) {
                    problems.push(format!("dcmkit listen: {ended}, expected reason {reason}"));
                }
                let source = ended.get("abort").and_then(|abort| str_at(abort, "source"));
                if expect == Expect::Aborted && source != Some("service-user") {
                    problems.push(format!(
                        "dcmkit listen: {ended}, expected an abort by the service-user"
                    ));
                }
            }
        }
        Expect::Rejected(reason) => {
            if let Some(rejected) = event("rejected") {
                if str_at(rejected, "reason") != Some("policy") {
                    problems.push(format!("dcmkit listen: {rejected}, expected reason policy"));
                }
                match rejected.get("rejection") {
                    Some(rejection) => {
                        problems.extend(rejection_problems("dcmkit listen", rejection, reason));
                    }
                    None => problems.push(format!("dcmkit listen: {rejected}, no rejection")),
                }
            }
        }
    }
    problems
}

/// What is wrong with how `dcmkit listen` stopped, asked to by a signal: it exits with status 0,
/// its last event `shutdown`.
fn judge_shutdown(status: ExitStatus, stdout: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if !status.success() {
        problems.push(format!(
            "dcmkit listen exited with {status} once stopped, expected status 0"
        ));
    }
    let last = json_lines(stdout).pop();
    if last.as_ref().and_then(|event| str_at(event, "event")) != Some("shutdown") {
        problems.push(format!(
            "dcmkit listen's last event is {}, expected shutdown",
            last.map_or_else(|| "none".to_owned(), |event| event.to_string())
        ));
    }
    problems
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{
        Act, CASES, Case, Dcmtk, Expect, Finished, Logs, PEER_MAX_PDU, PEER_SYNTAXES, Peer,
        PeerKind, Program, Pynetdicom, Role, Running, SCP_ATTEMPTS, Scp, UNSUPPORTED, dcmtk_config,
        judge_echo, judge_listen, judge_probe, judge_shutdown, listen_settled, listening_port,
        probe_accepts, probe_args, start_scp, uids,
    };

    /// The exit status `code` of a process, as the platform has it.
    fn status(code: i32) -> std::process::ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(code.cast_unsigned())
        }
    }

    fn finished(code: i32, stdout: &str, stderr: &str) -> Finished {
        Finished {
            status: status(code),
            logs: Logs {
                stdout: stdout.to_owned(),
                stderr: stderr.to_owned(),
            },
        }
    }

    #[test]
    fn every_case_has_a_name_of_its_own_and_none_is_unsupported() {
        let names: BTreeSet<String> = CASES.iter().map(Case::name).collect();
        assert_eq!(names.len(), CASES.len());
        assert!(names.contains("dcmtk-scu-wrong-called-ae"), "{names:?}");
        for (peer, role, act, _) in UNSUPPORTED {
            assert!(
                !CASES.contains(&Case::new(peer, role, act)),
                "{peer:?} {role:?} {act:?}"
            );
        }
        // Each peer, in each role, succeeds, is rejected, and is aborted, where it can be.
        for peer in [PeerKind::Dcmtk, PeerKind::Pynetdicom] {
            for role in [Role::Scp, Role::Scu] {
                let acts: Vec<Act> = CASES
                    .iter()
                    .filter(|case| (case.peer, case.role) == (peer, role))
                    .map(|case| case.act)
                    .collect();
                assert!(acts.contains(&Act::Echo), "{peer:?} {role:?}");
                assert!(
                    acts.iter()
                        .any(|act| matches!(act.expect(), Expect::Rejected(_))),
                    "{peer:?} {role:?}"
                );
                let aborts = acts.contains(&Act::Abort);
                let cannot = UNSUPPORTED
                    .iter()
                    .any(|(p, r, a, _)| (*p, *r, *a) == (peer, role, Act::Abort));
                assert!(aborts != cannot, "{peer:?} {role:?}");
            }
        }
    }

    #[test]
    fn the_peers_refuse_what_they_cannot_produce() {
        let dcmtk = Dcmtk {
            echoscu: "echoscu".to_owned(),
            storescp: "storescp".to_owned(),
            dcmrecv: "dcmrecv".to_owned(),
        };
        let abort = dcmtk
            .scp(Act::Abort, 1, Path::new("."))
            .err()
            .expect("no abort");
        assert!(abort.contains("--abort-after"), "{abort}");
        assert!(
            dcmtk
                .scp(Act::Refuse, 104, Path::new("."))
                .is_ok_and(|scp| {
                    let args: Vec<_> = scp.program.command.get_args().collect();
                    args.contains(&"--refuse".as_ref()) && args.last() == Some(&"104".as_ref())
                })
        );
        let dcmrecv = dcmtk
            .scp(Act::WrongCalledAe, 104, Path::new("."))
            .expect("dcmrecv");
        assert_eq!(dcmrecv.program.name, "dcmrecv");
        assert_eq!(dcmrecv.ae_title, "DCMRECV");
        let pynetdicom = Pynetdicom {
            python: "python".to_owned(),
            script: "net_peer.py".into(),
        };
        assert!(pynetdicom.scp(Act::Refuse, 1, Path::new(".")).is_err());
        let no_identity = dcmtk
            .scp(Act::ProbeUserIdentity, 1, Path::new("."))
            .err()
            .expect("no user identity");
        assert!(no_identity.contains("user identity"), "{no_identity}");
        let probe = pynetdicom
            .scp(Act::ProbeRoles, 1, Path::new("."))
            .expect("a probe SCP");
        let args: Vec<_> = probe.program.command.get_args().collect();
        assert_eq!(
            args.iter().filter(|a| **a == "--context").count(),
            4,
            "{args:?}"
        );
        assert!(!args.contains(&"--user-identity-response".as_ref()));
        let flags = |act| {
            let scp = pynetdicom.scp(act, 1, Path::new(".")).expect("a probe SCP");
            scp.program
                .command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let extended = flags(Act::ProbeExtended);
        assert_eq!(
            extended
                .iter()
                .filter(|a| *a == "--extended-answer")
                .count(),
            1,
            "{extended:?}"
        );
        assert!(extended.contains(&format!("{}=0102", uids::CT_IMAGE_STORAGE)));
        assert!(flags(Act::ProbeAsync).contains(&"--async-ops".to_owned()));
        assert!(flags(Act::ProbeCommonExtended).contains(&"--common-extended".to_owned()));
        assert!(!flags(Act::ProbeStorage).contains(&"--async-ops".to_owned()));
        assert!(pynetdicom.scu(Act::Refuse, 1, "X").is_err());
        assert!(
            pynetdicom
                .scp(Act::ProbeRefused, 1, Path::new("."))
                .is_err()
        );
        assert!(dcmtk.scp(Act::ProbeAborted, 1, Path::new(".")).is_err());
        let called = |act| {
            pynetdicom
                .scp(act, 1, Path::new("."))
                .expect("an SCP")
                .program
                .command
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert!(called(Act::ProbeWrongCalledAe).contains(&"--require-called-ae".to_owned()));
        assert!(called(Act::ProbeAborted).contains(&"--abort-on-echo".to_owned()));
        assert!(
            dcmtk
                .scp(Act::ProbeRefused, 104, Path::new("."))
                .is_ok_and(|scp| scp.program.command.get_args().any(|a| a == "--refuse"))
        );
        let scu = pynetdicom.scu(Act::Abort, 104, "DCMKIT").expect("an SCU");
        let args: Vec<_> = scu.command.get_args().collect();
        assert!(args.contains(&"--abort".as_ref()), "{args:?}");
    }

    #[test]
    fn reads_the_port_a_listener_announces() {
        let listen = r#"{"event":"listening","address":"127.0.0.1:52761","ae_title":"DCMKIT"}"#;
        assert_eq!(listening_port(listen), Ok(52761));
        assert_eq!(
            listening_port(r#"{"event": "listening", "port": 4104}"#),
            Ok(4104)
        );
        assert!(listening_port("listening on 127.0.0.1:104").is_err());
        assert!(listening_port(r#"{"event":"opened"}"#).is_err());
        assert!(listening_port(r#"{"event":"listening","port":70000}"#).is_err());
    }

    #[test]
    fn judges_dcmkit_echo() {
        let success = r#"{"result":"success","peer":"127.0.0.1:1","ae_title":"DCMKIT","called_ae":"STORESCP","contexts":[{"id":1,"result":"accepted"}],"status":0}"#;
        assert_eq!(
            judge_echo(Expect::Success, &finished(0, success, "")),
            Vec::<String>::new()
        );
        assert_eq!(
            judge_echo(Expect::Success, &finished(1, success, "")).len(),
            1
        );
        assert_eq!(
            judge_echo(Expect::Aborted, &finished(0, success, "")).len(),
            3
        );

        let rejected = r#"{"result":"rejected","rejection":{"result":"rejected-permanent","source":"service-user","reason":"called-AE-title-not-recognized"}}"#;
        let called = Expect::Rejected("called-AE-title-not-recognized");
        assert!(judge_echo(called, &finished(3, rejected, "")).is_empty());
        let problems = judge_echo(
            Expect::Rejected("no-reason-given"),
            &finished(3, rejected, ""),
        );
        assert!(
            problems.len() == 1 && problems[0].contains("no-reason-given"),
            "{problems:?}"
        );

        let aborted = r#"{"result":"aborted","abort":{"source":"service-user"}}"#;
        assert!(judge_echo(Expect::Aborted, &finished(4, aborted, "")).is_empty());
        let garbage = judge_echo(Expect::Aborted, &finished(4, "", "dcmkit echo: oops"));
        assert!(garbage.iter().any(|p| p.contains("oops")), "{garbage:?}");
    }

    const OPENED: &str = r#"{"event":"opened","connection":1,"peer":"127.0.0.1:2","calling_ae":"ECHOSCU","called_ae":"DCMKIT"}"#;
    const ECHO: &str =
        r#"{"event":"echo","connection":1,"peer":"127.0.0.1:2","message_id":1,"status":0}"#;
    const LISTENING: &str = r#"{"event":"listening","address":"127.0.0.1:1","ae_title":"DCMKIT"}"#;

    #[test]
    fn judges_dcmkit_listen() {
        let released = r#"{"event":"ended","connection":1,"peer":"127.0.0.1:2","reason":"peer_released","message":"released by the peer"}"#;
        let aborted = r#"{"event":"ended","connection":1,"peer":"127.0.0.1:2","reason":"peer_aborted","abort":{"source":"service-user"},"message":"aborted"}"#;
        let shutdown = r#"{"event":"shutdown","signal":"SIGINT"}"#;
        let log = |lines: &[&str]| lines.join("\n") + "\n";

        let success = log(&[LISTENING, OPENED, ECHO, released, shutdown]);
        assert!(listen_settled(&success));
        assert_eq!(
            judge_listen(Expect::Success, &success),
            Vec::<String>::new()
        );
        assert_eq!(judge_listen(Expect::Aborted, &success).len(), 2);
        assert!(judge_shutdown(status(0), &success).is_empty());
        assert_eq!(judge_shutdown(status(1), &success).len(), 1);
        let unfinished = log(&[LISTENING, OPENED, ECHO, released]);
        assert_eq!(judge_shutdown(status(0), &unfinished).len(), 1);

        let abort = log(&[LISTENING, OPENED, ECHO, aborted]);
        assert!(judge_listen(Expect::Aborted, &abort).is_empty());

        let rejected = r#"{"event":"rejected","connection":2,"peer":"127.0.0.1:3","reason":"policy","rejection":{"result":"rejected-permanent","source":"service-user","reason":"called-AE-title-not-recognized"},"message":"m"}"#;
        let rejection = log(&[LISTENING, rejected]);
        assert!(listen_settled(&rejection));
        let called = Expect::Rejected("called-AE-title-not-recognized");
        assert!(judge_listen(called, &rejection).is_empty());
        assert_eq!(judge_listen(Expect::Success, &rejection).len(), 1);

        let open = log(&[LISTENING, OPENED, ECHO]);
        assert!(!listen_settled(&open));
        let text = log(&[LISTENING, "[1] C-ECHO: Success", OPENED, ECHO, released]);
        assert_eq!(judge_listen(Expect::Success, &text).len(), 1);
    }

    #[test]
    fn judges_dcmtk() {
        let dcmtk = Dcmtk {
            echoscu: String::new(),
            storescp: String::new(),
            dcmrecv: String::new(),
        };
        let success = "I: Requesting Association\nI: Association Accepted (Max Send PDV: 131060)\n\
            I: Sending Echo Request (MsgID 1)\nI: Received Echo Response (Success)\n\
            I: Releasing Association\n";
        assert!(
            dcmtk
                .judge_scu(Expect::Success, &finished(0, "", success))
                .is_empty()
        );
        assert_eq!(
            dcmtk
                .judge_scu(Expect::Aborted, &finished(0, "", success))
                .len(),
            1
        );
        let rejected = "I: Requesting Association\nF: Association Rejected:\n\
            F: Result: Rejected Permanent, Source: Service User\n\
            F: Reason: Called AE Title Not Recognized\n";
        let called = Expect::Rejected("called-AE-title-not-recognized");
        assert!(
            dcmtk
                .judge_scu(called, &finished(1, "", rejected))
                .is_empty()
        );
        assert_eq!(dcmtk.judge_scu(called, &finished(0, "", rejected)).len(), 1);

        let stderr = |text: &str| Logs {
            stdout: String::new(),
            stderr: text.to_owned(),
        };
        // The first connection is the readiness probe's.
        let scp = stderr(
            "I: Association Received\nI: Association Received\n\
             I: Association Acknowledged (Max Send PDV: 131060)\n\
             I: Received Echo Request (MsgID 1)\nI: Association Release\n",
        );
        assert!(dcmtk.scp_settled(&scp, 1));
        assert!(dcmtk.judge_scp(Expect::Success, &scp).is_empty());
        // The probe's refusal alone settles nothing, and passes nothing.
        let probe = stderr(
            "I: Association Received\nI: Refusing Association (forced via command line)\n\
             E: Association Reject Failed: 0006:0303 DUL Finite State Machine Error\n",
        );
        let no_reason = Expect::Rejected("no-reason-given");
        assert!(!dcmtk.scp_settled(&probe, 1));
        assert_eq!(dcmtk.judge_scp(no_reason, &probe).len(), 1);
        let refused = stderr(&format!(
            "{}I: Association Received\nI: Refusing Association (forced via command line)\n",
            probe.stderr
        ));
        assert!(dcmtk.scp_settled(&refused, 1));
        assert!(dcmtk.judge_scp(no_reason, &refused).is_empty());
        assert_eq!(dcmtk.judge_scp(Expect::Success, &refused).len(), 2);
        // dcmrecv, refusing the probe for its application context, then dcmkit echo's call.
        let dcmrecv = stderr(
            "I: starting service class provider and listening ...\n\
             I: Association Received host:  -> \n\
             I: Refusing Association (bad application context)\n\
             I: Association Received host: DCMKIT -> WRONG-AE\n\
             E: Called AE Title does not match configured AE Title: DCMRECV\n\
             I: Refusing Association (called AE title not recognized)\n",
        );
        assert!(dcmtk.scp_settled(&dcmrecv, 1));
        assert!(dcmtk.judge_scp(called, &dcmrecv).is_empty());
        assert_eq!(dcmtk.judge_scp(called, &refused).len(), 1);
    }

    #[test]
    fn judges_pynetdicom() {
        let pynetdicom = Pynetdicom {
            python: String::new(),
            script: "net_peer.py".into(),
        };
        let scp = |lines: &[&str]| Logs {
            stdout: lines.join("\n") + "\n",
            stderr: String::new(),
        };
        let listening = r#"{"event": "listening", "port": 1}"#;
        let requested =
            r#"{"event": "requested", "called_ae": "WRONG-AE", "calling_ae": "DCMKIT"}"#;
        let success = scp(&[
            listening,
            requested,
            r#"{"event": "accepted"}"#,
            r#"{"event": "echo", "message_id": 1}"#,
            r#"{"event": "released"}"#,
        ]);
        assert!(pynetdicom.scp_settled(&success, 1));
        assert!(pynetdicom.judge_scp(Expect::Success, &success).is_empty());
        assert_eq!(pynetdicom.judge_scp(Expect::Aborted, &success).len(), 1);
        let rejected = scp(&[
            listening,
            requested,
            r#"{"event": "rejected", "result": "rejected-permanent", "source": "service-user", "reason": "called-AE-title-not-recognized"}"#,
        ]);
        let called = Expect::Rejected("called-AE-title-not-recognized");
        assert!(pynetdicom.judge_scp(called, &rejected).is_empty());
        assert!(!pynetdicom.scp_settled(&scp(&[listening, requested]), 1));

        let report = r#"{"result": "success", "status": 0}"#;
        assert!(
            pynetdicom
                .judge_scu(Expect::Success, &finished(0, report, ""))
                .is_empty()
        );
        assert_eq!(
            pynetdicom
                .judge_scu(Expect::Success, &finished(1, report, ""))
                .len(),
            1
        );
        let aborted = r#"{"result": "aborted", "status": 0}"#;
        assert!(
            pynetdicom
                .judge_scu(Expect::Aborted, &finished(0, aborted, ""))
                .is_empty()
        );
        let rejection = r#"{"result": "rejected", "rejection": {"result": "rejected-permanent", "source": "service-user", "reason": "called-AE-title-not-recognized"}}"#;
        assert!(
            pynetdicom
                .judge_scu(called, &finished(0, rejection, ""))
                .is_empty()
        );
        assert_eq!(
            pynetdicom
                .judge_scu(called, &finished(0, "", "Traceback"))
                .len(),
            1
        );
    }

    /// The report of `dcmkit probe` of `act` as `peer` answers it, as the peer is configured: the
    /// contexts in as many associations as they need, the roles, the user identity.
    fn probe_report(act: Act, peer: PeerKind) -> serde_json::Value {
        use serde_json::json;
        let accepts = probe_accepts(act);
        let mut proposed: Vec<(String, Vec<&str>)> = Vec::new();
        let default = [
            uids::IMPLICIT_VR_LITTLE_ENDIAN,
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
        ];
        match act {
            Act::ProbeStorage => {
                for syntax in default {
                    proposed.push((uids::VERIFICATION.to_owned(), vec![syntax]));
                }
                // 200 storage SOP Classes, the peer's four among them, two in the first
                // association and two in the second.
                for n in 0..200 {
                    let uid = match [0, 1, 70, 71].iter().position(|at| *at == n) {
                        Some(i) => accepts[i].abstract_syntax.to_owned(),
                        None => format!("1.2.3.{n}"),
                    };
                    for syntax in default {
                        proposed.push((uid.clone(), vec![syntax]));
                    }
                }
                proposed.push((
                    uids::CT_IMAGE_STORAGE.to_owned(),
                    vec![uids::JPEG_BASELINE8_BIT],
                ));
            }
            Act::ProbeContextsFile => {
                proposed.push((uids::VERIFICATION.to_owned(), default.to_vec()));
                for (uid, syntaxes, _) in super::file_contexts() {
                    proposed.push((uid.to_owned(), syntaxes));
                }
            }
            _ => {
                proposed.push((uids::VERIFICATION.to_owned(), default.to_vec()));
                for accept in &accepts {
                    proposed.push((accept.abstract_syntax.to_owned(), default.to_vec()));
                }
            }
        }
        let known = |uid: &str| {
            uid == uids::VERIFICATION || accepts.iter().any(|a| a.abstract_syntax == uid)
        };
        let mut associations = Vec::new();
        for (batch, chunk) in proposed.chunks(128).enumerate() {
            let contexts: Vec<_> = chunk
                .iter()
                .enumerate()
                .map(|(i, (uid, syntaxes))| {
                    let chosen = syntaxes.iter().find(|s| PEER_SYNTAXES.contains(s));
                    let rejected = accepts
                        .iter()
                        .any(|a| a.abstract_syntax == uid && a.rejected_for_roles(peer));
                    let result = if rejected {
                        "user-rejection"
                    } else if !known(uid) {
                        "abstract-syntax-not-supported"
                    } else if chosen.is_none() {
                        "transfer-syntaxes-not-supported"
                    } else {
                        "accepted"
                    };
                    let mut context = json!({
                        "id": 2 * i + 1,
                        "abstract_syntax": uid,
                        "transfer_syntaxes": syntaxes,
                        "result": result,
                    });
                    if result == "accepted" {
                        context["transfer_syntax"] = json!(chosen);
                    }
                    context
                })
                .collect();
            let mut association = json!({
                "result": "accepted",
                "implementation": {"class_uid": "1.2.3", "version_name": format!("{}_1", peer.version_prefix())},
                "max_pdu_length": PEER_MAX_PDU,
                "contexts": contexts,
            });
            if batch == 0 && act == Act::ProbeRoles {
                association["roles"] = json!(
                    accepts
                        .iter()
                        .filter(|a| !a.rejected_for_roles(peer))
                        .filter_map(|a| a.answered().map(
                            |g| json!({"sop_class": a.abstract_syntax, "scu": g.scu, "scp": g.scp})
                        ))
                        .collect::<Vec<_>>()
                );
            }
            if batch == 0 && act == Act::ProbeExtended {
                association["extended"] = json!([
                    {"sop_class": uids::CT_IMAGE_STORAGE, "information": "0102"}
                ]);
            }
            if let Some((invoked, performed)) = super::async_answered(act, peer) {
                association["asynchronous_operations"] =
                    json!({"invoked": invoked, "performed": performed});
            }
            if let Some(answered) = super::user_identity_answered(act, peer) {
                association["user_identity"] = json!({"server_response": answered});
            }
            associations.push(association);
        }
        json!({"result": "completed", "echo": {"status": 0}, "associations": associations})
    }

    fn judged(act: Act, peer: PeerKind, report: &serde_json::Value) -> Vec<String> {
        judge_probe(act, peer, &finished(0, &report.to_string(), ""))
    }

    #[test]
    fn judges_dcmkit_probe() {
        // Covers: REQ-TOOL-0007
        for peer in [PeerKind::Dcmtk, PeerKind::Pynetdicom] {
            for act in [
                Act::ProbeStorage,
                Act::ProbeRoles,
                Act::ProbeUserIdentity,
                Act::ProbeUserIgnored,
                Act::ProbeContextsFile,
                Act::ProbeExtended,
                Act::ProbeCommonExtended,
                Act::ProbeAsync,
            ] {
                let report = probe_report(act, peer);
                assert_eq!(judged(act, peer, &report), Vec::<String>::new(), "{act:?}");
                // The exit status, and a report that is none.
                assert_eq!(
                    judge_probe(act, peer, &finished(5, &report.to_string(), "")).len(),
                    1
                );
                assert_eq!(judge_probe(act, peer, &finished(0, "", "oops")).len(), 1);
            }
        }
        let storage = probe_report(Act::ProbeStorage, PeerKind::Dcmtk);
        assert_eq!(storage["associations"].as_array().map(Vec::len), Some(4));

        // Each way the report can be wrong is a problem.
        let mut report = storage.clone();
        report["associations"][0]["max_pdu_length"] = 16384.into();
        assert_eq!(judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).len(), 1);
        let mut report = storage.clone();
        report["associations"][0]["implementation"]["version_name"] = "OTHER".into();
        assert_eq!(judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).len(), 1);
        assert_eq!(
            judged(Act::ProbeStorage, PeerKind::Pynetdicom, &storage).len(),
            4
        );
        let mut report = storage.clone();
        report["associations"][1]["contexts"][3]["result"] = "accepted".into();
        assert!(!judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).is_empty());
        let mut report = storage.clone();
        report["associations"][0]["contexts"][2]["transfer_syntax"] =
            uids::JPEG_BASELINE8_BIT.into();
        assert!(!judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).is_empty());
        let mut report = storage.clone();
        report["associations"][0]["contexts"]
            .as_array_mut()
            .expect("contexts")
            .pop();
        assert!(!judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).is_empty());
        let mut report = storage.clone();
        report["associations"]
            .as_array_mut()
            .expect("associations")
            .pop();
        assert!(!judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).is_empty());
        let mut report = storage.clone();
        report["echo"]["status"] = 0xC000.into();
        assert_eq!(judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).len(), 1);
        let mut report = storage;
        report["associations"][0]["result"] = "rejected".into();
        assert_eq!(judged(Act::ProbeStorage, PeerKind::Dcmtk, &report).len(), 1);

        // Roles: DCMTK accepts the context of a role it refuses, pynetdicom rejects it.
        let roles = probe_report(Act::ProbeRoles, PeerKind::Dcmtk);
        assert_eq!(
            roles["associations"][0]["roles"].as_array().map(Vec::len),
            Some(3)
        );
        assert!(!judged(Act::ProbeRoles, PeerKind::Pynetdicom, &roles).is_empty());
        let mut report = roles;
        report["associations"][0]["roles"][1]["scu"] = true.into();
        assert_eq!(judged(Act::ProbeRoles, PeerKind::Dcmtk, &report).len(), 1);

        // The negotiation items: what the peer answers, and nothing it does not.
        let extended = probe_report(Act::ProbeExtended, PeerKind::Dcmtk);
        let mut report = extended.clone();
        report["associations"][0]["extended"][0]["information"] = "0001".into();
        assert_eq!(
            judged(Act::ProbeExtended, PeerKind::Dcmtk, &report).len(),
            1
        );
        let mut report = extended.clone();
        report["associations"][0]["extended"][0]["information"] = "0102".to_uppercase().into();
        assert!(judged(Act::ProbeExtended, PeerKind::Dcmtk, &report).is_empty());
        let mut report = extended.clone();
        report["associations"][0]["extended"]
            .as_array_mut()
            .expect("extended")
            .push(serde_json::json!({"sop_class": uids::MR_IMAGE_STORAGE, "information": "aabb"}));
        assert_eq!(
            judged(Act::ProbeExtended, PeerKind::Dcmtk, &report).len(),
            1
        );
        let mut report = extended;
        report["associations"][0]
            .as_object_mut()
            .expect("an association")
            .remove("extended");
        assert_eq!(
            judged(Act::ProbeExtended, PeerKind::Dcmtk, &report).len(),
            1
        );
        // An act that proposes none has none in its report.
        let mut report = probe_report(Act::ProbeCommonExtended, PeerKind::Dcmtk);
        report["associations"][0]["extended"] = serde_json::json!([]);
        assert_eq!(
            judged(Act::ProbeCommonExtended, PeerKind::Dcmtk, &report).len(),
            1
        );
        // pynetdicom's window of 1 and 1, and DCMTK's none.
        let window = probe_report(Act::ProbeAsync, PeerKind::Pynetdicom);
        assert_eq!(
            window["associations"][0]["asynchronous_operations"]["invoked"],
            1
        );
        assert_eq!(
            judged(Act::ProbeAsync, PeerKind::Dcmtk, &window).len(),
            2,
            "a window DCMTK does not answer (and its implementation)"
        );
        let mut report = window.clone();
        report["associations"][0]["asynchronous_operations"]["performed"] = 2.into();
        assert_eq!(
            judged(Act::ProbeAsync, PeerKind::Pynetdicom, &report).len(),
            1
        );
        let mut report = window;
        report["associations"][0]
            .as_object_mut()
            .expect("an association")
            .remove("asynchronous_operations");
        assert_eq!(
            judged(Act::ProbeAsync, PeerKind::Pynetdicom, &report).len(),
            1
        );

        // The contexts of the file, in their order, none lost to the comment or blank lines.
        let file = probe_report(Act::ProbeContextsFile, PeerKind::Dcmtk);
        assert_eq!(
            file["associations"][0]["contexts"].as_array().map(Vec::len),
            Some(5)
        );
        let mut report = file.clone();
        report["associations"][0]["contexts"]
            .as_array_mut()
            .expect("contexts")
            .swap(1, 2);
        assert!(!judged(Act::ProbeContextsFile, PeerKind::Dcmtk, &report).is_empty());
        let mut report = file;
        report["associations"][0]["contexts"][2]["transfer_syntaxes"] =
            serde_json::json!([uids::IMPLICIT_VR_LITTLE_ENDIAN]);
        assert!(!judged(Act::ProbeContextsFile, PeerKind::Dcmtk, &report).is_empty());

        // User identity: pynetdicom's positive response, and nobody else's.
        let identity = probe_report(Act::ProbeUserIdentity, PeerKind::Pynetdicom);
        assert_eq!(
            identity["associations"][0]["user_identity"]["server_response"],
            true
        );
        let mut as_dcmtk = identity;
        as_dcmtk["associations"][0]["implementation"]["version_name"] = "OFFIS_DCMTK_370".into();
        assert_eq!(
            judged(Act::ProbeUserIdentity, PeerKind::Dcmtk, &as_dcmtk).len(),
            1
        );
    }

    #[test]
    fn judges_what_a_probe_scp_saw() {
        let stderr = |text: &str| Logs {
            stdout: String::new(),
            stderr: text.to_owned(),
        };
        let dcmtk = Dcmtk {
            echoscu: String::new(),
            storescp: String::new(),
            dcmrecv: String::new(),
        };
        // The readiness probe's connection, then the one association of dcmkit probe.
        let roles = stderr(
            "I: Association Received\nI: Association Received\nI: BEGIN A-ASSOCIATE-RQ\n\
             I:     Proposed SCP/SCU Role: Default\nI:     Proposed SCP/SCU Role: SCP/SCU\n\
             I:     Proposed SCP/SCU Role: SCP/SCU\nI:     Proposed SCP/SCU Role: SCU\n\
             I:     Proposed SCP/SCU Role: SCP\nI: END A-ASSOCIATE-RQ\n\
             I: Association Acknowledged (Max Send PDV: 131060)\n\
             I:     Proposed SCP/SCU Role: SCP\nI: Association Release\n",
        );
        assert!(dcmtk.scp_settled(&roles, 1));
        assert!(!dcmtk.scp_settled(&roles, 2));
        assert!(dcmtk.judge_probe_scp(Act::ProbeRoles, 1, &roles).is_empty());
        assert_eq!(dcmtk.judge_probe_scp(Act::ProbeRoles, 2, &roles).len(), 3);
        let wrong = stderr(&roles.stderr.replace(
            "SCP/SCU\nI:     Proposed SCP/SCU Role: SCU",
            "SCU\nI:     Proposed SCP/SCU Role: SCU",
        ));
        assert_eq!(dcmtk.judge_probe_scp(Act::ProbeRoles, 1, &wrong).len(), 1);
        assert_eq!(
            dcmtk
                .judge_probe_scp(Act::ProbeUserIgnored, 1, &roles)
                .len(),
            3
        );

        // The contexts of a file, and the extended negotiation of a request and its answer.
        let context = |id: u32, syntax: &str, syntaxes: &[&str]| {
            let mut text = format!(
                "I:   Context ID:        {id} (Proposed)\nI:     Abstract Syntax: {syntax}\n\
                 I:     Proposed SCP/SCU Role: Default\nI:     Proposed Transfer Syntax(es):\n"
            );
            for syntax in syntaxes {
                text.push_str(&format!("I:       {syntax}\n"));
            }
            text
        };
        let (implicit, explicit) = ("=LittleEndianImplicit", "=LittleEndianExplicit");
        let both = [implicit, explicit];
        let mut dump = String::from(
            "I: Association Received\nI: Association Received\nI: BEGIN A-ASSOCIATE-RQ\n\
             I: Presentation Contexts:\n",
        );
        dump += &context(1, "=VerificationSOPClass", &both);
        dump += &context(3, "=CTImageStorage", &both);
        dump += &context(5, "=MRImageStorage", &[explicit]);
        dump += &context(7, "1.2.3.4.5", &both);
        dump += &context(9, "=CTImageStorage", &["=JPEGBaseline"]);
        let file = stderr(&format!(
            "{dump}I: Requested Extended Negotiation: none\nI: END A-ASSOCIATE-RQ\n\
             I: Association Release\n"
        ));
        // The counts of associations are not what is looked at here.
        let about = |act, log: &Logs, what: &str| -> usize {
            dcmtk
                .judge_probe_scp(act, 1, log)
                .iter()
                .filter(|problem| problem.contains(what))
                .count()
        };
        assert_eq!(about(Act::ProbeContextsFile, &file, "saw the contexts"), 0);
        let swapped = stderr(&file.stderr.replace("1.2.3.4.5", "1.2.3.4.6").replace(
            "I:     Abstract Syntax: =MRImageStorage",
            "I:     Abstract Syntax: =CTImageStorage",
        ));
        assert_eq!(
            about(Act::ProbeContextsFile, &swapped, "saw the contexts"),
            1
        );
        assert_eq!(about(Act::ProbeRoles, &file, "saw the contexts"), 0);
        let acknowledged = |extended: &str| {
            stderr(&format!(
                "I: Association Received\nI: Association Received\nI: BEGIN A-ASSOCIATE-RQ\n\
                 I: Requested Extended Negotiation:\nI:   =CTImageStorage \
                 (1.2.840.10008.5.1.4.1.1.2)\nI:     [0x00, 0x01]\nI:   =MRImageStorage \
                 (1.2.840.10008.5.1.4.1.1.4)\nI:     [0xaa, 0xbb]\n\
                 I: Accepted Extended Negotiation:  none\nI: END A-ASSOCIATE-RQ\n\
                 I: Association Acknowledged (Max Send PDV: 131060)\n\
                 I: Requested Extended Negotiation:\nI:   =CTImageStorage \
                 (1.2.840.10008.5.1.4.1.1.2)\nI:     [0x00, 0x01]\n\
                 I: Accepted Extended Negotiation:{extended}\nI: Requested User Identity \
                 Negotiation: none\nI: Association Release\n"
            ))
        };
        let answered = acknowledged(&format!(
            "\nI:   =CTImageStorage ({})\nI:     [0x01, 0x02]",
            uids::CT_IMAGE_STORAGE
        ));
        assert_eq!(
            about(Act::ProbeExtended, &answered, "Extended Negotiation"),
            0
        );
        let unanswered = acknowledged("  none");
        assert_eq!(
            about(Act::ProbeExtended, &unanswered, "Extended Negotiation"),
            1
        );
        let unproposed = stderr(&answered.stderr.replace("[0xaa, 0xbb]", "[0xaa, 0xbc]"));
        assert_eq!(
            about(Act::ProbeExtended, &unproposed, "Extended Negotiation"),
            1
        );

        let pynetdicom = Pynetdicom {
            python: String::new(),
            script: "net_peer.py".into(),
        };
        let events = |lines: &[&str]| Logs {
            stdout: lines.join("\n") + "\n",
            stderr: String::new(),
        };
        let requested = format!(
            r#"{{"event": "requested", "called_ae": "X", "calling_ae": "Y", "roles": {{"{}": [true, true], "{}": [true, true], "{}": [true, false], "{}": [false, true]}}}}"#,
            uids::CT_IMAGE_STORAGE,
            uids::MR_IMAGE_STORAGE,
            uids::ULTRASOUND_IMAGE_STORAGE,
            uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE,
        );
        let requested = requested.as_str();
        let identity =
            r#"{"event": "user_identity", "user_id_type": 5, "positive_response_requested": true}"#;
        let accepted = r#"{"event": "accepted"}"#;
        let released = r#"{"event": "released"}"#;
        let log = events(&[requested, identity, accepted, released]);
        assert!(pynetdicom.scp_settled(&log, 1));
        assert!(!pynetdicom.scp_settled(&log, 2));
        for act in [Act::ProbeRoles, Act::ProbeUserIdentity] {
            assert!(
                pynetdicom.judge_probe_scp(act, 1, &log).is_empty(),
                "{act:?}"
            );
        }
        assert_eq!(
            pynetdicom.judge_probe_scp(Act::ProbeRoles, 2, &log).len(),
            3
        );
        // No role, no identity seen.
        let bare = events(&[r#"{"event": "requested", "roles": {}}"#, accepted, released]);
        assert_eq!(
            pynetdicom.judge_probe_scp(Act::ProbeRoles, 1, &bare).len(),
            1
        );
        assert_eq!(
            pynetdicom
                .judge_probe_scp(Act::ProbeUserIdentity, 1, &bare)
                .len(),
            1
        );
        let aborted = events(&[requested, accepted, r#"{"event": "aborted"}"#]);
        assert_eq!(
            pynetdicom
                .judge_probe_scp(Act::ProbeStorage, 1, &aborted)
                .len(),
            2
        );

        // The handlers of the negotiation items.
        let (ct, mr) = (uids::CT_IMAGE_STORAGE, uids::MR_IMAGE_STORAGE);
        let extended =
            format!(r#"{{"event": "extended", "app_info": {{"{ct}": "0001", "{mr}": "aabb"}}}}"#);
        let log = events(&[requested, &extended, accepted, released]);
        assert!(
            pynetdicom
                .judge_probe_scp(Act::ProbeExtended, 1, &log)
                .is_empty()
        );
        let wrong = events(&[
            requested,
            &extended.replace("aabb", "aabc"),
            accepted,
            released,
        ]);
        assert_eq!(
            pynetdicom
                .judge_probe_scp(Act::ProbeExtended, 1, &wrong)
                .len(),
            1
        );
        let none = events(&[requested, accepted, released]);
        for act in [
            Act::ProbeExtended,
            Act::ProbeAsync,
            Act::ProbeCommonExtended,
        ] {
            assert_eq!(
                pynetdicom.judge_probe_scp(act, 1, &none).len(),
                1,
                "{act:?}"
            );
        }
        let window = r#"{"event": "async_ops", "invoked": 4, "performed": 2}"#;
        let log = events(&[requested, window, accepted, released]);
        assert!(
            pynetdicom
                .judge_probe_scp(Act::ProbeAsync, 1, &log)
                .is_empty()
        );
        let log = events(&[requested, &window.replace("4", "5"), accepted, released]);
        assert_eq!(
            pynetdicom.judge_probe_scp(Act::ProbeAsync, 1, &log).len(),
            1
        );
        let common = format!(
            r#"{{"event": "common_extended", "items": {{"{ct}": {{"service_class": "{}", "related": ["{mr}", "{}"]}}, "{mr}": {{"service_class": "{}", "related": []}}}}}}"#,
            uids::STORAGE,
            uids::ULTRASOUND_IMAGE_STORAGE,
            uids::STORAGE,
        );
        let log = events(&[requested, &common, accepted, released]);
        assert!(
            pynetdicom
                .judge_probe_scp(Act::ProbeCommonExtended, 1, &log)
                .is_empty()
        );
        let log = events(&[requested, &common.replace(mr, ct), accepted, released]);
        assert_eq!(
            pynetdicom
                .judge_probe_scp(Act::ProbeCommonExtended, 1, &log)
                .len(),
            1
        );

        // The contexts of the file, as the request event lists them.
        let listed = |contexts: &str| {
            events(&[
                &format!(r#"{{"event": "requested", "contexts": {contexts}}}"#),
                accepted,
                released,
            ])
        };
        let (implicit, explicit) = (
            uids::IMPLICIT_VR_LITTLE_ENDIAN,
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        let contexts = format!(
            r#"[["{}", ["{implicit}", "{explicit}"]], ["{ct}", ["{implicit}", "{explicit}"]], ["{mr}", ["{explicit}"]], ["1.2.3.4.5", ["{implicit}", "{explicit}"]], ["{ct}", ["{}"]]]"#,
            uids::VERIFICATION,
            uids::JPEG_BASELINE8_BIT
        );
        assert!(
            pynetdicom
                .judge_probe_scp(Act::ProbeContextsFile, 1, &listed(&contexts))
                .is_empty()
        );
        let fewer = contexts.replace(r#", ["1.2.3.4.5", ["#, r#", ["1.2.3.4.6", ["#);
        assert_eq!(
            pynetdicom
                .judge_probe_scp(Act::ProbeContextsFile, 1, &listed(&fewer))
                .len(),
            1
        );
    }

    /// The report of `dcmkit probe --storage --each-transfer-syntax` of a peer that rejects every
    /// request, or aborts the first association, in three associations.
    fn failed_probe_report(act: Act) -> serde_json::Value {
        use serde_json::json;
        let contexts = |n: usize, result: &str| -> Vec<serde_json::Value> {
            (0..n)
                .map(|i| json!({"id": 2 * i + 1, "abstract_syntax": "1.2.3", "result": result}))
                .collect()
        };
        let Expect::Rejected(reason) = act.expect() else {
            let mut first = json!({
                "result": "aborted",
                "abort": {"source": "service-user"},
                "message": "C-ECHO: the peer aborted",
                "implementation": {"class_uid": "1.2"},
                "max_pdu_length": 16382,
            });
            first["contexts"] = contexts(128, "accepted").into();
            return json!({
                "result": "aborted",
                "echo": {"result": "failed", "message": "aborted"},
                "associations": [
                    first,
                    {"result": "not-tried", "contexts": contexts(128, "not-negotiated")},
                    {"result": "not-tried", "contexts": contexts(10, "not-negotiated")},
                ],
            });
        };
        let rejected = |n| {
            json!({
                "result": "rejected",
                "rejection": {
                    "result": "rejected-permanent",
                    "source": "service-user",
                    "reason": reason,
                },
                "contexts": contexts(n, "not-negotiated"),
            })
        };
        json!({
            "result": "completed",
            "echo": {"result": "not-accepted"},
            "associations": [rejected(128), rejected(128), rejected(10)],
        })
    }

    #[test]
    fn judges_dcmkit_probe_against_a_peer_that_rejects_or_aborts() {
        // Covers: REQ-TOOL-0007
        for act in [
            Act::ProbeRefused,
            Act::ProbeWrongCalledAe,
            Act::ProbeAborted,
        ] {
            let report = failed_probe_report(act);
            let code = if act == Act::ProbeAborted { 4 } else { 0 };
            let judge = |code, report: &serde_json::Value, stderr: &str| {
                judge_probe(
                    act,
                    PeerKind::Dcmtk,
                    &finished(code, &report.to_string(), stderr),
                )
            };
            assert_eq!(judge(code, &report, ""), Vec::<String>::new(), "{act:?}");
            // The exit status, anything on stderr, and a report that is none.
            assert_eq!(judge(code ^ 4, &report, "").len(), 1, "{act:?}");
            assert_eq!(judge(code, &report, "oops").len(), 1, "{act:?}");
            assert_eq!(
                judge_probe(act, PeerKind::Dcmtk, &finished(code, "", "")).len(),
                1
            );
            // A single association, and a result that is not the one of the act.
            let mut few = report.clone();
            few["associations"]
                .as_array_mut()
                .expect("associations")
                .truncate(1);
            few["associations"][0]["contexts"] = report["associations"][2]["contexts"].clone();
            assert!(!judge(code, &few, "").is_empty(), "{act:?}");
            let mut stopped = report.clone();
            stopped["associations"][1]["result"] = "accepted".into();
            assert!(!judge(code, &stopped, "").is_empty(), "{act:?}");
            // A message of an association that was not tried.
            let mut tried = report.clone();
            tried["associations"][2]["message"] = "failed".into();
            assert_eq!(
                judge(code, &tried, "").len(),
                usize::from(act == Act::ProbeAborted),
                "{act:?}"
            );
        }
        // After a rejection the next association is still tried; after an abort it is not.
        let mut report = failed_probe_report(Act::ProbeRefused);
        report["associations"][1]["result"] = "not-tried".into();
        assert!(!judged_failed(Act::ProbeRefused, 0, &report).is_empty());
        let mut report = failed_probe_report(Act::ProbeAborted);
        report["associations"][1]["result"] = "rejected".into();
        assert!(!judged_failed(Act::ProbeAborted, 4, &report).is_empty());
        // The rejection's reason is the act's.
        let mut report = failed_probe_report(Act::ProbeRefused);
        report["associations"][0]["rejection"]["reason"] = "called-AE-title-not-recognized".into();
        assert_eq!(judged_failed(Act::ProbeRefused, 0, &report).len(), 1);
        // The echo of a rejected probe is not accepted, of an aborted one failed.
        let mut report = failed_probe_report(Act::ProbeRefused);
        report["echo"] = serde_json::json!({"status": 0});
        assert_eq!(judged_failed(Act::ProbeRefused, 0, &report).len(), 1);
    }

    fn judged_failed(act: Act, code: i32, report: &serde_json::Value) -> Vec<String> {
        judge_probe(
            act,
            PeerKind::Dcmtk,
            &finished(code, &report.to_string(), ""),
        )
    }

    #[test]
    fn judges_what_a_rejecting_or_aborting_probe_scp_saw() {
        let dcmtk = Dcmtk {
            echoscu: String::new(),
            storescp: String::new(),
            dcmrecv: String::new(),
        };
        let log = |text: &str| Logs {
            stdout: String::new(),
            stderr: text.to_owned(),
        };
        let refused = log(
            "I: Association Received\nI: Association Received\nI: Refusing Association\n\
             I: Association Received\nI: Refusing Association\n",
        );
        assert!(dcmtk.scp_settled(&refused, 2));
        assert!(
            dcmtk
                .judge_probe_scp(Act::ProbeRefused, 2, &refused)
                .is_empty()
        );
        assert_eq!(
            dcmtk.judge_probe_scp(Act::ProbeRefused, 3, &refused).len(),
            2
        );
        let acknowledged = log(
            "I: Association Received\nI: Association Received\nI: Association Acknowledged\n\
             I: Association Release\n",
        );
        assert_eq!(
            dcmtk
                .judge_probe_scp(Act::ProbeRefused, 1, &acknowledged)
                .len(),
            3
        );
        // The called AE title is named in the reason.
        let wrong = log("I: Association Received\nI: Association Received\n\
             I: Refusing Association (called AE title not recognized)\n");
        assert!(
            dcmtk
                .judge_probe_scp(Act::ProbeWrongCalledAe, 1, &wrong)
                .is_empty()
        );
        assert_eq!(
            dcmtk
                .judge_probe_scp(Act::ProbeWrongCalledAe, 1, &refused)
                .len(),
            2
        );

        let pynetdicom = Pynetdicom {
            python: String::new(),
            script: "net_peer.py".into(),
        };
        let events = |lines: &[&str]| Logs {
            stdout: lines.join("\n"),
            stderr: String::new(),
        };
        let rejected = r#"{"event": "rejected", "result": "rejected-permanent", "source": "service-user", "reason": "called-AE-title-not-recognized"}"#;
        let log = events(&[rejected, rejected]);
        assert!(
            pynetdicom
                .judge_probe_scp(Act::ProbeWrongCalledAe, 2, &log)
                .is_empty()
        );
        assert_eq!(
            pynetdicom
                .judge_probe_scp(Act::ProbeWrongCalledAe, 3, &log)
                .len(),
            1
        );
        assert_eq!(
            pynetdicom.judge_probe_scp(Act::ProbeRefused, 2, &log).len(),
            2
        );
        let aborted = events(&[
            r#"{"event": "requested"}"#,
            r#"{"event": "accepted"}"#,
            r#"{"event": "echo"}"#,
            r#"{"event": "aborted"}"#,
        ]);
        assert!(pynetdicom.scp_settled(&aborted, 1));
        assert!(
            pynetdicom
                .judge_probe_scp(Act::ProbeAborted, 1, &aborted)
                .is_empty()
        );
        // A second association, which dcmkit probe must not try after an abort.
        let more = events(&[
            r#"{"event": "requested"}"#,
            r#"{"event": "accepted"}"#,
            r#"{"event": "echo"}"#,
            r#"{"event": "aborted"}"#,
            r#"{"event": "requested"}"#,
        ]);
        assert_eq!(
            pynetdicom
                .judge_probe_scp(Act::ProbeAborted, 1, &more)
                .len(),
            1
        );
    }

    #[test]
    fn writes_the_configuration_of_a_dcmtk_probe_scp() {
        let text = dcmtk_config(&probe_accepts(Act::ProbeRoles)).expect("a configuration");
        let (verification, ct, mr, us) = (
            uids::VERIFICATION,
            uids::CT_IMAGE_STORAGE,
            uids::MR_IMAGE_STORAGE,
            uids::ULTRASOUND_IMAGE_STORAGE,
        );
        for wanted in [
            format!("PresentationContext1 = {verification}\\Uncompressed"),
            format!("PresentationContext2 = {ct}\\Uncompressed"),
            format!("Role1 = {ct}\\BOTH"),
            format!("Role2 = {mr}\\SCP"),
            format!("Role3 = {us}\\SCP"),
            "SCPSCURoleSelection = Roles".to_owned(),
        ] {
            assert!(text.contains(&wanted), "{wanted:?} in {text}");
        }
        // The role of the SOP Class that has none configured is not there, nor is a role
        // section where no role is configured.
        assert!(!text.contains("Role4"), "{text}");
        let storage = dcmtk_config(&probe_accepts(Act::ProbeStorage)).expect("a configuration");
        assert!(!storage.contains("SCPSCURoleSelection"), "{storage}");
        assert!(!storage.contains("ExtendedNegotiation"), "{storage}");
        // The information answered, for the SOP Class that has some, in the profile too.
        let extended = dcmtk_config(&probe_accepts(Act::ProbeExtended)).expect("a configuration");
        for wanted in [
            "[[ExtendedNegotiation]]\n[Extended]\n".to_owned(),
            format!("ExtendedNegotiation1 = {}\\0102\n", uids::CT_IMAGE_STORAGE),
            "ExtendedNegotiation = Extended\n".to_owned(),
        ] {
            assert!(extended.contains(&wanted), "{wanted:?} in {extended}");
        }
        assert!(!extended.contains("ExtendedNegotiation2"), "{extended}");
        let none = [super::Accept::role(
            uids::CT_IMAGE_STORAGE,
            "both",
            false,
            false,
        )];
        assert!(dcmtk_config(&none).is_err());
    }

    #[test]
    fn proposes_what_the_peer_is_configured_for() {
        let dir =
            std::env::temp_dir().join(format!("corpus-harness-net-args-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let args = |act| probe_args(act, &dir).expect("arguments");
        let storage = args(Act::ProbeStorage);
        assert!(storage.contains(&"--each-transfer-syntax".to_owned()));
        assert!(storage.contains(&"--storage".to_owned()));
        let roles = args(Act::ProbeRoles);
        assert_eq!(roles.iter().filter(|a| *a == "--context").count(), 4);
        assert!(roles.contains(&format!("{}:scu", uids::ULTRASOUND_IMAGE_STORAGE)));
        assert!(roles.contains(&format!("{}:scp", uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE)));
        assert!(args(Act::ProbeUserIdentity).contains(&"--jwt-file".to_owned()));
        assert!(args(Act::ProbeUserIgnored).contains(&"--passcode-file".to_owned()));
        assert!(dir.join("identity.jwt").is_file() && dir.join("passcode.txt").is_file());
        assert!(args(Act::Echo).is_empty());
        let extended = args(Act::ProbeExtended);
        assert_eq!(extended.iter().filter(|a| *a == "--context").count(), 2);
        assert!(extended.contains(&format!("{}:0001", uids::CT_IMAGE_STORAGE)));
        assert!(extended.contains(&format!("{}:aabb", uids::MR_IMAGE_STORAGE)));
        assert!(!extended.contains(&"--common-extended".to_owned()));
        let common = args(Act::ProbeCommonExtended);
        assert!(common.contains(&format!(
            "{}:{}:{},{}",
            uids::CT_IMAGE_STORAGE,
            uids::STORAGE,
            uids::MR_IMAGE_STORAGE,
            uids::ULTRASOUND_IMAGE_STORAGE
        )));
        assert!(common.contains(&format!("{}:{}", uids::MR_IMAGE_STORAGE, uids::STORAGE)));
        assert_eq!(args(Act::ProbeAsync), ["--async", "4:2"]);
        // The file: a comment, a blank line and an indented comment skipped, four contexts.
        assert_eq!(
            args(Act::ProbeContextsFile),
            ["--contexts-file", "contexts.txt"]
        );
        let file = std::fs::read_to_string(dir.join("contexts.txt")).expect("the file");
        assert_eq!(
            file.lines().filter(|l| l.trim().starts_with('#')).count(),
            2
        );
        assert_eq!(file.lines().filter(|l| l.trim().is_empty()).count(), 2);
        assert_eq!(
            file.lines()
                .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
                .count(),
            4,
            "{file}"
        );
        assert!(file.contains(":JPEGBaseline8Bit"), "{file}");
        let _ = std::fs::remove_dir_all(&dir);

        // What the role of each SOP Class comes to, proposed and granted.
        let answered: Vec<_> = probe_accepts(Act::ProbeRoles)
            .iter()
            .map(|a| a.answered().map(|g| (g.scu, g.scp)))
            .collect();
        assert_eq!(
            answered,
            [
                Some((true, true)),
                Some((false, true)),
                Some((false, false)),
                None
            ]
        );
    }

    /// The variable that makes [`a_hanging_process`] hang, when this test binary runs it alone.
    const HANG: &str = "CORPUS_HARNESS_NET_HANG";

    /// Hangs for a minute when [`HANG`] is set, as a peer that does not answer; passes at once
    /// otherwise.
    #[test]
    fn a_hanging_process() {
        if std::env::var_os(HANG).is_some() {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    /// A peer whose SCP exits at once: this test binary, asked for a test it does not have.
    struct Exiting;

    impl Peer for Exiting {
        fn kind(&self) -> PeerKind {
            PeerKind::Dcmtk
        }

        fn scp(&self, _: Act, port: u16, _: &Path) -> Result<Scp, String> {
            let mut command = Command::new(std::env::current_exe().expect("this test binary"));
            command.args(["--exact", "no::such::test", "--no-such-option"]);
            Ok(Scp {
                program: Program {
                    name: "exiting",
                    command,
                },
                ae_title: "EXITING",
                port: Some(port),
            })
        }

        fn scu(&self, _: Act, _: u16, _: &str) -> Result<Program, String> {
            Err("no SCU".to_owned())
        }

        fn scp_settled(&self, _: &Logs, _: usize) -> bool {
            true
        }

        fn judge_scp(&self, _: Expect, _: &Logs) -> Vec<String> {
            Vec::new()
        }

        fn judge_scu(&self, _: Expect, _: &Finished) -> Vec<String> {
            Vec::new()
        }

        fn judge_probe_scp(&self, _: Act, _: usize, _: &Logs) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn an_scp_that_exits_before_it_listens_is_tried_on_other_ports() {
        let dir =
            std::env::temp_dir().join(format!("corpus-harness-net-scp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let mut record = String::new();
        let outcome = start_scp(Act::Echo, &Exiting, &dir, &mut record);
        assert!(
            outcome.is_err_and(|e| e.contains("before it listened")),
            "{record}"
        );
        assert_eq!(
            record.matches("exiting: ").count(),
            SCP_ATTEMPTS,
            "{record}"
        );
        assert_eq!(
            record.matches("again on another port").count(),
            SCP_ATTEMPTS - 1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_process_that_hangs_is_killed_at_its_timeout() {
        let dir = std::env::temp_dir().join(format!("corpus-harness-net-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let mut command = Command::new(std::env::current_exe().expect("this test binary"));
        command
            .args(["--exact", "net::tests::a_hanging_process", "--nocapture"])
            .env(HANG, "1");
        let mut record = String::new();
        let program = Program {
            name: "hanging",
            command,
        };
        let running = Running::start(program, &dir, &mut record).expect("starts");
        let started = Instant::now();
        let outcome = running.finish(Duration::from_secs(1));
        assert!(outcome.is_err_and(|e| e.contains("killed")));
        assert!(started.elapsed() < Duration::from_secs(30));
        assert!(record.starts_with("hanging: "), "{record}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
