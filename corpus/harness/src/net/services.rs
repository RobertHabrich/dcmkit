//! The storage services against other toolkits (#550): C-STORE, C-FIND, C-MOVE and C-GET, each
//! with `dcmkit` as the SCU and as the SCP, against DCMTK and Orthanc, the exit test of roadmap
//! 0.5.
//!
//! Every [`Case`] of [`CASES`] is named `<peer>-<role>-<act>` as the C-ECHO cases are, the role
//! the peer's:
//! - the peer as the SCP: `dcmkit store`, `find`, `move` and `get` call it. DCMTK's SCPs are
//!   `storescp` and `dcmqrscp`, whose database `dcmqridx` fills with the files of the archive;
//!   Orthanc is filled by its REST API (`POST /instances`). A C-MOVE's destination is
//!   `dcmkit listen --output-dir`, which the peer knows by its AE title.
//! - the peer as the SCU: DCMTK's `storescu`, `findscu`, `movescu` and `getscu`, Orthanc driven by
//!   its REST API (`/modalities/{id}/store`, `query`, `move`, `get`), and pynetdicom's C-GET SCU
//!   (`net_peer.py get`). `dcmkit listen --output-dir` is the Storage SCP, and the example of
//!   `dcmkit-services`, `query_retrieve_scp`, the Query/Retrieve SCP: it serves a directory of
//!   files by C-FIND, C-MOVE and C-GET on the query model's in-memory matcher.
//!
//! The files are corpus files ([`AS_STORED`], [`ARCHIVE`]), read from the corpus cache: a run
//! without them skips these cases, and says so, as it does for a missing peer.
//!
//! Exit criterion 3 of roadmap 0.5, a non-conformant corpus file sent as stored arrives at the
//! receiving SCP with a byte-identical data set, is `dcmtk-scp-store`: `dcmkit store` sends the
//! files of [`AS_STORED`] to `storescp +B`, which writes what it receives as it receives it
//! (`--bit-preserving`), and each data set it writes is compared byte for byte with the one
//! stored. Orthanc writes what it receives through DCMTK's encoder, not as it received it, so the
//! comparison runs against DCMTK's receivers only; `movescu +B` receives the C-MOVE of the example
//! the same way (`dcmtk-scu-move`), so the example's Move SCP is held to the same.
//!
//! What no case runs, and why, is [`LEFT_OUT`], which the run prints.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};
use dcmkit::parser::{ReadOptions, read_file_header_from, read_file_with};
use serde_json::{Value, json};

use super::{
    DCMKIT_TIMEOUT, Finished, LOCALHOST, OUR_AE_TITLE, POLL, PROCESS_TIMEOUT, PeerKind, Program,
    Pynetdicom, READY_TIMEOUT, Role, Running, SCP_ATTEMPTS, SETTLE_TIMEOUT, Setup, Stopped,
    free_port, json_lines, judge_shutdown, stop, str_at, wait_accepting,
};
use crate::{fetch, interop};

/// What happens in a case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// C-STORE (PS3.4 Annex B): the SCU sends files, which the SCP stores.
    Store,
    /// C-FIND (PS3.4 §C.4.1): the studies of the archive, by a STUDY query of the Study Root model.
    Find,
    /// C-MOVE (PS3.4 §C.4.2): the studies of the archive, sent to a Storage SCP the SCP knows.
    Move,
    /// C-GET (PS3.4 §C.4.3): the studies of the archive, sent back on the association of the
    /// request.
    Get,
    /// C-GET from the example SCP with `--as-stored` ([`Conversion::AsStored`]): the instances
    /// stored in a transfer syntax the peer accepted arrive, the others fail (#750).
    ///
    /// [`Conversion::AsStored`]: https://roberthabrich.github.io/dcmkit/api/dcmkit::services/query_retrieve/enum.Conversion.html
    GetAsStored,
}

impl Act {
    fn slug(self) -> &'static str {
        match self {
            Self::Store => "store",
            Self::Find => "find",
            Self::Move => "move",
            Self::Get => "get",
            Self::GetAsStored => "get-as-stored",
        }
    }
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

/// The cases: each service, each role, against DCMTK and Orthanc, and pynetdicom's C-GET SCU
/// against the example (#750).
pub const CASES: [Case; 19] = [
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Store),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Store),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Find),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Find),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Move),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Move),
    Case::new(PeerKind::Dcmtk, Role::Scp, Act::Get),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::Get),
    Case::new(PeerKind::Dcmtk, Role::Scu, Act::GetAsStored),
    Case::new(PeerKind::Orthanc, Role::Scp, Act::Store),
    Case::new(PeerKind::Orthanc, Role::Scu, Act::Store),
    Case::new(PeerKind::Orthanc, Role::Scp, Act::Find),
    Case::new(PeerKind::Orthanc, Role::Scu, Act::Find),
    Case::new(PeerKind::Orthanc, Role::Scp, Act::Move),
    Case::new(PeerKind::Orthanc, Role::Scu, Act::Move),
    Case::new(PeerKind::Orthanc, Role::Scp, Act::Get),
    Case::new(PeerKind::Orthanc, Role::Scu, Act::Get),
    Case::new(PeerKind::Pynetdicom, Role::Scu, Act::Get),
    Case::new(PeerKind::Pynetdicom, Role::Scu, Act::GetAsStored),
];

/// What no case runs, a combination of peer, role and service (or a variant of one), and why.
pub const LEFT_OUT: [(PeerKind, Role, &str, &str); 5] = [
    (
        PeerKind::Pynetdicom,
        Role::Scp,
        "store, find, move, get",
        "pynetdicom is an extra peer, run where #5 runs it (C-ECHO, dcmkit probe); #550 asks for \
         DCMTK and Orthanc",
    ),
    (
        PeerKind::Pynetdicom,
        Role::Scu,
        "store, find, move",
        "as above; its C-GET SCU runs against the example SCP, for #750",
    ),
    (
        PeerKind::Orthanc,
        Role::Scp,
        "store, byte-identical data set",
        "Orthanc writes what it receives through DCMTK's encoder, not as received: the \
         byte-identical check runs against storescp +B (dcmtk-scp-store) and movescu +B \
         (dcmtk-scu-move)",
    ),
    (
        PeerKind::Orthanc,
        Role::Scu,
        "get-as-stored",
        "#750 asks it of getscu and pynetdicom, which run it",
    ),
    (
        PeerKind::Dcmtk,
        Role::Scp,
        "store, the Storage SCP of dcmqrscp",
        "storescp is DCMTK's Storage SCP here, and the one that writes what it receives as \
         received (+B)",
    ),
];

/// A corpus file a case sends or serves, by its manifest id and content hash.
#[derive(Debug, Clone, Copy)]
pub struct CorpusFile {
    pub id: &'static str,
    pub sha256: &'static str,
}

/// The non-conformant corpus files `dcmkit store` sends as stored to `storescp +B`
/// (`dcmtk-scp-store`): an element with an invalid VR, in Explicit VR Little Endian, and a Media
/// Storage SOP Instance UID that differs from the data set's SOP Instance UID (PS3.10 §7.1), in
/// Implicit VR Little Endian. Each is written back conformantly by a reader, so not byte for
/// byte (corpus/manifest.toml): only a data set sent as it is stored arrives byte-identical.
pub const AS_STORED: [CorpusFile; 2] = [
    CorpusFile {
        id: "pydicom/badVR.dcm",
        sha256: "d12583df0cf66146256238b4cada266956a317c0546c7516cb36f56982ce85b2",
    },
    CorpusFile {
        id: "pydicom/rtplan.dcm",
        sha256: "18585dbbd6f7c5d1b7e749d6976d72251802ad89d65bccd31c03006f95aab89b",
    },
];

/// The archive: three small instances of three patients and studies, stored in Explicit VR
/// Little Endian (a CT and a Secondary Capture) and in Implicit VR Little Endian (an MR). The SCP
/// of a C-FIND, C-MOVE and C-GET serves them, and they are what a C-STORE SCU sends.
pub const ARCHIVE: [CorpusFile; 3] = [
    CorpusFile {
        id: "pydicom/CT_small.dcm",
        sha256: "3dd31e5cc835b3f2cdd46c9da1982f59251e78518fefa8163d914631c66437d6",
    },
    CorpusFile {
        id: "pydicom/MR_small_implicit.dcm",
        sha256: "6077442c42a56fc7fcc7db8411a657dded9fc109e6d3275765c4de358292b299",
    },
    CorpusFile {
        id: "pydicom/SC_rgb_small_odd.dcm",
        sha256: "fd4b944846665e82ff27ee9f9bec91a21a2de26005f532e82dffc8e848c3c7a0",
    },
];

/// A corpus file as the cases know it: where it is, and what it holds.
#[derive(Debug, Clone)]
struct Stored {
    id: &'static str,
    path: PathBuf,
    /// The SOP Class, SOP Instance and transfer syntax of its File Meta Information, which a
    /// C-STORE of it carries (REQ-SVC-0007).
    sop_class: String,
    sop_instance: String,
    transfer_syntax: String,
    /// The Study Instance UID (0020,000D) of its data set.
    study: String,
    /// The data set as it is stored: the bytes of the file after its File Meta Information.
    dataset: Vec<u8>,
}

/// The first value of `tag` in `dataset`, its padding trimmed.
fn first_string(dataset: &Dataset<'_>, tag: dcmkit::core::Tag) -> Option<String> {
    let element = dataset.get(tag)?;
    let strings = element.strings().ok()?;
    strings.first().map(|value| value.trim().to_owned())
}

impl Stored {
    /// The file `file` of the corpus cache `dir`, read; or why it cannot be.
    fn read(dir: &Path, file: CorpusFile) -> Result<Self, String> {
        let path = fetch::cached(dir, file.sha256);
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", file.id))?;
        if fetch::sha256_hex(&bytes) != file.sha256 {
            return Err(format!("{}: not the file of the manifest", file.id));
        }
        let header = read_file_header_from(&mut Cursor::new(&bytes), ReadOptions::new())
            .map_err(|e| format!("{}: {e}", file.id))?;
        let meta = header.meta.elements();
        let uid = |tag| first_string(meta, tag).ok_or_else(|| format!("{}: no {tag}", file.id));
        let read = read_file_with(
            &bytes,
            ReadOptions::new().with_stop_before(tags::PIXEL_DATA),
        )
        .map_err(|e| format!("{}: {e}", file.id))?;
        let start = usize::try_from(header.dataset_start).map_err(|e| e.to_string())?;
        Ok(Self {
            id: file.id,
            sop_class: uid(tags::MEDIA_STORAGE_SOP_CLASS_UID)?,
            sop_instance: uid(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)?,
            transfer_syntax: uid(tags::TRANSFER_SYNTAX_UID)?,
            study: first_string(&read.dataset, tags::STUDY_INSTANCE_UID).unwrap_or_default(),
            dataset: bytes.get(start..).unwrap_or_default().to_vec(),
            path,
        })
    }

