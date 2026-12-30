//! `dcmkit encapsulate` — make a DICOM file of a JPEG file, the codestream as it is.
//!
//! Usage: `dcmkit encapsulate [options] [--] <in.jpg> <out.dcm>`. The instance is a Secondary
//! Capture Image (PS3.3 §A.8.1) made by `dcmkit::codecs::JpegEncapsulator`, as that type documents:
//! the image is not decoded, its codestream becomes the encapsulated Pixel Data (PS3.5 §8.2.1,
//! Annex A.4), and the transfer syntax is the JPEG one the file's process has.
//!
//! # Options
//! - `-s, --set KEY=VALUE` (repeatable): an attribute of the instance. `KEY` is a keyword of the
//!   dictionary (`PatientName`) or a tag (`0010,0010`, `(0010,0010)`, `00100010`), as `-k` of
//!   `dcmkit find` takes it; `VALUE` is text in the attribute's VR, several values separated by
//!   `\`. A sequence, a binary value and an attribute the dictionary does not name cannot be given
//!   so: `--attributes` does. A value that is not ASCII is encoded in UTF-8, and Specific
//!   Character Set (0008,0005) is `ISO_IR 192` then. The same key given again replaces the one
//!   before.
//! - `--patient-study-of <file>`: a Part-10 file or a DICOM JSON Model document (PS3.18 §F.2) whose
//!   patient and study the image gets (`JpegEncapsulator::with_patient_and_study_of`). Which one it
//!   is, is told by what is in it (the `DICM` prefix after 128 bytes, or else a `{` or `[`), not by
//!   its name. A Part-10 file is read up to its Pixel Data. A JSON document with a `BulkDataURI` is
//!   refused: nothing is fetched.
//! - `--attributes <file.json>`: any attributes, sequences included, from a DICOM JSON Model
//!   document (`JpegEncapsulator::with_attributes`). `-s` wins over it, one attribute at a time.
//! - `--modality CODE`: for `-s Modality=CODE`.
//! - `--photometric VALUE`: the Photometric Interpretation (0028,0004) of a color image: `RGB`,
//!   `YBR_FULL`, `YBR_FULL_422`, `MONOCHROME1` or `MONOCHROME2`, in any case.
//! - `--remove-metadata`: leave Exif, XMP, comments and the other metadata of the file out
//!   (`JpegMetadata::Removed`); it stays by default.
//!
//! Both file names are required. The output is overwritten if it exists, and written only after
//! everything else succeeded. `-` is a file name: nothing is written to stdout, which only `--help`
//! prints to, through [`crate::out`]. `--` ends the options. UIDs are made as
//! `dcmkit::core::Uid::generate` makes them.
//!
//! # What is reported
//! Each thing the library assumed, kept, left out or noticed (`EncapsulateJpegIssue`) goes to
//! stderr as `dcmkit encapsulate: warning: <text>`, in words that name the consequence and the
//! remedy. Where no Modality (0008,0060) was given by any option or file, a note says so. The
//! result is validated (`dcmkit::validate::validate_file`) before it is written: a finding of
//! Error severity stops the command, a warning is listed and the file is written. A finding about
//! an attribute of the patient is listed without the message, which can hold the value.
//!
//! # Exit status
//! 0 when the file was written. 1 when a file cannot be read, is neither a DICOM file nor a DICOM
//! JSON file where it has to be one, or is not valid JSON, or when the output cannot be
//! written. 2 for a usage error, which is found before any file is read, and for a request the
//! library or the validation refuses: a JPEG file that has no transfer syntax, an attribute that
//! contradicts it, two sources of one patient or study that differ, an invalid result. Each says
//! so on stderr, as `dcmkit encapsulate: <in>: <reason>`, and writes nothing. No patient ID, name
//! or issuer is ever on stderr.
//!
//! # Limits
//! The JPEG file is read whole, and must be at most 512 MiB, as must be the attribute files that
//! are JSON; a longer one is not read.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::process::ExitCode;

use dcmkit::codecs::{
    EncapsulateJpegError, EncapsulateJpegIssue, JpegEncapsulator, JpegMetadata,
    PhotometricInterpretation,
};
use dcmkit::core::{CharacterRepertoire, Tag, Vr};
use dcmkit::dictionary::{self, tags};
use dcmkit::object::json::{DecodeError, JsonDecoder};
use dcmkit::object::{Dataset, SpecificCharacterSet};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file_from, write_file};
use dcmkit::validate::{Finding, Severity, validate_file};

