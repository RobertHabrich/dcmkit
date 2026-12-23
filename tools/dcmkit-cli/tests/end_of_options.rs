//! `--` ends the options for `dump`, `conv` and `validate` (POSIX Utility Syntax Guideline 10):
//! what follows are file names, also those that start with `-`; where an option takes a value,
//! `--` is that value.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use dcmkit::dictionary::uids;

/// A scratch directory of its own, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "dcmkit-end-of-options-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("creates the directory");
        Self(path)
    }

    /// Writes a bare Implicit VR Little Endian data set (Patient ID "ID42") to `name`.
    fn bare(&self, name: &str) {
        // SOP Class UID (0008,0016) and SOP Instance UID (0008,0018), which `conv` needs for the
        // File Meta Information; the SOP Class is the Secondary Capture Image Storage UID.
        let mut bytes = Vec::new();
        let sop_class = format!("{}\0", uids::SECONDARY_CAPTURE_IMAGE_STORAGE);
        for (element, value) in [
            (0x0016u16, sop_class.as_bytes()),
            (0x0018, &b"1.2.826.0.1.3680043.9.9999.3.10\0"[..]),
        ] {
            bytes.extend_from_slice(&[0x08, 0x00]);
            bytes.extend_from_slice(&element.to_le_bytes());
            bytes.extend_from_slice(&u32::try_from(value.len()).expect("short").to_le_bytes());
            bytes.extend_from_slice(value);
        }
        bytes.extend_from_slice(&[0x10, 0x00, 0x20, 0x00, 4, 0, 0, 0]);
        bytes.extend_from_slice(b"ID42");
        std::fs::write(self.0.join(name), bytes).expect("writes the fixture");
    }

    /// Runs `dcmkit <command> <args>` in the directory, so that the names are relative.
    fn run(&self, command: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_dcmkit"))
            .current_dir(&self.0)
            .arg(command)
            .args(args)
            .output()
            .expect("runs dcmkit")
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn dump_takes_a_file_name_that_starts_with_a_dash_after_double_dash() {
    // Covers: REQ-TOOL-0001
    let dir = Dir::new();
    dir.bare("-x.dcm");
    let without = dir.run("dump", &["--raw", "-x.dcm"]);
    assert_eq!(without.status.code(), Some(2), "{without:?}");
    assert!(text(&without.stderr).contains("unknown option -x.dcm"));

    let output = dir.run("dump", &["--raw", "--", "-x.dcm"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(text(&output.stdout).contains("[ID42]"), "{output:?}");
}

#[test]
fn dump_does_not_read_an_option_looking_name_after_double_dash_as_one() {
    // Covers: REQ-TOOL-0001
    let dir = Dir::new();
    dir.bare("--strict");
    // `--strict` after `--` is the file, not the flag; before it, it is the flag.
    let output = dir.run("dump", &["--", "--strict"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(text(&output.stdout).contains("[ID42]"), "{output:?}");
    let output = dir.run("dump", &["--strict", "--", "--strict"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    // `--help` after it is a file too, and a missing one.
    let output = dir.run("dump", &["--", "--help"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("cannot read --help"),
        "{output:?}"
    );
    // A lone `-` is a plain name, as without `--`.
    let output = dir.run("dump", &["--", "-"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).contains("cannot read -:"),
        "{output:?}"
    );
}

#[test]
fn dump_counts_the_operands_after_double_dash() {
    // Covers: REQ-TOOL-0001
    let dir = Dir::new();
    let none = dir.run("dump", &["--"]);
    assert_eq!(none.status.code(), Some(2), "{none:?}");
    let two = dir.run("dump", &["--", "a", "b"]);
    assert_eq!(two.status.code(), Some(2), "{two:?}");
    assert!(text(&two.stderr).contains("more than one file given"));
}

#[test]
fn double_dash_is_the_value_of_an_option_that_takes_one() {
    // Covers: REQ-TOOL-0001, REQ-TOOL-0003, REQ-TOOL-0004
    let dir = Dir::new();
    dir.bare("a.dcm");
    let cases: &[(&str, &[&str], &str)] = &[
        ("dump", &["--format", "--", "a.dcm"], "unknown format --"),
        (
            "validate",
            &["--format", "--", "a.dcm"],
            "unknown format --",
        ),
        (
            "validate",
            &["--max-findings", "--", "a.dcm"],
            "--max-findings needs a positive integer, not \"--\"",
        ),
        (
            "validate",
            &["--private-dictionary", "--", "a.dcm"],
            "private dictionary --: cannot read",
        ),
        ("conv", &["--ts", "--", "a.dcm", "b.dcm"], "--"),
        ("conv", &["--sequence-length", "--", "a.dcm", "b.dcm"], "--"),
    ];
    for (command, args, message) in cases {
        let output = dir.run(command, args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{command} {args:?}: {output:?}"
        );
        // No file was taken for a terminator: the error is about the value.
        assert!(
            text(&output.stderr).contains(message),
            "{command} {args:?}: {}",
            text(&output.stderr)
        );
        assert!(!text(&output.stderr).contains("no file given"));
    }
}

#[test]
fn conv_takes_file_names_that_start_with_a_dash_after_double_dash() {
    // Covers: REQ-TOOL-0003
    let dir = Dir::new();
    dir.bare("-in.dcm");
    let without = dir.run("conv", &["--raw", "-in.dcm", "-out.dcm"]);
    assert_eq!(without.status.code(), Some(2), "{without:?}");

    let output = dir.run("conv", &["--raw", "--", "-in.dcm", "-out.dcm"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let written = std::fs::read(dir.path().join("-out.dcm")).expect("the output exists");
    assert_eq!(written.get(128..132), Some(&b"DICM"[..]));

    // A third operand is still one too many; a missing one is a usage error.
    let output = dir.run("conv", &["--", "a", "b", "c"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let output = dir.run("conv", &["--", "-in.dcm"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

#[test]
fn validate_takes_file_names_that_start_with_a_dash_after_double_dash() {
    // Covers: REQ-TOOL-0004
    let dir = Dir::new();
    dir.bare("-x.dcm");
    dir.bare("--format");
    let without = dir.run("validate", &["-x.dcm"]);
    assert_eq!(without.status.code(), Some(2), "{without:?}");
    assert!(text(&without.stderr).contains("unknown option -x.dcm"));

    let output = dir.run("validate", &["--", "-x.dcm", "--format", "-"]);
    let stdout = text(&output.stdout);
    // The three names are files, and the last, `-`, does not exist: reported, status 1.
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stdout.contains("-x.dcm: "), "{stdout}");
    assert!(stdout.contains("--format: "), "{stdout}");
    assert!(
        text(&output.stderr).contains("-: error: cannot read"),
        "{output:?}"
    );

    // Options before `--` still apply.
    let output = dir.run("validate", &["--format", "json", "--", "-x.dcm"]);
    assert!(
        text(&output.stdout).starts_with("[{\"file\":\"-x.dcm\""),
        "{output:?}"
    );

    let none = dir.run("validate", &["--"]);
    assert_eq!(none.status.code(), Some(2), "{none:?}");
    assert!(text(&none.stderr).contains("no file given"));
}

#[test]
fn the_usage_texts_mention_double_dash() {
    // Covers: REQ-TOOL-0001
    let dir = Dir::new();
    for command in ["dump", "conv", "validate"] {
        let help = text(&dir.run(command, &["--help"]).stdout);
        assert!(help.contains("[--]"), "{command}: {help}");
        assert!(help.contains("\n  --  "), "{command}: {help}");
    }
}
