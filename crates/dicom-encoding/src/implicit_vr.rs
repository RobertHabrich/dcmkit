use dicom_core::{Tag, Vr};

/// Resolves the VR of `tag` for a data element encoded without a VR field (Implicit VR,
/// PS3.5 §7.1.3), from the data dictionary and the standard's fixed assignments.
///
/// The rules, in order:
///
/// 1. **Group Length** elements `(gggg,0000)` are `UL` (PS3.5 §7.2).
/// 2. **Private Creator** elements `(gggg,0010–00FF)` with odd `gggg` are `LO` (PS3.5 §7.8.1).
/// 3. Any other **private** element is `UN`: private data dictionaries are not consulted.
/// 4. Elements in the **data dictionary** (PS3.6) get their dictionary VR; for entries that list
///    several VRs:
///    - `OB or OW` resolves to `OW`. PS3.5 Annex A.1 fixes `OW` for Pixel Data (7FE0,0010),
///      Overlay Data (60xx,3000), and Waveform Data (5400,1010) under Implicit VR Little Endian;
///      the same resolution is applied to the few remaining `OB or OW` entries, whose byte
///      encoding is identical either way.
///    - otherwise the **first** VR the standard lists is used: `US` for `US or SS` (the sign is
///      determined by Pixel Representation (0028,0103), which a raw decoder does not know) and for
///      `US or OW` LUT Data (0028,3006), matching PS3.5 Annex A.1.
/// 5. Everything else — tags not in the dictionary, and dictionary entries without a VR (the
///    Item and delimitation tags, a few retired elements) — is `UN` (PS3.5 §6.2.2).
///
/// # Examples
/// ```
/// use dicom_core::{Tag, Vr};
/// use dicom_dictionary::tags;
/// use dicom_encoding::implicit_vr;
///
/// assert_eq!(implicit_vr(tags::PATIENT_NAME), Vr::Pn);
/// assert_eq!(implicit_vr(tags::PIXEL_DATA), Vr::Ow); // "OB or OW" → OW
/// assert_eq!(implicit_vr(tags::SMALLEST_IMAGE_PIXEL_VALUE), Vr::Us); // "US or SS" → US
/// assert_eq!(implicit_vr(Tag::new(0x0009, 0x0010)), Vr::Lo); // private creator
/// assert_eq!(implicit_vr(Tag::new(0x0009, 0x1001)), Vr::Un); // private data element
/// ```
#[must_use]
pub fn implicit_vr(tag: Tag) -> Vr {
    if tag.is_group_length() {
        return Vr::Ul;
    }
    if tag.is_private() {
        return if is_private_creator(tag) {
            Vr::Lo
        } else {
            Vr::Un
        };
    }
    match dicom_dictionary::get(tag).map(|entry| entry.vrs) {
        Some([Vr::Ob, Vr::Ow]) => Vr::Ow,
        Some([first, ..]) => *first,
        Some([]) | None => Vr::Un,
    }
}

/// Returns `true` for a Private Creator Data Element `(gggg,0010–00FF)`, `gggg` odd (PS3.5 §7.8.1).
const fn is_private_creator(tag: Tag) -> bool {
    tag.is_private() && matches!(tag.element, 0x0010..=0x00FF)
}

#[cfg(test)]
mod tests {
    use super::implicit_vr;
    use dicom_core::{Tag, Vr};
    use dicom_dictionary::tags;
    use dicom_dictionary::{entries, repeating_entries};

    #[test]
    fn single_vr_entries_use_the_dictionary_vr() {
        // Covers: REQ-ENC-0004
        assert_eq!(implicit_vr(tags::PATIENT_NAME), Vr::Pn);
        assert_eq!(implicit_vr(tags::SOP_CLASS_UID), Vr::Ui);
        assert_eq!(implicit_vr(tags::ROWS), Vr::Us);
        assert_eq!(implicit_vr(tags::REFERENCED_IMAGE_SEQUENCE), Vr::Sq);
        // A repeating-group entry resolves through its pattern.
        assert_eq!(implicit_vr(Tag::new(0x6002, 0x0010)), Vr::Us); // Overlay Rows
    }

