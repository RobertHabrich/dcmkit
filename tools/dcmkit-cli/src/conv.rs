//! `dcmkit conv` — convert a DICOM file to another uncompressed transfer syntax, or a supported
//! private one.
//!
//! Usage: `dcmkit conv [--raw] [--ts <name|uid>] [--sequence-length defined|undefined|keep]
//! [--deflate-level 0-9] <in> <out>`. The input is read as a Part-10 file, or with `--raw` also as
//! a bare data set whose encoding is inferred; it is written to `<out>` as a Part-10 file with a File Meta Information
//! group (PS3.10 §7.1) in the transfer syntax `--ts` names, one of the uncompressed ones (PS3.5
//! §10, Annex A.1–A.3, A.5) by keyword or UID, or a supported private one by UID, which has no
//! keyword (GE's 1.2.840.113619.5.2: Implicit VR Little Endian with big-endian Pixel Data), or in
//! its own when `--ts` is absent. The conversion is
//! `dcmkit_parser::transcode`: values do not change, and the writer stamps this library's
//! implementation identity and a zero File Preamble on the new encoding.
//!
//! `--sequence-length` chooses the length form of sequences and items (PS3.5 §7.5): `defined`,
//! the default, or `undefined` for all of them, or `keep` for the form each was read with.
//! `--deflate-level` chooses how hard a Deflated Explicit VR Little Endian data set is compressed
//! (PS3.5 Annex A.5), from 0 to 9, 6 by default; it is accepted with any target and changes only
//! deflated output.
//!
//! Exit status: 0 when the file was written, 1 when it could not be read, converted, or written,
//! 2 for a usage error. Nothing is written when reading or converting fails.

use std::ffi::OsString;
use std::process::ExitCode;

use dcmkit_encoding::{DeflateLevel, EncodeOptions, ReadLengths, SequenceLength, TransferSyntax};
use dcmkit_parser::{ParseError, ReadOptions, TranscodeError, WriteOptions};

const USAGE: &str =
    "usage: dcmkit conv [--raw] [--ts <name|uid>] [--sequence-length defined|undefined|keep]
                   [--deflate-level 0-9] <in> <out>

Converts a DICOM file to another uncompressed transfer syntax, or a supported private one, and
writes it as a Part-10 file with a File Meta Information group. Values do not change; the new file declares this library as
its implementation and has a zero File Preamble.

  --ts <name|uid>     the transfer syntax to write, by UID or keyword (any case):
                        ImplicitVRLittleEndian, ExplicitVRLittleEndian,
                        ExplicitVRBigEndian, DeflatedExplicitVRLittleEndian;
                      a supported private one by UID only: 1.2.840.113619.5.2, GE's
                        (Implicit VR Little Endian, big-endian Pixel Data);
                      the input's own when absent
  --sequence-length defined
                      sequences and items with defined lengths (the default)
  --sequence-length undefined
                      sequences and items with undefined lengths and delimiters
  --sequence-length keep
                      each sequence and item in the form it was read with
  --deflate-level 0-9 how hard a deflated data set is compressed: 0 not at all, 9 the
                      most; 6 by default. Changes only DeflatedExplicitVRLittleEndian output
  --raw               also accept a bare data set without the Part-10 header, its encoding
                      inferred from its first elements
  -h, --help          print this help";

/// What the command line asks for.
#[derive(Debug)]
struct Args {
    raw: bool,
    to: Option<TransferSyntax>,
    encoding: EncodeOptions,
    deflate_level: DeflateLevel,
    input: OsString,
    output: OsString,
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit conv: {message}\n{USAGE}"))
}

/// The value of option `name`, given as the next argument (`--ts X`) or after `=` in this one
/// (`--ts=X`); empty when it is missing or not Unicode. `None` when `option` is not `name`.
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

