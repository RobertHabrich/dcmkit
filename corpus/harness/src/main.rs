//! Conformance corpus harness (ADR 0001), run as `cargo xtask corpus <command>`.
//!
//! Commands:
//! - `fetch [FILTER]` — download every file of `corpus/manifest.toml` missing from the cache,
//!   verifying each SHA-256. The cache is `$CORPUS_DIR`, or `target/corpus` under the workspace
//!   root.
//! - `test [--parity] [--interop] [--dciodvfy] [--report] [FILTER]` — check every file against its
//!   expectations: that it parses as listed — a file listed `read = "raw"` as a bare data set,
//!   which strict reading must reject — and, where listed, that it is written back byte for
//!   byte, and that a file so listed in an uncompressed transfer syntax transcodes to the others
//!   and back (REQ-PARSE-0010). `--parity` also compares our `dcmkit dump` listing with DCMTK's
//!   (`$DCMTK_DCMDUMP`, else `dcmdump` on the PATH), text as stored, and then decoded under the
//!   Specific Character Set with `dcmdump +U8`'s (see `parity` for the files that conversion
//!   refuses, which are exempt). `--parity` also compares the DICOM JSON Model as
//!   `dcmkit dump --format json` writes it with DCMTK's `dcm2json` (`$DCMTK_DCM2JSON`, else
//!   beside `$DCMTK_DCMDUMP`, else on the PATH), as JSON values (see `json_parity`, also for the files whose
//!   encapsulated Pixel Data is cut off first, and those exempt). `--report` prints what each
//!   file actually did, for writing or reviewing manifest entries, and never fails. Every good
//!   Part-10 file is also cut short and damaged at a few offsets, and must read up to the defect with a
//!   recovering read (REQ-PARSE-0012). Every file that parses is also encoded as the DICOM JSON
//!   Model, leniently and lossless, which must succeed and give a JSON object (REQ-OBJ-0013), and
//!   decoded back to the same elements, encoding to the same text again (REQ-OBJ-0015); see
//!   `json_trip` for what is exempt. Every Part-10 file is also edited, without edits and with
//!   edits drawn from its hash, and must change only where edited (REQ-PARSE-0014; see `edit`).
//!   Every file is also de-identified through the edit by one run of the Basic Profile and one
//!   with the Clean Structured Content Option, changing only the attributes it changes, leaving
//!   no original value, keeping UIDs related (REQ-DEID-0005; see `deid`).
//!   Every file the recovering read takes is also validated against the IOD of its SOP Class,
//!   and must be known-good, without a finding of severity warning or error, or known-bad, with
//!   findings of those severities under exactly the rules its `expect.validate` lists (the exit
//!   criterion of roadmap 0.3; see `validate`).
//!   Every file that parses is also listed by the `dcmkit` binary with `dump --raw`, which must
//!   print its undecoded listing byte for byte (see `raw_dump`, which says where the binary is).
//!   The files of each source that parse are also gathered into a File-set, each refused one as
//!   its `expect.fileset` lists, and its DICOMDIR written and read back without a diagnostic
//!   (REQ-PARSE-0015; see `fileset`).
//!   Every data set of a file that parses, items included, that holds pixel data is described by its
//!   attributes, and gives every frame of it, if it is native, the same from memory and from the
//!   file, or fails as its `expect.pixels` lists (REQ-CODEC-0001, REQ-CODEC-0002; see `pixels`).
//!   Every image among them whose frames the library decodes is rendered for display, its first,
//!   middle and last frame, without an error, but for the three with segmented palettes
//!   (REQ-CODEC-0012; see `render`).
//!   The frames of every image whose `[decoded]` entry names an `original`, the uncompressed file it was
//!   made from (the Deflated Image Frame and the 1-bit JPEG 2000 ones), must be that file's
//!   (REQ-CODEC-0010; see `originals`), with no peer and in every run.
//!   Every native image of unsigned samples of 8 bits, grayscale or color, is encoded as JPEG
//!   Baseline, and what the library decodes of it must be as near to the original as the
//!   quantization permits, and under `--interop` within the tolerance of what DCMTK's `dcmdjpeg` and
//!   GDCM decode (REQ-CODEC-0006; see `encoded`). The images JPEG Lossless, JPEG-LS and
//!   JPEG 2000 can hold are encoded as well, and must come back exactly, also from GDCM and, but
//!   for JPEG 2000, from DCMTK (REQ-CODEC-0007, REQ-CODEC-0008).
//!   Every file is also transcoded to each transfer syntax the library encodes and back, whatever
//!   it is in, all its frames, and must keep its samples, or say that it lost some, and every other
//!   element, or be refused for the reason expected of it (REQ-CODEC-0011; see `transcode_image`);
//!   under `--interop` DCMTK, GDCM and pydicom decode each result, where they have a decoder, to the
//!   same samples, within the tolerance for a lossy one (see `transcode_peers`).
//!   Every multi-frame image in a transfer syntax whose codestreams the library knows by their start
//!   is cut into several fragments per frame without an offset table, and must give its compressed
//!   frames back (REQ-CODEC-0004; see `refragment`), from which DCMTK's `dcmdjpeg` and `dcmdjpls`
//!   decode the same pixels, or pydicom finds the same frames, under `--interop`.
//!   `--interop` keeps every file the round trip and the transcoding trips write, and a sample
//!   written as `dcmkit conv` writes, and the DICOMDIRs of the File-sets, in `$INTEROP_DIR` (else
//!   `target/interop`), and has DCMTK
//!   (`dcmftest`, `dcmdump`) and pydicom (`interop.py`, with `$PYTHON`) read each at the end of
//!   the run; a rejection fails the run unless the output's original gets it too, or a tracked
//!   exemption covers it (see `interop`). It also decodes every frame of each encapsulated image
//!   the library has a decoder for, and compares the samples with DCMTK's and GDCM's decoders
//!   (`dcmdrle` and `dcmdjpeg` beside `$DCMTK_DCMDUMP`, and `gdcm_decode.py` with
//!   `python-gdcm` in `$PYTHON`), within the tolerance of the manifest's `decoded_tolerance` for the transfer syntax, exact for a
//!   lossless one, a difference, a refusal or, for a lossy one, an exact match stated by the file's `[decoded]` table (REQ-CODEC-0004,
//!   REQ-CODEC-0005; see `pixel_parity`); without the peers it says so and is skipped, but fails
//!   where `CI` is set.
//!   `--dciodvfy` also compares the value-format, enumerated-value, VR, VM, length and Pixel Data
//!   findings of the validator with those of dicom3tools' dciodvfy (`$DCIODVFY`, else `dciodvfy` on the PATH; skipped with
//!   a message where it does not start), element by element, every disagreement explained by an
//!   exemption or failing the file (see `dciodvfy`).
//!
//! Every run also lists the files whose wrong data-set Group Length comes back corrected, which
//! a transcoding trip cannot reproduce byte for byte.
//!
//! FILTER selects the files whose id contains it, or that list it among their features. `--only`
//! limits the run to the checks it names (`CHECKS`).
//!
//! - `net [--require-peers] [FILTER]` — C-ECHO between the `dcmkit` binary's `echo` and `listen`
//!   and DCMTK (`echoscu`, `storescp`, `dcmrecv`) and pynetdicom (`net_peer.py`), in both
//!   directions: success, a rejected association and an abort, each process with a timeout, the
//!   logs of each case kept under `$NET_INTEROP_DIR` (else `target/net-interop`; see `net`); and
//!   C-STORE, C-FIND, C-MOVE and C-GET with `dcmkit` and the Query/Retrieve SCP example of
//!   `dcmkit` against DCMTK, Orthanc (a Docker image) and pynetdicom, as SCU and SCP
//!   (#550), on corpus files from the corpus cache. A peer that is not installed, or a corpus file
//!   not fetched, is skipped, and the run says so; with `--require-peers` that fails the run.
//!   FILTER selects the cases whose name contains it.
//! - `test --dir PATH` (or `--local`, for `$DCMKIT_LOCAL_CORPUS`) and `scan --dir PATH` run the
//!   same checks on a local collection of files outside the repository (`local`), by hand only;
//!   `review --dir PATH --select GLOB --note TEXT` finishes the review of the drafts the glob
//!   selects.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use dcmkit::object::listing::Listing;

mod check;
mod dciodvfy;
mod deid;
mod edit;
mod encoded;
mod fetch;
mod fileset;
mod interop;
mod json_parity;
mod json_trip;
mod local;
mod manifest;
mod net;
mod originals;
mod parity;
mod pixel_parity;
mod pixels;
mod raw_dump;
mod recover;
mod refragment;
mod render;
mod roundtrip;
mod transcode;
mod transcode_image;
mod transcode_peers;
mod validate;

use check::Outcome;
use manifest::{
    Class, DumpExpect, Entry, JsonExpect, Manifest, ParseExpect, ReadMode, RoundTripExpect,
};

