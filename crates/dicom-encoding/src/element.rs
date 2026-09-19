use dicom_core::{Tag, Vr};

use crate::error::{DecodeError, EncodeError};
use crate::header::{Length, decode_element_header};
use crate::length::uses_long_length_form;
use crate::reader::ByteReader;
use crate::transfer_syntax::TransferSyntax;

/// A data element as it appears on the wire: a tag, its VR, and the raw value bytes (PS3.5 §7.1).
///
/// The value is kept exactly as encoded; sequences are not descended into and typed interpretation
/// of the bytes is a higher layer's job (`dicom-object` builds its `DataElement` from this).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawElement {
    /// The element tag.
    pub tag: Tag,
    /// The value representation.
    pub vr: Vr,
    /// The raw value bytes. In a well-formed stream this length is always even.
    pub value: Vec<u8>,
}

impl RawElement {
    /// Creates a data element from its tag, VR, and raw value bytes.
    #[must_use]
    pub fn new(tag: Tag, vr: Vr, value: Vec<u8>) -> Self {
        Self { tag, vr, value }
    }
}

/// Decodes one data element from `reader` in the given `transfer_syntax` (PS3.5 §7.1.2, §7.1.3).
///
/// Undefined-length values are rejected with [`DecodeError::UndefinedLengthUnsupported`]; the
/// streaming token reader in `dicom-parser` is where sequences and fragments are handled.
pub fn decode_element(
    reader: &mut ByteReader<'_>,
    transfer_syntax: TransferSyntax,
) -> Result<RawElement, DecodeError> {
    let header = decode_element_header(reader, transfer_syntax)?;
    let length = match header.length {
        Length::Defined(n) => usize::try_from(n).map_err(|_| DecodeError::UnexpectedEof)?,
        Length::Undefined => return Err(DecodeError::UndefinedLengthUnsupported),
    };
    let value = reader.read_bytes(length)?.to_vec();
    Ok(RawElement::new(header.tag, header.vr, value))
}

/// Encodes `element` as Explicit VR Little Endian, appending to `out`. Inverse of [`decode_element`]
/// with [`TransferSyntax::ExplicitVrLittleEndian`].
///
/// Returns [`EncodeError::ValueTooLong`] if the value does not fit the element's length field.
pub fn encode_element(element: &RawElement, out: &mut Vec<u8>) -> Result<(), EncodeError> {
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
    use super::{RawElement, decode_element, encode_element};
    use crate::error::DecodeError;
    use crate::reader::ByteReader;
    use crate::transfer_syntax::TransferSyntax;
    use dicom_core::{Tag, Vr};
    use dicom_dictionary::tags;
    use proptest::prelude::*;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;

    /// Hand-encodes `(tag, value)` as Implicit VR Little Endian: tag, 4-byte length, value.
    fn encode_implicit(tag: Tag, value: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(&tag.group.to_le_bytes());
        out.extend_from_slice(&tag.element.to_le_bytes());
        out.extend_from_slice(&u32::try_from(value.len()).expect("fits").to_le_bytes());
        out.extend_from_slice(value);
    }

    #[test]
    fn short_vr_uses_two_byte_length() {
        // Covers: REQ-ENC-0002
        let element = RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN ".to_vec());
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
        let element = RawElement::new(tags::PIXEL_DATA, Vr::Ob, vec![0xAB; 6]);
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
            decode_element(&mut reader, EXPLICIT),
            Err(DecodeError::UndefinedLengthUnsupported)
        );
    }

    #[test]
    fn truncated_input_is_rejected() {
        // Covers: REQ-ENC-0001
        let buf = [0x10, 0x00]; // half a tag
        let mut reader = ByteReader::new(&buf);
        assert_eq!(
            decode_element(&mut reader, EXPLICIT),
            Err(DecodeError::UnexpectedEof)
        );
    }

    #[test]
    fn implicit_vr_fixture_decodes_with_dictionary_vrs() {
        // Covers: REQ-ENC-0004
        let mut buf = Vec::new();
        encode_implicit(tags::SOP_CLASS_UID, b"1.2.3\0", &mut buf); // SOP Class UID
        encode_implicit(tags::PATIENT_NAME, b"DOE^JOHN", &mut buf); // Patient's Name
        encode_implicit(tags::ROWS, &512_u16.to_le_bytes(), &mut buf); // Rows
        encode_implicit(
            tags::SMALLEST_IMAGE_PIXEL_VALUE,
            &0_u16.to_le_bytes(),
            &mut buf,
        ); // US or SS
        encode_implicit(tags::PIXEL_DATA, &[0xAB; 8], &mut buf); // Pixel Data

        let mut reader = ByteReader::new(&buf);
        let mut decoded = Vec::new();
        while !reader.is_empty() {
            decoded.push(decode_element(&mut reader, IMPLICIT).expect("decodes"));
        }
        assert_eq!(
            decoded,
            [
                RawElement::new(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0".to_vec()),
                RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
                RawElement::new(tags::ROWS, Vr::Us, vec![0x00, 0x02]),
                RawElement::new(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Us, vec![0x00, 0x00]),
                RawElement::new(tags::PIXEL_DATA, Vr::Ow, vec![0xAB; 8]),
            ]
        );
    }

    #[test]
    fn implicit_vr_private_tags_decode_as_creator_and_un() {
        // Covers: REQ-ENC-0004
        let mut buf = Vec::new();
        encode_implicit(Tag::new(0x0009, 0x0010), b"ACME 1.0", &mut buf);
        encode_implicit(
            Tag::new(0x0009, 0x1001),
            &[0x01, 0x02, 0x03, 0x04],
            &mut buf,
        );

        let mut reader = ByteReader::new(&buf);
        let creator = decode_element(&mut reader, IMPLICIT).expect("decodes");
        assert_eq!(creator.vr, Vr::Lo);
        assert_eq!(creator.value, b"ACME 1.0");
        let private = decode_element(&mut reader, IMPLICIT).expect("decodes");
        assert_eq!(private.vr, Vr::Un);
        assert_eq!(private.value, [0x01, 0x02, 0x03, 0x04]);
        assert!(reader.is_empty());
    }

    #[test]
    fn implicit_vr_long_value_uses_the_full_four_byte_length() {
        // Covers: REQ-ENC-0004
        // Under Explicit VR a PN value is capped at 65535 bytes; Implicit VR always has 32 bits.
        let value = vec![b'A'; 0x1_0000];
        let mut buf = Vec::new();
        encode_implicit(tags::PATIENT_NAME, &value, &mut buf);
        let mut reader = ByteReader::new(&buf);
        let decoded = decode_element(&mut reader, IMPLICIT).expect("decodes");
        assert_eq!(decoded.vr, Vr::Pn);
        assert_eq!(decoded.value, value);
    }

    #[test]
    fn implicit_vr_truncated_value_is_rejected() {
        // Covers: REQ-ENC-0004
        let mut buf = Vec::new();
        encode_implicit(tags::PATIENT_NAME, b"DOE^JOHN", &mut buf);
        buf.truncate(buf.len() - 1);
        let mut reader = ByteReader::new(&buf);
        assert_eq!(
            decode_element(&mut reader, IMPLICIT),
            Err(DecodeError::UnexpectedEof)
        );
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
            let original = RawElement::new(Tag::new(group, elem), vr, value);

            let mut buf = Vec::new();
            encode_element(&original, &mut buf).expect("encodes");

            let mut reader = ByteReader::new(&buf);
            let decoded = decode_element(&mut reader, EXPLICIT).expect("decodes");
            prop_assert_eq!(decoded, original);
            prop_assert!(reader.is_empty());
        }
    }
}
