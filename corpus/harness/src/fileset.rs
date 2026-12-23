//! File-sets of the corpus files (REQ-PARSE-0015; the DICOMDIR exit criterion of roadmap 0.5):
//! for each source of the manifest, its files gathered into one File-set with
//! [`FileSetBuilder::add_path`], under File IDs assigned in manifest order, and the DICOMDIR of
//! that File-set written.
//!
//! The members of a source's File-set are its files that parse as Part-10 files (`expect.parse =
//! "ok"`, not `read = "raw"`), in manifest order. Each is linked (else copied) into a scratch
//! folder, `target/corpus-fileset/<source>/F0000001` and so on, which is removed afterwards; the
//! cached file itself is not touched. Before a file is added, the harness takes it out if its
//! Media Storage SOP Instance UID (0002,0003) is that of a member before it in manifest order:
//! the corpus holds the same instance in several encodings, and a File-set holds an instance
//! once. Such a file is counted, not checked.
//!
//! Each member the builder refuses must be listed so in its entry, `expect.fileset = { refused =
//! "MissingKey", why = "…" }` with the [`InstanceError`] variant ([`Refused`]) and the reason; a
//! member refused otherwise, a member listed so and accepted, and a file listed so that is taken
//! out as a duplicate, each fail. The DICOMDIR of each source with an accepted member is written,
//! read back, and must give the directory model ([`Directory`]) no diagnostic. Under `--interop`
//! it is kept with the run's other outputs, which DCMTK and pydicom read at the end (`interop`).
//!
//! A run that selects files builds the File-set of each source it selects a file of whole, so
//! that what is a duplicate, and what conflicts, does not depend on the selection; it checks the
//! selected files against their entries, and the DICOMDIR.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::tags;
use dcmkit::fileset::{FileSetBuilder, InstanceError};
use dcmkit::object::dicomdir::Directory;
use dcmkit::object::trim_padding;
use dcmkit::parser::dicomdir::FileId;
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_from};

use crate::fetch;
use crate::interop::Outputs;
use crate::manifest::{Entry, Manifest, ParseExpect, ReadMode};

/// The root of the File-set UIDs the run gives its File-sets, one per source in manifest order,
/// so that the DICOMDIRs written are the same on every run.
const FILE_SET_UID_ROOT: &str = "1.2.826.0.1.3680043.9.9999.547";

/// A refusal of the [`FileSetBuilder`]: the variant of the [`InstanceError`] it returns, as a
/// manifest entry's `expect.fileset.refused` names it ([`Refused::name`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refused {
    /// [`InstanceError::NoFileMeta`].
    NoFileMeta,
    /// [`InstanceError::NoRecordType`].
    NoRecordType,
    /// [`InstanceError::MissingKey`].
    MissingKey,
    /// [`InstanceError::Unread`].
    Unread,
    /// [`InstanceError::Conflict`].
    Conflict,
    /// [`InstanceError::Directory`].
    Directory,
    /// [`InstanceError::Read`].
    Read,
}

impl Refused {
    /// Every refusal, each once.
    pub const ALL: [Self; 7] = [
        Self::NoFileMeta,
        Self::NoRecordType,
        Self::MissingKey,
        Self::Unread,
        Self::Conflict,
        Self::Directory,
        Self::Read,
    ];

    /// The name of the refusal, as the manifest writes it: the variant of [`InstanceError`].
    pub fn name(self) -> &'static str {
        match self {
            Self::NoFileMeta => "NoFileMeta",
            Self::NoRecordType => "NoRecordType",
            Self::MissingKey => "MissingKey",
            Self::Unread => "Unread",
            Self::Conflict => "Conflict",
            Self::Directory => "Directory",
            Self::Read => "Read",
        }
    }

    /// The refusal `name` names, if any.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|refused| refused.name() == name)
    }

    /// The refusal `error` is; `None` for a variant of [`InstanceError`] added since.
    pub fn of(error: &InstanceError) -> Option<Self> {
        Some(match error {
            InstanceError::NoFileMeta { .. } => Self::NoFileMeta,
            InstanceError::NoRecordType { .. } => Self::NoRecordType,
            InstanceError::MissingKey { .. } => Self::MissingKey,
            InstanceError::Unread { .. } => Self::Unread,
            InstanceError::Conflict { .. } => Self::Conflict,
            InstanceError::Directory(_) => Self::Directory,
            InstanceError::Read(_) => Self::Read,
            _ => return None,
        })
    }
}

