//! A human-readable listing of a file or data set: one line per element, as `dcmdump` prints it.
//!
//! [`Listing`] renders a [`DicomFile`] or a [`Dataset`] through [`Display`](fmt::Display), so it
//! writes straight into any formatter, or into a `String` with `to_string()`; [`keyword`] is what
//! its keyword column shows for a tag.
//!
//! ```
//! use dicom_core::Vr;
//! use dicom_dictionary::tags;
//! use dicom_object::listing::Listing;
//! use dicom_object::{DataElement, Dataset};
//!
//! let mut set = Dataset::new();
//! set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()));
//! assert_eq!(
//!     Listing::dataset(&set).to_string(),
//!     "(0010,0010) PN PatientName                  #8      [DOE^JOHN]\n"
//! );
//! ```
//!
//! The listing is for people to read, not a stable format to parse: its layout may change. The
//! stable machine-readable rendering is the DICOM JSON Model (PS3.18 Annex F) of
//! [`json`](crate::json), beside this module.

use std::fmt;

use dicom_core::{Tag, Vr};
use dicom_dictionary::tags;

use crate::dataset::Dataset;
use crate::element::{DataElement, Value};
use crate::file::{DicomFile, Origin};

/// A human-readable listing of a file's File Meta group and data set, or of a data set alone.
///
/// One line per element: its tag, VR, dictionary keyword (or a marker for a private or unknown
/// tag, see [`keyword`]), then its value length and a preview of its value. A sequence's line
/// gives its item count instead, and its items follow, each introduced by a `> item N` line and
/// listed one level deeper (PS3.5 §7.5). Encapsulated Pixel Data (PS3.5 Annex A.4) is
/// summarized on its line and followed by its fragment list: the Basic Offset Table, then each
/// fragment with its length. A value left unread (`dicom_parser::ReadOptions`) is summarized from
/// its length alone, as `(deferred: 4096 bytes)`, and encapsulated Pixel Data left unread as
/// `(encapsulated, deferred: 2 fragments, 10 bytes)` with its fragment list; nothing reads the
/// source.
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
/// The listing is for people to read, not a stable format to parse: its layout may change.
///
/// # Examples
/// ```
/// use dicom_object::listing::Listing;
/// use dicom_object::{Dataset, DicomFile, FileMeta};
///
/// let file = DicomFile::new(FileMeta::new(Dataset::new()), Dataset::new());
/// assert_eq!(
///     Listing::file(&file).to_string(),
///     "# File Meta Information\n# Data Set\n"
/// );
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Listing<'a> {
    subject: Subject<'a>,
}

/// What a [`Listing`] renders.
#[derive(Debug, Clone, Copy)]
enum Subject<'a> {
    File(&'a DicomFile<'a>),
    Dataset(&'a Dataset<'a>),
}

impl<'a> Listing<'a> {
    /// The listing of `file`: a `# File Meta Information` heading and its File Meta group, then
    /// a `# Data Set` heading and its data set.
    ///
    /// Only what the input held is listed: for a bare data set ([`Origin::Raw`]), a comment
    /// after the first heading names the inferred encoding, and the Transfer Syntax UID the
    /// reader added to the File Meta Information is left out.
    #[must_use]
    pub fn file(file: &'a DicomFile<'a>) -> Self {
        Self {
            subject: Subject::File(file),
        }
    }

    /// The listing of the elements of `set` alone, without headings.
    #[must_use]
    pub fn dataset(set: &'a Dataset<'a>) -> Self {
        Self {
            subject: Subject::Dataset(set),
        }
    }
}

impl fmt::Display for Listing<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.subject {
            Subject::File(file) => write_file(file, f),
            Subject::Dataset(set) => write_dataset(set, 0, f),
        }
    }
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
/// use dicom_object::listing::keyword;
///
/// assert_eq!(keyword(tags::PATIENT_NAME), "PatientName");
/// assert_eq!(keyword(Tag::new(0x0009, 0x0010)), "PrivateCreator");
/// assert_eq!(keyword(Tag::new(0x0009, 0x1001)), "<private>");
/// assert_eq!(keyword(Tag::new(0x0010, 0x0001)), "<unknown>");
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

fn write_file(file: &DicomFile<'_>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("# File Meta Information\n")?;
    let mut added_transfer_syntax = false;
    if let Origin::Raw {
        inferred,
        transfer_syntax_declared,
        ..
    } = file.origin
    {
        writeln!(
            f,
            "# No Part-10 header; encoding inferred: {}",
            inferred.uid()
        )?;
        added_transfer_syntax = !transfer_syntax_declared;
    }
    for element in file.meta.elements() {
        if !(added_transfer_syntax && element.tag == tags::TRANSFER_SYNTAX_UID) {
            write_element(element, 0, f)?;
        }
    }
    f.write_str("# Data Set\n")?;
    write_dataset(&file.dataset, 0, f)
}

