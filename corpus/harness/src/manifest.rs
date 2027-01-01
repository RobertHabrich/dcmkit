//! `corpus/manifest.toml`: the schema of ADR 0001 §4, and the checks that keep it honest.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;

use crate::deid::Refused;
use crate::fileset;
use crate::pixels;

/// The manifest schema this harness reads. Bumped when a harness adds an `expect` key.
pub const SCHEMA: u32 = 9;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    /// Absent from a local manifest, whose files are paths in its own folder.
    #[serde(default)]
    pub sources: BTreeMap<String, Source>,
    #[serde(rename = "file", default)]
    pub files: Vec<Entry>,
    /// `[decoded_tolerance.RLELossless]` with `max_abs = 0` and `mse = 0.0`: how far the frames
    /// the library decodes may be from those of DCMTK and GDCM, per transfer syntax, named by its
    /// keyword (REQ-CODEC-0005; see `pixel_parity`). Exact for a lossless one. Absent: none,
    /// and a run with `--interop` that compares an image of a syntax without one fails.
    #[serde(default)]
    pub decoded_tolerance: BTreeMap<String, Tolerance>,
    /// `[decoded."pydicom/x.dcm"]` with `gdcm = { outcome = "refuses", why = "…" }`: where
    /// comparing the decoded frames of the file's encapsulated image with those of DCMTK and GDCM
    /// is known to find other than agreement within the transfer syntax's tolerance, by file id
    /// (`pixel_parity`). Absent: both agree. A table of its own, not a key of `expect`, so that it
    /// adds to no struct that the other checks build.
    #[serde(default)]
    pub decoded: BTreeMap<String, DecodedExpect>,
}

/// What `decoded_tolerance` allows for a transfer syntax: both bounds hold, over every frame of
/// an image, with samples taken as the integers they are.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tolerance {
    /// The largest absolute difference of a sample from the reference's.
    pub max_abs: u64,
    /// The mean of the squares of those differences.
    pub mse: f64,
}

/// Where a set of files comes from, pinned to an immutable revision.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The upstream project, for people.
    #[allow(dead_code)]
    pub repo: Option<String>,
    /// The pinned revision, substituted for `{commit}` in the URL templates.
    pub commit: Option<String>,
    /// URL template: `{commit}` and `{path}` are substituted. For an archive source, `{path}` is
    /// the archive's path.
    pub url: String,
    /// Further URL templates to try, in order, when `url` fails.
    #[serde(default)]
    pub mirrors: Vec<String>,
    /// For sources published as one archive: the archive, fetched once. Files' paths are then
    /// members of it.
    pub archive: Option<Archive>,
    /// The terms the publisher states, verbatim in substance (ADR 0001 §2).
    pub terms: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Unique and stable: `<source>/<path>` by convention. Used in every report.
    pub id: String,
    /// Empty in a local manifest.
    #[serde(default)]
    pub source: String,
    /// Within the source, or a member of its archive. A path ending in `.zst` is
    /// zstd-compressed upstream and is unpacked on fetch.
    pub path: String,
    /// Of the file as tested, after unpacking.
    pub sha256: String,
    pub class: Class,
    /// How the file is read: as a Part-10 file (the default), or as a bare data set.
    #[serde(default)]
    pub read: ReadMode,
    /// Keyword of the transfer syntax reading must report (PS3.6 Table A-1). Required when the
    /// file parses.
    pub transfer_syntax: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    /// For people: why the file is here, what is odd about it.
    #[allow(dead_code)]
    pub note: Option<String>,
    pub expect: Expect,
    /// Local manifests only: `false` for a draft `scan` wrote, which records what the library
    /// does and has not been checked against the standard. Absent: reviewed.
    #[serde(default = "reviewed_by_default")]
    pub reviewed: bool,
}

fn reviewed_by_default() -> bool {
    true
}

/// `read = "part10" | "raw"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadMode {
    /// With `read_file`: strict Part-10.
    #[default]
    Part10,
    /// With `ReadOptions::allow_raw`: the file has no Part-10 header, and is read as a bare data
    /// set whose encoding is inferred (REQ-PARSE-0007). Strict reading must reject it.
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    /// Conformant: every harness should succeed on it.
    Good,
    /// Deliberately or knowingly non-conformant.
    Bad,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub parse: ParseExpect,
    pub dump: Option<DumpExpect>,
    pub roundtrip: Option<RoundTripExpect>,
    /// Absent: the DICOM JSON Model trip is exact.
    pub json: Option<JsonExpect>,
    /// Absent: our DICOM JSON is at parity with DCMTK's `dcm2json`, checked under `--parity`.
    pub dcm2json: Option<Dcm2jsonExpect>,
    /// `validate = ["V0101", "V0402"]`: the file is known-bad for validation, and these are the
    /// rules, sorted and each once, its findings of severity warning or error are reported under
    /// (see `validate`). Absent: it is known-good, no finding of either severity, or the
    /// recovering read refuses it.
    pub validate: Option<Vec<String>>,
    /// `validate_false = { rules = ["V0101", "V0103"], issue = 248, why = "…" }`: rules whose
    /// findings of severity warning or error on the file are false, a known fault of the
    /// validator that the issue tracks. Expected beside `validate`'s, so that a fix of the fault
    /// fails the run until they are removed.
    pub validate_false: Option<ValidateFalse>,
    /// `deid = { refused = "Directory", why = "…", issue = N }`: the de-identification refuses
    /// the file, in both runs, with this variant of `DeidError`. Absent: it de-identifies it.
    pub deid: Option<DeidExpect>,
    /// `fileset = { refused = "MissingKey", why = "…" }`: the File-set builder refuses the file
    /// with this variant of `InstanceError` when the run gathers its source's files into a
    /// File-set (`fileset`). Absent: it files it, or takes it out as the same instance as a file
    /// before it. Public corpus only.
    pub fileset: Option<FilesetExpect>,
    /// `pixels = { error = "Missing", why = "…" }`: an image of the file, a data set at any depth
    /// that holds pixel data, has no pixel description, or does not have all its frames, native
    /// or decoded by the library, and each such image fails with this variant of
    /// `PixelDescriptionError`, `NativeFrameError`, `FrameError` or `CodecError` (`pixels`). Absent:
    /// none fails.
    pub pixels: Option<PixelsExpect>,
}

