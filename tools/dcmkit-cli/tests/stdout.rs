//! A closed standard output (`dcmkit dump x.dcm | head`), and a standard output that cannot be
//! written for another reason, with the real binary: `dump`, `conv --help` and `--help`.
//! `validate` is tested in `validate.rs`.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// A bare Implicit VR Little Endian data set of many private elements, whose listing and JSON
/// are far larger than a pipe holds.
fn big_file(name: &str) -> PathBuf {
    let mut bytes = Vec::new();
    for group in [0x0011u16, 0x0013] {
        for element in 0x1000u16..0x1000 + 30_000 {
            bytes.extend_from_slice(&group.to_le_bytes());
            bytes.extend_from_slice(&element.to_le_bytes());
            bytes.extend_from_slice(&4u32.to_le_bytes());
            bytes.extend_from_slice(b"ABCD");
        }
    }
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

fn dcmkit(args: &[&OsStr]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dcmkit"));
    command.args(args);
    command
}

/// Runs `command` with its stdout piped and the read end dropped right after the start, before
/// the child can have written more than a pipe holds: its output is larger, so the child writes
/// to a pipe nobody reads.
fn with_closed_stdout(mut command: Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawns dcmkit");
    drop(child.stdout.take());
    child.wait_with_output().expect("waits for dcmkit")
}

fn assert_quiet_success(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(stderr.is_empty(), "{stderr}");
}

#[test]
fn the_output_is_large_enough_to_fill_a_pipe() {
    let path = big_file("dcmkit-stdout-size.dcm");
    for format in ["text", "json"] {
        let output = dcmkit(&[
            "dump".as_ref(),
            "--format".as_ref(),
            format.as_ref(),
            path.as_os_str(),
        ])
        .output()
        .expect("runs dcmkit");
        assert!(output.status.success(), "{output:?}");
        assert!(
            output.stdout.len() > 1 << 20,
            "{format}: {}",
            output.stdout.len()
        );
    }
}

#[test]
fn dump_ends_quietly_on_a_closed_stdout() {
    // Covers: REQ-TOOL-0001
    let path = big_file("dcmkit-stdout-closed.dcm");
    for format in ["text", "json"] {
        let command = dcmkit(&[
            "dump".as_ref(),
            "--format".as_ref(),
            format.as_ref(),
            path.as_os_str(),
        ]);
        let output = with_closed_stdout(command);
        assert_quiet_success(&output);
    }
}

#[test]
fn a_read_failure_still_fails_with_a_closed_stdout() {
    // Covers: REQ-TOOL-0001
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-stdout-missing.dcm");
    let output = with_closed_stdout(dcmkit(&["dump".as_ref(), missing.as_os_str()]));
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot read"));
}

#[test]
fn help_ends_quietly_on_a_closed_stdout() {
    for args in [
        &["--help"][..],
        &["dump", "--help"],
        &["conv", "--help"],
        &["validate", "--help"],
    ] {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        // The help is shorter than a pipe holds, so the child may be done before the read end is
        // dropped; either way it succeeds without a word.
        assert_quiet_success(&with_closed_stdout(dcmkit(&args)));
    }
}

/// A file that cannot be written as stdout: `/dev/full` (ENOSPC) on Unix, a file opened for
/// reading only (access denied) on Windows. `None` where there is none.
fn unwritable_stdout() -> Option<Stdio> {
    #[cfg(unix)]
    {
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .ok()?;
        Some(Stdio::from(full))
    }
    #[cfg(windows)]
    {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmkit-stdout-readonly.txt");
        std::fs::write(&path, b"x").ok()?;
        Some(Stdio::from(std::fs::File::open(&path).ok()?))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

#[test]
fn another_write_error_is_reported_with_exit_status_1() {
    // Covers: REQ-TOOL-0001
    let Some(stdout) = unwritable_stdout() else {
        return;
    };
    let path = big_file("dcmkit-stdout-full.dcm");
    let output = dcmkit(&["dump".as_ref(), path.as_os_str()])
        .stdout(stdout)
        .stderr(Stdio::piped())
        .output()
        .expect("runs dcmkit");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr.starts_with("dcmkit dump: cannot write to stdout: "),
        "{stderr}"
    );
    assert!(!stderr.contains("panicked"), "{stderr}");
}