impl TryFrom<String> for Refused {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Self::named(&name).ok_or_else(|| {
            let names: Vec<&str> = Self::ALL.iter().map(|refused| refused.name()).collect();
            format!(
                "{name:?} is no refusal of the File-set builder: one of {}",
                names.join(", ")
            )
        })
    }
}

impl<'de> serde::Deserialize<'de> for Refused {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::try_from(name).map_err(serde::de::Error::custom)
    }
}

/// Whether `entry` is a member of its source's File-set: a file that parses as a Part-10 file.
pub fn is_member(entry: &Entry) -> bool {
    entry.read == ReadMode::Part10 && matches!(entry.expect.parse, ParseExpect::Ok(_))
}

/// What became of one member.
enum Fate {
    /// Filed in the File-set.
    Filed,
    /// Refused by the builder.
    Refused(InstanceError),
    /// Taken out before building: the same instance as this member before it.
    Duplicate(String),
}

/// The counts of a run, for its summary.
#[derive(Default)]
struct Counts {
    sources: usize,
    filed: usize,
    refused: BTreeMap<&'static str, usize>,
    duplicates: usize,
    dicomdirs: usize,
    records: usize,
}

/// Builds the File-set of each source of `manifest` that `wanted` selects a file of, from the
/// files cached in `cache`, in `scratch`; checks each member against its entry and each DICOMDIR
/// against the directory model, keeping the DICOMDIRs in `outputs` if given. Returns the
/// failures, by entry id or File-set; under `report`, prints a line per member instead and
/// returns none but those of the run itself.
pub fn run(
    manifest: &Manifest,
    wanted: &[&Entry],
    cache: &Path,
    scratch: &Path,
    mut outputs: Option<&mut Outputs>,
    report: bool,
) -> Vec<(String, Vec<String>)> {
    let mut failures = Vec::new();
    let mut counts = Counts::default();
    let mut sources: Vec<&str> = Vec::new();
    for entry in &manifest.files {
        if !sources.contains(&entry.source.as_str()) {
            sources.push(&entry.source);
        }
    }
    for (number, source) in (1..).zip(sources) {
        if !wanted.iter().any(|entry| entry.source == source) {
            continue;
        }
        counts.sources += 1;
        let members: Vec<&Entry> = manifest
            .files
            .iter()
            .filter(|entry| entry.source == source && is_member(entry))
            .collect();
        let dir = scratch.join(source);
        let built = build(number, &members, cache, &dir);
        let _ = std::fs::remove_dir_all(&dir);
        let (fates, dicomdir) = match built {
            Ok(built) => built,
            Err(e) => {
                failures.push((format!("File-set of {source}"), vec![e]));
                continue;
            }
        };
        for (entry, fate) in members.iter().zip(&fates) {
            if report {
                println!("FILESET\t{}\t{}", entry.id, describe(fate));
            }
            match fate {
                Fate::Filed => counts.filed += 1,
                Fate::Refused(error) => {
                    *counts
                        .refused
                        .entry(Refused::of(error).map_or("?", Refused::name))
                        .or_default() += 1;
                }
                Fate::Duplicate(_) => counts.duplicates += 1,
            }
            let selected = wanted.iter().any(|wanted| wanted.id == entry.id);
            if !report
                && selected
                && let Some(problem) = problem(entry, fate)
            {
                failures.push((entry.id.clone(), vec![problem]));
            }
        }
        if let Some(bytes) = dicomdir {
            counts.dicomdirs += 1;
            match read_back(&bytes) {
                Ok(records) => counts.records += records,
                Err(problem) => failures.push((format!("File-set of {source}"), vec![problem])),
            }
            if let Some(outputs) = outputs.as_deref_mut() {
                outputs.keep_written(
                    &format!("{source} File-set"),
                    format!("the DICOMDIR of its {} filed file(s)", count_filed(&fates)),
                    &bytes,
                );
            }
        }
    }
    let refused: Vec<String> = counts
        .refused
        .iter()
        .map(|(name, count)| format!("{count} {name}"))
        .collect();
    println!(
        "File-sets of {} source(s) (REQ-PARSE-0015): {} file(s) filed, {} refused \
         ({}), {} taken out as the same instance as a file before them; {} DICOMDIR(s) of {} \
         record(s) written and read back without a diagnostic",
        counts.sources,
        counts.filed,
        counts.refused.values().sum::<usize>(),
        if refused.is_empty() {
            "none".to_owned()
        } else {
            refused.join(", ")
        },
        counts.duplicates,
        counts.dicomdirs,
        counts.records,
    );
    failures
}

