//! `dcmkit validate` — validate DICOM files against the IOD of their SOP Class.
//!
//! Usage: `dcmkit validate [--format text|json] [--max-findings N] [--private-dictionary FILE]...
//! [--no-in-band-private-dictionary] [--header-only] [--] <file>...`. Each file is read as
//! `dcmkit dump` reads it: a Part-10 file as such, input without the Part-10 header as a bare
//! data set whose encoding is inferred, leniently, with the departures from the encoding rules
//! that reading accepted reported on stderr as warnings, each after the file's path. The file is
//! then validated by `dcmkit_validate::validate_file_with`: its data set against the IOD its SOP
//! Class UID (0008,0016) names (PS3.3 Annex A), or, when the data set has none, as a DICOMDIR
//! has none, the Media Storage SOP Class UID (0002,0002) of its
//! File Meta Information (PS3.10 §7.1), the two reported (`V0004`) when they differ: the presence
//! of attributes by type (PS3.5 §7.4), the VR and VM of each data element (PS3.5 §6.2, §6.4), the
//! format of each value (PS3.5 §6.2), and the Enumerated Values and Defined Terms of the IOD's
//! modules (PS3.5 §6.3; PS3.3 Annex C). The elements of the File Meta Information are checked
//! too, by their types in PS3.10 Table 7.1-1, their VRs and VMs and the formats of their values,
//! and its File Meta Information Version (0002,0001) against PS3.10 §7.1 (`V0005`); a file
//! without Part-10 header is reported (`V0006`), and so are a File Meta Information read in
//! Implicit VR Little Endian (`V0007`) and a File Meta Information Group Length (0002,0000) the
//! group does not end at (`V0008`), as the read warnings say.
//!
//! `--format text`, the default, prints for each file a line with its path and the IOD, one line
//! per finding (`Finding`'s `Display`, with `meta` before the path of a finding in the File Meta
//! Information), and a line counting the findings by severity, the files
//! separated by a blank line. It is for people to read, not a stable format to parse; for that,
//! `--format json` prints one JSON array (RFC 8259) on one line, an object per file in the order
//! given: `{"file":…,"report":…}`, the report as `Report::to_json` writes it, or
//! `{"file":…,"error":…}` for a file that could not be read. A path that is not Unicode is
//! written with U+FFFD for what is not.
//!
//! `--max-findings N`, a positive integer, bounds the findings of each file's report
//! (`ValidateOptions::with_max_findings`, 10 000 by default); a report cut short ends with a
//! `V0003` warning.
//!
//! `--private-dictionary FILE` reads a private dictionary in DCMTK's dictionary format (`.dic`,
//! `dcmkit_dictionary::DicPrivateDictionary`), with which the VR and VM of the private data
//! elements it describes are checked as those of standard ones are
//! (`ValidateOptions::with_private_dictionary`; PS3.5 §7.8.1), a mismatch reported as a `V0209`
//! warning: such a dictionary is no part of the standard. It may be given more than once:
//! the files are read in the order given into one dictionary, an entry of a later file replacing
//! that of an earlier one for the same element. A dictionary that cannot be read, or holds a line
//! in error, is reported with its path (and the line) before any file is validated, with exit
//! status 2.
//!
//! A file may describe its own private data elements, in the Private Data Element
//! Characteristics Sequence (0008,0300) of its SOP Common Module (PS3.3 §C.12.1.1.7); their VR
//! and VM are then checked against it (`ValidateOptions::in_band_private_dictionary`, on by
//! default), an entry of the `--private-dictionary` files winning over the file's own for the
//! same element, and a definition the standard does not allow is reported (`V0206`) and not used
//! (a Private Data Element Number of Items (0008,030B) in a definition of a VR other than SQ is
//! reported as `V0108`, a Type 1C attribute present where its condition does not hold).
//! The number of items of a private sequence is checked against its definition there (`V0207`).
//! `--no-in-band-private-dictionary` turns this off.
//!
//! `--header-only` reads each file up to Pixel Data (7FE0,0010), its header, as
//! `ReadOptions::with_stop_before(tags::PIXEL_DATA)` reads it, and validates the header without
//! judging Pixel Data (`ValidateOptions::with_stopped_before`): a top-level attribute at or
//! after Pixel Data is unread, so not reported absent, and a condition that tests one is not
//! known (`V0104`, `V0105`, for information), where the Image Pixel Module would otherwise make
//! the absent Pixel Data an error (PS3.3 Table C.7-11a).
//!
//! A file that cannot be read is reported, on stderr as `<path>: error: <message>` with the text
//! format and as its `error` entry with JSON, and the remaining files are validated still.
//!
//! `--` ends the options: the arguments after it are file names, even if they start with `-`.
//!
//! Output goes through [`crate::out`]. When stdout is closed, as in `dcmkit validate x.dcm |
//! head`, nothing more is printed, but the remaining files are still read and validated, and the
//! exit status is the one the files give.
//!
//! Exit status: 0 when every file was read and no finding is an error (warnings and info do not
//! count), 1 when a finding of a file is an error or a file could not be read, 2 for a usage
//! error or a private dictionary that cannot be read.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::process::ExitCode;

