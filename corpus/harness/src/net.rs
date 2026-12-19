//! Network interoperability (`cargo xtask corpus net`, #5): the `dcmkit` binary's `echo`, `listen`
//! and `probe` against other toolkits, each side its own process.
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
//!   [`Act::ProbeUserIgnored`];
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
//! Adding a case (a service of #550, another peer) is a row of [`CASES`], an [`Act`] where the
//! behavior is new, and the commands of each [`Peer`] that can produce it.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use dcmkit_dictionary::uids;
use serde_json::{Value, json};

use crate::interop;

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
    /// DCMTK: `echoscu` and `storescp`.
    Dcmtk,
    /// pynetdicom, through `net_peer.py`.
    Pynetdicom,
}

impl PeerKind {
    /// The peer's name in case names.
    fn slug(self) -> &'static str {
        match self {
            Self::Dcmtk => "dcmtk",
            Self::Pynetdicom => "pynetdicom",
        }
    }

    /// The start of the Implementation Version Name the peer announces (PS3.7 Annex D.3.3.2).
    fn version_prefix(self) -> &'static str {
        match self {
            Self::Dcmtk => "OFFIS_DCMTK",
            Self::Pynetdicom => "PYNETDICOM",
        }
    }

    /// The peer's name in messages.
    fn name(self) -> &'static str {
        match self {
            Self::Dcmtk => "DCMTK",
            Self::Pynetdicom => "pynetdicom",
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
        }
    }

    /// What both sides must see; for a probe, that it completed (what else, [`judge_probe`]).
    fn expect(self) -> Expect {
        match self {
            Self::Echo => Expect::Success,
            Self::ProbeStorage
            | Self::ProbeRoles
            | Self::ProbeUserIdentity
            | Self::ProbeUserIgnored => Expect::Success,
            Self::Refuse => Expect::Rejected("no-reason-given"),
            Self::WrongCalledAe => Expect::Rejected("called-AE-title-not-recognized"),
            Self::Abort => Expect::Aborted,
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
pub const CASES: [Case; 19] = [
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Echo),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Refuse),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::WrongCalledAe),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Echo),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::WrongCalledAe),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Abort),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeStorage),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeRoles),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::ProbeUserIgnored),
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
];

/// What a peer cannot produce, and why, for the run to say so.
pub const UNSUPPORTED: [(PeerKind, Role, Act, &str); 3] = [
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
}

impl Accept {
    const fn new(abstract_syntax: &'static str) -> Self {
        Self {
            abstract_syntax,
            proposes: None,
            grant: None,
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
            },
        ],
        _ => Vec::new(),
    }
}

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
    let _ = write!(
        text,
        "[[Profiles]]\n[{DCMTK_PROFILE}]\nPresentationContexts = Contexts\n"
    );
    if !roles.is_empty() {
        text.push_str("SCPSCURoleSelection = Roles\n");
    }
    Ok(text)
}

