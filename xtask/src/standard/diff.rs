//! `cargo xtask standard diff <old-dir> <new-dir>`: what changed between two vendored editions of
//! the standard, in the tables the library is generated from (ADR 0004, point 3), as Markdown on
//! standard output: the review text of an edition bump, whose generated-code diff is the proof.
//!
//! Each edition directory (`standard/2026c`, named for its edition) is read with the generators
//! of `codegen`, as `codegen` reads it: PS3.6 and PS3.7 ([`crate::codegen`]), PS3.3 and PS3.4
//! ([`crate::iod`], [`crate::value_type`], [`crate::record_type`]), PS3.5
//! ([`crate::pixel_data`]), PS3.16 ([`crate::cid`]) and PS3.15 ([`crate::deid`]). Each generator turns what it read into [`Record`]s, one per table row
//! as it models it, keyed by what identifies the row across editions (a tag, a UID, an IOD's name,
//! the path of an attribute in its table). The report has a section per table: the records added,
//! removed, retired and changed, with each changed value as old → new; or one line saying the
//! table is unchanged. A record added under a record that is itself added (the rows of a new
//! table, the modules of a new IOD) is counted on its parent's line, not listed.
//!
//! The report starts with the changes that are likely behavior changes (ADR 0004, point 4): a
//! record whose addition needs code (a new VR, a new transfer syntax), a removed record of any
//! table, and a change of a value that the library's behavior depends on (the VR or VM of a data
//! or command element; the type of a UID, as the UID Type column of PS3.6 Table A-1 writes it
//! (ADR 0006); the usage of a module, the Type, condition or value lists of an attribute; the IOD
//! of a SOP Class; the Photometric Interpretations of a transfer syntax; an action of PS3.15
//! Annex E). Each one is meant to get its own issue.
//!
//! An edition that `codegen` itself cannot read (a missing part or table, an unknown UID type, a
//! new action code of Table E.1-1a) is an error, with `codegen`'s message: the generators have to
//! change before that edition can be vendored, and so before it can be compared. One thing is
//! allowed for: an old edition without PS3.7, as copied from before it was vendored (#283). Its
//! command elements are reported as not compared, both in their section and at the top, rather
//! than as 46 added ones; the new edition has to have them, as `codegen` needs them.

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::{check_subtitles, is_edition, part_file};

/// The parts the generators read, so the parts an edition directory must have (but see
/// [`COMMAND_PART`]).
const PARTS: [u8; 7] = [3, 4, 5, 6, 7, 15, 16];

/// The part an old edition may lack: PS3.7 was vendored later than the others (#283).
const COMMAND_PART: u8 = 7;

/// Runs `cargo xtask standard diff <old> <new>`: prints the report, or the error.
pub(crate) fn run(old: &str, new: &str) -> ExitCode {
    match diff(Path::new(old), Path::new(new)) {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("standard diff: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Why an edition directory cannot be compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DiffError {
    /// The path is not a directory.
    NotADirectory(PathBuf),
    /// The directory's name is not an edition's, such as `2026c`.
    NotAnEdition(PathBuf),
    /// The directory lacks a part the generators read.
    MissingPart { dir: PathBuf, file: String },
    /// A part's subtitle does not name it and the directory's edition, or the part cannot be
    /// read as far as its subtitle.
    Subtitle { dir: PathBuf, message: String },
    /// A generator cannot read a part: it is not well-formed XML, or lacks a table or has one of
    /// another shape than the generator reads.
    Unreadable { dir: PathBuf, message: String },
}

impl fmt::Display for DiffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiffError::NotADirectory(dir) => {
                write!(f, "{}: not a directory", dir.display())
            }
            DiffError::NotAnEdition(dir) => write!(
                f,
                "{}: not an edition directory; its name must be an edition, such as 2026c",
                dir.display()
            ),
            DiffError::MissingPart { dir, file } => write!(
                f,
                "{}: has no {file}; an edition directory has every part of PS3.3, PS3.4, PS3.5, \
                 PS3.6, PS3.7, PS3.15 and PS3.16 (the old one may lack PS3.7)",
                dir.display()
            ),
            DiffError::Subtitle { dir, message } => {
                write!(f, "{}: {message}", dir.display())
            }
            DiffError::Unreadable { dir, message } => {
                write!(f, "{}: cannot read the tables: {message}", dir.display())
            }
        }
    }
}

