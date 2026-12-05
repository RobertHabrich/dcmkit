//! Source lints (`cargo xtask lint-tags`, `cargo xtask lint-uids`): the crates above
//! `dcmkit-dictionary` name standard tags and UIDs through its generated constants, never as
//! literals. And [`todo`] (`cargo xtask lint-todo`): deferred-work markers name their issue.
//!
//! The tag and UID lints scan every crate under `crates/` and `tools/` — present and future — and
//! read the generated tables textually, so they have no dependency on the crate they police.

pub mod tags;
pub mod todo;
pub mod uids;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Roots whose every subdirectory is a linted crate (see the repo map in `CLAUDE.md`).
const CRATE_ROOTS: &[&str] = &["crates", "tools"];

/// Crates exempt from the lints, each with its reason. Every entry must exist, so that a renamed
/// or removed crate does not leave a stale exemption behind.
const EXEMPT_CRATES: &[(&str, &str)] = &[
    (
        "crates/dcmkit-core",
        "sits below the dictionary in the layering",
    ),
    (
        "crates/dcmkit-dictionary",
        "defines the constants; its tests verify them against literals",
    ),
];

/// One source line flagged by a lint.
struct Offender {
    file: PathBuf,
    line: usize,
    message: String,
}

/// Runs one lint over every Rust file of the linted crates.
///
/// `table` is the generated file (relative to `root`) the constants are read from; `parse`
/// turns its text into the lookup the lint needs; `check` returns the messages for one source
/// line. `what` names the lint's subject in the summary lines.
fn run_lint<T>(
    root: &Path,
    what: &str,
    table: &str,
    parse: impl FnOnce(&str) -> T,
    count: impl Fn(&T) -> usize,
    check: impl Fn(&T, &str) -> Vec<String>,
) -> ExitCode {
    let table_path = root.join(table);
    let Ok(text) = fs::read_to_string(&table_path) else {
        eprintln!("cannot read {}", table_path.display());
        return ExitCode::FAILURE;
    };
    let constants = parse(&text);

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
            for message in check(&constants, line) {
                offenders.push(Offender {
                    file: file.clone(),
                    line: line_no + 1,
                    message,
                });
            }
        }
    }

    if offenders.is_empty() {
        println!(
            "{what} lint OK: {} crate(s), {} file(s), {} dictionary constants",
            crates.len(),
            files.len(),
            count(&constants)
        );
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "{what} literals with a dictionary constant ({}):",
            offenders.len()
        );
        for o in &offenders {
            let rel = o
                .file
                .strip_prefix(root)
                .unwrap_or(&o.file)
                .to_string_lossy()
                .replace('\\', "/");
            eprintln!("  - {rel}:{}: {}", o.line, o.message);
        }
        ExitCode::FAILURE
    }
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
