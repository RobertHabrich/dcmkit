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

pub fn run(root: &Path) -> ExitCode {
    let offenders = match offenders(root) {
        Ok(offenders) => offenders,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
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

/// The markers of the repository at `root` that name no issue, as `git grep` lists them. It
/// searches the tracked files, and the untracked ones git does not ignore, so that a new file is
/// linted before it is added.
fn offenders(root: &Path) -> Result<Vec<String>, String> {
    let output = Command::new("git")
        .args(["grep", "--untracked", "-nIE", PATTERN, "--"])
        .args(EXEMPT)
        .current_dir(root)
        .output()
        .map_err(|e| format!("cannot run git grep: {e}"))?;
    // git grep exits with 1 when nothing matches, and above 1 on an error.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(format!(
            "git grep failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let matches = String::from_utf8_lossy(&output.stdout);
    Ok(unreferenced(&matches)
        .into_iter()
        .map(str::to_string)
        .collect())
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
    use std::fs;
    use std::process::Command;

    use super::{offenders, unreferenced};

    /// A marker stands alone, Markdown is prose, and a file not yet added is linted too.
    #[test]
    fn finds_the_markers_of_a_repository() {
        let dir = std::env::temp_dir().join(format!("xtask-lint-todo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a scratch directory");
        let init = Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&dir)
            .status()
            .expect("git runs");
        assert!(init.success());
        for (name, text) in [
            ("open.rs", "// TODO: later\n"),
            ("tracked.rs", "// FIXME(#12): after the codec lands\n"),
            ("bytes.rs", "const MAGIC: &[u8] = b\"XXXX\";\n"),
            ("words.rs", "// TODOS and XXXL are words, not markers\n"),
            ("notes.md", "TODO: prose\n"),
        ] {
            fs::write(dir.join(name), text).expect("a scratch file");
        }
        let found = offenders(&dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(found, Ok(vec!["open.rs:1:// TODO: later".to_string()]));
    }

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
