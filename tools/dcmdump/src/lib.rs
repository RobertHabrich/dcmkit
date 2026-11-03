//! The listing `dcmdump` prints, as a library so that other tools — the conformance corpus
//! harness among them — render files exactly as the command does.

use std::fmt::Write as _;

use dicom_core::{Tag, Vr};
use dicom_dictionary::tags;
use dicom_object::{DataElement, Dataset, DicomFile, Origin, Value};

/// Renders a file's File Meta group and data set as a human-readable listing.
///
/// One line per element: its tag, VR, dictionary keyword (or a marker for a private or unknown
/// tag, see [`keyword`]), then its value length and a preview of its value. A sequence's line
/// gives its item count instead, and its items follow, each introduced by a `> item N` line and
/// listed one level deeper (PS3.5 §7.5). Encapsulated Pixel Data (PS3.5 Annex A.4) is
/// summarized on its line and followed by its fragment list: the Basic Offset Table, then each
/// fragment with its length.
///
/// ```text
/// (0008,1140) SQ ReferencedImageSequence      (1 item)
///   > item 0
///     (0008,1155) UI ReferencedSOPInstanceUID     #6      [1.2.3]
/// (0009,0010) LO PrivateCreator               #4      [ACME]
/// (0009,1001) UN <private>                    #2      <2 bytes>
/// (7FE0,0010) OB PixelData                    (encapsulated: 1 fragment, 4 bytes, offset table with 1 entry)
///   > offset table #4 [0]
///   > fragment 0 #4
/// ```
///
/// The listing is for people to read, not a stable format to parse: its layout may change. A
/// stable machine-readable format is planned as `dcmdump --format json` (#115).
///
/// Only what the input holds is listed: for a bare data set, a comment names the inferred
/// encoding, and the Transfer Syntax UID the reader added to the File Meta Information is left
/// out (see [`Origin::Raw`]).
#[must_use]
pub fn format_file(file: &DicomFile<'_>) -> String {
    let mut out = String::from("# File Meta Information\n");
    let mut added_transfer_syntax = false;
    if let Origin::Raw {
        inferred,
        transfer_syntax_declared,
        ..
    } = file.origin
    {
        let _ = writeln!(
            out,
            "# No Part-10 header; encoding inferred: {}",
            inferred.uid()
        );
        added_transfer_syntax = !transfer_syntax_declared;
    }
    for element in file.meta.elements() {
        if !(added_transfer_syntax && element.tag == tags::TRANSFER_SYNTAX_UID) {
            format_element(element, 0, &mut out);
        }
    }
    out.push_str("# Data Set\n");
    format_dataset(&file.dataset, 0, &mut out);
    out
}

/// What the listing's keyword column shows for `tag`: its dictionary keyword (PS3.6 §6), or a
/// name or marker for a tag the dictionary does not list.
///
/// - A tag the dictionary lists, repeating groups such as `(6002,3000)` included: its keyword,
///   e.g. `PatientName`, or `<unnamed>` for the few retired entries the standard lists without
///   one.
/// - Any other group length `(gggg,0000)`: `GroupLength`, or `PrivateGroupLength` in a private
///   group (PS3.5 §7.2).
/// - A Private Creator Data Element `(gggg,0010-00FF)` of an odd group: `PrivateCreator`
///   (PS3.5 §7.8.1).
/// - Any other private (odd-group) tag: `<private>` (PS3.5 §7.8).
/// - Any other tag: `<unknown>`, a standard tag this edition of the dictionary does not list.
///
/// The column is always one word, so the length and value after it stay unambiguous.
///
/// # Examples
/// ```
/// use dicom_core::Tag;
/// use dicom_dictionary::tags;
///
/// assert_eq!(dcmdump::keyword(tags::PATIENT_NAME), "PatientName");
/// assert_eq!(dcmdump::keyword(Tag::new(0x0009, 0x0010)), "PrivateCreator");
/// assert_eq!(dcmdump::keyword(Tag::new(0x0009, 0x1001)), "<private>");
/// assert_eq!(dcmdump::keyword(Tag::new(0x0010, 0x0001)), "<unknown>");
/// ```
#[must_use]
pub fn keyword(tag: Tag) -> &'static str {
    if let Some(entry) = dicom_dictionary::get(tag) {
        if entry.keyword.is_empty() {
            "<unnamed>"
        } else {
            entry.keyword
        }
    } else if tag.is_group_length() {
        if tag.is_private() {
            "PrivateGroupLength"
        } else {
            "GroupLength"
        }
    } else if tag.is_private_creator() {
        "PrivateCreator"
    } else if tag.is_private() {
        "<private>"
    } else {
        "<unknown>"
    }
}

