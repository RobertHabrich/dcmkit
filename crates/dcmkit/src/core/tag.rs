use core::fmt;

/// A DICOM data-element tag: an ordered pair of 16-bit `(group, element)` numbers that uniquely
/// identifies an attribute (PS3.5 §7.1).
///
/// # Examples
/// ```
/// use dcmkit::core::Tag;
///
/// let patient_name = Tag::new(0x0010, 0x0010);
/// assert_eq!(patient_name.to_string(), "(0010,0010)");
/// assert!(!patient_name.is_private());
///
/// // Private data elements (odd group) are reserved in blocks by a Private Creator element
/// // (PS3.5 §7.8.1): (0009,1001) belongs to the block that (0009,0010) reserves.
/// let private = Tag::new(0x0009, 0x1001);
/// assert_eq!(private.private_creator(), Some(Tag::new(0x0009, 0x0010)));
/// assert_eq!(private.private_element_offset(), Some(0x01));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a tag is a group number and an element number (PS3.5 §7.1.1)"
)]
pub struct Tag {
    /// Group number — the high 16 bits of the tag.
    pub group: u16,
    /// Element number — the low 16 bits of the tag.
    pub element: u16,
}

impl Tag {
    /// Creates a tag from its `group` and `element` numbers.
    #[must_use]
    pub const fn new(group: u16, element: u16) -> Self {
        Self { group, element }
    }

    /// Returns the tag as a single 32-bit value, `(group << 16) | element`.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        let [g_hi, g_lo] = self.group.to_be_bytes();
        let [e_hi, e_lo] = self.element.to_be_bytes();
        u32::from_be_bytes([g_hi, g_lo, e_hi, e_lo])
    }

    /// Returns `true` if this is a private tag: its group number is odd and not one of the
    /// illegal groups 0001, 0003, 0005, 0007 and FFFF (PS3.5 §7.1, PS3.5 §7.8.1; see
    /// [`Tag::is_illegal_group`]).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Tag;
    ///
    /// assert!(Tag::new(0x0009, 0x1001).is_private());
    /// assert!(!Tag::new(0x0010, 0x0010).is_private(), "even group: public");
    /// assert!(!Tag::new(0x0003, 0x1001).is_private(), "illegal group, not private");
    /// ```
    #[must_use]
    pub const fn is_private(self) -> bool {
        self.group & 1 == 1 && !self.is_illegal_group()
    }

    /// Returns `true` if the tag's group is one of the odd groups 0001, 0003, 0005, 0007 and
    /// FFFF, which are not private groups (PS3.5 §7.1) and whose elements shall not be used
    /// (PS3.5 §7.8.1; for FFFF also PS3.5 §7.5.1).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Tag;
    ///
    /// assert!(Tag::new(0x0005, 0x0010).is_illegal_group());
    /// assert!(Tag::new(0xFFFF, 0x0000).is_illegal_group());
    /// assert!(!Tag::new(0x0009, 0x0010).is_illegal_group(), "a private group");
    /// assert!(!Tag::new(0xFFFE, 0xE000).is_illegal_group(), "the item tags' group");
    /// ```
    #[must_use]
    pub const fn is_illegal_group(self) -> bool {
        matches!(self.group, 0x0001 | 0x0003 | 0x0005 | 0x0007 | 0xFFFF)
    }

    /// Returns `true` if this is a group-length tag, i.e. its element number is `0000`.
    #[must_use]
    pub const fn is_group_length(self) -> bool {
        self.element == 0x0000
    }

    /// Returns `true` if this is a Private Creator Data Element: `(gggg,0010–00FF)` with
    /// `gggg` a private group ([`Tag::is_private`], PS3.5 §7.8.1). Its value identifies the
    /// creator of the private data elements in the block `(gggg,xx00–xxFF)`, where `xx` is this
    /// element number.
    #[must_use]
    pub const fn is_private_creator(self) -> bool {
        self.is_private() && matches!(self.element, 0x0010..=0x00FF)
    }

    /// For a private data element `(gggg,xxyy)`, the Private Creator element `(gggg,00xx)` that
    /// reserves its block (PS3.5 §7.8.1).
    ///
    /// `None` for anything that is not a private data element inside a reservable block: public
    /// tags, tags of the illegal groups ([`Tag::is_illegal_group`]), private group lengths, the
    /// creator elements themselves and the elements `(gggg,0001–0FFF)`, whose block numbers
    /// `00`–`0F` no creator element can reserve.
    #[must_use]
    pub const fn private_creator(self) -> Option<Tag> {
        if self.is_private() && self.element >= 0x1000 {
            Some(Tag::new(self.group, self.element >> 8))
        } else {
            None
        }
    }

    /// For a private data element `(gggg,xxyy)`, its offset `yy` within the block its creator
    /// reserves (PS3.5 §7.8.1) — the element number by which a private dictionary identifies it,
    /// independent of the block `xx` a particular data set assigned to that creator.
    ///
    /// `None` in the same cases as [`Tag::private_creator`].
    #[must_use]
    pub const fn private_element_offset(self) -> Option<u8> {
        if self.private_creator().is_some() {
            Some((self.element & 0x00FF) as u8)
        } else {
            None
        }
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({:04X},{:04X})", self.group, self.element)
    }
}

impl fmt::Debug for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Tag({:04X},{:04X})", self.group, self.element)
    }
}

impl From<(u16, u16)> for Tag {
    fn from((group, element): (u16, u16)) -> Self {
        Self::new(group, element)
    }
}

