//! `dcmkit conv` — convert a DICOM file to another uncompressed transfer syntax, or a supported
//! private one; or write one from the DICOM JSON Model.
//!
//! Usage: `dcmkit conv [--raw] [--ts <name|uid>] [--sequence-length defined|undefined|keep]
//! [--deflate-level 0-9] <in> <out>`. The input is read as a Part-10 file, or with `--raw` also as
//! a bare data set whose encoding is inferred; it is written to `<out>` as a Part-10 file with a
//! File Meta Information group (PS3.10 §7.1) in the transfer syntax `--ts` names, one of the
//! uncompressed ones (PS3.5 §10, Annex A.1–A.3, A.5) by keyword or UID, or a supported private one
//! by UID, which has no keyword (GE's 1.2.840.113619.5.2: Implicit VR Little Endian with
//! big-endian Pixel Data), or in its own when `--ts` is absent. The conversion is
//! `dcmkit::parser::transcode`: values do not change, and the writer stamps this library's
//! implementation identity and a zero File Preamble on the new encoding. Elements of the groups
//! 0000, 0002, 0001, 0003, 0005, 0007 and FFFF found in the data set, at any depth, which a stored
//! data set shall not hold (PS3.10 §7.1; PS3.5 §7.1, §7.5.1), are left out, and a value from
//! Implicit VR too long for the 16-bit length of its VR in Explicit VR is written with VR UN there
//! (PS3.5 §6.2.2), with a warning for each on stderr.
//!
//! `--sequence-length` chooses the length form of sequences and items (PS3.5 §7.5): `defined`,
//! the default, or `undefined` for all of them, or `keep` for the form each was read with.
//! `--deflate-level` chooses how hard a Deflated Explicit VR Little Endian data set is compressed
//! (PS3.5 Annex A.5), from 0 to 9, 6 by default; it is accepted with any target and changes only
//! deflated output.
//!
//! # From the DICOM JSON Model
//! `dcmkit conv --from json [--ts <name|uid>] [--sequence-length …] [--deflate-level 0-9]
//! [--bulk-data-dir <dir>] [--bulk-data-anywhere] <in.json> <out>` reads a DICOM JSON Model
//! document (PS3.18 Annex F, §F.2) instead, the inverse of `dcmkit dump --format json`: a JSON
//! object, one data set, or an array holding exactly one (§F.2.1). It is decoded by
//! `dcmkit::object::json::JsonDecoder` and written by `dcmkit::parser::transcode`, as from an
//! Explicit VR Little Endian file, since the model, like that encoding, names each VR and holds
//! the values little endian; or, for an encapsulated target, by `dcmkit::parser::write_file`.
//!
//! - **File Meta Information.** The group-0002 attributes of the document go into the File Meta
//!   Information, not the data set. The writer computes the group length, the version, the Media
//!   Storage SOP Class and Instance UIDs, from the data set's SOP Class and Instance UIDs or,
//!   where the data set lacks one, from the document's (0002,0002) and (0002,0003), and the
//!   Transfer Syntax UID, and stamps this library's implementation identity (PS3.10 §7.1); the
//!   others, such as the Source Application Entity Title, are carried over. A document with
//!   neither UID of a pair is refused: no UID is made up.
//! - **Transfer syntax.** The one `--ts` names; else the document's Transfer Syntax UID
//!   (0002,0010), which must be one this tool writes; else Explicit VR Little Endian.
//! - **Encapsulated Pixel Data.** An encapsulated transfer syntax (PS3.5 Annex A.4) is written
//!   only for a data set whose top-level Pixel Data (7FE0,0010) is encapsulated, which the
//!   decoder recognizes by its item structure, and an uncompressed one only for a data set that
//!   holds no encapsulated value at any depth: nothing is compressed or decompressed. A Part-10
//!   input still converts between the uncompressed transfer syntaxes only.
//! - **`BulkDataURI`** (§F.2.6). A relative reference is resolved against the directory of the
//!   document, or the one `--bulk-data-dir` names (RFC 3986 §5), and a `file:` URI names a local
//!   file (RFC 8089); the whole file is the value. A file outside that directory, by name or
//!   through a symbolic link, is refused unless `--bulk-data-anywhere`: a document from elsewhere
//!   must not copy local files, such as keys, into the file written. Another scheme, such as
//!   `https`, a host, and a network share or device path are refused even then: only local files
//!   are read. See [`bulk_data`].
//!
//! `--raw`, which concerns Part-10 input, is a usage error with `--from json`, and the bulk data
//! options are one without it.
//!
//! `--` ends the options: the arguments after it are the file names, even if they start with
//! `-`. Only `--help` prints to stdout, through [`crate::out`], which ends quietly on a closed
//! stdout.
//!
//! Exit status: 0 when the file was written, 1 when it could not be read, converted, or written,
//! 2 for a usage error. Nothing is written when reading or converting fails.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use dcmkit::dictionary::tags;
use dcmkit::encoding::{DeflateLevel, EncodeOptions, ReadLengths, SequenceLength, TransferSyntax};
use dcmkit::object::json::JsonDecoder;
use dcmkit::object::{Dataset, DicomFile, FileMeta, Value};
use dcmkit::parser::{ParseError, ReadOptions, TranscodeError, WriteOptions, Written};

