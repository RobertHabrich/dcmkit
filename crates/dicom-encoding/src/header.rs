use dicom_core::{Tag, Vr};

use crate::error::DecodeError;
use crate::length::uses_long_length_form;
use crate::reader::ByteReader;

/// The 4-byte value used to signal an undefined length (PS3.5 §7.1.3).
const UNDEFINED_LENGTH: u32 = 0xFFFF_FFFF;

/// The length field of a data element or item (PS3.5 §7.1.3).
///
/// A value of `0xFFFFFFFF` in the 4-byte length field means the length is undefined and the value
/// is instead terminated by a delimitation item (sequences, items, encapsulated pixel data).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Length {
    /// An explicit byte count.
    Defined(u32),
    /// Undefined length: the value runs until a delimitation item.
    Undefined,
}

impl Length {
    /// Interprets a raw 4-byte length field, mapping `0xFFFFFFFF` to [`Length::Undefined`].
    #[must_use]
    pub const fn from_raw(raw: u32) -> Self {
        if raw == UNDEFINED_LENGTH {
            Self::Undefined
        } else {
            Self::Defined(raw)
        }
    }

    /// The defined byte count, or `None` for an undefined length.
    #[must_use]
    pub const fn defined(self) -> Option<u32> {
        match self {
            Self::Defined(n) => Some(n),
            Self::Undefined => None,
        }
    }
}

/// The header of a data element: tag, VR, and length, without the value (PS3.5 §7.1).
///
/// The header is what a streaming reader yields before the value bytes, letting the caller decide
/// whether to read or skip the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementHeader {
    /// The element tag.
    pub tag: Tag,
    /// The value representation.
    pub vr: Vr,
    /// The value length.
    pub length: Length,
}

/// Decodes one Explicit VR Little Endian element header from `reader` (PS3.5 §7.1.2), leaving the
/// reader positioned at the first byte of the value.
///
/// Whether `length` fits the remaining input is not checked here; the caller reads or skips the
/// value and gets [`DecodeError::UnexpectedEof`] if it does not.
pub fn decode_element_header(reader: &mut ByteReader<'_>) -> Result<ElementHeader, DecodeError> {
    let group = reader.read_u16()?;
    let element = reader.read_u16()?;
    let tag = Tag::new(group, element);

    let vr_field = reader.read_bytes(2)?;
    let vr_code = [vr_field[0], vr_field[1]];
    let vr = Vr::from_code(vr_code).ok_or(DecodeError::UnknownVr(vr_code))?;

    let length = if uses_long_length_form(vr) {
        let _reserved = reader.read_bytes(2)?;
        Length::from_raw(reader.read_u32()?)
    } else {
        Length::Defined(u32::from(reader.read_u16()?))
    };

    Ok(ElementHeader { tag, vr, length })
}

#[cfg(test)]
mod tests {
    use super::{ElementHeader, Length, decode_element_header};
    use crate::error::DecodeError;
    use crate::reader::ByteReader;
    use dicom_core::{Tag, Vr};

    #[test]
    fn short_form_header_leaves_reader_at_value() {
        // Covers: REQ-ENC-0001, REQ-ENC-0002
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(b"PN");
        buf.extend_from_slice(&4_u16.to_le_bytes());
        buf.extend_from_slice(b"DOE ");

        let mut reader = ByteReader::new(&buf);
        let header = decode_element_header(&mut reader).expect("decodes");
        assert_eq!(
            header,
            ElementHeader {
                tag: Tag::new(0x0010, 0x0010),
                vr: Vr::Pn,
                length: Length::Defined(4),
            }
        );
        assert_eq!(reader.position(), 8);
        assert_eq!(reader.remaining(), 4);
    }

    #[test]
    fn long_form_header_decodes_undefined_length() {
        // Covers: REQ-ENC-0002
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x7FE0_u16.to_le_bytes());
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(b"OB");
        buf.extend_from_slice(&[0x00, 0x00]);
        buf.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());

        let mut reader = ByteReader::new(&buf);
        let header = decode_element_header(&mut reader).expect("decodes");
        assert_eq!(header.vr, Vr::Ob);
        assert_eq!(header.length, Length::Undefined);
        assert!(reader.is_empty());
    }

    #[test]
    fn unknown_vr_is_rejected() {
        // Covers: REQ-ENC-0001
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(b"ZZ");
        buf.extend_from_slice(&0_u16.to_le_bytes());
        let mut reader = ByteReader::new(&buf);
        assert_eq!(
            decode_element_header(&mut reader),
            Err(DecodeError::UnknownVr(*b"ZZ"))
        );
    }

    #[test]
    fn length_from_raw_maps_all_ones_to_undefined() {
        assert_eq!(Length::from_raw(0xFFFF_FFFF), Length::Undefined);
        assert_eq!(Length::from_raw(0xFFFF_FFFE), Length::Defined(0xFFFF_FFFE));
        assert_eq!(Length::Defined(7).defined(), Some(7));
        assert_eq!(Length::Undefined.defined(), None);
    }
}
