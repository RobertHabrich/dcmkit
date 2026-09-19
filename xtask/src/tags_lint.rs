//! `cargo xtask lint-tags` — standard tags are named once, in the generated dictionary.
//!
//! Scans every crate under `crates/` and `tools/` — present and future — for
//! `Tag::new(0xGGGG, 0xEEEE)` literals and fails when the tag has a constant in
//! `crates/dicom-dictionary/src/generated/tags.rs`, naming the constant to use instead. Tags
//! without a constant (private tags, deliberately unknown tags) are fine. The table is read
//! textually so that this lint has no dependency on the crate it polices.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Roots whose every subdirectory is a linted crate (see the repo map in `CLAUDE.md`).
const CRATE_ROOTS: &[&str] = &["crates", "tools"];

/// Crates exempt from the lint, each with its reason. Every entry must exist, so that a renamed
/// or removed crate does not leave a stale exemption behind.
const EXEMPT_CRATES: &[(&str, &str)] = &[
    (
        "crates/dicom-core",
        "sits below the dictionary in the layering",
    ),
    (
        "crates/dicom-dictionary",
        "defines the constants; its tests verify them against literals",
    ),
];

const TAGS_TABLE: &str = "crates/dicom-dictionary/src/generated/tags.rs";

pub fn run(root: &Path) -> ExitCode {
    let table_path = root.join(TAGS_TABLE);
    let Ok(table) = fs::read_to_string(&table_path) else {
        eprintln!("cannot read {}", table_path.display());
        return ExitCode::FAILURE;
    };
    let constants = parse_constants(&table);

    for (crate_dir, _) in EXEMPT_CRATES {
        if !root.join(crate_dir).is_dir() {
            eprintln!("exempt crate {crate_dir} does not exist; update EXEMPT_CRATES");
            return ExitCode::FAILURE;
        }
    }
    let crates = match linted_crates(root) {
        Ok(crates) => crates,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    let mut files = Vec::new();
    for crate_dir in &crates {
        collect_rust_files(crate_dir, &mut files);
    }
    files.sort();

    let mut offenders = Vec::new();
    for file in &files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        for (line_no, line) in text.lines().enumerate() {
            for tag in tag_literals(line) {
                if let Some(name) = constants.get(&tag) {
                    let rel = file
                        .strip_prefix(root)
                        .unwrap_or(file)
                        .to_string_lossy()
                        .replace('\\', "/");
                    offenders.push(format!(
                        "{rel}:{}: Tag::new({:#06X}, {:#06X}) — use dicom_dictionary::tags::{name}",
                        line_no + 1,
                        tag.0,
                        tag.1
                    ));
                }
            }
        }
    }

    if offenders.is_empty() {
        println!(
            "tag lint OK: {} crate(s), {} file(s), {} dictionary constants",
            crates.len(),
            files.len(),
            constants.len()
        );
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "tag literals with a dictionary constant ({}):",
            offenders.len()
        );
        for o in &offenders {
            eprintln!("  - {o}");
        }
        ExitCode::FAILURE
    }
}

/// Maps `(group, element)` to the constant name for every
/// `pub const NAME: Tag = Tag::new(0x…, 0x…);` line of the generated table.
fn parse_constants(table: &str) -> BTreeMap<(u16, u16), String> {
    let mut out = BTreeMap::new();
    for line in table.lines() {
        let Some(rest) = line.trim_start().strip_prefix("pub const ") else {
            continue;
        };
        let Some((name, _)) = rest.split_once(':') else {
            continue;
        };
        if let Some(tag) = tag_literals(line).into_iter().next() {
            out.entry(tag).or_insert_with(|| name.trim().to_string());
        }
    }
    out
}

/// Every `Tag::new(0xGGGG, 0xEEEE)` with two hex literals on `line`.
fn tag_literals(line: &str) -> Vec<(u16, u16)> {
    const CALL: &str = "Tag::new(";
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(idx) = rest.find(CALL) {
        rest = &rest[idx + CALL.len()..];
        let Some((group, after_group)) = parse_hex(rest) else {
            continue;
        };
        let Some(after_comma) = after_group.trim_start().strip_prefix(',') else {
            continue;
        };
        let Some((element, after_element)) = parse_hex(after_comma.trim_start()) else {
            continue;
        };
        if after_element.trim_start().starts_with(')') {
            out.push((group, element));
        }
    }
    out
}

/// Parses a leading `0x` hex literal (underscores allowed), returning the value and the rest.
fn parse_hex(s: &str) -> Option<(u16, &str)> {
    let digits = s.strip_prefix("0x")?;
    let end = digits
        .find(|c: char| !c.is_ascii_hexdigit() && c != '_')
        .unwrap_or(digits.len());
    let literal: String = digits[..end].chars().filter(|c| *c != '_').collect();
    let value = u16::from_str_radix(&literal, 16).ok()?;
    Some((value, &digits[end..]))
}

/// Every crate directory under [`CRATE_ROOTS`] that is not exempt, sorted.
fn linted_crates(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut crates = Vec::new();
    for crate_root in CRATE_ROOTS {
        let dir = root.join(crate_root);
        let entries =
            fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.join("Cargo.toml").is_file() {
                continue;
            }
            let rel = format!("{crate_root}/{}", entry.file_name().to_string_lossy());
            if EXEMPT_CRATES.iter().any(|(exempt, _)| *exempt == rel) {
                continue;
            }
            crates.push(path);
        }
    }
    crates.sort();
    Ok(crates)
}

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            collect_rust_files(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_constants, tag_literals};

    #[test]
    fn finds_hex_tag_literals_only() {
        assert_eq!(
            tag_literals("let t = Tag::new(0x0010, 0x0010); Tag::new(0x7FE0,0x0010)"),
            [(0x0010, 0x0010), (0x7FE0, 0x0010)]
        );
        assert_eq!(tag_literals("Tag::new(group, element)"), []);
        assert_eq!(tag_literals("Tag::new(0x0028_u16, 0x0010)"), []);
        assert_eq!(
            tag_literals("Tag::new(0xFF_FE, 0xE0_00)"),
            [(0xFFFE, 0xE000)]
        );
    }

    #[test]
    fn reads_constants_from_the_generated_table() {
        let table = "pub const PATIENT_NAME: Tag = Tag::new(0x0010, 0x0010);\n\
                     pub const ITEM: Tag = Tag::new(0xFFFE, 0xE000);\n\
                     pub const ALL: [(&str, Tag); 2] = [\n";
        let constants = parse_constants(table);
        assert_eq!(constants.len(), 2);
        assert_eq!(constants[&(0x0010, 0x0010)], "PATIENT_NAME");
        assert_eq!(constants[&(0xFFFE, 0xE000)], "ITEM");
    }
}
