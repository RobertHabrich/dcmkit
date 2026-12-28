//! Transcoding (REQ-PARSE-0010): a file that writes back byte for byte, taken to each of the other
//! uncompressed transfer syntaxes and back, must come back as the requirement says.
//!
//! The file's bytes are not quite what comes back: a data-set Group Length is encoding metadata, so
//! a wrong one comes back right. The baseline is therefore the original with its Group Lengths
//! recomputed, which is what transcoding the file to its own syntax gives. That this differs from
//! the original in Group Length values and nothing else is checked, and every file where it
//! differs at all is named: no file gets to pass on a correction nobody sees.
//!
//! Whether a Group Length is right is decided here, not by the writer: [`walk_group_lengths`]
//! measures each group in the encoded bytes, from the offsets the token reader gives. Every output
//! must be right by that measure, and a file is listed as corrected only where the original is
//! wrong by it, in just the Group Lengths that changed.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ByteOrder, Length, TransferSyntax, implicit_vr, uses_long_length_form};
use dcmkit::object::dicomdir::{Directory, DirectoryCode};
use dcmkit::object::{DataElement, Dataset, DicomFile, Value};
use dcmkit::parser::{
    Token, TokenReader, TranscodeError, WriteError, WriteOptions, read_file, transcode,
};

use crate::interop::Sink;
use crate::roundtrip;

/// The uncompressed transfer syntaxes, every pair of which converts.
pub const UNCOMPRESSED: [TransferSyntax; 4] = [
    TransferSyntax::ImplicitVrLittleEndian,
    TransferSyntax::ExplicitVrLittleEndian,
    TransferSyntax::ExplicitVrBigEndian,
    TransferSyntax::DeflatedExplicitVrLittleEndian,
];

/// What taking one file through all pairs did.
#[derive(Debug, Default)]
pub struct Findings {
    /// The trips there and back that reproduced the baseline's bytes.
    pub identical: usize,
    /// The trips through Implicit VR that kept tags, order and value bytes, changed nothing the
    /// requirement does not allow, and were byte-identical on the second trip.
    pub through_implicit: usize,
    /// The trips refused, as they must be for a Media Storage Directory to any syntax but
    /// Explicit VR Little Endian (PS3.10 §8.6).
    pub refused: usize,
    /// Media Storage Directories in another syntax converted to Explicit VR Little Endian, the
    /// one trip there is for them: their record offsets written anew, their directory read back
    /// with the same diagnostics but for the transfer syntax's.
    pub directories_converted: usize,
    /// The data-set Group Lengths that were wrong and come back corrected: where, and how.
    pub corrected_group_lengths: Vec<String>,
    /// What did not hold.
    pub problems: Vec<String>,
}

impl Findings {
    /// One line, for reports.
    pub fn describe(&self) -> String {
        let mut line = format!(
            "{} identical, {} through implicit, {} refused, {} directories converted",
            self.identical, self.through_implicit, self.refused, self.directories_converted
        );
        if !self.corrected_group_lengths.is_empty() {
            line.push_str(", group lengths corrected: ");
            line.push_str(&self.corrected_group_lengths.join(", "));
        }
        for problem in &self.problems {
            line.push_str("; ");
            line.push_str(problem);
        }
        line
    }
}

/// Takes `file`, read from `original`, through every pair, or `None` if its transfer syntax is
/// not one of the four. Every file written goes to `sink`.
pub fn run(original: &[u8], file: &DicomFile<'_>, sink: &mut Sink<'_>) -> Option<Findings> {
    let source = file.meta.transfer_syntax()?;
    if !UNCOMPRESSED.contains(&source) {
        return None;
    }
    let mut findings = Findings::default();
    if is_directory(file) && source != TransferSyntax::ExplicitVrLittleEndian {
        // A Media Storage Directory is written in Explicit VR Little Endian only (PS3.10 §8.6):
        // not even to its own syntax, so the one trip is there.
        match directory_to_explicit(file, sink) {
            Ok(()) => findings.directories_converted += 1,
            Err(why) => findings.problems.push(why),
        }
        return Some(findings);
    }
    let options = WriteOptions::pass_through();
    let baseline = match transcode(file, source, options).map(|written| written.bytes) {
        Ok(baseline) => {
            sink.keep(
                || format!("transcode to its own {}", name(source)),
                &baseline,
            );
            baseline
        }
        Err(e) => {
            findings.problems.push(format!("to its own syntax: {e}"));
            return Some(findings);
        }
    };
    if let Err(why) = right_group_lengths(source, &baseline) {
        findings.problems.push(format!("to its own syntax: {why}"));
        return Some(findings);
    }
    if roundtrip::compare(source, &baseline, original) != roundtrip::Outcome::Exact {
        match corrected_group_lengths_only(source, &baseline, original) {
            Ok(corrected) => findings.corrected_group_lengths = corrected,
            Err(why) => {
                findings
                    .problems
                    .push(format!("to its own syntax, beyond Group Lengths: {why}"));
                return Some(findings);
            }
        }
    }

    for target in UNCOMPRESSED.into_iter().filter(|&t| t != source) {
        if let Err(why) = trip(file, source, target, &baseline, &mut findings, sink) {
            findings
                .problems
                .push(format!("{} -> {}: {why}", name(source), name(target)));
        }
    }
    Some(findings)
}