use bulk_data::BulkData;

use crate::args;
use crate::out::Stdout;

mod bulk_data;

const USAGE: &str =
    "usage: dcmkit conv [--raw] [--ts <name|uid>] [--sequence-length defined|undefined|keep]
                   [--deflate-level 0-9] [--] <in> <out>
       dcmkit conv --from json [--ts <name|uid>] [--sequence-length defined|undefined|keep]
                   [--deflate-level 0-9] [--bulk-data-dir <dir>] [--bulk-data-anywhere]
                   [--] <in.json> <out>

Converts a DICOM file to another uncompressed transfer syntax, or a supported private one, and
writes it as a Part-10 file with a File Meta Information group. Values do not change; the new
file declares this library as its implementation and has a zero File Preamble. With --from json,
writes a Part-10 file from a DICOM JSON Model document (PS3.18 Annex F), such as
`dcmkit dump --format json` prints.

  --ts <name|uid>     the transfer syntax to write, by UID or keyword (any case):
                        ImplicitVRLittleEndian, ExplicitVRLittleEndian,
                        ExplicitVRBigEndian, DeflatedExplicitVRLittleEndian;
                      a supported private one by UID only: 1.2.840.113619.5.2, GE's
                        (Implicit VR Little Endian, big-endian Pixel Data);
                      with --from json, an encapsulated one, such as JPEGBaseline8Bit, for
                        encapsulated Pixel Data, which is written as it is;
                      the input's own when absent (with --from json, its (0002,0010), else
                        ExplicitVRLittleEndian)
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
  --from dicom|json   what the input is: a DICOM file (the default) or a DICOM JSON Model
                      document, a data set or an array of one; its group 0002 goes into the
                      File Meta Information
  --bulk-data-dir <dir>
                      the directory a BulkDataURI is resolved against, relative or file:, the
                      whole file being the value (--from json; default: the document's)
  --bulk-data-anywhere
                      read a BulkDataURI file outside that directory too, which a document
                      from elsewhere could use to copy any local file (--from json)
  -h, --help          print this help
  --                  end of options: what follows are file names, even if they start with -";

/// What the input of `dcmkit conv` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputFormat {
    /// A Part-10 file, or with `--raw` a bare data set.
    Dicom,
    /// A DICOM JSON Model document (PS3.18 §F.2).
    Json,
}