use crate::args;
use crate::network::option_value;
use crate::out::Stdout;
use crate::query_retrieve::parse_attribute;

const USAGE: &str =
    "usage: dcmkit encapsulate [-s KEY=VALUE]... [--modality CODE] [--photometric VALUE]
                         [--patient-study-of <file>] [--attributes <file.json>]
                         [--remove-metadata] [--] <in.jpg> <out.dcm>

Makes a DICOM file, a Secondary Capture Image, of a JPEG file. The image is not decoded: the
JPEG codestream becomes the pixel data as it is, in the transfer syntax of its process (Baseline,
Extended, Lossless). <out.dcm> is overwritten if it exists, and written only if all went well.

  -s, --set KEY=VALUE   an attribute: KEY a keyword (PatientName) or a tag (0010,0010), VALUE its
                        text, several values separated by a backslash. Not for sequences or
                        binary values: --attributes is. Repeatable; a key again replaces its
                        value. A value that is not ASCII is written in UTF-8 (ISO_IR 192)
  --modality CODE       for -s Modality=CODE, such as XC (a photo) or OT. The standard permits
                        none for this kind of image, but many archives want one
  --photometric VALUE   what the three color components are, if the file does not say: RGB,
                        YBR_FULL, YBR_FULL_422 (the usual in Baseline), MONOCHROME1, MONOCHROME2
  --patient-study-of <file>
                        the patient and the study of this Part-10 file or DICOM JSON file (told
                        apart by what is in them): the image is put into that study, in a new
                        series. A Part-10 file is read up to its pixel data
  --attributes <file.json>
                        any attributes, sequences too, from a DICOM JSON Model file; -s wins over it
  --remove-metadata     leave Exif, XMP, comments and other metadata out of the pixel data;
                        it stays by default, and the report says how much
  -h, --help            print this help
  --                    end of options: what follows are file names, even if they start with -

Values given with -s are visible in the shell history and in the list of processes. Patient data
is better given by --patient-study-of or --attributes.

What was assumed, kept or left out is reported on stderr as `warning:` lines. The result is
validated before it is written: an error finding stops the command.

Exit status: 0 when the file was written; 1 when a file cannot be read or the output cannot be
written; 2 for a usage error, or when the JPEG file, the attributes or the result are refused,
naming file and reason (progressive or CMYK JPEG, an attribute that contradicts the file, two
patients or studies, an invalid result). A --patient-study-of or --attributes file that is
neither DICOM nor valid DICOM JSON, or is malformed, is exit status 1. Warnings go to stderr.";

/// The longest JPEG file read, and the longest attribute file that is JSON: 512 MiB. Both are
/// held whole, and the codestream is no longer than a fragment can be (4 GiB) in any case.
const MAX_FILE_LEN: u64 = 512 << 20;

/// How many bytes of a file say what kind it is.
const HEAD_LEN: u64 = 4096;

/// What `-s` gives: an attribute and its values.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SetArg {
    tag: Tag,
    vr: Vr,
    /// The values, split at the backslash where the VR delimits its values by it.
    values: Vec<String>,
}

/// What the command line asks for.
#[derive(Debug)]
struct Args {
    sets: Vec<SetArg>,
    patient_study_of: Option<OsString>,
    attributes: Option<OsString>,
    photometric: Option<PhotometricInterpretation>,
    remove_metadata: bool,
    input: OsString,
    output: OsString,
}

/// A failure: the exit status and the message for stderr.
#[derive(Debug)]
struct Failure {
    status: u8,
    message: String,
}

impl Failure {
    /// The file or the request is refused: exit status 2.
    fn refused(input: &str, reason: impl std::fmt::Display) -> Self {
        Self {
            status: 2,
            message: format!("dcmkit encapsulate: {input}: {reason}"),
        }
    }

    /// A file cannot be read, or the output written: exit status 1.
    fn io(name: &str, reason: impl std::fmt::Display) -> Self {
        Self {
            status: 1,
            message: format!("dcmkit encapsulate: {name}: {reason}"),
        }
    }
}

/// A usage error: exit status 2 and `message` with the usage after it.
fn usage_error(message: &str) -> (u8, String) {
    (2, format!("dcmkit encapsulate: {message}\n{USAGE}"))
}

