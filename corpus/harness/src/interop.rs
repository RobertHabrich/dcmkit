//! Interoperability (`--interop`): the files this library writes, read by other toolkits.
//!
//! Every file the round trip and the transcoding trips write is kept, and so are files written as
//! `dcmkit conv` writes them, for a sample of the files that transcode: to Deflated Explicit VR
//! Little Endian at every deflate level, and with undefined sequence and item lengths to each
//! uncompressed transfer syntax; and the DICOMDIR of each source's File-set (`fileset`), which
//! has no one original. The outputs are stored by content hash, each with every origin
//! that wrote it, so that identical outputs are read once and reported with all their origins.
//!
//! At the end of the run DCMTK and pydicom read every output: DCMTK's `dcmftest` must recognize it
//! as a Part-10 file (PS3.10 §7.1), DCMTK's `dcmdump` must parse all of it without an error, and
//! pydicom must read it and decode every element at every depth (`interop.py`). A rejection fails
//! the run; a warning is counted, and listed under `--report`.
//!
//! No file is ever excused by name. A rejection does not fail the run in two cases only, each
//! counted in the summary and listed under `--report`:
//! - an [`Exemption`]: a tool's known fault, matched on the tool and a condition of the output,
//!   tracked by an issue, which fails the run once it no longer happens;
//! - an inherited one: the output's corpus original gets the same rejection from the same tool,
//!   as a file written back as it was keeps its defects. Only a rejected output's original is
//!   read.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Instant;

use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::encoding::{DeflateLevel, EncodeOptions, Length, SequenceLength, TransferSyntax};
use dcmkit::object::DicomFile;
use dcmkit::parser::{Token, TokenReader, TranscodeError, WriteError, WriteOptions, transcode};

use crate::manifest::{Class, Entry, ReadMode, RoundTripExpect};
use crate::transcode::{UNCOMPRESSED, name};
use crate::{fetch, roundtrip};

/// The longest command line a batch of file names may take, well under Windows' 32767
/// characters.
const COMMAND_LINE_BUDGET: usize = 24_000;

/// The extension of a kept output.
const EXTENSION: &str = ".dcm";

/// The outputs kept so far: written into one directory, by content hash.
pub struct Outputs {
    dir: PathBuf,
    /// Each output, by its SHA-256.
    files: BTreeMap<String, Kept>,
    /// Outputs handed over, identical ones each time.
    written: usize,
    /// Outputs that could not be stored.
    errors: Vec<String>,
}

/// One output kept.
#[derive(Debug, Default)]
struct Kept {
    /// Every origin that wrote it.
    origins: Vec<Origin>,
    /// Whether it is in Explicit VR Big Endian and holds a UN whose value is items, at any depth,
    /// by our own reading of it: the condition of exemption #176.
    big_endian_un: bool,
}

/// What wrote an output: from which corpus file, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    id: String,
    sha256: String,
    what: String,
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.id, self.what)
    }
}

impl Kept {
    fn origins(&self) -> String {
        let origins: Vec<String> = self.origins.iter().map(Origin::to_string).collect();
        origins.join("; ")
    }
}

impl Outputs {
    /// Keeps outputs in `dir`, created if need be, removing the outputs of an earlier run.
    pub fn new(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // Only what a run writes: the directory may have been named by mistake.
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_output_name(&name) || is_list_name(&name) {
                std::fs::remove_file(entry.path())
                    .map_err(|e| format!("{}: {e}", entry.path().display()))?;
            }
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            files: BTreeMap::new(),
            written: 0,
            errors: Vec::new(),
        })
    }

    /// Keeps `bytes`, written from several corpus files at once as `what` says, `id` naming them
    /// (a source's File-set): no one original to compare a rejection with.
    pub fn keep_written(&mut self, id: &str, what: String, bytes: &[u8]) {
        let origin = Origin {
            id: id.to_owned(),
            sha256: String::new(),
            what,
        };
        self.keep(origin, bytes);
    }

    /// Keeps `bytes`, written by `origin`.
    fn keep(&mut self, origin: Origin, bytes: &[u8]) {
        self.written += 1;
        let hash = fetch::sha256_hex(bytes);
        if let Some(kept) = self.files.get_mut(&hash) {
            kept.origins.push(origin);
            return;
        }
        let path = self.dir.join(output_name(&hash));
        match std::fs::write(&path, bytes) {
            Ok(()) => {
                let kept = Kept {
                    origins: vec![origin],
                    big_endian_un: big_endian_un(bytes),
                };
                self.files.insert(hash, kept);
            }
            Err(e) => self
                .errors
                .push(format!("{origin}: cannot write {}: {e}", path.display())),
        }
    }
}

/// The Item tag (FFFE,E000) in Implicit VR Little Endian, as a UN's value holds it in any transfer
/// syntax (PS3.5 §6.2.2, §7.5).
const ITEM_LITTLE_ENDIAN: [u8; 4] = [0xFE, 0xFF, 0x00, 0xE0];

/// Whether the Part-10 file `file` is in Explicit VR Big Endian and its data set holds a UN whose
/// value is items, at any depth, as the token reader finds it: a UN of undefined length, or of a
/// defined length whose value starts with an Item. Up to the first error, if any: whether the file
/// reads is the readers' to say.
fn big_endian_un(file: &[u8]) -> bool {
    let syntax = TransferSyntax::ExplicitVrBigEndian;
    if transfer_syntax_uid(file).as_deref() != Some(syntax.uid()) {
        return false;
    }
    let Some(dataset) = roundtrip::data_set(syntax, file) else {
        return false;
    };
    let mut reader = TokenReader::new(&dataset, syntax);
    while let Ok(Some(token)) = reader.next_token() {
        if let Token::Element { header, .. } = token
            && header.vr == Vr::Un
        {
            let items = match header.length {
                Length::Undefined => true,
                Length::Defined(_) => reader
                    .read_value()
                    .is_ok_and(|value| value.starts_with(&ITEM_LITTLE_ENDIAN)),
            };
            if items {
                return true;
            }
        }
    }
    false
}

/// The Transfer Syntax UID (0002,0010) of the Part-10 file `file`, from its File Meta
/// Information (Explicit VR Little Endian, PS3.10 §7.1), without its padding.
fn transfer_syntax_uid(file: &[u8]) -> Option<String> {
    let meta = file.get(132..)?;
    let mut reader = TokenReader::new(meta, TransferSyntax::ExplicitVrLittleEndian);
    while let Ok(Some(Token::Element { header, .. })) = reader.next_token() {
        if header.tag.group != tags::TRANSFER_SYNTAX_UID.group {
            return None;
        }
        if header.tag == tags::TRANSFER_SYNTAX_UID {
            let value = reader.read_value().ok()?;
            let uid = String::from_utf8_lossy(value);
            return Some(uid.trim_end_matches(['\0', ' ']).to_owned());
        }
    }
    None
}

/// Where one entry's outputs go, if they are kept.
pub struct Sink<'a> {
    outputs: Option<&'a mut Outputs>,
    id: &'a str,
    sha256: &'a str,
}

impl<'a> Sink<'a> {
    /// Keeps the outputs of `entry` in `outputs`, or nothing without them.
    pub fn new(outputs: Option<&'a mut Outputs>, entry: &'a Entry) -> Self {
        Self {
            outputs,
            id: &entry.id,
            sha256: &entry.sha256,
        }
    }