impl Dcmtk {
    /// From the environment: `$DCMTK_ECHOSCU`, `$DCMTK_STORESCP` and `$DCMTK_DCMRECV`, else
    /// beside `$DCMTK_DCMDUMP`, else on the PATH; or why they do not run.
    fn find() -> Result<Self, String> {
        let dcmdump = std::env::var("DCMTK_DCMDUMP").ok();
        let tool = |variable: &str, name: &str| {
            let program = std::env::var(variable).unwrap_or_else(|_| {
                dcmdump.as_deref().map_or_else(
                    || name.to_owned(),
                    |dcmdump| interop::beside_dcmdump(dcmdump, name),
                )
            });
            let program = interop::absolute_program(&program);
            match Command::new(&program).arg("--version").output() {
                Ok(output) if output.status.success() => Ok(program),
                Ok(output) => Err(format!("{program} --version exits with {}", output.status)),
                Err(e) => Err(format!("{program} does not start: {e}")),
            }
        };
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
            Act::Echo | Act::Refuse => {
                let mut command = Command::new(&self.storescp);
                command.args(["--verbose", "--ignore", "--aetitle", STORESCP_AE_TITLE]);
                if act == Act::Refuse {
                    command.arg("--refuse");
                }
                ("storescp", STORESCP_AE_TITLE, command)
            }
            // dcmrecv rejects a request that calls another AE title than its own.
            Act::WrongCalledAe => {
                let mut command = Command::new(&self.dcmrecv);
                command.args(["--verbose", "--aetitle", DCMRECV_AE_TITLE]);
                ("dcmrecv", DCMRECV_AE_TITLE, command)
            }
            Act::Abort | Act::ProbeUserIdentity => {
                return Err(unsupported(self.kind(), Role::Scp, act));
            }
            // The contexts, transfer syntaxes and roles it accepts are those of a configuration
            // file, which the SCP reads from its working directory, the case's.
            Act::ProbeStorage | Act::ProbeRoles | Act::ProbeUserIgnored => {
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
            | Act::ProbeUserIgnored => return Err(unsupported(self.kind(), Role::Scu, act)),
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
            | Act::ProbeUserIgnored => {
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
                }
                command.arg("--max-pdu").arg(PEER_MAX_PDU.to_string());
                if act == Act::ProbeUserIdentity {
                    command.arg("--user-identity-response");
                }
            }
            Act::WrongCalledAe => {
                command.arg("--require-called-ae");
            }
            Act::Abort => {
                command.arg("--abort-on-echo");
            }
            Act::Refuse => return Err(unsupported(self.kind(), Role::Scp, act)),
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
            | Act::ProbeUserIgnored => return Err(unsupported(self.kind(), Role::Scu, act)),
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

/// Runs the cases `filter` selects (those whose name contains it), against the peers found.
/// Fails when a case fails, and, with `require_peers`, when a peer is missing.
pub fn run(root: &Path, setup: &Setup, require_peers: bool, filter: Option<&str>) -> ExitCode {
    // Covers: REQ-SVC-0001, REQ-TOOL-0005
    let cases: Vec<Case> = CASES
        .iter()
        .copied()
        .filter(|case| filter.is_none_or(|filter| case.name().contains(filter)))
        .collect();
    if cases.is_empty() {
        eprintln!("net: no case matches {filter:?}");
        return ExitCode::FAILURE;
    }
    let dcmtk = Dcmtk::find();
    let pynetdicom = Pynetdicom::find(root);
    let peer = |kind: PeerKind| -> Result<&dyn Peer, &String> {
        match kind {
            PeerKind::Dcmtk => dcmtk.as_ref().map(|peer| peer as &dyn Peer),
            PeerKind::Pynetdicom => pynetdicom.as_ref().map(|peer| peer as &dyn Peer),
        }
    };
    println!("net: logs under {}", setup.dir.display());

    let mut failures: Vec<(String, Vec<String>)> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let (mut passed, mut skipped) = (0, 0);
    for kind in [PeerKind::Dcmtk, PeerKind::Pynetdicom] {
        if let Err(why) = peer(kind)
            && cases.iter().any(|case| case.peer == kind)
        {
            let message = format!("{}: {why}", kind.name());
            println!("net: skipping the cases of {message}");
            missing.push(message);
        }
    }
    for case in &cases {
        let name = case.name();
        let Ok(peer) = peer(case.peer) else {
            println!("skip {name}");
            skipped += 1;
            continue;
        };
        let started = Instant::now();
        let problems = run_case(*case, peer, setup);
        let took = started.elapsed().as_secs_f64();
        if problems.is_empty() {
            println!("ok   {name} ({took:.1} s)");
            passed += 1;
        } else {
            println!("FAIL {name} ({took:.1} s)");
            failures.push((name, problems));
        }
    }
    println!("net: what a peer cannot produce, which no case runs:");
    for (peer, role, act, why) in UNSUPPORTED {
        println!(
            "  {} as the {}, {}: {why}",
            peer.name(),
            role.slug().to_uppercase(),
            act.slug()
        );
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

/// Runs one case with `peer`; its problems, none when it passed. Keeps its logs and a record of
/// what ran in its directory.
fn run_case(case: Case, peer: &dyn Peer, setup: &Setup) -> Vec<String> {
    let dir = setup.dir.join(case.name());
    let _ = fs::remove_dir_all(&dir);
    if let Err(e) = fs::create_dir_all(&dir) {
        return vec![format!("cannot create {}: {e}", dir.display())];
    }
    let mut record = format!("case {}\n", case.name());
    let problems = match case.role {
        Role::Scp if case.act.is_probe() => {
            against_scp_probe(case.act, peer, setup, &dir, &mut record)
        }
        Role::Scp => against_scp(case.act, peer, setup, &dir, &mut record),
        Role::Scu => against_scu(case.act, peer, setup, &dir, &mut record),
    }
    .unwrap_or_else(|problem| vec![problem]);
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
    let mut command = Command::new(&setup.dcmkit);
    command.args(["probe", "--format", "json", "--called-ae", ae_title]);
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
    // The peer-side judge is told how many associations the report holds, as a cross-check of
    // what the peer saw. The fallback of 1 is harmless: `judge_probe` has already failed on a
    // report that does not parse.
    let associations = serde_json::from_str::<Value>(finished.logs.stdout.trim())
        .ok()
        .and_then(|report| {
            report
                .get("associations")
                .and_then(Value::as_array)
                .map(Vec::len)
        })
        .unwrap_or(1);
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
    }
    for context in &contexts {
        if let Some(problem) = judge_context(peer, context, &accepts) {
            problems.push(problem);
        }
    }
    if act == Act::ProbeStorage {
        problems.extend(judge_storage(&contexts, associations, &accepts));
    }
    problems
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
        assert!(pynetdicom.scu(Act::Refuse, 1, "X").is_err());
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
