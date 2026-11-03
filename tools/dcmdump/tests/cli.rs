//! The `dcmdump` command: where warnings go, `--strict`, and usage errors.

use std::path::PathBuf;
use std::process::{Command, Output};

/// Runs the built `dcmdump` with `args`.
fn dcmdump(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmdump"))
        .args(args)
        .output()
        .expect("runs dcmdump")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A bare Implicit VR Little Endian data set whose Patient's Name has an odd length, which
/// PS3.5 §7.1.1 forbids and lenient reading accepts.
fn odd_length_file(name: &str) -> PathBuf {
    let mut bytes = vec![0x10, 0x00, 0x10, 0x00, 7, 0, 0, 0];
    bytes.extend_from_slice(b"DOE^JON");
    bytes.extend_from_slice(&[0x10, 0x00, 0x20, 0x00, 4, 0, 0, 0]);
    bytes.extend_from_slice(b"ID42");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

#[test]
fn warnings_go_to_stderr_and_the_listing_to_stdout() {
    // Covers: REQ-TOOL-0002
    let path = odd_length_file("dcmdump-cli-lenient.dcm");
    let output = dcmdump(&[path.as_os_str()]);
    assert!(output.status.success(), "{output:?}");
    let stdout = text(&output.stdout);
    assert!(stdout.contains("(0010,0010) PN PatientName"), "{stdout}");
    assert!(stdout.contains("[DOE^JON]"), "{stdout}");
    assert!(stdout.contains("(0010,0020) LO PatientID"), "{stdout}");
    assert!(!stdout.contains("warning"), "{stdout}");
    assert_eq!(
        text(&output.stderr).trim_end(),
        "dcmdump: warning: (0010,0010) at byte offset 0: odd value length 7 (PS3.5 §7.1.1)"
    );
}

#[test]
fn strict_fails_on_the_first_departure_and_lists_nothing() {
    // Covers: REQ-TOOL-0002
    let path = odd_length_file("dcmdump-cli-strict.dcm");
    let output = dcmdump(&["--strict".as_ref(), path.as_os_str()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{}", text(&output.stdout));
    assert_eq!(
        text(&output.stderr).trim_end(),
        "dcmdump: not conformant: (0010,0010) at byte offset 0: odd value length 7 (PS3.5 \
         §7.1.1)"
    );
}

#[test]
fn strict_lists_a_conformant_file() {
    // Covers: REQ-TOOL-0002
    let mut bytes = vec![0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0];
    bytes.extend_from_slice(b"DOE^JOHN");
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmdump-cli-conformant.dcm");
    std::fs::write(&path, bytes).expect("writes the fixture");
    let output = dcmdump(&[path.as_os_str(), "--strict".as_ref()]);
    assert!(output.status.success(), "{output:?}");
    assert!(text(&output.stdout).contains("[DOE^JOHN]"));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
}

#[test]
fn usage_errors_exit_with_status_2() {
    let none = dcmdump(&[]);
    assert_eq!(none.status.code(), Some(2));
    assert!(text(&none.stderr).starts_with("usage: dcmdump [--strict] <file.dcm>"));

    let unknown = dcmdump(&["--frobnicate".as_ref(), "x.dcm".as_ref()]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(text(&unknown.stderr).starts_with("dcmdump: unknown option --frobnicate"));

    let two = dcmdump(&["a.dcm".as_ref(), "b.dcm".as_ref()]);
    assert_eq!(two.status.code(), Some(2));

    let help = dcmdump(&["--help".as_ref()]);
    assert!(help.status.success());
    assert!(text(&help.stdout).contains("--strict"));
}

#[test]
fn an_unreadable_file_exits_with_status_1() {
    let missing = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dcmdump-cli-missing.dcm");
    let output = dcmdump(&[missing.as_os_str()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).starts_with("dcmdump: cannot read"));
}