/// The value of option `name` that is a file name, as the next argument or after `=`; `None` when
/// `option` is not `name`, an empty name when it is missing.
fn path_option(
    option: &str,
    name: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Option<OsString> {
    if option == name {
        return Some(args.next().unwrap_or_default());
    }
    option
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='))
        .map(OsString::from)
}

/// The attribute and the values `KEY=VALUE` of option `option` gives, or the usage error.
fn parse_set(option: &str, text: &str) -> Result<SetArg, String> {
    let Some((name, value)) = text.split_once('=') else {
        return Err(format!(
            "{option} needs KEY=VALUE: a keyword or a tag, and its value"
        ));
    };
    if name.is_empty() {
        return Err(format!(
            "{option} needs a key: a keyword or a tag, and =VALUE"
        ));
    }
    let tag = parse_attribute(name)
        .ok_or_else(|| format!("{option} {name}: neither a keyword of the dictionary nor a tag"))?;
    if tag == tags::SPECIFIC_CHARACTER_SET {
        return Err(format!(
            "{option} {name}: the character set is chosen by the command: ISO_IR 192 where a \
             value is not ASCII"
        ));
    }
    let entry = dictionary::get(tag).ok_or_else(|| {
        format!(
            "{option} {name}: {tag} is not in the dictionary, so its VR is unknown; \
             --attributes gives such an attribute with its VR"
        )
    })?;
    let vr = match entry.vrs {
        [] => {
            return Err(format!(
                "{option} {name}: the dictionary gives {tag} no VR, so it cannot be encoded"
            ));
        }
        [first, ..] => *first,
    };
    let numeric = matches!(
        vr,
        Vr::Us | Vr::Ss | Vr::Ul | Vr::Sl | Vr::Uv | Vr::Sv | Vr::Fl | Vr::Fd | Vr::At
    );
    if vr.repertoire() == CharacterRepertoire::NotApplicable && !numeric {
        let what = if vr == Vr::Sq {
            "a sequence"
        } else {
            "a binary value"
        };
        return Err(format!(
            "{option} {name}: {tag} is {what} (VR {vr}); give it with --attributes"
        ));
    }
    let values = if value.is_empty() && numeric {
        Vec::new()
    } else if vr.is_backslash_delimited() || numeric {
        value.split('\\').map(str::to_owned).collect()
    } else {
        vec![value.to_owned()]
    };
    let set = SetArg { tag, vr, values };
    // The attribute takes the value, or the usage is wrong now, before any file is read.
    let mut scratch = Dataset::new();
    apply_sets(&mut scratch, std::slice::from_ref(&set))
        .map_err(|reason| format!("{option} {name}: {reason}"))?;
    Ok(set)
}

/// The numbers `values` give, as the type `T` reads them.
fn numbers<T: std::str::FromStr>(set: &SetArg) -> Result<Vec<T>, String> {
    set.values
        .iter()
        .map(|value| {
            value.trim().parse::<T>().map_err(|_| {
                format!(
                    "`{}` is no value of {} (VR {}) that fits it",
                    value.trim(),
                    set.tag,
                    set.vr
                )
            })
        })
        .collect()
}

/// Puts what `sets` give into `dataset`, each replacing the attribute of its tag. A value that is
/// not ASCII makes the data set's character set `ISO_IR 192`, unless it has one already.
fn apply_sets(dataset: &mut Dataset<'_>, sets: &[SetArg]) -> Result<(), String> {
    let wide = sets.iter().any(|set| {
        set.vr.uses_specific_character_set() && set.values.iter().any(|value| !value.is_ascii())
    });
    if wide && matches!(dataset.character_set(), SpecificCharacterSet::Default) {
        dataset
            .set_character_set(SpecificCharacterSet::IsoIr192)
            .map_err(|err| err.to_string())?;
    }
    for set in sets {
        let tag = set.tag;
        let done = match set.vr {
            Vr::Us => dataset.set_u16s(tag, &numbers(set)?),
            Vr::Ss => dataset.set_i16s(tag, &numbers(set)?),
            Vr::Ul => dataset.set_u32s(tag, &numbers(set)?),
            Vr::Sl => dataset.set_i32s(tag, &numbers(set)?),
            Vr::Uv => dataset.set_u64s(tag, &numbers(set)?),
            Vr::Sv => dataset.set_i64s(tag, &numbers(set)?),
            Vr::Fl => dataset.set_f32s(tag, &numbers(set)?),
            Vr::Fd => dataset.set_f64s(tag, &numbers(set)?),
            Vr::At => {
                let values = set
                    .values
                    .iter()
                    .map(|value| {
                        parse_attribute(value.trim()).ok_or_else(|| {
                            format!("`{}` is no tag, as (gggg,eeee) or a keyword", value.trim())
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                dataset.set_tags(tag, &values)
            }
            _ => dataset.set_strs(tag, &set.values),
        };
        done.map_err(|err| err.to_string())?;
    }
    Ok(())
}

/// The Photometric Interpretation `value` names, in any case.
fn parse_photometric(value: &str) -> Result<PhotometricInterpretation, String> {
    match value.to_ascii_uppercase().as_str() {
        "RGB" => Ok(PhotometricInterpretation::Rgb),
        "YBR_FULL" => Ok(PhotometricInterpretation::YbrFull),
        "YBR_FULL_422" => Ok(PhotometricInterpretation::YbrFull422),
        "MONOCHROME1" => Ok(PhotometricInterpretation::Monochrome1),
        "MONOCHROME2" => Ok(PhotometricInterpretation::Monochrome2),
        _ => Err(format!(
            "--photometric needs RGB, YBR_FULL, YBR_FULL_422, MONOCHROME1 or MONOCHROME2, not \
             `{value}`"
        )),
    }
}

/// Parses the arguments after the program name; `Err` carries the exit status and message.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Args, (u8, String)> {
    let mut sets: Vec<SetArg> = Vec::new();
    let mut patient_study_of = None;
    let mut attributes = None;
    let mut photometric = None;
    let mut remove_metadata = false;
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
        if option == "-h" || option == "--help" {
            return Err((0, USAGE.to_owned()));
        } else if option == "--remove-metadata" {
            remove_metadata = true;
        } else if let Some(value) = option_value(option, "-s", &mut args)
            .map(|value| ("-s", value))
            .or_else(|| option_value(option, "--set", &mut args).map(|value| ("--set", value)))
            .or_else(|| {
                option_value(option, "--modality", &mut args)
                    .map(|value| ("--modality", format!("Modality={value}")))
            })
        {
            let (name, text) = value;
            let set = parse_set(name, &text).map_err(|message| usage_error(&message))?;
            // A key given again replaces the one before.
            sets.retain(|known| known.tag != set.tag);
            sets.push(set);
        } else if let Some(value) = option_value(option, "--photometric", &mut args) {
            photometric = Some(parse_photometric(&value).map_err(|message| usage_error(&message))?);
        } else if let Some(file) = path_option(option, "--patient-study-of", &mut args) {
            if file.is_empty() {
                return Err(usage_error("--patient-study-of needs a file"));
            }
            patient_study_of = Some(file);
        } else if let Some(file) = path_option(option, "--attributes", &mut args) {
            if file.is_empty() {
                return Err(usage_error("--attributes needs a file"));
            }
            attributes = Some(file);
        } else {
            return Err(usage_error(&format!("unknown option {option}")));
        }
    }
    let mut paths = paths.into_iter();
    match (paths.next(), paths.next(), paths.next()) {
        (Some(input), Some(output), None) => Ok(Args {
            sets,
            patient_study_of,
            attributes,
            photometric,
            remove_metadata,
            input,
            output,
        }),
        (_, _, Some(_)) => Err(usage_error("more than two files given")),
        _ => Err((2, USAGE.to_owned())),
    }
}

/// Whether `output` is the file `input`, best effort: the same path, or both exist and are one
/// file.
fn same_file(input: &std::path::Path, output: &std::path::Path) -> bool {
    if input == output {
        return true;
    }
    match (std::fs::canonicalize(input), std::fs::canonicalize(output)) {
        (Ok(input), Ok(output)) => input == output,
        _ => false,
    }
}

/// The bytes of the file `path`, if there are at most [`MAX_FILE_LEN`].
fn read_bounded(path: &OsStr, what: &str) -> Result<Vec<u8>, Failure> {
    let name = path.to_string_lossy();
    let file = File::open(path).map_err(|err| Failure::io(&name, err))?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_LEN + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| Failure::io(&name, err))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_FILE_LEN) {
        return Err(Failure::io(
            &name,
            format!(
                "the {what} is over {} MiB, which is not read",
                MAX_FILE_LEN >> 20
            ),
        ));
    }
    Ok(bytes)
}

/// The one data set of the DICOM JSON Model document `bytes`: an object, or an array of one
/// (PS3.18 §F.2.1). A `BulkDataURI` is refused: nothing is fetched.
fn decode_json(bytes: &[u8]) -> Result<Dataset<'static>, String> {
    let decoder = JsonDecoder::new();
    let first = bytes
        .strip_prefix("\u{FEFF}".as_bytes())
        .unwrap_or(bytes)
        .iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
    let reason = |err: DecodeError| match err {
        DecodeError::UnresolvedBulkData {
            tag, line, column, ..
        }
        | DecodeError::BulkData {
            tag, line, column, ..
        } => format!(
            "{tag}: a BulkDataURI at line {line}, column {column}; the command fetches no bulk \
             data: put the value into the document"
        ),
        other => other.to_string(),
    };
    if first != Some(&b'[') {
        return decoder.read_dataset(bytes).map_err(reason);
    }
    let mut datasets = decoder.read_datasets(bytes).map_err(reason)?;
    match datasets.len() {
        1 => Ok(datasets.swap_remove(0)),
        count => Err(format!(
            "an array of {count} data sets; one object, or an array of one, is needed"
        )),
    }
}