/// `[decoded."<file id>"]`: where the decoded frames of an image are known not to agree with a
/// peer's, or the peer or the library cannot decode it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecodedExpect {
    /// DCMTK's decoder (`dcmdrle`, `dcmdjpeg`, `dcmdjpls`).
    pub dcmtk: Option<PeerExpect>,
    /// GDCM's decoder (`gdcmconv --raw`).
    pub gdcm: Option<PeerExpect>,
    /// The library's own decoder, where it cannot decode the image: no comparison is made.
    pub ours: Option<PeerExpect>,
    /// The id of a file that has the same image uncompressed: the frames the library decodes must be
    /// those, all of them. For an image that no peer decodes.
    pub original: Option<String>,
}

/// What one decoder does with an image where that is not agreement within the tolerance, or is more.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerExpect {
    /// `"refuses"` (it fails, or exits with an error), `"differs"` (its frames are beyond the
    /// tolerance, or not of the layout of ours at all), or, for a lossy transfer syntax only,
    /// `"exact"` (every sample is ours, which the tolerance does not ask for).
    pub outcome: PeerOutcome,
    /// Why, by what the decoder says or does, never identifying values.
    pub why: String,
    /// For `differs`, required: `"samples"` (decoded, beyond the tolerance) or `"layout"` (not
    /// samples of the shape ours are). Absent for the others.
    pub nature: Option<Nature>,
    /// For `differs` of `"samples"`, required: the largest absolute difference seen. A larger
    /// one fails the run, so that a difference does not grow unnoticed.
    pub max_abs: Option<u64>,
}

/// `nature` of a decoder that `differs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Nature {
    /// It decodes samples of our shape, beyond the tolerance.
    Samples,
    /// Its output is not samples of the shape ours are.
    Layout,
}

/// `outcome` of a `[decoded."<file id>"]` decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeerOutcome {
    /// The decoder fails on the image.
    Refuses,
    /// The decoder decodes the image to other samples than the library's.
    Differs,
    /// The decoder decodes the image of a lossy transfer syntax to the samples of the library, all
    /// of them. A file of which that is not stated must have a difference, so that the exact ones
    /// are known, and none is lost unnoticed.
    Exact,
}

/// `expect.pixels`: the attributes of an image of the file describe no pixel data, or not all the
/// frames they declare are there or can be decoded.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelsExpect {
    /// The error, as [`pixels::Failure::name`] spells it: `"Missing"`, `"Truncated"`.
    pub error: pixels::Failure,
    /// Why: the attributes at fault, or what the lengths are, never identifying values.
    pub why: String,
}

/// `expect.fileset`: the File-set builder refuses the file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesetExpect {
    /// The refusal, as [`fileset::Refused::name`] spells it: `"MissingKey"`, `"Conflict"`.
    pub refused: fileset::Refused,
    /// Why the file is refused, by its structure, never by values from it.
    pub why: String,
}

/// `expect.deid`: the de-identification refuses the file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeidExpect {
    /// The refusal, as [`Refused::name`] spells it: `"Directory"`, `"Edit(Read)"`.
    pub refused: Refused,
    /// Why the file is refused.
    pub why: String,
    /// The issue tracking the refusal, where it is a fault of the library.
    #[allow(dead_code)]
    pub issue: Option<u32>,
}

