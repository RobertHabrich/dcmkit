//! `dcmkit conv` — convert a DICOM file to another transfer syntax, uncompressed, private or
//! compressed; or write one from the DICOM JSON Model.
//!
//! Usage: `dcmkit conv [--raw] [--ts <name|uid>] [--sequence-length defined|undefined|keep]
//! [--deflate-level 0-9] [--jpeg-quality 1-100] [--allow-lossy] [--lossy-uid new|keep] <in>
//! <out>`. The input is read as a Part-10 file, or with `--raw` also as a bare data set whose
//! encoding is inferred; it is written to `<out>` as a Part-10 file with a File Meta Information
//! group (PS3.10 §7.1) in the transfer syntax `--ts` names, one of the uncompressed ones (PS3.5
//! §10, Annex A.1–A.3, A.5) by keyword or UID, a supported private one by UID, which has no
//! keyword (GE's 1.2.840.113619.5.2: Implicit VR Little Endian with big-endian Pixel Data), or a
//! compressed one that the library has an encoder for (PS3.5 Annex A.4), or in its own when `--ts`
//! is absent. The conversion is `dcmkit::codecs::Transcoder`, which for two uncompressed transfer
//! syntaxes is `dcmkit::parser::transcode`: values do not change, and the writer stamps this
//! library's implementation identity and a zero File Preamble on the new encoding. Elements of the groups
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
//! # Compressed transfer syntaxes
//! The Pixel Data is decoded where the input is compressed and the target is another transfer
//! syntax, and encoded where the target is compressed, by the default
//! `dcmkit::codecs::CodecRegistry`: Encapsulated Uncompressed, RLE Lossless, JPEG Lossless (both
//! UIDs), JPEG-LS Lossless, JPEG 2000 Lossless and JPEG Baseline are written, and JPEG Extended, JPEG-LS
//! Near-Lossless, JPEG 2000, JPEG XL and Deflated Image Frame Compression are read besides them. Where input and
//! target are the same compressed transfer syntax, the frames stay byte for byte, whatever `--jpeg-quality` says (a note on stderr tells so for JPEG Baseline).
//!
//! - **A lossy target needs `--allow-lossy`**, which is `Transcoder::with_lossy`. Without it the library
//!   refuses a conversion that adds a loss (`Transcoder::adds_loss`: to JPEG Baseline) before anything
//!   is decoded. Converting to it from another transfer syntax then is exit status 2 and writes nothing, also
//!   from a lossy source such as JPEG Extended: that is a second loss. A lossy source converted to
//!   a lossless target is decoded exactly: no loss is added, the SOP Instance UID stays, and Lossy
//!   Image Compression stays 01.
//! - **A lossy result is a new instance** (PS3.3 §C.7.6.1.1.5): Lossy Image Compression 01 with its
//!   ratio and method, `DERIVED` in Image Type, and by default a new SOP Instance UID, which
//!   `--lossy-uid new` asks for too; `--lossy-uid keep` keeps the old one, which departs from the
//!   standard, for a file that never leaves the system that knows both. stderr says the new UID
//!   and the original, and prints what the conversion found
//!   (`dcmkit::codecs::Transcoded::issues`).
//! - **`--jpeg-quality 1-100`** is the quality of JPEG Baseline output (the encoder's own default
//!   when absent). Like `--deflate-level`, every option here is accepted whatever the target is
//!   and with `--from json`, which compresses nothing; each changes only what it concerns.
//!   `--lossy-uid` and `--allow-lossy` are never an error on their own: without a lossy
//!   conversion they have no effect.
//! - **What cannot be written is exit status 2**, as a usage error is: a target without an
//!   encoder (such as JPEG 2000 with a loss, JPEG-LS Near-Lossless, JPEG XL and Deflated Image Frame Compression,
//!   which are read), and an image the target cannot hold
//!   (16-bit samples in JPEG Baseline, floating-point Pixel Data, no Pixel Data, an overlay in the
//!   unused bits that the target would lose; `ImageTranscodeError::NoEncoder`, `Encode`,
//!   `NoPixelData`, `FloatingPoint`, `Overlay`), with the library's reason. Everything else
//!   that fails is exit status 1: an unreadable file or damaged Pixel Data, a frame that is not
//!   like the first, a limit passed (`--max` pixel data is the library's 2 GiB default), and
//!   write errors.
//!
//! # Memory
//! A Part-10 input is read from the file (`dcmkit::parser::read_file_from`), and values longer than
//! 1 MiB are left unread until the conversion needs them (`Transcoder::transcode_from`): the frames
//! of the Pixel Data that is converted are read, decoded and encoded one at a time, so that the
//! source is not in memory next to the result. What still is: the Pixel Data made for the result,
//! within the library's limit of 2 GiB, and the finished file, which is built whole before it is
//! written; and each other value longer than 1 MiB, Pixel Data that stays as it is (between
//! uncompressed transfer syntaxes, or to the transfer syntax it is in) and a deflated data set, all
//! read at once. A conversion whose result is larger than that limit, or than the memory of the
//! machine, is not possible. Input that cannot seek, such as a pipe, is read whole first, and
//! `--from json` reads its document whole. The input is closed before the output is written, so
//! that a file can be converted onto itself.
//!
//! An input in JPEG XL is the exception: its decoder does not bound its memory, which can be far more
//! than the image takes, and an image of more than 29 million pixels is refused
//! (`dcmkit::codecs::JpegXlDecoder`, issue 990).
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
//!   holds no encapsulated value at any depth: nothing is compressed or decompressed. (A Part-10
//!   input is converted by the rules above.)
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
//! 2 for a usage error or a conversion that cannot be done as asked (see above). Nothing is
//! written when reading or converting fails.