/// Converts `file`, a Media Storage Directory in another syntax, to Explicit VR Little Endian,
/// which writes its record offsets anew: its directory must read back with the diagnostics it had,
/// but for the transfer syntax's. There is no way back.
fn directory_to_explicit(file: &DicomFile<'_>, sink: &mut Sink<'_>) -> Result<(), String> {
    let target = TransferSyntax::ExplicitVrLittleEndian;
    let there = transcode(file, target, WriteOptions::pass_through())
        .map_err(|e| format!("to {}: {e}", name(target)))?
        .bytes;
    sink.keep(|| format!("transcode to {}", name(target)), &there);
    let read_there = read_file(&there).map_err(|e| format!("reading there: {e}"))?;
    if read_there.meta.transfer_syntax() != Some(target) {
        return Err("(0002,0010) does not name the target".to_owned());
    }
    right_group_lengths(target, &there).map_err(|why| format!("there: {why}"))?;
    let codes = |directory: &Directory<'_, '_>| -> Vec<DirectoryCode> {
        directory
            .diagnostics()
            .iter()
            .map(|d| d.code)
            .filter(|&code| code != DirectoryCode::NotExplicitVrLittleEndian)
            .collect()
    };
    // A deflated source's records were read in the inflated stream, which may run past the end
    // of the file.
    let before = codes(&Directory::new(file, u64::MAX, None));
    let len = u64::try_from(there.len()).unwrap_or(u64::MAX);
    let after = codes(&Directory::new(&read_there, len, None));
    if before != after {
        return Err(format!(
            "there: the directory reads back with {after:?}, not {before:?}"
        ));
    }
    Ok(())
}

/// The trip from `source` to `target` and back.
fn trip(
    file: &DicomFile<'_>,
    source: TransferSyntax,
    target: TransferSyntax,
    baseline: &[u8],
    findings: &mut Findings,
    sink: &mut Sink<'_>,
) -> Result<(), String> {
    let options = WriteOptions::pass_through();
    let (from, to) = (name(source), name(target));
    let directory = is_directory(file);
    let refused = directory && target != TransferSyntax::ExplicitVrLittleEndian;
    let there = match (
        transcode(file, target, options).map(|written| written.bytes),
        refused,
    ) {
        (Err(TranscodeError::Write(WriteError::DirectoryTransferSyntax { .. })), true) => {
            findings.refused += 1;
            return Ok(());
        }
        (Ok(_), true) => return Err("a Media Storage Directory was not refused".to_owned()),
        (Ok(there), false) => there,
        (Err(e), false | true) => return Err(format!("there: {e}")),
    };
    sink.keep(|| format!("transcode {from} -> {to}"), &there);
    let read_there = read_file(&there).map_err(|e| format!("reading there: {e}"))?;
    if read_there.meta.transfer_syntax() != Some(target) {
        return Err("(0002,0010) does not name the target".to_owned());
    }
    right_group_lengths(target, &there).map_err(|why| format!("there: {why}"))?;
    let drops_vrs = source.is_explicit_vr() && !target.is_explicit_vr();
    let vrs = if drops_vrs {
        Vrs::LostToImplicit
    } else if !source.is_explicit_vr() {
        Vrs::FromImplicit
    } else {
        Vrs::Same
    };
    same_values(&file.dataset, &read_there.dataset, vrs, "")
        .map_err(|why| format!("there: {why}"))?;

    let back = transcode(&read_there, source, options)
        .map_err(|e| format!("back: {e}"))?
        .bytes;
    sink.keep(|| format!("transcode {from} -> {to} -> {from}"), &back);
    if !drops_vrs {
        return match roundtrip::compare(source, &back, baseline) {
            roundtrip::Outcome::Exact => {
                findings.identical += 1;
                Ok(())
            }
            outcome => Err(format!("back: {}", outcome.describe())),
        };
    }

    right_group_lengths(source, &back).map_err(|why| format!("back: {why}"))?;
    let read_back = read_file(&back).map_err(|e| format!("reading back: {e}"))?;
    // Back out of Implicit VR, where the VRs were lost, a transcode refines those of long values.
    same_values(&file.dataset, &read_back.dataset, Vrs::FromImplicit, "")
        .map_err(|why| format!("back: {why}"))?;
    let there_again = transcode(&read_back, target, options)
        .map_err(|e| format!("again: {e}"))?
        .bytes;
    sink.keep(
        || format!("transcode {from} -> {to} -> {from} -> {to}"),
        &there_again,
    );
    let read_again = read_file(&there_again).map_err(|e| format!("reading again: {e}"))?;
    let back_again = transcode(&read_again, source, options)
        .map_err(|e| format!("again: {e}"))?
        .bytes;
    sink.keep(
        || format!("transcode {from} -> {to} -> {from} -> {to} -> {from}"),
        &back_again,
    );
    match roundtrip::compare(source, &back_again, &back) {
        roundtrip::Outcome::Exact => {
            findings.through_implicit += 1;
            Ok(())
        }
        outcome => Err(format!("second trip: {}", outcome.describe())),
    }
}

/// Whether `file` is what `transcode` converts to Explicit VR Little Endian only: its data set
/// holds a Directory Record Sequence, or its File Meta Information names the SOP Class.
fn is_directory(file: &DicomFile<'_>) -> bool {
    let class = file
        .meta
        .elements()
        .get(tags::MEDIA_STORAGE_SOP_CLASS_UID)
        .and_then(DataElement::value_bytes)
        .map(|uid| uid.trim_ascii_end().strip_suffix(b"\0").unwrap_or(uid));
    file.dataset.get(tags::DIRECTORY_RECORD_SEQUENCE).is_some()
        || class == Some(uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes())
}

/// A Group Length as the encoded bytes have it.
#[derive(Debug, PartialEq, Eq)]
struct WalkedGroupLength {
    /// Where it is, as [`same_values`] names it.
    path: String,
    /// What its value says.
    declared: u32,
    /// What the rest of its group at its depth takes.
    actual: u64,
}

impl WalkedGroupLength {
    fn is_right(&self) -> bool {
        u64::from(self.declared) == self.actual
    }
}

