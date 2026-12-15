//! `cargo xtask lint-citations` — every citation of the standard names a section, table or annex
//! that exists in the vendored edition (ADR 0004, point 6).
//!
//! A citation is `PS3.<part>`, an optional edition, and the references that follow it:
//!
//! - `§7.1.2`, `§C.7.6.1`, `Section 7.4` and `Sections …`: a section, or a chapter or annex
//!   (`§A`, `§10`);
//! - a bare section number right after the part, `PS3.5 A.6` or `PS3.5 7.1.3`;
//! - any of these in parentheses or after a colon right after the part, `PS3.5 (§7.1.2, §7.1.3)`,
//!   `PS3.4: Tables B.5-1, GG.3-1 and I.4-1`;
//! - `Annex A`, `Annexes H, I and K`: an annex;
//! - `Table C.7-1`, `Tables 8.8-1 and 8.8-1a`, `Figure …`, `Example …`: a table, figure or
//!   example;
//! - `CID 7050`, `TID 1500`: a context group or template of PS3.16.
//!
//! A reference may be followed by more, after `,`, `and`, `or`, `/` or an en dash (a range, both
//! of whose ends are checked), or a space: another keyword (`PS3.5 §7.1.2 and Table 7.1-1`,
//! `PS3.3 §C.12.1.1.2 Tables C.12-2 and C.12-3`), or, after one of the separators, a bare label
//! of the same kind (`§C.7.6.1–C.7.6.3`, `Tables C.8-116 and C.8-130`). A bare label continuing a
//! list has the shape of its kind — a dot in a section number, a hyphen in a table's, one or two
//! capitals for an annex — so that `PS3.5 §7.1, 4 bytes` is not read as chapter 4. A citation
//! may wrap across lines: the comment markers (`//`, `///`, `//!`, `#`, `>`, `*`) that start a
//! line and the `\` that continues a Rust string are not part of it.
//!
//! In the DocBook of a part, a chapter, an annex (a `chapter` with a letter for its label),
//! a section (a `section`, or a `glossdiv` in the definitions of chapter 3, as PS3.4 §3.9), a
//! table, a figure and an example each carry their number in `label`, and most an `xml:id` such
//! as `sect_C.7.6.1`, `chapter_A` or `table_C.7-1`; a reference resolves when either names it.
//!
//! What is not checked, and why:
//! - a citation of a part that is not vendored (PS3.2, PS3.17, …): there is nothing to check it
//!   against. The summary counts them by part;
//! - a citation of a past edition in the standard's own form, `PS3.3-1993` or `PS3.5-2004 §7.6`
//!   (as in "Retired. See PS3.3-1993"): it names that edition's text on purpose. A citation of
//!   the vendored edition in that form is checked, and one of a later edition fails;
//! - a section cited without its part (`§7.1.3`, `Table C.7-1` alone): its part is the reader's
//!   inference from the sentence.
//!
//! A citation that names an edition in the form `PS3.5 2026b` must name the vendored edition:
//! that form says "this text, in that edition", and after a bump it is stale until it is
//! checked again. A file whose citations cannot follow the rule is exempt, with its reason.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use roxmltree::Document;

/// The directories scanned, with every subdirectory: those of the other lints, the
/// requirements, and the corpus's manifest and documentation. `xtask` is among them, though the
/// tag and UID lints exempt it: its generators name the tables of the standard they read by
/// number, and those numbers are what an edition can move. Its tests that need citations of
/// other editions or of nothing are exempt by file ([`EXEMPT`]).
const ROOTS: &[&str] = &["corpus", "crates", "docs", "fuzz", "spec", "tools", "xtask"];

/// Files scanned outside [`ROOTS`]. Every entry must exist.
const FILES: &[&str] = &["CLAUDE.md", "README.md", "standard/README.md"];

/// The extensions of the files scanned: the source, the documentation, the manifests and the
/// corpus's tables of expected findings.
const EXTENSIONS: &[&str] = &["md", "rs", "toml", "tsv"];

/// Directories skipped wherever they are: build output.
const SKIPPED_DIRS: &[&str] = &["target", "docs/book/book"];

