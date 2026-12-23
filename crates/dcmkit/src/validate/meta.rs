//! The File Meta Information of a file (PS3.10 §7.1), for [`validate_file`](crate::validate::validate_file):
//! whether the file has the Part-10 header at all, how the File Meta Information was encoded,
//! the File Meta Information Version (0002,0001),
//! the presence of the elements by their types in PS3.10 Table 7.1-1 (REQ-VAL-0003), their VRs
//! and VMs (REQ-VAL-0004) and the formats of their values (REQ-VAL-0005). Every finding is in
//! [`Part::FileMeta`].
//!
//! - A file read without File Preamble and DICM Prefix ([`Origin::Raw`]), both Type 1 in Table
//!   7.1-1, is a [`Rule::NoPart10Header`]. Without a group 0002 at its start nothing else of the
//!   File Meta Information is checked: there is none. With one, its elements are checked as those
//!   of a Part-10 file. A Transfer Syntax UID (0002,0010) the reader added, naming the encoding it
//!   inferred, is not in the input: it counts as absent and is not checked.
//! - Encoding (PS3.10 §7.1, Table 7.1-1; REQ-VAL-0008): what the reader saw of the bytes, which the
//!   elements in memory do not keep, is in the file's read warnings. A group read in Implicit VR
//!   Little Endian ([`WarningKind::FileMetaNotExplicitVrLittleEndian`]) is a
//!   [`Rule::FileMetaNotExplicitVrLittleEndian`], with the empty path; a Group Length (0002,0000)
//!   the group does not end at ([`WarningKind::FileMetaGroupLengthMismatch`]) a
//!   [`Rule::FileMetaGroupLengthMismatch`] about (0002,0000), if the File Meta Information still
//!   holds it with the value the warning declares (in its first four bytes, which the reader
//!   reads it from). A file without such warnings, one built in memory among them, which the
//!   writer encodes as PS3.10 §7.1 has it, has no such finding; nor has one read strictly, whose
//!   read keeps these departures in its diagnostics (P0304 to P0306), not in its warnings, so that
//!   they, and the absence of a Group Length, are reported from a lenient read alone.
//! - Type 1 (PS3.10 Table 7.1-1): (0002,0001), (0002,0002), (0002,0003), (0002,0010) and
//!   (0002,0012) absent are a [`Rule::TypeOneAbsent`], present without a value a
//!   [`Rule::TypeOneEmpty`], as PS3.5 §7.4.1 has a Type 1 attribute. The File Meta Information
//!   Group Length (0002,0000) leads the group. The reader drops it from
//!   [`FileMeta::elements`](crate::object::FileMeta::elements) of an intact Explicit VR Little
//!   Endian group of a Part-10 file, which it only says the end of, and keeps the group whole
//!   otherwise: one it read damaged, with a
//!   [`WarningKind::MissingFileMetaGroupLength`],
//!   [`WarningKind::FileMetaNotExplicitVrLittleEndian`] or
//!   [`WarningKind::FileMetaGroupLengthMismatch`], and the group 0002 a bare data set begins
//!   with. Only there is an absent (0002,0000) absent from the input. A file built in memory has
//!   none, and is written with one.
//! - Type 1C: Private Information (0002,0102), "Required if Private Information Creator UID
//!   (0002,0100) is present.", is then required as Type 1, and present where (0002,0100) is not, a
//!   [`Rule::PresentConditionFalse`] (PS3.5 §7.4.2).
//! - Type 3: the others; nothing to check.
//!
//! Of a group read in part, an element that may be unread ([`Dataset::unread_from`]) is not
//! reported absent, and a condition on it not known.
//!
//! These findings have the clause `PS3.10 §7.1`, where the types are given, and no module. The
//! VR and VM of each element are checked against the data dictionary as the data set's
//! ([`vr_vm`](crate::validate::vr_vm)): UN, which "shall not be used in the File Meta Information", is a
//! [`Rule::VrMismatch`] for every tag the dictionary knows, those of Table 7.1-1 among them; a tag
//! (0002,xxxx) it does not know "shall be ignored". Values are checked under the Default
//! Character Repertoire ([`values`](crate::validate::values)).

use std::borrow::Cow;

use crate::dictionary::{tags, uids};
use crate::encoding::WarningKind;
use crate::object::{DataElement, Dataset, DicomFile, Origin};

use crate::object::TagPath;
use crate::validate::collect::Collector;
use crate::validate::finding::{Finding, Part, Rule};
use crate::validate::presence::emptiness;
use crate::validate::{unread, values, vr_vm};

/// The clause of the File Meta Information's types (Table 7.1-1).
const CLAUSE: &str = "PS3.10 §7.1";

/// The Type 1 elements of PS3.10 Table 7.1-1 the reader always keeps, in the order of their
/// tags; the File Meta Information Group Length (0002,0000) is checked apart.
const TYPE_ONE: [crate::core::Tag; 5] = [
    tags::FILE_META_INFORMATION_VERSION,
    tags::MEDIA_STORAGE_SOP_CLASS_UID,
    tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
    tags::TRANSFER_SYNTAX_UID,
    tags::IMPLEMENTATION_CLASS_UID,
];

