//! The DICOM data dictionary: the registry of data elements from PS3.6 §6 (Table 6-1), §7
//! (Table 7-1, File Meta Information), §8 (Table 8-1, directory structuring elements) and §9
//! (Table 9-1, Dynamic RTP Payload elements); with them the command elements of PS3.7 Annex E,
//! group 0000 (Table E.1-1, and Table E.2-1, the retired ones); and the registry of UIDs from
//! PS3.6 Annex A (Table A-1); in [`cid`], the context groups of PS3.16 Annex B that the library
//! uses; and, in [`sr`], the Value Types of the Content Items of structured content (PS3.3
//! §C.17.3.2.1).
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::dictionary`; the [user guide](https://roberthabrich.github.io/dcmkit/) shows it in use.
//!
//! The tables are **generated** from the vendored `DocBook` XML of a single, pinned edition of the
//! standard (see [`EDITION`]) by `cargo xtask codegen`; nothing in them is hand-maintained.
//!
//! Every keyword also has a [`Tag`] constant in [`tags`] — `tags::PATIENT_NAME` rather than
//! `Tag::new(0x0010, 0x0010)` or a keyword string that a typo turns into `None` — and every UID
//! keyword a `&str` constant in [`uids`] — `uids::CT_IMAGE_STORAGE` rather than a dotted literal.
//!
//! The command elements belong to the Command Set of a DIMSE message (PS3.7 §6.3), not to a data
//! set, but they are named and typed alike, so they are entries like the others: [`get`],
//! [`by_keyword`], [`entries`] and [`tags`] have them. Only they have the group number 0000.
//!
//! [`get`] also resolves the repeating groups (PS3.5 §7.6): `(6002,3000)` is Overlay Data like
//! `(6000,3000)`. Private data elements (PS3.5 §7.8) are not in the standard's dictionary; the
//! [`PrivateDictionary`] trait is the hook for vendor dictionaries, keyed by private creator,
//! and [`DicPrivateDictionary`] one read from text in DCMTK's dictionary format (`.dic`).
//!
//! # Examples
//! ```
//! use dcmkit::core::{Tag, Vr};
//! use dcmkit::dictionary::{Vm, by_keyword, get, tags};
//!
//! let entry = get(tags::PATIENT_NAME).expect("Patient's Name is in the dictionary");
//! assert_eq!(entry.keyword, "PatientName");
//! assert_eq!(entry.vr(), Some(Vr::Pn));
//! assert_eq!(entry.vm, Some(Vm::fixed(1)));
//!
//! assert_eq!(tags::PATIENT_NAME, Tag::new(0x0010, 0x0010));
//! assert_eq!(by_keyword("TransferSyntaxUID").map(|e| e.tag), Some(tags::TRANSFER_SYNTAX_UID));
//! ```
//!
//! ```
//! use dcmkit::dictionary::{UidType, sop_class, sop_classes, transfer_syntax, uid, uids};
//!
//! let ts = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN).expect("registered");
//! assert_eq!(ts.name, "Explicit VR Little Endian");
//! assert_eq!(ts.kind, UidType::TransferSyntax);
//!
//! assert!(uid("1.2.840.10008.1.2.2").is_some_and(|e| e.retired), "Explicit VR Big Endian");
//! assert!(transfer_syntax(uids::CT_IMAGE_STORAGE).is_none(), "a SOP Class, not a transfer syntax");
//!
//! // `kind` is the UID Type column; the predicates follow its nesting (PS3.4 §3.9).
//! let ct = sop_class(uids::CT_IMAGE_STORAGE).expect("a SOP Class");
//! assert_eq!(ct.kind, UidType::ImageStorageSopClass);
//! assert!(ct.is_sop_class() && ct.is_storage_sop_class() && ct.is_image_storage_sop_class());
//! let storage = sop_classes().filter(|e| e.is_storage_sop_class());
//! assert!(storage.count() > 200);
//! ```

pub mod cid;
mod dic;
mod generated;
mod private;
pub mod sr;
mod uid;
mod vm;

