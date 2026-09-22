use dicom_core::{Tag, Vr};
use dicom_dictionary::tags::{ITEM, ITEM_DELIMITATION_ITEM, SEQUENCE_DELIMITATION_ITEM};

use crate::error::DecodeError;
use crate::implicit_vr::implicit_vr;
use crate::length::uses_long_length_form;
use crate::reader::ByteReader;
use crate::transfer_syntax::TransferSyntax;

/// The 4-byte value used to signal an undefined length (PS3.5 §7.1.3).
pub(crate) const UNDEFINED_LENGTH: u32 = 0xFFFF_FFFF;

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

/// A decoded header: either a data element's, or one of the item and delimitation tags that
/// structure sequences and encapsulated pixel data (PS3.5 §7.5, Table 7.5-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Header {
    /// A data element's tag, VR, and length; its value follows.
    Element(ElementHeader),
    /// An Item (FFFE,E000) with the length of its content, or undefined length terminated by an
    /// Item Delimitation Item.
    Item(Length),
    /// An Item Delimitation Item (FFFE,E00D), closing an undefined-length item.
    ItemDelimiter,
    /// A Sequence Delimitation Item (FFFE,E0DD), closing an undefined-length sequence or
    /// encapsulated pixel data.
    SequenceDelimiter,
}

/// Decodes one header from `reader` in the given `transfer_syntax`: a data element's, or an item
/// or delimitation tag's.
///
/// The item and delimitation tags are always encoded as tag plus 4-byte length with no VR field,
/// whatever the transfer syntax (PS3.5 §7.5, Table 7.5-3), in the transfer syntax's byte order;
/// a delimitation item whose length is not zero is rejected with
/// [`DecodeError::DelimiterWithLength`]. Everything else is a data element header, decoded as by
/// [`decode_element_header`].
pub fn decode_header(
    reader: &mut ByteReader<'_>,
    transfer_syntax: TransferSyntax,
) -> Result<Header, DecodeError> {
    let order = transfer_syntax.byte_order();
    let group = reader.read_u16_with(order)?;
    let element = reader.read_u16_with(order)?;
    let tag = Tag::new(group, element);

    match tag {
        ITEM => Ok(Header::Item(Length::from_raw(reader.read_u32_with(order)?))),
        ITEM_DELIMITATION_ITEM | SEQUENCE_DELIMITATION_ITEM => {
            let length = reader.read_u32_with(order)?;
            if length != 0 {
                return Err(DecodeError::DelimiterWithLength { tag, length });
            }
            Ok(if tag == ITEM_DELIMITATION_ITEM {
                Header::ItemDelimiter
            } else {
                Header::SequenceDelimiter
            })
        }
        _ => decode_element_header_after_tag(reader, transfer_syntax, tag).map(Header::Element),
    }
}

/// Decodes one element header from `reader` in the given `transfer_syntax`, leaving the reader
/// positioned at the first byte of the value.
///
/// With an explicit-VR transfer syntax the header is tag, VR, and a 2- or 4-byte length depending
/// on the VR (PS3.5 §7.1.2). With an implicit-VR transfer syntax it is tag and a 4-byte length,
/// and the VR is resolved with [`implicit_vr`] (PS3.5 §7.1.3). Tag and length are read in the
/// transfer syntax's byte order (PS3.5 §7.3). Item and delimitation tags are not recognized here;
/// use [`decode_header`] for a stream that may contain sequences.
///
/// Whether `length` fits the remaining input is not checked here; the caller reads or skips the
/// value and gets [`DecodeError::UnexpectedEof`] if it does not.
pub fn decode_element_header(
    reader: &mut ByteReader<'_>,
    transfer_syntax: TransferSyntax,
) -> Result<ElementHeader, DecodeError> {
    let order = transfer_syntax.byte_order();
    let group = reader.read_u16_with(order)?;
    let element = reader.read_u16_with(order)?;
    decode_element_header_after_tag(reader, transfer_syntax, Tag::new(group, element))
}

/// The VR and length part of [`decode_element_header`], once `tag` has been read.
fn decode_element_header_after_tag(
    reader: &mut ByteReader<'_>,
    transfer_syntax: TransferSyntax,
    tag: Tag,
) -> Result<ElementHeader, DecodeError> {
    let order = transfer_syntax.byte_order();
    if !transfer_syntax.is_explicit_vr() {
        let length = Length::from_raw(reader.read_u32_with(order)?);
        return Ok(ElementHeader {
            tag,
            vr: implicit_vr(tag),
            length,
        });
    }

    let vr_field = reader.read_bytes(2)?;
    let vr_code = [vr_field[0], vr_field[1]];
    let vr = Vr::from_code(vr_code).ok_or(DecodeError::UnknownVr(vr_code))?;

    let length = if uses_long_length_form(vr) {
        let _reserved = reader.read_bytes(2)?;
        Length::from_raw(reader.read_u32_with(order)?)
    } else {
        Length::Defined(u32::from(reader.read_u16_with(order)?))
    };

    Ok(ElementHeader { tag, vr, length })
}