use std::ffi::OsString;
use std::io::{Read, Seek};
use std::path::Path;
use std::process::ExitCode;

use dcmkit::codecs::{
    CodecRegistry, ImageTranscodeError, JpegBaselineEncoder, LossyUid, Transcoder,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{DeflateLevel, EncodeOptions, ReadLengths, SequenceLength, TransferSyntax};
use dcmkit::object::json::JsonDecoder;
use dcmkit::object::{Dataset, DicomFile, FileMeta, Value};
use dcmkit::parser::{
    ParseError, ReadOptions, TranscodeError, WriteOptions, WriteWarning, Written,
};

use bulk_data::BulkData;

use crate::args;
use crate::out::Stdout;

mod bulk_data;

const USAGE: &str =
    "usage: dcmkit conv [--raw] [--ts <name|uid>] [--sequence-length defined|undefined|keep]
                   [--deflate-level 0-9] [--jpeg-quality 1-100] [--allow-lossy]
                   [--lossy-uid new|keep] [--] <in> <out>
       dcmkit conv --from json [--ts <name|uid>] [--sequence-length defined|undefined|keep]
                   [--deflate-level 0-9] [--bulk-data-dir <dir>] [--bulk-data-anywhere]
                   [--] <in.json> <out>

Converts a DICOM file to another transfer syntax, an uncompressed one, a supported private one
or a compressed one, and writes it as a Part-10 file with a File Meta Information group. Values do
not change, but the Pixel Data, which is decoded or encoded where the transfer syntax asks for it;
the new file declares this library as its implementation and has a zero File Preamble. A lossy
target, JPEG Baseline, needs --allow-lossy. Exit status 2 where the target cannot be written (no
encoder, or the image does not fit it). With --from json,
writes a Part-10 file from a DICOM JSON Model document (PS3.18 Annex F), such as
`dcmkit dump --format json` prints.

  --ts <name|uid>     the transfer syntax to write, by UID or keyword (any case):
                        ImplicitVRLittleEndian, ExplicitVRLittleEndian,
                        ExplicitVRBigEndian, DeflatedExplicitVRLittleEndian;
                      a supported private one by UID only: 1.2.840.113619.5.2, GE's
                        (Implicit VR Little Endian, big-endian Pixel Data);
                      a compressed one with an encoder: EncapsulatedUncompressedExplicitVRLittleEndian,
                        RLELossless, JPEGLossless, JPEGLosslessSV1, JPEGLSLossless,
                        JPEG2000Lossless, JPEGBaseline8Bit (lossy);
                      with --from json, an encapsulated one, such as JPEG2000, for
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
  --jpeg-quality 1-100
                      the quality of JPEGBaseline8Bit output; the encoder's own by default.
                      Changes only that output; frames already in that syntax stay as they are
  --allow-lossy       allow a lossy target (JPEGBaseline8Bit): the result is a new instance
                      (PS3.3 C.7.6.1.1.5); without this option, exit status 2, nothing written
  --lossy-uid new|keep
                      the SOP Instance UID of a lossy result: a new one (the default), or the
                      one it had, which departs from the standard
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
    /// `--jpeg-quality`: the quality of JPEG Baseline output, 1 to 100.
    jpeg_quality: Option<u8>,
    /// `--allow-lossy`: a lossy target is permitted.
    allow_lossy: bool,
    /// `--lossy-uid`: the SOP Instance UID of a lossy result.
    lossy_uid: LossyUid,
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
/// encapsulated ones, of which the ones with an encoder are written from a DICOM file and any
/// from JSON ([`cannot_write`]).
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
        "cannot write {}: dcmkit conv writes the uncompressed transfer syntaxes and the \
         compressed ones the library has an encoder for, and with --from json the encapsulated \
         ones for encapsulated Pixel Data",
        syntax_name(uid)
    )
}