fn count_filed(fates: &[Fate]) -> usize {
    fates
        .iter()
        .filter(|fate| matches!(fate, Fate::Filed))
        .count()
}

/// The File-set of the source numbered `number`, of `members`, built in `dir`: what became of
/// each member, in order, and the DICOMDIR written, if any member was filed.
fn build(
    number: u32,
    members: &[&Entry],
    cache: &Path,
    dir: &Path,
) -> Result<(Vec<Fate>, Option<Vec<u8>>), String> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let uid = format!("{FILE_SET_UID_ROOT}.{number}");
    let mut builder =
        FileSetBuilder::with_file_set_uid(Uid::new(&uid).map_err(|e| format!("{uid}: {e}"))?);
    let mut first: BTreeMap<Vec<u8>, &str> = BTreeMap::new();
    let mut fates = Vec::with_capacity(members.len());
    for (index, entry) in (1..).zip(members) {
        let cached = fetch::cached(cache, &entry.sha256);
        if let Some(uid) = sop_instance_uid(&cached) {
            if let Some(earlier) = first.get(&uid) {
                fates.push(Fate::Duplicate((*earlier).to_owned()));
                continue;
            }
            first.insert(uid, &entry.id);
        }
        let name = format!("F{index:07}");
        let file_id = FileId::new([name.as_str()]).map_err(|e| format!("{name}: {e}"))?;
        let linked = dir.join(&name);
        if std::fs::hard_link(&cached, &linked).is_err() {
            std::fs::copy(&cached, &linked)
                .map_err(|e| format!("{}: cannot copy into the File-set: {e}", entry.id))?;
        }
        fates.push(match builder.add_path(dir, file_id) {
            Ok(_) => Fate::Filed,
            Err(error) => Fate::Refused(error),
        });
    }
    if count_filed(&fates) == 0 {
        return Ok((fates, None));
    }
    let written = builder
        .finish()
        .write(WriteOptions::new())
        .map_err(|e| format!("the DICOMDIR does not write: {e}"))?;
    Ok((fates, Some(written.bytes)))
}

/// The Media Storage SOP Instance UID (0002,0003) of the file at `path`, without its padding, if
/// it reads and has one.
fn sop_instance_uid(path: &Path) -> Option<Vec<u8>> {
    let mut source = BufReader::new(File::open(path).ok()?);
    // The File Meta Information is all that is needed, and is read whatever the stop.
    let options = ReadOptions::new()
        .with_stop_before(tags::FILE_META_INFORMATION_GROUP_LENGTH)
        .with_defer_values_above(256);
    let file = read_file_from(&mut source, options).ok()?;
    let value = file
        .meta
        .elements()
        .get(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)?
        .value_bytes()?;
    let value = trim_padding(Vr::Ui, value)?;
    (!value.is_empty()).then(|| value.to_vec())
}

/// Reads the DICOMDIR `bytes` back with the directory model: how many records it has, or what is
/// wrong with it.
fn read_back(bytes: &[u8]) -> Result<usize, String> {
    let file = read_file(bytes).map_err(|e| format!("the DICOMDIR does not read back: {e}"))?;
    let directory = Directory::new(&file, bytes.len() as u64, None);
    if directory.diagnostics().is_empty() {
        Ok(directory.records().count())
    } else {
        let found: Vec<String> = directory
            .diagnostics()
            .iter()
            .map(ToString::to_string)
            .collect();
        Err(format!(
            "the directory model reports {} diagnostic(s) on the DICOMDIR written: {}",
            found.len(),
            found.join("; ")
        ))
    }
}