    /// A sink that keeps nothing.
    #[cfg(test)]
    pub fn none() -> Sink<'static> {
        Sink {
            outputs: None,
            id: "",
            sha256: "",
        }
    }

    /// Whether outputs are kept.
    pub fn is_on(&self) -> bool {
        self.outputs.is_some()
    }

    /// Keeps `bytes`, written as `origin` says; `origin` is called only when outputs are kept.
    pub fn keep(&mut self, origin: impl FnOnce() -> String, bytes: &[u8]) {
        if let Some(outputs) = self.outputs.as_deref_mut() {
            let origin = Origin {
                id: self.id.to_owned(),
                sha256: self.sha256.to_owned(),
                what: origin(),
            };
            outputs.keep(origin, bytes);
        }
    }
}

/// Whether `entry` is in the sample written as `dcmkit conv` writes: a good Part-10 file that
/// writes back byte for byte, as the transcoding trips take, and whose SHA-256 starts with `0`,
/// for about one in sixteen, the same on every run.
pub fn in_conv_sample(entry: &Entry) -> bool {
    entry.class == Class::Good
        && entry.read == ReadMode::Part10
        && matches!(entry.expect.roundtrip, Some(RoundTripExpect::Exact(_)))
        && entry.sha256.starts_with('0')
}

/// Writes `file` as `dcmkit conv` does (`dcmkit::parser::transcode` with `WriteOptions::new()`), if
/// `entry` is in the sample and its transfer syntax is uncompressed: to Deflated Explicit VR Little
/// Endian at each deflate level (`--deflate-level 0` to `9`), and to each uncompressed syntax with
/// undefined sequence and item lengths (`--sequence-length undefined`). Returns what failed; a
/// Media Storage Directory is refused any syntax but Explicit VR Little Endian, as it must be.
pub fn dcmkit_conv(entry: &Entry, file: &DicomFile<'_>, sink: &mut Sink<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    if !sink.is_on() || !in_conv_sample(entry) {
        return problems;
    }
    let Some(source) = file.meta.transfer_syntax() else {
        return problems;
    };
    if !UNCOMPRESSED.contains(&source) {
        return problems;
    }
    let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
    let mut runs: Vec<(TransferSyntax, WriteOptions, String)> = (0..=9)
        .filter_map(DeflateLevel::new)
        .map(|level| {
            (
                deflated,
                WriteOptions::new().with_deflate_level(level),
                format!("--deflate-level {}", level.get()),
            )
        })
        .collect();
    let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
    runs.extend(UNCOMPRESSED.into_iter().map(|target| {
        (
            target,
            WriteOptions::new().with_encoding(undefined),
            "--sequence-length undefined".to_owned(),
        )
    }));
    for (target, options, flags) in runs {
        let origin = || format!("dcmkit conv --ts {} {flags}", name(target));
        match transcode(file, target, options).map(|written| written.bytes) {
            Ok(bytes) => sink.keep(origin, &bytes),
            Err(TranscodeError::Write(WriteError::DirectoryTransferSyntax { .. }))
                if target != TransferSyntax::ExplicitVrLittleEndian => {}
            Err(e) => problems.push(format!("interop: {}: {e}", origin())),
        }
    }
    problems
}

/// The programs that read the outputs.
pub struct Tools {
    pub dcmdump: String,
    pub dcmftest: String,
    /// The Python with pydicom, or why there is none.
    pub python: Result<String, String>,
    /// `interop.py`.
    pub script: PathBuf,
}

impl Tools {
    /// From the environment: `$DCMTK_DCMDUMP`, else `dcmdump` on the PATH; `$DCMTK_DCMFTEST`,
    /// else the `dcmftest` beside `$DCMTK_DCMDUMP`, else on the PATH; `$PYTHON`, else the first
    /// of `python3` and `python` that runs.
    pub fn from_env(root: &Path) -> Self {
        let dcmdump_var = std::env::var("DCMTK_DCMDUMP").ok();
        let dcmftest = std::env::var("DCMTK_DCMFTEST").unwrap_or_else(|_| {
            dcmdump_var.as_deref().map_or_else(
                || "dcmftest".to_owned(),
                |dcmdump| beside_dcmdump(dcmdump, "dcmftest"),
            )
        });
        Self {
            dcmdump: absolute_program(&dcmdump_var.unwrap_or_else(|| "dcmdump".to_owned())),
            dcmftest: absolute_program(&dcmftest),
            python: python(),
            script: absolute(&root.join("corpus").join("harness").join("interop.py")),
        }
    }
}

/// The Python to run: `$PYTHON`, else the first of `python3` and `python` that runs, made
/// absolute if it names a path; or why there is none.
pub fn python() -> Result<String, String> {
    let python = std::env::var("PYTHON").map_err(|_| ()).or_else(|()| {
        ["python3", "python"]
            .into_iter()
            .find(|python| {
                Command::new(python)
                    .arg("--version")
                    .output()
                    .is_ok_and(|output| output.status.success())
            })
            .map(str::to_owned)
            .ok_or_else(|| "no Python: set PYTHON".to_owned())
    });
    python.map(|python| absolute_program(&python))
}

/// `path` made absolute against the current directory, as it is if that fails.
pub fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `program` made absolute if it names a path, so that it runs from any directory; a bare name is
/// looked up on the PATH, and stays as it is.
pub(crate) fn absolute_program(program: &str) -> String {
    if Path::new(program).components().count() > 1 {
        absolute(Path::new(program)).to_string_lossy().into_owned()
    } else {
        program.to_owned()
    }
}

/// The DCMTK `tool` in the directory of `dcmdump`, with its extension.
pub(crate) fn beside_dcmdump(dcmdump: &str, tool: &str) -> String {
    let path = Path::new(dcmdump);
    let mut beside = path.with_file_name(tool);
    if let Some(extension) = path.extension() {
        beside.set_extension(extension);
    }
    beside.to_string_lossy().into_owned()
}

/// What the readers found in one output.
#[derive(Debug, Default, PartialEq, Eq)]
struct Verdict {
    /// Rejections, each `<tool>: <message>`.
    failures: Vec<String>,
    /// Warnings, each `<tool>: <message>`.
    warnings: Vec<String>,
}

/// A rejection that does not fail the run, because the tool, not the output, is at fault: matched
/// on the tool and a condition of the output, never on a file. Every run lists what it excused,
/// and fails when it no longer does, so that a fixed tool forces its removal.
#[derive(Debug, PartialEq, Eq)]
struct Exemption {
    /// The issue that tracks it.
    issue: u32,
    /// Why the output is not at fault.
    reason: &'static str,
}

/// pydicom on a big-endian output with a UN whose value is items.
///
/// PS3.5 §6.2.2: the Value Field of a UN "is insensitive to byte ordering", and "in the case of
/// Undefined Length Sequences, the Value shall remain in Implicit VR form": Implicit VR Little
/// Endian "irrespective of the current Transfer Syntax". pydicom 3.0.2 reads such a value, of
/// undefined length, or of a defined length that its private dictionary names a sequence, in the
/// data set's byte order instead. DCMTK reads these outputs.
const BIG_ENDIAN_UN: Exemption = Exemption {
    issue: 176,
    reason: "pydicom reads the items of a UN, Implicit VR Little Endian in any transfer syntax \
             (PS3.5 §6.2.2), in Explicit VR Big Endian in big-endian order",
};