const USAGE: &str = "usage: cargo xtask corpus <fetch [FILTER] | net [--require-peers] [FILTER] | \
    test [--parity] [--interop] \
    [--dciodvfy] [--report] [--only CHECKS] [FILTER] | test (--dir PATH | --local) [--parity] \
    [--dciodvfy] [--report] [--readable] [--unreviewed] [--groups | --groups-all] [--only CHECKS] [--jobs N] [FILTER] | \
    scan (--dir PATH | --local) [--only CHECKS] [--jobs N] | review (--dir PATH | --local) \
    --select GLOB --note TEXT [--class good|bad] [--force]>";

/// The options of a local `test` alone.
const LOCAL_TEST: [&str; 4] = ["--readable", "--unreviewed", "--groups", "--groups-all"];

/// The options of `review` alone.
const REVIEW: [&str; 4] = ["--select", "--note", "--class", "--force"];

/// The command line, after the command.
pub struct Cli {
    command: Option<String>,
    flags: BTreeSet<String>,
    /// `--dir PATH`: the local collection to run on.
    dir: Option<PathBuf>,
    /// `--only a,b`: the checks to run.
    only: Option<String>,
    /// `--jobs N`: how many files are checked at once in a local collection.
    jobs: Option<usize>,
    /// `--select GLOB`: the drafts `review` finishes.
    select: Option<String>,
    /// `--note TEXT`: the note `review` writes.
    note: Option<String>,
    /// `--class good|bad`: the class `review` writes.
    class: Option<Class>,
    /// Every option given, with a value or not, to refuse those a command does not take.
    given: BTreeSet<String>,
    /// The first argument that is no option: files whose id contains it, or that list it among
    /// their features.
    filter: Option<String>,
}

impl Cli {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut cli = Cli {
            command: args.first().cloned(),
            flags: BTreeSet::new(),
            dir: None,
            only: None,
            jobs: None,
            select: None,
            note: None,
            class: None,
            given: BTreeSet::new(),
            filter: None,
        };
        let mut rest = args.iter().skip(1);
        while let Some(arg) = rest.next() {
            if arg.starts_with("--") {
                cli.given.insert(arg.clone());
            }
            match arg.as_str() {
                "--dir" => {
                    let value = rest.next().ok_or("--dir needs a path")?;
                    cli.dir = Some(PathBuf::from(value));
                }
                "--only" => cli.only = Some(rest.next().ok_or("--only needs a list")?.clone()),
                "--jobs" => {
                    cli.jobs = Some(
                        rest.next()
                            .and_then(|jobs| jobs.parse::<usize>().ok())
                            .filter(|jobs| *jobs > 0)
                            .ok_or("--jobs needs a positive number")?,
                    );
                }
                "--select" => {
                    cli.select = Some(rest.next().ok_or("--select needs a glob")?.clone());
                }
                "--note" => cli.note = Some(rest.next().ok_or("--note needs a text")?.clone()),
                "--class" => {
                    cli.class = Some(match rest.next().map(String::as_str) {
                        Some("good") => Class::Good,
                        Some("bad") => Class::Bad,
                        _ => return Err("--class needs good or bad".to_owned()),
                    });
                }
                "--parity" | "--interop" | "--dciodvfy" | "--report" | "--local" | "--readable"
                | "--unreviewed" | "--groups" | "--groups-all" | "--force" | "--require-peers" => {
                    cli.flags.insert(arg.clone());
                }
                other if other.starts_with("--") => return Err(format!("unknown option {other}")),
                _ if cli.filter.is_none() => cli.filter = Some(arg.clone()),
                _ => return Err(format!("unexpected argument {arg}")),
            }
        }
        Ok(cli)
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }

    /// The first of `options` given, for a command that does not take them.
    fn any_of<'o>(&self, options: &[&'o str]) -> Option<&'o str> {
        options
            .iter()
            .copied()
            .find(|option| self.given.contains(*option))
    }

    /// Whether the files are of a local collection: `--dir PATH`, or `--local` for the folder
    /// `$DCMKIT_LOCAL_CORPUS` names.
    fn is_local(&self) -> bool {
        self.dir.is_some() || self.flag("--local")
    }

    fn wanted(&self, entry: &Entry) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|f| entry.id.contains(f.as_str()) || entry.features.contains(f))
    }
}

/// The checks `--only` selects among.
pub const CHECKS: [&str; 19] = [
    "parse",
    "recover",
    "edit",
    "deid",
    "fileset",
    "pixels",
    "render",
    "decoded",
    "originals",
    "encoded",
    "refragment",
    "json",
    "roundtrip",
    "transcode",
    "transcode-images",
    "validate",
    "dump",
    "dcm2json",
    "dciodvfy",
];

/// Which checks a run makes: all, or those `--only` names.
#[derive(Clone)]
pub struct Checks(Option<BTreeSet<&'static str>>);

impl Checks {
    /// Parses `--only`'s comma-separated list.
    fn parse(only: Option<&str>) -> Result<Self, String> {
        let Some(only) = only else {
            return Ok(Checks(None));
        };
        let mut chosen = BTreeSet::new();
        for name in only.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            match CHECKS.iter().find(|check| **check == name) {
                Some(check) => {
                    chosen.insert(*check);
                }
                None => {
                    return Err(format!(
                        "--only: unknown check {name:?}; the checks are {}",
                        CHECKS.join(", ")
                    ));
                }
            }
        }
        if chosen.is_empty() {
            return Err(format!(
                "--only names no check; the checks are {}",
                CHECKS.join(", ")
            ));
        }
        Ok(Checks(Some(chosen)))
    }

    /// Whether the run makes `check`.
    pub fn has(&self, check: &str) -> bool {
        self.0.as_ref().is_none_or(|chosen| chosen.contains(check))
    }

    /// Whether every check runs, so that the run's findings about the whole corpus mean something.
    fn is_all(&self) -> bool {
        self.0.is_none()
    }
}