/// The data set of the DICOM JSON file `path`.
fn read_json(path: &OsStr) -> Result<Dataset<'static>, Failure> {
    let bytes = read_bounded(path, "file")?;
    decode_json(&bytes).map_err(|reason| Failure::io(&path.to_string_lossy(), reason))
}

/// The attributes of the patient and the study that `path`, a Part-10 file or a DICOM JSON file,
/// holds, told apart by what is in it.
fn read_patient_study(path: &OsStr) -> Result<Dataset<'static>, Failure> {
    let name = path.to_string_lossy();
    let mut file = File::open(path).map_err(|err| Failure::io(&name, err))?;
    let mut head = Vec::new();
    (&mut file)
        .take(HEAD_LEN)
        .read_to_end(&mut head)
        .map_err(|err| Failure::io(&name, err))?;
    // PS3.10 §7.1: a File Preamble of 128 bytes, then `DICM`.
    if head.get(128..132) == Some(b"DICM".as_slice()) {
        file.seek(SeekFrom::Start(0))
            .map_err(|err| Failure::io(&name, err))?;
        let options = ReadOptions::new().with_stop_before(tags::PIXEL_DATA);
        let read = read_file_from(&mut BufReader::new(file), options)
            .map_err(|err| Failure::io(&name, err))?;
        for warning in &read.warnings {
            eprintln!("dcmkit encapsulate: warning: {name}: {warning}");
        }
        return Ok(read.dataset);
    }
    let first = head
        .strip_prefix("\u{FEFF}".as_bytes())
        .unwrap_or(&head)
        .iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
    if matches!(first, Some(b'{' | b'[')) {
        return read_json(path);
    }
    Err(Failure::io(
        &name,
        "neither a DICOM file (no DICM after the first 128 bytes) nor a DICOM JSON file (it does \
         not start with { or [)",
    ))
}