/// The transfer syntax `name` names, by UID or by its keyword in the UID registry (PS3.6
/// Table A-1), ignoring case; or the usage error for it. Besides the uncompressed ones it accepts,
/// by UID only, a private one the library supports (`TransferSyntax::from_uid`).
fn parse_transfer_syntax(name: &str) -> Result<TransferSyntax, (u8, String)> {
    if name.is_empty() {
        return Err(usage_error("--ts needs a transfer syntax keyword or UID"));
    }
    let entry = dcmkit_dictionary::transfer_syntaxes()
        .find(|entry| entry.value == name || entry.keyword.eq_ignore_ascii_case(name));
    let Some(entry) = entry else {
        // Not in the registry: a private syntax has its UID and no keyword.
        return TransferSyntax::from_uid(name)
            .filter(|syntax| !syntax.is_encapsulated())
            .ok_or_else(|| usage_error(&format!("unknown transfer syntax {name}")));
    };
    match TransferSyntax::from_uid(entry.value) {
        Some(syntax) if !syntax.is_encapsulated() => Ok(syntax),
        _ => Err(usage_error(&format!(
            "cannot write {} ({}): dcmkit conv writes the uncompressed transfer syntaxes only",
            entry.keyword, entry.value
        ))),
    }
}

/// The encoding `name` names for `--sequence-length`, or the usage error for it.
fn parse_sequence_length(name: &str) -> Result<EncodeOptions, (u8, String)> {
    let all = |form| EncodeOptions::new().with_sequence_length(form);
    match name {
        "defined" => Ok(all(SequenceLength::Defined)),
        "undefined" => Ok(all(SequenceLength::Undefined)),
        // Sequences built rather than read have no form to keep: they take the default.
        "keep" => Ok(EncodeOptions::new().with_read_lengths(ReadLengths::Keep)),
        "" => Err(usage_error(
            "--sequence-length needs defined, undefined or keep",
        )),
        other => Err(usage_error(&format!(
            "unknown sequence length form {other}"
        ))),
    }
}

/// The level `level` names for `--deflate-level`, or the usage error for it.
fn parse_deflate_level(level: &str) -> Result<DeflateLevel, (u8, String)> {
    if level.is_empty() {
        return Err(usage_error("--deflate-level needs a level from 0 to 9"));
    }
    level
        .parse()
        .ok()
        .and_then(DeflateLevel::new)
        .ok_or_else(|| usage_error(&format!("deflate level {level} is not one of 0 to 9")))
}

/// Parses the arguments after the program name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut raw = false;
    let mut to = None;
    let mut encoding = EncodeOptions::new();
    let mut deflate_level = DeflateLevel::default();
    let mut paths = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let Some(option) = arg
            .to_str()
            .filter(|arg| arg.starts_with('-') && arg.len() > 1)
        else {
            paths.push(arg);
            continue;
        };
        if option == "--raw" {
            raw = true;
        } else if option == "-h" || option == "--help" {
            return Err((0, USAGE.to_owned()));
        } else if let Some(value) = option_value(option, "--ts", &mut args) {
            to = Some(parse_transfer_syntax(&value)?);
        } else if let Some(value) = option_value(option, "--sequence-length", &mut args) {
            encoding = parse_sequence_length(&value)?;
        } else if let Some(value) = option_value(option, "--deflate-level", &mut args) {
            deflate_level = parse_deflate_level(&value)?;
        } else {
            return Err(usage_error(&format!("unknown option {option}")));
        }
    }
    let mut paths = paths.into_iter();
    match (paths.next(), paths.next(), paths.next()) {
        (Some(input), Some(output), None) => Ok(Args {
            raw,
            to,
            encoding,
            deflate_level,
            input,
            output,
        }),
        (_, _, Some(_)) => Err(usage_error("more than two files given")),
        _ => Err((2, USAGE.to_owned())),
    }
}