/// Writes one line per element of `set`, indented by `depth`; sequence items are listed
/// beneath their element, one level deeper.
fn write_dataset(set: &Dataset<'_>, depth: usize, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    for element in set {
        write_element(element, depth, f)?;
    }
    Ok(())
}

fn write_element(
    element: &DataElement<'_>,
    depth: usize,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    let indent = Indent(depth);
    let tag = element.tag;
    let vr = element.vr.code();
    let keyword = keyword(tag);
    write!(f, "{indent}{tag} {vr} {keyword:<KEYWORD_WIDTH$}")?;
    match &element.value {
        Value::Bytes(bytes) => {
            write!(f, " #{:<6} ", bytes.len())?;
            write_preview(element.vr, bytes, f)?;
            f.write_str("\n")
        }
        Value::Sequence(items) => {
            writeln!(f, " ({})", Counted(items.len(), "item", "items"))?;
            for (index, item) in items.iter().enumerate() {
                writeln!(f, "{indent}  > item {index}")?;
                write_dataset(item, depth + 2, f)?;
            }
            Ok(())
        }
        Value::Encapsulated(data) => {
            let total: usize = data.fragments.iter().map(|fragment| fragment.len()).sum();
            writeln!(
                f,
                " (encapsulated: {}, {total} bytes, offset table with {})",
                Counted(data.fragments.len(), "fragment", "fragments"),
                Counted(data.offset_table.len(), "entry", "entries"),
            )?;
            // The fragment list, in the order of the items that encode it: the Basic Offset
            // Table, then each fragment (PS3.5 Annex A.4, Table A.4-1).
            write!(
                f,
                "{indent}  > offset table #{} [",
                data.offset_table.len() * 4
            )?;
            for (index, offset) in data.offset_table.iter().enumerate() {
                if index > 0 {
                    f.write_str("\\")?;
                }
                write!(f, "{offset}")?;
            }
            f.write_str("]\n")?;
            for (index, fragment) in data.fragments.iter().enumerate() {
                writeln!(f, "{indent}  > fragment {index} #{}", fragment.len())?;
            }
            Ok(())
        }
        Value::Deferred(deferred) => {
            writeln!(f, " (deferred: {} bytes)", deferred.range.length)
        }
        Value::DeferredEncapsulated(data) => {
            writeln!(
                f,
                " (encapsulated, deferred: {}, {} bytes)",
                Counted(data.fragments.len(), "fragment", "fragments"),
                element.value_len(),
            )?;
            // The fragment list from the ranges alone: the table's entries are in the source.
            writeln!(f, "{indent}  > offset table #{}", data.offset_table.length)?;
            for (index, fragment) in data.fragments.iter().enumerate() {
                writeln!(f, "{indent}  > fragment {index} #{}", fragment.length)?;
            }
            Ok(())
        }
    }
}

/// Two spaces per nesting level.
struct Indent(usize);

impl fmt::Display for Indent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for _ in 0..self.0 {
            f.write_str("  ")?;
        }
        Ok(())
    }
}

/// A count followed by the singular or plural noun: `1 item`, `2 items`.
struct Counted(usize, &'static str, &'static str);

impl fmt::Display for Counted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(count, one, many) = *self;
        write!(f, "{count} {}", if count == 1 { one } else { many })
    }
}