/// The width the keyword column is padded to; a longer keyword widens only its own line.
const KEYWORD_WIDTH: usize = 28;

/// Appends one line per element of `set`, indented by `depth`; sequence items are listed
/// beneath their element, one level deeper.
fn format_dataset(set: &Dataset<'_>, depth: usize, out: &mut String) {
    for element in set {
        format_element(element, depth, out);
    }
}

fn format_element(element: &DataElement<'_>, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    let tag = element.tag;
    let vr = element.vr.code();
    let keyword = keyword(tag);
    let head = format!("{indent}{tag} {vr} {keyword:<KEYWORD_WIDTH$}");
    // Writing to a `String` cannot fail.
    match &element.value {
        Value::Bytes(bytes) => {
            let preview = preview(element.vr, bytes);
            let _ = writeln!(out, "{head} #{:<6} {preview}", bytes.len());
        }
        Value::Sequence(items) => {
            let _ = writeln!(out, "{head} ({})", counted(items.len(), "item", "items"));
            for (index, item) in items.iter().enumerate() {
                let _ = writeln!(out, "{indent}  > item {index}");
                format_dataset(item, depth + 2, out);
            }
        }
        Value::Encapsulated(data) => {
            let total: usize = data.fragments.iter().map(|fragment| fragment.len()).sum();
            let _ = writeln!(
                out,
                "{head} (encapsulated: {}, {total} bytes, offset table with {})",
                counted(data.fragments.len(), "fragment", "fragments"),
                counted(data.offset_table.len(), "entry", "entries"),
            );
            // The fragment list, in the order of the items that encode it: the Basic Offset
            // Table, then each fragment (PS3.5 Annex A.4, Table A.4-1).
            let offsets: Vec<String> = data.offset_table.iter().map(u32::to_string).collect();
            let _ = writeln!(
                out,
                "{indent}  > offset table #{} [{}]",
                data.offset_table.len() * 4,
                offsets.join("\\")
            );
            for (index, fragment) in data.fragments.iter().enumerate() {
                let _ = writeln!(out, "{indent}  > fragment {index} #{}", fragment.len());
            }
        }
    }
}

/// `count` followed by the singular or plural noun: `1 item`, `2 items`.
fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// A short, human-readable rendering of a value: text VRs as a string, others as a byte count.
fn preview(vr: Vr, value: &[u8]) -> String {
    if is_textual(vr) {
        let text = String::from_utf8_lossy(value);
        format!("[{}]", text.trim_end_matches(['\0', ' ']))
    } else {
        format!("<{} bytes>", value.len())
    }
}

/// Returns `true` for VRs whose values are human-readable text worth previewing as a string.
const fn is_textual(vr: Vr) -> bool {
    matches!(
        vr,
        Vr::Ae
            | Vr::As
            | Vr::Cs
            | Vr::Da
            | Vr::Ds
            | Vr::Dt
            | Vr::Is
            | Vr::Lo
            | Vr::Lt
            | Vr::Pn
            | Vr::Sh
            | Vr::St
            | Vr::Tm
            | Vr::Uc
            | Vr::Ui
            | Vr::Ur
            | Vr::Ut
    )
}

