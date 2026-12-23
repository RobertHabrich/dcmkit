//! Source lints (`cargo xtask lint-tags`, `cargo xtask lint-uids`): the code above
//! `dcmkit::dictionary` names standard tags and UIDs through its generated constants, never as
//! literals. And [`layers`] (`cargo xtask lint-layers`): a layer of the library uses only those
//! below it; [`todo`] (`cargo xtask lint-todo`): deferred-work markers name their issue; and
//! [`citations`] (`cargo xtask lint-citations`): citations of the standard resolve in the vendored
//! edition.
//!
//! The tag and UID lints scan every crate of the repository, by its directory: those under
//! `crates/` and `tools/` — present and future — and the others by their path (the corpus harness,
//! the user guide, the fuzzers' workspace). In a crate they read its Rust files and the Rust code
//! blocks of its Markdown files ([`markdown`]): the guide's chapters are doc tests, and an example
//! there teaches the reader what to write. A crate, or a module of the library, that cannot follow
//! the rule is exempt, with its reason. The lints read the generated tables textually, so they have
//! no dependency on the library they police.

pub mod citations;
pub mod layers;
pub(crate) mod markdown;
pub mod tags;
pub mod todo;
pub mod uids;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Roots whose every subdirectory is a linted crate (see the repo map in `CLAUDE.md`).
const CRATE_ROOTS: &[&str] = &["crates", "tools"];

/// The crates outside [`CRATE_ROOTS`], by their directory. Every entry must exist.
const CRATE_DIRS: &[&str] = &["corpus/harness", "docs/book", "fuzz", "xtask"];

/// Directories exempt from the lints, a crate or a module of the library, each with its reason.
/// Every entry must exist, so that a renamed or removed one does not leave a stale exemption
/// behind.
const EXEMPT_DIRS: &[(&str, &str)] = &[
    (
        "crates/dcmkit/src/core",
        "sits below the dictionary in the layering",
    ),
    (
        "crates/dcmkit/src/dictionary",
        "defines the constants; its tests verify them against literals",
    ),
    (
        "xtask",
        "generates the dictionary, so must not depend on it; its codegen tests and these lints' \
         tests spell standard tags and UIDs out",
    ),
];

/// One source line flagged by a lint.
struct Offender {
    file: PathBuf,
    line: usize,
    message: String,
}

/// What a lint found in the linted crates.
struct Scan {
    crates: usize,
    rust_files: usize,
    markdown_files: usize,
    offenders: Vec<Offender>,
}

/// Runs one lint over every Rust file, and the Rust code blocks of every Markdown file, of the
/// linted crates.
///
/// `table` is the generated file (relative to `root`) the constants are read from; `parse`
/// turns its text into the lookup the lint needs; `check` returns the messages for one source
/// line. `what` names the lint's subject in the summary lines. `exempt_files` are files (relative
/// to `root`, with their reason) this lint does not apply to; each must exist.
fn run_lint<T>(
    root: &Path,
    what: &str,
    table: &str,
    exempt_files: &[(&str, &str)],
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
    for (file, _) in exempt_files {
        if !root.join(file).is_file() {
            eprintln!("exempt file {file} does not exist; update the lint's exempt files");
            return ExitCode::FAILURE;
        }
    }

    let mut scan = match scan(root, |line| check(&constants, line)) {
        Ok(scan) => scan,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::FAILURE;
        }
    };
    scan.offenders.retain(|o| {
        let file = relative(root, &o.file);
        !exempt_files.iter().any(|(exempt, _)| *exempt == file)
    });

    if scan.offenders.is_empty() {
        println!(
            "{what} lint OK: {} crate(s) under {}; {} Rust file(s), {} Markdown file(s); {} \
             dictionary constants",
            scan.crates,
            scanned_roots().join(", "),
            scan.rust_files,
            scan.markdown_files,
            count(&constants)
        );
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "{what} literals with a dictionary constant ({}):",
            scan.offenders.len()
        );
        for o in &scan.offenders {
            eprintln!("  - {}:{}: {}", relative(root, &o.file), o.line, o.message);
        }
        ExitCode::FAILURE
    }
}

/// Runs `check` over every line of Rust code of the linted crates under `root`: each line of a
/// Rust file, and each line of a Markdown file's Rust code blocks, by its line in the file.
fn scan(root: &Path, check: impl Fn(&str) -> Vec<String>) -> Result<Scan, String> {
    for (dir, _) in EXEMPT_DIRS {
        if !root.join(dir).is_dir() {
            return Err(format!(
                "exempt directory {dir} does not exist; update EXEMPT_DIRS"
            ));
        }
    }
    let crates = linted_crates(root)?;
    let mut files = Vec::new();
    for crate_dir in &crates {
        collect_source_files(root, crate_dir, &mut files);
    }
    files.sort();

    let mut offenders = Vec::new();
    let mut markdown_files = 0;
    for file in &files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        let lines = if is_markdown(file) {
            markdown_files += 1;
            markdown::rust_lines(&text)
        } else {
            text.lines().enumerate().map(|(i, l)| (i + 1, l)).collect()
        };
        for (line, code) in lines {
            for message in check(code) {
                offenders.push(Offender {
                    file: file.clone(),
                    line,
                    message,
                });
            }
        }
    }
    Ok(Scan {
        crates: crates.len(),
        rust_files: files.len() - markdown_files,
        markdown_files,
        offenders,
    })
}