/// The first value of the text attribute `tag` of `dataset`, if there is one.
fn text_of(dataset: Option<&Dataset<'_>>, tag: Tag) -> Option<String> {
    let texts = dataset?.get(tag)?.strings().ok()?;
    let first = texts.first()?.trim().to_owned();
    (!first.is_empty()).then_some(first)
}

/// The attribute as the messages name it: `Study Instance UID (0020,000D)`.
fn named(tag: Tag) -> String {
    match dictionary::get(tag) {
        Some(entry) => format!("{} {tag}", entry.name),
        None => tag.to_string(),
    }
}

/// `issue` as the text of a warning: what it means for the image, and what to do.
fn issue_text(issue: &EncapsulateJpegIssue, remove_metadata: bool) -> String {
    match issue {
        EncapsulateJpegIssue::ColorSpaceAssumed {
            photometric_interpretation,
        } => {
            // Baseline takes YBR_FULL_422 for YCbCr, a lossless image takes YBR_FULL (PS3.5
            // Tables 8.2.1-1 and 8.2.1-2), and each also takes RGB: the other reading is the fix.
            let fix = if *photometric_interpretation == PhotometricInterpretation::Rgb {
                "--photometric YBR_FULL if they are luma and chroma, or --photometric RGB to \
                 say that they are red, green and blue"
            } else {
                "--photometric RGB if they are red, green and blue, or --photometric \
                 YBR_FULL_422 to say that they are luma and chroma"
            };
            format!(
                "nothing in the file says what its three color components are, so \
                 {photometric_interpretation} is assumed, as is usual for this kind of JPEG; if \
                 the colors look wrong, say what they are with {fix}"
            )
        }
        EncapsulateJpegIssue::ColorSpaceContradicted { given, marked } => format!(
            "--photometric (or the attributes) gives {given}, but the markers of the file say \
             {marked}; {given} is used, and shows wrong colors if the file is right"
        ),
        EncapsulateJpegIssue::MetadataKept { len } if remove_metadata => format!(
            "{len} bytes of metadata stay in the image all the same, though --remove-metadata \
             was given: without them the colors of the image would be read otherwise"
        ),
        EncapsulateJpegIssue::MetadataKept { len } => format!(
            "{len} bytes of metadata stay in the image: Exif can hold the place, the time and the \
             device of a photo, and comments can hold names. No DICOM tool looks for it there, and \
             de-identification does not remove it. --remove-metadata leaves it out"
        ),
        EncapsulateJpegIssue::MetadataRemoved { len } => {
            format!(
                "{len} bytes of metadata (Exif, XMP, comments and the like) are left out of the image"
            )
        }
        EncapsulateJpegIssue::ThumbnailKept => "the image has a small picture of itself in its \
             JFIF segment, which stays, also with --remove-metadata: it can show how the image \
             looked before it was edited"
            .to_owned(),
        EncapsulateJpegIssue::Orientation { value } => format!(
            "the picture is stored turned or mirrored (Exif orientation {value}), which DICOM \
             cannot say: viewers will show it turned. Only turning the picture upright, and \
             encoding it again, changes that"
        ),
        EncapsulateJpegIssue::BytesAfterEnd { len } => format!(
            "{len} bytes follow the end of the image, such as a second picture or a video, and \
             are left out"
        ),
        EncapsulateJpegIssue::NewStudy => "the file of --patient-study-of has no Study Instance \
             UID, so the image is in a new study"
            .to_owned(),
        other => other.to_string(),
    }
}

