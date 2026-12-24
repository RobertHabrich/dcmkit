//! The `dcmkit` command itself: its help, and the dispatch to `dump`, `conv`, `validate`, `echo`
//! and `listen`.

use std::process::{Command, Output};

/// Runs the built `dcmkit` with `args`.
fn dcmkit(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .args(args)
        .output()
        .expect("runs dcmkit")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

const USAGE_LINE: &str = "usage: dcmkit <command> [<args>]";

#[test]
fn help_lists_the_commands_on_stdout_and_exits_with_0() {
    for args in [&["--help"][..], &["-h"], &["help"], &["--help", "dump"]] {
        let output = dcmkit(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        let stdout = text(&output.stdout);
        assert!(stdout.starts_with(USAGE_LINE), "{args:?}: {stdout}");
        assert!(stdout.contains("\n  dump "), "{stdout}");
        assert!(stdout.contains("\n  conv "), "{stdout}");
        assert!(stdout.contains("\n  validate "), "{stdout}");
        assert!(stdout.contains("\n  echo "), "{stdout}");
        assert!(stdout.contains("\n  listen "), "{stdout}");
        assert!(stdout.contains("\n  store "), "{stdout}");
        assert!(output.stderr.is_empty(), "{args:?}");
    }
}

#[test]
fn version_prints_the_name_and_the_version_of_the_package() {
    for arg in ["--version", "-V"] {
        let output = dcmkit(&[arg]);
        assert_eq!(output.status.code(), Some(0), "{arg}");
        let expected = format!("dcmkit {}\n", env!("CARGO_PKG_VERSION"));
        assert_eq!(text(&output.stdout), expected, "{arg}");
        assert!(output.stderr.is_empty(), "{arg}");
    }
}

#[test]
fn help_on_a_command_is_its_own_help() {
    for (command, usage) in [
        ("dump", "usage: dcmkit dump [--strict]"),
        ("conv", "usage: dcmkit conv [--raw]"),
        ("validate", "usage: dcmkit validate [--format text|json]"),
        ("echo", "usage: dcmkit echo [--ae-title T]"),
        ("listen", "usage: dcmkit listen [--ae-title T]"),
        ("store", "usage: dcmkit store [--ae-title T]"),
    ] {
        let help = dcmkit(&["help", command]);
        let own = dcmkit(&[command, "--help"]);
        assert_eq!(help.status.code(), Some(0), "{command}");
        assert_eq!(own.status.code(), Some(0), "{command}");
        assert!(text(&help.stdout).starts_with(usage), "{command}");
        assert_eq!(help.stdout, own.stdout, "{command}");
    }
}

#[test]
fn no_command_prints_the_usage_on_stderr_and_exits_with_2() {
    let output = dcmkit(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).starts_with(USAGE_LINE));
}

#[test]
fn unknown_commands_and_options_are_usage_errors() {
    for (args, message) in [
        (&["dumb", "x.dcm"][..], "dcmkit: unknown command dumb\n"),
        (&["help", "dumb"], "dcmkit: unknown command dumb\n"),
        (
            &["help", "dump", "conv"],
            "dcmkit: help takes one command\n",
        ),
        (&["--strict", "x.dcm"], "dcmkit: unknown option --strict\n"),
        // The commands are named in lower case, as typed.
        (&["DUMP", "x.dcm"], "dcmkit: unknown command DUMP\n"),
    ] {
        let output = dcmkit(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.starts_with(message), "{args:?}: {stderr}");
        assert!(stderr.contains(USAGE_LINE), "{args:?}: {stderr}");
    }
}

#[test]
fn a_command_gets_the_arguments_after_its_name() {
    // `dump`, `conv` and `validate` see only what follows them: their own usage errors, with their own
    // exit status.
    let dump = dcmkit(&["dump"]);
    assert_eq!(dump.status.code(), Some(2));
    assert!(text(&dump.stderr).starts_with("usage: dcmkit dump "));
    let conv = dcmkit(&["conv", "only-one.dcm"]);
    assert_eq!(conv.status.code(), Some(2));
    assert!(text(&conv.stderr).starts_with("usage: dcmkit conv "));
    let validate = dcmkit(&["validate"]);
    assert_eq!(validate.status.code(), Some(2));
    assert!(text(&validate.stderr).starts_with("dcmkit validate: no file given\n"));
    // An argument named like a command is a file name to the command.
    let missing = dcmkit(&["dump", "conv"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(text(&missing.stderr).starts_with("dcmkit dump: cannot read conv"));
}

#[cfg(unix)]
#[test]
fn a_command_name_that_is_not_unicode_is_unknown() {
    use std::os::unix::ffi::OsStrExt;
    let output = Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg(std::ffi::OsStr::from_bytes(b"d\xffmp"))
        .output()
        .expect("runs dcmkit");
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output.stderr).starts_with("dcmkit: unknown command d\u{fffd}mp\n"));
}