/// pydicom's length error on a private element of an output that went through Implicit VR, which
/// does not carry the VR: pydicom then takes the VR from its private dictionary, and the value
/// the file holds does not fit it.
const PRIVATE_VR_AFTER_IMPLICIT: Exemption = Exemption {
    issue: 177,
    reason: "pydicom gives a private element whose VR Implicit VR did not carry a VR from its \
             private dictionary that the value does not fit",
};

/// The exemption that excuses `failure` of `kept`, if any.
fn exemption(kept: &Kept, failure: &str) -> Option<&'static Exemption> {
    let message = failure.strip_prefix("pydicom: ")?;
    if kept.big_endian_un {
        return Some(&BIG_ENDIAN_UN);
    }
    let implicit = name(TransferSyntax::ImplicitVrLittleEndian);
    let through_implicit = kept.origins.iter().any(|origin| {
        (origin.what.starts_with("transcode") || origin.what.starts_with("dcmkit conv"))
            && origin.what.contains(implicit)
    });
    (through_implicit
        && message.starts_with("BytesLengthException:")
        && named_tag(message).is_some_and(|(group, _)| group % 2 == 1))
    .then_some(&PRIVATE_VR_AFTER_IMPLICIT)
}

/// The tag pydicom names as the one it was parsing: `… while trying to parse (gggg,eeee) …`.
fn named_tag(message: &str) -> Option<(u16, u16)> {
    let rest = &message[message.find("parse (")? + "parse (".len()..];
    let group = u16::from_str_radix(rest.get(..4)?, 16).ok()?;
    let element = u16::from_str_radix(rest.get(5..9)?, 16).ok()?;
    (rest.get(4..5) == Some(",") && rest.get(9..10) == Some(")")).then_some((group, element))
}

/// `message` with the file it names replaced, and the file positions pydicom names dropped, so
/// that an output's rejection and its original's compare.
fn normalized(message: &str, file: &str) -> String {
    const POSITION: &str = "file position ";
    let text = message.replace(file, "<file>");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find(POSITION) {
        out.push_str(&rest[..at]);
        out.push_str(POSITION);
        out.push('?');
        let after = &rest[at + POSITION.len()..];
        rest = after.trim_start_matches(|c: char| c.is_ascii_hexdigit());
    }
    out.push_str(rest);
    out
}