/// What the command line asks for.
#[derive(Debug)]
struct Args {
    raw: bool,
    from: InputFormat,
    to: Option<TransferSyntax>,
    encoding: EncodeOptions,
    deflate_level: DeflateLevel,
    /// `--bulk-data-dir`: the directory a `BulkDataURI` is resolved against.
    bulk_data_dir: Option<OsString>,
    /// `--bulk-data-anywhere`: a `BulkDataURI` may name a file outside that directory.
    bulk_data_anywhere: bool,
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
/// by UID only, a private one the library supports (`TransferSyntax::from_uid`), and the
/// encapsulated ones, which only `--from json` writes ([`cannot_write`]).
fn parse_transfer_syntax(name: &str) -> Result<TransferSyntax, (u8, String)> {
    if name.is_empty() {
        return Err(usage_error("--ts needs a transfer syntax keyword or UID"));
    }
    let entry = dcmkit::dictionary::transfer_syntaxes()
        .find(|entry| entry.value == name || entry.keyword.eq_ignore_ascii_case(name));
    let Some(entry) = entry else {
        // Not in the registry: a private syntax has its UID and no keyword.
        return TransferSyntax::from_uid(name)
            .ok_or_else(|| usage_error(&format!("unknown transfer syntax {name}")));
    };
    TransferSyntax::from_uid(entry.value).ok_or_else(|| usage_error(&cannot_write(entry.value)))
}

/// Why `dcmkit conv` does not write the transfer syntax `uid`, as a message.
fn cannot_write(uid: &str) -> String {
    format!(
        "cannot write {}: dcmkit conv writes the uncompressed transfer syntaxes, and with \
         --from json the encapsulated ones for encapsulated Pixel Data",
        syntax_name(uid)
    )
}

/// The transfer syntax `uid` as a message names it: `Keyword (uid)` when the UID registry
/// (PS3.6 Table A-1) has it, else the UID.
fn syntax_name(uid: &str) -> String {
    match dcmkit::dictionary::uid(uid) {
        Some(entry) => format!("{} ({uid})", entry.keyword),
        None => uid.to_owned(),
    }
}

/// The input format `name` names for `--from`, or the usage error for it.
fn parse_input_format(name: &str) -> Result<InputFormat, (u8, String)> {
    match name {
        "dicom" => Ok(InputFormat::Dicom),
        "json" => Ok(InputFormat::Json),
        "" => Err(usage_error("--from needs dicom or json")),
        other => Err(usage_error(&format!("unknown input format {other}"))),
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
    let mut from = InputFormat::Dicom;
    let mut to = None;
    let mut bulk_data_dir = None;
    let mut bulk_data_anywhere = false;
    let mut encoding = EncodeOptions::new();
    let mut deflate_level = DeflateLevel::default();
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
        if option == "--raw" {
            raw = true;
        } else if option == "--bulk-data-anywhere" {
            bulk_data_anywhere = true;
        } else if option == "-h" || option == "--help" {
            return Err((0, USAGE.to_owned()));
        } else if let Some(value) = option_value(option, "--ts", &mut args) {
            to = Some(parse_transfer_syntax(&value)?);
        } else if let Some(value) = option_value(option, "--sequence-length", &mut args) {
            encoding = parse_sequence_length(&value)?;
        } else if let Some(value) = option_value(option, "--deflate-level", &mut args) {
            deflate_level = parse_deflate_level(&value)?;
        } else if let Some(value) = option_value(option, "--from", &mut args) {
            from = parse_input_format(&value)?;
        } else if let Some(value) = option_value(option, "--bulk-data-dir", &mut args) {
            if value.is_empty() {
                return Err(usage_error("--bulk-data-dir needs a directory"));
            }
            bulk_data_dir = Some(OsString::from(value));
        } else {
            return Err(usage_error(&format!("unknown option {option}")));
        }
    }
    match from {
        InputFormat::Json if raw => {
            return Err(usage_error(
                "--raw reads a bare data set, not JSON: it does not go with --from json",
            ));
        }
        InputFormat::Dicom if bulk_data_dir.is_some() || bulk_data_anywhere => {
            return Err(usage_error(
                "--bulk-data-dir and --bulk-data-anywhere apply to --from json only",
            ));
        }
        // Encapsulated Pixel Data is not compressed here, nor decompressed.
        InputFormat::Dicom => {
            if let Some(syntax) = to.filter(|syntax| syntax.is_encapsulated()) {
                return Err(usage_error(&cannot_write(syntax.uid())));
            }
        }
        InputFormat::Json => {}
    }
    let mut paths = paths.into_iter();
    match (paths.next(), paths.next(), paths.next()) {
        (Some(input), Some(output), None) => Ok(Args {
            raw,
            from,
            to,
            encoding,
            deflate_level,
            bulk_data_dir,
            bulk_data_anywhere,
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
    let converted = match args.from {
        InputFormat::Dicom => convert_dicom(args, &bytes)?,
        InputFormat::Json => convert_json(args, &bytes)?,
    };

    // Only now, so that a failure above leaves no partial output behind.
    std::fs::write(&args.output, converted).map_err(|err| {
        format!(
            "dcmkit conv: cannot write {}: {err}",
            args.output.to_string_lossy()
        )
    })
}

/// The Part-10 file `bytes`, the DICOM file `args.input` holds, converted as `args` say.
fn convert_dicom(args: &Args, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let input = args.input.to_string_lossy();

    let file = dcmkit::parser::read_file_with(bytes, ReadOptions::new().with_allow_raw(args.raw))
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
    dcmkit::parser::transcode(&file, to, options)
        .map(warned)
        .map_err(|err| format!("dcmkit conv: cannot convert {input}: {err}"))
}

/// The bytes `written`, its warnings printed to stderr as those of the read are: what the writer
/// left out of the data set, such as group 0002 elements in it, or wrote with VR UN.
fn warned(written: Written) -> Vec<u8> {
    for warning in &written.warnings {
        eprintln!("dcmkit conv: warning: {warning}");
    }
    written.bytes
}

/// The Part-10 file written from `bytes`, the DICOM JSON Model document `args.input` holds
/// (PS3.18 §F.2), as `args` say: see the [module documentation](self).
fn convert_json(args: &Args, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let input = args.input.to_string_lossy();
    let failed = |message: &dyn std::fmt::Display| format!("dcmkit conv: {input}: {message}");

    let base = match &args.bulk_data_dir {
        Some(dir) => Path::new(dir),
        // A bare file name has the empty parent: the current directory.
        None => match Path::new(&args.input).parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        },
    };
    let bulk_data = BulkData::new(base, args.bulk_data_anywhere).map_err(|err| {
        format!(
            "dcmkit conv: cannot use the bulk data directory {}: {err}",
            base.display()
        )
    })?;
    let mut dataset = decode_one(
        &JsonDecoder::new().bulk_data(&|_, _, _, uri| bulk_data.read(uri).map_err(Into::into)),
        bytes,
    )
    .map_err(|err| failed(&err))?;

    // Group 0002 is the File Meta Information (PS3.10 §7.1), never part of the data set.
    let meta_tags: Vec<_> = dataset
        .iter()
        .map(|element| element.tag)
        .take_while(|tag| tag.group <= 0x0002)
        .filter(|tag| tag.group == 0x0002)
        .collect();
    let mut meta = Dataset::new();
    for tag in meta_tags {
        if let Some(element) = dataset.remove(tag) {
            meta.insert(element);
        }
    }
    let meta = FileMeta::new(meta);

    let to = match args.to {
        Some(to) => to,
        None => match meta.transfer_syntax_uid() {
            Some(uid) if !uid.is_empty() => TransferSyntax::from_uid(uid).ok_or_else(|| {
                failed(&format!(
                    "its Transfer Syntax UID (0002,0010) names {}, which dcmkit conv does not \
                     write; --ts names another",
                    syntax_name(uid)
                ))
            })?,
            // Present, but empty or not text.
            _ if meta.elements().get(tags::TRANSFER_SYNTAX_UID).is_some() => {
                return Err(failed(
                    &"its Transfer Syntax UID (0002,0010) names no transfer syntax; --ts names one",
                ));
            }
            _ => TransferSyntax::ExplicitVrLittleEndian,
        },
    };
    check_pixel_data(&dataset, to).map_err(|message| failed(&message))?;

    let options = WriteOptions::new()
        .with_encoding(args.encoding)
        .with_deflate_level(args.deflate_level);
    let written = if to.is_encapsulated() {
        // Annex A.4: Explicit VR Little Endian around the fragments, which are written as they
        // are; what a transcode adds concerns other encodings.
        let file = DicomFile::new(meta, dataset);
        dcmkit::parser::write_file(&file, to, options).map_err(TranscodeError::from)
    } else {
        // The model names each VR and holds the values little endian, as Explicit VR Little
        // Endian does: transcoding from it puts a sequence that Implicit VR cannot type as SQ in
        // an undefined length, and refuses one it could not read back (PS3.5 §6.2.2, §7.5).
        let mut meta = meta.elements().clone();
        meta.set_uid(
            tags::TRANSFER_SYNTAX_UID,
            TransferSyntax::ExplicitVrLittleEndian.uid(),
        )
        .map_err(|err| failed(&err))?;
        let file = DicomFile::new(FileMeta::new(meta), dataset);
        dcmkit::parser::transcode(&file, to, options)
    };
    written
        .map(warned)
        .map_err(|err| format!("dcmkit conv: cannot convert {input}: {err}"))
}

/// The one data set of the JSON document `bytes`: an object, or an array holding exactly one
/// (PS3.18 §F.2.1).
fn decode_one(decoder: &JsonDecoder<'_>, bytes: &[u8]) -> Result<Dataset<'static>, String> {
    // A byte order mark, which the decoder ignores (RFC 8259 §8.1), and insignificant
    // whitespace (§2) before the value say nothing of it.
    let first = bytes
        .strip_prefix("\u{FEFF}".as_bytes())
        .unwrap_or(bytes)
        .iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
    if first != Some(&b'[') {
        return decoder.read_dataset(bytes).map_err(|err| err.to_string());
    }
    let mut datasets = decoder
        .read_datasets(bytes)
        .map_err(|err| err.to_string())?;
    match datasets.len() {
        1 => Ok(datasets.swap_remove(0)),
        count => Err(format!(
            "an array of {count} data sets; dcmkit conv --from json writes one, from an \
             object or an array of one"
        )),
    }
}

/// Whether `dataset` can be written in `to` as it is (PS3.5 Annex A.4): with an encapsulated
/// transfer syntax only if its top-level Pixel Data (7FE0,0010) is encapsulated, which a nested
/// one, such as an icon's, need not be; with any other only if it holds no encapsulated value at
/// any depth. `Err` is the message for a data set that would need compressing or decompressing.
fn check_pixel_data(dataset: &Dataset<'_>, to: TransferSyntax) -> Result<(), String> {
    let name = syntax_name(to.uid());
    if to.is_encapsulated() {
        let found = match dataset.get(tags::PIXEL_DATA).map(|element| &element.value) {
            Some(Value::Encapsulated(_) | Value::DeferredEncapsulated(_)) => return Ok(()),
            Some(Value::Bytes(_) | Value::Sequence(_) | Value::Deferred(_)) => {
                "native Pixel Data (7FE0,0010)"
            }
            Some(_) => {
                return Err(format!(
                    "{} has a value of a kind dcmkit conv does not know, so it cannot tell \
                     whether {name} can carry it",
                    tags::PIXEL_DATA
                ));
            }
            None => "no Pixel Data (7FE0,0010)",
        };
        return Err(format!(
            "{name} is an encapsulated transfer syntax, and the data set has {found}: dcmkit \
             conv does not compress"
        ));
    }
    check_native(dataset, &name)
}

/// Whether no element of `dataset`, at any depth, holds fragments, which the native transfer
/// syntax called `name` cannot carry. `Err` is the message for the first one that does, or whose
/// value is of a kind this command does not know.
fn check_native(dataset: &Dataset<'_>, name: &str) -> Result<(), String> {
    for element in dataset {
        match &element.value {
            Value::Bytes(_) | Value::Deferred(_) => {}
            Value::Sequence(items) => {
                for item in items {
                    check_native(item, name)?;
                }
            }
            Value::Encapsulated(_) | Value::DeferredEncapsulated(_) => {
                return Err(format!(
                    "{} is encapsulated, and {name} is not an encapsulated transfer syntax: \
                     dcmkit conv does not decompress; --ts names the one it is encoded in",
                    element.tag
                ));
            }
            _ => {
                return Err(format!(
                    "{} has a value of a kind dcmkit conv does not know, so it cannot tell \
                     whether {name} can carry it",
                    element.tag
                ));
            }
        }
    }
    Ok(())
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit conv");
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
    use super::{Args, InputFormat, parse_args};
    use dcmkit::dictionary::uids;
    use dcmkit::encoding::{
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
    fn input_formats_and_their_options() {
        // Covers: REQ-TOOL-0008
        assert_eq!(parse(&["a", "b"]).expect("parses").from, InputFormat::Dicom);
        assert_eq!(
            parse(&["--from", "dicom", "a", "b"]).expect("parses").from,
            InputFormat::Dicom
        );
        let json = parse(&["--from=json", "a.json", "b"]).expect("parses");
        assert_eq!(json.from, InputFormat::Json);
        assert_eq!(json.bulk_data_dir, None);
        assert!(!json.bulk_data_anywhere);
        let bulk = parse(&[
            "--from",
            "json",
            "--bulk-data-dir",
            "dir",
            "--bulk-data-anywhere",
            "a.json",
            "b",
        ])
        .expect("parses");
        assert_eq!(bulk.bulk_data_dir.as_deref(), Some("dir".as_ref()));
        assert!(bulk.bulk_data_anywhere);

        // An encapsulated target with JSON only, whichever option comes first.
        let jpeg =
            parse(&["--ts", "JPEGBaseline8Bit", "--from", "json", "a", "b"]).expect("parses");
        assert_eq!(jpeg.to, TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT));

        for (args, message) in [
            (&["--from", "xml", "a", "b"][..], "unknown input format xml"),
            (&["--from"], "--from needs"),
            (&["--from", "json", "--raw", "a", "b"], "--raw reads a bare"),
            (&["--bulk-data-dir", "dir", "a", "b"], "--bulk-data-dir and"),
            (&["--bulk-data-anywhere", "a", "b"], "--bulk-data-dir and"),
            (
                &["--from", "json", "--bulk-data-dir=", "a", "b"],
                "--bulk-data-dir needs",
            ),
        ] {
            let refused = parse(args).expect_err("refused");
            assert_eq!(refused.0, 2, "{args:?}");
            let expected = format!("dcmkit conv: {message}");
            assert!(refused.1.starts_with(&expected), "{args:?}: {}", refused.1);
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
