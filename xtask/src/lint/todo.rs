//! Deferred-work markers (`cargo xtask lint-todo`): each TODO, FIXME or XXX in the repository
//! names the GitHub issue that tracks the work (`#NN`), as deferred work lives in the backlog, not
//! in the code (`CLAUDE.md`). Markdown prose is exempt, and so is this file, which spells the
//! markers out.

use std::path::Path;
use std::process::{Command, ExitCode};

/// The markers as `git grep -E` finds them: standing alone, so that a run of letters such as the
/// bytes `b"XXXX"` is not one.
const PATTERN: &str = "(^|[^[:alnum:]_])(TODO|FIXME|XXX)([^[:alnum:]_]|$)";

/// What is not linted, as git pathspecs.
const EXEMPT: &[&str] = &[":!*.md", ":!xtask/src/lint/todo.rs"];

/// Lints the tracked files, and the untracked ones git does not ignore, so that a new file is
/// linted before it is added.
pub fn run(root: &Path) -> ExitCode {
    let output = Command::new("git")
        .args(["grep", "--untracked", "-nIE", PATTERN, "--"])
        .args(EXEMPT)
        .current_dir(root)
        .output();
    let output = match output {
        Ok(output) => output,
        Err(e) => {
            eprintln!("cannot run git grep: {e}");
            return ExitCode::FAILURE;
        }
    };
    // git grep exits with 1 when nothing matches, and above 1 on an error.
    if !matches!(output.status.code(), Some(0 | 1)) {
        eprintln!(
            "git grep failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return ExitCode::FAILURE;
    }
    let matches = String::from_utf8_lossy(&output.stdout);
    let offenders = unreferenced(&matches);
    if offenders.is_empty() {
        println!("marker lint OK: every deferred-work marker references an issue");
        return ExitCode::SUCCESS;
    }
    for line in &offenders {
        eprintln!("{line}");
    }
    eprintln!(
        "{} deferred-work marker(s) without an issue reference (#NN): track the work as a GitHub \
         issue",
        offenders.len()
    );
    ExitCode::FAILURE
}

/// The lines of `git grep` output whose marker names no issue: no `#` followed by a digit.
fn unreferenced(matches: &str) -> Vec<&str> {
    matches
        .lines()
        .filter(|line| !references_issue(line))
        .collect()
}

fn references_issue(line: &str) -> bool {
    line.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'#' && pair[1].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::unreferenced;

    #[test]
    fn a_marker_must_name_its_issue() {
        let matches = "\
crates/a/src/lib.rs:3:// TODO: later
crates/b/src/lib.rs:9:// TODO(#12): after the codec lands
xtask/src/main.rs:1:// FIXME see #7
tools/c/src/main.rs:2:// XXX see #, or the issue
";
        assert_eq!(
            unreferenced(matches),
            [
                "crates/a/src/lib.rs:3:// TODO: later",
                "tools/c/src/main.rs:2:// XXX see #, or the issue",
            ]
        );
    }
}