    /// The name of its copy in a directory: its manifest id, the source's directories dropped.
    fn file_name(&self) -> &str {
        self.id.rsplit('/').next().unwrap_or(self.id)
    }
}

/// The corpus files of the cases.
struct Files {
    as_stored: Vec<Stored>,
    archive: Vec<Stored>,
}

impl Files {
    fn read(dir: &Path) -> Result<Self, String> {
        let read = |files: &[CorpusFile]| {
            files
                .iter()
                .map(|file| Stored::read(dir, *file))
                .collect::<Result<Vec<_>, _>>()
        };
        Ok(Self {
            as_stored: read(&AS_STORED)?,
            archive: read(&ARCHIVE)?,
        })
        .map_err(|e: String| {
            format!(
                "{e} (the corpus cache {}: run `cargo xtask corpus fetch`)",
                dir.display()
            )
        })
    }

    /// The Study Instance UIDs of the archive, each once, in order.
    fn studies(&self) -> Vec<String> {
        let mut studies: Vec<String> = Vec::new();
        for file in &self.archive {
            if !studies.contains(&file.study) {
                studies.push(file.study.clone());
            }
        }
        studies
    }

    /// The value of a Study Instance UID key that selects every study of the archive: List of
    /// UID Matching (PS3.4 §C.2.2.2.2).
    fn study_list(&self) -> String {
        self.studies().join("\\")
    }

    /// The SOP Instance UIDs of the archive.
    fn instances(&self) -> BTreeSet<String> {
        self.archive
            .iter()
            .map(|f| f.sop_instance.clone())
            .collect()
    }

    /// Copies the archive into `dir`, made for it.
    fn copy_archive(&self, dir: &Path) -> Result<Vec<PathBuf>, String> {
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        self.archive
            .iter()
            .map(|file| {
                let to = dir.join(file.file_name());
                fs::copy(&file.path, &to)
                    .map(|_| to)
                    .map_err(|e| format!("cannot copy {}: {e}", file.id))
            })
            .collect()
    }
}

/// DCMTK's tools of the services.
struct DcmtkTools {
    storescp: String,
    storescu: String,
    findscu: String,
    movescu: String,
    getscu: String,
    dcmqrscp: String,
    dcmqridx: String,
}

impl DcmtkTools {
    /// From `$DCMTK_<TOOL>`, else beside `$DCMTK_DCMDUMP`, else on the PATH, as the C-ECHO cases
    /// find theirs; or why one does not run.
    fn find() -> Result<Self, String> {
        let tool = |name: &str| super::dcmtk_tool(&format!("DCMTK_{}", name.to_uppercase()), name);
        Ok(Self {
            storescp: tool("storescp")?,
            storescu: tool("storescu")?,
            findscu: tool("findscu")?,
            movescu: tool("movescu")?,
            getscu: tool("getscu")?,
            dcmqrscp: tool("dcmqrscp")?,
            dcmqridx: tool("dcmqridx")?,
        })
        .map_err(|e: String| {
            format!(
                "{e} (set DCMTK_<TOOL>, or DCMTK_DCMDUMP to the dcmdump beside them, or put them \
                 on the PATH)"
            )
        })
    }
}

/// The Orthanc image the Orthanc cases run, unless `$ORTHANC_IMAGE` names another: the official
/// image of the Orthanc project, `jodogne/orthanc`, version 1.13.1 (2026-11-17), pinned by the
/// digest of its manifest (linux/amd64). Orthanc's core alone, without plugins, about 100 MB to
/// pull, a fourth of `orthancteam/orthanc`, which bundles plugins the cases do not use. Orthanc
/// runs as a process of its own, in its container, so its license (GPLv3) does not reach the
/// library.
pub const ORTHANC_IMAGE: &str =
    "jodogne/orthanc@sha256:4b24b8d5abed194b70cdb87ebdd6cc99367b11009956c06a4465d975e10273c5";

/// How many times `docker pull` is tried.
const PULL_ATTEMPTS: u32 = 3;

/// Orthanc, as a Docker image.
struct Orthanc {
    image: String,
}

impl Orthanc {
    /// The image, pulled if it is not there; or why Docker cannot run it. Its container shares
    /// the host's network (`--network host`), which Docker runs as such on Linux only: elsewhere,
    /// only with `$ORTHANC_IMAGE` set, for a Docker that does.
    fn find() -> Result<Self, String> {
        let image = match std::env::var("ORTHANC_IMAGE") {
            Ok(image) => image,
            Err(_) if cfg!(target_os = "linux") => ORTHANC_IMAGE.to_owned(),
            Err(_) => {
                return Err(
                    "its container shares the host's network, which Docker runs on \
                            Linux (set ORTHANC_IMAGE to run it here)"
                        .to_owned(),
                );
            }
        };
        let docker = |args: &[&str]| {
            Command::new("docker")
                .args(args)
                .stdin(Stdio::null())
                .output()
                .map_err(|e| format!("docker does not start: {e}"))
        };
        let version = docker(&["version", "--format", "{{.Server.Version}}"])?;
        if !version.status.success() {
            return Err(format!(
                "docker has no engine to run Orthanc ({image}): {}",
                String::from_utf8_lossy(&version.stderr).trim()
            ));
        }
        if !docker(&["image", "inspect", &image])?.status.success() {
            // A registry that fails a moment is tried again, after 2 s, then 4 s.
            let mut attempt = 1;
            loop {
                let pulled = docker(&["pull", "--quiet", &image])?;
                if pulled.status.success() {
                    break;
                }
                if attempt == PULL_ATTEMPTS {
                    return Err(format!(
                        "docker pull {image} fails, {PULL_ATTEMPTS} times: {}",
                        String::from_utf8_lossy(&pulled.stderr).trim()
                    ));
                }
                std::thread::sleep(Duration::from_secs(2 << (attempt - 1)));
                attempt += 1;
            }
        }
        Ok(Self { image })
    }
}

/// The name of the example SCP of `dcmkit-services`.
const EXAMPLE: &str = "query_retrieve_scp";

/// The example SCP: `$DCMKIT_QR_SCP`, else built with Cargo into the target directory and
/// profile of the harness's own executable; or why it cannot be built.
fn example() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("DCMKIT_QR_SCP") {
        return Ok(PathBuf::from(path));
    }
    let exe = std::env::current_exe().map_err(|e| format!("no executable path: {e}"))?;
    let profile_dir = exe
        .parent()
        .ok_or("the harness's executable is in no directory")?;
    let target_dir = profile_dir
        .parent()
        .ok_or("the harness's executable is in no target directory")?;
    let profile = match profile_dir.file_name().and_then(|name| name.to_str()) {
        Some("debug") | None => "dev",
        Some(name) => name,
    };
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let status = Command::new(&cargo)
        .args(["build", "--quiet", "--profile", profile])
        .args(["--package", "dcmkit", "--features", "tokio"])
        .args(["--example", EXAMPLE])
        .arg("--target-dir")
        .arg(target_dir)
        .status()
        .map_err(|e| format!("{cargo} does not start: {e}"))?;
    if !status.success() {
        return Err(format!(
            "cargo build of the example {EXAMPLE} exits with {status}"
        ));
    }
    Ok(profile_dir
        .join("examples")
        .join(format!("{EXAMPLE}{}", std::env::consts::EXE_SUFFIX)))
}

/// What the cases need, each found, or why not.
pub struct Peers<'a> {
    files: Result<Files, String>,
    dcmtk: Result<DcmtkTools, String>,
    orthanc: Result<Orthanc, String>,
    pynetdicom: &'a Result<Pynetdicom, String>,
    example: Result<PathBuf, String>,
}

/// What is not looked for, as no case selected needs it.
fn not_needed<T>() -> Result<T, String> {
    Err("not needed".to_owned())
}

impl<'a> Peers<'a> {
    /// Looks for what `cases` need: the corpus files in the corpus cache `corpus`, the peers, and
    /// the example SCP, built if a peer is its SCU.
    pub fn find(corpus: &Path, pynetdicom: &'a Result<Pynetdicom, String>, cases: &[Case]) -> Self {
        let needs = |peer: PeerKind| cases.iter().any(|case| case.peer == peer);
        Self {
            files: if cases.is_empty() {
                not_needed()
            } else {
                Files::read(corpus)
            },
            dcmtk: if needs(PeerKind::Dcmtk) {
                DcmtkTools::find()
            } else {
                not_needed()
            },
            orthanc: if needs(PeerKind::Orthanc) {
                Orthanc::find()
            } else {
                not_needed()
            },
            pynetdicom,
            example: if cases.iter().any(|case| needs_example(*case)) {
                example()
            } else {
                not_needed()
            },
        }
    }

    /// What `case` needs that is missing, the first of it; `None` when it can run.
    pub fn missing(&self, case: Case) -> Option<String> {
        let peer = match case.peer {
            PeerKind::Dcmtk => self.dcmtk.as_ref().err(),
            PeerKind::Orthanc => self.orthanc.as_ref().err(),
            PeerKind::Pynetdicom => self.pynetdicom.as_ref().err(),
        };
        let example = needs_example(case)
            .then(|| self.example.as_ref().err())
            .flatten();
        [
            self.files
                .as_ref()
                .err()
                .map(|e| format!("corpus files: {e}")),
            peer.map(|e| format!("{}: {e}", case.peer.name())),
            example.map(|e| format!("the example SCP: {e}")),
        ]
        .into_iter()
        .flatten()
        .next()
    }
}

/// Whether `case` runs the example SCP: a peer is the SCU of its C-FIND, C-MOVE or C-GET.
fn needs_example(case: Case) -> bool {
    case.role == Role::Scu && case.act != Act::Store
}