use dcmkit_dictionary::{DicPrivateDictionary, tags};
use dcmkit_parser::ReadOptions;
use dcmkit_validate::{Report, Severity, ValidateOptions};

use crate::args;
use crate::out::Stdout;

const USAGE: &str = "usage: dcmkit validate [--format text|json] [--max-findings N]
                      [--private-dictionary FILE]... [--no-in-band-private-dictionary]
                      [--header-only] [--] <file>...

Validates each DICOM file against the IOD its SOP Class UID names (PS3.3 Annex A), that of the
File Meta Information when the data set has none, as a DICOMDIR has none, and prints what it
finds; the File Meta Information is checked too: the presence, VRs, VMs and values of its
elements, its version (V0005), a file without Part-10 header (V0006), a File Meta Information
not in Explicit VR Little Endian (V0007), and a Group Length (0002,0000) the group does not end
at (V0008).
Files are read as `dcmkit dump` reads them, a bare data set without the Part-10
header included; departures from the encoding rules that reading accepts are warnings on stderr.
The text output is for people to read, not a stable format to parse; for that, `--format json`
prints one JSON array of an object per file.

  --format text      per file, its path and IOD, one line per finding (`meta` before the
                     path of one in the File Meta Information), and the number of
                     findings by severity (the default)
  --format json      one JSON array on one line, an object per file in the order given:
                     {\"file\":…,\"report\":…} or, for a file that could not be read,
                     {\"file\":…,\"error\":…}
  --max-findings N   report at most N findings per file, N a positive integer (10000 by
                     default); a report cut short ends with a V0003 warning
  --private-dictionary FILE
                     check the VR and VM of the private data elements FILE describes, a
                     private dictionary in DCMTK's dictionary format (.dic), a mismatch a
                     V0209 warning; repeatable, the files read in the order given, an entry
                     of a later one winning
  --no-in-band-private-dictionary
                     do not read the description a file gives of its private data
                     elements, its Private Data Element Characteristics Sequence
                     (0008,0300); by default their VR and VM are checked against it, an
                     entry of --private-dictionary winning, its definitions that the
                     standard does not allow are reported as V0206 (a Number of Items
                     (0008,030B) in a definition of a VR other than SQ as V0108), and the
                     number of items of a private sequence is checked against it as V0207
  --header-only      read each file up to Pixel Data (7FE0,0010) only, and validate that
                     header without judging Pixel Data: an attribute at or after it is not
                     reported absent, and a condition on one is not known (V0104, V0105)
  -h, --help         print this help
  --                 end of options: what follows are file names, even if they start with -

Exit status: 0 when every file was read and no finding is an error, 1 when a finding is an
error or a file could not be read, 2 for a usage error or a private dictionary that cannot be
read.";

/// What `dcmkit validate` prints.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    /// For people to read.
    Text,
    /// One JSON array, an object per file.
    Json,
}

/// What the command line asks for.
struct Args {
    format: Format,
    /// The options but the private dictionary, which is read after the arguments.
    options: ValidateOptions<'static>,
    /// The private dictionaries to read, in the order given.
    private_dictionaries: Vec<OsString>,
    /// How each file is read: up to Pixel Data with `--header-only`.
    read: ReadOptions,
    paths: Vec<OsString>,
}

/// The option naming a private dictionary.
const PRIVATE_DICTIONARY: &str = "--private-dictionary";

/// The path `--private-dictionary` names, given as the next argument (any path, Unicode or not)
/// or after `=` in this one; empty when it is missing. `None` when `option` is not
/// `--private-dictionary`.
fn private_dictionary_path(
    option: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Option<OsString> {
    if option == PRIVATE_DICTIONARY {
        return Some(args.next().unwrap_or_default());
    }
    let rest = option.strip_prefix(PRIVATE_DICTIONARY)?.strip_prefix('=')?;
    Some(rest.into())
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit validate: {message}\n{USAGE}"))
}

/// The value of option `name`, given as the next argument (`--format X`) or after `=` in this
/// one (`--format=X`); empty when it is missing or not Unicode. `None` when `option` is not
/// `name`.
fn option_value(
    option: &str,
    name: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Option<String> {
    if option == name {
        let value = args.next().and_then(|value| value.into_string().ok());
        return Some(value.unwrap_or_default());
    }
    option
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='))
        .map(str::to_owned)
}

/// The format named `name`, or the usage error for it.
fn parse_format(name: &str) -> Result<Format, (u8, String)> {
    match name {
        "text" => Ok(Format::Text),
        "json" => Ok(Format::Json),
        "" => Err(usage_error("--format needs text or json")),
        other => Err(usage_error(&format!("unknown format {other}"))),
    }
}

/// The bound `value` gives, a positive integer, or the usage error for it.
fn parse_max_findings(value: &str) -> Result<usize, (u8, String)> {
    match value.parse::<usize>() {
        Ok(max) if max > 0 => Ok(max),
        _ if value.is_empty() => Err(usage_error("--max-findings needs a positive integer")),
        _ => Err(usage_error(&format!(
            "--max-findings needs a positive integer, not {value:?}"
        ))),
    }
}

/// Parses the arguments after the command name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut format = Format::Text;
    let mut options = ValidateOptions::new();
    let mut private_dictionaries = Vec::new();
    let mut read = ReadOptions::new().with_allow_raw(true);
    let mut paths = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if args::is_end_of_options(&arg) {
            paths.extend(args::operands_after(&mut args));
            break;
        }
        let Some(option) = arg
            .to_str()
            .filter(|arg| arg.starts_with('-') && arg.len() > 1)
        else {
            paths.push(arg);
            continue;
        };
        if matches!(option, "-h" | "--help") {
            return Err((0, USAGE.to_owned()));
        } else if let Some(name) = option_value(option, "--format", &mut args) {
            format = parse_format(&name)?;
        } else if let Some(value) = option_value(option, "--max-findings", &mut args) {
            options = options.with_max_findings(parse_max_findings(&value)?);
        } else if option == "--no-in-band-private-dictionary" {
            options = options.with_in_band_private_dictionary(false);
        } else if option == "--header-only" {
            read = read.with_stop_before(tags::PIXEL_DATA);
            options = options.with_stopped_before(tags::PIXEL_DATA);
        } else if let Some(path) = private_dictionary_path(option, &mut args) {
            if path.is_empty() {
                return Err(usage_error(&format!("{PRIVATE_DICTIONARY} needs a file")));
            }
            private_dictionaries.push(path);
        } else {
            return Err(usage_error(&format!("unknown option {option}")));
        }
    }
    if paths.is_empty() {
        return Err(usage_error("no file given"));
    }
    Ok(Args {
        format,
        options,
        private_dictionaries,
        read,
        paths,
    })
}

/// Reads the private dictionaries at `paths`, in DCMTK's dictionary format, into one, an entry of
/// a later file replacing that of an earlier one for the same element; `None` when `paths` is
/// empty. `Err` names the file that could not be read or the line in error.
fn load_private_dictionaries(paths: &[OsString]) -> Result<Option<DicPrivateDictionary>, String> {
    if paths.is_empty() {
        return Ok(None);
    }
    let mut dictionary = DicPrivateDictionary::new();
    for path in paths {
        let shown = path.to_string_lossy();
        let bytes = std::fs::read(path)
            .map_err(|err| format!("private dictionary {shown}: cannot read: {err}"))?;
        let text = String::from_utf8(bytes).map_err(|err| {
            // The lines up to the first byte that is not UTF-8, that one's included.
            let valid = err.as_bytes().get(..err.utf8_error().valid_up_to());
            let line = valid.map_or(1, |valid| valid.split(|&b| b == b'\n').count());
            format!("private dictionary {shown}: line {line}: not UTF-8 text")
        })?;
        dictionary
            .extend_from_str(&text)
            .map_err(|err| format!("private dictionary {shown}: {err}"))?;
    }
    Ok(Some(dictionary))
}

/// Reads the file at `path` with `read`, as `dcmkit dump` does but up to Pixel Data where `read`
/// stops there, and validates its data set with `options`, its IOD found by the File Meta
/// Information's Media Storage SOP Class UID (0002,0002) where the data set has no SOP Class
/// UID; the read warnings go to stderr, after `shown`, the path as printed. `Err` is why the
/// file could not be read.
fn read_and_validate(
    path: &OsString,
    shown: &str,
    read: ReadOptions,
    options: ValidateOptions<'_>,
) -> Result<Report, String> {
    let bytes = std::fs::read(path).map_err(|err| format!("cannot read: {err}"))?;
    let file = dcmkit_parser::read_file_with(&bytes, read).map_err(|err| err.to_string())?;
    for warning in &file.warnings {
        eprintln!("{shown}: warning: {warning}");
    }
    Ok(dcmkit_validate::validate_file_with(&file, &options))
}

/// `count` and `noun`, in the plural unless `count` is 1.
fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{count} {noun}s")
    }
}