/// What the two sources of patient and study gave, for the message of a difference.
struct Sources {
    /// The Study Instance UID and the Timezone Offset From UTC of the attributes given.
    given: (Option<String>, Option<String>),
    /// The same of the file of `--patient-study-of`.
    other: (Option<String>, Option<String>),
}

/// Why two sources differ, in words the user can act on. Only the values of the study and of the
/// time zone are shown: those of the patient, and of the issuer of its ID, never are.
fn differ_text(tag: Tag, sources: &Sources) -> String {
    let (what, values) = if tag == tags::STUDY_INSTANCE_UID {
        ("studies", Some((&sources.given.0, &sources.other.0)))
    } else if tag == tags::TIMEZONE_OFFSET_FROM_UTC {
        ("time zones", Some((&sources.given.1, &sources.other.1)))
    } else if tag == tags::PATIENT_ID {
        ("patient IDs", None)
    } else {
        ("issuers of the patient ID", None)
    };
    let detail = match values {
        Some((Some(given), Some(other))) => {
            format!(": {given} in the attributes given, {other} in the file of --patient-study-of")
        }
        _ => format!(" ({})", named(tag)),
    };
    format!(
        "the attributes given and the file of --patient-study-of give two different {what}{detail}. \
         Use files of one patient and study, or give the patient yourself (-s, --attributes) \
         without --patient-study-of to put the image into another study"
    )
}

/// Why `err` is a refusal, as a failure of `input`.
fn encapsulate_failure(input: &str, err: &EncapsulateJpegError, sources: &Sources) -> Failure {
    match err {
        &EncapsulateJpegError::SourcesDiffer { tag } => {
            Failure::refused(input, differ_text(tag, sources))
        }
        other => Failure::refused(input, other),
    }
}

/// Whether the message of `finding` could hold a value of the patient: it is about an attribute
/// of group 0010, or of a person name.
fn is_of_patient(finding: &Finding) -> bool {
    finding.path.steps().iter().any(|step| {
        step.tag.group == 0x0010
            || dictionary::get(step.tag).is_some_and(|entry| entry.vrs.contains(&Vr::Pn))
    })
}

/// `finding` as a line of stderr; without its message where that could hold a value of the patient.
fn finding_text(finding: &Finding) -> String {
    if is_of_patient(finding) {
        format!(
            "{} {} {}: (the message is not shown: it can hold a value of the patient)",
            finding.rule, finding.severity, finding.path
        )
    } else {
        finding.to_string()
    }
}