pub use dic::{DicError, DicErrorKind, DicPrivateDictionary, DicTagError};
pub use generated::EDITION;
pub use generated::{tags, uids};
pub use private::{NoPrivateDictionary, PrivateDictionary, PrivateEntry};
pub use uid::{
    UidEntry, UidType, sop_class, sop_classes, transfer_syntax, transfer_syntaxes, uid,
    uid_by_keyword, uid_entries,
};
pub use vm::{ParseVmError, Vm, VmMax};

use crate::core::{Tag, Vr};

/// One element of the dictionary: a data element of PS3.6, or a command element of PS3.7 Annex E
/// (group 0000).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// The element tag. For a repeating-group entry such as `(60xx,3000)` the placeholder digits
    /// are zero here and [`Entry::tag_mask`] marks them.
    pub tag: Tag,
    /// Bit mask over [`Tag::as_u32`] of the digits that are significant: `0xFFFF_FFFF` for a
    /// literal tag, with a zero nibble for every `x` placeholder of a repeating-group entry
    /// (PS3.5 §7.6).
    pub tag_mask: u32,
    /// The keyword, e.g. `"PatientName"`. Empty for the few retired entries the standard lists
    /// without one.
    pub keyword: &'static str,
    /// The human-readable name, e.g. `"Patient's Name"`; of a command element, what PS3.7 calls
    /// its Message Field, e.g. `"Command Field"`. Empty when the standard gives none.
    pub name: &'static str,
    /// The VR(s) the standard assigns, in the standard's order — one for almost every element,
    /// several for entries such as "US or SS". Empty when the standard gives none (the item and
    /// delimitation tags, and some retired entries).
    pub vrs: &'static [Vr],
    /// The value multiplicity, or `None` when the standard gives none.
    pub vm: Option<Vm>,
    /// Whether the element is retired.
    pub retired: bool,
}

impl Entry {
    /// The first (preferred) VR, if the standard assigns one.
    #[must_use]
    pub fn vr(&self) -> Option<Vr> {
        self.vrs.first().copied()
    }

    /// Returns `true` if this entry describes a repeating group (has `x` placeholders).
    #[must_use]
    pub fn is_repeating(&self) -> bool {
        self.tag_mask != u32::MAX
    }
}

/// All literal-tag entries, sorted by tag: the data elements of PS3.6 and, first, the command
/// elements of PS3.7 Annex E, those of group 0000. Repeating-group entries are listed separately
/// by [`repeating_entries`].
///
/// What lists the elements a data set may hold leaves out group 0000:
/// ```
/// use dcmkit::dictionary::{entries, tags};
///
/// let data_elements = entries().iter().filter(|e| e.tag.group != 0x0000);
/// assert!(data_elements.count() < entries().len());
/// assert_eq!(entries()[0].tag, tags::COMMAND_GROUP_LENGTH);
/// ```
#[must_use]
pub fn entries() -> &'static [Entry] {
    &generated::DATA_ELEMENTS
}

/// The repeating-group entries (tags with `x` placeholders, e.g. `(60xx,3000)`), sorted by
/// their placeholder-zeroed tag.
#[must_use]
pub fn repeating_entries() -> &'static [Entry] {
    &generated::REPEATING_ELEMENTS
}

/// Looks up the entry for `tag`: a literal entry, or else the repeating-group entry whose pattern
/// it matches. Private (odd-group) tags never match a repeating group (PS3.5 §7.6, §7.8).
///
/// An entry with the placeholder in its group, such as Overlay Data `(60xx,3000)`, matches only
/// the even groups whose placeholder byte is `00` to `1E`: "Repeating Groups shall only be
/// allowed in the even numbered Groups 6000-601E" (PS3.5 §7.6), so `(6020,3000)` is no
/// dictionary element. The retired entries with the placeholder in their group are bounded
/// alike: the Curves `(50xx,eeee)`, which PS3.5-2004 §7.6 allowed "in the even Groups
/// (5000-501E,eeee)" (the pinned edition retired them, PS3.5 §7.6 Note 1), and the Variable Pixel
/// Data `(7Fxx,eeee)`, given the same range here. An entry with placeholders in its element
/// alone, such as `(0028,04x0)` or `(1010,xxxx)`, matches every value of them.
///
/// # Examples
/// ```
/// use dcmkit::core::Tag;
/// use dcmkit::dictionary::{get, tags};
///
/// let overlay = get(tags::OVERLAY_DATA).expect("Overlay Data, (60xx,3000)");
/// assert_eq!(get(Tag::new(0x601E, 0x3000)), Some(overlay), "the last overlay plane");
/// assert_eq!(get(Tag::new(0x6020, 0x3000)), None, "past the repeating group");
/// assert_eq!(get(Tag::new(0x6001, 0x3000)), None, "a private tag");
/// assert_eq!(get(Tag::new(0x0003, 0x3000)), None, "an illegal group");
/// ```
#[must_use]
pub fn get(tag: Tag) -> Option<&'static Entry> {
    let table = entries();
    if let Ok(i) = table.binary_search_by_key(&tag, |e| e.tag) {
        return Some(&table[i]);
    }
    // Neither private tags nor those of the illegal groups (PS3.5 §7.1) repeat a public entry.
    if tag.is_private() || tag.is_illegal_group() {
        return None;
    }
    let value = tag.as_u32();
    repeating_entries()
        .iter()
        .find(|e| value & e.tag_mask == e.tag.as_u32() && in_group_range(e, tag))
}