/// The transfer syntax `uid` as a message names it: `Keyword (uid)` when the UID registry
/// (PS3.6 Table A-1) has it, else the UID.
pub(crate) fn syntax_name(uid: &str) -> String {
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

/// The quality `quality` names for `--jpeg-quality`, or the message of the usage error for it.
pub(crate) fn parse_jpeg_quality(quality: &str) -> Result<u8, String> {
    if quality.is_empty() {
        return Err("--jpeg-quality needs a quality from 1 to 100".to_owned());
    }
    quality
        .parse()
        .ok()
        .filter(|quality| (1..=100).contains(quality))
        .ok_or_else(|| format!("JPEG quality {quality} is not one of 1 to 100"))
}

/// The SOP Instance UID policy `name` names for `--lossy-uid`, or the usage error for it.
fn parse_lossy_uid(name: &str) -> Result<LossyUid, (u8, String)> {
    match name {
        "new" => Ok(LossyUid::New),
        "keep" => Ok(LossyUid::Keep),
        "" => Err(usage_error("--lossy-uid needs new or keep")),
        other => Err(usage_error(&format!("unknown lossy UID policy {other}"))),
    }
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
    let mut jpeg_quality = None;
    let mut allow_lossy = false;
    let mut lossy_uid = LossyUid::New;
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
        } else if option == "--allow-lossy" {
            allow_lossy = true;
        } else if option == "-h" || option == "--help" {
            return Err((0, USAGE.to_owned()));
        } else if let Some(value) = option_value(option, "--ts", &mut args) {
            to = Some(parse_transfer_syntax(&value)?);
        } else if let Some(value) = option_value(option, "--sequence-length", &mut args) {
            encoding = parse_sequence_length(&value)?;
        } else if let Some(value) = option_value(option, "--deflate-level", &mut args) {
            deflate_level = parse_deflate_level(&value)?;
        } else if let Some(value) = option_value(option, "--jpeg-quality", &mut args) {
            jpeg_quality = Some(parse_jpeg_quality(&value).map_err(|error| usage_error(&error))?);
        } else if let Some(value) = option_value(option, "--lossy-uid", &mut args) {
            lossy_uid = parse_lossy_uid(&value)?;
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
        InputFormat::Dicom | InputFormat::Json => {}
    }
    let mut paths = paths.into_iter();
    match (paths.next(), paths.next(), paths.next()) {
        (Some(input), Some(output), None) => Ok(Args {
            raw,
            from,
            to,
            encoding,
            deflate_level,
            jpeg_quality,
            allow_lossy,
            lossy_uid,
            bulk_data_dir,
            bulk_data_anywhere,
            input,
            output,
        }),
        (_, _, Some(_)) => Err(usage_error("more than two files given")),
        _ => Err((2, USAGE.to_owned())),
    }
}

