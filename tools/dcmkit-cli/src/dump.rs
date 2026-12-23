//! `dcmkit dump` — print the elements of a DICOM file.
//!
//! Usage: `dcmkit dump [--strict] [--raw] [--format text|json] [--lossless] [--] <file.dcm>`. A Part-10
//! file is read as such, in any supported transfer syntax; input without the Part-10 header is
//! read as a bare data set whose encoding is inferred, as DCMTK's `dcmdump` does by default.
//! Departures from the encoding rules that reading accepted, such as odd value lengths, are
//! reported on stderr as warnings; with `--strict` the first of them fails the read instead, and
//! nothing is listed.
//!
//! `--format text`, the default, prints the human-readable listing of
//! `dcmkit::object::listing`; `--format json` prints the data set as the DICOM JSON Model
//! (PS3.18 Annex F) of `dcmkit::object::json`, on one line. With `--strict`, a value the JSON
//! Model cannot carry as its VR's type fails too, and nothing is printed.
//!
//! `--lossless`, for `--format json` only, writes the values the model cannot carry at all, by
//! default `InlineBinary` under `UN` or left out, as `InlineBinary` under their own VR
//! (`Json::lossless`). Which values those are — text that does not decode or encode back in its
//! character set, a binary value field that is not a whole number of values, a PN with empty or
//! caret-only groups or spaces the `Value` form drops, a text value ending in a NUL — is listed
//! under "Values the model cannot carry" in the rustdoc of `dcmkit::object::json::Json`. That
//! departs from PS3.18 §F.2.2, which allows `InlineBinary` for OB, OD, OF, OL, OV, OW and UN
//! only, so a consumer that follows it to the letter rejects those attributes; the library's
//! `JsonDecoder` reads them back byte for byte. With `--strict`,
//! which takes precedence, those values still fail. With the text listing, `--lossless` is a
//! usage error.
//!
//! The listing shows the text of LO, LT, PN, SH, ST, UC and UT decoded under the data set's
//! Specific Character Set (PS3.5 §6.1.2.3); `--raw` shows it as stored instead, its bytes read as
//! UTF-8 with U+FFFD for what is not (`Listing::undecoded`): the form DCMTK's `dcmdump` prints
//! without `+U8`, which writes such bytes unchanged. The DICOM JSON Model is UTF-8 whatever the
//! Specific Character Set (PS3.18 §F.2, §F.2.2; RFC 8259 §8.1), so `--raw` with `--format json`
//! is a usage error.
//!
//! `--` ends the options: the argument after it is the file name, even if it starts with `-`
//! (`--format --` still takes `--` as the format, which is then unknown).
//!
//! Output goes through [`crate::out`]: a closed stdout, as in `dcmkit dump x.dcm | head`, ends
//! the output quietly.
//!
//! Exit status: 0 when the file was printed (or stdout was closed), 1 when it could not be read or encoded, 2 for a
//! usage error.

use std::ffi::OsString;
use std::process::ExitCode;

use dcmkit::object::json::Json;
use dcmkit::object::listing::Listing;
use dcmkit::parser::ReadOptions;

use crate::args;
use crate::out::Stdout;

const USAGE: &str =
    "usage: dcmkit dump [--strict] [--raw] [--format text|json] [--lossless] [--] <file.dcm>

Prints the File Meta Information and data set of a DICOM file, one line per element. The
listing is for people to read, not a stable format to parse; for that, `--format json` prints
the data set as the DICOM JSON Model (PS3.18 Annex F).

  --format text  the listing (the default)
  --format json  the data set as the DICOM JSON Model, on one line; the File Meta
                 Information is not part of it
  --strict       fail on any departure from the encoding rules (such as an odd value length)
                 instead of reporting it as a warning; with json, also on a value the model
                 cannot carry as its VR's type (such as a DS that is no number)
  --raw          show text as stored, its bytes read as UTF-8 (U+FFFD for what is not),
                 instead of decoded under the Specific Character Set (text listing only)
  --lossless     write a value the model cannot carry (see `Json::lossless` in the dcmkit-object
                 API docs for which) as InlineBinary under its own VR rather than under UN or
                 trimmed, so that it reads back byte for byte, though PS3.18 F.2.2 allows
                 InlineBinary for OB, OD, OF, OL, OV, OW and UN only; --strict takes precedence
                 and still fails on them (json only)
  -h, --help     print this help
  --             end of options: what follows is the file, even if it starts with -";