#[cfg(test)]
mod tests {
    use super::format_file;
    use dicom_core::Vr;
    use dicom_dictionary::{tags, uids};
    use dicom_object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};

    #[test]
    fn formats_meta_and_dataset_elements() {
        // Covers: REQ-TOOL-0001
        let mut meta = Dataset::new();
        meta.insert(DataElement::bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN).into_bytes(),
        ));
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"DOE^JOHN".to_vec(),
        ));
        dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0xAB; 4]));

        let text = format_file(&DicomFile::new(FileMeta::new(meta), dataset));

        assert!(text.contains("# File Meta Information"));
        assert!(text.contains("(0002,0010) UI"));
        assert!(text.contains(&format!("[{}]", uids::EXPLICIT_VR_LITTLE_ENDIAN)));
        assert!(text.contains("# Data Set"));
        assert!(text.contains("(0010,0010) PN"));
        assert!(text.contains("[DOE^JOHN]"));
        assert!(text.contains("(7FE0,0010) OW"));
        assert!(text.contains("<4 bytes>"));
    }

    #[test]
    fn lists_sequence_items_indented_beneath_their_element() {
        // Covers: REQ-TOOL-0001, REQ-OBJ-0009
        let mut item = Dataset::new();
        item.insert(DataElement::bytes(
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![item, Dataset::new()],
        ));

        let text = format_file(&DicomFile::new(FileMeta::new(Dataset::new()), dataset));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[2],
            "(0008,1140) SQ ReferencedImageSequence      (2 items)"
        );
        assert_eq!(lines[3], "  > item 0");
        assert_eq!(
            lines[4],
            "    (0008,1155) UI ReferencedSOPInstanceUID     #6      [1.2.3]"
        );
        assert_eq!(lines[5], "  > item 1");
        assert_eq!(lines.len(), 6);
    }

    #[test]
    fn summarizes_encapsulated_pixel_data_and_lists_its_fragments() {
        // Covers: REQ-TOOL-0001, REQ-TOOL-0002, REQ-OBJ-0010
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(vec![0, 14], vec![vec![0; 6], vec![0; 4]]),
        ));
        let text = format_file(&DicomFile::new(FileMeta::new(Dataset::new()), dataset));
        let lines: Vec<&str> = text.lines().skip(2).collect();
        assert_eq!(
            lines,
            [
                "(7FE0,0010) OB PixelData                    (encapsulated: 2 fragments, 10 \
                 bytes, offset table with 2 entries)",
                "  > offset table #8 [0\\14]",
                "  > fragment 0 #6",
                "  > fragment 1 #4",
            ]
        );

        // An empty offset table is listed too: it is always the first item (PS3.5 A.4).
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(Vec::new(), vec![vec![0; 2]]),
        ));
        let text = format_file(&DicomFile::new(FileMeta::new(Dataset::new()), dataset));
        assert!(text.contains("1 fragment, 2 bytes, offset table with 0 entries)"));
        assert!(
            text.contains("\n  > offset table #0 []\n  > fragment 0 #2\n"),
            "{text}"
        );
    }

    #[test]
    fn the_keyword_column_names_known_tags_and_marks_the_others() {
        // Covers: REQ-TOOL-0002
        use super::keyword;
        use dicom_core::Tag;
        assert_eq!(keyword(tags::PATIENT_NAME), "PatientName");
        assert_eq!(
            keyword(tags::FILE_META_INFORMATION_GROUP_LENGTH),
            "FileMetaInformationGroupLength"
        );
        // A repeating group (PS3.5 §7.6) resolves to its entry.
        assert_eq!(keyword(Tag::new(0x6002, 0x3000)), "OverlayData");
        assert_eq!(keyword(Tag::new(0x0008, 0x0000)), "GroupLength");
        assert_eq!(keyword(Tag::new(0x0009, 0x0000)), "PrivateGroupLength");
        assert_eq!(keyword(Tag::new(0x0009, 0x0010)), "PrivateCreator");
        assert_eq!(keyword(Tag::new(0x0009, 0x00FF)), "PrivateCreator");
        assert_eq!(keyword(Tag::new(0x0009, 0x1001)), "<private>");
        assert_eq!(keyword(Tag::new(0x0009, 0x0001)), "<private>");
        assert_eq!(keyword(Tag::new(0x0010, 0x0001)), "<unknown>");
        // Retired entries the standard lists without a keyword.
        assert_eq!(keyword(Tag::new(0x0028, 0x0020)), "<unnamed>");
        // Never more than one word: the parity harness relies on it.
        for entry in dicom_dictionary::entries() {
            assert!(!keyword(entry.tag).contains(' '), "{:?}", entry.tag);
        }
    }

    #[test]
    fn a_bare_data_set_lists_only_what_the_input_holds() {
        // Covers: REQ-TOOL-0001, REQ-PARSE-0007
        use dicom_parser::{ReadOptions, read_file_with};
        let raw = ReadOptions::new().with_allow_raw(true);
        let patient_name = [&[0x10, 0x00, 0x10, 0x00, 8, 0, 0, 0][..], b"DOE^JOHN"].concat();

        // Implicit VR LE, no File Meta group: the Transfer Syntax UID the reader adds is not listed.
        let file = read_file_with(&patient_name, raw).expect("reads raw");
        let text = format_file(&file);
        assert!(
            text.contains(&format!(
                "# No Part-10 header; encoding inferred: {}",
                uids::IMPLICIT_VR_LITTLE_ENDIAN
            )),
            "{text}"
        );
        assert!(!text.contains("(0002,0010)"), "{text}");
        assert!(text.contains("(0010,0010) PN"), "{text}");

        // A File Meta group declaring it, in Explicit VR LE: listed as read.
        let mut declared = vec![0x02, 0x00, 0x10, 0x00, b'U', b'I', 18, 0];
        declared.extend_from_slice(uids::IMPLICIT_VR_LITTLE_ENDIAN.as_bytes());
        declared.push(0);
        declared.extend_from_slice(&patient_name);
        let text = format_file(&read_file_with(&declared, raw).expect("reads raw"));
        assert!(text.contains("(0002,0010) UI"), "{text}");
        assert!(text.contains("(0010,0010) PN"), "{text}");
    }
}