    #[test]
    fn ob_or_ow_resolves_to_ow_per_annex_a1() {
        // Covers: REQ-ENC-0004
        assert_eq!(implicit_vr(tags::PIXEL_DATA), Vr::Ow); // Pixel Data
        assert_eq!(implicit_vr(tags::OVERLAY_DATA), Vr::Ow); // Overlay Data
        assert_eq!(implicit_vr(Tag::new(0x6004, 0x3000)), Vr::Ow); // Overlay Data, 3rd plane
        assert_eq!(implicit_vr(tags::WAVEFORM_DATA), Vr::Ow); // Waveform Data
    }

    #[test]
    fn other_multi_vr_entries_use_the_first_vr() {
        // Covers: REQ-ENC-0004
        assert_eq!(implicit_vr(tags::SMALLEST_IMAGE_PIXEL_VALUE), Vr::Us); // US or SS
        assert_eq!(implicit_vr(tags::LUT_DESCRIPTOR), Vr::Us); // LUT Descriptor, US or SS
        assert_eq!(implicit_vr(tags::LUT_DATA), Vr::Us); // LUT Data, US or OW
        assert_eq!(implicit_vr(tags::GRAY_LOOKUP_TABLE_DATA), Vr::Us); // US or SS or OW (retired)
    }

    #[test]
    fn every_dictionary_entry_resolves_to_one_of_its_vrs() {
        // Covers: REQ-ENC-0004
        for entry in entries().iter().chain(repeating_entries()) {
            // Fill a repeating-group entry's placeholder digits with 2s so it resolves through its
            // pattern rather than colliding with a literal tag (e.g. (0028,04x0) vs (0028,0400)).
            let tag = Tag::from(entry.tag.as_u32() | (!entry.tag_mask & 0x2222_2222));
            let vr = implicit_vr(tag);
            if entry.vrs.is_empty() {
                assert_eq!(vr, Vr::Un, "{}", entry.keyword);
            } else {
                assert!(entry.vrs.contains(&vr), "{}: {vr:?}", entry.keyword);
            }
        }
    }

    #[test]
    fn group_length_is_ul() {
        // Covers: REQ-ENC-0004
        assert_eq!(implicit_vr(Tag::new(0x0008, 0x0000)), Vr::Ul);
        assert_eq!(
            implicit_vr(Tag::new(0x0009, 0x0000)),
            Vr::Ul,
            "private group length"
        );
        assert_eq!(
            implicit_vr(tags::FILE_META_INFORMATION_GROUP_LENGTH),
            Vr::Ul
        );
    }

    #[test]
    fn private_tags_are_creator_lo_or_un() {
        // Covers: REQ-ENC-0004
        assert_eq!(implicit_vr(Tag::new(0x0009, 0x0010)), Vr::Lo);
        assert_eq!(implicit_vr(Tag::new(0x0009, 0x00FF)), Vr::Lo);
        assert_eq!(
            implicit_vr(Tag::new(0x0009, 0x0001)),
            Vr::Un,
            "reserved, not a creator"
        );
        assert_eq!(
            implicit_vr(Tag::new(0x0009, 0x0100)),
            Vr::Un,
            "first private data element"
        );
        assert_eq!(implicit_vr(Tag::new(0x0009, 0x1001)), Vr::Un);
        // An odd group never matches a repeating-group pattern.
        assert_eq!(implicit_vr(Tag::new(0x6001, 0x3000)), Vr::Un);
    }

    #[test]
    fn unknown_and_vr_less_tags_are_un() {
        // Covers: REQ-ENC-0004
        assert_eq!(
            implicit_vr(Tag::new(0x0008, 0xFFFF)),
            Vr::Un,
            "not in the dictionary"
        );
        assert_eq!(implicit_vr(tags::ITEM), Vr::Un, "Item");
        assert_eq!(
            implicit_vr(tags::ITEM_DELIMITATION_ITEM),
            Vr::Un,
            "Item Delimitation Item"
        );
        assert_eq!(
            implicit_vr(tags::SEQUENCE_DELIMITATION_ITEM),
            Vr::Un,
            "Sequence Delimitation Item"
        );
        assert_eq!(
            implicit_vr(Tag::new(0x0008, 0x0202)),
            Vr::Un,
            "retired entry without a VR"
        );
    }
}