/// How one output's rejections came out.
#[derive(Debug, Default)]
struct Judged {
    /// Each exemption that excused one, with the rejection.
    exempt: Vec<(&'static Exemption, String)>,
    /// Rejections its corpus original gets as well, from the same tool.
    inherited: Vec<String>,
    /// The rest: these fail the run.
    rejected: Vec<String>,
}

impl Judged {
    /// Takes back a bare `<tool>: exit status …` from the inherited where the same tool has a
    /// rejection that is not: the exit then stands for that one too.
    fn settle_exit_statuses(&mut self) {
        let tool = |failure: &str| failure.split_once(": ").map(|(tool, _)| tool.to_owned());
        let (exits, kept): (Vec<String>, Vec<String>) = std::mem::take(&mut self.inherited)
            .into_iter()
            .partition(|failure| {
                failure
                    .split_once(": ")
                    .is_some_and(|(_, message)| message.starts_with("exit status "))
                    && self
                        .rejected
                        .iter()
                        .any(|rejected| tool(rejected) == tool(failure))
            });
        self.inherited = kept;
        self.rejected.extend(exits);
    }
}

/// Has every output read by `dcmftest`, `dcmdump` and pydicom, and prints what they found: a
/// summary line and, under `report`, a line for each rejection and warning.
///
/// A rejection that an [`Exemption`] covers does not fail the run, nor does one that the output's
/// corpus original (in `originals`) gets from the same tool: a file written back as it was keeps
/// its defects. Only a rejected output's original is read. An exemption that excuses nothing in a
/// run over the whole corpus (`whole`) fails it, to be removed. Not per output: pydicom reads some
/// outputs that meet #176's condition, a UN its dictionary does not name a sequence.
///
/// Returns the outputs rejected, each with its rejections and origins, and what kept the readers
/// from running; empty under `report`, which prints them and never fails.
pub fn read_all(
    outputs: &Outputs,
    tools: &Tools,
    originals: &Path,
    whole: bool,
    report: bool,
) -> Vec<(String, Vec<String>)> {
    let started = Instant::now();
    let names: Vec<String> = outputs.files.keys().map(|hash| output_name(hash)).collect();
    let mut errors = outputs.errors.clone();
    let verdicts = read(tools, &outputs.dir, &outputs.dir, &names, 0, &mut errors);

    let mut failures = Vec::new();
    let mut judged: BTreeMap<&str, Judged> = BTreeMap::new();
    for (hash, kept) in &outputs.files {
        let name = output_name(hash);
        let rejections = verdicts
            .get(&name)
            .map_or(&[][..], |v| v.failures.as_slice());
        if rejections.is_empty() {
            continue;
        }
        let mut judgement = Judged::default();
        for failure in rejections {
            match exemption(kept, failure) {
                Some(exemption) => judgement.exempt.push((exemption, failure.clone())),
                None => judgement.rejected.push(failure.clone()),
            }
        }
        judged.insert(hash, judgement);
    }

    // The originals of the outputs still rejected, read as they were.
    let mut shas: Vec<String> = judged
        .iter()
        .filter(|(_, judgement)| !judgement.rejected.is_empty())
        .flat_map(|(hash, _)| outputs.files[*hash].origins.iter())
        .map(|origin| origin.sha256.clone())
        // An output written from several files, a DICOMDIR, has no one original.
        .filter(|sha256| !sha256.is_empty())
        .collect();
    shas.sort();
    shas.dedup();
    let of_originals = if shas.is_empty() {
        BTreeMap::new()
    } else {
        read(tools, originals, &outputs.dir, &shas, 1, &mut errors)
    };
    for (hash, judgement) in &mut judged {
        let name = output_name(hash);
        let kept = &outputs.files[*hash];
        for failure in std::mem::take(&mut judgement.rejected) {
            let ours = normalized(&failure, &name);
            let inherited = kept.origins.iter().any(|origin| {
                of_originals.get(&origin.sha256).is_some_and(|theirs| {
                    theirs
                        .failures
                        .iter()
                        .any(|f| normalized(f, &origin.sha256) == ours)
                })
            });
            if inherited {
                judgement.inherited.push(failure);
            } else {
                judgement.rejected.push(failure);
            }
        }
        judgement.settle_exit_statuses();
    }

    let count = |exemption: &Exemption| {
        judged
            .values()
            .filter(|j| j.exempt.iter().any(|(e, _)| *e == exemption))
            .count()
    };
    let (by_176, by_177) = (count(&BIG_ENDIAN_UN), count(&PRIVATE_VR_AFTER_IMPLICIT));
    let stale = stale(
        whole,
        &[
            (&BIG_ENDIAN_UN, by_176),
            (&PRIVATE_VR_AFTER_IMPLICIT, by_177),
        ],
    );
    if !stale.is_empty() {
        failures.push(("interop".to_owned(), stale));
    }
    let rejected = judged.values().filter(|j| !j.rejected.is_empty()).count();
    let inherited = judged
        .values()
        .filter(|j| j.rejected.is_empty() && !j.inherited.is_empty())
        .count();
    let warned = verdicts.values().filter(|v| !v.warnings.is_empty()).count();
    println!(
        "interop: {} output(s) ({} distinct) written to {}, read by dcmftest, dcmdump and \
         pydicom in {:.1} s: {rejected} rejected, {inherited} rejected as their original is, \
         {by_176} exempt by #{} and {by_177} by #{}, {warned} with warnings{}",
        outputs.written,
        outputs.files.len(),
        outputs.dir.display(),
        started.elapsed().as_secs_f64(),
        BIG_ENDIAN_UN.issue,
        PRIVATE_VR_AFTER_IMPLICIT.issue,
        if report {
            ""
        } else {
            " (listed with --report)"
        }
    );

    for (hash, kept) in &outputs.files {
        let name = output_name(hash);
        let origins = kept.origins();
        let judgement = judged.get(hash.as_str());
        if report {
            let mut lines: Vec<(String, String)> = Vec::new();
            if let Some(judgement) = judgement {
                for (exemption, failure) in &judgement.exempt {
                    let level = format!("exempt #{}", exemption.issue);
                    lines.push((level, format!("{failure} ({})", exemption.reason)));
                }
                for failure in &judgement.inherited {
                    lines.push(("inherited".to_owned(), failure.clone()));
                }
                for failure in &judgement.rejected {
                    lines.push(("error".to_owned(), failure.clone()));
                }
            }
            for warning in verdicts
                .get(&name)
                .map_or(&[][..], |v| v.warnings.as_slice())
            {
                lines.push(("warning".to_owned(), warning.clone()));
            }
            for (level, message) in lines {
                println!("INTEROP\t{name}\t{level}\t{message}\t{origins}");
            }
        } else if let Some(judgement) = judgement.filter(|j| !j.rejected.is_empty()) {
            let mut problems = judgement.rejected.clone();
            problems.extend(
                judgement
                    .inherited
                    .iter()
                    .map(|f| format!("{f} (as its original)")),
            );
            problems.push(format!("written by {origins}"));
            failures.push((format!("interop {name}"), problems));
        }
    }
    if !errors.is_empty() {
        failures.push(("interop".to_owned(), errors));
    }
    if report {
        for (id, problems) in failures.drain(..) {
            for problem in problems {
                println!("INTEROP\t{id}\terror\t{problem}\t-");
            }
        }
    }
    failures
}

/// The failures for the exemptions that excused no output, each given with how many it excused,
/// in a run over the whole corpus (`whole`); none in a run over part of it.
fn stale(whole: bool, excused: &[(&Exemption, usize)]) -> Vec<String> {
    excused
        .iter()
        .filter(|(_, count)| whole && *count == 0)
        .map(|(exemption, _)| {
            format!(
                "exemption #{} no longer holds: no output of the corpus needs it; remove it",
                exemption.issue
            )
        })
        .collect()
}

/// Has `names`, files in `dir`, read by `dcmftest`, `dcmdump` and pydicom, pydicom's lists kept
/// in `lists`, numbered from `batch` thousand; what keeps a reader from running goes to `errors`.
fn read(
    tools: &Tools,
    dir: &Path,
    lists: &Path,
    names: &[String],
    batch: usize,
    errors: &mut Vec<String>,
) -> BTreeMap<String, Verdict> {
    let mut verdicts: BTreeMap<String, Verdict> = BTreeMap::new();
    let chunks = chunks(names, COMMAND_LINE_BUDGET);
    for result in parallel(&chunks, |chunk| dcmftest(tools, dir, chunk)) {
        match result {
            Ok(found) => merge(&mut verdicts, found),
            Err(e) => errors.push(e),
        }
    }
    for result in parallel(&chunks, |chunk| dcmdump(tools, dir, chunk)) {
        match result {
            Ok(found) => merge(&mut verdicts, found),
            Err(e) => errors.push(e),
        }
    }
    match &tools.python {
        Ok(python) => {
            let parts = split(names, workers());
            let batches: Vec<(PathBuf, &Vec<String>)> = parts
                .iter()
                .enumerate()
                .map(|(i, names)| (lists.join(list_name(batch * 1000 + i)), names))
                .collect();
            let results = parallel(&batches, |(list, names)| {
                pydicom(python, &tools.script, dir, list, names)
            });
            for result in results {
                match result {
                    Ok(found) => merge(&mut verdicts, found),
                    Err(e) => errors.push(e),
                }
            }
        }
        Err(e) => errors.push(format!("pydicom: {e}")),
    }
    verdicts
}

fn merge(verdicts: &mut BTreeMap<String, Verdict>, found: BTreeMap<String, Verdict>) {
    for (name, verdict) in found {
        let into = verdicts.entry(name).or_default();
        into.failures.extend(verdict.failures);
        into.warnings.extend(verdict.warnings);
    }
}

/// `dcmftest` over `names` in `dir`: each must be a Part-10 file.
fn dcmftest(
    tools: &Tools,
    dir: &Path,
    names: &[String],
) -> Result<BTreeMap<String, Verdict>, String> {
    let output = run(Command::new(&tools.dcmftest).args(names).current_dir(dir))
        .map_err(|e| format!("cannot run {}: {e}", tools.dcmftest))?;
    Ok(dcmftest_verdicts(
        names,
        &String::from_utf8_lossy(&output.stdout),
    ))
}

/// What `dcmftest`'s `stdout` says of each of `names`: `yes: <name>` for a Part-10 file, `no:
/// <name>` for another; a name it does not answer for is rejected as well.
fn dcmftest_verdicts(names: &[String], stdout: &str) -> BTreeMap<String, Verdict> {
    let mut answers: BTreeMap<&str, bool> = BTreeMap::new();
    for line in stdout.lines() {
        if let Some(name) = line.strip_prefix("yes: ") {
            answers.insert(name.trim_end(), true);
        } else if let Some(name) = line.strip_prefix("no: ") {
            answers.insert(name.trim_end(), false);
        }
    }
    let mut verdicts = BTreeMap::new();
    for name in names {
        let failure = match answers.get(name.as_str()) {
            Some(true) => continue,
            Some(false) => "dcmftest: no: not a DICOM Part-10 file",
            None => "dcmftest: no answer for this file",
        };
        verdicts.insert(
            name.clone(),
            Verdict {
                failures: vec![failure.to_owned()],
                warnings: Vec::new(),
            },
        );
    }
    verdicts
}

/// The options `dcmdump` reads with: `+fo` a Part-10 file only, not a bare data set; `+M` every
/// value loaded, however long; `-Ep` stopping at a parse error rather than recovering from it,
/// and `-E` printing nothing then (both the defaults, made explicit); `-dc` no automatic data
/// correction, so that it reports what it would otherwise repair.
const DCMDUMP_OPTIONS: [&str; 5] = ["+fo", "+M", "-Ep", "-E", "-dc"];

/// The header `dcmdump` prints before the listing of each Part-10 file.
const DCMDUMP_HEADER: &str = "# Dicom-File-Format";

/// Whether `dcmdump` went through a batch of `files` cleanly: it exited with success, logged
/// nothing, and listed every file, one [`DCMDUMP_HEADER`] each.
fn clean_batch(files: usize, output: &Output) -> bool {
    let listed = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.trim_end() == DCMDUMP_HEADER)
        .count();
    output.status.success() && output.stderr.iter().all(u8::is_ascii_whitespace) && listed == files
}

