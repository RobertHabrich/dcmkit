//! The local gate (`cargo xtask check`): the checks of a pull request's CI in one command, run
//! before a push, and in place of CI when it cannot run (#109). `.github/workflows/ci.yml` runs
//! the same steps, split into jobs and steps for readable logs: a step added to one is added to
//! the other.
//!
//! The gate stops at the first failing step. A step whose tool or data this machine lacks is
//! skipped, and the summary names it with what it needs:
//! - the coverage floor needs `cargo-llvm-cov`; without it the tests run uninstrumented;
//! - the conformance corpus needs its cache (`cargo xtask corpus fetch`), and its comparison with
//!   DCMTK needs `DCMTK_DCMDUMP` set to the `dcmdump` of DCMTK 3.7.0, the build CI pins;
//! - the vendored standard's checksums need `sha256sum` (Git for Windows ships one).
//!
//! Miri, the fuzz smoke and the Windows and macOS legs are not part of a pull request's CI
//! (`.github/workflows/hardening.yml`, `cross.yml`), and not of this gate.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::{codegen, lint, run_cargo, run_corpus, run_trace};

/// The workflow that holds the coverage floor, which this gate applies as well.
const CI_WORKFLOW: &str = ".github/workflows/ci.yml";

/// The variable of [`CI_WORKFLOW`] that holds the floor, in percent of lines.
const FLOOR_VARIABLE: &str = "COVERAGE_MIN_LINES:";