/// A short, human-readable rendering of a value: text VRs as a string, others as a byte count.
fn write_preview(vr: Vr, value: &[u8], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    if is_textual(vr) {
        let text = String::from_utf8_lossy(value);
        write!(f, "[{}]", text.trim_end_matches(['\0', ' ']))
    } else {
        write!(f, "<{} bytes>", value.len())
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
    use super::{Listing, keyword};
    use crate::{
        ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, DicomFile,
        EncapsulatedPixelData, FileMeta, Origin, Value,
    };
    use dicom_core::{Tag, Vr};
    use dicom_dictionary::{tags, uids};
    use dicom_encoding::{ByteOrder, TransferSyntax};
    use proptest::prelude::*;

    fn format_file(file: &DicomFile<'_>) -> String {
        Listing::file(file).to_string()
    }

    #[test]
    fn formats_meta_and_dataset_elements() {
        // Covers: REQ-OBJ-0012, REQ-TOOL-0001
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
        // Covers: REQ-OBJ-0012, REQ-TOOL-0001, REQ-OBJ-0009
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
        // Covers: REQ-OBJ-0012, REQ-TOOL-0001, REQ-TOOL-0002, REQ-OBJ-0010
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
    fn deferred_values_are_summarized_from_their_ranges() {
        // Covers: REQ-PARSE-0013, REQ-OBJ-0012
        let range = |offset, length| ByteRange { offset, length };
        let mut item = Dataset::new();
        item.insert(DataElement::new(
            tags::LUT_DATA,
            Vr::Ow,
            Value::Deferred(DeferredValue {
                range: range(100, 4096),
                byte_order: ByteOrder::BigEndian,
            }),
        ));
        item.insert(DataElement::new(
            tags::PIXEL_DATA,
            Vr::Ob,
            Value::DeferredEncapsulated(DeferredPixelData {
                offset_table: range(20, 8),
                fragments: vec![range(36, 6), range(50, 4)],
            }),
        ));
        let mut set = Dataset::new();
        set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![item]));
        assert_eq!(
            Listing::dataset(&set).to_string(),
            "(0088,0200) SQ IconImageSequence            (1 item)\n\
             \x20 > item 0\n\
             \x20   (0028,3006) OW LUTData                      (deferred: 4096 bytes)\n\
             \x20   (7FE0,0010) OB PixelData                    (encapsulated, deferred: 2 \
             fragments, 10 bytes)\n\
             \x20     > offset table #8\n\
             \x20     > fragment 0 #6\n\
             \x20     > fragment 1 #4\n"
        );
    }

    #[test]
    fn the_keyword_column_names_known_tags_and_marks_the_others() {
        // Covers: REQ-OBJ-0012, REQ-TOOL-0002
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
        // Covers: REQ-OBJ-0012, REQ-TOOL-0001
        let mut meta = Dataset::new();
        meta.insert(DataElement::bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            format!("{}\0", uids::IMPLICIT_VR_LITTLE_ENDIAN).into_bytes(),
        ));
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"DOE^JOHN".to_vec(),
        ));
        let file = DicomFile::new(FileMeta::new(meta), dataset);
        let raw = |transfer_syntax_declared| Origin::Raw {
            inferred: TransferSyntax::ImplicitVrLittleEndian,
            meta_group: transfer_syntax_declared,
            transfer_syntax_declared,
        };

        // The reader added the Transfer Syntax UID: not listed.
        let text = format_file(&file.clone().with_origin(raw(false)));
        assert_eq!(
            text,
            format!(
                "# File Meta Information\n\
                 # No Part-10 header; encoding inferred: {}\n\
                 # Data Set\n\
                 (0010,0010) PN PatientName                  #8      [DOE^JOHN]\n",
                uids::IMPLICIT_VR_LITTLE_ENDIAN
            )
        );

        // The input declared it: listed as read.
        let text = format_file(&file.with_origin(raw(true)));
        assert!(text.contains("encoding inferred"), "{text}");
        assert!(text.contains("(0002,0010) UI"), "{text}");
    }

    #[test]
    fn a_file_lists_its_headings_and_both_data_sets() {
        // Covers: REQ-OBJ-0012
        let mut meta = Dataset::new();
        meta.insert(DataElement::bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN).into_bytes(),
        ));
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::PATIENT_ID,
            Vr::Lo,
            b"ID42".to_vec(),
        ));
        let file = DicomFile::new(FileMeta::new(meta), set);
        assert_eq!(
            Listing::file(&file).to_string(),
            format!(
                "# File Meta Information\n{}# Data Set\n{}",
                Listing::dataset(file.meta.elements()),
                Listing::dataset(&file.dataset)
            )
        );
        // A Display adapter: it writes into any formatter, unaffected by the caller's flags.
        assert_eq!(
            format!("{:>80}", Listing::dataset(&file.dataset)),
            Listing::dataset(&file.dataset).to_string()
        );
    }

    proptest! {
        #[test]
        fn one_line_per_element_naming_its_tag_vr_and_keyword(
            picks in proptest::collection::btree_set(
                0..dicom_dictionary::entries().len(), 0..16),
            value in "[A-Z0-9 ]{0,12}",
        ) {
            // Covers: REQ-OBJ-0012
            let mut set = Dataset::new();
            for &index in &picks {
                let entry = &dicom_dictionary::entries()[index];
                let vr = entry.vr().filter(|vr| *vr != Vr::Sq).unwrap_or(Vr::Un);
                set.insert(DataElement::bytes(entry.tag, vr, value.as_bytes().to_vec()));
            }
            let listing = Listing::dataset(&set).to_string();
            let lines: Vec<&str> = listing.lines().collect();
            prop_assert_eq!(lines.len(), set.len());
            for (line, element) in lines.iter().zip(&set) {
                let mut fields = line.split_whitespace();
                let tag = element.tag.to_string();
                prop_assert_eq!(fields.next(), Some(tag.as_str()));
                prop_assert_eq!(fields.next(), Some(element.vr.code()));
                prop_assert_eq!(fields.next(), Some(keyword(element.tag)));
                let length = format!("#{}", value.len());
                prop_assert_eq!(fields.next(), Some(length.as_str()));
            }
        }
    }
}