/// `dcmdump` over `names` in `dir`: each must parse, without a logged error. A batch that exits
/// cleanly, logs nothing and lists every file is done; otherwise each of its files is read again
/// on its own, to tell whose the messages are.
fn dcmdump(
    tools: &Tools,
    dir: &Path,
    names: &[String],
) -> Result<BTreeMap<String, Verdict>, String> {
    let dump = |names: &[String]| {
        run(Command::new(&tools.dcmdump)
            .args(DCMDUMP_OPTIONS)
            .args(names)
            .current_dir(dir))
        .map_err(|e| format!("cannot run {}: {e}", tools.dcmdump))
    };
    let batch = dump(names)?;
    if clean_batch(names.len(), &batch) {
        return Ok(BTreeMap::new());
    }
    let mut verdicts = BTreeMap::new();
    for name in names {
        let output = dump(std::slice::from_ref(name))?;
        let mut verdict = dcmdump_verdict(
            output.status.success(),
            output.status.code(),
            &String::from_utf8_lossy(&output.stderr),
        );
        if verdict.failures.is_empty()
            && !clean_batch(
                1,
                &Output {
                    stderr: Vec::new(),
                    ..output
                },
            )
        {
            verdict
                .failures
                .push("dcmdump: listed nothing for this file".to_owned());
        }
        if verdict != Verdict::default() {
            verdicts.insert(name.clone(), verdict);
        }
    }
    Ok(verdicts)
}

/// What `dcmdump`'s exit and log say of one file. DCMTK logs a line per message, `F: `, `E: `,
/// `W: `, `I: ` or `D: ` and the message; a line without a prefix continues the one before. A
/// fatal message or an error rejects the file, and so does a failing exit; a warning is kept;
/// stderr that is not a log is kept as a warning.
fn dcmdump_verdict(success: bool, code: Option<i32>, stderr: &str) -> Verdict {
    let mut verdict = Verdict::default();
    let mut last: Option<(bool, usize)> = None;
    for line in stderr.lines().filter(|line| !line.trim().is_empty()) {
        let (rejects, message) = match line.get(..3) {
            Some("F: " | "E: ") => (true, &line[3..]),
            Some("W: ") => (false, &line[3..]),
            Some("I: " | "D: " | "T: ") => {
                last = None;
                continue;
            }
            _ => {
                if let Some((rejects, at)) = last {
                    let list = if rejects {
                        &mut verdict.failures
                    } else {
                        &mut verdict.warnings
                    };
                    if let Some(message) = list.get_mut(at) {
                        message.push(' ');
                        message.push_str(line.trim());
                    }
                    continue;
                }
                (false, line)
            }
        };
        let list = if rejects {
            &mut verdict.failures
        } else {
            &mut verdict.warnings
        };
        last = Some((rejects, list.len()));
        list.push(format!("dcmdump: {}", message.trim()));
    }
    if !success {
        verdict.failures.push(format!(
            "dcmdump: exit status {}",
            code.map_or_else(|| "none".to_owned(), |code| code.to_string())
        ));
    }
    verdict
}

/// pydicom, with `interop.py`, over `names` in `dir`, listed in the file `list`.
fn pydicom(
    python: &str,
    script: &Path,
    dir: &Path,
    list: &Path,
    names: &[String],
) -> Result<BTreeMap<String, Verdict>, String> {
    let mut text = names.join("\n");
    text.push('\n');
    std::fs::write(list, text).map_err(|e| format!("pydicom: {}: {e}", list.display()))?;
    let output = run(Command::new(python)
        .arg("-I")
        .arg(script)
        .arg(list)
        .current_dir(dir))
    .map_err(|e| format!("pydicom: cannot run {python}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "pydicom: {} exited with {}: {}",
            script.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    pydicom_verdicts(names, &String::from_utf8_lossy(&output.stdout))
}

/// What `interop.py`'s `stdout` says of each of `names`: `warning`, `ok` and `error` lines, then
/// `done` with the count. A name without `ok` or `error` is rejected; a missing `done` fails the
/// batch.
fn pydicom_verdicts(names: &[String], stdout: &str) -> Result<BTreeMap<String, Verdict>, String> {
    let mut verdicts: BTreeMap<String, Verdict> = BTreeMap::new();
    let mut answered: BTreeMap<&str, ()> = BTreeMap::new();
    let mut done = None;
    for line in stdout.lines() {
        let mut fields = line.splitn(3, '\t');
        match (fields.next(), fields.next(), fields.next()) {
            (Some("ok"), Some(name), None) => {
                answered.insert(name, ());
            }
            (Some("error"), Some(name), message) => {
                answered.insert(name, ());
                let message = message.unwrap_or("(no message)");
                let verdict = verdicts.entry(name.to_owned()).or_default();
                verdict.failures.push(format!("pydicom: {message}"));
            }
            (Some("warning"), Some(name), message) => {
                let message = message.unwrap_or("(no message)");
                let verdict = verdicts.entry(name.to_owned()).or_default();
                verdict.warnings.push(format!("pydicom: {message}"));
            }
            (Some("done"), Some(count), None) => done = count.parse::<usize>().ok(),
            _ => return Err(format!("pydicom: unexpected output line: {line}")),
        }
    }
    if done != Some(names.len()) {
        return Err(format!(
            "pydicom: interop.py did not finish its list of {} file(s)",
            names.len()
        ));
    }
    for name in names {
        if !answered.contains_key(name.as_str()) {
            let verdict = verdicts.entry(name.clone()).or_default();
            verdict
                .failures
                .push("pydicom: no answer for this file".to_owned());
        }
    }
    Ok(verdicts)
}

/// Runs `command`, its stdout and stderr captured.
fn run(command: &mut Command) -> std::io::Result<Output> {
    command.stdin(Stdio::null()).output()
}

/// `names` cut into runs whose length, a space before each, stays within `budget`; each run holds
/// one name at least.
fn chunks(names: &[String], budget: usize) -> Vec<Vec<String>> {
    let mut chunks: Vec<Vec<String>> = Vec::new();
    let mut length = 0;
    for name in names {
        let take = name.len() + 1;
        match chunks.last_mut() {
            Some(chunk) if length + take <= budget => chunk.push(name.clone()),
            _ => {
                chunks.push(vec![name.clone()]);
                length = 0;
            }
        }
        length += take;
    }
    chunks
}

/// `names` dealt into at most `parts` lists of about the same length, none empty.
fn split(names: &[String], parts: usize) -> Vec<Vec<String>> {
    let parts = parts.clamp(1, names.len().max(1));
    let mut lists = vec![Vec::new(); parts];
    for (i, name) in names.iter().enumerate() {
        lists[i % parts].push(name.clone());
    }
    lists.retain(|list| !list.is_empty());
    lists
}

/// How many readers run at once.
pub(crate) fn workers() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from)
}

/// `f` over `items`, on [`workers`] threads; the results in the order of `items`.
pub(crate) fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..workers().min(items.len()) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(at) else {
                        break;
                    };
                    let result = f(item);
                    results
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push((at, result));
                }
            });
        }
    });
    let mut results = results
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    results.sort_by_key(|(at, _)| *at);
    results.into_iter().map(|(_, result)| result).collect()
}