impl std::error::Error for DiffError {}

/// The Markdown report of what changed from the edition in `old` to the one in `new`.
pub(crate) fn diff(old: &Path, new: &Path) -> Result<String, DiffError> {
    let old = read_edition(old, Side::Old)?;
    let new = read_edition(new, Side::New)?;
    Ok(report(&old, &new))
}

/// One row of a table, as a generator models it, for `standard diff` to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    /// What identifies the row across editions, unique in its section.
    key: String,
    /// How the report names the row.
    label: String,
    /// The key of the row this one is part of (its table, its IOD, its sequence), if any.
    parent: Option<String>,
    retired: bool,
    fields: Vec<Field>,
    /// Why adding the row is a behavior change, if it is.
    added_is_behavior: Option<&'static str>,
}

/// One compared value of a [`Record`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    name: &'static str,
    value: String,
    /// Whether a change of the value is a behavior change.
    behavior: bool,
}

impl Record {
    /// A record of key `key`, named `label` in the report.
    pub(crate) fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Record {
            key: key.into(),
            label: label.into(),
            parent: None,
            retired: false,
            fields: Vec::new(),
            added_is_behavior: None,
        }
    }

    /// The key of the record. Keys must be unique in a section: a generator makes them so
    /// (`iod::unique_key`), as a child names its parent by the raw key ([`Record::parent`]).
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Makes the record part of the record of key `key`, which must be the parent's unique key as
    /// the generator emits it: an added or removed child folds into its parent by that key.
    pub(crate) fn parent(mut self, key: impl Into<String>) -> Self {
        self.parent = Some(key.into());
        self
    }

    /// Marks the record retired, if `retired`.
    pub(crate) fn retired(mut self, retired: bool) -> Self {
        self.retired = retired;
        self
    }

    /// Adds a compared value (empty: none).
    pub(crate) fn field(self, name: &'static str, value: impl Into<String>) -> Self {
        self.with_field(name, value.into(), false)
    }

    /// Adds a compared value whose change is a behavior change.
    pub(crate) fn behavior_field(self, name: &'static str, value: impl Into<String>) -> Self {
        self.with_field(name, value.into(), true)
    }

    /// Makes adding the record a behavior change, for `reason` ("a new VR").
    pub(crate) fn added_is_behavior(mut self, reason: &'static str) -> Self {
        self.added_is_behavior = Some(reason);
        self
    }

    fn with_field(mut self, name: &'static str, value: String, behavior: bool) -> Self {
        self.fields.push(Field {
            name,
            value,
            behavior,
        });
        self
    }

    fn value(&self, name: &str) -> &str {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .map_or("", |f| f.value.as_str())
    }
}

/// One table of an edition, as records.
#[derive(Debug)]
struct Section {
    title: String,
    /// The table's rows; `Err` with the file name of the part if the edition lacks it.
    records: Result<Vec<Record>, String>,
}

/// Which of the two compared editions a directory is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Old,
    New,
}

/// An edition, read.
#[derive(Debug)]
struct Edition {
    name: String,
    sections: Vec<Section>,
}