/// A Group Length whose group has not ended yet.
struct OpenGroup {
    group: u16,
    path: String,
    declared: u32,
    /// Where the rest of its group starts.
    from: u64,
}

impl OpenGroup {
    fn close(self, at: u64) -> WalkedGroupLength {
        WalkedGroupLength {
            path: self.path,
            declared: self.declared,
            actual: at.saturating_sub(self.from),
        }
    }
}

/// What is open at a point of the walk.
enum Frame {
    /// The top level, or an item.
    Dataset {
        path: String,
        implicit: bool,
        open: Option<OpenGroup>,
    },
    Sequence {
        path: String,
        implicit: bool,
        items: usize,
    },
    PixelData,
}

/// Every Group Length in `dataset`, encoded in `syntax`: each 4-byte (gggg,0000) whose VR is UL or
/// UN, or in an Implicit VR frame where a reader takes it as UL, with what its value says, read in
/// the frame's byte order (a UN's is little endian), and what the rest of its group takes at its
/// depth, up to an element of another group or the end of the item or data set.
///
/// The offsets are the token reader's. Nothing here knows how the bytes were written.
fn walk_group_lengths(
    dataset: &[u8],
    syntax: TransferSyntax,
) -> Result<Vec<WalkedGroupLength>, String> {
    let mut walked = Vec::new();
    let mut reader = TokenReader::new(dataset, syntax);
    let mut frames = vec![Frame::Dataset {
        path: String::new(),
        implicit: !syntax.is_explicit_vr(),
        open: None,
    }];
    while let Some(token) = reader.next_token().map_err(|e| format!("walking: {e}"))? {
        match token {
            Token::Element { offset, header } => {
                let Some(Frame::Dataset {
                    path,
                    implicit,
                    open,
                }) = frames.last_mut()
                else {
                    return Err(format!("walking: {} outside a data set", header.tag));
                };
                if open.as_ref().is_some_and(|o| o.group != header.tag.group)
                    && let Some(ended) = open.take()
                {
                    walked.push(ended.close(offset));
                }
                let here = format!("{path}{}", header.tag);
                let opened = match (header.vr, header.length) {
                    (Vr::Sq, _) | (Vr::Un, Length::Undefined) => Some(Frame::Sequence {
                        path: here,
                        implicit: *implicit || header.vr == Vr::Un,
                        items: 0,
                    }),
                    (_, Length::Undefined) => Some(Frame::PixelData),
                    (vr, Length::Defined(_))
                        if header.tag.is_group_length()
                            && (matches!(vr, Vr::Ul | Vr::Un) || *implicit) =>
                    {
                        let little = vr == Vr::Un
                            || *implicit
                            || syntax.byte_order() == ByteOrder::LittleEndian;
                        let value = reader.read_value().map_err(|e| format!("walking: {e}"))?;
                        if let Ok(value) = <[u8; 4]>::try_from(value) {
                            *open = Some(OpenGroup {
                                group: header.tag.group,
                                path: here,
                                declared: if little {
                                    u32::from_le_bytes(value)
                                } else {
                                    u32::from_be_bytes(value)
                                },
                                from: reader.position(),
                            });
                        }
                        None
                    }
                    _ => None,
                };
                frames.extend(opened);
            }
            Token::ItemStart { .. } => {
                let Some(Frame::Sequence {
                    path,
                    implicit,
                    items,
                }) = frames.last_mut()
                else {
                    return Err("walking: an item outside a sequence".to_owned());
                };
                let item = Frame::Dataset {
                    path: format!("{path}[{items}]"),
                    implicit: *implicit,
                    open: None,
                };
                *items += 1;
                frames.push(item);
            }
            Token::ItemEnd { offset } => {
                if let Some(Frame::Dataset {
                    open: Some(ended), ..
                }) = frames.pop()
                {
                    walked.push(ended.close(offset));
                }
            }
            Token::SequenceEnd { .. } => {
                frames.pop();
            }
            // Bytes of encapsulated Pixel Data, skipped by the next token.
            _ => {}
        }
    }
    if let Some(Frame::Dataset {
        open: Some(ended), ..
    }) = frames.pop()
    {
        walked.push(ended.close(reader.position()));
    }
    Ok(walked)
}

/// Checks every Group Length of the Part-10 file `file` in `syntax` against the walk of its bytes.
fn right_group_lengths(syntax: TransferSyntax, file: &[u8]) -> Result<(), String> {
    let dataset = roundtrip::data_set(syntax, file).ok_or("no data set to walk")?;
    let wrong: Vec<String> = walk_group_lengths(&dataset, syntax)?
        .iter()
        .filter(|walked| !walked.is_right())
        .map(|walked| {
            format!(
                "{} says {}, its group takes {}",
                walked.path, walked.declared, walked.actual
            )
        })
        .collect();
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(format!("wrong Group Length: {}", wrong.join(", ")))
    }
}

/// Checks that `corrected`, the file read from `original` transcoded to its own `syntax`, differs
/// from it only in the values of Group Length elements: the same encoded size, and the same data
/// set but for those, which must be exactly those that the walk of the original's bytes finds
/// wrong, each corrected to what the walk measures. Returns those, as where and how.
fn corrected_group_lengths_only(
    syntax: TransferSyntax,
    corrected: &[u8],
    original: &[u8],
) -> Result<Vec<String>, String> {
    let original_set =
        roundtrip::data_set(syntax, original).ok_or("no data set in the original")?;
    let corrected_set = roundtrip::data_set(syntax, corrected).ok_or("no data set in it")?;
    if corrected_set.len() != original_set.len() {
        return Err("another encoded size".to_owned());
    }
    let ours = read_file(corrected).map_err(|e| format!("reading it: {e}"))?;
    let theirs = read_file(original).map_err(|e| format!("reading the original: {e}"))?;
    same_values(&theirs.dataset, &ours.dataset, Vrs::Same, "")?;
    let mut corrected = Vec::new();
    group_length_changes(&theirs.dataset, &ours.dataset, "", &mut corrected);
    if corrected.is_empty() {
        return Err("the same data set, in other bytes".to_owned());
    }
    let mut wrong: Vec<String> = walk_group_lengths(&original_set, syntax)?
        .iter()
        .filter(|walked| !walked.is_right())
        .map(|walked| format!("{} {} to {}", walked.path, walked.declared, walked.actual))
        .collect();
    let mut changed = corrected.clone();
    wrong.sort();
    changed.sort();
    if changed != wrong {
        return Err(format!(
            "changed {}, where the original's bytes have wrong {}",
            described(&changed),
            described(&wrong)
        ));
    }
    Ok(corrected)
}