/// The corpus cache: `$CORPUS_DIR`, or `target/corpus` under the workspace.
fn corpus_dir(root: &Path) -> PathBuf {
    std::env::var_os("CORPUS_DIR").map_or_else(|| root.join("target").join("corpus"), PathBuf::from)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = match Cli::parse(&args) {
        Ok(cli) => cli,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let checks = match Checks::parse(cli.only.as_deref()) {
        Ok(checks) => checks,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let root = workspace_root();
    if cli.command.as_deref() == Some("net") {
        if let Some(option) = cli.given.iter().find(|option| *option != "--require-peers") {
            eprintln!("net takes no {option}\n{USAGE}");
            return ExitCode::FAILURE;
        }
        let setup = net::Setup {
            dcmkit: raw_dump::program(),
            dir: interop::absolute(
                &std::env::var_os("NET_INTEROP_DIR")
                    .map_or_else(|| root.join("target").join("net-interop"), PathBuf::from),
            ),
            corpus: corpus_dir(&root),
        };
        return net::run(
            &root,
            &setup,
            cli.flag("--require-peers"),
            cli.filter.as_deref(),
        );
    }
    if cli.flag("--require-peers") {
        eprintln!("--require-peers is for net\n{USAGE}");
        return ExitCode::FAILURE;
    }
    let options = TestOptions {
        parity: cli.flag("--parity"),
        report: cli.flag("--report"),
        dcmdump: std::env::var("DCMTK_DCMDUMP").unwrap_or_else(|_| "dcmdump".into()),
        dcm2json: json_parity::program(),
        dcmkit: raw_dump::program(),
        interop: None,
        dciodvfy: if cli.flag("--dciodvfy") && checks.has("dciodvfy") {
            dciodvfy::program()
        } else {
            None
        },
    };

    // A local collection has its own manifest, in its own folder.
    if cli.is_local() || matches!(cli.command.as_deref(), Some("scan" | "review")) {
        if let Some(problem) = local_misuse(&cli) {
            eprintln!("{problem}\n{USAGE}");
            return ExitCode::FAILURE;
        }
        return match local::dir(&cli) {
            Ok(dir) => match cli.command.as_deref() {
                Some("test") => local::test(&dir, &cli, &options, &checks),
                Some("scan") => local::scan(&dir, &cli, &checks),
                Some("review") => local::review(&dir, &cli),
                _ => {
                    eprintln!("a local collection takes `test`, `scan` and `review`\n{USAGE}");
                    ExitCode::FAILURE
                }
            },
            Err(e) => {
                eprintln!("{e}\n{USAGE}");
                ExitCode::FAILURE
            }
        };
    }

    if let Some(problem) = public_misuse(&cli) {
        eprintln!("{problem}\n{USAGE}");
        return ExitCode::FAILURE;
    }
    let manifest = match Manifest::load(&root.join("corpus").join("manifest.toml")) {
        Ok(manifest) => manifest,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let dir = corpus_dir(&root);

    match cli.command.as_deref() {
        Some("fetch") => match fetch::run(&manifest, &dir, |entry| cli.wanted(entry)) {
            Ok(fetched) => {
                println!("corpus: {fetched} file(s) fetched into {}", dir.display());
                ExitCode::SUCCESS
            }
            Err(errors) => {
                eprintln!("corpus fetch failed for {} file(s):", errors.len());
                for e in errors {
                    eprintln!("  - {e}");
                }
                ExitCode::FAILURE
            }
        },
        Some("test") => {
            let interop = cli.flag("--interop").then(|| {
                let tools = interop::Tools::from_env(&root);
                Interop {
                    // Absolute: the readers run in it, and in the corpus cache.
                    dir: interop::absolute(
                        &std::env::var_os("INTEROP_DIR")
                            .map_or_else(|| root.join("target").join("interop"), PathBuf::from),
                    ),
                    peers: pixel_parity::Peers::find(&tools, &root),
                    encoded_peers: encoded::Peers::find(&tools, &root, &manifest.decoded_tolerance),
                    transcode_peers: transcode_peers::Peers::find(
                        &tools,
                        &root,
                        &transcode_image::TARGETS.map(|(_, uid)| uid),
                        &manifest.decoded_tolerance,
                    ),
                    refragment_peers: refragment::Peers::find(&tools, &root),
                    tolerances: manifest.decoded_tolerance.clone(),
                    expected: manifest.decoded.clone(),
                    tools,
                }
            });
            let options = TestOptions { interop, ..options };
            test(
                &manifest,
                &dir,
                |entry| cli.wanted(entry),
                &options,
                &checks,
            )
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// What is wrong with the options of a command on the public corpus: one only a local collection
/// takes.
fn public_misuse(cli: &Cli) -> Option<String> {
    cli.any_of(&LOCAL_TEST)
        .or_else(|| cli.any_of(&REVIEW))
        .map(|option| format!("{option} is for a local collection (--dir PATH or --local)"))
}

/// What is wrong with the options of a command on a local collection: one the command does not
/// take, or one it needs and lacks.
fn local_misuse(cli: &Cli) -> Option<String> {
    let command = cli.command.as_deref().unwrap_or_default();
    let refused: &[&str] = match command {
        "test" => &["--interop", "--select", "--note", "--class", "--force"],
        "scan" => &[
            "--parity",
            "--interop",
            "--dciodvfy",
            "--report",
            "--readable",
            "--unreviewed",
            "--groups",
            "--groups-all",
            "--select",
            "--note",
            "--class",
            "--force",
        ],
        "review" => &[
            "--parity",
            "--interop",
            "--dciodvfy",
            "--report",
            "--readable",
            "--unreviewed",
            "--groups",
            "--groups-all",
            "--only",
            "--jobs",
        ],
        _ => &[],
    };
    if let Some(option) = cli.any_of(refused) {
        return Some(format!("{command} takes no {option}"));
    }
    if command == "test" && cli.flag("--groups") && cli.flag("--groups-all") {
        return Some("--groups and --groups-all: give one".to_owned());
    }
    if command == "review" {
        if cli.filter.is_some() {
            return Some("review selects entries with --select GLOB, not a filter".to_owned());
        }
        if cli.select.is_none() || cli.note.is_none() {
            return Some("review needs --select GLOB and --note TEXT".to_owned());
        }
    }
    None
}

fn workspace_root() -> PathBuf {
    // The harness lives at <root>/corpus/harness.
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the harness is nested two levels under the workspace root")
        .to_path_buf()
}

/// What a run is asked to do beyond the checks it makes.
pub struct TestOptions {
    pub parity: bool,
    pub report: bool,
    dcmdump: String,
    /// DCMTK's `dcm2json`, for the DICOM JSON Model's parity.
    dcm2json: String,
    /// The `dcmkit` binary, for `dump --raw`.
    pub dcmkit: PathBuf,
    /// Where to keep the files written, and what reads them, under `--interop`.
    interop: Option<Interop>,
    /// dciodvfy, to compare the validator's findings with, under `--dciodvfy` where it starts.
    pub dciodvfy: Option<String>,
}

impl TestOptions {
    /// The same options without `--report`, so that the checks compare against the manifest
    /// (a local run has no `--interop`).
    fn comparing(&self) -> TestOptions {
        TestOptions {
            parity: self.parity,
            report: false,
            dcmdump: self.dcmdump.clone(),
            dcm2json: self.dcm2json.clone(),
            dcmkit: self.dcmkit.clone(),
            interop: None,
            dciodvfy: self.dciodvfy.clone(),
        }
    }
}

struct Interop {
    dir: PathBuf,
    tools: interop::Tools,
    /// The decoders the decoded frames are compared with (`pixel_parity`), or what is missing.
    peers: Result<pixel_parity::Peers, String>,
    /// What decodes the images encoded (`encoded`), as far as it is there.
    encoded_peers: encoded::Peers,
    /// What decodes the results of transcoding the images (`transcode_peers`), as far as it is there.
    transcode_peers: transcode_peers::Peers,
    /// What reads the images cut into more fragments (`refragment`), or what is missing.
    refragment_peers: Result<refragment::Peers, String>,
    /// `[decoded_tolerance]` of the manifest.
    tolerances: std::collections::BTreeMap<String, manifest::Tolerance>,
    /// `[decoded."<file id>"]` of the manifest.
    expected: std::collections::BTreeMap<String, manifest::DecodedExpect>,
}

/// Everything the checks count over the files of a run.
pub struct State {
    tally: Tally,
    transcoded: TranscodeTally,
    json: JsonTally,
    edits: edit::Tally,
    deidentified: deid::Run,
    structured: deid::Run,
    validated: validate::Run,
    pixels: pixels::Tally,
    rendered: render::Tally,
    decoded_frames: pixel_parity::Tally,
    encoded: encoded::Findings,
    transcoded_images: transcode_image::Findings,
    refragmented: refragment::Tally,
    decoded: DecodedTally,
    dcm2json: Dcm2jsonTally,
    dciodvfy: dciodvfy::Tally,
    raw: raw_dump::Tally,
    /// What each check made of the file, in the order they ran, for a local run's readable
    /// report (`--readable`).
    trace: Vec<Step>,
    /// Whether to keep the `trace`: a local run's, not the public one's.
    record: bool,
    /// Of the file, where it read.
    transfer_syntax: Option<String>,
    /// What the stages that start peers made of the next file, if `test` did them ahead
    /// (`precompute_peer_stages`); `check_entry` takes it, and does the stages itself if it is not there.
    peer_stages: Option<PeerStages>,
    /// The file's validation findings of severity warning or error, each once, as a local run's
    /// groups list them (`validate::folded`); kept where the trace is.
    findings: BTreeSet<String>,
}

/// What one check of one file came to: the problems it found, none when the file passed it.
#[derive(Debug, Clone)]
pub struct Step {
    /// The check's name, as the readable report labels it.
    pub check: &'static str,
    /// The problems of this check, as the run lists them.
    pub problems: Vec<String>,
    /// What the check saw, where that is worth a word when it passed.
    pub detail: Option<String>,
    /// The check passed because the manifest records the difference it saw.
    pub recorded: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            tally: Tally::default(),
            transcoded: TranscodeTally::default(),
            json: JsonTally::default(),
            edits: edit::Tally::default(),
            deidentified: deid::Run::default(),
            structured: deid::Run::clean_structured_content(),
            validated: validate::Run::default(),
            pixels: pixels::Tally::default(),
            rendered: render::Tally::default(),
            decoded_frames: pixel_parity::Tally::default(),
            encoded: encoded::Findings::default(),
            transcoded_images: transcode_image::Findings::default(),
            refragmented: refragment::Tally::default(),
            decoded: DecodedTally::default(),
            dcm2json: Dcm2jsonTally::default(),
            dciodvfy: dciodvfy::Tally::default(),
            raw: raw_dump::Tally::default(),
            trace: Vec::new(),
            record: false,
            transfer_syntax: None,
            peer_stages: None,
            findings: BTreeSet::new(),
        }
    }
}

impl State {
    /// Records that `check` found the problems of `all` after the first `mark`, and moves `mark`
    /// past them.
    fn step(
        &mut self,
        check: &'static str,
        all: &[String],
        mark: &mut usize,
        detail: impl FnOnce() -> Option<String>,
    ) {
        // Only a run that asks for the readable report keeps them.
        if !self.record {
            return;
        }
        let problems = all.get(*mark..).unwrap_or_default().to_vec();
        *mark = all.len();
        self.trace.push(Step {
            check,
            problems,
            detail: detail(),
            recorded: false,
        });
    }

    /// The counts of files by category.
    pub fn into_tally(self) -> Tally {
        self.tally
    }
}

/// What the checks that start the processes of peers, or spend much time on one image, made of
/// one file: the comparison of the decoded frames, the encoded frames, and the images transcoded to
/// the compressed transfer syntaxes. Kept small, the frames they work on are dropped, so that the
/// findings of all the files can wait for the serial run over them (`precompute_peer_stages`).
#[derive(Default)]
struct PeerStages {
    /// `decoded frames`, for a file that has a comparison.
    decoded: Option<pixel_parity::Findings>,
    /// `encoded frames`.
    encoded: Option<encoded::Findings>,
    /// `transcoded images`.
    images: Option<transcode_image::Findings>,
    /// Why they stopped, if one panicked: that is the file's problem, not the run's.
    panicked: Option<String>,
}

/// Does the stages of [`PeerStages`] that `checks` selects on the file of `outcome`, which is at
/// `path`, and whose entry is `entry`. Each stage is what it was in `check_entry`, with the same
/// input and peers: the names of the files the peers work on are those of the entry's hash, so that
/// files that are done at once do not meet.
fn peer_stages(
    entry: &Entry,
    path: &Path,
    outcome: &Outcome<'_>,
    options: &TestOptions,
    checks: &Checks,
) -> PeerStages {
    let mut stages = PeerStages::default();
    let Outcome::Parsed(file) = outcome else {
        return stages;
    };
    if checks.has("decoded")
        && let Some(Interop {
            peers: Ok(peers),
            tolerances,
            expected,
            ..
        }) = &options.interop
    {
        stages.decoded = pixel_parity::run(
            entry,
            file,
            path,
            peers,
            (tolerances, expected.get(&entry.id)),
        );
    }
    if checks.has("encoded") {
        let interop = options.interop.as_ref();
        stages.encoded = Some(encoded::run(
            entry,
            file,
            interop.map(|interop| &interop.encoded_peers),
        ));
    }
    if checks.has("transcode-images") {
        let peers = options.interop.as_ref().map(|interop| {
            let stem = &entry.sha256[..entry.sha256.len().min(16)];
            (&interop.transcode_peers, stem)
        });
        stages.images = Some(transcode_image::run(file, peers));
    }
    stages
}

/// The [`PeerStages`] of each of `entries`, in the order of `entries`, with several files at
/// once (`interop::workers`), which is where a run spends most of its time: the peers are started
/// and waited for, and the library encodes and transcodes each image, for every file but one after
/// the other. Each worker reads the file, does the stages, and keeps the findings only, so that no more
/// than one image per worker is in memory. A file that is not in the cache, or is corrupt, has no
/// stages here: the run that follows reports it. The processes of the peers at once are bounded
/// by `interop::peer_process`.
fn precompute_peer_stages(
    entries: &[&Entry],
    dir: &Path,
    options: &TestOptions,
    checks: &Checks,
) -> Vec<Option<PeerStages>> {
    if !["decoded", "encoded", "transcode-images"]
        .into_iter()
        .any(|check| checks.has(check))
    {
        return entries.iter().map(|_| None).collect();
    }
    interop::parallel_catching(entries, |entry| {
        let path = fetch::cached(dir, &entry.sha256);
        let bytes = std::fs::read(&path)
            .ok()
            .filter(|bytes| fetch::sha256_hex(bytes) == entry.sha256)?;
        let outcome = check::read(&bytes, entry.read);
        Some(peer_stages(entry, &path, &outcome, options, checks))
    })
    .into_iter()
    .map(|result| match result {
        Ok(stages) => stages,
        Err(why) => Some(PeerStages {
            panicked: Some(why),
            ..PeerStages::default()
        }),
    })
    .collect()
}

/// Runs the checks `checks` selects on one file, `bytes`, whose entry says what it must do and
/// which is at `path`. Counts into `state`; returns the problems, and puts the report's lines
/// for the file, under `--report`, into `lines`.
#[allow(clippy::too_many_arguments)]
pub fn check_entry(
    entry: &Entry,
    path: &Path,
    bytes: &[u8],
    options: &TestOptions,
    checks: &Checks,
    state: &mut State,
    outputs: Option<&mut interop::Outputs>,
    lines: &mut Vec<String>,
) -> Vec<String> {
    let outcome = check::read(bytes, entry.read);
    let mut problems = if options.report || !checks.has("parse") {
        Vec::new()
    } else {
        check::check(entry, bytes, &outcome)
    };
    let mut mark = 0;
    state.transfer_syntax = match &outcome {
        Outcome::Parsed(file) => check::transfer_syntax_keyword(file).map(str::to_owned),
        Outcome::Failed(..) => None,
    };
    if checks.has("parse") {
        let detail = || match &outcome {
            Outcome::Parsed(file) => {
                let warnings = file.warnings.len();
                format!(
                    "reads, {warnings} conformance warning{}",
                    if warnings == 1 { "" } else { "s" }
                )
            }
            Outcome::Failed(variant, message) => format!("does not read ({variant}: {message})"),
        };
        state.step("parse", &problems, &mut mark, || Some(detail()));
    }
    if let Outcome::Parsed(file) = &outcome
        && !options.report
        && checks.has("recover")
        && entry.class == Class::Good
        && entry.read == ReadMode::Part10
    {
        problems.extend(recover::check(bytes, file, &entry.sha256));
        state.step("recovering read", &problems, &mut mark, || None);
    }
    if !options.report {
        if checks.has("edit") {
            let findings = edit::check(bytes, &entry.sha256);
            state.edits.count(&findings);
            problems.extend(findings.problems);
            state.step("edit", &problems, &mut mark, || None);
        }
        // A file of a local collection that is known not to read is no input for the
        // de-identification, which refuses it, unless its entry states how (`expect.deid`, as
        // the public corpus states each refusal).
        let refused = entry.expect.deid.as_ref().map(|deid| deid.refused);
        let unread = entry.source.is_empty()
            && matches!(entry.expect.parse, ParseExpect::Error { .. })
            && refused.is_none();
        if checks.has("deid") && !unread {
            let raw = entry.read == ReadMode::Raw;
            problems.extend(state.deidentified.check(bytes, raw, refused));
            problems.extend(state.structured.check(bytes, raw, refused));
            state.step("de-identification", &problems, &mut mark, || None);
        }
    }
    if checks.has("validate") {
        let validation = validate::run(bytes);
        if state.record
            && let validate::Outcome::Validated(_, findings) = &validation
        {
            state.findings = findings.iter().map(validate::folded).collect();
        }
        if options.report {
            lines.push(format!(
                "VALIDATE\t{}\t{}",
                entry.id,
                validation.describe(entry)
            ));
        } else {
            problems.extend(state.validated.check(entry, &validation));
        }
        state.step("validate", &problems, &mut mark, || None);
    }
    if let Outcome::Parsed(file) = &outcome
        && checks.has("pixels")
    {
        let findings = pixels::run(file, bytes, entry.read);
        let found = state.pixels.check(entry, &findings);
        if options.report {
            lines.push(format!("PIXELS\t{}\t{}", entry.id, findings.describe()));
        } else {
            problems.extend(found);
        }
        state.step("pixel data", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }
    if let Outcome::Parsed(file) = &outcome
        && checks.has("render")
    {
        let id = Some(entry.id.as_str()).filter(|_| !entry.source.is_empty());
        let findings = render::run(file, id);
        state.rendered.count(&findings);
        if options.report {
            lines.push(format!("RENDER\t{}\t{}", entry.id, findings.describe()));
        } else {
            problems.extend(findings.problems.iter().cloned());
        }
        state.step("rendered frames", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }
    let stages = state
        .peer_stages
        .take()
        .unwrap_or_else(|| peer_stages(entry, path, &outcome, options, checks));
    if let Some(why) = &stages.panicked {
        problems.push(format!("the comparison with the peers panicked: {why}"));
    }
    if let Some(findings) = stages.decoded {
        state.decoded_frames.count(&findings);
        if options.report {
            lines.push(format!("DECODED\t{}\t{}", entry.id, findings.describe()));
        } else {
            problems.extend(findings.problems.iter().cloned());
        }
        state.step("decoded frames", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }
    if let Some(findings) = stages.encoded {
        state.encoded.count(&findings);
        if options.report {
            lines.push(format!("ENCODED\t{}\t{}", entry.id, findings.describe()));
        } else {
            problems.extend(findings.problems.iter().cloned());
        }
        state.step("encoded frames", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }
    if let Some(findings) = stages.images {
        state.transcoded_images.count(&findings);
        if options.report {
            lines.push(format!("IMAGES\t{}\t{}", entry.id, findings.describe()));
        } else {
            problems.extend(findings.problems.iter().cloned());
        }
        state.step("transcoded images", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }
    // Of the public corpus alone: the frames of an image in a local collection that lack their start
    // marker are no fault of the library, and no entry can state them.
    if let Outcome::Parsed(file) = &outcome
        && checks.has("refragment")
        && !entry.source.is_empty()
        && let Some(findings) = refragment::run(
            entry,
            file,
            path,
            options
                .interop
                .as_ref()
                .and_then(|interop| interop.refragment_peers.as_ref().ok()),
        )
    {
        state.refragmented.count(&findings);
        if options.report {
            lines.push(format!("REFRAGMENT\t{}\t{}", entry.id, findings.describe()));
        } else {
            problems.extend(findings.problems.iter().cloned());
        }
        state.step("frames without a table", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }
    let json_findings = match &outcome {
        Outcome::Parsed(file) if checks.has("json") => Some(json_trip::run(&file.dataset)),
        _ => None,
    };
    if let Some(findings) = &json_findings
        && !options.report
    {
        state.json.count(entry, findings);
        problems.extend(findings.problems.iter().cloned());
        problems.extend(json_expectation(entry, findings));
    }
    if let Some(findings) = &json_findings {
        state.step("DICOM JSON", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }

    let mut sink = interop::Sink::new(outputs, entry);
    let roundtrip = if checks.has("roundtrip") {
        round_trip(entry, &outcome, bytes, options, &mut problems, &mut sink)
    } else {
        None
    };
    if let Some(result) = &roundtrip {
        state.step("round trip", &problems, &mut mark, || {
            Some(result.describe())
        });
        // A difference the manifest records (`expect.roundtrip` skip) is no failure.
        if matches!(entry.expect.roundtrip, Some(RoundTripExpect::Skip { .. }))
            && *result != roundtrip::Outcome::Exact
            && let Some(step) = state.trace.last_mut()
        {
            step.recorded = true;
        }
    }
    if checks.has("transcode")
        && let Some(findings) = transcode_trips(entry, &outcome, bytes, &mut sink)
    {
        if options.report {
            lines.push(format!("TRANSCODE\t{}\t{}", entry.id, findings.describe()));
        } else {
            problems.extend(
                findings
                    .problems
                    .iter()
                    .map(|problem| format!("transcode: {problem}")),
            );
        }
        state.transcoded.count(entry, &findings);
        state.step("transcode", &problems, &mut mark, || {
            Some(findings.describe())
        });
    }
    if let Outcome::Parsed(file) = &outcome {
        problems.extend(interop::dcmkit_conv(entry, file, &mut sink));
        if problems.len() > mark {
            state.step("conversion", &problems, &mut mark, || None);
        }
        if !options.report && checks.has("dump") {
            let finding = raw_dump::check(&options.dcmkit, path, file);
            state.raw.count(&entry.id, &finding);
            problems.extend(
                finding
                    .problem
                    .map(|problem| format!("dcmkit dump --raw: {problem}")),
            );
            state.step("dump --raw", &problems, &mut mark, || None);
        }
    }
    let dump = if options.parity && checks.has("dump") {
        dump_parity(entry, &outcome, path, options, &mut problems)
    } else {
        None
    };
    if let Some(dump) = &dump {
        state.step("dcmdump parity", &problems, &mut mark, || {
            Some(dump.describe())
        });
    }
    if let Some(found) = dump.as_ref().and_then(|dump| dump.decoded.as_ref()) {
        state.decoded.count(&entry.id, found);
    }
    let json_parity = if options.parity && checks.has("dcm2json") {
        dcm2json_parity(entry, &outcome, bytes, path, options, &mut problems)
    } else {
        None
    };
    if let Some(found) = &json_parity {
        state.step("dcm2json parity", &problems, &mut mark, || {
            Some(found.describe())
        });
        state.dcm2json.count(entry, found);
    }
    if let Some(program) = &options.dciodvfy
        && checks.has("dciodvfy")
    {
        let outcome = dciodvfy::check(program, path, bytes);
        if options.report {
            lines.push(format!("DCIODVFY\t{}\t{}", entry.id, outcome.describe()));
        } else {
            problems.extend(outcome.problems());
        }
        state.dciodvfy.count(&entry.id, &outcome);
        state.step("dciodvfy parity", &problems, &mut mark, || {
            Some(outcome.describe())
        });
    }
    if options.report {
        lines.push(report(
            entry,
            &outcome,
            roundtrip.as_ref(),
            dump.as_ref(),
            json_findings.as_ref(),
            json_parity.as_ref(),
        ));
    }
    state.tally.count(entry, &outcome, problems.is_empty());
    problems
}

fn test(
    manifest: &Manifest,
    dir: &Path,
    wanted: impl Fn(&Entry) -> bool,
    options: &TestOptions,
    checks: &Checks,
) -> ExitCode {
    let entries: Vec<&Entry> = manifest.files.iter().filter(|e| wanted(e)).collect();

    let mut failures: Vec<(String, Vec<String>)> = Vec::new();
    let mut state = State::default();
    let mut outputs = match &options.interop {
        Some(interop) => match interop::Outputs::new(&interop.dir) {
            Ok(outputs) => Some(outputs),
            Err(e) => {
                eprintln!("interop: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    // The decoders of the comparison of decoded frames: a run that lacks them says so, and fails
    // only where they are required (CI sets `CI`), as the gate skips the step without them.
    let compares_decoded = checks.has("decoded");
    if compares_decoded
        && let Some(Interop {
            peers: Err(missing),
            ..
        }) = &options.interop
    {
        if std::env::var_os("CI").is_some() {
            failures.push((
                "decoded frames".into(),
                vec![format!(
                    "the reference decoders are required here: {missing}"
                )],
            ));
        } else {
            println!("decoded frames: skipped, as {missing}");
        }
    }
    if checks.has("encoded")
        && let Some(interop) = &options.interop
    {
        for missing in interop.encoded_peers.missing() {
            if std::env::var_os("CI").is_some() {
                failures.push((
                    "encoded frames".into(),
                    vec![format!(
                        "the reference decoders are required here: {missing}"
                    )],
                ));
            } else {
                println!("encoded frames: a peer is skipped, as {missing}");
            }
        }
    }
    if checks.has("transcode-images")
        && let Some(interop) = &options.interop
    {
        for missing in interop.transcode_peers.missing() {
            if std::env::var_os("CI").is_some() {
                failures.push((
                    "transcoded images".into(),
                    vec![format!(
                        "the reference decoders are required here: {missing}"
                    )],
                ));
            } else {
                println!("transcoded images: a peer is skipped, as {missing}");
            }
        }
    }
    if checks.has("refragment")
        && let Some(Interop {
            refragment_peers: Err(missing),
            ..
        }) = &options.interop
    {
        if std::env::var_os("CI").is_some() {
            failures.push((
                "frames without a table".into(),
                vec![format!("the peers are required here: {missing}")],
            ));
        } else {
            println!("frames without a table: the peers are skipped, as {missing}");
        }
    }
    let mut ahead = precompute_peer_stages(&entries, dir, options, checks).into_iter();
    for entry in &entries {
        state.peer_stages = ahead.next().flatten();
        let path = fetch::cached(dir, &entry.sha256);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) if fetch::sha256_hex(&bytes) == entry.sha256 => bytes,
            _ => {
                failures.push((
                    entry.id.clone(),
                    vec!["not in the cache (or corrupt): run `cargo xtask corpus fetch`".into()],
                ));
                continue;
            }
        };
        let mut lines = Vec::new();
        let problems = check_entry(
            entry,
            &path,
            &bytes,
            options,
            checks,
            &mut state,
            outputs.as_mut(),
            &mut lines,
        );
        for line in lines {
            println!("{line}");
        }
        if !problems.is_empty() {
            failures.push((entry.id.clone(), problems));
        }
    }

    state.tally.print(entries.len());
    if checks.has("transcode") {
        state.transcoded.print();
    }
    if !options.report {
        if checks.has("json") {
            state.json.print();
        }
        if checks.has("edit") {
            state.edits.print();
        }
        if checks.has("deid") {
            state.deidentified.print();
            state.structured.print();
        }
        if checks.has("validate") {
            state.validated.print();
        }
        if checks.has("pixels") {
            state.pixels.print();
        }
        if checks.has("render") {
            state.rendered.print();
        }
        if matches!(&options.interop, Some(Interop { peers: Ok(_), .. })) && compares_decoded {
            state.decoded_frames.print();
        }
        if checks.has("encoded") {
            state.encoded.print();
        }
        if checks.has("transcode-images") {
            state.transcoded_images.print();
        }
        if checks.has("refragment") {
            state.refragmented.print();
        }
        if checks.has("dump") {
            state.raw.print();
        }
    }
    if options.parity && checks.has("dump") {
        state.decoded.print();
    }
    if options.parity && checks.has("dcm2json") {
        state.dcm2json.print();
    }
    if options.dciodvfy.is_some() {
        state.dciodvfy.print();
    }
    // What the run found about the corpus as a whole means something only if it ran every check
    // on every file.
    let whole = entries.len() == manifest.files.len() && checks.is_all();
    if whole && !options.report {
        let vacuous = state.edits.vacuous();
        if !vacuous.is_empty() {
            failures.push(("edit check".into(), vacuous));
        }
        let mut vacuous = state.deidentified.vacuous();
        vacuous.extend(state.structured.vacuous());
        if !vacuous.is_empty() {
            failures.push(("de-identification".into(), vacuous));
        }
        let vacuous = state.validated.vacuous();
        if !vacuous.is_empty() {
            failures.push(("validation".into(), vacuous));
        }
        let vacuous = state.pixels.vacuous();
        if !vacuous.is_empty() {
            failures.push(("pixel data".into(), vacuous));
        }
        let vacuous = state.rendered.vacuous();
        if !vacuous.is_empty() {
            failures.push(("rendered frames".into(), vacuous));
        }
        let vacuous = state.encoded.vacuous();
        if !vacuous.is_empty() {
            failures.push(("encoded frames".into(), vacuous));
        }
        let vacuous = state.transcoded_images.vacuous();
        if !vacuous.is_empty() {
            failures.push(("transcoded images".into(), vacuous));
        }
        let peers = matches!(
            &options.interop,
            Some(Interop {
                refragment_peers: Ok(_),
                ..
            })
        );
        let vacuous = state.refragmented.vacuous(peers);
        if !vacuous.is_empty() {
            failures.push(("frames without a table".into(), vacuous));
        }
        let vacuous = state.raw.vacuous();
        if !vacuous.is_empty() {
            failures.push(("dcmkit dump --raw".into(), vacuous));
        }
        if matches!(&options.interop, Some(Interop { peers: Ok(_), .. })) && compares_decoded {
            let vacuous = state.decoded_frames.vacuous();
            if !vacuous.is_empty() {
                failures.push(("decoded frames".into(), vacuous));
            }
        }
        let stale = state.decoded.stale();
        if options.parity && !stale.is_empty() {
            failures.push(("decoded dump parity".into(), stale));
        }
        let stale = state.dcm2json.stale();
        if options.parity && !stale.is_empty() {
            failures.push(("dcm2json parity".into(), stale));
        }
    }
    // The dciodvfy comparison's exemptions mean something over every file, whatever other checks
    // ran.
    if entries.len() == manifest.files.len() && options.dciodvfy.is_some() && !options.report {
        let stale = state.dciodvfy.stale();
        if !stale.is_empty() {
            failures.push(("dciodvfy parity".into(), stale));
        }
    }
    if checks.has("originals") {
        failures.extend(originals::run(manifest, &entries, dir, options.report));
    }
    // After every file, so that the DICOMDIRs join the outputs the readers read.
    if checks.has("fileset") {
        failures.extend(fileset::run(
            manifest,
            &entries,
            dir,
            &workspace_root().join("target").join("corpus-fileset"),
            outputs.as_mut(),
            options.report,
        ));
    }
    if let (Some(outputs), Some(interop)) = (&outputs, &options.interop) {
        failures.extend(interop::read_all(
            outputs,
            &interop.tools,
            &interop::absolute(dir),
            whole,
            options.report,
        ));
    }
    if failures.is_empty() {
        println!("corpus OK: {} file(s)", entries.len());
        ExitCode::SUCCESS
    } else {
        eprintln!("\ncorpus failures ({}):", failures.len());
        for (id, problems) in &failures {
            eprintln!("  {id}");
            for p in problems {
                eprintln!("    - {p}");
            }
        }
        ExitCode::FAILURE
    }
}

/// What is wrong with the JSON trip's outcome against the entry's `expect.json`: every file with
/// an element the lossless encoding loses data of is listed, and a listed one that now trips
/// exactly fails until its entry is updated.
fn json_expectation(entry: &Entry, findings: &json_trip::Findings) -> Option<String> {
    let expected = match &entry.expect.json {
        None => json_trip::Outcome::Exact,
        Some(JsonExpect::Lossy { .. }) => json_trip::Outcome::Lossy,
        Some(JsonExpect::Skip { .. }) => json_trip::Outcome::Skip,
    };
    (findings.outcome() != expected).then(|| {
        format!(
            "DICOM JSON: the trip is {}, not {expected:?} as the manifest expects; set \
             expect.json from --report",
            findings.describe()
        )
    })
}

/// Writes the file back where the entry asks, or for the report (REQ-PARSE-0009). Returns the
/// outcome when it ran.
fn round_trip(
    entry: &Entry,
    outcome: &Outcome<'_>,
    bytes: &[u8],
    options: &TestOptions,
    problems: &mut Vec<String>,
    sink: &mut interop::Sink<'_>,
) -> Option<roundtrip::Outcome> {
    let Outcome::Parsed(file) = outcome else {
        return None;
    };
    // A bare data set has no Part-10 header to reproduce.
    if entry.read == ReadMode::Raw || (entry.expect.roundtrip.is_none() && !options.report) {
        return None;
    }
    let (result, kept) = roundtrip::run(bytes, file, sink);
    if !options.report {
        // What the round trip keeps, a conformant write drops (#179).
        problems.extend(roundtrip::dropped(file, &kept).map(|problem| format!("write: {problem}")));
        match (&entry.expect.roundtrip, &result) {
            (Some(RoundTripExpect::Exact(_)), result) if *result != roundtrip::Outcome::Exact => {
                problems.push(format!("round trip: {}", result.describe()));
            }
            (Some(RoundTripExpect::Skip { .. }), roundtrip::Outcome::Exact) => {
                problems.push("round trip now exact: replace the skip with \"exact\"".into());
            }
            _ => {}
        }
    }
    Some(result)
}

/// Takes the file through every pair of uncompressed transfer syntaxes where the entry says it
/// writes back byte for byte (REQ-PARSE-0010).
fn transcode_trips(
    entry: &Entry,
    outcome: &Outcome<'_>,
    bytes: &[u8],
    sink: &mut interop::Sink<'_>,
) -> Option<transcode::Findings> {
    let Outcome::Parsed(file) = outcome else {
        return None;
    };
    if !matches!(entry.expect.roundtrip, Some(RoundTripExpect::Exact(_))) {
        return None;
    }
    transcode::run(bytes, file, sink)
}

/// Compares our listing with DCMTK's where the entry asks, or for the report. Returns the
/// comparison's result when it ran.
fn dump_parity(
    entry: &Entry,
    outcome: &Outcome<'_>,
    path: &Path,
    options: &TestOptions,
    problems: &mut Vec<String>,
) -> Option<Dump> {
    let Outcome::Parsed(file) = outcome else {
        return None;
    };
    if entry.expect.dump.is_none() && !options.report {
        return None;
    }
    let corrections = match entry.class {
        Class::Good => parity::Corrections::None,
        Class::Bad => parity::Corrections::Allowed,
    };
    // DCMTK prints text as it is stored unless told to convert it: so do we, here.
    let undecoded = Listing::file(file).undecoded().to_string();
    let result = parity::dcmtk_dump(&options.dcmdump, path).and_then(|theirs| {
        parity::compare(&undecoded, &theirs, corrections, parity::Text::Undecoded)
    });
    if !options.report {
        match (&entry.expect.dump, &result) {
            (Some(DumpExpect::Parity(_)), Err(diff)) => {
                problems.push(format!("dump parity: {diff}"));
            }
            (Some(DumpExpect::Skip { .. }), Ok(())) => {
                problems.push("dump parity now holds: replace the skip with \"parity\"".into());
            }
            _ => {}
        }
    }
    // The decoded listing, `dcmkit dump`'s default, against `dcmdump +U8`: where the undecoded
    // listings are at parity, since it leaves to that comparison what it has compared.
    let decoded = result.is_ok().then(|| {
        let ours = Listing::file(file).to_string();
        match parity::dcmtk_dump_utf8(&options.dcmdump, path) {
            Ok(theirs) => parity::compare_decoded(&ours, &undecoded, &theirs, corrections),
            Err(e) => parity::Decoded::Differs(e),
        }
    });
    if let Some(parity::Decoded::Differs(diff)) = &decoded
        && !options.report
    {
        problems.push(format!("decoded dump parity (dcmdump +U8): {diff}"));
    }
    Some(Dump { result, decoded })
}

/// Compares our DICOM JSON with `dcm2json`'s, for the entry's `expect.dcm2json` or the report.
/// Returns the comparison's result when it ran: on every file that parses.
fn dcm2json_parity(
    entry: &Entry,
    outcome: &Outcome<'_>,
    bytes: &[u8],
    path: &Path,
    options: &TestOptions,
    problems: &mut Vec<String>,
) -> Option<json_parity::Outcome> {
    let Outcome::Parsed(file) = outcome else {
        return None;
    };
    let corrections = match entry.class {
        Class::Good => parity::Corrections::None,
        Class::Bad => parity::Corrections::Allowed,
    };
    let result = json_parity::check(&options.dcm2json, file, bytes, path, corrections);
    if !options.report {
        match (&entry.expect.dcm2json, &result) {
            (None, json_parity::Outcome::Differs(diff)) => {
                problems.push(format!("dcm2json parity: {diff}"));
            }
            (Some(_), json_parity::Outcome::Parity | json_parity::Outcome::Exempt(..)) => {
                problems.push(format!(
                    "dcm2json parity now holds ({}): remove the skip",
                    result.describe()
                ));
            }
            _ => {}
        }
    }
    Some(result)
}

/// What the comparisons with DCMTK's `dcm2json` came to, over all files.
#[derive(Default)]
struct Dcm2jsonTally {
    parity: usize,
    differs: usize,
    skipped: usize,
    /// The files each exemption excused, by its index in `json_parity::EXEMPTIONS`, with
    /// DCMTK's reason.
    exempt: [Vec<(String, String)>; json_parity::EXEMPTIONS.len()],
}

impl Dcm2jsonTally {
    fn count(&mut self, entry: &Entry, outcome: &json_parity::Outcome) {
        match outcome {
            json_parity::Outcome::Parity => self.parity += 1,
            json_parity::Outcome::Differs(_) if entry.expect.dcm2json.is_some() => {
                self.skipped += 1;
            }
            json_parity::Outcome::Differs(_) => self.differs += 1,
            json_parity::Outcome::Exempt(exemption, reason) => {
                if let Some(index) = json_parity::EXEMPTIONS.iter().position(|e| e == exemption) {
                    self.exempt[index].push((entry.id.clone(), reason.clone()));
                }
            }
        }
    }

    fn print(&self) {
        println!(
            "DICOM JSON Model against dcm2json: {} file(s) at parity, {} differ, {} skipped \
             (expect.dcm2json), {} that dcm2json refuses:",
            self.parity,
            self.differs,
            self.skipped,
            self.exempt.iter().map(Vec::len).sum::<usize>()
        );
        for (exemption, files) in json_parity::EXEMPTIONS.iter().zip(&self.exempt) {
            println!("  {} exempt as {}", files.len(), exemption.name);
            for (id, reason) in files {
                println!("    {id}: {reason}");
            }
        }
    }

    /// The failures for the exemptions that excused no file, in a run over the whole corpus.
    fn stale(&self) -> Vec<String> {
        json_parity::EXEMPTIONS
            .iter()
            .zip(&self.exempt)
            .filter(|(_, files)| files.is_empty())
            .map(|(exemption, _)| {
                format!(
                    "the dcm2json comparison's exemption \"{}\" no longer holds: no file of the \
                     corpus needs it; remove it",
                    exemption.name
                )
            })
            .collect()
    }
}

/// What the comparisons with DCMTK's listing came to.
struct Dump {
    /// Of the undecoded listing with `dcmdump`'s.
    result: Result<(), String>,
    /// Of the decoded listing with `dcmdump +U8`'s, where the undecoded ones are at parity.
    decoded: Option<parity::Decoded>,
}

impl Dump {
    /// For the report's dump column.
    fn describe(&self) -> String {
        match (&self.result, &self.decoded) {
            (Err(diff), _) => format!("differs: {}", diff.replace('\n', " | ")),
            (Ok(()), None | Some(parity::Decoded::Parity)) => "parity".to_owned(),
            (Ok(()), Some(parity::Decoded::Exempt(exemption, reason))) => {
                format!("parity, decoded exempt ({}): {reason}", exemption.name)
            }
            (Ok(()), Some(parity::Decoded::Differs(diff))) => {
                format!("parity, decoded differs: {}", diff.replace('\n', " | "))
            }
        }
    }
}

/// What the decoded comparisons came to, over all files.
#[derive(Default)]
struct DecodedTally {
    parity: usize,
    differs: usize,
    /// The files each exemption excused, by its index in `parity::EXEMPTIONS`, with DCMTK's
    /// reason.
    exempt: [Vec<(String, String)>; parity::EXEMPTIONS.len()],
}

impl DecodedTally {
    fn count(&mut self, id: &str, decoded: &parity::Decoded) {
        match decoded {
            parity::Decoded::Parity => self.parity += 1,
            parity::Decoded::Differs(_) => self.differs += 1,
            parity::Decoded::Exempt(exemption, reason) => {
                if let Some(index) = parity::EXEMPTIONS.iter().position(|e| e == exemption) {
                    self.exempt[index].push((id.to_owned(), reason.clone()));
                }
            }
        }
    }

    fn print(&self) {
        println!(
            "decoded listing against dcmdump +U8: {} file(s) at parity, {} differ, {} that \
             dcmdump +U8 refuses to convert:",
            self.parity,
            self.differs,
            self.exempt.iter().map(Vec::len).sum::<usize>()
        );
        for (exemption, files) in parity::EXEMPTIONS.iter().zip(&self.exempt) {
            println!("  {} exempt as {}", files.len(), exemption.name);
            for (id, reason) in files {
                println!("    {id}: {reason}");
            }
        }
    }

    /// The failures for the exemptions that excused no file, in a run over the whole corpus.
    fn stale(&self) -> Vec<String> {
        parity::EXEMPTIONS
            .iter()
            .zip(&self.exempt)
            .filter(|(_, files)| files.is_empty())
            .map(|(exemption, _)| {
                format!(
                    "the decoded comparison's exemption \"{}\" no longer holds: no file of the \
                     corpus needs it; remove it",
                    exemption.name
                )
            })
            .collect()
    }
}

/// One line per file of what it did, as manifest fields.
fn report(
    entry: &Entry,
    outcome: &Outcome<'_>,
    roundtrip: Option<&roundtrip::Outcome>,
    dump: Option<&Dump>,
    json: Option<&json_trip::Findings>,
    dcm2json: Option<&json_parity::Outcome>,
) -> String {
    let transfer_syntax = match outcome {
        Outcome::Parsed(file) => check::transfer_syntax_keyword(file).unwrap_or("?"),
        Outcome::Failed(_, message) => message,
    };
    let dump = dump.map_or_else(|| "-".to_owned(), Dump::describe);
    let roundtrip = roundtrip.map_or_else(|| "-".to_owned(), roundtrip::Outcome::describe);
    // How many conformance warnings reading accepted (REQ-ENC-0009).
    let warnings = match outcome {
        Outcome::Parsed(file) => file.warnings.len().to_string(),
        Outcome::Failed(..) => "-".to_owned(),
    };
    let json = json.map_or_else(|| "-".to_owned(), json_trip::Findings::describe);
    let dcm2json = dcm2json.map_or_else(
        || "-".to_owned(),
        |outcome| outcome.describe().replace('\n', " | "),
    );
    format!(
        "REPORT\t{}\t{}\t{transfer_syntax}\t{dump}\t{roundtrip}\t{warnings}\t{json}\t{dcm2json}",
        entry.id,
        outcome.describe()
    )
}

/// What the transcoding trips came to, over all files.
#[derive(Default)]
struct TranscodeTally {
    files: usize,
    identical: usize,
    through_implicit: usize,
    refused: usize,
    directories_converted: usize,
    /// The files whose data-set Group Lengths were wrong and come back corrected, and which.
    corrected: Vec<(String, Vec<String>)>,
}

impl TranscodeTally {
    fn count(&mut self, entry: &Entry, findings: &transcode::Findings) {
        self.files += 1;
        self.identical += findings.identical;
        self.through_implicit += findings.through_implicit;
        self.refused += findings.refused;
        self.directories_converted += findings.directories_converted;
        if !findings.corrected_group_lengths.is_empty() {
            self.corrected
                .push((entry.id.clone(), findings.corrected_group_lengths.clone()));
        }
    }

    fn print(&self) {
        println!(
            "transcoded {} file(s) both ways: {} trip(s) byte-identical, {} through Implicit VR \
             with tags, order and values kept and the second trip byte-identical, {} refused \
             (Media Storage Directory), {} Media Storage Directory conversion(s) to Explicit VR \
             Little Endian",
            self.files,
            self.identical,
            self.through_implicit,
            self.refused,
            self.directories_converted
        );
        if !self.corrected.is_empty() {
            println!(
                "{} file(s) had a wrong data-set Group Length, and come back with it corrected, \
                 not identical to the original:",
                self.corrected.len()
            );
            for (id, group_lengths) in &self.corrected {
                println!("  {id}: {}", group_lengths.join(", "));
            }
        }
    }
}

/// What the DICOM JSON Model trips came to, over all files.
#[derive(Default)]
struct JsonTally {
    files: usize,
    lossy: usize,
    skipped: usize,
}

impl JsonTally {
    fn count(&mut self, _: &Entry, findings: &json_trip::Findings) {
        self.files += 1;
        match findings.outcome() {
            json_trip::Outcome::Exact => {}
            json_trip::Outcome::Lossy => self.lossy += 1,
            json_trip::Outcome::Skip => self.skipped += 1,
        }
    }

    fn print(&self) {
        println!(
            "DICOM JSON Model: {} file(s) encoded and decoded back: {} exactly, {} with values \
             the lossless encoding loses (expect.json lossy), {} that decode only without them \
             (expect.json skip)",
            self.files,
            self.files - self.lossy - self.skipped,
            self.lossy,
            self.skipped
        );
    }
}

/// Counts by the categories ADR 0001 §5 derives from the transfer syntax.
#[derive(Default)]
pub struct Tally {
    rows: std::collections::BTreeMap<String, (usize, usize)>,
}

impl Tally {
    /// Adds the counts of `other`.
    pub fn merge(&mut self, other: Tally) {
        for (category, (files, passed)) in other.rows {
            let row = self.rows.entry(category).or_default();
            row.0 += files;
            row.1 += passed;
        }
    }

    fn count(&mut self, entry: &Entry, outcome: &Outcome<'_>, passed: bool) {
        let category = match (entry.class, outcome) {
            (Class::Bad, _) => "known-bad".to_owned(),
            (Class::Good, Outcome::Parsed(file)) => match file.meta.transfer_syntax() {
                Some(ts) if ts.is_encapsulated() => format!("encapsulated {}", ts.uid()),
                Some(ts) if ts.is_deflated() => "deflated".to_owned(),
                Some(_) => "uncompressed".to_owned(),
                None => "unsupported transfer syntax".to_owned(),
            },
            (Class::Good, Outcome::Failed(..)) => "good, known limitation".to_owned(),
        };
        let row = self.rows.entry(category).or_default();
        row.0 += 1;
        row.1 += usize::from(passed);
    }

    pub fn print(&self, total: usize) {
        println!("{:<44} {:>6} {:>6}", "category", "files", "as expected");
        for (category, (files, passed)) in &self.rows {
            let name = match category.strip_prefix("encapsulated ") {
                Some(uid) => format!(
                    "encapsulated: {}",
                    dcmkit::dictionary::uid(uid).map_or(uid, |e| e.keyword)
                ),
                None => category.clone(),
            };
            println!("{name:<44} {files:>6} {passed:>6}");
        }
        println!("{:<44} {total:>6}", "total");
    }
}

#[cfg(test)]
mod tests {
    use super::{Checks, Cli, Dcm2jsonTally, DecodedTally};
    use crate::json_parity::{self, Outcome, UNDECLARED_CHARACTER_SET};
    use crate::manifest::{Class, Dcm2jsonExpect, Entry, Expect, ParseExpect, ReadMode};
    use crate::parity::{Decoded, UNDEFINED_BYTES, UNSUPPORTED_CHARACTER_SET};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    /// The peers' files are named by the first 16 hex digits of the entry's hash, which the files
    /// that are checked at once (`precompute_peer_stages`) must not share.
    #[test]
    fn entries_have_the_names_the_peers_work_under_alone() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../manifest.toml");
        let manifest = crate::manifest::Manifest::load(&path).expect("the manifest loads");
        let mut stems = std::collections::BTreeSet::new();
        for entry in &manifest.files {
            let stem = &entry.sha256[..entry.sha256.len().min(16)];
            assert!(stems.insert(stem), "{} shares its name: {stem}", entry.id);
        }
        assert!(!stems.is_empty());
    }

    #[test]
    fn options_take_their_values_and_leave_the_filter_alone() {
        let cli = Cli::parse(&args(&[
            "test",
            "--dir",
            "x",
            "--only",
            "parse,json",
            "--jobs",
            "3",
            "--report",
            "wg04",
        ]))
        .expect("parses");
        assert_eq!(cli.dir, Some("x".into()));
        assert_eq!(cli.only.as_deref(), Some("parse,json"));
        assert_eq!((cli.jobs, cli.filter.as_deref()), (Some(3), Some("wg04")));
        assert!(cli.is_local() && cli.flag("--report") && !cli.flag("--parity"));
        let dciodvfy = Cli::parse(&args(&["test", "--dciodvfy", "--only", "dciodvfy"]));
        assert!(dciodvfy.is_ok_and(|cli| cli.flag("--dciodvfy")));
        let scan = Cli::parse(&args(&["scan", "--local", "--dciodvfy"])).expect("parses");
        assert!(super::local_misuse(&scan).is_some_and(|m| m.contains("--dciodvfy")));
        let public = Cli::parse(&args(&["test", "--parity", "charset"])).expect("parses");
        assert!(
            !public.is_local(),
            "the variable alone does not make a run local"
        );
        let net = Cli::parse(&args(&["net", "--require-peers", "dcmtk"])).expect("parses");
        assert!(net.flag("--require-peers") && net.filter.as_deref() == Some("dcmtk"));
        for bad in [
            &["test", "--dir"][..],
            &["test", "--jobs", "0"],
            &["test", "--onyl", "parse"],
            &["test", "a", "b"],
        ] {
            assert!(Cli::parse(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_names_known_checks() {
        let all = Checks::parse(None).expect("all");
        assert!(super::CHECKS.iter().all(|check| all.has(check)) && all.is_all());
        let some = Checks::parse(Some("parse, edit")).expect("two");
        assert!(some.has("parse") && some.has("edit") && !some.has("json") && !some.is_all());
        for check in super::CHECKS {
            assert!(Checks::parse(Some(check)).is_ok(), "{check}");
        }
        let err = Checks::parse(Some("parse,nope")).err().expect("unknown");
        assert!(err.contains("nope") && err.contains("dcm2json"), "{err}");
        assert!(Checks::parse(Some(",")).is_err());
    }

    fn entry(id: &str, skip: bool) -> Entry {
        Entry {
            id: id.to_owned(),
            source: "s".to_owned(),
            path: id.to_owned(),
            sha256: String::new(),
            class: Class::Good,
            read: ReadMode::Part10,
            transfer_syntax: None,
            features: Vec::new(),
            note: None,
            expect: Expect {
                parse: ParseExpect::Error {
                    error: "X".to_owned(),
                    issue: None,
                },
                dump: None,
                roundtrip: None,
                json: None,
                dcm2json: skip.then(|| Dcm2jsonExpect {
                    skip: "why".to_owned(),
                    issue: None,
                }),
                validate: None,
                validate_false: None,
                deid: None,
                fileset: None,
                pixels: None,
            },
            reviewed: true,
        }
    }

    #[test]
    fn a_dcm2json_exemption_that_excuses_no_file_is_stale() {
        let mut tally = Dcm2jsonTally::default();
        tally.count(&entry("a", false), &Outcome::Parity);
        tally.count(&entry("b", false), &Outcome::Differs("x".into()));
        tally.count(&entry("c", true), &Outcome::Differs("x".into()));
        assert_eq!((tally.parity, tally.differs, tally.skipped), (1, 1, 1));
        assert_eq!(tally.stale().len(), 2);
        tally.count(
            &entry("d", false),
            &Outcome::Exempt(&UNDECLARED_CHARACTER_SET, "why".into()),
        );
        let stale = tally.stale();
        assert_eq!(stale.len(), 1, "{stale:?}");
        assert!(
            stale[0].contains(json_parity::UNSUPPORTED_CHARACTER_SET.name),
            "{stale:?}"
        );
        tally.count(
            &entry("e", false),
            &Outcome::Exempt(&json_parity::UNSUPPORTED_CHARACTER_SET, "why".into()),
        );
        assert_eq!(tally.stale(), Vec::<String>::new());
        assert_eq!(tally.exempt[0], [("e".to_owned(), "why".to_owned())]);
        assert_eq!(tally.exempt[1], [("d".to_owned(), "why".to_owned())]);
    }

    #[test]
    fn a_decoded_exemption_that_excuses_no_file_is_stale() {
        let mut tally = DecodedTally::default();
        tally.count("a", &Decoded::Parity);
        tally.count("b", &Decoded::Differs("record 0".into()));
        let stale = tally.stale();
        assert_eq!(stale.len(), 2, "{stale:?}");
        assert!(
            stale[0].contains(UNSUPPORTED_CHARACTER_SET.name),
            "{stale:?}"
        );
        assert!(stale[1].contains(UNDEFINED_BYTES.name), "{stale:?}");

        tally.count("c", &Decoded::Exempt(&UNDEFINED_BYTES, "why".into()));
        let stale = tally.stale();
        assert_eq!(stale.len(), 1, "{stale:?}");
        assert!(
            stale[0].contains(UNSUPPORTED_CHARACTER_SET.name),
            "{stale:?}"
        );

        tally.count(
            "d",
            &Decoded::Exempt(&UNSUPPORTED_CHARACTER_SET, "why".into()),
        );
        assert_eq!(tally.stale(), Vec::<String>::new());
        assert_eq!((tally.parity, tally.differs), (1, 1));
        assert_eq!(tally.exempt[0], [("d".to_owned(), "why".to_owned())]);
        assert_eq!(tally.exempt[1], [("c".to_owned(), "why".to_owned())]);
    }
}