/// Runs `case`, keeping its logs and what ran in `dir` (made and recorded by the caller); its
/// problems, none when it passed.
pub fn run_case(
    case: Case,
    peers: &Peers<'_>,
    setup: &Setup,
    dir: &Path,
    record: &mut String,
) -> Result<Vec<String>, String> {
    // Covers: REQ-SVC-0002, REQ-SVC-0003, REQ-SVC-0004, REQ-SVC-0005, REQ-SVC-0007
    let files = peers.files.as_ref().map_err(String::clone)?;
    let run = Run {
        setup,
        dir,
        files,
        example: peers.example.as_ref().ok(),
    };
    match case.peer {
        PeerKind::Dcmtk => {
            let tools = peers.dcmtk.as_ref().map_err(String::clone)?;
            run.dcmtk(case, tools, record)
        }
        PeerKind::Orthanc => {
            let orthanc = peers.orthanc.as_ref().map_err(String::clone)?;
            run.orthanc(case, orthanc, record)
        }
        PeerKind::Pynetdicom => {
            let pynetdicom = peers.pynetdicom.as_ref().map_err(String::clone)?;
            run.pynetdicom(case, pynetdicom, record)
        }
    }
}

/// The AE title of the example SCP.
const QR_SCP_AE_TITLE: &str = "QRSCP";

/// The AE title of `dcmqrscp`, which names its storage area.
const DCMQRSCP_AE_TITLE: &str = "DCMQRSCP";

/// The AE title of `storescp`, as in the C-ECHO cases.
const STORESCP_AE_TITLE: &str = super::STORESCP_AE_TITLE;

/// The AE title of the DCMTK SCU of a case, as calling AE title and, for `movescu`, as the Move
/// Destination it receives the C-MOVE at.
const DCMTK_SCU_AE_TITLE: &str = "DCMTKSCU";

/// The AE title of Orthanc.
const ORTHANC_AE_TITLE: &str = "ORTHANC";

/// The AE title of pynetdicom's SCU.
const PYNETDICOM_AE_TITLE: &str = super::PYNETDICOM_AE_TITLE;

/// How long Orthanc may take to answer its REST API once its container is started.
const ORTHANC_READY_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a request of Orthanc's REST API may take: a C-MOVE or a C-GET it runs is
/// synchronous, and ends within the timeouts of the processes.
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);

/// The parts of a case that every one of them uses.
struct Run<'a> {
    setup: &'a Setup,
    dir: &'a Path,
    files: &'a Files,
    example: Option<&'a PathBuf>,
}

impl Run<'_> {
    /// A `dcmkit` command, its options for its timeouts and JSON output first.
    fn dcmkit(&self, command: &str, name: &'static str) -> Program {
        let mut program = Command::new(&self.setup.dcmkit);
        program.args([command, "--format", "json"]);
        if command != "listen" {
            program.args(["--connect-timeout", DCMKIT_TIMEOUT]);
        }
        program.args(["--acse-timeout", DCMKIT_TIMEOUT]);
        program.args(["--dimse-timeout", DCMKIT_TIMEOUT]);
        Program {
            name,
            command: program,
        }
    }

    /// Runs `program` to its end, within [`PROCESS_TIMEOUT`].
    fn finish(&self, program: Program, record: &mut String) -> Result<Finished, String> {
        Running::start(program, self.dir, record)?.finish(PROCESS_TIMEOUT)
    }

    /// `dcmkit listen --output-dir <dir>/<name>`, titled `ae_title`, at a port the system
    /// chooses: it, and its port.
    fn listen(
        &self,
        ae_title: &str,
        output: &str,
        record: &mut String,
    ) -> Result<(Running, u16), String> {
        let mut program = self.dcmkit("listen", "dcmkit-listen");
        program
            .command
            .args(["--bind", LOCALHOST, "--ae-title", ae_title]);
        program
            .command
            .arg("--output-dir")
            .arg(self.dir.join(output));
        program.command.arg("0");
        let mut listen = Running::start(program, self.dir, record)?;
        let port = super::listening_port(&listen.first_line(READY_TIMEOUT)?)?;
        Ok((listen, port))
    }

    /// The example SCP, serving a copy of the archive, with `destinations` as Move Destinations,
    /// sending as stored with `as_stored`: it, and its port.
    fn example(
        &self,
        destinations: &[(&str, u16)],
        as_stored: bool,
        record: &mut String,
    ) -> Result<(Running, u16), String> {
        let example = self.example.ok_or("the example SCP is not built")?;
        let archive = self.dir.join("archive");
        self.files.copy_archive(&archive)?;
        let mut command = Command::new(example);
        command.args(["--listen", &format!("{LOCALHOST}:0")]);
        for (ae_title, port) in destinations {
            command
                .arg("--destination")
                .arg(format!("{ae_title}={LOCALHOST}:{port}"));
        }
        if as_stored {
            command.arg("--as-stored");
        }
        command.arg(&archive);
        let mut scp = Running::start(
            Program {
                name: "qr-scp",
                command,
            },
            self.dir,
            record,
        )?;
        let line = scp.first_line(READY_TIMEOUT)?;
        let port = line
            .strip_prefix("listening on ")
            .and_then(|address| address.parse::<std::net::SocketAddr>().ok())
            .map(|address| address.port())
            .ok_or_else(|| format!("the example SCP's first line is {line:?}"))?;
        Ok((scp, port))
    }

    /// The archive's files, as `dcmkit store` and `storescu` take them.
    fn archive_paths(&self) -> Vec<&Path> {
        self.files
            .archive
            .iter()
            .map(|f| f.path.as_path())
            .collect()
    }

    /// Waits until `dcmkit listen` has stored `count` instances and seen the association end,
    /// stops it, and judges its events: every instance of `wanted` stored with Success, from a
    /// peer calling `calling_ae`, into a file of its own.
    fn judge_listen(
        &self,
        mut listen: Running,
        wanted: &BTreeSet<String>,
        calling_ae: &str,
        output: &str,
    ) -> Vec<String> {
        let settled = listen.wait_for(SETTLE_TIMEOUT, |logs| {
            let events = json_lines(&logs.stdout);
            let stored = events
                .iter()
                .filter(|e| str_at(e, "event") == Some("stored"))
                .count();
            stored >= wanted.len()
                && events
                    .iter()
                    .rev()
                    .find(|e| matches!(str_at(e, "event"), Some("opened" | "ended")))
                    .is_some_and(|e| str_at(e, "event") == Some("ended"))
        });
        let mut problems = Vec::new();
        if !settled {
            problems.push(format!(
                "dcmkit listen did not store {} instances and see the association end within {} s",
                wanted.len(),
                SETTLE_TIMEOUT.as_secs()
            ));
        }
        let stopped = stop(&mut listen);
        let logs = listen.logs();
        let events = json_lines(&logs.stdout);
        let stored: BTreeSet<String> = events
            .iter()
            .filter(|e| str_at(e, "event") == Some("stored"))
            .filter(|e| e.get("status").and_then(Value::as_u64) == Some(0))
            .filter_map(|e| str_at(e, "sop_instance").map(str::to_owned))
            .collect();
        if &stored != wanted {
            problems.push(format!(
                "dcmkit listen stored {stored:?} with Success, expected {wanted:?}"
            ));
        }
        for opened in events
            .iter()
            .filter(|e| str_at(e, "event") == Some("opened"))
        {
            if str_at(opened, "calling_ae") != Some(calling_ae) {
                problems.push(format!(
                    "dcmkit listen: {opened}, expected calling_ae {calling_ae}"
                ));
            }
        }
        for uid in wanted {
            let file = self.dir.join(output).join(format!("{uid}.dcm"));
            if !file.is_file() {
                problems.push(format!("dcmkit listen wrote no {}", file.display()));
            }
        }
        match stopped {
            Ok(Stopped::Exited(status)) => problems.extend(judge_shutdown(status, &logs.stdout)),
            Ok(Stopped::Killed) => {}
            Err(problem) => problems.push(problem),
        }
        problems
    }
}

/// The JSON object of `event` a `dcmkit` command printed last, or a problem.
fn last_event(finished: &Finished, command: &str, event: &str) -> Result<Value, String> {
    json_lines(&finished.logs.stdout)
        .into_iter()
        .rev()
        .find(|e| str_at(e, "event") == Some(event))
        .ok_or_else(|| {
            format!(
                "dcmkit {command} printed no {event:?} object: {:?}",
                finished.logs.text().trim()
            )
        })
}

/// What is wrong with how a `dcmkit` command ended: exit status 0, and a summary with `result`
/// `success` and the `fields` given.
fn judge_summary(finished: &Finished, command: &str, fields: &Value) -> (Vec<String>, Value) {
    let mut problems = Vec::new();
    if finished.status.code() != Some(0) {
        problems.push(format!(
            "dcmkit {command} exited with {}, expected exit status 0",
            finished.status
        ));
    }
    let summary = match last_event(finished, command, "summary") {
        Ok(summary) => summary,
        Err(problem) => {
            problems.push(problem);
            return (problems, Value::Null);
        }
    };
    if str_at(&summary, "result") != Some("success") || !super::same_fields(&summary, fields) {
        problems.push(format!(
            "dcmkit {command} reports {summary}, expected success and {fields}"
        ));
    }
    (problems, summary)
}

/// The data set of the Part-10 file at `path`, as it is stored: the bytes after its File Meta
/// Information.
fn stored_dataset(path: &Path) -> Result<Vec<u8>, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let header = read_file_header_from(&mut Cursor::new(&bytes), ReadOptions::new())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let start = usize::try_from(header.dataset_start).map_err(|e| e.to_string())?;
    Ok(bytes.get(start..).unwrap_or_default().to_vec())
}

/// The data set of the Part-10 file at `path`, decoded.
fn decoded(path: &Path) -> Result<Dataset<'static>, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    read_file_with(&bytes, ReadOptions::new())
        .map(|file| file.dataset.into_owned())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether the VR `arrived` of the element `tag` agrees with the VR `original` it was stored with:
/// the same, or not comparable. They are not where the original is UN, which says nothing of the
/// element's VR; nor where `implicit`, the original read in Implicit VR Little Endian, which
/// carries no VR (PS3.5 §A.1), and either what arrived is UN, as a sender that knows no VR of the
/// element converts it (PS3.5 §6.2.2), or the dictionary gives the element more than one VR: the
/// reader chose the first of `US or SS` for Smallest Image Pixel Value (0028,0106), say, where
/// the sender that converted it chose by Pixel Representation.
fn same_vr(tag: dcmkit::core::Tag, arrived: Vr, original: Vr, implicit: bool) -> bool {
    let several = || dcmkit::dictionary::get(tag).is_some_and(|entry| entry.vrs.len() > 1);
    arrived == original || original == Vr::Un || (implicit && (arrived == Vr::Un || several()))
}

