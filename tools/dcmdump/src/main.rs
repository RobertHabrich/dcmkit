//! `dcmdump` — print the elements of a DICOM file.
//!
//! Usage: `dcmdump [--strict] <file.dcm>`. A Part-10 file is read as such, in any supported
//! transfer syntax; input without the Part-10 header is read as a bare data set whose encoding is
//! inferred, as DCMTK's `dcmdump` does by default. Departures from the encoding rules that reading
//! accepted, such as odd value lengths, are reported on stderr as warnings; with `--strict` the
//! first of them fails the read instead, and nothing is listed.
//!
//! Exit status: 0 when the file was listed, 1 when it could not be read, 2 for a usage error.

use std::ffi::OsString;
use std::process::ExitCode;

use dicom_object::listing::Listing;
use dicom_parser::ReadOptions;

const USAGE: &str = "usage: dcmdump [--strict] <file.dcm>

Prints the File Meta Information and data set of a DICOM file, one line per element. The
listing is for people to read, not a stable format to parse; a stable machine-readable format
is planned as `--format json` (#115).

  --strict    fail on any departure from the encoding rules (such as an odd value length)
              instead of reporting it as a warning
  -h, --help  print this help";

/// What the command line asks for.
struct Args {
    strict: bool,
    path: OsString,
}

/// Parses the arguments after the program name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut strict = false;
    let mut path = None;
    for arg in args {
        match arg.to_str() {
            Some("--strict") => strict = true,
            Some("-h" | "--help") => return Err((0, USAGE.to_owned())),
            Some(option) if option.starts_with('-') && option.len() > 1 => {
                return Err((2, format!("dcmdump: unknown option {option}\n{USAGE}")));
            }
            _ if path.is_some() => {
                return Err((2, format!("dcmdump: more than one file given\n{USAGE}")));
            }
            _ => path = Some(arg),
        }
    }
    let path = path.ok_or_else(|| (2, USAGE.to_owned()))?;
    Ok(Args { strict, path })
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err((0, message)) => {
            println!("{message}");
            return ExitCode::SUCCESS;
        }
        Err((status, message)) => {
            eprintln!("{message}");
            return ExitCode::from(status);
        }
    };

    let bytes = match std::fs::read(&args.path) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!(
                "dcmdump: cannot read {}: {err}",
                args.path.to_string_lossy()
            );
            return ExitCode::FAILURE;
        }
    };

    let options = ReadOptions::new()
        .with_allow_raw(true)
        .with_strict(args.strict);
    match dicom_parser::read_file_with(&bytes, options) {
        Ok(file) => {
            // On stderr, so the listing itself stays comparable with DCMTK's.
            for warning in &file.warnings {
                eprintln!("dcmdump: warning: {warning}");
            }
            // Rendered whole first, so stdout gets it in one write rather than line by line.
            let listing = Listing::file(&file).to_string();
            print!("{listing}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("dcmdump: {err}");
            ExitCode::FAILURE
        }
    }
}