/// [`parallel`], where a panic of `f` on an item is that item's result, `Err` with the panic's
/// message, and not the end of the run: the other items are done as they would be.
pub(crate) fn parallel_catching<T: Sync, R: Send>(
    items: &[T],
    f: impl Fn(&T) -> R + Sync,
) -> Vec<Result<R, String>> {
    parallel(items, |item| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(item)))
            .map_err(|payload| panic_message(payload.as_ref()))
    })
}

/// What a panic said, as far as it is text.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "it panicked".to_owned())
}

/// How many processes of the peers (DCMTK's programs, Python) run at once, whatever the number of
/// files and comparisons under way: the parallelism of the machine, so that the peers of the files
/// that are checked at once do not start more processes than it has cores.
struct Slots {
    running: Mutex<usize>,
    freed: Condvar,
    limit: usize,
}

impl Slots {
    fn new(limit: usize) -> Self {
        Self {
            running: Mutex::new(0),
            freed: Condvar::new(),
            limit: limit.max(1),
        }
    }

    /// Runs `start` once fewer than the limit are running; the slot is free again when it returns or
    /// panics.
    fn run<T>(&self, start: impl FnOnce() -> T) -> T {
        struct Release<'a>(&'a Slots);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                let mut running = self
                    .0
                    .running
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *running -= 1;
                self.0.freed.notify_one();
            }
        }
        {
            let mut running = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while *running >= self.limit {
                running = self
                    .freed
                    .wait(running)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            *running += 1;
        }
        let _release = Release(self);
        start()
    }
}

/// Runs `start`, which starts and waits for the process of a peer, when fewer than [`workers`]
/// such processes are running: see [`Slots`].
pub(crate) fn peer_process<T>(start: impl FnOnce() -> T) -> T {
    static SLOTS: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(|| Slots::new(workers()));
    SLOTS.run(start)
}

fn output_name(hash: &str) -> String {
    format!("{hash}{EXTENSION}")
}

fn list_name(index: usize) -> String {
    format!("pydicom-list-{index}.txt")
}