/// Why `dcmkit conv` fails: the exit status, 1 or 2, and the message.
type Failure = (u8, String);

/// Values of a Part-10 input longer than this are not read into memory when the file is read, but
/// where the conversion needs them: the frames of the Pixel Data it converts, one at a time
/// (`Transcoder::transcode_from`). Shorter ones, nearly every file, are read as they always were.
const DEFER_VALUES_ABOVE: u32 = 1 << 20;

/// Reads, converts and writes as `args` say; `Err` is the status and message for a failure.
fn run(args: &Args) -> Result<(), Failure> {
    let input = args.input.to_string_lossy();
    let cannot_read = |err: std::io::Error| (1, format!("dcmkit conv: cannot read {input}: {err}"));
    let converted = match args.from {
        InputFormat::Dicom => convert_dicom_input(args)?,
        InputFormat::Json => {
            let bytes = std::fs::read(&args.input).map_err(cannot_read)?;
            convert_json(args, &bytes).map_err(|message| (1, message))?
        }
    };

    // Only now, so that a failure above leaves no partial output behind, and the input, if the
    // output is the same file, is closed.
    std::fs::write(&args.output, converted).map_err(|err| {
        (
            1,
            format!(
                "dcmkit conv: cannot write {}: {err}",
                args.output.to_string_lossy()
            ),
        )
    })
}

/// The Part-10 file `args.input` holds, converted as `args` say.
///
/// A regular file is read from the file: its larger values are left unread
/// ([`DEFER_VALUES_ABOVE`]), and the frames of the Pixel Data that is converted are read one at a
/// time, so that the file is not in memory whole next to the result. Anything else, such as a pipe,
/// which cannot seek, is read into memory first, as every input once was. The file is closed when
/// this returns.
fn convert_dicom_input(args: &Args) -> Result<Vec<u8>, Failure> {
    let input = args.input.to_string_lossy();
    let cannot_read = |err: std::io::Error| (1, format!("dcmkit conv: cannot read {input}: {err}"));
    let mut opened = std::fs::File::open(&args.input).map_err(cannot_read)?;
    let regular = opened.metadata().is_ok_and(|metadata| metadata.is_file());
    if regular {
        convert_dicom(args, &mut std::io::BufReader::new(opened))
    } else {
        // The handle that was opened is read, not the path again: a pipe has one reader.
        let mut bytes = Vec::new();
        opened.read_to_end(&mut bytes).map_err(cannot_read)?;
        drop(opened);
        convert_dicom(args, &mut std::io::Cursor::new(bytes))
    }
}

/// The status of a conversion that failed with `error`: 2 where the request cannot be met, since the
/// target has no encoder, cannot hold the image or takes a loss that is not allowed, 1 for a file or a
/// run that fails.
const fn status_of(error: &ImageTranscodeError) -> u8 {
    match error {
        ImageTranscodeError::NoEncoder { .. }
        | ImageTranscodeError::LossyNotAllowed { .. }
        | ImageTranscodeError::NoPixelData
        | ImageTranscodeError::FloatingPoint { .. }
        | ImageTranscodeError::Encode { .. }
        | ImageTranscodeError::Overlay { .. } => 2,
        _ => 1,
    }
}

/// The codecs of the library, with JPEG Baseline at `quality` if one is asked for, or the message of
/// the usage error for it.
pub(crate) fn codecs_for(quality: Option<u8>) -> Result<CodecRegistry, String> {
    let codecs = CodecRegistry::new();
    let Some(quality) = quality else {
        return Ok(codecs);
    };
    let encoder = JpegBaselineEncoder::new()
        .with_quality(quality)
        .map_err(|err| format!("--jpeg-quality: {err}"))?;
    Ok(codecs.with_encoder(uids::JPEG_BASELINE8_BIT, encoder))
}