/// Files and directories (relative to the root, with their reason) the lint does not apply to.
/// Every entry must exist, so that a renamed file does not leave a stale exemption behind.
const EXEMPT: &[(&str, &str)] = &[
    (
        "xtask/src/lint/citations.rs",
        "its tests spell out citations that do not resolve",
    ),
    (
        "xtask/src/lint/testdata/citations",
        "the lint's fixture, which cites a section that does not exist",
    ),
    (
        "xtask/src/standard/mod.rs",
        "its tests give documents the subtitles of other editions",
    ),
    (
        "docs/decisions/0002-retired-enumerated-values.md",
        "a historical record: the ADR states the edition (2026c) its decision was made on",
    ),
    (
        "docs/decisions/0003-retired-storage-sop-classes.md",
        "a historical record: the ADR states the edition (2026c) its decision was made on",
    ),
];

pub fn run(root: &Path) -> ExitCode {
    match lint(root, EXEMPT) {
        Ok(report) => report.print(),
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

/// Lints the repository at `root`, its edition directory found under `standard/`.
fn lint(root: &Path, exempt: &[(&str, &str)]) -> Result<Report, String> {
    for (path, _) in exempt {
        if !root.join(path).exists() {
            return Err(format!(
                "exempt path {path} does not exist; update the citation lint's exemptions"
            ));
        }
    }
    let edition_dir = crate::codegen::find_edition_dir(&root.join("standard"))?;
    let vendored = Vendored::read(&edition_dir)?;
    let mut files = Vec::new();
    for dir in ROOTS {
        let path = root.join(dir);
        if !path.is_dir() {
            return Err(format!("directory {dir} does not exist; update ROOTS"));
        }
        collect_files(root, &path, &mut files);
    }
    for file in FILES {
        let path = root.join(file);
        if !path.is_file() {
            return Err(format!("file {file} does not exist; update FILES"));
        }
        files.push(path);
    }
    files.retain(|file| {
        let rel = super::relative(root, file);
        !exempt
            .iter()
            .any(|(path, _)| rel == *path || rel.starts_with(&format!("{path}/")))
    });
    files.sort();

    let mut report = Report {
        edition_dir: super::relative(root, &edition_dir),
        files: files.len(),
        ..Report::default()
    };
    for file in &files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        let rel = super::relative(root, file);
        for citation in citations(&text) {
            vendored.check(&rel, &citation, &mut report);
        }
    }
    Ok(report)
}

/// The files under `dir` with one of [`EXTENSIONS`], build output skipped.
fn collect_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let rel = super::relative(root, &path);
            let name = entry.file_name();
            if SKIPPED_DIRS
                .iter()
                .any(|skipped| rel == *skipped || name.to_str() == Some(skipped))
            {
                continue;
            }
            collect_files(root, &path, out);
        } else if path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| EXTENSIONS.contains(&x))
        {
            out.push(path);
        }
    }
}

/// What the lint found.
#[derive(Debug, Default)]
struct Report {
    edition_dir: String,
    files: usize,
    /// References checked against the vendored parts, and found.
    resolved: usize,
    /// References to parts not vendored, by part.
    not_vendored: BTreeMap<u8, usize>,
    /// Citations of a past edition, in the form `PS3.3-1993`.
    historical: usize,
    /// The citations that do not resolve, or name another edition.
    stale: Vec<Stale>,
}

/// A citation that fails the lint.
#[derive(Debug, PartialEq)]
struct Stale {
    file: String,
    line: usize,
    message: String,
}

impl Report {
    fn print(&self) -> ExitCode {
        if self.stale.is_empty() {
            println!(
                "citation lint OK: {} reference(s) in {} file(s) resolve in {}",
                self.resolved, self.files, self.edition_dir
            );
            if !self.not_vendored.is_empty() {
                let parts: Vec<String> = self
                    .not_vendored
                    .iter()
                    .map(|(part, n)| format!("PS3.{part} ×{n}"))
                    .collect();
                println!("not checked, of parts not vendored: {}", parts.join(", "));
            }
            if self.historical > 0 {
                println!(
                    "not checked, of past editions (PS3.x-YYYY): {}",
                    self.historical
                );
            }
            ExitCode::SUCCESS
        } else {
            eprintln!(
                "citations that do not resolve in {} ({}):",
                self.edition_dir,
                self.stale.len()
            );
            for s in &self.stale {
                eprintln!("  - {}:{}: {}", s.file, s.line, s.message);
            }
            ExitCode::FAILURE
        }
    }
}

