//! Argument parsing shared by the subcommands.
//!
//! `--` ends the options (POSIX Utility Syntax Guidelines 10): every argument after it is an
//! operand, a file name, even one that starts with `-`. It is the terminator only where an
//! option is expected: as the value of an option that takes one, as in `--format --`, it is that
//! value, which the subcommand's parsing consumes before this module sees it. A lone `-` is an
//! operand, as before.

use std::ffi::OsString;

/// The marker that ends the options.
pub(crate) const END_OF_OPTIONS: &str = "--";

/// Whether `arg` is the end-of-options marker.
pub(crate) fn is_end_of_options(arg: &OsString) -> bool {
    arg == END_OF_OPTIONS
}

/// The operands the options leave out of `args`, the arguments after the `--` that was just
/// read: all of them, as they are.
pub(crate) fn operands_after(args: impl Iterator<Item = OsString>) -> Vec<OsString> {
    args.collect()
}

#[cfg(test)]
mod tests {
    use super::{is_end_of_options, operands_after};
    use std::ffi::OsString;

    #[test]
    fn only_a_bare_double_dash_ends_the_options() {
        assert!(is_end_of_options(&OsString::from("--")));
        for other in ["-", "---", "--x", "-- ", "-x"] {
            assert!(!is_end_of_options(&OsString::from(other)), "{other}");
        }
    }

    #[test]
    fn operands_are_kept_as_they_are() {
        let rest = ["--", "-x", "--help", "-"].map(OsString::from);
        assert_eq!(operands_after(rest.clone().into_iter()), rest.to_vec());
    }
}
