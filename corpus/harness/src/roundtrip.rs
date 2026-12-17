//! Byte-exact round trip (REQ-PARSE-0009): a file read and written back in its own transfer
//! syntax, as it was read, must reproduce its bytes.

use std::borrow::Cow;

use dcmkit_encoding::{TransferSyntax, inflate};
use dcmkit_object::DicomFile;
use dcmkit_parser::WriteOptions;

use crate::interop::Sink;

/// What writing a file back produced.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The same bytes.
    Exact,
    /// Different bytes: where they first differ, and a few bytes from there on each side.
    Differs {
        offset: usize,
        region: &'static str,
        ours: Vec<u8>,
        theirs: Vec<u8>,
    },
    /// The writer refused.
    Unwritable(String),
}

impl Outcome {
    /// One line, for reports.
    pub fn describe(&self) -> String {
        match self {
            Outcome::Exact => "exact".to_owned(),
            Outcome::Unwritable(e) => format!("unwritable: {e}"),
            Outcome::Differs {
                offset,
                region,
                ours,
                theirs,
            } => format!(
                "differs in the {region} at byte {offset}: ours {}, original {}",
                hex(ours),
                hex(theirs)
            ),
        }
    }
}

/// Writes `file` — read from `original` — back in its own transfer syntax with
/// [`WriteOptions::pass_through`], and compares. What it writes goes to `sink`.
pub fn run(original: &[u8], file: &DicomFile<'_>, sink: &mut Sink<'_>) -> Outcome {
    let Some(ts) = file.meta.transfer_syntax() else {
        return Outcome::Unwritable("no transfer syntax".into());
    };
    let written = match dcmkit_parser::write_file(file, ts, WriteOptions::pass_through())
        .map(|written| written.bytes)
    {
        Ok(written) => written,
        Err(e) => return Outcome::Unwritable(e.to_string()),
    };
    sink.keep(|| "roundtrip".to_owned(), &written);
    compare(ts, &written, original)
}

/// Compares `written` with `original`, both Part-10 files in `ts`.
///
/// Under Deflated Explicit VR Little Endian the compressed stream is the compressor's choice,
/// not the encoding's (PS3.5 Annex A.5): everything up to the data set must match, and the
/// data set must match once both streams are inflated.
pub fn compare(ts: TransferSyntax, written: &[u8], original: &[u8]) -> Outcome {
    if ts.is_deflated() {
        let end = meta_end(original).unwrap_or(0);
        if written.get(..end) != original.get(..end) {
            return differs(written, original);
        }
        // The reader's default bound: these files were read under it already.
        let limit = dcmkit_parser::Limits::DEFAULT_MAX_INFLATED_LEN;
        return match (
            inflate(&written[end..], limit),
            inflate(&original[end..], limit),
        ) {
            (Ok(ours), Ok(theirs)) if ours == theirs => Outcome::Exact,
            (Ok(ours), Ok(theirs)) => {
                // Offsets are within the inflated streams.
                let mut outcome = differs(&ours, &theirs);
                if let Outcome::Differs { region, .. } = &mut outcome {
                    *region = "inflated data set";
                }
                outcome
            }
            (Err(e), _) | (_, Err(e)) => Outcome::Unwritable(format!("inflate: {e}")),
        };
    }
    if written == original {
        Outcome::Exact
    } else {
        differs(written, original)
    }
}

/// The encoded data set of the Part-10 file `file` in `ts`, inflated if deflated. `None` if there
/// is no telling where it starts, or it does not inflate.
pub fn data_set(ts: TransferSyntax, file: &[u8]) -> Option<Cow<'_, [u8]>> {
    let bytes = file.get(meta_end(file)?..)?;
    if !ts.is_deflated() {
        return Some(Cow::Borrowed(bytes));
    }
    let limit = dcmkit_parser::Limits::DEFAULT_MAX_INFLATED_LEN;
    inflate(bytes, limit).ok().map(Cow::Owned)
}

fn differs(ours: &[u8], theirs: &[u8]) -> Outcome {
    let offset = ours
        .iter()
        .zip(theirs)
        .position(|(a, b)| a != b)
        .unwrap_or(ours.len().min(theirs.len()));
    let window =
        |bytes: &[u8]| bytes[offset.min(bytes.len())..(offset + 12).min(bytes.len())].to_vec();
    Outcome::Differs {
        offset,
        region: region(theirs, offset),
        ours: window(ours),
        theirs: window(theirs),
    }
}

/// The offset just past the File Meta Information, from its group length.
fn meta_end(file: &[u8]) -> Option<usize> {
    let length = file.get(140..144)?;
    Some(144 + u32::from_le_bytes([length[0], length[1], length[2], length[3]]) as usize)
}

/// Which part of a Part-10 file `offset` falls in.
fn region(file: &[u8], offset: usize) -> &'static str {
    match offset {
        0..128 => "preamble",
        128..132 => "magic",
        _ if meta_end(file).is_some_and(|end| offset < end) => "File Meta Information",
        _ => "data set",
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}