/// The numbers of what a vendored part holds, by kind.
#[derive(Debug, Default)]
struct Labels {
    /// Chapters (and annexes, which are chapters with a letter) and sections, those of the
    /// definitions (`glossdiv`) among them.
    sections: HashSet<String>,
    /// Chapters only, an annex among them.
    chapters: HashSet<String>,
    tables: HashSet<String>,
    figures: HashSet<String>,
    examples: HashSet<String>,
}

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

impl Labels {
    /// The labels of the DocBook document `xml`: each element's `label`, and its `xml:id` with
    /// the prefix of its kind removed (`sect_`, `chapter_`, `table_`, `figure_`, `example_`).
    fn read(xml: &str) -> Result<Self, String> {
        let doc = Document::parse(xml).map_err(|e| e.to_string())?;
        let mut labels = Labels::default();
        for node in doc.descendants().filter(roxmltree::Node::is_element) {
            let (sets, prefix): (Vec<&mut HashSet<String>>, &str) = match node.tag_name().name() {
                "chapter" => (vec![&mut labels.sections, &mut labels.chapters], "chapter_"),
                "section" | "glossdiv" => (vec![&mut labels.sections], "sect_"),
                "table" => (vec![&mut labels.tables], "table_"),
                "figure" => (vec![&mut labels.figures], "figure_"),
                "example" => (vec![&mut labels.examples], "example_"),
                _ => continue,
            };
            let label = node.attribute("label").filter(|l| !l.is_empty());
            let id = node
                .attribute((XML_NS, "id"))
                .and_then(|id| id.strip_prefix(prefix))
                .map(|id| id.replace('_', " "));
            for set in sets {
                if let Some(label) = label {
                    set.insert(label.to_string());
                }
                if let Some(id) = &id {
                    set.insert(id.clone());
                }
            }
        }
        Ok(labels)
    }

    fn has(&self, kind: Kind, label: &str) -> bool {
        match kind {
            Kind::Section => self.sections.contains(label),
            Kind::Annex if label.contains('.') => self.sections.contains(label),
            Kind::Annex => self.chapters.contains(label),
            Kind::Table => self.tables.contains(label),
            Kind::Figure => self.figures.contains(label),
            Kind::Example => self.examples.contains(label),
        }
    }
}

/// The vendored edition: its name and the labels of each of its parts.
struct Vendored {
    edition: String,
    parts: BTreeMap<u8, Labels>,
}

impl Vendored {
    /// Reads every part (`partNN.xml`) of the edition directory `dir`.
    fn read(dir: &Path) -> Result<Self, String> {
        let edition = dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("edition directory name is not UTF-8")?
            .to_string();
        let mut parts = BTreeMap::new();
        for entry in fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .flatten()
        {
            let Some(part) = entry
                .file_name()
                .to_str()
                .and_then(crate::standard::part_number)
            else {
                continue;
            };
            let path = entry.path();
            let xml = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let labels = Labels::read(&xml).map_err(|e| format!("{}: {e}", path.display()))?;
            parts.insert(part, labels);
        }
        Ok(Self { edition, parts })
    }

    /// Checks one citation of `file`, adding what it finds to `report`.
    fn check(&self, file: &str, citation: &Citation, report: &mut Report) {
        let part = citation.part;
        let stale = |line: usize, message: String| Stale {
            file: file.to_string(),
            line,
            message,
        };
        match &citation.edition {
            Some(Edition::Named(edition)) if *edition != self.edition => {
                report.stale.push(stale(
                    citation.line,
                    format!(
                        "PS3.{part} {edition}: names an edition other than the vendored {}",
                        self.edition
                    ),
                ));
                return;
            }
            Some(Edition::Past(edition)) if *edition != self.edition => {
                if edition.as_str() < self.edition.as_str() {
                    report.historical += 1;
                } else {
                    report.stale.push(stale(
                        citation.line,
                        format!(
                            "PS3.{part}-{edition}: names an edition later than the vendored {}",
                            self.edition
                        ),
                    ));
                }
                return;
            }
            _ => {}
        }
        if citation.refs.is_empty() {
            return;
        }
        let Some(labels) = self.parts.get(&part) else {
            *report.not_vendored.entry(part).or_default() += citation.refs.len();
            return;
        };
        for r in &citation.refs {
            if labels.has(r.kind, &r.label) {
                report.resolved += 1;
            } else {
                let file_name = crate::standard::part_file(part);
                report.stale.push(stale(
                    r.line,
                    format!(
                        "PS3.{part} {}: no {} {} in {}/{file_name}",
                        r.kind.cited(&r.label),
                        r.kind.noun(),
                        r.label,
                        self.edition
                    ),
                ));
            }
        }
    }
}