/// Whether `arrived` holds the elements of `original`, with their VRs (as [`same_vr`] compares
/// them, `implicit` when `original` was read in Implicit VR Little Endian) and values; the first
/// difference if not. Data Set Trailing Padding (FFFC,FFFC) is not compared, as its value has no
/// significance and a sender may drop it (PS3.10 §7.2).
fn same_values(
    arrived: &Dataset<'_>,
    original: &Dataset<'_>,
    implicit: bool,
) -> Result<(), String> {
    fn elements<'d, 'a>(dataset: &'d Dataset<'a>) -> Vec<&'d DataElement<'a>> {
        dataset
            .iter()
            .filter(|element| element.tag != tags::DATA_SET_TRAILING_PADDING)
            .collect()
    }
    let (a, b) = (elements(arrived), elements(original));
    let tags = |elements: &[&DataElement<'_>]| -> Vec<_> {
        elements.iter().map(|element| element.tag).collect()
    };
    if tags(&a) != tags(&b) {
        return Err(format!(
            "the elements {:?} differ from {:?}",
            tags(&a),
            tags(&b)
        ));
    }
    for (x, y) in a.iter().zip(&b) {
        if !same_vr(x.tag, x.vr, y.vr, implicit) {
            return Err(format!("{} has the VR {}, not {}", x.tag, x.vr, y.vr));
        }
        match (x.items(), y.items()) {
            (Some(x_items), Some(y_items)) => {
                if x_items.len() != y_items.len() {
                    return Err(format!("{} has another number of items", x.tag));
                }
                for (x_item, y_item) in x_items.iter().zip(y_items) {
                    same_values(x_item, y_item, implicit)
                        .map_err(|e| format!("in {}: {e}", x.tag))?;
                }
            }
            _ if x.value_bytes().is_some() && x.value_bytes() == y.value_bytes() => {}
            _ if x.value_bytes().is_none() && x.value == y.value => {}
            _ => return Err(format!("{} has another value", x.tag)),
        }
    }
    Ok(())
}

/// The file of `dir` a DCMTK receiver wrote for the instance `uid`: named `<uid>` (`getscu`) or
/// `<prefix>.<uid>`, the prefix the modality's two letters (`storescp`, `movescu`).
fn received(dir: &Path, uid: &str) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let named = name == uid
                || name.split_once('.').is_some_and(|(prefix, rest)| {
                    rest == uid && prefix.chars().all(|c| c.is_ascii_alphabetic())
                });
            named.then(|| entry.path())
        })
}

/// How the files of `stored` arrived in `dir`, written by a receiver that keeps what it receives
/// (`+B`, or a file of `dcmkit`, pynetdicom): each is there, as found by `find`; with `exact`,
/// with the data set stored, byte for byte, else, for those of another transfer syntax than
/// `same_syntax` says they keep, with the same elements and values once decoded.
fn judge_arrived<'s>(
    who: &str,
    stored: impl IntoIterator<Item = &'s Stored>,
    find: impl Fn(&str) -> Option<PathBuf>,
    exact: impl Fn(&Stored) -> bool,
) -> Vec<String> {
    let mut problems = Vec::new();
    for file in stored {
        let Some(path) = find(&file.sop_instance) else {
            problems.push(format!(
                "{who} wrote no file for {} ({})",
                file.sop_instance, file.id
            ));
            continue;
        };
        if exact(file) {
            match stored_dataset(&path) {
                Ok(dataset) if dataset == file.dataset => {}
                Ok(dataset) => problems.push(format!(
                    "{who}: the data set of {} ({} bytes) is not the one stored in {} ({} bytes)",
                    path.display(),
                    dataset.len(),
                    file.id,
                    file.dataset.len()
                )),
                Err(problem) => problems.push(problem),
            }
        } else {
            match (decoded(&path), decoded(&file.path)) {
                (Ok(arrived), Ok(original)) => {
                    let implicit = file.transfer_syntax == uids::IMPLICIT_VR_LITTLE_ENDIAN;
                    if let Err(difference) = same_values(&arrived, &original, implicit) {
                        problems.push(format!(
                            "{who}: {} does not decode to the elements and values stored in {}: \
                             {difference}",
                            path.display(),
                            file.id
                        ));
                    }
                }
                (Err(problem), _) | (_, Err(problem)) => problems.push(problem),
            }
        }
    }
    problems
}