#[cfg(test)]
mod tests {
    use super::{ElementHeader, Header, Length, decode_element_header, decode_header};
    use crate::byte_order::ByteOrder;
    use crate::error::DecodeError;
    use crate::reader::ByteReader;
    use crate::transfer_syntax::TransferSyntax;
    use dicom_core::{Tag, Vr};
    use dicom_dictionary::tags;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
    const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;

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
        let header = decode_element_header(&mut reader, EXPLICIT).expect("decodes");
        assert_eq!(
            header,
            ElementHeader {
                tag: tags::PATIENT_NAME,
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
        let header = decode_element_header(&mut reader, EXPLICIT).expect("decodes");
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
            decode_element_header(&mut reader, EXPLICIT),
            Err(DecodeError::UnknownVr(*b"ZZ"))
        );
    }

    #[test]
    fn big_endian_header_swaps_tag_and_both_length_forms() {
        // Covers: REQ-ENC-0005
        // (0028,0010) US, length 2 — short form, big endian.
        let short = [0x00, 0x28, 0x00, 0x10, b'U', b'S', 0x00, 0x02];
        let mut reader = ByteReader::new(&short);
        assert_eq!(
            decode_element_header(&mut reader, BIG_ENDIAN),
            Ok(ElementHeader {
                tag: tags::ROWS,
                vr: Vr::Us,
                length: Length::Defined(2),
            })
        );
        // (7FE0,0010) OW, reserved, length 0x00010000 — long form, big endian.
        let long = [
            0x7F, 0xE0, 0x00, 0x10, b'O', b'W', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
        ];
        let mut reader = ByteReader::new(&long);
        assert_eq!(
            decode_element_header(&mut reader, BIG_ENDIAN),
            Ok(ElementHeader {
                tag: tags::PIXEL_DATA,
                vr: Vr::Ow,
                length: Length::Defined(0x0001_0000),
            })
        );
        // The same bytes read as little endian are a different tag: the order matters.
        let mut reader = ByteReader::new(&short);
        assert_eq!(
            decode_element_header(&mut reader, EXPLICIT).map(|h| h.tag),
            Ok(Tag::new(0x2800, 0x1000))
        );
    }

    #[test]
    fn implicit_vr_header_is_tag_and_four_byte_length() {
        // Covers: REQ-ENC-0004
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(&0x0010_u16.to_le_bytes());
        buf.extend_from_slice(&4_u32.to_le_bytes());
        buf.extend_from_slice(b"DOE ");

        let mut reader = ByteReader::new(&buf);
        let header = decode_element_header(&mut reader, IMPLICIT).expect("decodes");
        assert_eq!(
            header,
            ElementHeader {
                tag: tags::PATIENT_NAME,
                vr: Vr::Pn,
                length: Length::Defined(4),
            }
        );
        assert_eq!(reader.position(), 8);
        assert_eq!(reader.remaining(), 4);
    }