/// What a reference names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A chapter, annex or section.
    Section,
    Annex,
    Table,
    Figure,
    Example,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Section => "section",
            Kind::Annex => "annex",
            Kind::Table => "table",
            Kind::Figure => "figure",
            Kind::Example => "example",
        }
    }

    /// The reference as cited, for a message.
    fn cited(self, label: &str) -> String {
        match self {
            Kind::Section if label.starts_with("CID ") || label.starts_with("TID ") => {
                label.to_string()
            }
            Kind::Section => format!("§{label}"),
            Kind::Annex => format!("Annex {label}"),
            Kind::Table => format!("Table {label}"),
            Kind::Figure => format!("Figure {label}"),
            Kind::Example => format!("Example {label}"),
        }
    }
}

/// The edition a citation names.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Edition {
    /// `PS3.5 2026c`: this text, in that edition.
    Named(String),
    /// `PS3.3-1993`, the standard's own form for the text of a past edition.
    Past(String),
}

/// One reference of a citation: what it names, and the line its label is on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ref {
    kind: Kind,
    label: String,
    line: usize,
}

/// One citation: `PS3.<part>`, the edition it names, and its references.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Citation {
    part: u8,
    edition: Option<Edition>,
    refs: Vec<Ref>,
    /// The line `PS3.` is on.
    line: usize,
}

/// The text of a file with its lines joined by a space, each without the comment markers that
/// start it and the `\` that continues a Rust string at its end; and where each line starts in it.
struct Joined {
    text: Vec<char>,
    /// The offset in `text` where each line starts, in order: line `i + 1` starts at `starts[i]`.
    starts: Vec<usize>,
}

impl Joined {
    fn new(source: &str) -> Self {
        let mut text = Vec::with_capacity(source.len());
        let mut starts = Vec::new();
        for line in source.lines() {
            let line = line
                .trim_start_matches(|c: char| c.is_whitespace() || "/!*#>".contains(c))
                .trim_end();
            let line = line.strip_suffix('\\').unwrap_or(line).trim_end();
            starts.push(text.len());
            text.extend(line.chars());
            text.push(' ');
        }
        Self { text, starts }
    }

    /// The 1-based line of offset `at`.
    fn line(&self, at: usize) -> usize {
        self.starts.partition_point(|&start| start <= at).max(1)
    }

    fn at(&self, i: usize) -> Option<char> {
        self.text.get(i).copied()
    }

    fn starts_with(&self, i: usize, s: &str) -> bool {
        (i..).zip(s.chars()).all(|(j, c)| self.at(j) == Some(c))
    }

    /// Whether the character at `i` ends a word: it is not a letter or digit, or `i` is the end.
    fn boundary(&self, i: usize) -> bool {
        !self.at(i).is_some_and(char::is_alphanumeric)
    }
}

