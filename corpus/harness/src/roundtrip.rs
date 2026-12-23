//! Byte-exact round trip (REQ-PARSE-0009): a file read and written back in its own transfer
//! syntax, as it was read, must reproduce its bytes.

use std::borrow::Cow;

use dcmkit::core::Tag;
use dcmkit::encoding::{TransferSyntax, inflate};
use dcmkit::object::{Dataset, DicomFile, TagPath};
use dcmkit::parser::{IllegalReason, WriteOptions, WriteWarning, WriteWarningKind};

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
/// [`WriteOptions::pass_through`], and compares. What it writes goes to `sink`. Also returns the
/// warnings of the write: an element kept that a stored data set shall not hold.
pub fn run(
    original: &[u8],
    file: &DicomFile<'_>,
    sink: &mut Sink<'_>,
) -> (Outcome, Vec<WriteWarning>) {
    let Some(ts) = file.meta.transfer_syntax() else {
        return (Outcome::Unwritable("no transfer syntax".into()), Vec::new());
    };
    let written = match dcmkit::parser::write_file(file, ts, WriteOptions::pass_through()) {
        Ok(written) => written,
        Err(e) => return (Outcome::Unwritable(e.to_string()), Vec::new()),
    };
    sink.keep(|| "roundtrip".to_owned(), &written.bytes);
    (compare(ts, &written.bytes, original), written.warnings)
}

/// Checks that `file`, whose pass-through write kept the elements `kept` names (#179), written
/// as `dcmkit conv` writes it, with [`WriteOptions::new`], drops each of them, and reads back
/// without any element a stored data set shall not hold. `None` if it does, or there were none.
pub fn dropped(file: &DicomFile<'_>, kept: &[WriteWarning]) -> Option<String> {
    let ts = file.meta.transfer_syntax()?;
    if kept.is_empty() {
        return None;
    }
    let written = match dcmkit::parser::write_file(file, ts, WriteOptions::new()) {
        Ok(written) => written,
        Err(e) => return Some(format!("written with the defaults: {e}")),
    };
    let paths = |warnings: &[WriteWarning], dropped: bool| -> Vec<TagPath> {
        warnings
            .iter()
            .filter(|warning| {
                matches!(
                    (warning.kind, dropped),
                    (WriteWarningKind::Dropped(_), true) | (WriteWarningKind::Kept(_), false)
                )
            })
            .map(|warning| warning.path.clone())
            .collect()
    };
    if paths(&written.warnings, true) != paths(kept, false) {
        return Some(format!(
            "written with the defaults, dropped {:?}, where the round trip kept {:?}",
            paths(&written.warnings, true),
            paths(kept, false)
        ));
    }
    let read = match dcmkit::parser::read_file(&written.bytes) {
        Ok(read) => read,
        Err(e) => return Some(format!("written with the defaults, does not read: {e}")),
    };
    let left = illegal(&read.dataset);
    (!left.is_empty()).then(|| format!("written with the defaults, still holds {left:?}"))
}

/// The tags of the elements of `dataset`, at any depth, that a stored data set shall not hold.
fn illegal(dataset: &Dataset<'_>) -> Vec<Tag> {
    let mut found = Vec::new();
    for element in dataset {
        if IllegalReason::of(element.tag).is_some() {
            found.push(element.tag);
        }
        for item in element.items().unwrap_or_default() {
            found.extend(illegal(item));
        }
    }
    found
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
        let limit = dcmkit::parser::Limits::DEFAULT_MAX_INFLATED_LEN;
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
    let limit = dcmkit::parser::Limits::DEFAULT_MAX_INFLATED_LEN;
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
