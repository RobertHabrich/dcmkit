use core::fmt;

/// A DICOM data-element tag: an ordered pair of 16-bit `(group, element)` numbers that uniquely
/// identifies an attribute (PS3.5 §7.1).
///
/// # Examples
/// ```
/// use dicom_core::Tag;
///
/// let patient_name = Tag::new(0x0010, 0x0010);
/// assert_eq!(patient_name.to_string(), "(0010,0010)");
/// assert!(!patient_name.is_private());
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

    /// Returns `true` if this is a private tag, i.e. its group number is odd (PS3.5 §7.8).
    #[must_use]
    pub const fn is_private(self) -> bool {
        self.group & 1 == 1
    }

    /// Returns `true` if this is a group-length tag, i.e. its element number is `0000`.
    #[must_use]
    pub const fn is_group_length(self) -> bool {
        self.element == 0x0000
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
        assert!(Tag::new(0x0009, 0x0010).is_private());
        assert!(!Tag::new(0x0008, 0x0018).is_private());
        assert!(Tag::new(0x0008, 0x0000).is_group_length());
        assert!(!Tag::new(0x0008, 0x0018).is_group_length());
    }

    #[test]
    fn ordering_is_by_group_then_element() {
        assert!(Tag::new(0x0008, 0x0018) < Tag::new(0x0010, 0x0010));
        assert!(Tag::new(0x0010, 0x0010) < Tag::new(0x0010, 0x0020));
    }
}