/// Reads, converts and writes as `args` say; `Err` is the message for a failure.
fn run(args: &Args) -> Result<(), String> {
    let input = args.input.to_string_lossy();
    let bytes = std::fs::read(&args.input)
        .map_err(|err| format!("dcmkit conv: cannot read {input}: {err}"))?;

    let file = dcmkit_parser::read_file_with(&bytes, ReadOptions::new().with_allow_raw(args.raw))
        .map_err(|err| match err {
        ParseError::Truncated { .. } | ParseError::MissingMagic { .. } if !args.raw => {
            format!("dcmkit conv: {input}: {err}; to read a bare data set, use --raw")
        }
        err => format!("dcmkit conv: {input}: {err}"),
    })?;
    for warning in &file.warnings {
        eprintln!("dcmkit conv: warning: {warning}");
    }

    let to = args
        .to
        .or_else(|| file.meta.transfer_syntax())
        .ok_or_else(|| {
            format!(
                "dcmkit conv: {input}: {}",
                TranscodeError::NoSourceTransferSyntax
            )
        })?;
    let options = WriteOptions::new()
        .with_encoding(args.encoding)
        .with_deflate_level(args.deflate_level);
    let converted = dcmkit_parser::transcode(&file, to, options)
        .map_err(|err| format!("dcmkit conv: cannot convert {input}: {err}"))?;

    // Only now, so that a failure above leaves no partial output behind.
    std::fs::write(&args.output, converted).map_err(|err| {
        format!(
            "dcmkit conv: cannot write {}: {err}",
            args.output.to_string_lossy()
        )
    })
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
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
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, parse_args};
    use dcmkit_dictionary::uids;
    use dcmkit_encoding::{
        DeflateLevel, EncodeOptions, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA,
        ReadLengths, SequenceLength, TransferSyntax,
    };
    use std::ffi::OsString;

    fn parse(args: &[&str]) -> Result<Args, (u8, String)> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn transfer_syntaxes_by_keyword_in_any_case_or_by_uid() {
        // Covers: REQ-TOOL-0003
        for (name, expected) in [
            (
                "ImplicitVRLittleEndian",
                TransferSyntax::ImplicitVrLittleEndian,
            ),
            (
                "explicitvrlittleendian",
                TransferSyntax::ExplicitVrLittleEndian,
            ),
            ("EXPLICITVRBIGENDIAN", TransferSyntax::ExplicitVrBigEndian),
            (
                "DeflatedExplicitVRLittleEndian",
                TransferSyntax::DeflatedExplicitVrLittleEndian,
            ),
        ] {
            let by_name = parse(&["--ts", name, "a", "b"]).expect("parses");
            assert_eq!(by_name.to, Some(expected), "{name}");
            let by_uid = parse(&[&format!("--ts={}", expected.uid()), "a", "b"]).expect("parses");
            assert_eq!(by_uid.to, Some(expected), "{name}");
        }
        assert_eq!(parse(&["a", "b"]).expect("parses").to, None);
    }

    #[test]
    fn a_supported_private_transfer_syntax_by_uid() {
        // Covers: REQ-TOOL-0003
        let ge = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
        assert_eq!(
            ge.uid(),
            PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA
        );
        let spaced = parse(&["--ts", ge.uid(), "a", "b"]).expect("parses");
        assert_eq!(spaced.to, Some(ge));
        let joined = format!("--ts={}", ge.uid());
        assert_eq!(parse(&[&joined, "a", "b"]).expect("parses").to, Some(ge));
        // An unsupported UID stays unknown.
        let unknown = parse(&["--ts", "1.2.840.113619.5.99", "a", "b"]).expect_err("refused");
        assert_eq!(unknown.0, 2);
        assert!(
            unknown
                .1
                .starts_with("dcmkit conv: unknown transfer syntax 1.2.840.113619.5.99")
        );
    }

    #[test]
    fn encapsulated_and_unknown_transfer_syntaxes_are_usage_errors() {
        // Covers: REQ-TOOL-0003
        let jpeg = parse(&["--ts", "JPEGBaseline8Bit", "a", "b"]).expect_err("refused");
        assert_eq!(jpeg.0, 2);
        let expected = format!(
            "dcmkit conv: cannot write JPEGBaseline8Bit ({})",
            uids::JPEG_BASELINE8_BIT
        );
        assert!(jpeg.1.starts_with(&expected), "{}", jpeg.1);
        let unknown = parse(&["--ts", "Morse", "a", "b"]).expect_err("refused");
        assert!(
            unknown
                .1
                .starts_with("dcmkit conv: unknown transfer syntax Morse")
        );
        // A SOP Class is no transfer syntax.
        let sop = parse(&["--ts", "CTImageStorage", "a", "b"]).expect_err("refused");
        assert!(sop.1.starts_with("dcmkit conv: unknown transfer syntax"));
        for args in [&["--ts"][..], &["--ts=", "a", "b"]] {
            let missing = parse(args).expect_err("refused");
            assert_eq!(missing.0, 2);
            assert!(
                missing.1.starts_with("dcmkit conv: --ts needs"),
                "{}",
                missing.1
            );
        }
    }

    #[test]
    fn sequence_length_forms() {
        // Covers: REQ-TOOL-0003
        let encoding = |form: &str| {
            parse(&["--sequence-length", form, "a", "b"])
                .expect("parses")
                .encoding
        };
        assert_eq!(encoding("defined"), EncodeOptions::new());
        assert_eq!(
            encoding("undefined"),
            EncodeOptions::new().with_sequence_length(SequenceLength::Undefined)
        );
        assert_eq!(
            encoding("keep"),
            EncodeOptions::new().with_read_lengths(ReadLengths::Keep)
        );
        assert_eq!(
            parse(&["a", "b"]).expect("parses").encoding,
            EncodeOptions::new()
        );
        let other = parse(&["--sequence-length=sometimes", "a", "b"]).expect_err("refused");
        assert_eq!(other.0, 2);
        assert!(
            other
                .1
                .starts_with("dcmkit conv: unknown sequence length form sometimes")
        );
    }

    #[test]
    fn deflate_levels_0_to_9() {
        // Covers: REQ-TOOL-0003
        assert_eq!(
            parse(&["a", "b"]).expect("parses").deflate_level,
            DeflateLevel::default()
        );
        for level in 0..=9_u8 {
            let level_text = level.to_string();
            let spaced = parse(&["--deflate-level", &level_text, "a", "b"]).expect("parses");
            let joined = format!("--deflate-level={level}");
            let joined = parse(&[&joined, "a", "b"]).expect("parses");
            assert_eq!(spaced.deflate_level.get(), level);
            assert_eq!(joined.deflate_level.get(), level);
        }
        for bad in ["10", "-1", "fast", "6.0", "256"] {
            let refused = parse(&["--deflate-level", bad, "a", "b"]).expect_err("refused");
            assert_eq!(refused.0, 2, "{bad}");
            let expected = format!("dcmkit conv: deflate level {bad} is not one of 0 to 9");
            assert!(refused.1.starts_with(&expected), "{}", refused.1);
        }
        for args in [&["--deflate-level"][..], &["--deflate-level=", "a", "b"]] {
            let missing = parse(args).expect_err("refused");
            assert_eq!(missing.0, 2);
            assert!(
                missing.1.starts_with("dcmkit conv: --deflate-level needs"),
                "{}",
                missing.1
            );
        }
    }

    #[test]
    fn paths_and_flags() {
        let args = parse(&["in.dcm", "--raw", "out.dcm"]).expect("parses");
        assert!(args.raw);
        assert_eq!(
            (args.input.as_os_str(), args.output.as_os_str()),
            ("in.dcm".as_ref(), "out.dcm".as_ref())
        );
        assert!(!parse(&["a", "b"]).expect("parses").raw);
        // A lone `-` is no option but a file name.
        assert!(parse(&["-", "b"]).is_ok());
        assert_eq!(parse(&["a"]).expect_err("one path").0, 2);
        assert_eq!(parse(&["a", "b", "c"]).expect_err("three paths").0, 2);
        assert_eq!(parse(&["--tsx", "a", "b"]).expect_err("unknown").0, 2);
        assert_eq!(parse(&["--help"]).expect_err("help").0, 0);
    }
}
