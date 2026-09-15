use dicom_core::{Tag, Vr};

use crate::error::{DecodeError, EncodeError};
use crate::header::{Length, decode_element_header};
use crate::length::uses_long_length_form;
use crate::reader::ByteReader;

/// A decoded DICOM data element: a tag, its VR, and the raw value bytes (PS3.5 §7.1).
///
/// The value is kept exactly as encoded; typed interpretation of the bytes is a higher layer's job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataElement {
    /// The element tag.
    pub tag: Tag,
    /// The value representation.
    pub vr: Vr,
    /// The raw value bytes. In a well-formed stream this length is always even.
    pub value: Vec<u8>,
}

impl DataElement {
    /// Creates a data element from its tag, VR, and raw value bytes.
    #[must_use]
    pub fn new(tag: Tag, vr: Vr, value: Vec<u8>) -> Self {
        Self { tag, vr, value }
    }
}

/// Decodes one Explicit VR Little Endian data element from `reader` (PS3.5 §7.1.2).
///
/// Undefined-length values are rejected with [`DecodeError::UndefinedLengthUnsupported`]; the
/// streaming token reader in `dicom-parser` is where sequences and fragments are handled.
pub fn decode_element(reader: &mut ByteReader<'_>) -> Result<DataElement, DecodeError> {
    let header = decode_element_header(reader)?;
    let length = match header.length {
        Length::Defined(n) => usize::try_from(n).map_err(|_| DecodeError::UnexpectedEof)?,
        Length::Undefined => return Err(DecodeError::UndefinedLengthUnsupported),
    };
    let value = reader.read_bytes(length)?.to_vec();
    Ok(DataElement::new(header.tag, header.vr, value))
}

/// Encodes `element` as Explicit VR Little Endian, appending to `out`. Inverse of [`decode_element`].
///
/// Returns [`EncodeError::ValueTooLong`] if the value does not fit the element's length field.
pub fn encode_element(element: &DataElement, out: &mut Vec<u8>) -> Result<(), EncodeError> {
    out.extend_from_slice(&element.tag.group.to_le_bytes());
    out.extend_from_slice(&element.tag.element.to_le_bytes());
    out.extend_from_slice(element.vr.code().as_bytes());

    let len = element.value.len();
    if uses_long_length_form(element.vr) {
        let len = u32::try_from(len).map_err(|_| EncodeError::ValueTooLong {
            vr: element.vr.code(),
            length: len,
        })?;
        out.extend_from_slice(&[0x00, 0x00]); // two reserved bytes
        out.extend_from_slice(&len.to_le_bytes());
    } else {
        let len = u16::try_from(len).map_err(|_| EncodeError::ValueTooLong {
            vr: element.vr.code(),
            length: len,
        })?;
        out.extend_from_slice(&len.to_le_bytes());
    }
    out.extend_from_slice(&element.value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{DataElement, decode_element, encode_element};
    use crate::error::DecodeError;
    use crate::reader::ByteReader;
    use dicom_core::{Tag, Vr};
    use proptest::prelude::*;

    #[test]
    fn short_vr_uses_two_byte_length() {
        // Covers: REQ-ENC-0002
        let element = DataElement::new(Tag::new(0x0010, 0x0010), Vr::Pn, b"DOE^JOHN ".to_vec());
        let mut buf = Vec::new();
        encode_element(&element, &mut buf).expect("encodes");
        assert_eq!(&buf[4..6], b"PN");
        let len = usize::from(u16::from_le_bytes([buf[6], buf[7]]));
        assert_eq!(len, element.value.len());
        assert_eq!(buf.len(), 8 + element.value.len());
    }

    #[test]
    fn long_vr_uses_reserved_plus_four_byte_length() {
        // Covers: REQ-ENC-0002
        let element = DataElement::new(Tag::new(0x7FE0, 0x0010), Vr::Ob, vec![0xAB; 6]);
        let mut buf = Vec::new();
        encode_element(&element, &mut buf).expect("encodes");
        assert_eq!(&buf[4..6], b"OB");
        assert_eq!(&buf[6..8], &[0x00, 0x00], "reserved bytes");
        let len = usize::try_from(u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]])).unwrap();
        assert_eq!(len, element.value.len());
        assert_eq!(buf.len(), 12 + element.value.len());
    }

    #[test]
    fn undefined_length_is_rejected() {
        // Covers: REQ-ENC-0001
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x7FE0_u16.to_le_bytes());
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(b"OB");
        buf.extend_from_slice(&[0x00, 0x00]);
        buf.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());
        let mut reader = ByteReader::new(&buf);
        assert_eq!(
            decode_element(&mut reader),
            Err(DecodeError::UndefinedLengthUnsupported)
        );
    }

    #[test]
    fn truncated_input_is_rejected() {
        // Covers: REQ-ENC-0001
        let buf = [0x10, 0x00]; // half a tag
        let mut reader = ByteReader::new(&buf);
        assert_eq!(decode_element(&mut reader), Err(DecodeError::UnexpectedEof));
    }

    proptest! {
        #[test]
        fn encode_decode_round_trip(
            // Covers: REQ-ENC-0001
            group in any::<u16>(),
            elem in any::<u16>(),
            long_form in any::<bool>(),
            value in proptest::collection::vec(any::<u8>(), 0..128),
        ) {
            // Even-length values, as required by a well-formed stream.
            let mut value = value;
            if value.len() % 2 == 1 {
                value.push(0);
            }
            let vr = if long_form { Vr::Ob } else { Vr::Us };
            let original = DataElement::new(Tag::new(group, elem), vr, value);

            let mut buf = Vec::new();
            encode_element(&original, &mut buf).expect("encodes");

            let mut reader = ByteReader::new(&buf);
            let decoded = decode_element(&mut reader).expect("decodes");
            prop_assert_eq!(decoded, original);
            prop_assert!(reader.is_empty());
        }
    }
}