/// What became of a member, for `--report`.
fn describe(fate: &Fate) -> String {
    match fate {
        Fate::Filed => "filed".to_owned(),
        Fate::Refused(error) => format!(
            "refused {}\t{error}",
            Refused::of(error).map_or("?", Refused::name)
        ),
        Fate::Duplicate(earlier) => format!("taken out: the same instance as {earlier}"),
    }
}

/// What is wrong with what became of `entry`'s file against its `expect.fileset`.
fn problem(entry: &Entry, fate: &Fate) -> Option<String> {
    let expected = entry.expect.fileset.as_ref().map(|fileset| fileset.refused);
    match (fate, expected) {
        (Fate::Filed, None) | (Fate::Duplicate(_), None) => None,
        (Fate::Filed, Some(refused)) => Some(format!(
            "fileset: filed, but expect.fileset lists it refused with {}; remove the entry",
            refused.name()
        )),
        (Fate::Duplicate(earlier), Some(_)) => Some(format!(
            "fileset: taken out as the same instance as {earlier}, so expect.fileset does not \
             apply; remove the entry"
        )),
        (Fate::Refused(error), expected) => {
            let got = Refused::of(error);
            (got.is_none() || got != expected).then(|| match expected {
                Some(refused) => format!(
                    "fileset: refused with {error}, not with {} as expect.fileset lists",
                    refused.name()
                ),
                None => format!("fileset: refused: {error}; not listed in expect.fileset"),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use dcmkit::dictionary::tags;
    use dcmkit::fileset::InstanceError;

    use super::{Fate, Refused, problem};
    use crate::manifest::Manifest;

    /// An entry of a File-set member, with `expect` added to its `expect` table.
    fn manifest(expect: &str) -> Manifest {
        let text = format!(
            r#"schema = {}
[sources.s]
url = "https://example.org/{{path}}"
terms = "test"
[[file]]
id = "s/a.dcm"
source = "s"
path = "a.dcm"
sha256 = "{}"
class = "good"
transfer_syntax = "ExplicitVRLittleEndian"
expect = {{ parse = "ok"{expect} }}
"#,
            crate::manifest::SCHEMA,
            "a".repeat(64)
        );
        Manifest::parse(&text, false).expect("valid")
    }

    #[test]
    fn a_refusal_is_listed_with_its_variant_or_fails() {
        let missing = || InstanceError::MissingKey {
            record_type: dcmkit::object::dicomdir::RecordType::Patient,
            tag: tags::PATIENT_ID,
        };
        let unlisted = manifest("");
        let listed = manifest(r#", fileset = { refused = "MissingKey", why = "x" }"#);
        let other = manifest(r#", fileset = { refused = "Conflict", why = "x" }"#);
        let (unlisted, listed, other) = (&unlisted.files[0], &listed.files[0], &other.files[0]);

        assert_eq!(problem(unlisted, &Fate::Filed), None);
        assert_eq!(problem(unlisted, &Fate::Duplicate("s/b.dcm".into())), None);
        assert_eq!(problem(listed, &Fate::Refused(missing())), None);

        let err = problem(unlisted, &Fate::Refused(missing())).expect("unlisted");
        assert!(err.contains("not listed in expect.fileset"), "{err}");
        let err = problem(other, &Fate::Refused(missing())).expect("another");
        assert!(err.contains("not with Conflict"), "{err}");
        let err = problem(listed, &Fate::Filed).expect("filed");
        assert!(err.contains("remove the entry"), "{err}");
        let err = problem(listed, &Fate::Duplicate("s/b.dcm".into())).expect("taken out");
        assert!(err.contains("the same instance as s/b.dcm"), "{err}");
    }

    #[test]
    fn each_refusal_has_its_name() {
        for refused in Refused::ALL {
            assert_eq!(Refused::named(refused.name()), Some(refused));
        }
        assert_eq!(Refused::named("Directory(NotAllowed)"), None);
        let err = Refused::try_from("Missing".to_owned()).unwrap_err();
        assert!(err.contains("MissingKey"), "{err}");
    }
}
