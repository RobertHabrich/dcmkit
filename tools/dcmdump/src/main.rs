//! `dcmdump` — print the elements of a DICOM file.
//!
//! Usage: `dcmdump [--strict] [--format text|json] <file.dcm>`. A Part-10 file is read as such,
//! in any supported transfer syntax; input without the Part-10 header is read as a bare data set
//! whose encoding is inferred, as DCMTK's `dcmdump` does by default. Departures from the encoding
//! rules that reading accepted, such as odd value lengths, are reported on stderr as warnings;
//! with `--strict` the first of them fails the read instead, and nothing is listed.
//!
//! `--format text`, the default, prints the human-readable listing of
//! `dicom_object::listing`; `--format json` prints the data set as the DICOM JSON Model
//! (PS3.18 Annex F) of `dicom_object::json`, on one line. With `--strict`, a value the JSON
//! Model cannot carry as its VR's type fails too, and nothing is printed.
//!
//! Exit status: 0 when the file was printed, 1 when it could not be read or encoded, 2 for a
//! usage error.

use std::ffi::OsString;
use std::process::ExitCode;

use dicom_object::json::Json;
use dicom_object::listing::Listing;
use dicom_parser::ReadOptions;

const USAGE: &str = "usage: dcmdump [--strict] [--format text|json] <file.dcm>

Prints the File Meta Information and data set of a DICOM file, one line per element. The
listing is for people to read, not a stable format to parse; for that, `--format json` prints
the data set as the DICOM JSON Model (PS3.18 Annex F).

  --format text  the listing (the default)
  --format json  the data set as the DICOM JSON Model, on one line; the File Meta
                 Information is not part of it
  --strict       fail on any departure from the encoding rules (such as an odd value length)
                 instead of reporting it as a warning; with json, also on a value the model
                 cannot carry as its VR's type (such as a DS that is no number)
  -h, --help     print this help";

/// What dcmdump prints.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    /// The human-readable listing.
    Text,
    /// The DICOM JSON Model of the data set.
    Json,
}

/// What the command line asks for.
struct Args {
    strict: bool,
    format: Format,
    path: OsString,
}

/// The format named `name`, or the usage error for it.
fn parse_format(name: Option<&str>) -> Result<Format, (u8, String)> {
    match name {
        Some("text") => Ok(Format::Text),
        Some("json") => Ok(Format::Json),
        Some(other) => Err((2, format!("dcmdump: unknown format {other}\n{USAGE}"))),
        None => Err((2, format!("dcmdump: --format needs text or json\n{USAGE}"))),
    }
}

/// Parses the arguments after the program name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut strict = false;
    let mut format = Format::Text;
    let mut path = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--strict") => strict = true,
            Some("--format") => {
                let name = args.next();
                format = parse_format(name.as_ref().map(|name| name.to_str().unwrap_or("")))?;
            }
            Some(option) if option.starts_with("--format=") => {
                format = parse_format(option.strip_prefix("--format="))?;
            }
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
    Ok(Args {
        strict,
        format,
        path,
    })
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
            // Rendered whole first, so stdout gets it in one write rather than line by line, and
            // nothing at all when strict encoding fails.
            let output = match args.format {
                Format::Text => Listing::file(&file).to_string(),
                Format::Json => {
                    let json = Json::dataset(&file.dataset);
                    let json = if args.strict { json.strict() } else { json };
                    match json.to_json() {
                        Ok(text) => text + "\n",
                        Err(err) => {
                            eprintln!("dcmdump: cannot encode as DICOM JSON: {err}");
                            return ExitCode::FAILURE;
                        }
                    }
                }
            };
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("dcmdump: {err}");
            ExitCode::FAILURE
        }
    }
}