impl From<u32> for Tag {
    fn from(value: u32) -> Self {
        let [g_hi, g_lo, e_hi, e_lo] = value.to_be_bytes();
        Self::new(
            u16::from_be_bytes([g_hi, g_lo]),
            u16::from_be_bytes([e_hi, e_lo]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Tag;

    #[test]
    fn display_is_zero_padded_uppercase_hex() {
        assert_eq!(Tag::new(0x0010, 0x0010).to_string(), "(0010,0010)");
        assert_eq!(Tag::new(0x7FE0, 0x0010).to_string(), "(7FE0,0010)");
        assert_eq!(Tag::new(0x0002, 0x0000).to_string(), "(0002,0000)");
    }

    #[test]
    fn u32_round_trip() {
        let tag = Tag::new(0x7FE0, 0x0010);
        assert_eq!(tag.as_u32(), 0x7FE0_0010);
        assert_eq!(Tag::from(tag.as_u32()), tag);
    }

    #[test]
    fn private_and_group_length_classification() {
        // Covers: REQ-CORE-0002
        assert!(Tag::new(0x0009, 0x0010).is_private());
        assert!(!Tag::new(0x0008, 0x0018).is_private());
        assert!(Tag::new(0x0008, 0x0000).is_group_length());
        assert!(!Tag::new(0x0008, 0x0018).is_group_length());
    }

    #[test]
    fn private_creator_elements_are_0010_to_00ff_in_odd_groups() {
        // Covers: REQ-CORE-0002
        assert!(Tag::new(0x0009, 0x0010).is_private_creator());
        assert!(Tag::new(0x0009, 0x00FF).is_private_creator());
        assert!(Tag::new(0x0029, 0x0011).is_private_creator());
        assert!(
            !Tag::new(0x0009, 0x0000).is_private_creator(),
            "group length"
        );
        assert!(!Tag::new(0x0009, 0x000F).is_private_creator(), "reserved");
        assert!(
            !Tag::new(0x0009, 0x0100).is_private_creator(),
            "data element"
        );
        assert!(
            !Tag::new(0x0009, 0x1001).is_private_creator(),
            "data element"
        );
        assert!(!Tag::new(0x0008, 0x0010).is_private_creator(), "even group");
    }

    #[test]
    fn private_data_elements_map_to_their_creator_and_offset() {
        // Covers: REQ-CORE-0002
        let creator = |g, e| Tag::new(g, e).private_creator();
        let offset = |g, e| Tag::new(g, e).private_element_offset();
        assert_eq!(creator(0x0009, 0x1001), Some(Tag::new(0x0009, 0x0010)));
        assert_eq!(offset(0x0009, 0x1001), Some(0x01));
        assert_eq!(creator(0x0009, 0x10FF), Some(Tag::new(0x0009, 0x0010)));
        assert_eq!(offset(0x0009, 0x10FF), Some(0xFF));
        assert_eq!(creator(0x0009, 0x1100), Some(Tag::new(0x0009, 0x0011)));
        assert_eq!(creator(0x0009, 0xFF00), Some(Tag::new(0x0009, 0x00FF)));
        assert_eq!(offset(0x0009, 0xFF00), Some(0x00));

        // Not private data elements in a reservable block.
        assert_eq!(creator(0x0009, 0x0000), None, "group length");
        assert_eq!(creator(0x0009, 0x0010), None, "the creator element itself");
        assert_eq!(creator(0x0009, 0x00FF), None, "the creator element itself");
        assert_eq!(creator(0x0009, 0x0001), None, "reserved (gggg,0001-000F)");
        assert_eq!(
            creator(0x0009, 0x0100),
            None,
            "block 01: no creator can reserve it"
        );
        assert_eq!(
            creator(0x0009, 0x0FFF),
            None,
            "block 0F: no creator can reserve it"
        );
        assert_eq!(creator(0x0010, 0x1001), None, "public tag");
        assert_eq!(offset(0x0010, 0x1001), None);
    }

    #[test]
    fn illegal_groups_are_not_private() {
        // Covers: REQ-CORE-0002
        for group in [0x0001, 0x0003, 0x0005, 0x0007, 0xFFFF] {
            for element in [0x0000, 0x0010, 0x00FF, 0x1001, 0x3000, 0xFFFF] {
                let tag = Tag::new(group, element);
                assert!(tag.is_illegal_group(), "{tag}");
                assert!(!tag.is_private(), "{tag}");
                assert!(!tag.is_private_creator(), "{tag}");
                assert_eq!(tag.private_creator(), None, "{tag}");
                assert_eq!(tag.private_element_offset(), None, "{tag}");
            }
        }
    }

    #[test]
    fn neighbours_of_the_illegal_groups_keep_their_class() {
        // Covers: REQ-CORE-0002
        for group in [0x0000, 0x0002, 0x0004, 0x0006, 0x0008, 0xFFFE, 0xFFFC] {
            let tag = Tag::new(group, 0x0010);
            assert!(!tag.is_illegal_group(), "{tag}");
            assert!(!tag.is_private(), "{tag}: even group");
        }
        for group in [0x0009, 0x000B, 0x0029, 0x7FE1, 0xFFFD] {
            assert!(!Tag::new(group, 0x0010).is_illegal_group());
            assert!(Tag::new(group, 0x0010).is_private());
            assert!(Tag::new(group, 0x0010).is_private_creator());
            assert_eq!(
                Tag::new(group, 0x1001).private_creator(),
                Some(Tag::new(group, 0x0010))
            );
        }
    }

    #[test]
    fn ordering_is_by_group_then_element() {
        assert!(Tag::new(0x0008, 0x0018) < Tag::new(0x0010, 0x0010));
        assert!(Tag::new(0x0010, 0x0010) < Tag::new(0x0010, 0x0020));
    }
}