/// Reads the edition directory `dir` with the generators of `codegen`. The old edition may lack
/// [`COMMAND_PART`].
fn read_edition(dir: &Path, side: Side) -> Result<Edition, DiffError> {
    if !dir.is_dir() {
        return Err(DiffError::NotADirectory(dir.to_owned()));
    }
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| is_edition(n))
        .ok_or_else(|| DiffError::NotAnEdition(dir.to_owned()))?
        .to_owned();
    for part in PARTS {
        let file = part_file(part);
        let optional = side == Side::Old && part == COMMAND_PART;
        if !optional && !dir.join(&file).is_file() {
            return Err(DiffError::MissingPart {
                dir: dir.to_owned(),
                file,
            });
        }
    }
    check_subtitles(dir, &name).map_err(|message| DiffError::Subtitle {
        dir: dir.to_owned(),
        message,
    })?;
    let unreadable = |message: String| DiffError::Unreadable {
        dir: dir.to_owned(),
        message,
    };
    let part06 = crate::codegen::read_part06(dir).map_err(unreadable)?;
    let command_file = part_file(COMMAND_PART);
    let commands = if dir.join(&command_file).is_file() {
        let commands = crate::codegen::read_command_elements(dir).map_err(unreadable)?;
        Ok(commands.records())
    } else {
        Err(command_file)
    };
    let iod = crate::iod::records(
        dir,
        &name,
        &part06.iod_dictionary(),
        &part06.names(),
        &part06.uid_names(),
    )
    .map_err(unreadable)?;
    let cid = crate::cid::records(dir, &name).map_err(unreadable)?;
    let deid = crate::deid::records(dir, &name, &part06.deid_dictionary()).map_err(unreadable)?;
    let pixel_data =
        crate::pixel_data::records(dir, &part06.transfer_syntaxes()).map_err(unreadable)?;
    let pixel_data_tables = crate::pixel_data::TABLES.map(|(label, _)| label).join(", ");
    let cids: Vec<String> = crate::cid::CIDS
        .iter()
        .map(|c| format!("CID {c}"))
        .collect();
    let section = |title: &str, records: Vec<Record>| Section {
        title: title.to_owned(),
        records: Ok(records),
    };
    Ok(Edition {
        name,
        sections: vec![
            section(
                "PS3.6 data elements (Tables 6-1, 7-1, 8-1, 9-1)",
                part06.element_records(),
            ),
            section("PS3.6 VRs of the data elements", part06.vr_records()),
            Section {
                title: "PS3.7 command elements (Tables E.1-1, E.2-1)".to_owned(),
                records: commands,
            },
            section("PS3.6 UIDs (Table A-1)", part06.uid_records()),
            section(
                "PS3.3 IODs, their modules and functional group macros",
                iod.iods,
            ),
            section("PS3.3 module and macro attributes", iod.attributes),
            section(
                "PS3.4 SOP Classes (Tables B.5-1, GG.3-1, I.4-1, B.6-1)",
                iod.sop_classes,
            ),
            section("PS3.3 Value Types (Table C.17.3-7)", iod.value_types),
            section(
                "PS3.3 Directory Record Types (Table F.4-1)",
                iod.record_types,
            ),
            section(
                "PS3.4 Query/Retrieve keys (Tables C.6-1 to C.6-5)",
                iod.query_keys,
            ),
            section(
                &format!("PS3.5 transfer syntaxes of the pixel data tables ({pixel_data_tables})"),
                pixel_data,
            ),
            section(&format!("PS3.16 context groups ({})", cids.join(", ")), cid),
            section(
                "PS3.15 Table E.1-1, the attributes of the de-identification profile",
                deid.rules,
            ),
            section(
                "PS3.15 Table E.3.4-1, the concept names of the Clean Structured Content Option",
                deid.content,
            ),
            section(
                "PS3.15 Table E.3.10-1, the safe private attributes",
                deid.safe_private,
            ),
        ],
    })
}

/// What changed in one section.
#[derive(Debug, Default)]
struct Changes<'r> {
    /// Each added record that is not part of an added record, with the number of records added
    /// under it.
    added: Vec<(&'r Record, usize)>,
    /// Likewise for the removed records.
    removed: Vec<(&'r Record, usize)>,
    /// The records retired in the new edition (old, new).
    retired: Vec<(&'r Record, &'r Record)>,
    /// The other records whose values changed (old, new).
    changed: Vec<(&'r Record, &'r Record)>,
}

impl Changes<'_> {
    fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.retired.is_empty()
            && self.changed.is_empty()
    }
}