/// What is wrong with the transfer syntax of the files of `stored` that arrived, as found by
/// `find`: each is in Explicit VR Little Endian. In Implicit VR Little Endian, which carries no
/// VR (PS3.5 §A.1), a comparison by [`same_values`] would hold VRs its reader chose. A file that
/// did not arrive is [`judge_arrived`]'s to report.
fn judge_explicit(
    who: &str,
    stored: &[Stored],
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Vec<String> {
    let syntax = |path: &Path| -> Result<Option<String>, String> {
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let header = read_file_header_from(&mut Cursor::new(&bytes), ReadOptions::new())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(first_string(
            header.meta.elements(),
            tags::TRANSFER_SYNTAX_UID,
        ))
    };
    stored
        .iter()
        .filter_map(|file| Some((file, find(&file.sop_instance)?)))
        .filter_map(|(file, path)| match syntax(&path) {
            Ok(Some(syntax)) if syntax == uids::EXPLICIT_VR_LITTLE_ENDIAN => None,
            Ok(syntax) => Some(format!(
                "{who}: {} ({}) arrived in the transfer syntax {syntax:?}, not Explicit VR Little \
                 Endian",
                path.display(),
                file.id
            )),
            Err(problem) => Some(problem),
        })
        .collect()
}

/// The DCMTK cases.
impl Run<'_> {
    fn dcmtk(
        &self,
        case: Case,
        tools: &DcmtkTools,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        match (case.role, case.act) {
            (Role::Scp, Act::Store) => self.dcmtk_scp_store(tools, record),
            (Role::Scu, Act::Store) => self.dcmtk_scu_store(tools, record),
            (Role::Scp, act) => self.dcmtk_scp_query_retrieve(act, tools, record),
            (Role::Scu, Act::Find) => self.dcmtk_scu_find(tools, record),
            (Role::Scu, Act::Move) => self.dcmtk_scu_move(tools, record),
            (Role::Scu, act) => self.dcmtk_scu_get(act == Act::GetAsStored, tools, record),
        }
    }

    /// Starts a DCMTK SCP on a free port, as `command` with the port last, and waits until it
    /// accepts connections; again on another port if it exits before it listens.
    fn dcmtk_scp(
        &self,
        name: &'static str,
        command: impl Fn() -> Command,
        record: &mut String,
    ) -> Result<(Running, u16), String> {
        let mut attempt = 1;
        loop {
            let port = free_port()?;
            let mut program = command();
            program.arg(port.to_string());
            let mut server = Running::start(
                Program {
                    name,
                    command: program,
                },
                self.dir,
                record,
            )?;
            match wait_accepting(&mut server, port, READY_TIMEOUT) {
                Ok(()) => return Ok((server, port)),
                Err(e)
                    if attempt < SCP_ATTEMPTS && matches!(server.child.try_wait(), Ok(Some(_))) =>
                {
                    let _ = writeln!(record, "attempt {attempt}: {e}; again on another port");
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// `dcmkit store` sends the non-conformant files of [`AS_STORED`] to `storescp +B`, which
    /// writes each data set as it arrives: each is the one stored, byte for byte (roadmap 0.5,
    /// exit criterion 3).
    fn dcmtk_scp_store(
        &self,
        tools: &DcmtkTools,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let output = self.dir.join("received");
        fs::create_dir_all(&output).map_err(|e| format!("cannot create received/: {e}"))?;
        let (mut server, port) = self.dcmtk_scp(
            "storescp",
            || {
                let mut command = Command::new(&tools.storescp);
                command.args([
                    "--verbose",
                    "--bit-preserving",
                    "--aetitle",
                    STORESCP_AE_TITLE,
                ]);
                command.args(["--output-directory", "received"]);
                command
            },
            record,
        )?;
        let mut store = self.dcmkit("store", "dcmkit-store");
        store.command.args(["--called-ae", STORESCP_AE_TITLE]);
        store.command.args([LOCALHOST, &port.to_string()]);
        store
            .command
            .args(self.files.as_stored.iter().map(|f| &f.path));
        let finished = self.finish(store, record)?;
        let count = self.files.as_stored.len();
        let (mut problems, _) =
            judge_summary(&finished, "store", &json!({"counts": stored_counts(count)}));
        problems.extend(judge_store_instances(&finished, &self.files.as_stored));
        if !server.wait_for(SETTLE_TIMEOUT, |logs| {
            logs.text().matches("Received Store Request").count() >= count
                && logs.text().contains("Association Release")
        }) {
            problems.push(format!(
                "storescp did not log {count} stores and the release within {} s",
                SETTLE_TIMEOUT.as_secs()
            ));
        }
        server.kill();
        problems.extend(judge_arrived(
            "storescp +B",
            &self.files.as_stored,
            |uid| received(&output, uid),
            |_| true,
        ));
        Ok(problems)
    }

    /// `storescu` sends the archive to `dcmkit listen --output-dir`.
    fn dcmtk_scu_store(
        &self,
        tools: &DcmtkTools,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let (listen, port) = self.listen(OUR_AE_TITLE, "received", record)?;
        let mut command = Command::new(&tools.storescu);
        command.args([
            "--verbose",
            "--aetitle",
            DCMTK_SCU_AE_TITLE,
            "--call",
            OUR_AE_TITLE,
        ]);
        command.args(dcmtk_timeouts());
        command.args([LOCALHOST, &port.to_string()]);
        command.args(self.archive_paths());
        let finished = self.finish(
            Program {
                name: "storescu",
                command,
            },
            record,
        )?;
        let mut problems = judge_dcmtk_scu("storescu", &finished, &[]);
        let responses = finished
            .logs
            .text()
            .matches("Received Store Response (Success)")
            .count();
        if responses != self.files.archive.len() {
            problems.push(format!(
                "storescu logged {responses} Success responses, expected {}",
                self.files.archive.len()
            ));
        }
        problems.extend(self.judge_listen(
            listen,
            &self.files.instances(),
            DCMTK_SCU_AE_TITLE,
            "received",
        ));
        Ok(problems)
    }

    /// `dcmkit find`, `move` and `get` against `dcmqrscp`, whose database holds the archive;
    /// the destination of the C-MOVE is `dcmkit listen`.
    fn dcmtk_scp_query_retrieve(
        &self,
        act: Act,
        tools: &DcmtkTools,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        // The database: the archive copied into the storage area, and registered there.
        let files = self.files.copy_archive(&self.dir.join("db"))?;
        let mut index = Command::new(&tools.dcmqridx);
        index.args(["--verbose", "db"]);
        index.args(
            files
                .iter()
                .map(|f| Path::new("db").join(f.file_name().unwrap_or_default())),
        );
        let indexed = self.finish(
            Program {
                name: "dcmqridx",
                command: index,
            },
            record,
        )?;
        if !indexed.status.success() {
            return Err(format!("dcmqridx exited with {}", indexed.status));
        }
        let listen = if act == Act::Move {
            Some(self.listen(OUR_AE_TITLE, "received", record)?)
        } else {
            None
        };
        // The port in the file is not the one listened on, which the command line gives.
        let config = format!(
            "NetworkTCPPort  = 104\nMaxPDUSize      = 16384\nMaxAssociations = 16\n\n\
             HostTable BEGIN\ndcmkit = ({OUR_AE_TITLE}, {LOCALHOST}, {})\nHostTable END\n\n\
             VendorTable BEGIN\nVendorTable END\n\n\
             AETable BEGIN\n{DCMQRSCP_AE_TITLE} db R (100, 64mb) ANY\nAETable END\n",
            listen.as_ref().map_or(104, |(_, port)| *port)
        );
        fs::write(self.dir.join("dcmqrscp.cfg"), config)
            .map_err(|e| format!("cannot write dcmqrscp.cfg: {e}"))?;
        let (mut server, port) = self.dcmtk_scp(
            "dcmqrscp",
            || {
                let mut command = Command::new(&tools.dcmqrscp);
                command.args(["--verbose", "--config", "dcmqrscp.cfg"]);
                // One process, which the case stops: where it can fork, it serves each
                // association in a child of its own.
                if cfg!(unix) {
                    command.arg("--single-process");
                }
                command
            },
            record,
        )?;
        let problems = self.dcmkit_query_retrieve(act, DCMQRSCP_AE_TITLE, port, listen, record);
        server.kill();
        problems
    }

    /// `findscu` asks the example SCP for the studies of the archive.
    fn dcmtk_scu_find(
        &self,
        tools: &DcmtkTools,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let (_scp, port) = self.example(&[], false, record)?;
        let output = self.dir.join("responses");
        fs::create_dir_all(&output).map_err(|e| format!("cannot create responses/: {e}"))?;
        let mut command = Command::new(&tools.findscu);
        command.args(["--verbose", "--study", "--aetitle", DCMTK_SCU_AE_TITLE]);
        command.args(["--call", QR_SCP_AE_TITLE]);
        command.args(dcmtk_timeouts());
        command.args([
            "--key",
            "QueryRetrieveLevel=STUDY",
            "--key",
            "StudyInstanceUID",
        ]);
        command.args(["--extract", "--output-directory", "responses"]);
        command.args([LOCALHOST, &port.to_string()]);
        let finished = self.finish(
            Program {
                name: "findscu",
                command,
            },
            record,
        )?;
        let mut problems = judge_dcmtk_scu("findscu", &finished, &[]);
        // Each match extracted to a file of its own.
        let mut found = BTreeSet::new();
        for entry in fs::read_dir(&output).map_err(|e| e.to_string())?.flatten() {
            match fs::read(entry.path())
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    read_file_with(&bytes, ReadOptions::new().with_allow_raw(true))
                        .map(|file| first_string(&file.dataset, tags::STUDY_INSTANCE_UID))
                        .map_err(|e| e.to_string())
                }) {
                Ok(Some(study)) => {
                    found.insert(study);
                }
                Ok(None) => problems.push(format!(
                    "findscu's {} has no Study Instance UID",
                    entry.path().display()
                )),
                Err(problem) => problems.push(problem),
            }
        }
        let wanted: BTreeSet<String> = self.files.studies().into_iter().collect();
        if found != wanted {
            problems.push(format!("findscu found {found:?}, expected {wanted:?}"));
        }
        Ok(problems)
    }

    /// `movescu` asks the example SCP to send the studies of the archive to itself, a Storage SCP
    /// that writes what it receives as received (`+B`): each arrives as it is stored, byte for
    /// byte, as the example sends files.
    fn dcmtk_scu_move(
        &self,
        tools: &DcmtkTools,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let receive = free_port()?;
        let (_scp, port) = self.example(&[(DCMTK_SCU_AE_TITLE, receive)], false, record)?;
        let output = self.dir.join("received");
        fs::create_dir_all(&output).map_err(|e| format!("cannot create received/: {e}"))?;
        let mut command = Command::new(&tools.movescu);
        command.args(["--verbose", "--study", "--aetitle", DCMTK_SCU_AE_TITLE]);
        command.args(["--call", QR_SCP_AE_TITLE, "--move", DCMTK_SCU_AE_TITLE]);
        command.args(["--port", &receive.to_string(), "--bit-preserving"]);
        command.args(dcmtk_timeouts());
        command.args(["--key", "QueryRetrieveLevel=STUDY"]);
        command
            .arg("--key")
            .arg(format!("StudyInstanceUID={}", self.files.study_list()));
        command.args(["--output-directory", "received"]);
        command.args([LOCALHOST, &port.to_string()]);
        let finished = self.finish(
            Program {
                name: "movescu",
                command,
            },
            record,
        )?;
        let mut problems = judge_dcmtk_scu(
            "movescu",
            &finished,
            &["Received Final Move Response (Success)"],
        );
        problems.extend(judge_arrived(
            "movescu +B",
            &self.files.archive,
            |uid| received(&output, uid),
            |_| true,
        ));
        Ok(problems)
    }

    /// `getscu` retrieves the studies of the archive from the example SCP, proposing one context
    /// per Storage SOP Class with both uncompressed Little Endian transfer syntaxes (#750): the
    /// SCP accepts Explicit VR Little Endian, and sends the instance stored in Implicit VR Little
    /// Endian converted, its elements and values those stored; or, `as_stored`, not at all, a
    /// failed sub-operation. The others arrive byte for byte (`+B`).
    fn dcmtk_scu_get(
        &self,
        as_stored: bool,
        tools: &DcmtkTools,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let (_scp, port) = self.example(&[], as_stored, record)?;
        let output = self.dir.join("received");
        fs::create_dir_all(&output).map_err(|e| format!("cannot create received/: {e}"))?;
        let mut command = Command::new(&tools.getscu);
        command.args(["--verbose", "--study", "--aetitle", DCMTK_SCU_AE_TITLE]);
        command.args(["--call", QR_SCP_AE_TITLE, "--bit-preserving"]);
        command.args(dcmtk_timeouts());
        command.args(["--key", "QueryRetrieveLevel=STUDY"]);
        command
            .arg("--key")
            .arg(format!("StudyInstanceUID={}", self.files.study_list()));
        command.args(["--output-directory", "received"]);
        command.args([LOCALHOST, &port.to_string()]);
        let finished = self.finish(
            Program {
                name: "getscu",
                command,
            },
            record,
        )?;
        let (sent, failed) = split_by_syntax(&self.files.archive, as_stored);
        let completed = format!("Number of Completed Suboperations : {}", sent.len());
        let failures = format!("Number of Failed Suboperations    : {}", failed.len());
        // getscu does not read the Identifier of a final response with failures (its Failed SOP
        // Instance UID List, PS3.4 §C.4.3.1.3.1), so its release meets that P-DATA and it aborts:
        // its release is not judged then.
        let mut wanted = vec![completed.as_str(), failures.as_str()];
        if !as_stored {
            wanted.push("Releasing Association");
        }
        let mut problems = judge_dcmtk_scu("getscu", &finished, &wanted);
        if as_stored
            && !finished
                .logs
                .text()
                .contains("Warning: SubOperationsCompleteOneOrMoreFailures")
        {
            problems.push("getscu did not log the final status Warning".to_owned());
        }
        problems.extend(judge_arrived(
            "getscu +B",
            sent.iter().copied(),
            |uid| received(&output, uid),
            |file| file.transfer_syntax == uids::EXPLICIT_VR_LITTLE_ENDIAN,
        ));
        for file in failed {
            if received(&output, &file.sop_instance).is_some() {
                problems.push(format!(
                    "getscu received {} ({}), which the SCP sends only as stored",
                    file.sop_instance, file.id
                ));
            }
        }
        Ok(problems)
    }
}

/// The archive's files a C-GET SCP that accepted Explicit VR Little Endian for each class sends,
/// and those it does not: with `as_stored`, those stored in another transfer syntax.
fn split_by_syntax(archive: &[Stored], as_stored: bool) -> (Vec<&Stored>, Vec<&Stored>) {
    archive
        .iter()
        .partition(|f| !as_stored || f.transfer_syntax == uids::EXPLICIT_VR_LITTLE_ENDIAN)
}

/// The timeouts of a DCMTK SCU, those of `dcmkit`.
fn dcmtk_timeouts() -> [&'static str; 6] {
    [
        "--timeout",
        DCMKIT_TIMEOUT,
        "--acse-timeout",
        DCMKIT_TIMEOUT,
        "--dimse-timeout",
        DCMKIT_TIMEOUT,
    ]
}

/// What is wrong with how a DCMTK SCU ended: exit status 0, and the lines of `wanted` logged.
fn judge_dcmtk_scu(who: &str, finished: &Finished, wanted: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    if !finished.status.success() {
        problems.push(format!("{who} exited with {}", finished.status));
    }
    problems.extend(super::missing_lines(who, &finished.logs.text(), wanted));
    problems
}

/// The counts of a `dcmkit store` summary that stored `count` instances, and did nothing else.
fn stored_counts(count: usize) -> Value {
    json!({"stored": count, "warning": 0, "failed": 0, "not_sent": 0, "skipped": 0})
}

/// What is wrong with the `instance` objects of `dcmkit store`: one per file of `files`, stored
/// with Success, with the UIDs and transfer syntax of its File Meta Information (REQ-SVC-0007).
fn judge_store_instances(finished: &Finished, files: &[Stored]) -> Vec<String> {
    let events: Vec<Value> = json_lines(&finished.logs.stdout)
        .into_iter()
        .filter(|e| str_at(e, "event") == Some("instance"))
        .collect();
    let mut problems = Vec::new();
    for file in files {
        let wanted = json!({
            "result": "stored",
            "status": 0,
            "sop_class": file.sop_class,
            "sop_instance": file.sop_instance,
            "transfer_syntax": file.transfer_syntax,
        });
        if !events.iter().any(|e| super::same_fields(e, &wanted)) {
            problems.push(format!(
                "dcmkit store reports {events:?}, expected one of {wanted} ({})",
                file.id
            ));
        }
    }
    problems
}

/// `dcmkit find`, `move` and `get`, against both peers' SCPs.
impl Run<'_> {
    /// `dcmkit find`, `move` (to `listen`) or `get` against the SCP titled `called_ae` at `port`,
    /// which serves the archive, and what is wrong with how it went.
    fn dcmkit_query_retrieve(
        &self,
        act: Act,
        called_ae: &str,
        port: u16,
        listen: Option<(Running, u16)>,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let count = self.files.archive.len();
        let (name, mut program) = match act {
            Act::Find => ("find", self.dcmkit("find", "dcmkit-find")),
            Act::Move => ("move", self.dcmkit("move", "dcmkit-move")),
            Act::Get | Act::GetAsStored => ("get", self.dcmkit("get", "dcmkit-get")),
            Act::Store => return Err("no C-STORE here".to_owned()),
        };
        program.command.args(["--called-ae", called_ae]);
        match act {
            Act::Find => {
                program
                    .command
                    .args(["--level", "STUDY", "-k", "StudyInstanceUID"]);
            }
            _ => {
                program.command.args(["--level", "STUDY", "-k"]);
                program
                    .command
                    .arg(format!("StudyInstanceUID={}", self.files.study_list()));
            }
        }
        if act == Act::Move {
            program.command.args(["--destination", OUR_AE_TITLE]);
        }
        if act == Act::Get {
            program
                .command
                .arg("--output-dir")
                .arg(self.dir.join("received"));
        }
        program.command.args([LOCALHOST, &port.to_string()]);
        let finished = self.finish(program, record)?;
        let counts = json!({"completed": count, "failed": 0, "warning": 0});
        let fields = match act {
            Act::Find => json!({"matches": self.files.studies().len(), "status": 0}),
            Act::Move => json!({"status": 0, "counts": counts, "failed_instances": []}),
            _ => json!({"status": 0, "received": count, "counts": counts}),
        };
        let (mut problems, _) = judge_summary(&finished, name, &fields);
        match act {
            Act::Find => {
                let found: BTreeSet<String> = json_lines(&finished.logs.stdout)
                    .iter()
                    .filter(|e| str_at(e, "event") == Some("match"))
                    .filter_map(|e| {
                        e.pointer("/identifier/0020000D/Value/0")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .collect();
                let wanted: BTreeSet<String> = self.files.studies().into_iter().collect();
                if found != wanted {
                    problems.push(format!("dcmkit find found {found:?}, expected {wanted:?}"));
                }
            }
            Act::Move => {
                if let Some((listen, _)) = listen {
                    problems.extend(self.judge_listen(
                        listen,
                        &self.files.instances(),
                        called_ae,
                        "received",
                    ));
                }
            }
            _ => {
                // What dcmkit get writes is the data set as it arrived, in the transfer syntax
                // the peer chose of the two proposed for its SOP Class: Explicit VR Little
                // Endian, so the instance stored in Implicit VR Little Endian converted. Its
                // VRs are then the sender's, which the comparison holds to the stored ones.
                let output = self.dir.join("received");
                let find =
                    |uid: &str| Some(output.join(format!("{uid}.dcm"))).filter(|p| p.is_file());
                problems.extend(judge_arrived(
                    "dcmkit get",
                    &self.files.archive,
                    find,
                    |_| false,
                ));
                problems.extend(judge_explicit("dcmkit get", &self.files.archive, find));
            }
        }
        Ok(problems)
    }
}

/// An Orthanc container, removed when dropped: stopping the `docker run` that started it does not
/// stop it.
struct Container {
    name: String,
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "--force", "--volumes", &self.name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Orthanc, running in a container of a case.
struct OrthancRun {
    // Dropped in this order: the container first, then the `docker run` attached to it.
    _container: Container,
    _server: Running,
    /// The port of its REST API.
    http: u16,
    /// The port of its DICOM server.
    dicom: u16,
}

/// The response to a request of Orthanc's REST API: its status code and body.
struct Response {
    status: u16,
    body: Vec<u8>,
}

impl Response {
    fn json(&self) -> Result<Value, String> {
        serde_json::from_slice(&self.body).map_err(|e| {
            format!(
                "Orthanc answered no JSON ({e}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

/// A request of HTTP/1.0 to 127.0.0.1:`port`, with `body` of type `content_type`, and its
/// response: no keep-alive and no chunked encoding, so the response is whatever comes until the
/// server closes the connection.
fn http(
    port: u16,
    method: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
) -> Result<Response, String> {
    let fail = |e: std::io::Error| format!("{method} {path}: {e}");
    let mut stream = TcpStream::connect((LOCALHOST, port)).map_err(fail)?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT)).map_err(fail)?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT)).map_err(fail)?;
    let head = format!(
        "{method} {path} HTTP/1.0\r\nHost: {LOCALHOST}:{port}\r\nContent-Type: {content_type}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).map_err(fail)?;
    stream.write_all(body).map_err(fail)?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).map_err(fail)?;
    let end = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| format!("{method} {path}: no complete response"))?;
    let head = String::from_utf8_lossy(response.get(..end).unwrap_or_default());
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| format!("{method} {path}: no status in {head:?}"))?;
    Ok(Response {
        status,
        body: response.get(end + 4..).unwrap_or_default().to_vec(),
    })
}

impl OrthancRun {
    fn get(&self, path: &str) -> Result<Value, String> {
        let response = http(self.http, "GET", path, "text/plain", &[])?;
        if response.status != 200 {
            return Err(format!(
                "GET {path}: {} {}",
                response.status,
                String::from_utf8_lossy(&response.body)
            ));
        }
        response.json()
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let response = http(
            self.http,
            "POST",
            path,
            "application/json",
            body.to_string().as_bytes(),
        )?;
        if response.status != 200 {
            return Err(format!(
                "POST {path} {body}: {} {}",
                response.status,
                String::from_utf8_lossy(&response.body)
            ));
        }
        response.json()
    }

    /// Stores the archive in Orthanc through its REST API: the Orthanc identifiers of its
    /// instances.
    fn upload(&self, files: &Files) -> Result<Vec<String>, String> {
        files
            .archive
            .iter()
            .map(|file| {
                let bytes = fs::read(&file.path).map_err(|e| format!("{}: {e}", file.id))?;
                let response = http(self.http, "POST", "/instances", "application/dicom", &bytes)?;
                if response.status != 200 {
                    return Err(format!(
                        "POST /instances {}: {} {}",
                        file.id,
                        response.status,
                        String::from_utf8_lossy(&response.body)
                    ));
                }
                str_at(&response.json()?, "ID")
                    .map(str::to_owned)
                    .ok_or_else(|| format!("POST /instances {}: no ID", file.id))
            })
            .collect()
    }

    /// The SOP Instance UIDs of the instances Orthanc holds.
    fn instances(&self) -> Result<BTreeSet<String>, String> {
        let instances = self.get("/instances?expand")?;
        Ok(instances
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|i| {
                i.pointer("/MainDicomTags/SOPInstanceUID")
                    .and_then(Value::as_str)
            })
            .map(str::to_owned)
            .collect())
    }

    /// What is wrong with the instances Orthanc holds, once it holds as many as `wanted`, within
    /// [`SETTLE_TIMEOUT`]: the instances of `wanted`, and no other.
    fn judge_instances(&self, wanted: &BTreeSet<String>) -> Vec<String> {
        let deadline = Instant::now() + SETTLE_TIMEOUT;
        loop {
            match self.instances() {
                Ok(held) if &held == wanted => return Vec::new(),
                Ok(held) if Instant::now() >= deadline || held.len() >= wanted.len() => {
                    return vec![format!("Orthanc holds {held:?}, expected {wanted:?}")];
                }
                Err(problem) if Instant::now() >= deadline => return vec![problem],
                _ => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    }
}

/// The Orthanc cases.
impl Run<'_> {
    fn orthanc(
        &self,
        case: Case,
        orthanc: &Orthanc,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let name = format!("dcmkit-net-{}-{}", case.name(), std::process::id());
        match (case.role, case.act) {
            (Role::Scp, Act::Store) => {
                let orthanc = self.start_orthanc(orthanc, &name, None, record)?;
                let mut store = self.dcmkit("store", "dcmkit-store");
                store.command.args(["--called-ae", ORTHANC_AE_TITLE]);
                store.command.args([LOCALHOST, &orthanc.dicom.to_string()]);
                store.command.args(self.archive_paths());
                let finished = self.finish(store, record)?;
                let count = self.files.archive.len();
                let (mut problems, _) =
                    judge_summary(&finished, "store", &json!({"counts": stored_counts(count)}));
                problems.extend(judge_store_instances(&finished, &self.files.archive));
                problems.extend(orthanc.judge_instances(&self.files.instances()));
                Ok(problems)
            }
            (Role::Scu, Act::Store) => {
                let (listen, port) = self.listen(OUR_AE_TITLE, "received", record)?;
                let orthanc = self.start_orthanc(orthanc, &name, Some(port), record)?;
                let ids = orthanc.upload(self.files)?;
                let mut problems = Vec::new();
                let body = json!({"Resources": ids, "Synchronous": true});
                if let Err(problem) = orthanc.post("/modalities/dcmkit/store", &body) {
                    problems.push(problem);
                }
                problems.extend(self.judge_listen(
                    listen,
                    &self.files.instances(),
                    ORTHANC_AE_TITLE,
                    "received",
                ));
                Ok(problems)
            }
            (Role::Scp, act) => {
                let listen = if act == Act::Move {
                    Some(self.listen(OUR_AE_TITLE, "received", record)?)
                } else {
                    None
                };
                let port = listen.as_ref().map(|(_, port)| *port);
                let orthanc = self.start_orthanc(orthanc, &name, port, record)?;
                orthanc.upload(self.files)?;
                self.dcmkit_query_retrieve(act, ORTHANC_AE_TITLE, orthanc.dicom, listen, record)
            }
            (Role::Scu, act) => self.orthanc_scu(act, orthanc, &name, record),
        }
    }

    /// Orthanc's C-FIND, C-MOVE and C-GET SCU against the example SCP, driven by its REST API;
    /// the C-MOVE to Orthanc itself, which the example knows.
    fn orthanc_scu(
        &self,
        act: Act,
        orthanc: &Orthanc,
        name: &str,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        // Orthanc's ports first, for the example to know where Orthanc is; both again, on new
        // ports, when Orthanc exits before it listens.
        let (_scp, orthanc) = again_on_new_ports(record, |record, attempt| {
            let (http, dicom) = (free_port()?, free_port()?);
            let (scp, port) = self.example(&[(ORTHANC_AE_TITLE, dicom)], false, record)?;
            let name = format!("{name}-{attempt}");
            let orthanc =
                self.start_orthanc_once(orthanc, &name, None, (http, dicom, port), record)?;
            Ok((scp, orthanc))
        })?;
        let resources: Vec<Value> = self
            .files
            .studies()
            .into_iter()
            .map(|study| json!({"StudyInstanceUID": study}))
            .collect();
        let mut problems = Vec::new();
        match act {
            Act::Find => {
                let body = json!({"Level": "Study", "Query": {"StudyInstanceUID": ""}});
                let query = orthanc.post("/modalities/qrscp/query", &body)?;
                let path = str_at(&query, "Path").ok_or_else(|| format!("no Path in {query}"))?;
                let answers = orthanc.get(&format!("{path}/answers?expand&simplify"))?;
                let found: BTreeSet<String> = answers
                    .as_array()
                    .map_or(&[][..], Vec::as_slice)
                    .iter()
                    .filter_map(|a| str_at(a, "StudyInstanceUID").map(str::to_owned))
                    .collect();
                let wanted: BTreeSet<String> = self.files.studies().into_iter().collect();
                if found != wanted {
                    problems.push(format!("Orthanc found {answers}, expected {wanted:?}"));
                }
            }
            Act::Move => {
                let body = json!({
                    "Level": "Study",
                    "Resources": resources,
                    "TargetAet": ORTHANC_AE_TITLE,
                    "Synchronous": true,
                });
                if let Err(problem) = orthanc.post("/modalities/qrscp/move", &body) {
                    problems.push(problem);
                }
                problems.extend(orthanc.judge_instances(&self.files.instances()));
            }
            _ => {
                let body = json!({"Level": "Study", "Resources": resources, "Synchronous": true});
                if let Err(problem) = orthanc.post("/modalities/qrscp/get", &body) {
                    problems.push(problem);
                }
                problems.extend(orthanc.judge_instances(&self.files.instances()));
            }
        }
        Ok(problems)
    }

    /// Starts Orthanc as [`start_orthanc_once`](Self::start_orthanc_once) does, at free ports,
    /// knowing no example SCP; again on new ports if it exits before it listens.
    fn start_orthanc(
        &self,
        orthanc: &Orthanc,
        name: &str,
        listen: Option<u16>,
        record: &mut String,
    ) -> Result<OrthancRun, String> {
        again_on_new_ports(record, |record, attempt| {
            let ports = (free_port()?, free_port()?, 104);
            let name = format!("{name}-{attempt}");
            self.start_orthanc_once(orthanc, &name, listen, ports, record)
        })
    }

    /// Starts Orthanc in a container named `name`, on the host's network, at the ports of
    /// `ports` (its REST API and its DICOM server; the example SCP's third), and waits until it
    /// answers on both. It knows `dcmkit listen` as `DCMKIT` at `listen`, and the example SCP as
    /// `QRSCP`. Fails with [`Attempt::again`] when Orthanc exits before it listens, as it does
    /// when a port is taken.
    fn start_orthanc_once(
        &self,
        orthanc: &Orthanc,
        name: &str,
        listen: Option<u16>,
        (http_port, dicom, example): (u16, u16, u16),
        record: &mut String,
    ) -> Result<OrthancRun, Attempt> {
        // The configuration (Orthanc's `Configuration.json`): its ports and AE title, the
        // modalities it calls and that call it, a C-FIND, C-MOVE and C-GET answered whoever
        // calls, and the REST API on the loopback interface only, without authentication.
        let config = json!({
            "Name": "dcmkit-interop",
            "StorageDirectory": "/var/lib/orthanc/db",
            "IndexDirectory": "/var/lib/orthanc/db",
            "HttpPort": http_port,
            "RemoteAccessAllowed": false,
            "AuthenticationEnabled": false,
            "DicomAet": ORTHANC_AE_TITLE,
            "DicomPort": dicom,
            "DicomModalities": {
                "dcmkit": [OUR_AE_TITLE, LOCALHOST, listen.unwrap_or(104)],
                "qrscp": [QR_SCP_AE_TITLE, LOCALHOST, example],
            },
            "DicomAlwaysAllowFind": true,
            "DicomAlwaysAllowMove": true,
            "DicomAlwaysAllowGet": true,
            "DicomScuTimeout": 10,
            "OrthancExplorerEnabled": false,
            "WebDavEnabled": false,
        });
        let dir = interop::absolute(self.dir);
        fs::write(dir.join("orthanc.json"), format!("{config:#}"))
            .map_err(|e| format!("cannot write orthanc.json: {e}"))?;
        let container = Container {
            name: name.to_owned(),
        };
        let mut command = Command::new("docker");
        command.args(["run", "--rm", "--name", name, "--network", "host"]);
        command
            .arg("--volume")
            .arg(format!("{}:/etc/dcmkit:ro", dir.display()));
        command.args([&orthanc.image, "--verbose", "/etc/dcmkit/orthanc.json"]);
        let mut server = Running::start(
            Program {
                name: "orthanc",
                command,
            },
            self.dir,
            record,
        )?;
        let deadline = Instant::now() + ORTHANC_READY_TIMEOUT;
        loop {
            if let Ok(response) = http(http_port, "GET", "/system", "text/plain", &[])
                && response.status == 200
            {
                let version = response
                    .json()
                    .ok()
                    .and_then(|system| str_at(&system, "Version").map(str::to_owned));
                let _ = writeln!(record, "orthanc: version {version:?}");
                break;
            }
            if let Ok(Some(status)) = server.child.try_wait() {
                return Err(Attempt::again(format!(
                    "Orthanc exited with {status} before it answered: {}",
                    server.logs().text().trim()
                )));
            }
            if Instant::now() >= deadline {
                return Err(Attempt::from(format!(
                    "Orthanc did not answer within {} s",
                    ORTHANC_READY_TIMEOUT.as_secs()
                )));
            }
            std::thread::sleep(POLL * 10);
        }
        if let Err(problem) = wait_accepting(&mut server, dicom, READY_TIMEOUT) {
            return Err(if matches!(server.child.try_wait(), Ok(Some(_))) {
                Attempt::again(problem)
            } else {
                Attempt::from(problem)
            });
        }
        Ok(OrthancRun {
            _container: container,
            _server: server,
            http: http_port,
            dicom,
        })
    }
}

/// Why an attempt to start a server failed, and whether to try again on other ports.
struct Attempt {
    problem: String,
    again: bool,
}

impl Attempt {
    /// A failure that other ports may not have: the server exited before it listened.
    fn again(problem: String) -> Self {
        Self {
            problem,
            again: true,
        }
    }
}

impl From<String> for Attempt {
    /// A failure that other ports would not change.
    fn from(problem: String) -> Self {
        Self {
            problem,
            again: false,
        }
    }
}

/// Runs `start` up to [`SCP_ATTEMPTS`] times, as long as it fails with [`Attempt::again`], as
/// `dcmtk_scp` starts a DCMTK SCP again on another port; it is given the number of the attempt,
/// from 1, to name what it starts apart from what a failed attempt left (a container that
/// `docker run --rm` may still be removing).
fn again_on_new_ports<T>(
    record: &mut String,
    mut start: impl FnMut(&mut String, usize) -> Result<T, Attempt>,
) -> Result<T, String> {
    let mut attempt = 1;
    loop {
        match start(record, attempt) {
            Ok(started) => return Ok(started),
            Err(failure) if failure.again && attempt < SCP_ATTEMPTS => {
                let _ = writeln!(
                    record,
                    "attempt {attempt}: {}; again on other ports",
                    failure.problem
                );
                attempt += 1;
            }
            Err(failure) => return Err(failure.problem),
        }
    }
}

/// The pynetdicom cases: its C-GET SCU against the example SCP (#750).
impl Run<'_> {
    fn pynetdicom(
        &self,
        case: Case,
        pynetdicom: &Pynetdicom,
        record: &mut String,
    ) -> Result<Vec<String>, String> {
        let as_stored = match case.act {
            Act::Get => false,
            Act::GetAsStored => true,
            _ => return Err(format!("no case {}", case.name())),
        };
        let (_scp, port) = self.example(&[], as_stored, record)?;
        let output = self.dir.join("received");
        fs::create_dir_all(&output).map_err(|e| format!("cannot create received/: {e}"))?;
        let mut command = pynetdicom.command();
        command.args(["get", "--port", &port.to_string()]);
        command.args([
            "--ae-title",
            PYNETDICOM_AE_TITLE,
            "--called-ae",
            QR_SCP_AE_TITLE,
        ]);
        command.args(["--out", "received"]);
        let classes: BTreeSet<&str> = self
            .files
            .archive
            .iter()
            .map(|f| f.sop_class.as_str())
            .collect();
        for class in classes {
            command.args(["--storage", class]);
        }
        command.args(self.files.studies());
        let finished = self.finish(
            Program {
                name: "pynetdicom-get",
                command,
            },
            record,
        )?;
        let mut problems = Vec::new();
        if !finished.status.success() {
            problems.push(format!("net_peer.py get exited with {}", finished.status));
        }
        let (sent, failed) = split_by_syntax(&self.files.archive, as_stored);
        let failed_uids: Vec<&str> = failed.iter().map(|f| f.sop_instance.as_str()).collect();
        let mut wanted = json!({
            "result": "completed",
            "status": if failed.is_empty() { 0 } else { 0xB000 },
            "completed": sent.len(),
            "failed": failed.len(),
            "warning": 0,
        });
        if !failed.is_empty() {
            wanted["failed_instances"] = json!(failed_uids);
        }
        match json_lines(&finished.logs.stdout)
            .into_iter()
            .rev()
            .find(|e| str_at(e, "event") == Some("result"))
        {
            Some(result) if super::same_fields(&result, &wanted) => {}
            Some(result) => problems.push(format!(
                "the pynetdicom SCU reports {result}, expected {wanted}"
            )),
            None => problems.push("net_peer.py get printed no result".to_owned()),
        }
        problems.extend(judge_arrived(
            "the pynetdicom SCU",
            sent.iter().copied(),
            |uid| Some(output.join(format!("{uid}.dcm"))).filter(|p| p.is_file()),
            |file| file.transfer_syntax == uids::EXPLICIT_VR_LITTLE_ENDIAN,
        ));
        for file in failed {
            if output.join(format!("{}.dcm", file.sop_instance)).exists() {
                problems.push(format!(
                    "the pynetdicom SCU received {} ({}), which the SCP sends only as stored",
                    file.sop_instance, file.id
                ));
            }
        }
        Ok(problems)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use std::path::{Path, PathBuf};

    use dcmkit::core::{Tag, Vr};
    use dcmkit::dictionary::{tags, uids};
    use dcmkit::object::{DataElement, Dataset};

    use super::{
        ARCHIVE, AS_STORED, CASES, Case, LEFT_OUT, Stored, judge_arrived, judge_explicit, received,
        same_values,
    };
    use crate::manifest::Manifest;
    use crate::net::{PeerKind, Role};

    #[test]
    fn every_case_has_a_name_of_its_own_and_both_roles_run_against_each_peer() {
        let names: BTreeSet<String> = CASES.iter().map(Case::name).collect();
        assert_eq!(names.len(), CASES.len());
        for peer in [PeerKind::Dcmtk, PeerKind::Orthanc] {
            for role in [Role::Scp, Role::Scu] {
                for act in ["store", "find", "move", "get"] {
                    let name = format!("{}-{}-{act}", peer.slug(), role.slug());
                    assert!(names.contains(&name), "{name}");
                }
            }
        }
        // What no case runs names a peer and a role.
        assert!(
            LEFT_OUT
                .iter()
                .all(|(_, _, what, why)| !what.is_empty() && !why.is_empty())
        );
    }

    #[test]
    fn the_files_are_those_of_the_manifest() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let manifest = Manifest::load(&root.join("corpus").join("manifest.toml")).expect("loads");
        for file in AS_STORED.iter().chain(&ARCHIVE) {
            let entry = manifest
                .files
                .iter()
                .find(|entry| entry.id == file.id)
                .unwrap_or_else(|| panic!("{} is in the manifest", file.id));
            assert_eq!(entry.sha256, file.sha256, "{}", file.id);
        }
    }

    fn element(tag: Tag, vr: Vr, value: &[u8]) -> DataElement<'static> {
        DataElement::bytes(tag, vr, value.to_vec())
    }

    fn dataset(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        for element in elements {
            dataset.insert(element);
        }
        dataset
    }

    /// A data set of a Patient ID, a Smallest Image Pixel Value (`US or SS`), and a sequence of
    /// `items` items.
    fn sample(patient_id: &[u8], smallest: Vr, items: usize) -> Dataset<'static> {
        let item = dataset(vec![element(tags::CODE_VALUE, Vr::Sh, b"T1")]);
        dataset(vec![
            element(tags::PATIENT_ID, Vr::Lo, patient_id),
            element(tags::SMALLEST_IMAGE_PIXEL_VALUE, smallest, &[0, 0]),
            DataElement::sequence(tags::ANATOMIC_REGION_SEQUENCE, vec![item; items]),
        ])
    }

    #[test]
    fn same_values_finds_a_changed_value_a_missing_element_and_another_item_count() {
        let original = sample(b"ID01", Vr::Us, 1);
        assert_eq!(same_values(&original, &original, false), Ok(()));
        assert!(same_values(&sample(b"ID02", Vr::Us, 1), &original, false).is_err());
        assert!(same_values(&sample(b"ID01", Vr::Us, 2), &original, false).is_err());
        let mut missing = original.clone();
        missing.insert(element(tags::PATIENT_NAME, Vr::Pn, b"A^B "));
        assert!(same_values(&original, &missing, false).is_err());
        assert!(same_values(&missing, &original, false).is_err());
    }

    #[test]
    fn same_values_ignores_trailing_padding() {
        let original = sample(b"ID01", Vr::Us, 1);
        let mut padded = original.clone();
        padded.insert(element(tags::DATA_SET_TRAILING_PADDING, Vr::Ob, &[0; 4]));
        assert_eq!(same_values(&original, &padded, false), Ok(()));
        assert_eq!(same_values(&padded, &original, false), Ok(()));
    }

    #[test]
    fn same_values_ignores_a_vr_only_an_implicit_reader_chose_or_un() {
        let original = sample(b"ID01", Vr::Us, 1);
        let converted = sample(b"ID01", Vr::Ss, 1);
        // `US or SS`, read in Implicit VR: its reader chose.
        assert_eq!(same_values(&converted, &original, true), Ok(()));
        // Read in Explicit VR, the VR is the sender's.
        assert!(same_values(&converted, &original, false).is_err());
        // One VR in the dictionary: no reader chose.
        let other = dataset(vec![element(tags::PATIENT_ID, Vr::Sh, b"ID01")]);
        let patient = dataset(vec![element(tags::PATIENT_ID, Vr::Lo, b"ID01")]);
        assert!(same_values(&other, &patient, true).is_err());
        // UN stored: it says nothing of the VR.
        let unknown = dataset(vec![element(tags::PATIENT_ID, Vr::Un, b"ID01")]);
        assert_eq!(same_values(&patient, &unknown, false), Ok(()));
        // UN arrived: against an Implicit original only, which carries no VR.
        assert_eq!(same_values(&unknown, &patient, true), Ok(()));
        assert!(same_values(&unknown, &patient, false).is_err());
    }

    /// An element of Explicit VR Little Endian, with a 2-byte length.
    fn explicit(tag: Tag, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend(tag.group.to_le_bytes());
        bytes.extend(tag.element.to_le_bytes());
        bytes.extend(vr);
        bytes.extend(u16::try_from(value.len()).expect("short").to_le_bytes());
        bytes.extend(value);
        bytes
    }

    /// A UID value, padded to an even length.
    fn uid(value: &str) -> Vec<u8> {
        let mut bytes = value.as_bytes().to_vec();
        if bytes.len() % 2 == 1 {
            bytes.push(0);
        }
        bytes
    }

    /// The data set of the test files: a Patient ID, in Explicit VR Little Endian.
    fn data(patient_id: &[u8; 4]) -> Vec<u8> {
        explicit(tags::PATIENT_ID, b"LO", patient_id)
    }

    /// A Part-10 file of `data`, in Explicit VR Little Endian, its implementation `implementation`.
    fn part10(data: &[u8], implementation: &str) -> Vec<u8> {
        part10_in(uids::EXPLICIT_VR_LITTLE_ENDIAN, data, implementation)
    }

    /// As [`part10`], its File Meta Information naming the transfer syntax `syntax`.
    fn part10_in(syntax: &str, data: &[u8], implementation: &str) -> Vec<u8> {
        let mut meta = Vec::new();
        let version = tags::FILE_META_INFORMATION_VERSION;
        meta.extend(version.group.to_le_bytes());
        meta.extend(version.element.to_le_bytes());
        meta.extend(b"OB\0\0");
        meta.extend(2u32.to_le_bytes());
        meta.extend([0, 1]);
        meta.extend(explicit(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            b"UI",
            &uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
        ));
        meta.extend(explicit(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            b"UI",
            &uid("1.2.3.4"),
        ));
        meta.extend(explicit(tags::TRANSFER_SYNTAX_UID, b"UI", &uid(syntax)));
        meta.extend(explicit(
            tags::IMPLEMENTATION_CLASS_UID,
            b"UI",
            &uid(implementation),
        ));
        let length = u32::try_from(meta.len()).expect("short").to_le_bytes();
        let mut file = vec![0; 128];
        file.extend(b"DICM");
        file.extend(explicit(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            b"UL",
            &length,
        ));
        file.extend(meta);
        file.extend(data);
        file
    }

    /// A directory of its own for a test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("net-services-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("made");
        dir
    }

    #[test]
    fn judge_arrived_holds_a_file_to_its_data_set_byte_for_byte_or_decoded() {
        let dir = scratch("arrived");
        let original = dir.join("original.dcm");
        std::fs::write(&original, part10(&data(b"ID01"), "1.2.3.5")).expect("written");
        let stored = Stored {
            id: "test/original.dcm",
            path: original.clone(),
            sop_class: uids::SECONDARY_CAPTURE_IMAGE_STORAGE.to_owned(),
            sop_instance: "1.2.3.4".to_owned(),
            transfer_syntax: uids::EXPLICIT_VR_LITTLE_ENDIAN.to_owned(),
            study: String::new(),
            dataset: data(b"ID01"),
        };
        let judge = |arrived: &[u8], exact: bool| {
            let path = dir.join("arrived.dcm");
            std::fs::write(&path, arrived).expect("written");
            judge_arrived("test", [&stored], |_| Some(path.clone()), |_| exact)
        };
        // Another File Meta Information, the same data set: both ways pass.
        let rewritten = part10(&data(b"ID01"), "1.2.3.6");
        assert_eq!(judge(&rewritten, true), Vec::<String>::new());
        assert_eq!(judge(&rewritten, false), Vec::<String>::new());
        // One byte of the data set changed: both ways fail.
        let changed = part10(&data(b"ID02"), "1.2.3.5");
        assert_eq!(judge(&changed, true).len(), 1);
        assert_eq!(judge(&changed, false).len(), 1);
        // No file.
        let none = judge_arrived("test", [&stored], |_| None, |_| true);
        assert_eq!(none.len(), 1);
        // The transfer syntax of what arrived.
        let explicit = |arrived: &[u8]| {
            let path = dir.join("arrived.dcm");
            std::fs::write(&path, arrived).expect("written");
            judge_explicit("test", std::slice::from_ref(&stored), |_| {
                Some(path.clone())
            })
        };
        assert_eq!(explicit(&rewritten), Vec::<String>::new());
        let implicit = part10_in(uids::IMPLICIT_VR_LITTLE_ENDIAN, &[], "1.2.3.5");
        assert_eq!(explicit(&implicit).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_what_a_dcmtk_receiver_wrote() {
        let dir = std::env::temp_dir().join(format!("net-services-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("made");
        for name in ["CT.1.2.3", "1.2.4", "1.2.5.dcm", "XX9.1.2.6"] {
            std::fs::write(dir.join(name), b"").expect("written");
        }
        assert_eq!(received(&dir, "1.2.3"), Some(dir.join("CT.1.2.3")));
        assert_eq!(received(&dir, "1.2.4"), Some(dir.join("1.2.4")));
        assert_eq!(received(&dir, "1.2.5"), None);
        assert_eq!(received(&dir, "1.2.6"), None);
        assert_eq!(received(&dir, "2.3"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
