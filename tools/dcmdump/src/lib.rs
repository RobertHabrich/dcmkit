//! The listing `dcmdump` prints, as a library so that other tools — the conformance corpus
//! harness among them — render files exactly as the command does.

use std::fmt::Write as _;

use dicom_core::Vr;
use dicom_dictionary::tags;
use dicom_object::{DataElement, Dataset, DicomFile, Origin, Value};

/// Renders a file's File Meta group and data set as a human-readable listing.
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
    // Writing to a `String` cannot fail.
    match &element.value {
        Value::Bytes(bytes) => {
            let preview = preview(element.vr, bytes);
            let _ = writeln!(out, "{indent}{tag} {vr} #{:<6} {preview}", bytes.len());
        }
        Value::Sequence(items) => {
            let plural = if items.len() == 1 { "" } else { "s" };
            let _ = writeln!(out, "{indent}{tag} {vr} ({} item{plural})", items.len());
            for (index, item) in items.iter().enumerate() {
                let _ = writeln!(out, "{indent}  > item {index}");
                format_dataset(item, depth + 2, out);
            }
        }
        Value::Encapsulated(data) => {
            let total: usize = data.fragments.iter().map(|fragment| fragment.len()).sum();
            let _ = writeln!(
                out,
                "{indent}{tag} {vr} (encapsulated: {} fragment{}, {total} bytes, offset table \
                 with {} entr{})",
                data.fragments.len(),
                if data.fragments.len() == 1 { "" } else { "s" },
                data.offset_table.len(),
                if data.offset_table.len() == 1 {
                    "y"
                } else {
                    "ies"
                },
            );
        }
    }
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
        assert_eq!(lines[2], "(0008,1140) SQ (2 items)");
        assert_eq!(lines[3], "  > item 0");
        assert!(
            lines[4].starts_with("    (0008,1155) UI #6      [1.2.3]"),
            "{}",
            lines[4]
        );
        assert_eq!(lines[5], "  > item 1");
        assert_eq!(lines.len(), 6);
    }

    #[test]
    fn summarizes_encapsulated_pixel_data() {
        // Covers: REQ-TOOL-0001, REQ-OBJ-0010
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(vec![0, 14], vec![vec![0; 6], vec![0; 4]]),
        ));
        let text = format_file(&DicomFile::new(FileMeta::new(Dataset::new()), dataset));
        assert!(
            text.contains(
                "(7FE0,0010) OB (encapsulated: 2 fragments, 10 bytes, offset table with 2 entries)"
            ),
            "{text}"
        );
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