/// The records of `records` by key; a key met again is told apart by a ` #n` suffix, so that
/// no record is lost.
fn index(records: &[Record]) -> (Vec<(String, &Record)>, HashMap<String, &Record>) {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut order = Vec::with_capacity(records.len());
    for record in records {
        let count = seen.entry(record.key.as_str()).or_insert(0);
        *count += 1;
        let key = if *count == 1 {
            record.key.clone()
        } else {
            format!("{} #{count}", record.key)
        };
        order.push((key, record));
    }
    let map = order.iter().map(|(k, r)| (k.clone(), *r)).collect();
    (order, map)
}

/// The records of `only` (the keys of `order` that the other edition lacks), each that is not
/// part of another of them, with the number of records under it.
fn fold<'r>(order: &[(String, &'r Record)], only: &HashSet<&str>) -> Vec<(&'r Record, usize)> {
    let parents: HashMap<&str, &str> = order
        .iter()
        .filter_map(|(k, r)| r.parent.as_deref().map(|p| (k.as_str(), p)))
        .collect();
    // The outermost record of `only` that `key` is under, if any.
    let top = |key: &str| {
        let mut top = None;
        let mut current = key;
        let mut steps = 0;
        while let Some(parent) = parents.get(current) {
            if only.contains(parent) {
                top = Some(*parent);
            }
            current = parent;
            steps += 1;
            if steps > order.len() {
                break;
            }
        }
        top
    };
    let mut nested: HashMap<&str, usize> = HashMap::new();
    let mut listed = Vec::new();
    for (key, record) in order.iter().filter(|(k, _)| only.contains(k.as_str())) {
        match top(key) {
            Some(parent) => *nested.entry(parent).or_insert(0) += 1,
            None => listed.push((key.as_str(), *record)),
        }
    }
    listed
        .into_iter()
        .map(|(key, record)| (record, nested.get(key).copied().unwrap_or(0)))
        .collect()
}

/// What changed from `old` to `new`, records of one section.
fn compare<'r>(old: &'r [Record], new: &'r [Record]) -> Changes<'r> {
    let (old_order, old_map) = index(old);
    let (new_order, new_map) = index(new);
    let added: HashSet<&str> = new_order
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| !old_map.contains_key(*k))
        .collect();
    let removed: HashSet<&str> = old_order
        .iter()
        .map(|(k, _)| k.as_str())
        .filter(|k| !new_map.contains_key(*k))
        .collect();
    let mut changes = Changes {
        added: fold(&new_order, &added),
        removed: fold(&old_order, &removed),
        ..Changes::default()
    };
    for (key, new) in &new_order {
        let Some(old) = old_map.get(key) else {
            continue;
        };
        if !old.retired && new.retired {
            changes.retired.push((old, new));
        } else if old.retired != new.retired || !field_changes(old, new).is_empty() {
            changes.changed.push((old, new));
        }
    }
    changes
}