/// Collects the findings about the File Meta Information of `file`, until `found` is full.
pub(in crate::validate) fn check(file: &DicomFile<'_>, found: &mut Collector<'_>) {
    let meta = match file.origin {
        Origin::Raw {
            meta_group,
            transfer_syntax_declared,
            ..
        } => {
            let message = if meta_group {
                "the file has no File Preamble and DICM Prefix, Type 1 in PS3.10 Table 7.1-1: \
                 it begins with the File Meta Information elements, group 0002, which follow \
                 them in a Part-10 file"
            } else {
                "the file has no File Preamble, DICM Prefix and File Meta Information, which \
                 PS3.10 §7.1 requires of every DICOM file: it is a bare data set"
            };
            found.push(
                Finding::new(Rule::NoPart10Header, TagPath::root(), message)
                    .in_part(Part::FileMeta),
            );
            if !meta_group {
                return;
            }
            declared(file.meta.elements(), transfer_syntax_declared)
        }
        _ => Cow::Borrowed(file.meta.elements()),
    };
    let meta = meta.as_ref();
    encoding(meta, file, found);
    version(meta, found);
    presence(meta, file, found);
    vr_vm::check_meta(meta, found);
    values::check_meta(meta, found);
}

/// The elements of `meta` that are in the input: without the Transfer Syntax UID (0002,0010)
/// the reader added, unless the input `declared` it.
fn declared<'d, 'a>(meta: &'d Dataset<'a>, declared: bool) -> Cow<'d, Dataset<'a>> {
    if declared || meta.get(tags::TRANSFER_SYNTAX_UID).is_none() {
        return Cow::Borrowed(meta);
    }
    let mut elements = Dataset::new();
    elements.set_unread_from(meta.unread_from());
    for element in meta
        .iter()
        .filter(|element| element.tag != tags::TRANSFER_SYNTAX_UID)
    {
        elements.insert(element.clone());
    }
    Cow::Owned(elements)
}

/// Adds a finding of `rule` about the element `tag` of the File Meta Information.
fn report(found: &mut Collector<'_>, rule: Rule, tag: crate::core::Tag, message: String) {
    found.push(
        Finding::new(rule, TagPath::element(tag), message)
            .in_part(Part::FileMeta)
            .with_clause(CLAUSE),
    );
}

/// The element's name and tag, e.g. `"Transfer Syntax UID (0002,0010)"`.
fn describe(tag: crate::core::Tag) -> String {
    match crate::dictionary::get(tag).filter(|entry| !entry.name.is_empty()) {
        Some(entry) => format!("{} {tag}", entry.name),
        None => tag.to_string(),
    }
}

/// Reports how the File Meta Information of `file`, whose elements are `meta`, departs from the
/// encoding PS3.10 §7.1 gives it, as the file's read warnings say: a group not in Explicit VR
/// Little Endian, and a Group Length (0002,0000) the group does not end at, which `meta` still
/// holds with the value the warning declares.
fn encoding(meta: &Dataset<'_>, file: &DicomFile<'_>, found: &mut Collector<'_>) {
    let group_length = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    for warning in &file.warnings {
        match warning.kind {
            WarningKind::FileMetaNotExplicitVrLittleEndian => {
                let message = format!(
                    "the File Meta Information, from byte offset {}, is encoded in Implicit VR \
                     Little Endian: its first element does not read as Explicit VR, where PS3.10 \
                     §7.1 has the File Meta Information in Explicit VR Little Endian ({}) \
                     whatever the transfer syntax of the data set",
                    warning.offset,
                    uids::EXPLICIT_VR_LITTLE_ENDIAN
                );
                found.push(
                    Finding::new(
                        Rule::FileMetaNotExplicitVrLittleEndian,
                        TagPath::root(),
                        message,
                    )
                    .in_part(Part::FileMeta),
                );
            }
            WarningKind::FileMetaGroupLengthMismatch { declared, actual } => {
                // The reader takes the value from the first four bytes of a longer one.
                let held = meta
                    .get(group_length)
                    .and_then(DataElement::value_bytes)
                    .and_then(|bytes| bytes.get(..4))
                    .is_some_and(|bytes| bytes == declared.to_le_bytes());
                if !held {
                    continue;
                }
                let message = format!(
                    "{} is {declared}, where the group after it, read up to the first element of \
                     another group, has {actual} bytes: PS3.10 Table 7.1-1 gives it as the \
                     number of bytes after its value up to the end of the group",
                    describe(group_length)
                );
                found.push(
                    Finding::new(
                        Rule::FileMetaGroupLengthMismatch,
                        TagPath::element(group_length),
                        message,
                    )
                    .in_part(Part::FileMeta),
                );
            }
            _ => {}
        }
    }
}