/// A list in a problem.
fn described(list: &[String]) -> String {
    if list.is_empty() {
        "nothing".to_owned()
    } else {
        list.join(", ")
    }
}

/// The Group Lengths that differ between `theirs` and `ours`, which [`same_values`] found to agree
/// otherwise.
fn group_length_changes(
    theirs: &Dataset<'_>,
    ours: &Dataset<'_>,
    path: &str,
    changes: &mut Vec<String>,
) {
    for (a, b) in theirs.iter().zip(ours) {
        let path = format!("{path}{}", a.tag);
        match (&a.value, &b.value) {
            (Value::Bytes(x), Value::Bytes(y)) if x != y => {
                changes.push(format!("{path} {} to {}", declared(x), declared(y)));
            }
            (Value::Sequence(x), Value::Sequence(y)) => {
                for (i, (x, y)) in x.iter().zip(y).enumerate() {
                    group_length_changes(x, y, &format!("{path}[{i}]"), changes);
                }
            }
            _ => {}
        }
    }
}

/// The value of a Group Length, as read.
fn declared(value: &[u8]) -> u32 {
    value.try_into().map_or(0, u32::from_le_bytes)
}

/// What a comparison allows of the VRs of two data sets, as REQ-PARSE-0010 limits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Vrs {
    /// No VR changes.
    Same,
    /// A VR may become what a reader assigns without one: [`implicit_vr`], or SS for a dictionary
    /// `US or SS` ([`may_select_ss`]).
    LostToImplicit,
    /// That, or one of the refinements of a transcode out of Implicit VR for a value over 65534
    /// bytes: the VR a multi-VR entry lists with a long length form, or UN where the entry lists
    /// none (PS3.5 §6.2.2).
    FromImplicit,
}

impl Vrs {
    /// Whether a value of `length` bytes under `tag` may go from VR `from` to VR `to`, in a data
    /// set `around` says this of.
    fn allow(self, tag: Tag, from: Vr, to: Vr, length: usize, around: Around) -> bool {
        if from == to {
            return true;
        }
        match self {
            Vrs::Same => false,
            Vrs::LostToImplicit => {
                to == implicit_vr(tag) || (to == Vr::Ss && may_select_ss(tag, around))
            }
            Vrs::FromImplicit => {
                Vrs::LostToImplicit.allow(tag, from, to, length, around)
                    || match dcmkit::dictionary::get(tag).map(|entry| entry.vrs) {
                        Some(_) if length <= 65534 => false,
                        Some(vrs) => {
                            if vrs.iter().any(|&vr| uses_long_length_form(vr)) {
                                vrs.len() > 1 && vrs.contains(&to) && uses_long_length_form(to)
                            } else {
                                to == Vr::Un
                            }
                        }
                        None => false,
                    }
            }
        }
    }
}

/// What selects US or SS in a data set or item.
#[derive(Debug, Clone, Copy, Default)]
struct Around {
    /// Whether the nearest Pixel Representation, its own or that of one around it, is 1.
    signed: bool,
    /// The sequence it is an item of.
    sequence: Option<Tag>,
}

/// Whether the reader may give the element `tag` SS without a VR to read (REQ-PARSE-0019): its
/// dictionary entry is `US or SS`, and the nearest Pixel Representation is 1, or PS3.3 has other
/// rules for it as well, which are not checked here: the LUT Descriptor of a VOI LUT
/// (§C.11.2.1.1), and Real World Value First and Last Value Mapped (§C.7.6.16.2.11.1.2).
fn may_select_ss(tag: Tag, around: Around) -> bool {
    let otherwise = match tag {
        tags::LUT_DESCRIPTOR => around.sequence == Some(tags::VOILUT_SEQUENCE),
        tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED | tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED => {
            true
        }
        _ => false,
    };
    dcmkit::dictionary::get(tag).is_some_and(|entry| entry.vrs == [Vr::Us, Vr::Ss])
        && (around.signed || otherwise)
}

/// Checks that `theirs` and `ours` hold the same tags in the same order, and the same value bytes
/// at every depth, a Group Length's value not counted: it describes the encoding; and that a VR
/// changed only as `vrs` allows.
fn same_values(
    theirs: &Dataset<'_>,
    ours: &Dataset<'_>,
    vrs: Vrs,
    path: &str,
) -> Result<(), String> {
    same_values_under(theirs, ours, vrs, path, Around::default())
}