/// Refuses a compressed target other than the source's without an encoder, before anything else of the
/// conversion is looked at. The frames of the source's own transfer syntax stay as they are.
fn check_encoder(
    args: &Args,
    engine: &Transcoder,
    from: Option<TransferSyntax>,
    to: TransferSyntax,
) -> Result<(), Failure> {
    if engine.adds_loss(from, to).is_some() {
        return Ok(());
    }
    let input = args.input.to_string_lossy();
    let name = syntax_name(to.uid());
    Err((
        2,
        format!(
            "dcmkit conv: cannot convert {input}: cannot write {name}: dcmkit conv has no encoder \
             for it"
        ),
    ))
}

/// Why a conversion failed with `error`, as a message: the library's words, but for a loss that is not
/// allowed, where it names the option that allows it.
fn reason(error: &ImageTranscodeError) -> String {
    match error {
        ImageTranscodeError::LossyNotAllowed { uid } => format!(
            "{} is a lossy transfer syntax: the image would not be the same, and would be a new \
             instance (PS3.3 §C.7.6.1.1.5); --allow-lossy converts to it anyway",
            syntax_name(uid)
        ),
        error => error.to_string(),
    }
}

/// The Part-10 file in `source`, the DICOM file `args.input` holds, converted as `args` say.
fn convert_dicom<R: Read + Seek>(args: &Args, source: &mut R) -> Result<Vec<u8>, Failure> {
    let input = args.input.to_string_lossy();

    let read_options = ReadOptions::new()
        .with_allow_raw(args.raw)
        .with_defer_values_above(DEFER_VALUES_ABOVE);
    let file = dcmkit::parser::read_file_from(source, read_options).map_err(|err| {
        (
            1,
            match err {
                ParseError::Truncated { .. } | ParseError::MissingMagic { .. } if !args.raw => {
                    format!("dcmkit conv: {input}: {err}; to read a bare data set, use --raw")
                }
                err => format!("dcmkit conv: {input}: {err}"),
            },
        )
    })?;
    for warning in &file.warnings {
        eprintln!("dcmkit conv: warning: {warning}");
    }

    let from = file.meta.transfer_syntax();
    let to = args.to.or(from).ok_or_else(|| {
        (
            1,
            format!(
                "dcmkit conv: {input}: {}",
                TranscodeError::NoSourceTransferSyntax
            ),
        )
    })?;
    let options = WriteOptions::new()
        .with_encoding(args.encoding)
        .with_deflate_level(args.deflate_level);
    let codecs = codecs_for(args.jpeg_quality).map_err(|error| usage_error(&error))?;
    let engine = Transcoder::new(codecs)
        .with_write_options(options)
        .with_lossy(args.allow_lossy)
        .with_lossy_uid(args.lossy_uid);
    check_encoder(args, &engine, from, to)?;
    if args.jpeg_quality.is_some() && from == Some(to) && to.uid() == uids::JPEG_BASELINE8_BIT {
        eprintln!(
            "dcmkit conv: note: --jpeg-quality has no effect: the frames are in {} already and \
             stay as they are",
            syntax_name(to.uid())
        );
    }

    let transcoded = engine.transcode_from(&file, to, source).map_err(|err| {
        (
            status_of(&err),
            format!("dcmkit conv: cannot convert {input}: {}", reason(&err)),
        )
    })?;

    warn_all(&transcoded.warnings);
    for issue in &transcoded.issues {
        eprintln!("dcmkit conv: note: {issue}");
    }
    if engine.adds_loss(from, to) == Some(true) {
        let original = file
            .dataset
            .get(tags::SOP_INSTANCE_UID)
            .and_then(|element| element.strings().ok())
            .and_then(|values| values.first().map(|uid| uid.trim().to_owned()));
        match (&transcoded.sop_instance_uid, original) {
            (Some(new), Some(original)) => eprintln!(
                "dcmkit conv: note: lossy compression: the image is a new instance with SOP \
                 Instance UID {new}; the original is {original}"
            ),
            (Some(new), None) => eprintln!(
                "dcmkit conv: note: lossy compression: the image is a new instance with SOP \
                 Instance UID {new}"
            ),
            (None, Some(original)) => eprintln!(
                "dcmkit conv: note: lossy compression: the SOP Instance UID {original} is \
                 kept, which departs from PS3.3 §C.7.6.1.1.5"
            ),
            (None, None) => {}
        }
    }
    Ok(transcoded.bytes)
}