/// Checks the presence of the elements of `meta`, the File Meta Information of `file` as it is
/// in the input, by their types in PS3.10 Table 7.1-1.
fn presence(meta: &Dataset<'_>, file: &DicomFile<'_>, found: &mut Collector<'_>) {
    let group_length = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    match meta.get(group_length) {
        Some(element) => type_one(element, "", found),
        None if read_whole(file) && !unread::may_hold(meta, group_length) => report(
            found,
            Rule::TypeOneAbsent,
            group_length,
            format!(
                "{}, Type 1 in PS3.10 Table 7.1-1, is absent: the group does not begin with it",
                describe(group_length)
            ),
        ),
        None => {}
    }
    for tag in TYPE_ONE {
        if found.is_truncated() {
            return;
        }
        match meta.get(tag) {
            Some(element) => type_one(element, "", found),
            None if unread::may_hold(meta, tag) => {}
            None => report(
                found,
                Rule::TypeOneAbsent,
                tag,
                format!("{}, Type 1 in PS3.10 Table 7.1-1, is absent", describe(tag)),
            ),
        }
    }
    let creator = meta.get(tags::PRIVATE_INFORMATION_CREATOR_UID).is_some();
    let information = tags::PRIVATE_INFORMATION;
    match (creator, meta.get(information)) {
        (true, Some(element)) => type_one(
            element,
            ": a Type 1C element, when present, needs a value",
            found,
        ),
        (true, None) if unread::may_hold(meta, information) => {}
        (true, None) => report(
            found,
            Rule::TypeOneAbsent,
            information,
            format!(
                "{}, Type 1C in PS3.10 Table 7.1-1, is absent; its condition holds: Required if \
                 Private Information Creator UID (0002,0100) is present.",
                describe(information)
            ),
        ),
        (false, Some(_)) if unread::may_hold(meta, tags::PRIVATE_INFORMATION_CREATOR_UID) => {}
        (false, Some(_)) => report(
            found,
            Rule::PresentConditionFalse,
            information,
            format!(
                "{}, Type 1C in PS3.10 Table 7.1-1, is present, and its condition does not hold: \
                 Required if Private Information Creator UID (0002,0100) is present.",
                describe(information)
            ),
        ),
        (false, None) => {}
    }
}

/// Whether the reader kept the File Meta Information of `file` whole, its Group Length
/// (0002,0000) included where the input has one: the group 0002 a bare data set begins with, or
/// a Part-10 file's group read damaged. Of an intact Explicit VR Little Endian group of a
/// Part-10 file the reader keeps no Group Length, which only says where the group ends.
fn read_whole(file: &DicomFile<'_>) -> bool {
    let raw_group = matches!(
        file.origin,
        Origin::Raw {
            meta_group: true,
            ..
        }
    );
    raw_group
        || file.warnings.iter().any(|warning| {
            matches!(
                warning.kind,
                WarningKind::MissingFileMetaGroupLength
                    | WarningKind::FileMetaNotExplicitVrLittleEndian
                    | WarningKind::FileMetaGroupLengthMismatch { .. }
            )
        })
}

/// Reports `element`, of a Type 1 or 1C row of Table 7.1-1, when it has no value, with `more`
/// after the message.
fn type_one(element: &DataElement<'_>, more: &str, found: &mut Collector<'_>) {
    let Some(empty) = emptiness(element) else {
        return;
    };
    let kind = if more.is_empty() { "1" } else { "1C" };
    report(
        found,
        Rule::TypeOneEmpty,
        element.tag,
        format!(
            "{}, Type {kind} in PS3.10 Table 7.1-1, {empty}{more}",
            describe(element.tag)
        ),
    );
}

/// Reports a [`Rule::FileMetaVersion`] finding when the File Meta Information Version
/// (0002,0001) of `meta`, the elements of a file's File Meta Information, is present and read,
/// and is not two bytes with bit 0 of the second set (PS3.10 §7.1, Table 7.1-1). The other bits
/// "shall not be checked". An empty one is so too, besides a [`Rule::TypeOneEmpty`].
fn version(meta: &Dataset<'_>, found: &mut Collector<'_>) {
    let Some(bytes) = meta
        .get(tags::FILE_META_INFORMATION_VERSION)
        .and_then(DataElement::value_bytes)
    else {
        return;
    };
    let why = match *bytes {
        [_, second] if second & 1 == 1 => return,
        [_, _] => "bit 0 of its second byte is clear",
        _ => "it is not two bytes",
    };
    let shown = if bytes.is_empty() {
        "empty".to_owned()
    } else {
        let hex: Vec<String> = bytes
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02X}"))
            .collect();
        let more = if bytes.len() > 16 { "\\…" } else { "" };
        let unit = if bytes.len() == 1 { "byte" } else { "bytes" };
        format!("{}{more} ({} {unit})", hex.join("\\"), bytes.len())
    };
    let message = format!(
        "File Meta Information Version (0002,0001) is {shown}: {why}, where PS3.10 §7.1 has two \
         bytes, 00\\01 in version 1, read as that version when bit 0 of the second byte is set"
    );
    found.push(
        Finding::new(
            Rule::FileMetaVersion,
            TagPath::element(tags::FILE_META_INFORMATION_VERSION),
            message,
        )
        .in_part(Part::FileMeta),
    );
}