/// The values that differ between `old` and `new`: (name, old, new, whether a behavior change),
/// in the order of `new`'s fields, then of the ones only `old` has.
fn field_changes<'r>(
    old: &'r Record,
    new: &'r Record,
) -> Vec<(&'static str, &'r str, &'r str, bool)> {
    let mut names: Vec<(&'static str, bool)> =
        new.fields.iter().map(|f| (f.name, f.behavior)).collect();
    for field in &old.fields {
        if !names.iter().any(|(n, _)| *n == field.name) {
            names.push((field.name, field.behavior));
        }
    }
    names
        .into_iter()
        .filter_map(|(name, behavior)| {
            let (before, after) = (old.value(name), new.value(name));
            (before != after).then_some((name, before, after, behavior))
        })
        .collect()
}

/// `text` as a Markdown code span, `*none*` if empty.
fn code(text: &str) -> String {
    if text.is_empty() {
        return "*none*".to_owned();
    }
    let mut fence = "`".to_owned();
    while text.contains(fence.as_str()) {
        fence.push('`');
    }
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// `name old → new` for each of `changes`.
fn render_changes(changes: &[(&str, &str, &str, bool)]) -> String {
    changes
        .iter()
        .map(|(name, old, new, _)| format!("{name} {} → {}", code(old), code(new)))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The line of an added or removed record: its label, its values, the records under it.
fn render_whole(record: &Record, nested: usize) -> String {
    let mut line = format!("- {}", code(&record.label));
    if record.retired {
        line.push_str(" (retired)");
    }
    let values: Vec<String> = record
        .fields
        .iter()
        .filter(|f| !f.value.is_empty())
        .map(|f| format!("{} {}", f.name, code(&f.value)))
        .collect();
    if !values.is_empty() {
        let _ = write!(line, ": {}", values.join(", "));
    }
    line.push_str(&nested_text(nested));
    line
}

/// ` (and n records under it)`, or nothing for none.
fn nested_text(nested: usize) -> String {
    match nested {
        0 => String::new(),
        1 => " (and 1 record under it)".to_owned(),
        n => format!(" (and {n} records under it)"),
    }
}

/// The line of a retired or changed record: its label and what changed.
fn render_changed(old: &Record, new: &Record) -> String {
    let mut parts = Vec::new();
    if old.retired && !new.retired {
        parts.push(format!("retired {} → {}", code("yes"), code("no")));
    }
    let changes = field_changes(old, new);
    if !changes.is_empty() {
        parts.push(render_changes(&changes));
    }
    if parts.is_empty() {
        format!("- {}", code(&new.label))
    } else {
        format!("- {}: {}", code(&new.label), parts.join("; "))
    }
}

/// The records of `section` of `edition`, or why the table is not compared.
fn records_of<'e>(edition: &Edition, section: &'e Section) -> Result<&'e [Record], String> {
    match &section.records {
        Ok(records) => Ok(records),
        Err(file) => Err(format!("Not compared: {} has no {file}.", edition.name)),
    }
}

/// The Markdown report of what changed from `old` to `new`.
fn report(old: &Edition, new: &Edition) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# DICOM standard {} → {}\n\n\
         What changed in the tables `cargo xtask codegen` generates the library's tables from \
         (ADR 0004). The generated-code diff of the bump is the proof behind it.",
        old.name, new.name
    );
    // Both editions have the same sections, those of `read_edition`.
    let compared = old.sections.iter().zip(&new.sections);

    let mut behavior = Vec::new();
    let mut not_compared = Vec::new();
    let mut sections = String::new();
    for (old_section, new_section) in compared {
        let title = &new_section.title;
        let records = records_of(old, old_section)
            .and_then(|before| Ok((before, records_of(new, new_section)?)));
        let (old_records, new_records) = match records {
            Ok(records) => records,
            Err(reason) => {
                let _ = writeln!(sections, "\n## {title}\n\n{reason}");
                not_compared.push(format!("**{title}**: {reason}"));
                continue;
            }
        };
        let changes = compare(old_records, new_records);
        for (record, _) in &changes.added {
            if let Some(reason) = record.added_is_behavior {
                behavior.push(format!(
                    "- **{title}**: added {} ({reason})",
                    code(&record.label)
                ));
            }
        }
        for (record, nested) in &changes.removed {
            behavior.push(format!(
                "- **{title}**: removed {}{}",
                code(&record.label),
                nested_text(*nested)
            ));
        }
        for (old, new) in changes.retired.iter().chain(&changes.changed) {
            let changed: Vec<_> = field_changes(old, new)
                .into_iter()
                .filter(|(.., behavior)| *behavior)
                .collect();
            if !changed.is_empty() {
                behavior.push(format!(
                    "- **{title}**: {}: {}",
                    code(&new.label),
                    render_changes(&changed)
                ));
            }
        }
        let _ = writeln!(sections, "\n## {title}\n");
        if changes.is_empty() {
            let _ = writeln!(sections, "Unchanged.");
            continue;
        }
        let groups: [(&str, Vec<String>); 4] = [
            (
                "Added",
                changes
                    .added
                    .iter()
                    .map(|(r, n)| render_whole(r, *n))
                    .collect(),
            ),
            (
                "Removed",
                changes
                    .removed
                    .iter()
                    .map(|(r, n)| render_whole(r, *n))
                    .collect(),
            ),
            (
                "Retired",
                changes
                    .retired
                    .iter()
                    .map(|(o, n)| render_changed(o, n))
                    .collect(),
            ),
            (
                "Changed",
                changes
                    .changed
                    .iter()
                    .map(|(o, n)| render_changed(o, n))
                    .collect(),
            ),
        ];
        let mut first = true;
        for (heading, lines) in groups.iter().filter(|(_, lines)| !lines.is_empty()) {
            if !first {
                sections.push('\n');
            }
            first = false;
            let _ = writeln!(sections, "### {heading} ({})\n", lines.len());
            for line in lines {
                let _ = writeln!(sections, "{line}");
            }
        }
    }

    let _ = writeln!(out, "\n## Likely behavior changes\n");
    if behavior.is_empty() {
        let _ = writeln!(out, "None.");
    } else {
        let _ = writeln!(
            out,
            "Each needs code or a decision, and its own issue, before or with the bump (ADR 0004, \
             point 4).\n"
        );
        for line in &behavior {
            let _ = writeln!(out, "{line}");
        }
    }
    for line in &not_compared {
        let _ = writeln!(out, "\n{line}");
    }
    out.push_str(&sections);
    out
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{DiffError, Record, Side, code, compare, diff, read_edition};

    /// The fixture editions: `2026b` differs from `2026a` in one row of each section, in two of
    /// the command elements (a changed VM, and one moved to the table of the retired) and of the
    /// UIDs' (an added transfer syntax, and CT Image Storage retyped `SOP Class` → `Image
    /// Storage SOP Class` as PS3.6 2026e did, ADR 0006), and `expected.md` is the report of the
    /// changes.
    fn fixtures() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("standard")
            .join("testdata")
            .join("diff")
    }

    /// A copy of the fixture edition `edition` in a new temporary directory named `name`, for a
    /// test to damage.
    fn copy(edition: &str, test: &str, name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("xtask-diff-{test}-{}", std::process::id()))
            .join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a temporary directory");
        for entry in fs::read_dir(fixtures().join(edition)).expect("the fixture") {
            let path = entry.expect("an entry").path();
            fs::copy(&path, dir.join(path.file_name().expect("a file"))).expect("copied");
        }
        dir
    }

    fn remove(dir: &Path) {
        if let Some(parent) = dir.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn reports_the_changes_of_the_fixture_editions() {
        let report = diff(&fixtures().join("2026a"), &fixtures().join("2026b")).expect("a report");
        let expected = fs::read_to_string(fixtures().join("expected.md")).expect("expected.md");
        assert_eq!(report, expected.replace("\r\n", "\n"));
    }

    #[test]
    fn two_identical_editions_are_unchanged_in_every_section() {
        let edition = read_edition(&fixtures().join("2026a"), Side::New).expect("the fixture");
        for section in &edition.sections {
            let records = section
                .records
                .as_ref()
                .expect("the fixture has every part");
            assert!(!records.is_empty(), "{} is empty", section.title);
        }
        let report = diff(&fixtures().join("2026a"), &fixtures().join("2026a")).expect("a report");
        assert!(
            report.contains("## Likely behavior changes\n\nNone.\n"),
            "{report}"
        );
        assert_eq!(
            report.matches("\nUnchanged.\n").count(),
            edition.sections.len(),
            "{report}"
        );
        assert!(!report.contains("### "), "{report}");
    }

    /// The vendored edition against itself: every table the generators read is unchanged.
    #[test]
    fn the_vendored_edition_against_itself_is_unchanged() {
        let standard = crate::repo_root().join("standard");
        let editions: Vec<PathBuf> = fs::read_dir(&standard)
            .expect("standard/")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("part06.xml").is_file())
            .collect();
        assert!(!editions.is_empty(), "no edition under standard/");
        for edition in editions {
            let report = diff(&edition, &edition).expect("a report");
            assert!(
                report.contains("## Likely behavior changes\n\nNone.\n"),
                "{report}"
            );
            assert!(!report.contains("### "), "{report}");
        }
    }

    #[test]
    fn a_directory_that_is_no_edition_is_an_error() {
        let missing = fixtures().join("2026z");
        assert_eq!(
            diff(&missing, &fixtures().join("2026a")),
            Err(DiffError::NotADirectory(missing.clone()))
        );
        assert!(
            DiffError::NotADirectory(missing)
                .to_string()
                .ends_with("not a directory")
        );
        let unnamed = copy("2026a", "unnamed", "edition");
        assert_eq!(
            diff(&fixtures().join("2026a"), &unnamed),
            Err(DiffError::NotAnEdition(unnamed.clone()))
        );
        remove(&unnamed);
    }

    #[test]
    fn a_missing_part_is_an_error() {
        let dir = copy("2026a", "missing", "2026a");
        fs::remove_file(dir.join("part15.xml")).expect("removed");
        let error = diff(&dir, &fixtures().join("2026a")).expect_err("no PS3.15");
        assert_eq!(
            error,
            DiffError::MissingPart {
                dir: dir.clone(),
                file: "part15.xml".to_owned()
            }
        );
        assert!(error.to_string().contains("has no part15.xml"), "{error}");
        remove(&dir);
    }

    /// The copies vendored before PS3.7 was have no part07.xml: such an old edition is compared
    /// but for the command elements, and the report says so.
    #[test]
    fn an_old_edition_without_ps3_7_is_compared_but_for_the_command_elements() {
        const REASON: &str = "Not compared: 2026a has no part07.xml.";
        const TITLE: &str = "PS3.7 command elements (Tables E.1-1, E.2-1)";
        let dir = copy("2026a", "no-commands", "2026a");
        fs::remove_file(dir.join("part07.xml")).expect("removed");

        let report = diff(&dir, &fixtures().join("2026a")).expect("a report");
        assert!(
            report.contains(&format!(
                "## Likely behavior changes\n\nNone.\n\n**{TITLE}**: {REASON}\n"
            )),
            "{report}"
        );
        assert!(
            report.contains(&format!("\n## {TITLE}\n\n{REASON}\n")),
            "{report}"
        );
        assert!(!report.contains("### "), "nothing is added: {report}");
        // The rest is compared as ever.
        let report = diff(&dir, &fixtures().join("2026b")).expect("a report");
        assert!(report.contains("`(0010,0020) PatientID`: VR"), "{report}");

        // The new edition has to have it.
        let error = diff(&fixtures().join("2026a"), &dir).expect_err("no PS3.7");
        assert_eq!(
            error,
            DiffError::MissingPart {
                dir: dir.clone(),
                file: "part07.xml".to_owned()
            }
        );
        remove(&dir);
    }

    #[test]
    fn a_part_of_another_edition_is_an_error() {
        let dir = copy("2026b", "subtitle", "2026a");
        let error = diff(&fixtures().join("2026a"), &dir).expect_err("parts of 2026b");
        assert!(matches!(error, DiffError::Subtitle { .. }), "{error:?}");
        assert!(error.to_string().contains("edition 2026a"), "{error}");
        remove(&dir);
    }

    #[test]
    fn an_unreadable_part_is_an_error() {
        // Not well-formed past its subtitle.
        let dir = copy("2026a", "unparsable", "2026a");
        let path = dir.join("part03.xml");
        let xml = fs::read_to_string(&path).expect("part03.xml");
        let broken = xml.replacen("</appendix>", "", 1);
        assert_ne!(broken, xml, "the fixture closes an appendix");
        fs::write(&path, broken).expect("written");
        let error = diff(&dir, &fixtures().join("2026a")).expect_err("broken XML");
        assert!(matches!(error, DiffError::Unreadable { .. }), "{error:?}");
        assert!(error.to_string().contains("part03.xml"), "{error}");
        remove(&dir);

        // Well-formed, but without a table a generator reads.
        let dir = copy("2026a", "tableless", "2026a");
        let path = dir.join("part16.xml");
        let xml = fs::read_to_string(&path).expect("part16.xml");
        fs::write(&path, xml.replace("table_CID_7050", "table_CID_0")).expect("written");
        let error = diff(&dir, &fixtures().join("2026a")).expect_err("no CID 7050 table");
        assert!(matches!(error, DiffError::Unreadable { .. }), "{error:?}");
        assert!(error.to_string().contains("table_CID_7050"), "{error}");
        remove(&dir);
    }

    #[test]
    fn records_added_under_an_added_record_are_counted_on_its_line() {
        let old = vec![Record::new("T1", "Table 1")];
        let new = vec![
            Record::new("T1", "Table 1"),
            Record::new("T2", "Table 2"),
            Record::new("T2 › A", "A").parent("T2"),
            Record::new("T2 › A › B", "B").parent("T2 › A"),
            Record::new("T1 › C", "C").parent("T1"),
        ];
        let changes = compare(&old, &new);
        let added: Vec<(&str, usize)> = changes.added.iter().map(|(r, n)| (r.key(), *n)).collect();
        assert_eq!(added, [("T2", 2), ("T1 › C", 0)]);
        let removed: Vec<(&str, usize)> = compare(&new, &old)
            .removed
            .iter()
            .map(|(r, n)| (r.key(), *n))
            .collect();
        assert_eq!(removed, [("T2", 2), ("T1 › C", 0)]);
    }

    /// Every removed record is a likely behavior change, listed once with the records under it.
    #[test]
    fn removed_records_are_behavior_changes() {
        let edition = |name: &str, records: Vec<Record>| super::Edition {
            name: name.to_owned(),
            sections: vec![super::Section {
                title: "T".to_owned(),
                records: Ok(records),
            }],
        };
        let old = edition(
            "2026a",
            vec![
                Record::new("t", "Table"),
                Record::new("t › a", "A").parent("t"),
                Record::new("t › b", "B").parent("t"),
                Record::new("u", "Other"),
            ],
        );
        let new = edition("2026b", vec![Record::new("u", "Other")]);
        let report = super::report(&old, &new);
        assert!(
            report.contains("- **T**: removed `Table` (and 2 records under it)\n"),
            "{report}"
        );
        assert_eq!(report.matches("removed").count(), 1, "{report}");
    }

    #[test]
    fn tells_retired_from_changed_records() {
        let old = vec![
            Record::new("a", "a").field("name", "A"),
            Record::new("b", "b").retired(true),
            Record::new("c", "c").behavior_field("VR", "US"),
        ];
        let new = vec![
            Record::new("a", "a")
                .retired(true)
                .field("name", "A (Retired)"),
            Record::new("b", "b"),
            Record::new("c", "c").behavior_field("VR", "US"),
        ];
        let changes = compare(&old, &new);
        assert_eq!(changes.retired.len(), 1);
        assert_eq!(changes.retired[0].1.key(), "a");
        let changed: Vec<&str> = changes.changed.iter().map(|(_, n)| n.key()).collect();
        assert_eq!(changed, ["b"], "un-retired; c is unchanged");
        assert_eq!(
            super::render_changed(changes.retired[0].0, changes.retired[0].1),
            "- `a`: name `A` → `A (Retired)`"
        );
        assert_eq!(
            super::render_changed(changes.changed[0].0, changes.changed[0].1),
            "- `b`: retired `yes` → `no`"
        );
    }

    #[test]
    fn a_key_met_twice_is_kept_apart() {
        let old = vec![Record::new("k", "k").field("v", "1")];
        let new = vec![
            Record::new("k", "k").field("v", "1"),
            Record::new("k", "k").field("v", "2"),
        ];
        let changes = compare(&old, &new);
        assert_eq!(changes.added.len(), 1);
        assert_eq!(changes.added[0].0.value("v"), "2");
        assert!(changes.changed.is_empty());
    }

    #[test]
    fn quotes_values_as_code_spans() {
        assert_eq!(code("PN"), "`PN`");
        assert_eq!(code(""), "*none*");
        assert_eq!(code("a `b` c"), "``a `b` c``");
        assert_eq!(code("`x"), "`` `x ``");
    }
}