    #[test]
    fn implicit_vr_header_decodes_undefined_length() {
        // Covers: REQ-ENC-0004
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0008_u16.to_le_bytes());
        buf.extend_from_slice(&0x1140_u16.to_le_bytes());
        buf.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());

        let mut reader = ByteReader::new(&buf);
        let header = decode_element_header(&mut reader, IMPLICIT).expect("decodes");
        assert_eq!(header.vr, Vr::Sq, "Referenced Image Sequence");
        assert_eq!(header.length, Length::Undefined);
        assert!(reader.is_empty());
    }

    #[test]
    fn implicit_vr_header_never_reads_a_vr_field() {
        // Covers: REQ-ENC-0004
        // Bytes that would be an invalid VR code under Explicit VR are just a length here.
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0009_u16.to_le_bytes());
        buf.extend_from_slice(&0x1001_u16.to_le_bytes());
        buf.extend_from_slice(b"ZZ\0\0");

        let mut reader = ByteReader::new(&buf);
        let header = decode_element_header(&mut reader, IMPLICIT).expect("decodes");
        assert_eq!(header.vr, Vr::Un, "unknown private tag");
        assert_eq!(
            header.length,
            Length::Defined(u32::from_le_bytes(*b"ZZ\0\0"))
        );
    }

    #[test]
    fn implicit_vr_header_truncated_in_length_is_eof() {
        // Covers: REQ-ENC-0004
        let buf = [0x10, 0x00, 0x10, 0x00, 0x04, 0x00]; // tag + half a length
        let mut reader = ByteReader::new(&buf);
        assert_eq!(
            decode_element_header(&mut reader, IMPLICIT),
            Err(DecodeError::UnexpectedEof)
        );
    }

    /// Tag plus 4-byte length, as items and delimiters are encoded in every transfer syntax, in
    /// the byte order of `ts`.
    fn tag_and_length_in(ts: TransferSyntax, group: u16, element: u16, length: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        match ts.byte_order() {
            ByteOrder::LittleEndian => {
                buf.extend_from_slice(&group.to_le_bytes());
                buf.extend_from_slice(&element.to_le_bytes());
                buf.extend_from_slice(&length.to_le_bytes());
            }
            ByteOrder::BigEndian => {
                buf.extend_from_slice(&group.to_be_bytes());
                buf.extend_from_slice(&element.to_be_bytes());
                buf.extend_from_slice(&length.to_be_bytes());
            }
        }
        buf
    }

    fn tag_and_length(group: u16, element: u16, length: u32) -> Vec<u8> {
        tag_and_length_in(EXPLICIT, group, element, length)
    }

    /// Decodes the one header in `bytes`, checking that a successful decode consumes all of it.
    fn header_of(bytes: &[u8], ts: TransferSyntax) -> Result<Header, DecodeError> {
        let mut reader = ByteReader::new(bytes);
        let header = decode_header(&mut reader, ts);
        if header.is_ok() {
            assert!(reader.is_empty(), "header did not consume the whole input");
        }
        header
    }

    #[test]
    fn item_and_delimiter_headers_have_no_vr_field_in_any_transfer_syntax() {
        // Covers: REQ-ENC-0005, REQ-ENC-0006, REQ-ENC-0007
        for ts in [EXPLICIT, IMPLICIT, BIG_ENDIAN] {
            assert_eq!(
                header_of(&tag_and_length_in(ts, 0xFFFE, 0xE000, 24), ts),
                Ok(Header::Item(Length::Defined(24)))
            );
            assert_eq!(
                header_of(&tag_and_length_in(ts, 0xFFFE, 0xE000, 0xFFFF_FFFF), ts),
                Ok(Header::Item(Length::Undefined))
            );
            assert_eq!(
                header_of(&tag_and_length_in(ts, 0xFFFE, 0xE00D, 0), ts),
                Ok(Header::ItemDelimiter)
            );
            assert_eq!(
                header_of(&tag_and_length_in(ts, 0xFFFE, 0xE0DD, 0), ts),
                Ok(Header::SequenceDelimiter)
            );
        }
        // Big-endian item bytes are FF FE E0 00: the tag is in the transfer syntax's order too.
        assert_eq!(
            tag_and_length_in(BIG_ENDIAN, 0xFFFE, 0xE000, 24),
            [0xFF, 0xFE, 0xE0, 0x00, 0x00, 0x00, 0x00, 0x18]
        );
    }

    #[test]
    fn delimiter_with_nonzero_length_is_rejected() {
        // Covers: REQ-ENC-0006
        assert_eq!(
            header_of(&tag_and_length(0xFFFE, 0xE0DD, 8), EXPLICIT),
            Err(DecodeError::DelimiterWithLength {
                tag: tags::SEQUENCE_DELIMITATION_ITEM,
                length: 8,
            })
        );
        assert!(matches!(
            header_of(&tag_and_length(0xFFFE, 0xE00D, 0xFFFF_FFFF), IMPLICIT),
            Err(DecodeError::DelimiterWithLength { .. })
        ));
    }

    #[test]
    fn decode_header_yields_element_headers_for_ordinary_tags() {
        // Covers: REQ-ENC-0007
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x0008_u16.to_le_bytes());
        buf.extend_from_slice(&0x1140_u16.to_le_bytes());
        buf.extend_from_slice(b"SQ");
        buf.extend_from_slice(&[0x00, 0x00]);
        buf.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());
        assert_eq!(
            header_of(&buf, EXPLICIT),
            Ok(Header::Element(ElementHeader {
                tag: tags::REFERENCED_IMAGE_SEQUENCE,
                vr: Vr::Sq,
                length: Length::Undefined,
            }))
        );
        // Truncated inside an item length: EOF, not a partial header.
        let item = tag_and_length(0xFFFE, 0xE000, 0);
        assert_eq!(
            header_of(&item[..6], EXPLICIT),
            Err(DecodeError::UnexpectedEof)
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