/// Whether `name` is an output's: 64 lowercase hex digits and the extension.
fn is_output_name(name: &str) -> bool {
    name.strip_suffix(EXTENSION).is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Whether `name` is a pydicom list file's.
fn is_list_name(name: &str) -> bool {
    name.strip_prefix("pydicom-list-")
        .and_then(|rest| rest.strip_suffix(".txt"))
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::{
        BIG_ENDIAN_UN, Judged, Kept, Origin, Outputs, PRIVATE_VR_AFTER_IMPLICIT, Sink, Slots,
        Verdict, absolute_program, beside_dcmdump, big_endian_un, chunks, clean_batch,
        dcmdump_verdict, dcmftest_verdicts, exemption, is_list_name, is_output_name, named_tag,
        normalized, output_name, parallel, parallel_catching, pydicom_verdicts, split, stale,
        transfer_syntax_uid,
    };
    use dcmkit::core::{Tag, Vr};
    use dcmkit::dictionary::tags;
    use dcmkit::encoding::{EncodeOptions, SequenceLength, TransferSyntax};
    use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
    use dcmkit::parser::{WriteOptions, read_file, transcode, write_file};

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    fn scratch(test: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "corpus-harness-interop-{test}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn keeps_identical_outputs_once_with_every_origin() {
        let dir = scratch("keep");
        let mut outputs = Outputs::new(&dir).expect("creates");
        let mut sink = Sink {
            outputs: Some(&mut outputs),
            id: "a/b",
            sha256: "00ab",
        };
        sink.keep(|| "roundtrip".into(), b"one");
        sink.keep(|| "transcode X -> Y".into(), b"two");
        sink.keep(|| "transcode X -> Y -> X".into(), b"one");
        assert_eq!(outputs.written, 3);
        assert_eq!(outputs.files.len(), 2);
        let one = crate::fetch::sha256_hex(b"one");
        assert_eq!(
            outputs.files[&one].origins(),
            "a/b: roundtrip; a/b: transcode X -> Y -> X"
        );
        assert!(
            outputs.files[&one]
                .origins
                .iter()
                .all(|origin| origin.sha256 == "00ab")
        );
        assert!(!outputs.files[&one].big_endian_un, "no DICOM file at all");
        assert_eq!(
            std::fs::read(dir.join(output_name(&one))).expect("stored"),
            b"one"
        );

        // A new run starts empty, and leaves alone what it did not write.
        std::fs::write(dir.join("keep.me"), b"").expect("writes");
        let outputs = Outputs::new(&dir).expect("creates");
        assert!(outputs.files.is_empty());
        let left: Vec<_> = std::fs::read_dir(&dir)
            .expect("lists")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["keep.me"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sink_without_outputs_keeps_nothing_and_names_nothing() {
        let mut sink = Sink::none();
        assert!(!sink.is_on());
        sink.keep(|| unreachable!("no origin is needed"), b"bytes");
    }

    #[test]
    fn names_outputs_and_lists() {
        let hash = crate::fetch::sha256_hex(b"x");
        assert!(is_output_name(&output_name(&hash)));
        assert!(!is_output_name(&hash));
        assert!(!is_output_name("notes.dcm"));
        assert!(!is_output_name(&output_name(&hash.to_uppercase())));
        assert!(is_list_name("pydicom-list-0.txt"));
        assert!(is_list_name("pydicom-list-15.txt"));
        assert!(!is_list_name("pydicom-list-.txt"));
        assert!(!is_list_name("pydicom-list-x.txt"));
    }

    #[test]
    fn finds_dcmftest_beside_dcmdump() {
        // `\` separates path components only on Windows.
        if cfg!(windows) {
            let found = beside_dcmdump(r"C:\dcmtk\bin\dcmdump.exe", "dcmftest");
            assert_eq!(
                std::path::Path::new(&found).file_name().unwrap(),
                "dcmftest.exe"
            );
            assert!(found.starts_with(r"C:\dcmtk\bin"));
        }
        assert_eq!(
            std::path::PathBuf::from(beside_dcmdump("/opt/dcmtk/bin/dcmdump.exe", "dcmftest")),
            std::path::Path::new("/opt/dcmtk/bin").join("dcmftest.exe")
        );
        assert_eq!(
            std::path::PathBuf::from(beside_dcmdump("/opt/dcmtk/bin/dcmdump", "dcm2json")),
            std::path::Path::new("/opt/dcmtk/bin").join("dcm2json")
        );
        assert_eq!(beside_dcmdump("dcmdump", "dcmftest"), "dcmftest");
    }

    #[test]
    fn reads_dcmftest_answers() {
        let asked = names(&["a.dcm", "b.dcm", "c.dcm"]);
        let verdicts = dcmftest_verdicts(&asked, "yes: a.dcm\nno: b.dcm\n");
        assert!(!verdicts.contains_key("a.dcm"));
        assert_eq!(
            verdicts["b.dcm"].failures,
            ["dcmftest: no: not a DICOM Part-10 file"]
        );
        assert_eq!(
            verdicts["c.dcm"].failures,
            ["dcmftest: no answer for this file"]
        );
        // Windows line ends.
        assert!(dcmftest_verdicts(&asked[..1], "yes: a.dcm\r\n").is_empty());
    }

    #[test]
    fn reads_dcmdump_logs() {
        assert_eq!(dcmdump_verdict(true, Some(0), ""), Verdict::default());
        let verdict = dcmdump_verdict(
            false,
            Some(1),
            "W: DcmItem: Length of element (0010,0010) is odd\n\
             E: DcmElement: Unknown Tag & Data (0000,0000) larger than remaining bytes\r\n\
             \x20 in file\n\
             I: just so\n\
             F: giving up\n",
        );
        assert_eq!(
            verdict.failures,
            [
                "dcmdump: DcmElement: Unknown Tag & Data (0000,0000) larger than remaining bytes \
                 in file",
                "dcmdump: giving up",
                "dcmdump: exit status 1",
            ]
        );
        assert_eq!(
            verdict.warnings,
            ["dcmdump: DcmItem: Length of element (0010,0010) is odd"]
        );
        // Output that is no log is kept, as a warning.
        let verdict = dcmdump_verdict(true, Some(0), "something odd\n");
        assert_eq!(verdict.warnings, ["dcmdump: something odd"]);
        assert!(verdict.failures.is_empty());
        let verdict = dcmdump_verdict(false, None, "");
        assert_eq!(verdict.failures, ["dcmdump: exit status none"]);
    }

    #[test]
    fn reads_pydicom_lines() {
        let asked = names(&["a.dcm", "b.dcm", "c.dcm"]);
        let stdout = "warning\ta.dcm\tInvalid value for VR UI: '1.2..3'\n\
                      ok\ta.dcm\n\
                      error\tb.dcm\tInvalidDicomError: File is missing DICOM File Meta\n\
                      ok\tc.dcm\n\
                      done\t3\n";
        let verdicts = pydicom_verdicts(&asked, stdout).expect("parses");
        assert_eq!(
            verdicts["a.dcm"],
            Verdict {
                failures: Vec::new(),
                warnings: vec!["pydicom: Invalid value for VR UI: '1.2..3'".into()],
            }
        );
        assert_eq!(
            verdicts["b.dcm"].failures,
            ["pydicom: InvalidDicomError: File is missing DICOM File Meta"]
        );
        assert!(!verdicts.contains_key("c.dcm"));

        // A file left out is rejected; a run cut short, or output of another kind, fails.
        let verdicts = pydicom_verdicts(&asked[..2], "ok\ta.dcm\ndone\t2\n").expect("parses");
        assert_eq!(
            verdicts["b.dcm"].failures,
            ["pydicom: no answer for this file"]
        );
        assert!(pydicom_verdicts(&asked, "ok\ta.dcm\n").is_err());
        assert!(pydicom_verdicts(&asked, "Traceback (most recent call last):\ndone\t3\n").is_err());
    }

    #[test]
    fn cuts_command_lines_within_the_budget() {
        let list = names(&["aaaa", "bbbb", "cccc", "dddd", "eeeeeeeeeeee"]);
        let cut = chunks(&list, 10);
        assert_eq!(
            cut,
            [
                names(&["aaaa", "bbbb"]),
                names(&["cccc", "dddd"]),
                names(&["eeeeeeeeeeee"]),
            ]
        );
        assert!(chunks(&[], 10).is_empty());
    }

    #[test]
    fn deals_lists_evenly() {
        let list = names(&["a", "b", "c", "d", "e"]);
        assert_eq!(
            split(&list, 2),
            [names(&["a", "c", "e"]), names(&["b", "d"])]
        );
        assert_eq!(split(&list, 9).len(), 5);
        assert_eq!(split(&list, 0), std::slice::from_ref(&list));
        assert!(split(&[], 4).is_empty());
    }

    #[test]
    fn runs_in_parallel_and_keeps_the_order() {
        let items: Vec<usize> = (0..100).collect();
        assert_eq!(
            parallel(&items, |i| i * 2),
            items.iter().map(|i| i * 2).collect::<Vec<_>>()
        );
        assert!(parallel(&[] as &[usize], |i| *i).is_empty());
    }

    #[test]
    fn a_panic_is_the_result_of_its_item_alone() {
        let items: Vec<usize> = (0..40).collect();
        let results = parallel_catching(&items, |i| {
            assert!(i % 7 != 3, "item {i} is bad");
            i * 2
        });
        assert_eq!(results.len(), items.len());
        for (item, result) in items.iter().zip(&results) {
            if item % 7 == 3 {
                assert_eq!(result, &Err(format!("item {item} is bad")));
            } else {
                assert_eq!(result, &Ok(item * 2));
            }
        }
    }

    #[test]
    fn no_more_processes_run_than_the_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let slots = Slots::new(3);
        let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..12 {
                scope.spawn(|| {
                    slots.run(|| {
                        let running = now.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(running, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        now.fetch_sub(1, Ordering::SeqCst);
                    });
                });
            }
        });
        let most = most.into_inner();
        assert!((1..=3).contains(&most), "{most} ran at once");
    }

    #[test]
    fn a_process_that_panics_frees_its_slot() {
        let slots = Slots::new(1);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            slots.run(|| panic!("the peer panics"));
        }));
        assert!(panicked.is_err());
        assert_eq!(slots.run(|| 7), 7);
    }

    fn kept(whats: &[&str], big_endian_un: bool) -> Kept {
        Kept {
            origins: whats
                .iter()
                .map(|what| Origin {
                    id: "a/b".into(),
                    sha256: "00ab".into(),
                    what: (*what).into(),
                })
                .collect(),
            big_endian_un,
        }
    }

    /// A file of `elements` in `syntax`, sequences and items of undefined length.
    fn file_of(elements: Vec<DataElement<'static>>, syntax: TransferSyntax) -> Vec<u8> {
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        set.insert(DataElement::bytes(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3.4\0".to_vec(),
        ));
        for element in elements {
            set.insert(element);
        }
        let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
        let options = WriteOptions::new().with_encoding(undefined);
        write_file(&DicomFile::new(FileMeta::default(), set), syntax, options)
            .expect("writes")
            .bytes
    }

    #[test]
    fn finds_a_un_of_undefined_length_in_big_endian() {
        let rows = DataElement::bytes(tags::ROWS, Vr::Us, vec![0x00, 0x02]);
        let mut item = Dataset::new();
        item.insert(rows.clone());
        let private = DataElement::sequence(Tag::new(0x0009, 0x1001), vec![item]);

        // A private sequence read from Implicit VR is a UN: of undefined length in another syntax.
        let implicit = file_of(
            vec![private.clone()],
            TransferSyntax::ImplicitVrLittleEndian,
        );
        let read = read_file(&implicit).expect("reads");
        let options = WriteOptions::pass_through();
        let big = transcode(&read, TransferSyntax::ExplicitVrBigEndian, options)
            .expect("converts")
            .bytes;
        let little = transcode(&read, TransferSyntax::ExplicitVrLittleEndian, options)
            .expect("converts")
            .bytes;
        assert_eq!(
            transfer_syntax_uid(&big).as_deref(),
            Some(TransferSyntax::ExplicitVrBigEndian.uid())
        );
        assert!(big_endian_un(&big));
        assert!(!big_endian_un(&little), "little endian");
        assert!(!big_endian_un(&implicit), "no VR at all");

        // An SQ, or no sequence, in big endian.
        let sq = file_of(vec![private], TransferSyntax::ExplicitVrBigEndian);
        assert!(!big_endian_un(&sq));
        let plain = file_of(vec![rows], TransferSyntax::ExplicitVrBigEndian);
        assert!(!big_endian_un(&plain));
        assert!(!big_endian_un(&big[..140]), "cut short");

        // A UN of defined length: by whether its value starts with an Item, as little endian.
        let un = |value: &[u8]| {
            let element = DataElement::bytes(Tag::new(0x0009, 0x1002), Vr::Un, value.to_vec());
            file_of(vec![element], TransferSyntax::ExplicitVrBigEndian)
        };
        assert!(big_endian_un(&un(&[0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0])));
        assert!(!big_endian_un(&un(&[0xFF, 0xFE, 0xE0, 0x00, 0, 0, 0, 0])));
        assert!(!big_endian_un(&un(&[1, 2, 3, 4])));
        assert_eq!(transfer_syntax_uid(b"short"), None);
    }

    #[test]
    fn exempts_pydicom_on_a_big_endian_un_and_nothing_else() {
        let any = "pydicom: OSError: No tag to read at file position 76AA6";
        assert_eq!(
            exemption(&kept(&["roundtrip"], true), any),
            Some(&BIG_ENDIAN_UN)
        );
        assert_eq!(exemption(&kept(&["roundtrip"], false), any), None);
        let dcmtk = "dcmdump: Parse error";
        assert_eq!(exemption(&kept(&["roundtrip"], true), dcmtk), None);
    }

    #[test]
    fn exempts_pydicom_length_errors_on_private_tags_after_implicit_vr() {
        let private = "pydicom: BytesLengthException: Expected total bytes to be an even multiple \
                       of bytes per value. Instead received b'1.5 ' with length 4 and struct \
                       format 'd' which corresponds to bytes per value of 8. This occurred \
                       while trying to parse (01F1,1026) according to VR 'None'.";
        let implicit = [
            "transcode ExplicitVRLittleEndian -> ImplicitVRLittleEndian",
            "transcode ExplicitVRLittleEndian -> ImplicitVRLittleEndian -> ExplicitVRLittleEndian",
            "dcmkit conv --ts ImplicitVRLittleEndian --sequence-length undefined",
        ];
        for what in implicit {
            assert_eq!(
                exemption(&kept(&[what], false), private),
                Some(&PRIVATE_VR_AFTER_IMPLICIT),
                "{what}"
            );
        }
        // Not through Implicit VR, a standard tag, or another error.
        let explicit = kept(
            &[
                "roundtrip",
                "transcode ExplicitVRLittleEndian -> ExplicitVRBigEndian",
            ],
            false,
        );
        assert_eq!(exemption(&explicit, private), None);
        let through = kept(&[implicit[0]], false);
        let standard = private.replace("(01F1,1026)", "(0800,0000)");
        assert_eq!(exemption(&through, &standard), None);
        let other = "pydicom: OSError: No tag to read at file position 76AA6";
        assert_eq!(exemption(&through, other), None);
    }

    #[test]
    fn reads_the_tag_pydicom_names() {
        assert_eq!(
            named_tag("while trying to parse (0009,109D) according to VR 'UN'"),
            Some((0x0009, 0x109D))
        );
        assert_eq!(named_tag("trying to parse (0009 109D)"), None);
        assert_eq!(named_tag("trying to parse (00G9,109D)"), None);
        assert_eq!(named_tag("no tag here"), None);
    }

    #[test]
    fn compares_rejections_without_their_file_or_position() {
        let output = "ece2.dcm";
        let original = "ece2";
        assert_eq!(
            normalized("dcmdump: dcmdump: bad: reading file: ece2.dcm", output),
            normalized("dcmdump: dcmdump: bad: reading file: ece2", original)
        );
        assert_eq!(
            normalized(
                "pydicom: OSError: No tag to read at file position 227D4",
                output
            ),
            "pydicom: OSError: No tag to read at file position ?"
        );
        assert_eq!(
            normalized("at file position 1A, then file position FF.", output),
            "at file position ?, then file position ?."
        );
        assert_ne!(
            normalized("pydicom: KeyError: (0009,109D)", output),
            normalized("pydicom: KeyError: (0009,109E)", original)
        );
    }

    #[test]
    fn an_exemption_that_excuses_nothing_fails_a_whole_run() {
        let both = [(&BIG_ENDIAN_UN, 0), (&PRIVATE_VR_AFTER_IMPLICIT, 2)];
        let found = stale(true, &both);
        assert_eq!(found.len(), 1);
        assert!(
            found[0].starts_with("exemption #176 no longer holds"),
            "{found:?}"
        );
        assert!(stale(false, &both).is_empty(), "a filtered run");
        assert!(stale(true, &[(&BIG_ENDIAN_UN, 1)]).is_empty());
    }

    /// An exit status, as `std::process` gives it.
    fn exit(code: i32) -> std::process::ExitStatus {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        #[cfg(windows)]
        return std::process::ExitStatus::from_raw(u32::try_from(code).expect("not negative"));
        #[cfg(unix)]
        return std::process::ExitStatus::from_raw(code << 8);
    }

    fn output(code: i32, stdout: &str, stderr: &str) -> std::process::Output {
        std::process::Output {
            status: exit(code),
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_dcmdump_batch_is_clean_only_with_a_listing_for_every_file() {
        let two = "\n# Dicom-File-Format\n\n# Dicom-Meta-Information-Header\n\n\
                   # Dicom-File-Format\r\n# Dicom-Data-Set\n";
        assert!(clean_batch(2, &output(0, two, "")));
        assert!(clean_batch(2, &output(0, two, "\n")));
        assert!(!clean_batch(3, &output(0, two, "")), "a file not listed");
        assert!(!clean_batch(2, &output(0, "", "")), "nothing listed");
        assert!(!clean_batch(2, &output(1, two, "")), "a failing exit");
        assert!(!clean_batch(2, &output(0, two, "W: odd\n")), "a log line");
    }

    #[test]
    fn an_exit_status_is_inherited_only_with_the_rest_of_its_tool() {
        let judged = |inherited: &[&str], rejected: &[&str]| {
            let mut judged = Judged {
                inherited: names(inherited),
                rejected: names(rejected),
                ..Judged::default()
            };
            judged.settle_exit_statuses();
            (judged.inherited, judged.rejected)
        };
        let exit = "dcmdump: exit status 1";
        let old = "dcmdump: Parse error in the original too";
        let new = "dcmdump: Parse error of ours";
        assert_eq!(judged(&[old, exit], &[]), (names(&[old, exit]), names(&[])));
        assert_eq!(
            judged(&[old, exit], &[new]),
            (names(&[old]), names(&[new, exit]))
        );
        // Another tool's rejection leaves it be.
        let pydicom = "pydicom: KeyError";
        assert_eq!(
            judged(&[old, exit], &[pydicom]),
            (names(&[old, exit]), names(&[pydicom]))
        );
    }

    #[test]
    fn makes_a_program_path_absolute_and_leaves_a_name_for_the_path() {
        assert_eq!(absolute_program("dcmdump"), "dcmdump");
        let relative = std::path::Path::new("tools").join("dcmdump");
        let made = absolute_program(&relative.to_string_lossy());
        assert!(std::path::Path::new(&made).is_absolute(), "{made}");
        assert!(made.ends_with(&*relative.to_string_lossy()), "{made}");
    }
}