/// `file` relative to `root`, with forward slashes.
fn relative(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The roots and crate directories the lints scan, for the summary line.
fn scanned_roots() -> Vec<String> {
    CRATE_ROOTS
        .iter()
        .map(|r| format!("{r}/"))
        .chain(
            CRATE_DIRS
                .iter()
                .filter(|d| !is_exempt(d))
                .map(|d| (*d).to_string()),
        )
        .collect()
}

/// Whether the directory `dir`, relative to the root, is exempt.
fn is_exempt(dir: &str) -> bool {
    EXEMPT_DIRS.iter().any(|(exempt, _)| *exempt == dir)
}

/// Every crate directory under [`CRATE_ROOTS`] or in [`CRATE_DIRS`] that is not exempt, sorted.
fn linted_crates(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut crates = Vec::new();
    for crate_dir in CRATE_DIRS {
        let path = root.join(crate_dir);
        if !path.join("Cargo.toml").is_file() {
            return Err(format!(
                "crate {crate_dir} does not exist; update CRATE_DIRS"
            ));
        }
        if !is_exempt(crate_dir) {
            crates.push(path);
        }
    }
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
            if is_exempt(&rel) {
                continue;
            }
            crates.push(path);
        }
    }
    crates.sort();
    Ok(crates)
}

/// Whether `path` is a Markdown file, whose Rust code blocks are linted.
fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|x| x == "md")
}