/// What `dcmkit dump` prints.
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
    /// Whether the listing shows text undecoded.
    raw: bool,
    /// Whether the JSON writes the values the model cannot carry under their own VR.
    lossless: bool,
    format: Format,
    path: OsString,
}

/// The format named `name`, or the usage error for it.
fn parse_format(name: Option<&str>) -> Result<Format, (u8, String)> {
    match name {
        Some("text") => Ok(Format::Text),
        Some("json") => Ok(Format::Json),
        Some(other) => Err((2, format!("dcmkit dump: unknown format {other}\n{USAGE}"))),
        None => Err((
            2,
            format!("dcmkit dump: --format needs text or json\n{USAGE}"),
        )),
    }
}

/// Parses the arguments after the program name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut strict = false;
    let mut raw = false;
    let mut lossless = false;
    let mut format = Format::Text;
    let mut paths = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if args::is_end_of_options(&arg) {
            paths.extend(args::operands_after(&mut args));
            break;
        }
        match arg.to_str() {
            Some("--strict") => strict = true,
            Some("--raw") => raw = true,
            Some("--lossless") => lossless = true,
            Some("--format") => {
                let name = args.next();
                format = parse_format(name.as_ref().map(|name| name.to_str().unwrap_or("")))?;
            }
            Some(option) if option.starts_with("--format=") => {
                format = parse_format(option.strip_prefix("--format="))?;
            }
            Some("-h" | "--help") => return Err((0, USAGE.to_owned())),
            Some(option) if option.starts_with('-') && option.len() > 1 => {
                return Err((2, format!("dcmkit dump: unknown option {option}\n{USAGE}")));
            }
            _ => paths.push(arg),
        }
    }
    let mut paths = paths.into_iter();
    let path = paths.next().ok_or_else(|| (2, USAGE.to_owned()))?;
    if paths.next().is_some() {
        return Err((2, format!("dcmkit dump: more than one file given\n{USAGE}")));
    }
    if raw && format == Format::Json {
        return Err((
            2,
            format!("dcmkit dump: --raw applies to the text listing only\n{USAGE}"),
        ));
    }
    // After the `--raw` check: with json, `--raw --lossless` is at fault for `--raw`.
    if lossless && format != Format::Json {
        return Err((
            2,
            format!("dcmkit dump: --lossless applies to --format json only\n{USAGE}"),
        ));
    }
    Ok(Args {
        strict,
        raw,
        lossless,
        format,
        path,
    })
}

/// The exit status of a command that did its work: 1 only if `stdout` failed other than closed.
fn exit_status(stdout: &Stdout) -> ExitCode {
    if stdout.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit dump");
            stdout.write(&format!("{message}\n"));
            return exit_status(&stdout);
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
                "dcmkit dump: cannot read {}: {err}",
                args.path.to_string_lossy()
            );
            return ExitCode::FAILURE;
        }
    };

    let options = ReadOptions::new()
        .with_allow_raw(true)
        .with_strict(args.strict);
    match dcmkit::parser::read_file_with(&bytes, options) {
        Ok(file) => {
            // On stderr, so the listing itself stays comparable with DCMTK's.
            for warning in &file.warnings {
                eprintln!("dcmkit dump: warning: {warning}");
            }
            // Rendered whole first, so stdout gets it in one write rather than line by line, and
            // nothing at all when strict encoding fails.
            let output = match args.format {
                Format::Text if args.raw => Listing::file(&file).undecoded().to_string(),
                Format::Text => Listing::file(&file).to_string(),
                Format::Json => {
                    let json = Json::dataset(&file.dataset);
                    let json = if args.strict { json.strict() } else { json };
                    // Strict takes precedence: the values lossless would write still fail.
                    let json = if args.lossless { json.lossless() } else { json };
                    match json.to_json() {
                        Ok(text) => text + "\n",
                        Err(err) => {
                            eprintln!("dcmkit dump: cannot encode as DICOM JSON: {err}");
                            return ExitCode::FAILURE;
                        }
                    }
                }
            };
            let mut stdout = Stdout::new("dcmkit dump");
            stdout.write(&output);
            exit_status(&stdout)
        }
        Err(err) => {
            eprintln!("dcmkit dump: {err}");
            ExitCode::FAILURE
        }
    }
}
