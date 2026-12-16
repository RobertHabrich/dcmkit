//! Standard output for every subcommand: the one place `dcmkit` writes to stdout.
//!
//! A closed stdout is not a failure of the command: `dcmkit dump x.dcm | head` ends when `head`
//! has had enough. Writing to a pipe whose reader is gone fails with `io::ErrorKind::BrokenPipe`
//! (`EPIPE` on Unix, where Rust ignores `SIGPIPE`; `ERROR_BROKEN_PIPE` or `ERROR_NO_DATA`, which
//! Rust maps to the same kind, on Windows), and `print!` would panic on it. [`Stdout`] ends
//! the output quietly instead: no message, later writes do nothing, and the command runs on to
//! its own result, which the closed pipe does not change (a `dcmkit validate` that finds an
//! error still exits 1). Any other write error, such as a full disk, is reported on stderr as
//! `dcmkit <command>: cannot write to stdout: <error>`, and the command exits 1 for it.
//!
//! A stdout that is closed altogether (`>&-` on Unix, `EBADF`) is not an error either: Rust's
//! standard library treats such a handle as a sink that accepts and discards everything, so the
//! command runs on and its output is lost, as for a write to `/dev/null`.
//!
//! The subcommands print through this module only, never `print!` or `println!`, so that a later subcommand inherits the behavior.

use std::io::{self, Write};

/// What became of the writes so far.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Every write worked.
    Open,
    /// The reader is gone (`BrokenPipe`): later writes do nothing.
    Closed,
    /// A write failed otherwise, and was reported: later writes do nothing.
    Failed,
}

/// A command's standard output. Once a write fails, later writes are no-ops, so the command can
/// run on to its own result: [`Stdout::failed`] says whether the command must fail for it, which
/// a closed stdout does not make it.
pub(crate) struct Stdout<O: Write = io::Stdout, R: Write = io::Stderr> {
    /// The subcommand in the message, such as `dcmkit dump`.
    command: &'static str,
    out: O,
    /// Where the message for a write error goes.
    report: R,
    state: State,
}

impl Stdout {
    /// The standard output of `command`, such as `dcmkit dump`, named so in error messages.
    pub(crate) fn new(command: &'static str) -> Self {
        Self::with(command, io::stdout(), io::stderr())
    }
}

impl<O: Write, R: Write> Stdout<O, R> {
    fn with(command: &'static str, out: O, report: R) -> Self {
        Self {
            command,
            out,
            report,
            state: State::Open,
        }
    }

    /// Writes `text`, whole, and flushes it. A write error ends all output: `BrokenPipe` quietly,
    /// any other error with a message `<command>: cannot write to stdout: <error>` on stderr.
    pub(crate) fn write(&mut self, text: &str) {
        if self.state != State::Open {
            return;
        }
        match self
            .out
            .write_all(text.as_bytes())
            .and_then(|()| self.out.flush())
        {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::BrokenPipe => self.state = State::Closed,
            Err(err) => {
                self.state = State::Failed;
                // Stderr may be closed too; nothing more can be done then.
                let _ = writeln!(
                    self.report,
                    "{}: cannot write to stdout: {err}",
                    self.command
                );
            }
        }
    }

    /// Whether a write failed with an error other than a closed pipe: the command fails for it.
    pub(crate) fn failed(&self) -> bool {
        self.state == State::Failed
    }

    /// Whether the reader is gone; the command's status is then its own work's alone.
    #[cfg(test)]
    fn closed(&self) -> bool {
        self.state == State::Closed
    }
}

#[cfg(test)]
mod tests {
    use super::Stdout;
    use std::io::{self, Write};

    /// A writer whose every write fails with `kind`.
    struct Failing(io::ErrorKind);

    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(self.0, "mock"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(self.0, "mock"))
        }
    }

    /// A writer that accepts everything but fails on flush.
    struct FlushFails;

    impl Write for FlushFails {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
    }

    fn run(out: &mut impl Write) -> (bool, bool, String) {
        let mut report = Vec::new();
        let mut stdout = Stdout::with("dcmkit dump", out, &mut report);
        stdout.write("text");
        stdout.write("more");
        let (failed, closed) = (stdout.failed(), stdout.closed());
        (failed, closed, String::from_utf8(report).expect("UTF-8"))
    }

    #[test]
    fn a_write_that_works_is_written_whole() {
        let mut out = Vec::new();
        let (failed, closed, report) = run(&mut out);
        assert!(!failed && !closed);
        assert_eq!(out, b"textmore");
        assert!(report.is_empty());
    }

    #[test]
    fn a_closed_pipe_is_quiet_and_no_failure() {
        for mut out in [
            Box::new(Failing(io::ErrorKind::BrokenPipe)) as Box<dyn Write>,
            Box::new(FlushFails),
        ] {
            let (failed, closed, report) = run(&mut out);
            assert!(!failed && closed);
            assert!(report.is_empty());
        }
    }

    #[test]
    fn another_error_is_reported_once_and_fails() {
        for kind in [io::ErrorKind::StorageFull, io::ErrorKind::Other] {
            let (failed, closed, report) = run(&mut Failing(kind));
            assert!(failed && !closed);
            assert!(
                report.starts_with("dcmkit dump: cannot write to stdout: "),
                "{report}"
            );
            assert_eq!(report.lines().count(), 1);
        }
    }
}
