//! `test --groups`: the entries of a local run, grouped by what a reviewer decides on together
//! (#392). A group is the entries of one top folder with the same class, transfer syntax and
//! `expect` table as written; it is listed with its count, one example id, and the validation
//! findings of severity warning or error its files have, each with the number of files that have
//! it. The findings are those the run's validate check made of each file, not a second pass.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::Detail;
use crate::manifest::{Class, Entry, Manifest};

/// How many findings of a group are listed, unless `--report` asks for all of them.
const FINDINGS_SHOWN: usize = 30;

/// The `expect` table of each entry of the manifest `text`, by id, as written: what the TOML
/// parser reads of it, written back as one inline table, so that two entries that expect the same
/// are in one group however their tables are spaced.
pub(super) fn expects(text: &str) -> Result<BTreeMap<String, String>, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut expects = BTreeMap::new();
    let files = table.get("file").and_then(toml::Value::as_array);
    for file in files.into_iter().flatten() {
        let id = file.get("id").and_then(toml::Value::as_str);
        let expect = file.get("expect");
        if let (Some(id), Some(expect)) = (id, expect) {
            expects.insert(id.to_owned(), expect.to_string());
        }
    }
    Ok(expects)
}

/// What the entries of a group share.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    /// Drafts first.
    reviewed: bool,
    /// The first component of the path, or `None` for a file at the folder's root.
    folder: Option<String>,
    class: &'static str,
    /// As the manifest declares it.
    transfer_syntax: Option<String>,
    expect: String,
}

/// The entries of one group.
#[derive(Default)]
struct Group {
    files: usize,
    failed: usize,
    /// The first entry of the group, in the manifest's order.
    example: String,
    /// The folded findings, and how many files have each.
    findings: BTreeMap<String, usize>,
}

/// The top folder of `path`: its first component, where it has more than one.
fn top_folder(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    path.split_once('/').map(|(folder, _)| folder.to_owned())
}

/// The groups section: of the drafts the run checked, or of every entry it checked where `all`
/// (`--groups-all`), the largest groups first. `every` lists every finding of a group
/// (`--report`).
pub(super) fn report(
    manifest: &Manifest,
    expects: &BTreeMap<String, String>,
    details: &[Detail],
    all: bool,
    every: bool,
) -> String {
    let entries: BTreeMap<&str, &Entry> = manifest
        .files
        .iter()
        .map(|entry| (entry.id.as_str(), entry))
        .collect();
    let mut groups: BTreeMap<Key, Group> = BTreeMap::new();
    let mut grouped = 0;
    for detail in details.iter().filter(|d| all || !d.reviewed) {
        let Some(entry) = entries.get(detail.id.as_str()) else {
            continue;
        };
        let key = Key {
            reviewed: entry.reviewed,
            folder: top_folder(&entry.path),
            class: match entry.class {
                Class::Good => "good",
                Class::Bad => "bad",
            },
            transfer_syntax: entry.transfer_syntax.clone(),
            expect: expects.get(&entry.id).cloned().unwrap_or_default(),
        };
        let group = groups.entry(key).or_default();
        if group.files == 0 {
            group.example.clone_from(&entry.id);
        }
        group.files += 1;
        group.failed += usize::from(!detail.problems.is_empty());
        for finding in &detail.findings {
            *group.findings.entry(finding.clone()).or_default() += 1;
        }
        grouped += 1;
    }
    let mut ordered: Vec<(Key, Group)> = groups.into_iter().collect();
    // Drafts first, then the largest; the key keeps the order stable.
    ordered.sort_by(|(a, x), (b, y)| {
        (a.reviewed, std::cmp::Reverse(x.files), a).cmp(&(
            b.reviewed,
            std::cmp::Reverse(y.files),
            b,
        ))
    });
    let what = if all {
        "entries checked"
    } else {
        "entries not yet reviewed"
    };
    let mut text = format!(
        "\n=== groups: {grouped} {what}, in {} group(s) ===\n",
        ordered.len()
    );
    for (number, (key, group)) in ordered.iter().enumerate() {
        write_group(&mut text, number + 1, key, group, every);
    }
    if ordered.iter().any(|(key, _)| !key.reviewed) {
        let _ = writeln!(
            text,
            "\nfinish the drafts of a group once reviewed: cargo xtask corpus review --dir PATH \
             --select GLOB --note TEXT [--class good|bad]"
        );
    }
    text
}

fn write_group(text: &mut String, number: usize, key: &Key, group: &Group, every: bool) {
    let _ = writeln!(
        text,
        "\nGROUP {number}  {} file(s){}, e.g. {}",
        group.files,
        if group.failed == 0 {
            String::new()
        } else {
            format!(", {} failed", group.failed)
        },
        group.example
    );
    let _ = writeln!(
        text,
        "  {}, folder {}, class {}, transfer syntax {}",
        if key.reviewed {
            "reviewed"
        } else {
            "not yet reviewed"
        },
        key.folder.as_deref().unwrap_or("(none: at the root)"),
        key.class,
        key.transfer_syntax.as_deref().unwrap_or("(none)")
    );
    let _ = writeln!(text, "  expect = {}", key.expect);
    if group.findings.is_empty() {
        let _ = writeln!(text, "  findings: none of severity warning or error");
        return;
    }
    let _ = writeln!(
        text,
        "  findings of severity warning or error, by the number of files with each:"
    );
    let mut findings: Vec<(&String, &usize)> = group.findings.iter().collect();
    findings.sort_by(|(a, x), (b, y)| y.cmp(x).then(a.cmp(b)));
    let shown = if every {
        findings.len()
    } else {
        FINDINGS_SHOWN
    };
    for (finding, files) in findings.iter().take(shown) {
        let _ = writeln!(text, "    {files:>6}  {finding}");
    }
    if findings.len() > shown {
        let _ = writeln!(
            text,
            "    ... {} more (--report lists them all)",
            findings.len() - shown
        );
    }
}