/// The Rust and Markdown files under `dir`, without build output and the exempt directories.
fn collect_source_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") || is_exempt(&relative(root, &path))
            {
                continue;
            }
            collect_source_files(root, &path, out);
        } else if path.extension().is_some_and(|x| x == "rs") || is_markdown(&path) {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use std::process::ExitCode;

    use super::{CRATE_DIRS, is_exempt, linted_crates, relative, run_lint, scan};

    /// A scratch repository: `files` written under a fresh directory named after `name`.
    pub(super) fn scratch_repo(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("xtask-lint-roots-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().expect("a file in a directory"))
                .expect("a scratch directory");
            fs::write(path, text).expect("a scratch file");
        }
        dir
    }

    /// The crates every scratch repository has: the library with the exempt modules, which must
    /// exist, beside others, and one crate under each root and in each crate directory.
    const LAYOUT: &[(&str, &str)] = &[
        ("crates/dcmkit/Cargo.toml", ""),
        ("crates/dcmkit/src/lib.rs", "FLAG root\n"),
        ("crates/dcmkit/src/core/mod.rs", "FLAG exempt\n"),
        ("crates/dcmkit/src/core/uid/tests.rs", "FLAG exempt\n"),
        ("crates/dcmkit/src/dictionary/mod.rs", "FLAG exempt\n"),
        ("crates/dcmkit/src/object/mod.rs", "FLAG module\n"),
        ("crates/dcmkit/src/object/core/mod.rs", "FLAG inner\n"),
        ("crates/dcmkit/tests/integration/core/t.rs", "FLAG test\n"),
        ("crates/a/Cargo.toml", ""),
        ("crates/a/src/lib.rs", "ok\nFLAG crates\n"),
        (
            "crates/a/README.md",
            "FLAG prose\n```rust\nFLAG readme\n```\n",
        ),
        ("crates/not-a-crate/lib.rs", "FLAG no manifest\n"),
        ("tools/b/Cargo.toml", ""),
        ("tools/b/src/main.rs", "FLAG tools\n"),
        ("corpus/harness/Cargo.toml", ""),
        ("corpus/harness/src/main.rs", "FLAG harness\n"),
        ("docs/book/Cargo.toml", ""),
        ("docs/book/lib.rs", "//! The guide.\nFLAG book\n"),
        (
            "docs/book/src/chapter.md",
            "# Chapter\n\
             Prose: FLAG prose\n\
             ```text\n\
             FLAG text\n\
             ```\n\
             ```rust\n\
             # FLAG hidden\n\
             FLAG shown\n\
             ```\n",
        ),
        ("fuzz/Cargo.toml", ""),
        ("fuzz/fuzz_targets/t.rs", "FLAG fuzz\n"),
        ("fuzz/target/debug/build.rs", "FLAG build output\n"),
        ("xtask/Cargo.toml", ""),
        ("xtask/src/main.rs", "FLAG exempt\n"),
    ];

    fn flag(line: &str) -> Vec<String> {
        if line.contains("FLAG") {
            vec![line.to_string()]
        } else {
            Vec::new()
        }
    }

    #[test]
    fn scans_every_crate_and_the_rust_blocks_of_its_markdown() {
        let root = scratch_repo("scan", LAYOUT);
        let result = scan(&root, flag);
        let _ = fs::remove_dir_all(&root);
        let scan = result.expect("the layout is complete");
        let found: Vec<(String, usize, String)> = scan
            .offenders
            .iter()
            .map(|o| (relative(&root, &o.file), o.line, o.message.clone()))
            .collect();
        let expected = [
            ("corpus/harness/src/main.rs", 1, "FLAG harness"),
            ("crates/a/README.md", 3, "FLAG readme"),
            ("crates/a/src/lib.rs", 2, "FLAG crates"),
            ("crates/dcmkit/src/lib.rs", 1, "FLAG root"),
            ("crates/dcmkit/src/object/core/mod.rs", 1, "FLAG inner"),
            ("crates/dcmkit/src/object/mod.rs", 1, "FLAG module"),
            ("crates/dcmkit/tests/integration/core/t.rs", 1, "FLAG test"),
            ("docs/book/lib.rs", 2, "FLAG book"),
            ("docs/book/src/chapter.md", 7, "FLAG hidden"),
            ("docs/book/src/chapter.md", 8, "FLAG shown"),
            ("fuzz/fuzz_targets/t.rs", 1, "FLAG fuzz"),
            ("tools/b/src/main.rs", 1, "FLAG tools"),
        ]
        .map(|(file, line, message)| (file.to_string(), line, message.to_string()));
        assert_eq!(found, expected);
        // The library, a, b, the harness, the book, the fuzzers.
        assert_eq!(scan.crates, 6);
        assert_eq!(scan.rust_files, 9);
        assert_eq!(scan.markdown_files, 2);
    }

    /// A file exempt from a lint is not flagged, and an exemption of a file that does not exist
    /// is an error.
    #[test]
    fn exempt_files_are_skipped_and_must_exist() {
        let mut files = LAYOUT.to_vec();
        files.push(("table.txt", ""));
        let root = scratch_repo("exempt", &files);
        let run = |exempt: &[(&str, &str)]| {
            run_lint(
                &root,
                "flag",
                "table.txt",
                exempt,
                |_| (),
                |()| 0,
                |(), line| flag(line),
            )
        };
        let offenders: Vec<&str> = LAYOUT
            .iter()
            .map(|(path, _)| *path)
            .filter(|path| path.ends_with(".rs") || path.ends_with(".md"))
            .collect();
        let all: Vec<(&str, &str)> = offenders.iter().map(|path| (*path, "test")).collect();
        let results = (
            run(&[]),
            run(&all),
            run(&[("crates/a/src/missing.rs", "gone")]),
        );
        let _ = fs::remove_dir_all(&root);
        assert_eq!(results.0, ExitCode::FAILURE, "FLAG lines are flagged");
        assert_eq!(results.1, ExitCode::SUCCESS, "every flagged file exempt");
        assert_eq!(results.2, ExitCode::FAILURE, "a stale exemption");
    }

    #[test]
    fn a_missing_crate_or_exempt_module_is_an_error() {
        for (missing, dir) in [
            ("corpus/harness/Cargo.toml", "corpus/harness"),
            (
                "crates/dcmkit/src/dictionary/mod.rs",
                "crates/dcmkit/src/dictionary",
            ),
        ] {
            let files: Vec<(&str, &str)> = LAYOUT
                .iter()
                .copied()
                .filter(|(path, _)| *path != missing)
                .collect();
            let root = scratch_repo("missing", &files);
            let result = scan(&root, flag);
            let _ = fs::remove_dir_all(&root);
            assert!(
                result.as_ref().is_err_and(|e| e.contains(dir)),
                "{missing}: {:?}",
                result.map(|s| s.crates)
            );
        }
    }

    /// Every crate of the repository — each `Cargo.toml` git knows of, but the workspace's own — is
    /// linted or exempt, so that a crate added outside the roots is not silently skipped.
    #[test]
    fn every_crate_of_the_repository_is_linted_or_exempt() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask is nested under the workspace root");
        let output = Command::new("git")
            .args([
                "ls-files",
                "--cached",
                "--others",
                "--exclude-standard",
                "--",
                "*Cargo.toml",
            ])
            .current_dir(root)
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git ls-files failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let linted = linted_crates(root).expect("the crates exist");
        let manifests = String::from_utf8_lossy(&output.stdout);
        let mut crates = 0;
        for manifest in manifests.lines().filter(|m| *m != "Cargo.toml") {
            let crate_dir = manifest.trim_end_matches("/Cargo.toml");
            assert!(
                linted.contains(&root.join(crate_dir)) || is_exempt(crate_dir),
                "{crate_dir} is neither linted nor exempt: add it to CRATE_DIRS or EXEMPT_DIRS"
            );
            crates += 1;
        }
        // Those, the library and the command at least.
        assert!(crates >= CRATE_DIRS.len() + 2);
    }
}