/// `warnings` printed to stderr as those of the read are: what the writer left out of the data set,
/// such as group 0002 elements in it, or wrote with VR UN.
fn warn_all(warnings: &[WriteWarning]) {
    for warning in warnings {
        eprintln!("dcmkit conv: warning: {warning}");
    }
}

/// The bytes `written`, its warnings printed ([`warn_all`]).
fn warned(written: Written) -> Vec<u8> {
    warn_all(&written.warnings);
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
        Err((status, message)) => {
            eprintln!("{message}");
            ExitCode::from(status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, InputFormat, LossyUid, convert_dicom, parse_args};
    use dcmkit::dictionary::uids;
    use dcmkit::encoding::{
        DeflateLevel, EncodeOptions, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA,
        ReadLengths, SequenceLength, TransferSyntax,
    };
    use std::ffi::OsString;
    use std::io::{Cursor, Read, Seek, SeekFrom};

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
    fn compressed_and_unknown_transfer_syntaxes() {
        // Covers: REQ-TOOL-0003
        // A compressed target is named like any other; whether it can be written is a matter of
        // the encoders, which the run decides (exit status 2 there).
        for (name, uid) in [
            ("JPEGBaseline8Bit", uids::JPEG_BASELINE8_BIT),
            ("rlelossless", uids::RLE_LOSSLESS),
            ("JPEG2000", uids::JPEG2000),
        ] {
            let by_name = parse(&["--ts", name, "a", "b"]).expect("parses");
            assert_eq!(by_name.to, TransferSyntax::from_uid(uid), "{name}");
        }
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
    fn lossy_options() {
        // Covers: REQ-TOOL-0003
        let none = parse(&["a", "b"]).expect("parses");
        assert_eq!(none.jpeg_quality, None);
        assert!(!none.allow_lossy);
        assert_eq!(none.lossy_uid, LossyUid::New);
        for quality in 1..=100_u8 {
            let text = quality.to_string();
            let spaced = parse(&["--jpeg-quality", &text, "a", "b"]).expect("parses");
            let joined = format!("--jpeg-quality={quality}");
            let joined = parse(&[&joined, "a", "b"]).expect("parses");
            assert_eq!(
                (spaced.jpeg_quality, joined.jpeg_quality),
                (Some(quality), Some(quality))
            );
        }
        for bad in ["0", "101", "-5", "high", "80.5", "256", " 80"] {
            let refused = parse(&["--jpeg-quality", bad, "a", "b"]).expect_err("refused");
            assert_eq!(refused.0, 2, "{bad}");
            let expected = format!("dcmkit conv: JPEG quality {bad} is not one of 1 to 100");
            assert!(refused.1.starts_with(&expected), "{}", refused.1);
        }
        for args in [&["--jpeg-quality"][..], &["--jpeg-quality=", "a", "b"]] {
            let missing = parse(args).expect_err("refused");
            assert!(missing.1.starts_with("dcmkit conv: --jpeg-quality needs"));
        }
        // Only the options themselves can be wrong: with any target, and with JSON, they parse.
        let all = parse(&[
            "--allow-lossy",
            "--lossy-uid",
            "keep",
            "--jpeg-quality=50",
            "--from=json",
            "--ts",
            "RLELossless",
            "a",
            "b",
        ])
        .expect("parses");
        assert!(all.allow_lossy);
        assert_eq!(all.lossy_uid, LossyUid::Keep);
        let new = parse(&["--lossy-uid=new", "a", "b"]).expect("parses");
        assert_eq!(new.lossy_uid, LossyUid::New);
        let keep = parse(&["--lossy-uid", "keep", "a", "b"]).expect("parses");
        assert_eq!(keep.lossy_uid, LossyUid::Keep);
        for (args, message) in [
            (
                &["--lossy-uid", "old", "a", "b"][..],
                "unknown lossy UID policy old",
            ),
            (&["--lossy-uid"], "--lossy-uid needs"),
            (&["--lossy-uid=", "a", "b"], "--lossy-uid needs"),
        ] {
            let refused = parse(args).expect_err("refused");
            assert_eq!(refused.0, 2, "{args:?}");
            assert!(refused.1.starts_with(&format!("dcmkit conv: {message}")));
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

    /// A source that says it holds `claimed` bytes, as a file does when its size is asked, but
    /// holds those of `inner` only: a file that was cut short while it is read.
    struct Shrunk {
        inner: Cursor<Vec<u8>>,
        claimed: u64,
    }

    impl Read for Shrunk {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl Seek for Shrunk {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            match to {
                SeekFrom::End(offset) => {
                    let end = self.claimed.checked_add_signed(offset).expect("in range");
                    self.inner.seek(SeekFrom::Start(end))
                }
                other => self.inner.seek(other),
            }
        }
    }

    /// An explicit-VR file of two frames of 1024 by 1024 8-bit samples: the Pixel Data is longer
    /// than `DEFER_VALUES_ABOVE`.
    fn two_frames() -> Vec<u8> {
        use dcmkit::core::Vr;
        use dcmkit::dictionary::tags;
        use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
        use dcmkit::parser::{WriteOptions, write_file};

        let mut set = Dataset::new();
        set.set_str(tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
            .expect("sets");
        set.set_str(tags::SOP_INSTANCE_UID, "2.25.9300")
            .expect("sets");
        set.set_u16s(tags::SAMPLES_PER_PIXEL, &[1]).expect("sets");
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("sets");
        set.set_str(tags::NUMBER_OF_FRAMES, "2").expect("sets");
        set.set_u16s(tags::ROWS, &[1024]).expect("sets");
        set.set_u16s(tags::COLUMNS, &[1024]).expect("sets");
        set.set_u16s(tags::BITS_ALLOCATED, &[8]).expect("sets");
        set.set_u16s(tags::BITS_STORED, &[8]).expect("sets");
        set.set_u16s(tags::HIGH_BIT, &[7]).expect("sets");
        set.set_u16s(tags::PIXEL_REPRESENTATION, &[0])
            .expect("sets");
        let pixels: Vec<u8> = (0..2_u32 << 20)
            .map(|index| u8::try_from(index % 251).expect("small"))
            .collect();
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));
        let file = DicomFile::new(FileMeta::default(), set);
        write_file(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::new(),
        )
        .expect("writes")
        .bytes
    }

    #[test]
    fn a_source_that_ends_early_is_an_error_not_a_file() {
        // Covers: REQ-TOOL-0003
        let bytes = two_frames();
        for to in ["RLELossless", "ImplicitVRLittleEndian"] {
            let args = parse(&["--ts", to, "in.dcm", "out.dcm"]).expect("parses");
            // Whole, it converts.
            let mut whole = Cursor::new(bytes.clone());
            let converted = convert_dicom(&args, &mut whole).expect("converts");
            assert!(!converted.is_empty(), "{to}");

            // Cut inside the second frame after its size was taken.
            let cut = bytes.len() - (700 << 10);
            let mut shrunk = Shrunk {
                inner: Cursor::new(bytes[..cut].to_vec()),
                claimed: bytes.len() as u64,
            };
            let (status, message) = convert_dicom(&args, &mut shrunk).expect_err("fails");
            assert_eq!(status, 1, "{to}: {message}");
            assert!(
                message.starts_with("dcmkit conv: cannot convert in.dcm: "),
                "{to}: {message}"
            );
        }
    }
}