/// [`same_values`], `around` saying what the data sets around these select.
fn same_values_under(
    theirs: &Dataset<'_>,
    ours: &Dataset<'_>,
    vrs: Vrs,
    path: &str,
    mut around: Around,
) -> Result<(), String> {
    let representation = ours
        .get(tags::PIXEL_REPRESENTATION)
        .and_then(DataElement::value_bytes);
    if let Some([low, high, ..]) = representation {
        around.signed = u16::from_le_bytes([*low, *high]) == 1;
    }
    let mut mine = ours.iter();
    for element in theirs {
        let path = format!("{path}{}", element.tag);
        let Some(other) = mine.next() else {
            return Err(format!("{path} is gone"));
        };
        if element.tag != other.tag {
            return Err(format!("{path} became {}", other.tag));
        }
        let length = other.value_bytes().map_or(0, <[u8]>::len);
        if !vrs.allow(element.tag, element.vr, other.vr, length, around) {
            return Err(format!(
                "{path}: VR {} became {}, which {vrs:?} does not allow",
                element.vr.code(),
                other.vr.code()
            ));
        }
        same_value(element, other, vrs, &path, around)?;
    }
    match mine.next() {
        Some(extra) => Err(format!("{path}{} was added", extra.tag)),
        None => Ok(()),
    }
}

fn same_value(
    theirs: &DataElement<'_>,
    ours: &DataElement<'_>,
    vrs: Vrs,
    path: &str,
    mut around: Around,
) -> Result<(), String> {
    around.sequence = Some(theirs.tag);
    match (&theirs.value, &ours.value) {
        (Value::Bytes(a), Value::Bytes(b)) if a == b || theirs.tag.is_group_length() => Ok(()),
        (Value::Bytes(a), Value::Bytes(b)) => Err(format!(
            "{path}: value bytes differ ({} and {} bytes)",
            a.len(),
            b.len()
        )),
        (Value::Sequence(a), Value::Sequence(b)) if a.len() != b.len() => {
            Err(format!("{path}: {} items became {}", a.len(), b.len()))
        }
        (Value::Sequence(a), Value::Sequence(b)) => {
            a.iter().zip(b).enumerate().try_for_each(|(i, (a, b))| {
                same_values_under(a, b, vrs, &format!("{path}[{i}]"), around)
            })
        }
        _ => Err(format!("{path}: the kind of value changed")),
    }
}

/// A transfer syntax's name in a problem.
pub fn name(syntax: TransferSyntax) -> &'static str {
    dcmkit::dictionary::uid(syntax.uid()).map_or_else(|| syntax.uid(), |entry| entry.keyword)
}