/// The group half of the mask of an entry with the placeholder `xx` in its group, as
/// `(60xx,3000)` has.
const GROUP_PLACEHOLDER: u32 = 0xFF00_0000;

/// The last placeholder byte a repeating group may have: groups `6000` to `601E` (PS3.5 §7.6).
const LAST_REPEATING_GROUP: u16 = 0x1E;

/// Whether `tag`, which matches `entry`'s pattern, is in the range of groups the entry repeats
/// over: for a placeholder in the group, the even groups with a placeholder byte of `00` to `1E`
/// (PS3.5 §7.6); for placeholders in the element alone, any.
fn in_group_range(entry: &Entry, tag: Tag) -> bool {
    if entry.tag_mask & 0xFFFF_0000 != GROUP_PLACEHOLDER {
        return true;
    }
    let placeholder = tag.group & 0x00FF;
    placeholder.is_multiple_of(2) && placeholder <= LAST_REPEATING_GROUP
}

/// Looks up an entry by its keyword, e.g. `"PatientName"`. Case-sensitive.
#[must_use]
pub fn by_keyword(keyword: &str) -> Option<&'static Entry> {
    let index = &generated::KEYWORD_INDEX;
    index
        .binary_search_by_key(&keyword, |(k, _)| k)
        .ok()
        .map(|i| &entries()[usize::from(index[i].1)])
}

#[cfg(test)]
mod tests {
    use super::{EDITION, Entry, Vm, by_keyword, entries, get, repeating_entries, tags};
    use crate::core::{Tag, Vr};
    use proptest::prelude::*;

    #[test]
    fn looks_up_common_elements() {
        // Covers: REQ-DICT-0001
        let name = get(Tag::new(0x0010, 0x0010)).unwrap();
        assert_eq!(name.keyword, "PatientName");
        assert_eq!(name.name, "Patient's Name");
        assert_eq!(name.vrs, &[Vr::Pn]);
        assert_eq!(name.vm, Some(Vm::fixed(1)));
        assert!(!name.retired);

        let charset = get(Tag::new(0x0008, 0x0005)).unwrap();
        assert_eq!(charset.keyword, "SpecificCharacterSet");
        assert_eq!(charset.vm, Some(Vm::unbounded(1, 1)));
    }

    #[test]
    fn multi_vr_entries_keep_the_standards_order() {
        // Covers: REQ-DICT-0001
        let smallest = get(Tag::new(0x0028, 0x0106)).unwrap();
        assert_eq!(smallest.keyword, "SmallestImagePixelValue");
        assert_eq!(smallest.vrs, &[Vr::Us, Vr::Ss]);
        assert_eq!(smallest.vr(), Some(Vr::Us));

        let lut = get(Tag::new(0x0028, 0x3006)).unwrap();
        assert_eq!(lut.vrs, &[Vr::Us, Vr::Ow]);
        assert_eq!(
            lut.vm,
            Some(Vm::unbounded(1, 1)),
            "\"1-n or 1\" is read as 1-n"
        );
    }