/// Validates `file`, listing the findings of Error and Warning severity on stderr; an error
/// finding is a refusal.
fn check_valid(input: &str, file: &dcmkit::object::DicomFile<'_>) -> Result<(), Failure> {
    let report = validate_file(file);
    let mut invalid = false;
    for finding in &report.findings {
        if finding.severity == Severity::Error {
            invalid = true;
            eprintln!("dcmkit encapsulate: error: {}", finding_text(finding));
        } else if finding.severity == Severity::Warning {
            eprintln!("dcmkit encapsulate: warning: {}", finding_text(finding));
        }
    }
    if invalid {
        return Err(Failure::refused(
            input,
            "the instance is not valid by the findings above, so nothing is written",
        ));
    }
    Ok(())
}

/// Makes and writes as `args` say.
fn run(args: &Args) -> Result<(), Failure> {
    let input = args.input.to_string_lossy();
    let input = input.as_ref();
    for source in [
        Some(&args.input),
        args.patient_study_of.as_ref(),
        args.attributes.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if same_file(source.as_ref(), args.output.as_ref()) {
            return Err(Failure::refused(
                &source.to_string_lossy(),
                "the output is this file, which is not overwritten",
            ));
        }
    }

    let jpeg = read_bounded(&args.input, "JPEG file")?;
    let mut attributes = match &args.attributes {
        Some(path) => read_json(path)?,
        None => Dataset::new(),
    };
    apply_sets(&mut attributes, &args.sets).map_err(|reason| Failure::refused(input, reason))?;
    if let Some(photometric) = &args.photometric {
        attributes
            .set_str(tags::PHOTOMETRIC_INTERPRETATION, photometric.as_str())
            .map_err(|err| Failure::refused(input, err))?;
    }
    let patient_study = match &args.patient_study_of {
        Some(path) => Some(read_patient_study(path)?),
        None => None,
    };
    let sources = Sources {
        given: (
            text_of(Some(&attributes), tags::STUDY_INSTANCE_UID),
            text_of(Some(&attributes), tags::TIMEZONE_OFFSET_FROM_UTC),
        ),
        other: (
            text_of(patient_study.as_ref(), tags::STUDY_INSTANCE_UID),
            text_of(patient_study.as_ref(), tags::TIMEZONE_OFFSET_FROM_UTC),
        ),
    };

    let mut encapsulator = JpegEncapsulator::new().with_attributes(attributes);
    if let Some(dataset) = &patient_study {
        encapsulator = encapsulator.with_patient_and_study_of(dataset);
    }
    if args.remove_metadata {
        encapsulator = encapsulator.with_metadata(JpegMetadata::Removed);
    }
    let made = encapsulator
        .encapsulate(&jpeg)
        .map_err(|err| encapsulate_failure(input, &err, &sources))?;

    for issue in &made.issues {
        eprintln!(
            "dcmkit encapsulate: warning: {}",
            issue_text(issue, args.remove_metadata)
        );
    }
    let has_modality = made
        .file
        .dataset
        .get(tags::MODALITY)
        .is_some_and(|element| element.value_len() > 0);
    if !has_modality {
        eprintln!(
            "dcmkit encapsulate: note: no Modality (0008,0060); the standard permits that for a \
             Secondary Capture Image, but many archives want one, e.g. --modality XC or OT"
        );
    }

    check_valid(input, &made.file)?;

    let syntax = made
        .file
        .meta
        .transfer_syntax()
        .ok_or_else(|| Failure::refused(input, "the instance has no transfer syntax"))?;
    let written = write_file(&made.file, syntax, WriteOptions::new())
        .map_err(|err| Failure::io(input, format!("cannot write the instance: {err}")))?;
    for warning in &written.warnings {
        eprintln!("dcmkit encapsulate: warning: {warning}");
    }
    // Only now, so that a failure above leaves no output behind.
    std::fs::write(&args.output, written.bytes).map_err(|err| {
        Failure::io(
            &args.output.to_string_lossy(),
            format!("cannot write: {err}"),
        )
    })
}