/// Appends `report` of the file `shown` for people to read: a line with the path and the IOD,
/// a line per finding, and the number of findings by severity.
fn write_text(out: &mut String, shown: &str, report: &Report) {
    // Writing to a `String` cannot fail.
    let _ = match report.iod {
        Some(iod) => writeln!(out, "{shown}: {} (PS3.3 §{})", iod.name, iod.section),
        None => writeln!(out, "{shown}: no IOD to validate against"),
    };
    for finding in &report.findings {
        let _ = writeln!(out, "  {finding}");
    }
    let of = |severity| {
        report
            .findings
            .iter()
            .filter(|finding| finding.severity == severity)
            .count()
    };
    let _ = writeln!(
        out,
        "{}, {}, {} info",
        counted(of(Severity::Error), "error"),
        counted(of(Severity::Warning), "warning"),
        of(Severity::Info)
    );
}

/// Appends `value` to `out` as a JSON string (RFC 8259 §7): quoted, with `"`, `\` and the control
/// characters escaped, everything else as it is, in UTF-8.
fn json_string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\u{20}' => {
                // Writing to a `String` cannot fail.
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit validate");
            stdout.write(&format!("{message}\n"));
            return if stdout.failed() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
        Err((status, message)) => {
            eprintln!("{message}");
            return ExitCode::from(status);
        }
    };
    let dictionary = match load_private_dictionaries(&args.private_dictionaries) {
        Ok(dictionary) => dictionary,
        Err(message) => {
            eprintln!("dcmkit validate: {message}");
            return ExitCode::from(2);
        }
    };
    let options = match &dictionary {
        Some(dictionary) => args.options.with_private_dictionary(dictionary),
        None => args.options,
    };

    let mut stdout = Stdout::new("dcmkit validate");
    let mut failed = false;
    // Whether a report was printed as text, which the next one is separated from.
    let mut printed = false;
    // The JSON array is written as the files are done, an entry at a time, so that memory holds
    // one report at most.
    if args.format == Format::Json {
        stdout.write("[");
    }
    for (index, path) in args.paths.iter().enumerate() {
        let shown = path.to_string_lossy();
        let result = read_and_validate(path, &shown, args.read, options);
        failed |= match &result {
            Ok(report) => report.has_errors(),
            Err(_) => true,
        };
        match args.format {
            Format::Text => match result {
                Ok(report) => {
                    let mut text = String::new();
                    if printed {
                        text.push('\n');
                    }
                    write_text(&mut text, &shown, &report);
                    printed = true;
                    // One write per file, so that stdout gets it whole.
                    stdout.write(&text);
                }
                Err(message) => eprintln!("{shown}: error: {message}"),
            },
            Format::Json => {
                let mut json = String::new();
                if index > 0 {
                    json.push(',');
                }
                json.push_str("{\"file\":");
                json_string(&mut json, &shown);
                match result {
                    Ok(report) => {
                        json.push_str(",\"report\":");
                        json.push_str(&report.to_json());
                    }
                    Err(message) => {
                        json.push_str(",\"error\":");
                        json_string(&mut json, &message);
                    }
                }
                json.push('}');
                // One write per entry, so that stdout gets it whole.
                stdout.write(&json);
            }
        }
    }
    if args.format == Format::Json {
        stdout.write("]\n");
    }
    // A closed stdout does not change the status: the files were validated all the same.
    if failed || stdout.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::{counted, json_string};

    #[test]
    fn strings_are_escaped_as_json() {
        let value = "C:\\a \"b\"\n\r\t\u{1}\u{1f}\u{7f}é\u{fffd}/";
        let mut out = String::new();
        json_string(&mut out, value);
        assert_eq!(
            out,
            "\"C:\\\\a \\\"b\\\"\\n\\r\\t\\u0001\\u001f\u{7f}é\u{fffd}/\""
        );
        let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(parsed.as_str(), Some(value));
    }

    #[test]
    fn counts_are_singular_for_one() {
        assert_eq!(counted(0, "error"), "0 errors");
        assert_eq!(counted(1, "error"), "1 error");
        assert_eq!(counted(2, "warning"), "2 warnings");
    }
}