/// `expect.validate_false`: false findings of the validator on a file, tracked by an issue.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidateFalse {
    /// Sorted, each once, none of `expect.validate`'s.
    pub rules: Vec<String>,
    /// Required: the issue tracking the fault.
    pub issue: Option<u32>,
    /// Why the findings are false.
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ParseExpect {
    /// `parse = "ok"`.
    Ok(OkMarker),
    /// `parse = { error = "Token.UnexpectedItem", issue = 25 }`.
    Error {
        error: String,
        /// The issue tracking support, when a good file fails: a known limitation, never a
        /// silent one.
        issue: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub enum OkMarker {
    #[serde(rename = "ok")]
    Ok,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum DumpExpect {
    /// `dump = "parity"`.
    Parity(ParityMarker),
    /// `dump = { skip = "why", issue = 32 }`: known not to match yet. Checked anyway, so a skip
    /// that has started to pass is reported and removed.
    Skip { skip: String, issue: Option<u32> },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub enum ParityMarker {
    #[serde(rename = "parity")]
    Parity,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum RoundTripExpect {
    /// `roundtrip = "exact"`: written back as read, the file reproduces its bytes.
    Exact(ExactMarker),
    /// `roundtrip = { skip = "why", issue = N }`: known not to. Checked anyway, like a dump skip.
    Skip { skip: String, issue: Option<u32> },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum JsonExpect {
    /// `json = { lossy = "why" }`: elements the lenient encoding loses data of come back under
    /// their tags, their values not compared; everything else trips exactly.
    Lossy { lossy: String },
    /// `json = { skip = "why", issue = N }`: decoding fails on such an element; without them the
    /// trip holds. Checked anyway, like a dump skip.
    Skip { skip: String, issue: Option<u32> },
}

/// `dcm2json = { skip = "why", issue = N }`: our DICOM JSON is known not to be at parity with
/// `dcm2json`'s. Checked anyway, like a dump skip.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dcm2jsonExpect {
    pub skip: String,
    #[allow(dead_code)]
    pub issue: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub enum ExactMarker {
    #[serde(rename = "exact")]
    Exact,
}

impl Manifest {
    /// Reads and validates the manifest at `path`.
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::load_as(path, false)
    }

    /// Reads and validates the manifest of a local collection at `path`: no sources, every
    /// `path` relative to the folder (`local`). Returns its text too, which `--groups` reads the
    /// `expect` tables of as written.
    pub fn load_local(path: &Path) -> Result<(String, Self), String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let manifest = Self::parse(&text, true).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok((text, manifest))
    }

    fn load_as(path: &Path, local: bool) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&text, local).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Parses and validates manifest `text`.
    pub fn parse(text: &str, local: bool) -> Result<Self, String> {
        let manifest: Manifest = toml::from_str(text).map_err(|e| e.to_string())?;
        let problems = manifest.problems(local);
        if problems.is_empty() {
            Ok(manifest)
        } else {
            Err(format!(
                "{} problem(s):
  - {}",
                problems.len(),
                problems.join(
                    "
  - "
                )
            ))
        }
    }

    /// Everything wrong with the manifest beyond what the schema types catch.
    fn problems(&self, local: bool) -> Vec<String> {
        let mut problems = Vec::new();
        if local && !self.sources.is_empty() {
            problems.push(
                "a local manifest has no sources: each path is relative to its folder".to_owned(),
            );
        }
        if self.schema != SCHEMA {
            problems.push(format!(
                "schema {} is not the {SCHEMA} this harness reads",
                self.schema
            ));
        }
        for (name, source) in &self.sources {
            if source.terms.trim().is_empty() {
                problems.push(format!(
                    "source {name}: terms must be recorded (ADR 0001 §2)"
                ));
            }
            if source.url.contains("{commit}") && source.commit.is_none() {
                problems.push(format!(
                    "source {name}: url uses {{commit}} but none is pinned"
                ));
            }
            if let Some(archive) = &source.archive
                && !is_sha256(&archive.sha256)
            {
                problems.push(format!(
                    "source {name}: archive sha256 is not 64 lowercase hex"
                ));
            }
        }
        // A lossless syntax decodes exactly, whatever a manifest would allow.
        for syntax in crate::pixel_parity::SYNTAXES.iter().filter(|s| s.lossless) {
            let keyword = dcmkit::dictionary::uid(syntax.uid).map(|entry| entry.keyword);
            let allowed = keyword.and_then(|keyword| self.decoded_tolerance.get(keyword));
            if let Some(allowed) = allowed
                && (allowed.max_abs, allowed.mse) != (0, 0.0)
            {
                problems.push(format!(
                    "decoded_tolerance.{}: a lossless transfer syntax is exact, max_abs = 0 and \
                     mse = 0.0",
                    keyword.unwrap_or_default()
                ));
            }
        }
        let mut ids = BTreeSet::new();
        let mut hashes = BTreeMap::new();
        for (id, expect) in &self.decoded {
            if !self.files.iter().any(|entry| entry.id == *id) {
                problems.push(format!("decoded.{id}: no such file"));
            }
            let peers = [
                ("dcmtk", &expect.dcmtk),
                ("gdcm", &expect.gdcm),
                ("ours", &expect.ours),
            ];
            if peers.iter().all(|(_, peer)| peer.is_none()) && expect.original.is_none() {
                problems.push(format!("decoded.{id}: names no decoder"));
            }
            if let Some(original) = &expect.original
                && (original == id || !self.files.iter().any(|entry| entry.id == *original))
            {
                problems.push(format!("decoded.{id}.original: no other file {original}"));
            }
            if let Some(original) = &expect.original
                && let Some(entry) = self.files.iter().find(|entry| entry.id == *original)
            {
                // What `originals` finds in the file itself, told at load from what the manifest
                // declares: an original is native, so its transfer syntax must be declared and
                // must not be an encapsulated one (PS3.5 Annex A.4). A file that is not declared
                // is refused, not let through, as the rule could not say what it is.
                match entry.transfer_syntax.as_deref() {
                    None => problems.push(format!(
                        "decoded.{id}.original: {original} must declare its transfer_syntax, to \
                         show that it is not encapsulated"
                    )),
                    Some(keyword) if is_encapsulated_keyword(keyword) => {
                        problems.push(format!(
                            "decoded.{id}.original: {original} is {keyword}, encapsulated itself; \
                             an original is uncompressed"
                        ));
                    }
                    Some(_) => {}
                }
            }
            let syntax = self.files.iter().find(|entry| entry.id == *id);
            let syntax = syntax.and_then(|entry| entry.transfer_syntax.as_deref());
            let lossy = crate::pixel_parity::SYNTAXES.iter().any(|row| {
                let keyword = dcmkit::dictionary::uid(row.uid).map(|entry| entry.keyword);
                !row.lossless && keyword == syntax
            });
            for (name, peer) in peers {
                let Some(peer) = peer else { continue };
                if peer.outcome == PeerOutcome::Exact && !lossy {
                    problems.push(format!(
                        "decoded.{id}.{name}: `exact` is for a lossy transfer syntax; the frames \
                         of any other must be"
                    ));
                }
                if peer.why.trim().is_empty() {
                    problems.push(format!("decoded.{id}.{name}: say why"));
                }
                let differs = peer.outcome == PeerOutcome::Differs;
                if differs != peer.nature.is_some() {
                    problems.push(format!(
                        "decoded.{id}.{name}: `differs`, and only it, states its nature"
                    ));
                }
                if (peer.nature == Some(Nature::Samples)) != peer.max_abs.is_some() {
                    problems.push(format!(
                        "decoded.{id}.{name}: a difference of samples, and only it, states \
                         its max_abs"
                    ));
                }
                if name == "ours" && peer.outcome != PeerOutcome::Refuses {
                    problems.push(format!(
                        "decoded.{id}.ours: the library's own decoder can only refuse"
                    ));
                }
            }
        }
        for entry in &self.files {
            let id = &entry.id;
            if !ids.insert(id.as_str()) {
                problems.push(format!("{id}: duplicate id"));
            }
            if local {
                if !entry.source.is_empty() {
                    problems.push(format!("{id}: a local entry has no source"));
                }
                if !is_relative_path(&entry.path) {
                    problems.push(format!(
                        "{id}: path must be relative to the folder, without `..`"
                    ));
                }
            } else {
                if !self.sources.contains_key(&entry.source) {
                    problems.push(format!("{id}: unknown source {}", entry.source));
                }
                if !entry.reviewed {
                    problems.push(format!(
                        "{id}: reviewed = false is for a local collection's manifest"
                    ));
                }
            }
            if !is_sha256(&entry.sha256) {
                problems.push(format!("{id}: sha256 is not 64 lowercase hex"));
            } else if let Some(other) = hashes.insert(entry.sha256.as_str(), id.as_str()) {
                problems.push(format!("{id}: same content as {other}; list it once"));
            }
            match &entry.expect.parse {
                ParseExpect::Ok(_) => {
                    if entry.transfer_syntax.is_none() {
                        problems.push(format!(
                            "{id}: parses, so it must declare its transfer_syntax"
                        ));
                    }
                }
                ParseExpect::Error { error, issue } => {
                    if error.trim().is_empty() {
                        problems.push(format!("{id}: an expected error must be named"));
                    }
                    if entry.class == Class::Good && issue.is_none() {
                        problems.push(format!(
                            "{id}: a good file that fails to parse is a known limitation and \
                             must reference its issue"
                        ));
                    }
                    if entry.expect.dump.is_some()
                        || entry.expect.roundtrip.is_some()
                        || entry.expect.json.is_some()
                        || entry.expect.dcm2json.is_some()
                    {
                        problems.push(format!(
                            "{id}: no dump, roundtrip, json or dcm2json expectation for a file \
                             that fails to parse"
                        ));
                    }
                }
            }
            if entry.read == ReadMode::Raw && entry.expect.roundtrip.is_some() {
                problems.push(format!(
                    "{id}: a bare data set has no Part-10 header to reproduce, so no roundtrip \
                     expectation"
                ));
            }
            let dump_skip = match &entry.expect.dump {
                Some(DumpExpect::Skip { skip, .. }) => Some(skip),
                _ => None,
            };
            let roundtrip_skip = match &entry.expect.roundtrip {
                Some(RoundTripExpect::Skip { skip, .. }) => Some(skip),
                _ => None,
            };
            let json_reason = match &entry.expect.json {
                Some(JsonExpect::Lossy { lossy: why } | JsonExpect::Skip { skip: why, .. }) => {
                    Some(why)
                }
                None => None,
            };
            if let Some(rules) = &entry.expect.validate {
                problems.extend(
                    validate_problems("expect.validate", rules).map(|p| format!("{id}: {p}")),
                );
            }
            if let Some(tracked) = &entry.expect.validate_false {
                problems.extend(
                    validate_problems("expect.validate_false.rules", &tracked.rules)
                        .map(|p| format!("{id}: {p}")),
                );
                if tracked.issue.is_none() {
                    problems.push(format!(
                        "{id}: expect.validate_false must reference the issue tracking the fault"
                    ));
                }
                if tracked.why.trim().is_empty() {
                    problems.push(format!("{id}: expect.validate_false must say why"));
                }
                let genuine = entry.expect.validate.iter().flatten();
                let both: Vec<&str> = genuine
                    .filter(|rule| tracked.rules.contains(rule))
                    .map(String::as_str)
                    .collect();
                if !both.is_empty() {
                    problems.push(format!(
                        "{id}: {} in both expect.validate and expect.validate_false",
                        both.join(", ")
                    ));
                }
            }
            if let Some(deid) = &entry.expect.deid
                && deid.why.trim().is_empty()
            {
                problems.push(format!("{id}: expect.deid must say why"));
            }
            if let Some(expected) = &entry.expect.fileset {
                if expected.why.trim().is_empty() {
                    problems.push(format!("{id}: expect.fileset must say why"));
                }
                if local {
                    problems.push(format!(
                        "{id}: expect.fileset is for the public corpus, whose sources make the \
                         File-sets"
                    ));
                } else if !fileset::is_member(entry) {
                    problems.push(format!(
                        "{id}: expect.fileset is for a file that parses as a Part-10 file, the \
                         members of a File-set"
                    ));
                }
            }
            if let Some(problem) = pixels::expectation_problem(entry) {
                problems.push(format!("{id}: {problem}"));
            }
            let dcm2json_skip = entry.expect.dcm2json.as_ref().map(|e| &e.skip);
            if dump_skip
                .into_iter()
                .chain(roundtrip_skip)
                .chain(json_reason)
                .chain(dcm2json_skip)
                .any(|s| s.trim().is_empty())
            {
                problems.push(format!("{id}: a skip must say why"));
            }
        }
        problems
    }
}

/// What is wrong with a list of rules, the key `key`: empty (leave the key out instead), not
/// sorted, an id twice, or an id that is no rule's.
fn validate_problems<'r>(key: &'r str, rules: &'r [String]) -> impl Iterator<Item = String> + 'r {
    let empty = rules
        .is_empty()
        .then(|| format!("{key} is empty: leave the key out"));
    let unsorted = rules
        .windows(2)
        .any(|pair| pair[0] >= pair[1])
        .then(|| format!("{key} must be sorted, each rule once, as --report prints it"));
    let unknown = rules
        .iter()
        .filter(|rule| parse_rule(rule).is_none())
        .map(move |rule| format!("{key}: {rule:?} is no rule of dcmkit::validate"));
    empty.into_iter().chain(unsorted).chain(unknown)
}

/// The rule `text` names as it displays, `V` and four digits: `V0101`.
fn parse_rule(text: &str) -> Option<dcmkit::validate::Rule> {
    let digits = text.strip_prefix('V')?;
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    dcmkit::validate::Rule::from_number(digits.parse().ok()?)
}

/// Whether `path` stays inside the folder it is relative to.
fn is_relative_path(path: &str) -> bool {
    use std::path::Component;
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

pub fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether the transfer syntax of this keyword is one of the encapsulated ones (PS3.5 Annex A.4),
/// as the library knows them.
fn is_encapsulated_keyword(keyword: &str) -> bool {
    dcmkit::dictionary::uid_by_keyword(keyword)
        .and_then(|entry| dcmkit::encoding::TransferSyntax::from_uid(entry.value))
        .is_some_and(dcmkit::encoding::TransferSyntax::is_encapsulated)
}

#[cfg(test)]
mod tests {
    use super::{
        Dcm2jsonExpect, DeidExpect, DumpExpect, FilesetExpect, JsonExpect, Manifest, Nature,
        ParseExpect, PeerOutcome, PixelsExpect, ReadMode, RoundTripExpect, ValidateFalse,
    };
    use crate::deid::Refused;
    use crate::fileset;
    use crate::pixels;

    const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn parse(text: &str) -> Result<Manifest, String> {
        let manifest: Manifest = toml::from_str(text).map_err(|e| e.to_string())?;
        let problems = manifest.problems(false);
        if problems.is_empty() {
            Ok(manifest)
        } else {
            Err(problems.join("\n"))
        }
    }

    fn with_files(files: &str) -> String {
        format!(
            r#"schema = 9
[sources.s]
url = "https://example.org/{{commit}}/{{path}}"
commit = "0123"
terms = "test"
{files}"#
        )
    }

    #[test]
    fn reads_the_adr_shapes() {
        let manifest = parse(&with_files(&format!(
            r#"
[[file]]
id = "s/good.dcm"
source = "s"
path = "good.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
features = ["x"]
expect = {{ parse = "ok", dump = "parity", roundtrip = "exact" }}

[[file]]
id = "s/bad.dcm"
source = "s"
path = "bad.dcm"
sha256 = "{HASH_B}"
class = "bad"
expect = {{ parse = {{ error = "MissingMagic" }} }}
"#
        )))
        .expect("valid");
        assert_eq!(manifest.files.len(), 2);
        assert!(matches!(manifest.files[0].expect.parse, ParseExpect::Ok(_)));
        assert!(matches!(
            manifest.files[0].expect.dump,
            Some(DumpExpect::Parity(_))
        ));
        assert!(matches!(
            manifest.files[0].expect.roundtrip,
            Some(RoundTripExpect::Exact(_))
        ));
        assert_eq!(
            manifest.files[1].expect.parse,
            ParseExpect::Error {
                error: "MissingMagic".into(),
                issue: None
            }
        );
        assert_eq!(manifest.files[0].read, ReadMode::Part10, "the default");
    }

    // Covers: REQ-CODEC-0005, REQ-CODEC-0006
    #[test]
    fn reads_the_tolerances_and_what_a_decoder_is_known_to_do() {
        let file = format!(
            r#"
[decoded_tolerance.RLELossless]
max_abs = 0
mse = 0.0

[[file]]
id = "s/rle.dcm"
source = "s"
path = "rle.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "RLELossless"
expect = {{ parse = "ok" }}
"#
        );
        let with = |decoded: &str| parse(&with_files(&format!("{file}{decoded}")));
        let manifest = with(
            r#"
[decoded."s/rle.dcm"]
gdcm = { outcome = "refuses", why = "aborts" }
dcmtk = { outcome = "differs", nature = "samples", max_abs = 7, why = "other samples" }
"#,
        )
        .expect("valid");
        assert_eq!(manifest.decoded_tolerance["RLELossless"].max_abs, 0);
        let expect = &manifest.decoded["s/rle.dcm"];
        assert_eq!(
            expect.gdcm.as_ref().map(|peer| peer.outcome),
            Some(PeerOutcome::Refuses)
        );
        let dcmtk = expect.dcmtk.as_ref().expect("stated");
        assert_eq!(
            (dcmtk.nature, dcmtk.max_abs),
            (Some(Nature::Samples), Some(7))
        );
        assert!(expect.ours.is_none());

        for (decoded, problem) in [
            (
                "[decoded.\"s/other.dcm\"]\ngdcm = { outcome = \"refuses\", why = \"x\" }",
                "no such file",
            ),
            ("[decoded.\"s/rle.dcm\"]", "names no decoder"),
            (
                "[decoded.\"s/rle.dcm\"]\noriginal = \"s/rle.dcm\"",
                "no other file",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\noriginal = \"s/other.dcm\"",
                "no other file",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\ngdcm = { outcome = \"refuses\", why = \" \" }",
                "say why",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\nours = { outcome = \"differs\", nature = \"layout\", why = \"x\" }",
                "can only refuse",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\ngdcm = { outcome = \"differs\", why = \"x\" }",
                "states its nature",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\ngdcm = { outcome = \"refuses\", nature = \"layout\", why = \"x\" }",
                "states its nature",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\ngdcm = { outcome = \"differs\", nature = \"samples\", why = \"x\" }",
                "states its max_abs",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\ngdcm = { outcome = \"differs\", nature = \"layout\", max_abs = 1, why = \"x\" }",
                "states its max_abs",
            ),
            (
                "[decoded.\"s/rle.dcm\"]\ngdcm = { outcome = \"exact\", why = \"x\" }",
                "is for a lossy transfer syntax",
            ),
        ] {
            let error = with(decoded).expect_err(decoded);
            assert!(error.contains(problem), "{decoded}: {error}");
        }
        // Of a lossy one, that the samples are exact is stated.
        let lossy = file.replace("RLELossless", "JPEGBaseline8Bit");
        let with = |decoded: &str| {
            parse(&with_files(&format!(
                "{lossy}[decoded.\"s/rle.dcm\"]\n{decoded}"
            )))
        };
        let manifest = with("dcmtk = { outcome = \"exact\", why = \"flat\" }").expect("valid");
        let dcmtk = manifest.decoded["s/rle.dcm"].dcmtk.as_ref();
        assert_eq!(dcmtk.map(|peer| peer.outcome), Some(PeerOutcome::Exact));
        for decoded in [
            "dcmtk = { outcome = \"exact\", why = \"\" }",
            "dcmtk = { outcome = \"exact\", max_abs = 0, why = \"x\" }",
            "ours = { outcome = \"exact\", why = \"x\" }",
        ] {
            assert!(with(decoded).is_err(), "{decoded}");
        }
        // A lossless syntax has an exact tolerance, and only that.
        let loose = parse(&with_files(
            "[decoded_tolerance.RLELossless]\nmax_abs = 1\nmse = 0.0\n",
        ))
        .expect_err("RLE Lossless is lossless");
        assert!(loose.contains("is exact"), "{loose}");
        let loose = parse(&with_files(
            "[decoded_tolerance.RLELossless]\nmax_abs = 0\nmse = 0.5\n",
        ));
        assert!(loose.is_err());
        // Unknown keys and outcomes are errors, as everywhere in the manifest.
        let with = |decoded: &str| parse(&with_files(&format!("{file}{decoded}")));
        assert!(
            with("[decoded.\"s/rle.dcm\"]\nzstd = { outcome = \"refuses\", why = \"x\" }").is_err()
        );
        assert!(
            with("[decoded.\"s/rle.dcm\"]\ngdcm = { outcome = \"fails\", why = \"x\" }").is_err()
        );
    }

    #[test]
    fn a_raw_file_is_read_raw_and_never_round_tripped() {
        let raw = |expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/raw.dcm"
source = "s"
path = "raw.dcm"
sha256 = "{HASH_A}"
class = "bad"
read = "raw"
transfer_syntax = "ImplicitVRLittleEndian"
expect = {{ {expect} }}
"#
            ))
        };
        let manifest = parse(&raw(r#"parse = "ok", dump = "parity""#)).expect("valid");
        assert_eq!(manifest.files[0].read, ReadMode::Raw);
        let err = parse(&raw(r#"parse = "ok", roundtrip = { skip = "x" }"#)).unwrap_err();
        assert!(err.contains("no Part-10 header to reproduce"), "{err}");
    }

    #[test]
    fn json_exceptions_are_explicit_and_say_why() {
        let file = |expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
expect = {{ {expect} }}
"#
            ))
        };
        let manifest = parse(&file(r#"parse = "ok", json = { lossy = "x" }"#)).expect("valid");
        assert!(matches!(
            manifest.files[0].expect.json,
            Some(JsonExpect::Lossy { .. })
        ));
        let manifest =
            parse(&file(r#"parse = "ok", json = { skip = "x", issue = 41 }"#)).expect("valid");
        assert!(matches!(
            manifest.files[0].expect.json,
            Some(JsonExpect::Skip {
                issue: Some(41),
                ..
            })
        ));
        let err = parse(&file(r#"parse = "ok", json = { lossy = "" }"#)).unwrap_err();
        assert!(err.contains("a skip must say why"), "{err}");
        assert!(parse(&file(r#"parse = "ok", json = "exact""#)).is_err());
    }

    #[test]
    fn dcm2json_exceptions_are_skips_that_say_why() {
        let file = |expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
expect = {{ {expect} }}
"#
            ))
        };
        let manifest = parse(&file(r#"parse = "ok""#)).expect("valid");
        assert_eq!(manifest.files[0].expect.dcm2json, None, "parity");
        let manifest = parse(&file(
            r#"parse = "ok", dcm2json = { skip = "x", issue = 7 }"#,
        ))
        .expect("valid");
        assert_eq!(
            manifest.files[0].expect.dcm2json,
            Some(Dcm2jsonExpect {
                skip: "x".into(),
                issue: Some(7)
            })
        );
        let err = parse(&file(r#"parse = "ok", dcm2json = { skip = " " }"#)).unwrap_err();
        assert!(err.contains("a skip must say why"), "{err}");
        assert!(parse(&file(r#"parse = "ok", dcm2json = "parity""#)).is_err());
        assert!(parse(&file(r#"parse = "ok", dcm2json = { skip = "x", why = 1 }"#)).is_err());
    }

    #[test]
    fn validate_lists_sorted_distinct_rules() {
        let file = |expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "bad"
expect = {{ {expect} }}
"#
            ))
        };
        let manifest = parse(&file(r#"parse = { error = "X" }"#)).expect("valid");
        assert_eq!(manifest.files[0].expect.validate, None, "known-good");
        // A file that fails strict reading may still be validated after a recovering read.
        let manifest = parse(&file(
            r#"parse = { error = "X" }, validate = ["V0101", "V0402"]"#,
        ))
        .expect("valid");
        assert_eq!(
            manifest.files[0].expect.validate.as_deref(),
            Some(&["V0101".to_owned(), "V0402".to_owned()][..])
        );
        for (validate, expected) in [
            ("[]", "expect.validate is empty"),
            (r#"["V0402", "V0101"]"#, "must be sorted"),
            (r#"["V0101", "V0101"]"#, "must be sorted"),
            (r#"["V0999"]"#, r#""V0999" is no rule"#),
            (r#"["V101"]"#, r#""V101" is no rule"#),
            (r#"["v0101"]"#, r#""v0101" is no rule"#),
            (r#"["V+101"]"#, r#""V+101" is no rule"#),
        ] {
            let err = parse(&file(&format!(
                r#"parse = {{ error = "X" }}, validate = {validate}"#
            )))
            .unwrap_err();
            assert!(err.contains(expected), "{validate}: {err}");
        }
        assert!(parse(&file(r#"parse = { error = "X" }, validate = "V0101""#)).is_err());
    }

    #[test]
    fn validate_false_lists_tracked_rules_apart() {
        let file = |expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
expect = {{ parse = "ok", {expect} }}
"#
            ))
        };
        let manifest = parse(&file(
            r#"validate = ["V0302"], validate_false = { rules = ["V0001"], issue = 274, why = "x" }"#,
        ))
        .expect("valid");
        assert_eq!(
            manifest.files[0].expect.validate_false,
            Some(ValidateFalse {
                rules: vec!["V0001".into()],
                issue: Some(274),
                why: "x".into()
            })
        );
        for (expect, expected) in [
            (
                r#"validate_false = { rules = [], issue = 1, why = "x" }"#,
                "expect.validate_false.rules is empty",
            ),
            (
                r#"validate_false = { rules = ["V0101", "V0001"], issue = 1, why = "x" }"#,
                "expect.validate_false.rules must be sorted",
            ),
            (
                r#"validate_false = { rules = ["V9999"], issue = 1, why = "x" }"#,
                r#""V9999" is no rule"#,
            ),
            (
                r#"validate_false = { rules = ["V0001"], why = "x" }"#,
                "must reference the issue",
            ),
            (
                r#"validate_false = { rules = ["V0001"], issue = 1, why = " " }"#,
                "expect.validate_false must say why",
            ),
            (
                r#"validate = ["V0001", "V0302"], validate_false = { rules = ["V0001"], issue = 1, why = "x" }"#,
                "V0001 in both",
            ),
        ] {
            let err = parse(&file(expect)).unwrap_err();
            assert!(err.contains(expected), "{expect}: {err}");
        }
        assert!(
            parse(&file(
                r#"validate_false = { rules = ["V0001"], issue = 1, why = "x", note = "y" }"#
            ))
            .is_err(),
            "unknown keys"
        );
        assert!(
            parse(&file(
                r#"validate_false = { rules = ["V0001"], issue = 1 }"#
            ))
            .is_err()
        );
    }

    #[test]
    fn deid_names_the_refusal_and_says_why() {
        let file = |expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
expect = {{ parse = "ok", {expect} }}
"#
            ))
        };
        let manifest = parse(&file(
            r#"deid = { refused = "Directory", why = "a DICOMDIR" }"#,
        ))
        .expect("valid");
        assert_eq!(
            manifest.files[0].expect.deid,
            Some(DeidExpect {
                refused: Refused::Directory,
                why: "a DICOMDIR".into(),
                issue: None
            })
        );
        let manifest = parse(&file(
            r#"deid = { refused = "Edit(Read)", why = "x", issue = 389 }"#,
        ))
        .expect("valid");
        let deid = manifest.files[0].expect.deid.as_ref().expect("listed");
        assert_eq!((deid.refused, deid.issue), (Refused::EditRead, Some(389)));

        let err = parse(&file(r#"deid = { refused = "Directory", why = " " }"#)).unwrap_err();
        assert!(err.contains("expect.deid must say why"), "{err}");
        for expect in [
            r#"deid = { refused = "Dicomdir", why = "x" }"#,
            r#"deid = { refused = "other", why = "x" }"#,
        ] {
            let err = parse(&file(expect)).unwrap_err();
            assert!(
                err.contains("is no refusal of the de-identification"),
                "{expect}: {err}"
            );
        }
        for expect in [
            r#"deid = { refused = "Directory" }"#,
            r#"deid = { why = "x" }"#,
            r#"deid = { refused = "Directory", why = "x", note = "y" }"#,
            r#"deid = "Directory""#,
        ] {
            assert!(parse(&file(expect)).is_err(), "{expect}");
        }
    }

    #[test]
    fn fileset_names_the_refusal_and_says_why() {
        let file = |read: &str, parse_as: &str, expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
{read}
expect = {{ parse = {parse_as}, {expect} }}
"#
            ))
        };
        let manifest = parse(&file(
            "",
            r#""ok""#,
            r#"fileset = { refused = "MissingKey", why = "no Patient ID" }"#,
        ))
        .expect("valid");
        assert_eq!(
            manifest.files[0].expect.fileset,
            Some(FilesetExpect {
                refused: fileset::Refused::MissingKey,
                why: "no Patient ID".into(),
            })
        );

        let err = parse(&file(
            "",
            r#""ok""#,
            r#"fileset = { refused = "Conflict", why = "" }"#,
        ))
        .unwrap_err();
        assert!(err.contains("expect.fileset must say why"), "{err}");
        let err = parse(&file(
            "",
            r#""ok""#,
            r#"fileset = { refused = "Missing", why = "x" }"#,
        ))
        .unwrap_err();
        assert!(
            err.contains("is no refusal of the File-set builder"),
            "{err}"
        );
        // Only a file that parses as a Part-10 file is a member of a File-set.
        for (read, parse_as) in [
            (r#"read = "raw""#, r#""ok""#),
            ("", r#"{ error = "Token.Decode.UnexpectedEof", issue = 1 }"#),
        ] {
            let err = parse(&file(
                read,
                parse_as,
                r#"fileset = { refused = "Read", why = "x" }"#,
            ))
            .unwrap_err();
            assert!(err.contains("the members of a File-set"), "{read}: {err}");
        }
        for expect in [
            r#"fileset = { refused = "Read" }"#,
            r#"fileset = { refused = "Read", why = "x", issue = 1 }"#,
            r#"fileset = "Read""#,
        ] {
            assert!(parse(&file("", r#""ok""#, expect)).is_err(), "{expect}");
        }
    }

    #[test]
    fn pixels_names_the_error_and_says_why() {
        let file = |read: &str, parse_as: &str, expect: &str| {
            with_files(&format!(
                r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ImplicitVRLittleEndian"
{read}
expect = {{ parse = {parse_as}, {expect} }}
"#
            ))
        };
        let missing = r#"pixels = { error = "Missing", why = "no Samples per Pixel" }"#;
        // A bare data set too.
        for read in ["", r#"read = "raw""#] {
            let manifest = parse(&file(read, r#""ok""#, missing)).expect("valid");
            assert_eq!(
                manifest.files[0].expect.pixels,
                Some(PixelsExpect {
                    error: pixels::Failure::Missing,
                    why: "no Samples per Pixel".into(),
                })
            );
        }
        for (parse_as, expect, problem) in [
            (
                r#""ok""#,
                r#"pixels = { error = "Missing", why = " " }"#,
                "expect.pixels must say why",
            ),
            (
                r#""ok""#,
                r#"pixels = { error = "NoRows", why = "x" }"#,
                "is no error of a pixel description",
            ),
            (
                r#"{ error = "Token.Decode.UnexpectedEof", issue = 1 }"#,
                missing,
                "expect.pixels is for a file that parses",
            ),
        ] {
            let err = parse(&file("", parse_as, expect)).unwrap_err();
            assert!(err.contains(problem), "{err}");
        }
        for expect in [
            r#"pixels = { error = "Missing" }"#,
            r#"pixels = { error = "Missing", why = "x", issue = 1 }"#,
            r#"pixels = "Missing""#,
        ] {
            assert!(parse(&file("", r#""ok""#, expect)).is_err(), "{expect}");
        }
    }

    #[test]
    fn every_rule_reads_back_from_its_text() {
        for number in 0..10_000 {
            if let Some(rule) = dcmkit::validate::Rule::from_number(number) {
                assert_eq!(super::parse_rule(&rule.to_string()), Some(rule));
            }
        }
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let text = with_files(&format!(
            r#"
[[file]]
id = "s/good.dcm"
source = "s"
path = "good.dcm"
sha256 = "{HASH_A}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
expect = {{ parse = "ok", dmup = "parity" }}
"#
        ));
        assert!(
            parse(&text).is_err(),
            "a typo must not disable an expectation"
        );
    }

    // Covers: REQ-CODEC-0010
    #[test]
    fn an_original_is_declared_and_not_encapsulated() {
        let file = |id: &str, hash: &str, syntax: &str| {
            format!(
                r#"
[[file]]
id = "s/{id}.dcm"
source = "s"
path = "{id}.dcm"
sha256 = "{hash}"
class = "good"
{syntax}
expect = {{ parse = "ok" }}
"#
            )
        };
        let compressed = file("c", HASH_A, r#"transfer_syntax = "RLELossless""#);
        let text = |original: String| {
            parse(&with_files(&format!(
                "{compressed}{original}\n[decoded.\"s/c.dcm\"]\noriginal = \"s/o.dcm\"\n"
            )))
        };
        for syntax in ["ExplicitVRLittleEndian", "DeflatedExplicitVRLittleEndian"] {
            let native = file("o", HASH_B, &format!("transfer_syntax = \"{syntax}\""));
            text(native).expect(syntax);
        }
        for syntax in [
            "RLELossless",
            "JPEG2000Lossless",
            "DeflatedImageFrameCompression",
        ] {
            let encapsulated = file("o", HASH_B, &format!("transfer_syntax = \"{syntax}\""));
            let error = text(encapsulated).unwrap_err();
            assert!(error.contains("encapsulated itself"), "{syntax}: {error}");
        }
        let undeclared = text(file("o", HASH_B, "")).unwrap_err();
        assert!(
            undeclared.contains("must declare its transfer_syntax"),
            "{undeclared}"
        );
    }

    #[test]
    fn a_failing_good_file_needs_an_issue() {
        let text = with_files(&format!(
            r#"
[[file]]
id = "s/good.dcm"
source = "s"
path = "good.dcm"
sha256 = "{HASH_A}"
class = "good"
expect = {{ parse = {{ error = "Token.UnexpectedItem" }} }}
"#
        ));
        let err = parse(&text).unwrap_err();
        assert!(err.contains("must reference its issue"), "{err}");
    }

    #[test]
    fn duplicates_and_undeclared_transfer_syntax_are_problems() {
        let text = with_files(&format!(
            r#"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{HASH_A}"
class = "good"
expect = {{ parse = "ok" }}

[[file]]
id = "s/a.dcm"
source = "nope"
path = "b.dcm"
sha256 = "{HASH_A}"
class = "bad"
expect = {{ parse = {{ error = "X" }}, roundtrip = {{ skip = " " }} }}
"#
        ));
        let err = parse(&text).unwrap_err();
        for expected in [
            "must declare its transfer_syntax",
            "duplicate id",
            "unknown source nope",
            "same content as",
            "no dump, roundtrip, json or dcm2json expectation",
            "a skip must say why",
        ] {
            assert!(err.contains(expected), "missing {expected:?} in:\n{err}");
        }
    }
}