/// The citations of a file's text.
fn citations(source: &str) -> Vec<Citation> {
    let joined = Joined::new(source);
    let mut out = Vec::new();
    let mut i = 0;
    while i < joined.text.len() {
        if joined.starts_with(i, "PS3.")
            && (i == 0 || !joined.at(i - 1).is_some_and(char::is_alphanumeric))
            && let Some((citation, end)) = citation(&joined, i)
        {
            out.push(citation);
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

/// The citation whose `PS3.` is at `start`, and the offset after it.
fn citation(j: &Joined, start: usize) -> Option<(Citation, usize)> {
    let mut i = start + "PS3.".len();
    let digits = take_while(j, i, |c| c.is_ascii_digit());
    if digits.is_empty() || !j.boundary(i + digits.len()) {
        return None;
    }
    let part: u8 = digits.parse().ok()?;
    i += digits.len();

    let mut edition = None;
    if j.at(i) == Some('-') {
        let year = take_while(j, i + 1, |c| c.is_ascii_digit());
        if year.len() == 4 {
            let mut end = i + 1 + 4;
            let mut name = year;
            if j.at(end).is_some_and(|c| c.is_ascii_lowercase()) {
                name.push(j.at(end).unwrap_or_default());
                end += 1;
            }
            if j.boundary(end) {
                edition = Some(Edition::Past(name));
                i = end;
            }
        }
    } else if j.at(i) == Some(' ') {
        let year = take_while(j, i + 1, |c| c.is_ascii_digit());
        let letter = j.at(i + 5);
        if year.len() == 4 && letter.is_some_and(|c| c.is_ascii_lowercase()) && j.boundary(i + 6) {
            edition = Some(Edition::Named(format!(
                "{year}{}",
                letter.unwrap_or_default()
            )));
            i += 6;
        }
    }

    let mut refs = Vec::new();
    let mut at = i;
    // The first reference: a keyword, a bare section number, or a keyword in parentheses or
    // after a colon.
    let first = keyword_ref(j, at)
        .or_else(|| bare(j, at, Kind::Section, true))
        .or_else(|| {
            j.starts_with(at, " (")
                .then(|| keyword_ref(j, at + 2))
                .flatten()
        })
        .or_else(|| {
            j.starts_with(at, ":")
                .then(|| keyword_ref(j, at + 1))
                .flatten()
        });
    if let Some((kind, label_at, label, end)) = first {
        refs.push(Ref {
            kind,
            label,
            line: j.line(label_at),
        });
        at = end;
        // More, after a separator: a keyword, or a bare label of the same kind.
        loop {
            let last = refs.last().map_or(kind, |r| r.kind);
            let next = match separator(j, at) {
                Some(next) => keyword_ref(j, next).or_else(|| bare(j, next, last, false)),
                // `§C.12.1.1.2 Tables C.12-2 and C.12-3`: a keyword may follow a space alone.
                None => keyword_ref(j, at),
            };
            let Some((kind, label_at, label, end)) = next else {
                break;
            };
            refs.push(Ref {
                kind,
                label,
                line: j.line(label_at),
            });
            at = end;
        }
    }
    Some((
        Citation {
            part,
            edition,
            refs,
            line: j.line(start),
        },
        at,
    ))
}

/// The characters from `i` on while `pred` holds.
fn take_while(j: &Joined, i: usize, pred: impl Fn(char) -> bool) -> String {
    j.text[i.min(j.text.len())..]
        .iter()
        .take_while(|c| pred(**c))
        .collect()
}

/// The offset after a list separator at `i` (`, `, ` and `, `, and `, ` or `, `/`, an en dash),
/// if there is one.
fn separator(j: &Joined, i: usize) -> Option<usize> {
    for sep in [", and ", ", or ", " and ", " or ", ", ", " – ", "–", "/"] {
        if j.starts_with(i, sep) {
            return Some(i + sep.chars().count());
        }
    }
    None
}

/// A reference introduced by a keyword at `i`, after optional spaces: its kind, where its label
/// starts, the label, and the offset after it.
fn keyword_ref(j: &Joined, i: usize) -> Option<(Kind, usize, String, usize)> {
    let mut i = i;
    while j.at(i) == Some(' ') {
        i += 1;
    }
    if j.at(i) == Some('§') {
        let mut k = i + 1;
        while j.at(k) == Some(' ') {
            k += 1;
        }
        let (label, end) = section_label(j, k)?;
        return Some((Kind::Section, k, label, end));
    }
    for (word, kind) in [
        ("Sections ", Kind::Section),
        ("Section ", Kind::Section),
        ("Annexes ", Kind::Annex),
        ("Annex ", Kind::Annex),
        ("Tables ", Kind::Table),
        ("Table ", Kind::Table),
        ("Figures ", Kind::Figure),
        ("Figure ", Kind::Figure),
        ("Examples ", Kind::Example),
        ("Example ", Kind::Example),
    ] {
        if j.starts_with(i, word) {
            let k = i + word.len();
            let (label, end) = match kind {
                Kind::Section | Kind::Annex => section_label(j, k)?,
                _ => table_label(j, k)?,
            };
            return Some((kind, k, label, end));
        }
    }
    for word in ["CID ", "TID "] {
        if j.starts_with(i, word) {
            let k = i + word.len();
            let number = take_while(j, k, |c| c.is_ascii_digit());
            if number.is_empty() || !j.boundary(k + number.len()) {
                return None;
            }
            let end = k + number.len();
            return Some((Kind::Section, k, format!("{}{number}", word), end));
        }
    }
    None
}

/// A label of `kind` at `i` (after one optional space where `first`) that has the shape of its
/// kind: a section number with a dot, a table number with a hyphen, or an annex's letters.
fn bare(j: &Joined, i: usize, kind: Kind, first: bool) -> Option<(Kind, usize, String, usize)> {
    let mut i = i;
    if first {
        if j.at(i) != Some(' ') {
            return None;
        }
        i += 1;
    }
    let (label, end) = match kind {
        Kind::Section => section_label(j, i).filter(|(l, _)| l.contains('.'))?,
        Kind::Annex => section_label(j, i)
            .filter(|(l, _)| l.contains('.') || l.chars().all(|c| c.is_ascii_uppercase()))?,
        Kind::Table | Kind::Figure | Kind::Example => table_label(j, i)?,
    };
    Some((kind, i, label, end))
}

/// A section number at `i`: one to three capitals or a number, then `.`-separated letters and
/// digits (`C.7.6.1`, `7.1.2`, `A`), ending at a word boundary; a final `.` is not part of it.
fn section_label(j: &Joined, i: usize) -> Option<(String, usize)> {
    let head = take_while(j, i, |c| c.is_ascii_uppercase());
    let head = if head.is_empty() {
        take_while(j, i, |c| c.is_ascii_digit())
    } else {
        head
    };
    if head.is_empty() || head.len() > 3 && !head.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mut label = head;
    let mut end = i + label.len();
    while j.at(end) == Some('.') {
        let segment = take_while(j, end + 1, |c| c.is_ascii_alphanumeric());
        if segment.is_empty() {
            break;
        }
        label.push('.');
        label.push_str(&segment);
        end += 1 + segment.len();
    }
    if !j.boundary(end) {
        return None;
    }
    Some((label, end))
}

/// A table, figure or example number at `i`: a section number, `-`, a number and an optional
/// lowercase letter (`C.7-1`, `8.8-1a`, `A-1`).
fn table_label(j: &Joined, i: usize) -> Option<(String, usize)> {
    let head = take_while(j, i, |c| c.is_ascii_alphanumeric() || c == '.');
    let head = head.trim_end_matches('.');
    if head.is_empty() || j.at(i + head.len()) != Some('-') {
        return None;
    }
    let mut end = i + head.len() + 1;
    let number = take_while(j, end, |c| c.is_ascii_digit());
    if number.is_empty() {
        return None;
    }
    end += number.len();
    let mut label = format!("{head}-{number}");
    if let Some(letter) = j.at(end).filter(char::is_ascii_lowercase)
        && j.boundary(end + 1)
    {
        label.push(letter);
        end += 1;
    }
    if !j.boundary(end) {
        return None;
    }
    Some((label, end))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{Citation, Edition, Kind, Ref, Stale, citations, lint};

    fn refs(text: &str) -> Vec<(u8, Kind, String)> {
        citations(text)
            .into_iter()
            .flat_map(|c| c.refs.into_iter().map(move |r| (c.part, r.kind, r.label)))
            .collect()
    }

    fn r(part: u8, kind: Kind, label: &str) -> (u8, Kind, String) {
        (part, kind, label.to_string())
    }

    #[test]
    fn reads_the_forms_of_a_reference() {
        use Kind::{Annex, Example, Figure, Section, Table};
        assert_eq!(
            refs("PS3.5 §7.1.2, PS3.10 §7.1 and PS3.3 §C.7.6.1."),
            [
                r(5, Section, "7.1.2"),
                r(10, Section, "7.1"),
                r(3, Section, "C.7.6.1")
            ]
        );
        assert_eq!(
            refs("(PS3.5 Annex A; PS3.3 Table C.7-1, PS3.5 Table 6.2-1)"),
            [r(5, Annex, "A"), r(3, Table, "C.7-1"), r(5, Table, "6.2-1")]
        );
        assert_eq!(
            refs("PS3.5 A.6 and PS3.5 7.1.3; PS3.5 Section 7.4"),
            [
                r(5, Section, "A.6"),
                r(5, Section, "7.1.3"),
                r(5, Section, "7.4")
            ]
        );
        assert_eq!(
            refs("PS3.16 CID 7050, PS3.16 TID 1500; PS3.5 Figure 7.1-1, PS3.5 Example H.3-1"),
            [
                r(16, Section, "CID 7050"),
                r(16, Section, "TID 1500"),
                r(5, Figure, "7.1-1"),
                r(5, Example, "H.3-1"),
            ]
        );
        assert_eq!(
            refs("PS3.5 (§7.1.2, §7.3), PS3.3 2026c (§C.7.6.16, e.g. Table A.38-2)"),
            [
                r(5, Section, "7.1.2"),
                r(5, Section, "7.3"),
                r(3, Section, "C.7.6.16")
            ]
        );
        assert_eq!(
            refs("From PS3.4: Tables B.5-1, GG.3-1 and I.4-1 (Storage); PS3.3: PS3.4 maps"),
            [
                r(4, Table, "B.5-1"),
                r(4, Table, "GG.3-1"),
                r(4, Table, "I.4-1")
            ]
        );
        assert_eq!(
            refs("PS3.3 Tables 8.8-1 and 8.8-1a."),
            [r(3, Table, "8.8-1"), r(3, Table, "8.8-1a")]
        );
    }

    #[test]
    fn reads_lists_and_ranges() {
        use Kind::{Annex, Section, Table};
        assert_eq!(
            refs("PS3.5 Annexes H, I and K"),
            [r(5, Annex, "H"), r(5, Annex, "I"), r(5, Annex, "K")]
        );
        assert_eq!(
            refs("PS3.3 §C.7.6.1–C.7.6.3"),
            [r(3, Section, "C.7.6.1"), r(3, Section, "C.7.6.3")]
        );
        assert_eq!(
            refs("PS3.5 §7.1.2 and Table 7.1-1, §7.5"),
            [
                r(5, Section, "7.1.2"),
                r(5, Table, "7.1-1"),
                r(5, Section, "7.5")
            ]
        );
        assert_eq!(
            refs("PS3.3 §C.12.1.1.2 Tables C.12-2 and C.12-3"),
            [
                r(3, Section, "C.12.1.1.2"),
                r(3, Table, "C.12-2"),
                r(3, Table, "C.12-3")
            ]
        );
        assert_eq!(refs("PS3.5 §7.1 C.7.6"), [r(5, Section, "7.1")]);
        assert_eq!(
            refs("PS3.3 Tables C.12-3, C.12-4)"),
            [r(3, Table, "C.12-3"), r(3, Table, "C.12-4")]
        );
        // A bare label continuing a list has the shape of its kind.
        assert_eq!(refs("PS3.5 §7.1, 4 bytes"), [r(5, Section, "7.1")]);
        assert_eq!(
            refs("PS3.5 Annex A and I think"),
            [r(5, Annex, "A"), r(5, Annex, "I")]
        );
        assert_eq!(refs("PS3.5 Annex A and a note"), [r(5, Annex, "A")]);
    }

    #[test]
    fn what_is_not_a_reference() {
        assert_eq!(refs("PS3.3 section the table is in, e.g. `\"10.17\"`"), []);
        assert_eq!(refs("PS3.6 gives UI; PS3.3, PS3.4"), []);
        assert_eq!(refs("BPS3.16 CID 19, XPS3.5 §7"), []);
        assert_eq!(refs("PS3.5 2 bytes, PS3.5 7 bits"), []);
        assert_eq!(refs("PS3.3 {edition} to validate"), []);
        assert_eq!(refs("PS3.5 §7.1.2's rule"), [r(5, Kind::Section, "7.1.2")]);
    }

    #[test]
    fn reads_the_edition() {
        let found =
            citations("PS3.5 2026c Table 6.2-1; PS3.5-2004 §7.6; PS3.3-2018b; PS3.3 2026c's");
        let editions: Vec<Option<Edition>> = found.iter().map(|c| c.edition.clone()).collect();
        assert_eq!(
            editions,
            [
                Some(Edition::Named("2026c".into())),
                Some(Edition::Past("2004".into())),
                Some(Edition::Past("2018b".into())),
                Some(Edition::Named("2026c".into())),
            ]
        );
        assert_eq!(found[0].refs[0].label, "6.2-1");
        assert_eq!(found[1].refs[0].label, "7.6");
    }

    #[test]
    fn a_citation_wraps_across_lines() {
        let source = "/// as PS3.5\n/// §7.1.2 says\nlet s = \"PS3.3 \\\n    §C.7.6.1\";\n";
        assert_eq!(
            citations(source),
            [
                Citation {
                    part: 5,
                    edition: None,
                    refs: vec![Ref {
                        kind: Kind::Section,
                        label: "7.1.2".into(),
                        line: 2
                    }],
                    line: 1,
                },
                Citation {
                    part: 3,
                    edition: None,
                    refs: vec![Ref {
                        kind: Kind::Section,
                        label: "C.7.6.1".into(),
                        line: 4
                    }],
                    line: 3,
                },
            ]
        );
    }

    /// A scratch repository with the lint's roots, a vendored edition of two parts, and the
    /// fixture's files.
    fn scratch_repo(name: &str, extra: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "xtask-lint-citations-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lint/testdata/citations");
        let mut files: Vec<(String, String)> = vec![
            (
                "standard/2026c/part05.xml".into(),
                read(&fixture.join("part05.xml")),
            ),
            (
                "standard/2026c/part06.xml".into(),
                read(&fixture.join("part06.xml")),
            ),
            ("crates/a/src/lib.rs".into(), read(&fixture.join("lib.rs"))),
        ];
        for root in super::ROOTS {
            files.push((format!("{root}/.keep"), String::new()));
        }
        for file in super::FILES {
            files.push(((*file).to_string(), String::new()));
        }
        files.extend(
            extra
                .iter()
                .map(|(p, t)| ((*p).to_string(), (*t).to_string())),
        );
        for (path, text) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().expect("a file in a directory"))
                .expect("a scratch directory");
            fs::write(path, text).expect("a scratch file");
        }
        dir
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).expect("a fixture file")
    }

    fn stale(file: &str, line: usize, message: &str) -> Stale {
        Stale {
            file: file.into(),
            line,
            message: message.into(),
        }
    }

    /// The fixture cites sections, definitions, tables and annexes of a vendored part that exist,
    /// and some sections, a definitions section and a table that do not, an edition that is not
    /// vendored, and a part that is not.
    #[test]
    fn a_citation_of_a_section_that_does_not_exist_fails_with_its_file_and_line() {
        let root = scratch_repo("fixture", &[]);
        let report = lint(&root, &[]);
        let _ = fs::remove_dir_all(&root);
        let report = report.expect("the scratch repository is complete");
        let file = "crates/a/src/lib.rs";
        assert_eq!(
            report.stale,
            [
                stale(file, 4, "PS3.5 §7.9: no section 7.9 in 2026c/part05.xml"),
                stale(
                    file,
                    7,
                    "PS3.5 Table 7.1-9: no table 7.1-9 in 2026c/part05.xml"
                ),
                stale(
                    file,
                    9,
                    "PS3.5 2026b: names an edition other than the vendored 2026c"
                ),
                stale(file, 11, "PS3.5 §7.99: no section 7.99 in 2026c/part05.xml"),
                stale(file, 13, "PS3.5 §3.2: no section 3.2 in 2026c/part05.xml"),
            ]
        );
        assert_eq!(report.resolved, 7, "{report:?}");
        assert_eq!(report.not_vendored.get(&7), Some(&1), "{report:?}");
        assert_eq!(report.historical, 1, "{report:?}");
        assert_eq!(report.print(), std::process::ExitCode::FAILURE);
    }

    /// An exempt file is not linted, and an exemption of a path that does not exist is an error.
    #[test]
    fn exempt_paths_are_skipped_and_must_exist() {
        let root = scratch_repo("exempt", &[]);
        let clean = lint(&root, &[("crates/a", "test")]);
        let missing = lint(&root, &[("crates/gone.rs", "test")]);
        let _ = fs::remove_dir_all(&root);
        let clean = clean.expect("the scratch repository is complete");
        assert!(clean.stale.is_empty(), "{:?}", clean.stale);
        assert_eq!(clean.print(), std::process::ExitCode::SUCCESS);
        assert!(missing.is_err_and(|e| e.contains("crates/gone.rs")));
    }

    #[test]
    fn build_output_is_not_scanned() {
        let root = scratch_repo(
            "skipped",
            &[
                ("crates/a/target/debug/x.rs", "PS3.5 §99\n"),
                ("docs/book/book/x.md", "PS3.5 §99\n"),
                ("crates/a/notes.txt", "PS3.5 §99\n"),
            ],
        );
        let report = lint(&root, &[("crates/a/src", "test")]);
        let _ = fs::remove_dir_all(&root);
        let report = report.expect("the scratch repository is complete");
        assert!(report.stale.is_empty(), "{:?}", report.stale);
    }
}
