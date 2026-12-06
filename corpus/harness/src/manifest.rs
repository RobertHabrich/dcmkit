//! `corpus/manifest.toml`: the schema of ADR 0001 §4, and the checks that keep it honest.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;

/// The manifest schema this harness reads. Bumped when a harness adds an `expect` key.
pub const SCHEMA: u32 = 5;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub sources: BTreeMap<String, Source>,
    #[serde(rename = "file")]
    pub files: Vec<Entry>,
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
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let problems = manifest.problems();
        if problems.is_empty() {
            Ok(manifest)
        } else {
            Err(format!(
                "{}: {} problem(s):\n  - {}",
                path.display(),
                problems.len(),
                problems.join("\n  - ")
            ))
        }
    }

    /// Everything wrong with the manifest beyond what the schema types catch.
    fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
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
        let mut ids = BTreeSet::new();
        let mut hashes = BTreeMap::new();
        for entry in &self.files {
            let id = &entry.id;
            if !ids.insert(id.as_str()) {
                problems.push(format!("{id}: duplicate id"));
            }
            if !self.sources.contains_key(&entry.source) {
                problems.push(format!("{id}: unknown source {}", entry.source));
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

pub fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::{
        Dcm2jsonExpect, DumpExpect, JsonExpect, Manifest, ParseExpect, ReadMode, RoundTripExpect,
    };

    const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn parse(text: &str) -> Result<Manifest, String> {
        let manifest: Manifest = toml::from_str(text).map_err(|e| e.to_string())?;
        let problems = manifest.problems();
        if problems.is_empty() {
            Ok(manifest)
        } else {
            Err(problems.join("\n"))
        }
    }

    fn with_files(files: &str) -> String {
        format!(
            r#"schema = 5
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