#[cfg(test)]
mod tests {
    use super::{
        Findings, Sink, Vrs, corrected_group_lengths_only, right_group_lengths, run, same_values,
        walk_group_lengths,
    };
    use dcmkit::core::{Tag, Vr};
    use dcmkit::dictionary::{tags, uids};
    use dcmkit::encoding::{ReadLengths, SequenceLength, TransferSyntax};
    use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Value};
    use dcmkit::parser::{WriteOptions, read_file, transcode, write_file};

    const GROUP_LENGTH: Tag = Tag::new(0x0028, 0x0000);

    fn set_of(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
        let mut set = Dataset::new();
        for element in elements {
            set.insert(element);
        }
        set
    }

    fn instance(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
        let mut set = set_of(elements);
        set.insert(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        set.insert(DataElement::bytes(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3.4\0".to_vec(),
        ));
        set
    }

    fn rows() -> DataElement<'static> {
        DataElement::bytes(tags::ROWS, Vr::Us, vec![0x00, 0x02])
    }

    fn findings(set: &Dataset<'static>, ts: TransferSyntax) -> Findings {
        let file = DicomFile::new(FileMeta::default(), set.clone());
        let bytes = write_file(&file, ts, WriteOptions::pass_through())
            .expect("writes")
            .bytes;
        let read = read_file(&bytes).expect("reads");
        run(&bytes, &read, &mut Sink::none()).expect("an uncompressed syntax")
    }

    #[test]
    fn a_right_file_comes_back_identical() {
        let set = instance(vec![
            DataElement::bytes(GROUP_LENGTH, Vr::Ul, 10_u32.to_le_bytes().to_vec()),
            rows(),
        ]);
        let found = findings(&set, TransferSyntax::ImplicitVrLittleEndian);
        assert_eq!(found.problems, Vec::<String>::new());
        assert_eq!(found.identical, 3);
        assert!(found.corrected_group_lengths.is_empty());

        let found = findings(&set, TransferSyntax::ExplicitVrBigEndian);
        assert_eq!(found.problems, Vec::<String>::new());
        assert_eq!((found.identical, found.through_implicit), (2, 1));
    }

    #[test]
    fn a_wrong_group_length_is_named_and_does_not_pass_silently() {
        let set = instance(vec![
            DataElement::bytes(GROUP_LENGTH, Vr::Ul, 7_u32.to_le_bytes().to_vec()),
            rows(),
        ]);
        for ts in [
            TransferSyntax::ExplicitVrLittleEndian,
            TransferSyntax::DeflatedExplicitVrLittleEndian,
        ] {
            let found = findings(&set, ts);
            assert_eq!(found.problems, Vec::<String>::new());
            assert_eq!(found.corrected_group_lengths, ["(0028,0000) 7 to 10"]);
        }
    }

    #[test]
    fn a_directory_is_refused_all_three_trips() {
        let mut meta = Dataset::new();
        for (tag, uid) in [
            (tags::MEDIA_STORAGE_SOP_CLASS_UID, &b"1.2.3\0"[..]),
            (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, &b"1.2.3.4\0"[..]),
        ] {
            meta.insert(DataElement::bytes(tag, Vr::Ui, uid.to_vec()));
        }
        let set = set_of(vec![DataElement::sequence(
            tags::DIRECTORY_RECORD_SEQUENCE,
            vec![],
        )]);
        let options = WriteOptions::pass_through();
        assert_eq!(options.encoding.read_lengths, ReadLengths::Keep);
        let file = DicomFile::new(FileMeta::new(meta), set);
        let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, options)
            .expect("writes")
            .bytes;
        let read = read_file(&bytes).expect("reads");
        let found = run(&bytes, &read, &mut Sink::none()).expect("an uncompressed syntax");
        assert_eq!(found.problems, Vec::<String>::new());
        assert_eq!(found.refused, 3);
    }

    #[test]
    fn a_directory_in_another_syntax_is_converted_to_explicit_vr_little_endian_only() {
        let mut meta = Dataset::new();
        for (tag, uid) in [
            (tags::MEDIA_STORAGE_SOP_CLASS_UID, &b"1.2.3\0"[..]),
            (tags::MEDIA_STORAGE_SOP_INSTANCE_UID, &b"1.2.3.4\0"[..]),
            (
                tags::TRANSFER_SYNTAX_UID,
                TransferSyntax::ImplicitVrLittleEndian.uid().as_bytes(),
            ),
        ] {
            meta.insert(DataElement::bytes(tag, Vr::Ui, uid.to_vec()));
        }
        let set = set_of(vec![DataElement::sequence(
            tags::DIRECTORY_RECORD_SEQUENCE,
            vec![],
        )]);
        let mut bytes = vec![0; 128];
        bytes.extend_from_slice(b"DICM");
        let read = DicomFile::new(FileMeta::new(meta), set);
        assert_eq!(
            read.meta.transfer_syntax(),
            Some(TransferSyntax::ImplicitVrLittleEndian)
        );
        let found = run(&bytes, &read, &mut Sink::none()).expect("an uncompressed syntax");
        assert_eq!(found.problems, Vec::<String>::new());
        assert_eq!((found.directories_converted, found.refused), (1, 0));
    }

    #[test]
    fn a_comparison_sees_what_it_must() {
        let base = set_of(vec![rows()]);
        assert!(same_values(&base, &base, Vrs::Same, "").is_ok());

        // Another value, tag or VR, or a kind of value.
        let other_value = set_of(vec![DataElement::bytes(tags::ROWS, Vr::Us, vec![1, 2])]);
        let other_tag = set_of(vec![DataElement::bytes(tags::COLUMNS, Vr::Us, vec![0, 2])]);
        let other_vr = set_of(vec![DataElement::bytes(tags::ROWS, Vr::Ss, vec![0, 2])]);
        let other_kind = set_of(vec![DataElement::new(
            tags::ROWS,
            Vr::Us,
            Value::Sequence(vec![]),
        )]);
        for other in [&other_value, &other_tag, &other_kind] {
            assert!(same_values(&base, other, Vrs::FromImplicit, "").is_err());
        }
        assert!(same_values(&base, &other_vr, Vrs::Same, "").is_err());

        // One more, or one less.
        let more = set_of(vec![
            rows(),
            DataElement::bytes(tags::COLUMNS, Vr::Us, vec![]),
        ]);
        assert!(same_values(&base, &more, Vrs::Same, "").is_err());
        assert!(same_values(&more, &base, Vrs::Same, "").is_err());

        // At depth.
        let nested = |set: &Dataset<'static>| {
            set_of(vec![DataElement::sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                vec![set.clone()],
            )])
        };
        assert!(same_values(&nested(&base), &nested(&other_value), Vrs::Same, "").is_err());

        // A Group Length's value describes the encoding.
        let length = |n: u32| {
            set_of(vec![DataElement::bytes(
                GROUP_LENGTH,
                Vr::Ul,
                n.to_le_bytes().to_vec(),
            )])
        };
        assert!(same_values(&length(1), &length(2), Vrs::Same, "").is_ok());
    }

    /// A data set with a Group Length of `declared` at each depth, in a UN's items too, of a group
    /// whose size depends on the encoding, followed by an element of another group.
    fn with_group_lengths(declared: u32) -> Dataset<'static> {
        let group = |declared: u32| {
            vec![
                DataElement::bytes(GROUP_LENGTH, Vr::Ul, declared.to_le_bytes().to_vec()),
                rows(),
                DataElement::bytes(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Us, vec![1, 2]),
                DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
            ]
        };
        let mut top = group(declared);
        top.push(DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![set_of(group(declared))],
        ));
        top.push(DataElement::new(
            Tag::new(0x0009, 0x1002),
            Vr::Un,
            Value::Sequence(vec![set_of(group(declared))]),
        ));
        instance(top)
    }

    const FOUR: [TransferSyntax; 4] = [
        TransferSyntax::ImplicitVrLittleEndian,
        TransferSyntax::ExplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ];

    fn transcoded(set: &Dataset<'static>, ts: TransferSyntax) -> Vec<u8> {
        let file = DicomFile::new(FileMeta::default(), set.clone());
        let bytes = write_file(&file, ts, WriteOptions::pass_through())
            .expect("writes")
            .bytes;
        let read = read_file(&bytes).expect("reads");
        transcode(&read, ts, WriteOptions::pass_through())
            .expect("transcodes")
            .bytes
    }

    #[test]
    fn the_walk_measures_groups_at_every_depth_in_every_syntax() {
        let set = with_group_lengths(0);
        for ts in FOUR {
            let file = transcoded(&set, ts);
            let dataset = crate::roundtrip::data_set(ts, &file).expect("a data set");
            let walked = walk_group_lengths(&dataset, ts).expect("walks");
            assert_eq!(walked.len(), 3, "{ts:?}");
            assert!(walked.iter().all(|w| w.is_right()), "{ts:?}: {walked:?}");
            right_group_lengths(ts, &file).expect("right");
            // Rows and (0028,0106): the same in every syntax, as neither takes the long form.
            assert!(walked.iter().all(|w| w.actual == 20), "{ts:?}: {walked:?}");
            let paths: Vec<_> = walked.iter().map(|w| w.path.as_str()).collect();
            assert!(paths.contains(&"(0008,1140)[0](0028,0000)"), "{paths:?}");
            assert!(paths.contains(&"(0009,1002)[0](0028,0000)"), "{paths:?}");
            assert!(paths.contains(&"(0028,0000)"), "{paths:?}");
        }
    }

    /// Finds `needle` in `file` and replaces it, once.
    fn corrupted(file: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
        let at = file
            .windows(needle.len())
            .position(|w| w == needle)
            .expect("found");
        let mut out = file.to_vec();
        out[at..at + with.len()].copy_from_slice(with);
        out
    }

    #[test]
    fn a_corrupted_output_fails_the_walk() {
        // A stale or miscounted value in the bytes, at each frame's own byte order.
        let set = with_group_lengths(0);

        let file = transcoded(&set, TransferSyntax::ExplicitVrLittleEndian);
        let right = [0x28, 0, 0, 0, b'U', b'L', 4, 0, 20, 0, 0, 0];
        let wrong = [0x28, 0, 0, 0, b'U', b'L', 4, 0, 22, 0, 0, 0];
        let bad = corrupted(&file, &right, &wrong);
        let why = right_group_lengths(TransferSyntax::ExplicitVrLittleEndian, &bad).unwrap_err();
        assert!(why.contains("says 22, its group takes 20"), "{why}");

        let file = transcoded(&set, TransferSyntax::ExplicitVrBigEndian);
        let right = [0, 0x28, 0, 0, b'U', b'L', 0, 4, 0, 0, 0, 20];
        let wrong = [0, 0x28, 0, 0, b'U', b'L', 0, 4, 0, 0, 0, 22];
        let bad = corrupted(&file, &right, &wrong);
        let why = right_group_lengths(TransferSyntax::ExplicitVrBigEndian, &bad).unwrap_err();
        assert!(why.contains("says 22, its group takes 20"), "{why}");

        // Little endian inside a UN, in a big-endian stream.
        let right = [0x28, 0, 0, 0, 4, 0, 0, 0, 20, 0, 0, 0];
        let wrong = [0x28, 0, 0, 0, 4, 0, 0, 0, 22, 0, 0, 0];
        let bad = corrupted(&file, &right, &wrong);
        let why = right_group_lengths(TransferSyntax::ExplicitVrBigEndian, &bad).unwrap_err();
        assert!(why.contains("(0009,1002)[0](0028,0000) says 22"), "{why}");
    }

    #[test]
    fn a_un_group_length_is_measured_little_endian_in_big_endian() {
        let ts = TransferSyntax::ExplicitVrBigEndian;
        let set = instance(vec![
            DataElement::bytes(GROUP_LENGTH, Vr::Un, 7_u32.to_le_bytes().to_vec()),
            rows(),
        ]);
        right_group_lengths(ts, &transcoded(&set, ts)).expect("right");
        let found = findings(&set, ts);
        assert_eq!(found.problems, Vec::<String>::new());
        assert_eq!(found.corrected_group_lengths, ["(0028,0000) 7 to 10"]);
    }

    #[test]
    fn a_correction_of_a_right_group_length_is_a_problem() {
        // What a writer miscounting by 2 makes of a file that was right: the list must not grow.
        let ts = TransferSyntax::ExplicitVrLittleEndian;
        let original = transcoded(&with_group_lengths(0), ts);
        let right = [0x28, 0, 0, 0, b'U', b'L', 4, 0, 20, 0, 0, 0];
        let wrong = [0x28, 0, 0, 0, b'U', b'L', 4, 0, 22, 0, 0, 0];
        let miscounted = corrupted(&original, &right, &wrong);
        let why = corrected_group_lengths_only(ts, &miscounted, &original).unwrap_err();
        assert!(
            why.contains("where the original's bytes have wrong nothing"),
            "{why}"
        );

        // A correction of what the walk finds wrong is one.
        assert_eq!(
            corrected_group_lengths_only(ts, &original, &miscounted),
            Ok(vec!["(0008,1140)[0](0028,0000) 22 to 20".to_owned()])
        );
    }

    #[test]
    fn a_changed_vr_must_be_what_the_rule_allows() {
        let smallest = |vr| DataElement::bytes(tags::SMALLEST_IMAGE_PIXEL_VALUE, vr, vec![1, 2]);
        let signed = || DataElement::bytes(tags::PIXEL_REPRESENTATION, Vr::Us, vec![1, 0]);
        let lost = Vrs::LostToImplicit;
        let refined = Vrs::FromImplicit;

        // Losing VRs: only to what a reader assigns.
        let private = Tag::new(0x0009, 0x1001);
        let fl = set_of(vec![DataElement::bytes(private, Vr::Fl, vec![1, 2, 3, 4])]);
        let un = set_of(vec![DataElement::bytes(private, Vr::Un, vec![1, 2, 3, 4])]);
        let lo = set_of(vec![DataElement::bytes(private, Vr::Lo, vec![1, 2, 3, 4])]);
        assert!(same_values(&fl, &un, lost, "").is_ok());
        assert!(same_values(&fl, &lo, lost, "").is_err());
        assert!(same_values(&un, &fl, lost, "").is_err());
        let ss = set_of(vec![smallest(Vr::Ss)]);
        let us = set_of(vec![smallest(Vr::Us)]);
        assert!(same_values(&ss, &us, lost, "").is_ok());
        assert!(same_values(&us, &ss, lost, "").is_err(), "not a reader's");
        // But by a Pixel Representation of 1, or for an attribute PS3.3 has other rules for.
        let signed_set = |vr| set_of(vec![smallest(vr), signed()]);
        assert!(same_values(&signed_set(Vr::Us), &signed_set(Vr::Ss), lost, "").is_ok());
        let lut_of = |sequence, vr| {
            let descriptor = DataElement::bytes(tags::LUT_DESCRIPTOR, vr, vec![0; 6]);
            let item = set_of(vec![descriptor]);
            set_of(vec![DataElement::sequence(sequence, vec![item])])
        };
        let lut = |vr| lut_of(tags::VOILUT_SEQUENCE, vr);
        for vrs in [lost, refined] {
            assert!(same_values(&lut(Vr::Us), &lut(Vr::Ss), vrs, "").is_ok());
            assert!(same_values(&lut(Vr::Us), &lut(Vr::Sl), vrs, "").is_err());
        }
        assert!(same_values(&lut(Vr::Us), &lut(Vr::Ss), Vrs::Same, "").is_err());
        for sequence in [tags::MODALITY_LUT_SEQUENCE, tags::PRESENTATION_LUT_SEQUENCE] {
            let (us, ss) = (lut_of(sequence, Vr::Us), lut_of(sequence, Vr::Ss));
            assert!(same_values(&us, &ss, refined, "").is_err(), "{sequence}");
        }
        let gray = |vr| {
            let value = vec![1, 2];
            let gray = DataElement::bytes(tags::GRAY_LOOKUP_TABLE_DATA, vr, value);
            set_of(vec![gray, signed()])
        };
        assert!(same_values(&gray(Vr::Us), &gray(Vr::Ss), refined, "").is_err());

        // SS: only by a Pixel Representation of 1, the nearest first.
        let with = |representation: Option<u16>, vr| {
            let mut elements = vec![smallest(vr)];
            if let Some(representation) = representation {
                elements.push(DataElement::bytes(
                    tags::PIXEL_REPRESENTATION,
                    Vr::Us,
                    representation.to_le_bytes().to_vec(),
                ));
            }
            set_of(elements)
        };
        for (representation, allowed) in [(Some(1), true), (Some(0), false), (None, false)] {
            assert_eq!(
                same_values(
                    &with(representation, Vr::Us),
                    &with(representation, Vr::Ss),
                    refined,
                    ""
                )
                .is_ok(),
                allowed,
                "{representation:?}"
            );
        }
        let nested = |top: Vec<DataElement<'static>>, vr| {
            let mut elements = top;
            elements.push(DataElement::sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                vec![set_of(vec![smallest(vr)])],
            ));
            set_of(elements)
        };
        assert!(
            same_values(
                &nested(vec![signed()], Vr::Us),
                &nested(vec![signed()], Vr::Ss),
                refined,
                ""
            )
            .is_ok(),
            "inherited"
        );
        assert!(
            same_values(
                &nested(vec![], Vr::Us),
                &nested(vec![], Vr::Ss),
                refined,
                ""
            )
            .is_err()
        );

        // The long form: only over 65534 bytes, only what the entry lists.
        let lut =
            |vr, len: usize| set_of(vec![DataElement::bytes(tags::LUT_DATA, vr, vec![0; len])]);
        assert!(same_values(&lut(Vr::Us, 65_536), &lut(Vr::Ow, 65_536), refined, "").is_ok());
        assert!(same_values(&lut(Vr::Us, 65_534), &lut(Vr::Ow, 65_534), refined, "").is_err());
        assert!(same_values(&lut(Vr::Us, 65_536), &lut(Vr::Ob, 65_536), refined, "").is_err());
        assert!(same_values(&lut(Vr::Us, 65_536), &lut(Vr::Ow, 65_536), lost, "").is_err());

        // UN: only over 65534 bytes, only where the entry lists no long form.
        assert!(same_values(&lut(Vr::Us, 65_536), &lut(Vr::Un, 65_536), refined, "").is_err());
        for (tag, vr) in [
            (tags::PATIENT_NAME, Vr::Pn),
            (tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Us),
        ] {
            let long = |vr, len: usize| set_of(vec![DataElement::bytes(tag, vr, vec![0; len])]);
            assert!(same_values(&long(vr, 65_536), &long(Vr::Un, 65_536), refined, "").is_ok());
            assert!(same_values(&long(vr, 65_534), &long(Vr::Un, 65_534), refined, "").is_err());
            assert!(same_values(&long(vr, 65_536), &long(Vr::Un, 65_536), lost, "").is_err());
        }
    }

    #[test]
    fn a_file_meta_naming_a_directory_counts_as_a_directory() {
        let mut meta = Dataset::new();
        meta.insert(DataElement::bytes(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::Ui,
            uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes().to_vec(),
        ));
        meta.insert(DataElement::bytes(
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3.4\0".to_vec(),
        ));
        let set = set_of(vec![rows()]);
        let file = DicomFile::new(FileMeta::new(meta), set);
        let bytes = write_file(
            &file,
            TransferSyntax::ExplicitVrLittleEndian,
            WriteOptions::pass_through(),
        )
        .expect("writes")
        .bytes;
        let read = read_file(&bytes).expect("reads");
        let found = run(&bytes, &read, &mut Sink::none()).expect("an uncompressed syntax");
        assert_eq!(found.problems, Vec::<String>::new());
        assert_eq!(found.refused, 3);
    }

    #[test]
    fn a_length_form_does_not_change_the_measure() {
        // Delimiters of what the group holds count; the item's own end does not.
        let ts = TransferSyntax::ExplicitVrLittleEndian;
        let group = Tag::new(0x0008, 0x0000);
        let set = instance(vec![
            DataElement::bytes(group, Vr::Ul, 0_u32.to_le_bytes().to_vec()),
            DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![set_of(vec![rows()])])
                .with_sequence_length(Some(SequenceLength::Undefined)),
        ]);
        let file = transcoded(&set, ts);
        let dataset = crate::roundtrip::data_set(ts, &file).expect("a data set");
        let walked = walk_group_lengths(&dataset, ts).expect("walks");
        assert_eq!(walked.len(), 1);
        assert!(walked[0].is_right(), "{walked:?}");
    }
}