pub fn run(root: &Path) -> ExitCode {
    let mut gate = Gate::default();
    match steps(root, &mut gate) {
        Ok(()) => {
            println!("\ncheck OK: {} step(s) passed", gate.passed);
            if !gate.skipped.is_empty() {
                println!("skipped ({}):", gate.skipped.len());
                for skipped in &gate.skipped {
                    println!("  - {skipped}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(failed) => {
            eprintln!("\ncheck failed: {failed}");
            ExitCode::FAILURE
        }
    }
}

/// The steps of the gate, in the order of the CI jobs' steps, cheapest first.
fn steps(root: &Path, gate: &mut Gate) -> Result<(), String> {
    gate.step("deferred-work markers", || lint::todo::run(root))?;
    gate.step("format", || {
        run_cargo(&["fmt", "--all", "--check"], "rustfmt")
    })?;
    gate.step("clippy", || {
        run_cargo(
            &[
                "clippy",
                "--all-targets",
                "--all-features",
                "--",
                "-D",
                "warnings",
            ],
            "clippy",
        )
    })?;
    gate.step("licenses and advisories", || {
        run_cargo(&["deny", "check"], "cargo-deny")
    })?;
    gate.step("traceability", || run_trace(true))?;
    if runs("sha256sum", &["--version"]) {
        for edition in standard_editions(root) {
            let name = edition.file_name().unwrap_or_default().to_string_lossy();
            gate.step(&format!("vendored standard {name}"), || checksums(&edition))?;
        }
    } else {
        gate.skip("the vendored standard's checksums: needs sha256sum on the PATH");
    }
    gate.step("generated tables", || codegen::run(root, true))?;
    gate.step("standard tags", || lint::tags::run(root))?;
    gate.step("standard UIDs", || lint::uids::run(root))?;

    if runs(&cargo(), &["llvm-cov", "--version"]) {
        let floor = coverage_floor(root)?;
        gate.step("tests, instrumented", || {
            run_cargo(
                &["llvm-cov", "--no-report", "--workspace"],
                "cargo-llvm-cov",
            )
        })?;
        gate.step("doc tests", || {
            run_cargo(&["test", "--workspace", "--doc"], "the doc tests")
        })?;
        gate.step(&format!("line coverage at least {floor}%"), || {
            run_cargo(
                &[
                    "llvm-cov",
                    "report",
                    "--summary-only",
                    "--fail-under-lines",
                    &floor,
                ],
                "cargo-llvm-cov",
            )
        })?;
    } else {
        gate.step("tests", || {
            run_cargo(&["test", "--workspace", "--all-targets"], "the tests")
        })?;
        gate.step("doc tests", || {
            run_cargo(&["test", "--workspace", "--doc"], "the doc tests")
        })?;
        gate.skip("the coverage floor: needs cargo-llvm-cov (`cargo install cargo-llvm-cov`)");
    }

    if corpus_dir(root).is_dir() {
        let parity = std::env::var_os("DCMTK_DCMDUMP").is_some();
        let mut args = vec!["test".to_string()];
        if parity {
            args.push("--parity".into());
        }
        gate.step("conformance corpus", || run_corpus(&args))?;
        if !parity {
            gate.skip(
                "the corpus's dcmdump parity with DCMTK: needs DCMTK_DCMDUMP, the dcmdump of \
                 DCMTK 3.7.0",
            );
        }
    } else {
        gate.skip("the conformance corpus: needs its cache (`cargo xtask corpus fetch`)");
    }
    Ok(())
}

/// The steps passed so far, and those skipped, each with what it needs.
#[derive(Default)]
struct Gate {
    passed: usize,
    skipped: Vec<String>,
}

impl Gate {
    /// Runs one step; its failure fails the gate, with the step's name.
    fn step(&mut self, name: &str, run: impl FnOnce() -> ExitCode) -> Result<(), String> {
        println!("\n==> {name}");
        if run() == ExitCode::SUCCESS {
            self.passed += 1;
            Ok(())
        } else {
            Err(name.to_string())
        }
    }

    fn skip(&mut self, what: &str) {
        println!("\n==> skipped: {what}");
        self.skipped.push(what.to_string());
    }
}

fn cargo() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".into())
}

/// Whether `program` with `args` runs and succeeds: whether the tool is there.
fn runs(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|output| output.status.success())
}

/// The directories under `standard/` that hold an edition and its `SHA256SUMS`.
fn standard_editions(root: &Path) -> Vec<PathBuf> {
    let mut editions: Vec<PathBuf> = fs::read_dir(root.join("standard"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("SHA256SUMS").is_file())
        .collect();
    editions.sort();
    editions
}

/// Checks the files of one edition against its `SHA256SUMS`.
fn checksums(edition: &Path) -> ExitCode {
    let status = Command::new("sha256sum")
        .args(["--check", "--quiet", "SHA256SUMS"])
        .current_dir(edition)
        .status();
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("cannot run sha256sum: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The corpus cache, found as the harness finds it.
fn corpus_dir(root: &Path) -> PathBuf {
    std::env::var_os("CORPUS_DIR").map_or_else(|| root.join("target").join("corpus"), PathBuf::from)
}

/// The coverage floor that CI applies, read from its workflow.
fn coverage_floor(root: &Path) -> Result<String, String> {
    let path = root.join(CI_WORKFLOW);
    let workflow =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    floor_in(&workflow)
        .map(str::to_string)
        .ok_or_else(|| format!("no `{FLOOR_VARIABLE} <percent>` in {CI_WORKFLOW}"))
}

/// The value of the floor variable in `workflow`, if it is a number.
fn floor_in(workflow: &str) -> Option<&str> {
    workflow
        .lines()
        .find_map(|line| line.trim().strip_prefix(FLOOR_VARIABLE))
        .map(|value| {
            value
                .split('#')
                .next()
                .unwrap_or_default()
                .trim()
                .trim_matches('"')
        })
        .filter(|value| value.parse::<f64>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::{coverage_floor, floor_in};

    #[test]
    fn reads_the_floor_of_a_workflow() {
        assert_eq!(floor_in("env:\n  COVERAGE_MIN_LINES: 85\n"), Some("85"));
        assert_eq!(
            floor_in("    COVERAGE_MIN_LINES: \"86.5\" # ratcheted\n"),
            Some("86.5")
        );
        assert_eq!(
            floor_in("run: --fail-under-lines \"$COVERAGE_MIN_LINES\"\n"),
            None
        );
        assert_eq!(floor_in("COVERAGE_MIN_LINES: lots\n"), None);
    }

    /// The gate and CI apply the same floor only while CI's workflow states it as the gate reads it.
    #[test]
    fn finds_the_floor_of_the_ci_workflow() {
        let floor = coverage_floor(&crate::repo_root()).expect("a floor in ci.yml");
        assert!(floor.parse::<f64>().is_ok_and(|f| f > 0.0), "{floor}");
    }
}