    #[test]
    fn retired_elements_are_flagged() {
        // Covers: REQ-DICT-0001
        let length_to_end = get(Tag::new(0x0008, 0x0001)).unwrap();
        assert!(length_to_end.retired);
        assert_eq!(length_to_end.keyword, "LengthToEnd");

        // A retired entry the standard lists with no name, keyword, VR or VM.
        let blank = get(Tag::new(0x0008, 0x0202)).unwrap();
        assert!(blank.retired);
        assert_eq!(blank.keyword, "");
        assert_eq!(blank.vrs, &[]);
        assert_eq!(blank.vm, None);
    }

    #[test]
    fn delimitation_tags_have_no_vr() {
        // Covers: REQ-DICT-0001
        let item = get(Tag::new(0xFFFE, 0xE000)).unwrap();
        assert_eq!(item.keyword, "Item");
        assert_eq!(item.vr(), None);
    }

    #[test]
    fn repeating_group_entries_match_by_mask() {
        // Covers: REQ-DICT-0001, REQ-DICT-0002
        let overlay = get(Tag::new(0x6000, 0x3000)).unwrap();
        assert_eq!(overlay.keyword, "OverlayData");
        assert_eq!(overlay.tag_mask, 0xFF00_FFFF);
        assert!(overlay.is_repeating());
        assert_eq!(get(Tag::new(0x6002, 0x3000)), Some(overlay));
        assert_eq!(get(Tag::new(0x601E, 0x3000)), Some(overlay), "last plane");
        assert_eq!(
            get(Tag::new(0x6001, 0x3000)),
            None,
            "odd group is private, not an overlay"
        );
        // Curve data (50xx, retired) and the group-wide (1010,xxxx) Zonal Map pattern.
        assert_eq!(
            get(Tag::new(0x5004, 0x3000)).map(|e| e.keyword),
            Some("CurveData")
        );
        assert_eq!(
            get(Tag::new(0x1010, 0x1234)).map(|e| e.keyword),
            Some("ZonalMap")
        );
        // A placeholder digit matches any value 0–F (Table 6-1 note), but the literal digits must
        // match exactly.
        assert_eq!(get(Tag::new(0x6002, 0x3001)), None);

        // The zeroed pattern (0028,04x0) does not shadow the literal (0028,0400).
        let literal = get(Tag::new(0x0028, 0x0400)).unwrap();
        assert_eq!(literal.keyword, "TransformLabel");
        assert!(!literal.is_repeating());
        let pattern = get(Tag::new(0x0028, 0x0410)).unwrap();
        assert_eq!(pattern.keyword, "RowsForNthOrderCoefficients");
        assert!(pattern.is_repeating());
    }

    #[test]
    fn group_placeholders_repeat_over_the_even_groups_to_1e() {
        // Covers: REQ-DICT-0002
        let overlay = get(tags::OVERLAY_DATA).unwrap();
        for group in (0x6000..=0x601E).step_by(2) {
            assert_eq!(get(Tag::new(group, 0x3000)), Some(overlay), "{group:04X}");
        }
        for group in [0x5FFE, 0x6001, 0x601F, 0x6020, 0x6022, 0x60FE] {
            assert_eq!(get(Tag::new(group, 0x3000)), None, "{group:04X}");
        }
        // The retired Curves (PS3.5-2004 §7.6) and Variable Pixel Data have the same range.
        let curve = get(tags::CURVE_DATA).unwrap();
        assert_eq!(get(Tag::new(0x501E, 0x3000)), Some(curve));
        assert_eq!(get(Tag::new(0x5020, 0x3000)), None);
        let variable = get(tags::VARIABLE_PIXEL_DATA).unwrap();
        assert_eq!(get(Tag::new(0x7F1E, 0x0010)), Some(variable));
        assert_eq!(get(Tag::new(0x7F20, 0x0010)), None);
        assert_eq!(
            get(tags::PIXEL_DATA).map(|e| e.keyword),
            Some("PixelData"),
            "(7FE0,0010) is the literal Pixel Data"
        );
        // Placeholders in the element alone are not bounded.
        assert_eq!(
            get(Tag::new(0x1010, 0xFFFE)).map(|e| e.keyword),
            Some("ZonalMap")
        );
        assert_eq!(
            get(Tag::new(0x0028, 0x04F0)).map(|e| e.keyword),
            Some("RowsForNthOrderCoefficients")
        );
    }