/// Runs the subcommand with the arguments after its name; returns the exit status.
pub(crate) fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err((0, message)) => {
            let mut stdout = Stdout::new("dcmkit encapsulate");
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
        Err(Failure { status, message }) => {
            eprintln!("{message}");
            ExitCode::from(status)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_args, parse_photometric, parse_set};
    use dcmkit::codecs::PhotometricInterpretation;
    use dcmkit::dictionary::tags;
    use std::ffi::OsString;

    fn parse(args: &[&str]) -> Result<super::Args, (u8, String)> {
        parse_args(args.iter().map(OsString::from))
    }

    // Covers: REQ-TOOL-0010
    #[test]
    fn keys_are_keywords_or_tags_and_values_are_split_by_the_backslash() {
        let by_keyword = parse_set("-s", "ImageType=ORIGINAL\\PRIMARY").expect("parses");
        let by_tag = parse_set("-s", "(0008,0008)=ORIGINAL\\PRIMARY").expect("parses");
        assert_eq!(by_keyword, by_tag);
        assert_eq!(by_keyword.values, ["ORIGINAL", "PRIMARY"]);
        let long = parse_set("-s", "StudyDescription=a\\b").expect("parses");
        assert_eq!(long.values, ["a", "b"], "LO has several values");
        let text = parse_set("-s", "ImageComments=a\\b").expect("parses");
        assert_eq!(text.values, ["a\\b"], "LT has one");
    }

    // Covers: REQ-TOOL-0010
    #[test]
    fn a_key_that_cannot_be_given_is_a_usage_error_naming_why() {
        for (text, reason) in [
            ("PatientName", "needs KEY=VALUE"),
            ("=x", "needs a key"),
            ("NoSuchKeyword=x", "neither a keyword"),
            ("0009,1001=x", "not in the dictionary"),
            ("SpecificCharacterSet=ISO_IR 100", "chosen by the command"),
            ("ReferencedStudySequence=x", "a sequence"),
            ("PixelData=x", "a binary value"),
            ("StudyDate=xxx", "StudyDate"),
            ("Rows=many", "fits it"),
            ("Rows=70000", "fits it"),
        ] {
            let message = parse_set("-s", text).expect_err(text);
            assert!(message.contains(reason), "{text}: {message}");
        }
    }

    // Covers: REQ-TOOL-0010
    #[test]
    fn the_options_are_read() {
        let args = parse(&[
            "-s",
            "PatientID=1",
            "--set=PatientName=A",
            "--modality",
            "XC",
            "--photometric=ybr_full_422",
            "--patient-study-of",
            "a.dcm",
            "--attributes=b.json",
            "--remove-metadata",
            "--",
            "-in.jpg",
            "out.dcm",
        ])
        .expect("parses");
        let tags: Vec<_> = args.sets.iter().map(|set| set.tag).collect();
        assert_eq!(tags, [tags::PATIENT_ID, tags::PATIENT_NAME, tags::MODALITY]);
        assert_eq!(
            args.photometric,
            Some(PhotometricInterpretation::YbrFull422)
        );
        assert_eq!(
            args.patient_study_of.as_deref().and_then(|p| p.to_str()),
            Some("a.dcm")
        );
        assert_eq!(
            args.attributes.as_deref().and_then(|p| p.to_str()),
            Some("b.json")
        );
        assert!(args.remove_metadata);
        assert_eq!(args.input.to_str(), Some("-in.jpg"));
    }

    // Covers: REQ-TOOL-0010
    #[test]
    fn a_key_given_again_replaces_the_one_before() {
        let args = parse(&[
            "-s",
            "PatientID=1",
            "--modality",
            "XC",
            "-s",
            "PatientID=2",
            "a",
            "b",
        ])
        .expect("parses");
        assert_eq!(args.sets.len(), 2);
        assert_eq!(
            args.sets.last().map(|set| set.values.clone()),
            Some(vec!["2".to_owned()])
        );
    }

    // Covers: REQ-TOOL-0010
    #[test]
    fn photometric_values_are_the_five_in_any_case() {
        assert_eq!(parse_photometric("rgb"), Ok(PhotometricInterpretation::Rgb));
        assert_eq!(
            parse_photometric("Monochrome2"),
            Ok(PhotometricInterpretation::Monochrome2)
        );
        assert!(parse_photometric("PALETTE COLOR").is_err());
    }

    // Covers: REQ-TOOL-0010
    #[test]
    fn missing_or_extra_operands_and_unknown_options_are_usage_errors() {
        for args in [
            &["a.jpg"][..],
            &["a", "b", "c"],
            &["--bogus", "a", "b"],
            &["--photometric", "RED", "a", "b"],
            &["-s"],
            &["--patient-study-of"],
        ] {
            let (status, _) = parse(args).expect_err("is refused");
            assert_eq!(status, 2, "{args:?}");
        }
    }
}