    /// The entries with the placeholder in their group (`60xx`, `50xx`, `7Fxx`).
    fn group_placeholder_entries() -> Vec<&'static Entry> {
        repeating_entries()
            .iter()
            .filter(|e| e.tag_mask >> 16 == 0xFF00)
            .collect()
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(256, 8))]

        #[test]
        fn a_group_placeholder_matches_the_even_bytes_to_1e_alone(
            index in any::<prop::sample::Index>(),
            byte in 0u16..=0xFF,
        ) {
            // Covers: REQ-DICT-0002
            let entries = group_placeholder_entries();
            let entry = entries[index.index(entries.len())];
            let tag = Tag::new(entry.tag.group | byte, entry.tag.element);
            let found = get(tag);
            if byte.is_multiple_of(2) && byte <= 0x1E {
                prop_assert_eq!(found, Some(entry), "{}", tag);
            } else {
                // Nothing but a literal entry, (7FE0,0010) Pixel Data, is found there.
                prop_assert!(found.is_none_or(|e| !e.is_repeating()), "{}", tag);
            }
        }
    }

    #[test]
    fn includes_file_meta_and_directory_elements() {
        // Covers: REQ-DICT-0003
        let ts = get(Tag::new(0x0002, 0x0010)).unwrap();
        assert_eq!(ts.keyword, "TransferSyntaxUID");
        assert_eq!(ts.vrs, &[Vr::Ui]);

        let file_set = get(Tag::new(0x0004, 0x1130)).unwrap();
        assert_eq!(file_set.keyword, "FileSetID");
        assert_eq!(file_set.vrs, &[Vr::Cs]);

        let record = get(Tag::new(0x0004, 0x1430)).unwrap();
        assert_eq!(record.keyword, "DirectoryRecordType");
    }

    #[test]
    fn includes_dynamic_rtp_payload_elements() {
        // Covers: REQ-DICT-0001
        // PS3.6 Table 9-1 lists a single element, (0006,0001), which PS3.3 Table C.7.6.27-1 uses.
        let by_tag = get(Tag::new(0x0006, 0x0001)).unwrap();
        assert_eq!(by_tag.keyword, "CurrentFrameFunctionalGroupsSequence");
        assert_eq!(by_tag.name, "Current Frame Functional Groups Sequence");
        assert_eq!(by_tag.vrs, &[Vr::Sq]);
        assert_eq!(by_tag.vm, Some(Vm::fixed(1)));
        assert!(!by_tag.retired);

        let by_keyword = by_keyword("CurrentFrameFunctionalGroupsSequence").unwrap();
        assert_eq!(by_keyword.tag, Tag::new(0x0006, 0x0001));
        assert_eq!(
            tags::CURRENT_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            Tag::new(0x0006, 0x0001)
        );
    }

    /// Every row of PS3.7 Tables E.1-1 and E.2-1 (2026e), transcribed: tag, name, keyword, VR,
    /// whether the VM is 1-n rather than 1, retired.
    #[rustfmt::skip]
    const COMMAND_ELEMENTS: [(u16, &str, &str, Vr, bool, bool); 46] = [
        (0x0000, "Command Group Length", "CommandGroupLength", Vr::Ul, false, false),
        (0x0002, "Affected SOP Class UID", "AffectedSOPClassUID", Vr::Ui, false, false),
        (0x0003, "Requested SOP Class UID", "RequestedSOPClassUID", Vr::Ui, false, false),
        (0x0100, "Command Field", "CommandField", Vr::Us, false, false),
        (0x0110, "Message ID", "MessageID", Vr::Us, false, false),
        (0x0120, "Message ID Being Responded To", "MessageIDBeingRespondedTo", Vr::Us, false, false),
        (0x0600, "Move Destination", "MoveDestination", Vr::Ae, false, false),
        (0x0700, "Priority", "Priority", Vr::Us, false, false),
        (0x0800, "Command Data Set Type", "CommandDataSetType", Vr::Us, false, false),
        (0x0900, "Status", "Status", Vr::Us, false, false),
        (0x0901, "Offending Element", "OffendingElement", Vr::At, true, false),
        (0x0902, "Error Comment", "ErrorComment", Vr::Lo, false, false),
        (0x0903, "Error ID", "ErrorID", Vr::Us, false, false),
        (0x1000, "Affected SOP Instance UID", "AffectedSOPInstanceUID", Vr::Ui, false, false),
        (0x1001, "Requested SOP Instance UID", "RequestedSOPInstanceUID", Vr::Ui, false, false),
        (0x1002, "Event Type ID", "EventTypeID", Vr::Us, false, false),
        (0x1005, "Attribute Identifier List", "AttributeIdentifierList", Vr::At, true, false),
        (0x1008, "Action Type ID", "ActionTypeID", Vr::Us, false, false),
        (0x1020, "Number of Remaining Sub-operations", "NumberOfRemainingSuboperations", Vr::Us, false, false),
        (0x1021, "Number of Completed Sub-operations", "NumberOfCompletedSuboperations", Vr::Us, false, false),
        (0x1022, "Number of Failed Sub-operations", "NumberOfFailedSuboperations", Vr::Us, false, false),
        (0x1023, "Number of Warning Sub-operations", "NumberOfWarningSuboperations", Vr::Us, false, false),
        (0x1030, "Move Originator Application Entity Title", "MoveOriginatorApplicationEntityTitle", Vr::Ae, false, false),
        (0x1031, "Move Originator Message ID", "MoveOriginatorMessageID", Vr::Us, false, false),
        (0x0001, "Command Length to End", "CommandLengthToEnd", Vr::Ul, false, true),
        (0x0010, "Command Recognition Code", "CommandRecognitionCode", Vr::Sh, false, true),
        (0x0200, "Initiator", "Initiator", Vr::Ae, false, true),
        (0x0300, "Receiver", "Receiver", Vr::Ae, false, true),
        (0x0400, "Find Location", "FindLocation", Vr::Ae, false, true),
        (0x0850, "Number of Matches", "NumberOfMatches", Vr::Us, false, true),
        (0x0860, "Response Sequence Number", "ResponseSequenceNumber", Vr::Us, false, true),
        (0x4000, "Dialog Receiver", "DialogReceiver", Vr::Lt, false, true),
        (0x4010, "Terminal Type", "TerminalType", Vr::Lt, false, true),
        (0x5010, "Message Set ID", "MessageSetID", Vr::Sh, false, true),
        (0x5020, "End Message ID", "EndMessageID", Vr::Sh, false, true),
        (0x5110, "Display Format", "DisplayFormat", Vr::Lt, false, true),
        (0x5120, "Page Position ID", "PagePositionID", Vr::Lt, false, true),
        (0x5130, "Text Format ID", "TextFormatID", Vr::Cs, false, true),
        (0x5140, "Normal/Reverse", "NormalReverse", Vr::Cs, false, true),
        (0x5150, "Add Gray Scale", "AddGrayScale", Vr::Cs, false, true),
        (0x5160, "Borders", "Borders", Vr::Cs, false, true),
        (0x5170, "Copies", "Copies", Vr::Is, false, true),
        (0x5180, "Command Magnification Type", "CommandMagnificationType", Vr::Cs, false, true),
        (0x5190, "Erase", "Erase", Vr::Cs, false, true),
        (0x51A0, "Print", "Print", Vr::Cs, false, true),
        (0x51B0, "Overlays", "Overlays", Vr::Us, true, true),
    ];

    #[test]
    fn includes_every_command_element() {
        // Covers: REQ-DICT-0006
        for (element, name, keyword, vr, many, retired) in COMMAND_ELEMENTS {
            let tag = Tag::new(0x0000, element);
            let entry = get(tag).unwrap_or_else(|| panic!("{tag}"));
            let vm = if many {
                Vm::unbounded(1, 1)
            } else {
                Vm::fixed(1)
            };
            assert_eq!(
                *entry,
                Entry {
                    tag,
                    tag_mask: u32::MAX,
                    keyword,
                    name,
                    vrs: entry.vrs,
                    vm: Some(vm),
                    retired
                }
            );
            assert_eq!(entry.vrs, [vr], "{tag}");
            assert_eq!(by_keyword(keyword), Some(entry));
        }
        // And nothing else is of group 0000.
        let listed: Vec<&Entry> = entries().iter().filter(|e| e.tag.group == 0).collect();
        assert_eq!(listed.len(), 46);
        assert_eq!(listed.iter().filter(|e| !e.retired).count(), 24, "E.1-1");
        assert_eq!(listed.iter().filter(|e| e.retired).count(), 22, "E.2-1");
        assert_eq!(get(Tag::new(0x0000, 0x0004)), None, "no command element");
    }

    #[test]
    fn command_elements_have_tag_constants() {
        // Covers: REQ-DICT-0006
        assert_eq!(tags::AFFECTED_SOP_INSTANCE_UID, Tag::new(0x0000, 0x1000));
        assert_eq!(tags::REQUESTED_SOP_INSTANCE_UID, Tag::new(0x0000, 0x1001));
        assert_eq!(tags::COMMAND_GROUP_LENGTH, Tag::new(0x0000, 0x0000));
        assert_eq!(tags::STATUS, Tag::new(0x0000, 0x0900));
        assert_eq!(tags::OVERLAYS, Tag::new(0x0000, 0x51B0), "retired");
    }

    #[test]
    fn keyword_lookup_round_trips_every_keyword() {
        // Covers: REQ-DICT-0001
        for entry in entries().iter().filter(|e| !e.keyword.is_empty()) {
            let found = by_keyword(entry.keyword).unwrap_or_else(|| panic!("{}", entry.keyword));
            assert_eq!(found.tag, entry.tag);
        }
        assert!(by_keyword("NoSuchKeyword").is_none());
        assert!(by_keyword("patientname").is_none(), "case-sensitive");
    }

    #[test]
    fn table_is_sorted_and_unique_by_tag() {
        // Covers: REQ-DICT-0001
        let table = entries();
        assert!(
            table.len() > 5000,
            "expected the full registry, got {}",
            table.len()
        );
        for pair in table.windows(2) {
            assert!(
                pair[0].tag < pair[1].tag,
                "{:?} before {:?}",
                pair[0].tag,
                pair[1].tag
            );
        }
        assert!(
            get(Tag::new(0x0009, 0x0010)).is_none(),
            "private tags are not listed"
        );
        assert!(repeating_entries().iter().all(Entry::is_repeating));
        assert!(entries().iter().all(|e| !e.is_repeating()));
    }

    #[test]
    fn tag_constants_match_the_registry() {
        // Covers: REQ-DICT-0001, REQ-DICT-0003
        assert_eq!(tags::PATIENT_NAME, Tag::new(0x0010, 0x0010));
        assert_eq!(tags::PATIENT_ID, Tag::new(0x0010, 0x0020));
        assert_eq!(tags::SOP_CLASS_UID, Tag::new(0x0008, 0x0016));
        assert_eq!(tags::PIXEL_DATA, Tag::new(0x7FE0, 0x0010));
        assert_eq!(tags::TRANSFER_SYNTAX_UID, Tag::new(0x0002, 0x0010));
        assert_eq!(tags::FILE_SET_ID, Tag::new(0x0004, 0x1130));
        assert_eq!(tags::OVERLAY_DATA, Tag::new(0x6000, 0x3000));
        assert_eq!(tags::ITEM, Tag::new(0xFFFE, 0xE000));

        // One constant per keyword, each equal to its entry's tag.
        let with_keyword = entries()
            .iter()
            .chain(repeating_entries())
            .filter(|e| !e.keyword.is_empty())
            .count();
        assert_eq!(tags::ALL.len(), with_keyword);
        for (keyword, tag) in &tags::ALL {
            let entry = by_keyword(keyword)
                .or_else(|| repeating_entries().iter().find(|e| e.keyword == *keyword))
                .unwrap_or_else(|| panic!("{keyword}"));
            assert_eq!(*tag, entry.tag, "{keyword}");
        }
    }

    #[test]
    fn edition_is_exposed() {
        // Covers: REQ-DICT-0001
        let (year, letter) = EDITION.split_at(4);
        assert!(year.chars().all(|c| c.is_ascii_digit()), "{EDITION}");
        assert!(matches!(letter, "a" | "b" | "c" | "d" | "e"), "{EDITION}");
    }
}
