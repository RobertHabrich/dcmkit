use crate::core::{Tag, Vr};
use crate::dictionary::tags::{ITEM, ITEM_DELIMITATION_ITEM, SEQUENCE_DELIMITATION_ITEM};

use crate::encoding::byte_order::ByteOrder;
use crate::encoding::error::{DecodeError, EncodeError};
use crate::encoding::implicit_vr::implicit_vr;
use crate::encoding::length::uses_long_length_form;
use crate::encoding::reader::ByteReader;
use crate::encoding::transfer_syntax::TransferSyntax;

/// The 4-byte value used to signal an undefined length (PS3.5 §7.1.3).
pub(in crate::encoding) const UNDEFINED_LENGTH: u32 = 0xFFFF_FFFF;

/// The length field of a data element or item (PS3.5 §7.1.3).
///
/// A value of `0xFFFFFFFF` in the 4-byte length field means the length is undefined and the value
/// is instead terminated by a delimitation item (sequences, items, encapsulated pixel data).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a length is explicit or undefined (PS3.5 §7.1.1)"
)]
pub enum Length {
    /// An explicit byte count.
    Defined(u32),
    /// Undefined length: the value runs until a delimitation item.
    Undefined,
}

impl Length {
    /// Interprets a raw 4-byte length field, mapping `0xFFFFFFFF` to [`Length::Undefined`].
    #[must_use]
    pub(in crate::encoding) const fn from_raw(raw: u32) -> Self {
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
#[non_exhaustive]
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
pub(crate) enum Header {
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
pub(crate) fn decode_header(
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
pub(crate) fn decode_element_header(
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

/// Encodes `header` in `transfer_syntax`, appending to `out`. Inverse of [`decode_header`].
///
/// The item and delimitation tags are written as tag plus 4-byte length with no VR field,
/// whatever the transfer syntax (PS3.5 §7.5, Table 7.5-3), and a delimitation item's length is
/// always zero. Everything else is a data element header, written as by
/// [`encode_element_header`]. Tag and length are written in the transfer syntax's byte order
/// (PS3.5 §7.3). No value follows: the caller writes an element's value bytes, an item's nested
/// data set, or nothing.
///
/// # Errors
/// Whatever [`encode_element_header`] rejects for a data element header, and
/// [`EncodeError::ValueTooLong`] for an item whose length a reader would take for undefined.
pub(crate) fn encode_header(
    header: &Header,
    transfer_syntax: TransferSyntax,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let (tag, length) = match header {
        Header::Element(element) => return encode_element_header(element, transfer_syntax, out),
        Header::Item(length) => (ITEM, *length),
        Header::ItemDelimiter => (ITEM_DELIMITATION_ITEM, Length::Defined(0)),
        Header::SequenceDelimiter => (SEQUENCE_DELIMITATION_ITEM, Length::Defined(0)),
    };
    // Items and delimiters have no VR, so no VR-dependent length limit applies; SQ names the
    // 4-byte field they share with a sequence element.
    let length = length_field(Vr::Sq, length)?;
    let order = transfer_syntax.byte_order();
    put_tag(tag, order, out);
    put_u32(length, order, out);
    Ok(())
}

/// Encodes one data element header in `transfer_syntax`, appending to `out`. Inverse of
/// [`decode_element_header`]; the value bytes are the caller's to write.
///
/// With an explicit-VR transfer syntax the header is tag, VR, and a 2- or 4-byte length depending
/// on the VR (PS3.5 §7.1.2); with Implicit VR Little Endian it is tag and a 4-byte length, the VR
/// going unwritten because a reader resolves it from the data dictionary (PS3.5 §7.1.3). Tag and
/// length are written in the transfer syntax's byte order (PS3.5 §7.3).
///
/// # Errors
/// - [`EncodeError::ValueTooLong`] if the length does not fit the field the VR uses: more than
///   65534 bytes under a short-form VR, or the value `0xFFFFFFFF`, which a reader would take for
///   an undefined length.
/// - [`EncodeError::UndefinedLengthUnsupported`] for [`Length::Undefined`] under an explicit-VR
///   transfer syntax with a short-form VR, which has no field wide enough to express it. The VRs
///   that may carry an undefined length — SQ, UN and the OB of encapsulated Pixel Data (PS3.5
///   §7.5, §6.2.2, Annex A.4) — all use the long form.
pub(crate) fn encode_element_header(
    header: &ElementHeader,
    transfer_syntax: TransferSyntax,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let order = transfer_syntax.byte_order();
    put_tag(header.tag, order, out);

    if !transfer_syntax.is_explicit_vr() {
        put_u32(length_field(header.vr, header.length)?, order, out);
        return Ok(());
    }

    out.extend_from_slice(header.vr.code().as_bytes());
    if uses_long_length_form(header.vr) {
        out.extend_from_slice(&[0x00, 0x00]); // two reserved bytes
        put_u32(length_field(header.vr, header.length)?, order, out);
    } else {
        let length = match header.length {
            Length::Defined(n) => n,
            Length::Undefined => {
                return Err(EncodeError::UndefinedLengthUnsupported {
                    vr: header.vr.code(),
                });
            }
        };
        let length = u16::try_from(length).map_err(|_| EncodeError::ValueTooLong {
            vr: header.vr.code(),
            length: length as usize,
        })?;
        out.extend_from_slice(&match order {
            ByteOrder::LittleEndian => length.to_le_bytes(),
            ByteOrder::BigEndian => length.to_be_bytes(),
        });
    }
    Ok(())
}

/// Appends `tag`, group then element, each in byte order `order` (PS3.5 §7.3).
fn put_tag(tag: Tag, order: ByteOrder, out: &mut Vec<u8>) {
    let bytes = |word: u16| match order {
        ByteOrder::LittleEndian => word.to_le_bytes(),
        ByteOrder::BigEndian => word.to_be_bytes(),
    };
    out.extend_from_slice(&bytes(tag.group));
    out.extend_from_slice(&bytes(tag.element));
}

/// Appends the 4-byte length field `length` in byte order `order` (PS3.5 §7.3).
fn put_u32(length: u32, order: ByteOrder, out: &mut Vec<u8>) {
    out.extend_from_slice(&match order {
        ByteOrder::LittleEndian => length.to_le_bytes(),
        ByteOrder::BigEndian => length.to_be_bytes(),
    });
}

/// The 4-byte length field for `length`, rejecting a defined length a reader would take for the
/// undefined-length marker (PS3.5 §7.1.3).
fn length_field(vr: Vr, length: Length) -> Result<u32, EncodeError> {
    match length {
        Length::Undefined => Ok(UNDEFINED_LENGTH),
        Length::Defined(UNDEFINED_LENGTH) => Err(EncodeError::ValueTooLong {
            vr: vr.code(),
            length: UNDEFINED_LENGTH as usize,
        }),
        Length::Defined(n) => Ok(n),
    }
}

#[cfg(test)]
mod tests {
    use super::implicit_vr;
    use super::{
        ElementHeader, Header, Length, decode_element_header, decode_header, encode_element_header,
        encode_header,
    };
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags;
    use crate::encoding::byte_order::ByteOrder;
    use crate::encoding::error::{DecodeError, EncodeError};
    use crate::encoding::length::uses_long_length_form;
    use crate::encoding::reader::ByteReader;
    use crate::encoding::transfer_syntax::TransferSyntax;
    use proptest::prelude::*;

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

    /// Explicit-VR headers of (0072,0082) SV and (0072,0083) UV with a value length of 16, as
    /// PS3.5 §7.1.2 lays them out (Table 7.1-1): tag, VR, the reserved 0000H, a 32-bit length —
    /// in little and in big endian (PS3.5 §7.3).
    #[rustfmt::skip]
    const SV_UV_LONG_FORM: [(TransferSyntax, Tag, Vr, [u8; 12]); 4] = [
        (EXPLICIT, tags::SELECTOR_SV_VALUE, Vr::Sv,
            [0x72, 0x00, 0x82, 0x00, b'S', b'V', 0x00, 0x00, 0x10, 0x00, 0x00, 0x00]),
        (EXPLICIT, tags::SELECTOR_UV_VALUE, Vr::Uv,
            [0x72, 0x00, 0x83, 0x00, b'U', b'V', 0x00, 0x00, 0x10, 0x00, 0x00, 0x00]),
        (BIG_ENDIAN, tags::SELECTOR_SV_VALUE, Vr::Sv,
            [0x00, 0x72, 0x00, 0x82, b'S', b'V', 0x00, 0x00, 0x00, 0x00, 0x00, 0x10]),
        (BIG_ENDIAN, tags::SELECTOR_UV_VALUE, Vr::Uv,
            [0x00, 0x72, 0x00, 0x83, b'U', b'V', 0x00, 0x00, 0x00, 0x00, 0x00, 0x10]),
    ];

    #[test]
    fn sv_and_uv_headers_decode_with_the_32_bit_length() {
        // Covers: REQ-ENC-0002, REQ-ENC-0005
        for (ts, tag, vr, bytes) in SV_UV_LONG_FORM {
            let mut reader = ByteReader::new(&bytes);
            assert_eq!(
                decode_element_header(&mut reader, ts),
                Ok(ElementHeader {
                    tag,
                    vr,
                    length: Length::Defined(16),
                }),
                "{} in {ts:?}",
                vr.code()
            );
            assert_eq!(reader.position(), 12, "{} in {ts:?}", vr.code());
        }
    }

    #[test]
    fn sv_and_uv_headers_encode_with_reserved_bytes_and_32_bit_length() {
        // Covers: REQ-ENC-0002, REQ-ENC-0016
        for (ts, tag, vr, expected) in SV_UV_LONG_FORM {
            let mut out = Vec::new();
            encode_element_header(
                &ElementHeader {
                    tag,
                    vr,
                    length: Length::Defined(16),
                },
                ts,
                &mut out,
            )
            .expect("encodes");
            assert_eq!(out, expected, "{} in {ts:?}", vr.code());
        }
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

    /// Encodes `header`, then decodes what was written, which must consume it all.
    fn header_round_trip(header: Header, ts: TransferSyntax) -> Result<Header, EncodeError> {
        let mut buf = Vec::new();
        encode_header(&header, ts, &mut buf)?;
        let mut reader = ByteReader::new(&buf);
        let decoded = decode_header(&mut reader, ts).expect("decodes what was encoded");
        assert!(
            reader.is_empty(),
            "the header did not consume its own bytes"
        );
        Ok(decoded)
    }

    #[test]
    fn item_and_delimiter_headers_encode_without_a_vr_field() {
        // Covers: REQ-ENC-0013
        for ts in [EXPLICIT, IMPLICIT] {
            let mut buf = Vec::new();
            encode_header(&Header::Item(Length::Defined(24)), ts, &mut buf).expect("encodes");
            assert_eq!(buf, [0xFE, 0xFF, 0x00, 0xE0, 24, 0, 0, 0]);

            let mut buf = Vec::new();
            encode_header(&Header::Item(Length::Undefined), ts, &mut buf).expect("encodes");
            assert_eq!(buf, [0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF]);

            let mut buf = Vec::new();
            encode_header(&Header::ItemDelimiter, ts, &mut buf).expect("encodes");
            assert_eq!(buf, [0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0]);

            let mut buf = Vec::new();
            encode_header(&Header::SequenceDelimiter, ts, &mut buf).expect("encodes");
            assert_eq!(buf, [0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
        }
    }

    #[test]
    fn delimiters_are_the_same_bytes_in_either_transfer_syntax() {
        // Covers: REQ-ENC-0013
        // Table 7.5-3: item and delimitation tags carry no VR in any transfer syntax.
        for header in [
            Header::Item(Length::Defined(8)),
            Header::ItemDelimiter,
            Header::SequenceDelimiter,
        ] {
            let mut explicit = Vec::new();
            let mut implicit = Vec::new();
            encode_header(&header, EXPLICIT, &mut explicit).expect("encodes");
            encode_header(&header, IMPLICIT, &mut implicit).expect("encodes");
            assert_eq!(explicit, implicit);
            assert_eq!(header_round_trip(header, EXPLICIT), Ok(header));
        }
    }

    #[test]
    fn undefined_length_encodes_for_the_vrs_that_may_carry_one() {
        // Covers: REQ-ENC-0013
        // SQ, UN and the OB of encapsulated Pixel Data all use the long length form.
        for vr in [Vr::Sq, Vr::Un, Vr::Ob] {
            let header = Header::Element(ElementHeader {
                tag: tags::REFERENCED_IMAGE_SEQUENCE,
                vr,
                length: Length::Undefined,
            });
            assert_eq!(
                header_round_trip(header, EXPLICIT),
                Ok(header),
                "{}",
                vr.code()
            );
        }
    }

    #[test]
    fn undefined_length_is_rejected_for_a_short_form_vr() {
        // Covers: REQ-ENC-0013
        // A 2-byte length field has no room for the undefined-length marker.
        let header = ElementHeader {
            tag: tags::PATIENT_NAME,
            vr: Vr::Pn,
            length: Length::Undefined,
        };
        assert_eq!(
            encode_element_header(&header, EXPLICIT, &mut Vec::new()),
            Err(EncodeError::UndefinedLengthUnsupported { vr: "PN" })
        );
        // Under Implicit VR every length field is 4 bytes, so the same header is expressible —
        // and is how a UN sequence's own items announce themselves (PS3.5 §6.2.2).
        let mut buf = Vec::new();
        encode_element_header(&header, IMPLICIT, &mut buf).expect("encodes");
        assert_eq!(&buf[4..8], &0xFFFF_FFFF_u32.to_le_bytes());
    }

    #[test]
    fn big_endian_headers_are_written_most_significant_byte_first() {
        // Covers: REQ-ENC-0016
        // (Header, the bytes PS3.5 §7.1.2, §7.3 and Table 7.5-3 give it in big endian.)
        let element = |tag, vr, length| {
            Header::Element(ElementHeader {
                tag,
                vr,
                length: Length::Defined(length),
            })
        };
        let cases: [(Header, &[u8]); 6] = [
            (
                element(tags::ROWS, Vr::Us, 2),
                &[0x00, 0x28, 0x00, 0x10, b'U', b'S', 0x00, 0x02],
            ),
            (
                element(tags::PIXEL_DATA, Vr::Ow, 0x0102_0304),
                &[
                    0x7F, 0xE0, 0x00, 0x10, b'O', b'W', 0, 0, 0x01, 0x02, 0x03, 0x04,
                ],
            ),
            (
                Header::Element(ElementHeader {
                    tag: tags::REFERENCED_IMAGE_SEQUENCE,
                    vr: Vr::Sq,
                    length: Length::Undefined,
                }),
                &[
                    0x00, 0x08, 0x11, 0x40, b'S', b'Q', 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
                ],
            ),
            (
                Header::Item(Length::Defined(8)),
                &[0xFF, 0xFE, 0xE0, 0x00, 0, 0, 0, 8],
            ),
            (Header::ItemDelimiter, &[0xFF, 0xFE, 0xE0, 0x0D, 0, 0, 0, 0]),
            (
                Header::SequenceDelimiter,
                &[0xFF, 0xFE, 0xE0, 0xDD, 0, 0, 0, 0],
            ),
        ];
        for (header, expected) in cases {
            let mut buf = Vec::new();
            encode_header(&header, BIG_ENDIAN, &mut buf).expect("encodes");
            assert_eq!(buf, expected, "{header:?}");
            let mut reader = ByteReader::new(&buf);
            assert_eq!(decode_header(&mut reader, BIG_ENDIAN), Ok(header));
            assert!(reader.is_empty());
        }
    }

    #[test]
    fn big_endian_refuses_the_lengths_little_endian_refuses() {
        // Covers: REQ-ENC-0016
        let header = |vr, length| ElementHeader {
            tag: tags::ROWS,
            vr,
            length,
        };
        for (header, expected) in [
            (
                header(Vr::Us, Length::Defined(0x1_0000)),
                EncodeError::ValueTooLong {
                    vr: "US",
                    length: 0x1_0000,
                },
            ),
            (
                header(Vr::Us, Length::Undefined),
                EncodeError::UndefinedLengthUnsupported { vr: "US" },
            ),
            (
                header(Vr::Ob, Length::Defined(0xFFFF_FFFF)),
                EncodeError::ValueTooLong {
                    vr: "OB",
                    length: 0xFFFF_FFFF,
                },
            ),
        ] {
            assert_eq!(
                encode_element_header(&header, BIG_ENDIAN, &mut Vec::new()),
                Err(expected)
            );
        }
    }

    proptest! {
        #[test]
        fn encode_decode_header_round_trip(
            // Covers: REQ-ENC-0013
            group in any::<u16>(),
            elem in any::<u16>(),
            vr_index in any::<prop::sample::Index>(),
            length in any::<u32>(),
            undefined in any::<bool>(),
            ts in prop::sample::select(&[IMPLICIT, EXPLICIT, BIG_ENDIAN][..]),
        ) {
            let vr = *vr_index.get(Vr::ALL);
            let tag = Tag::new(group, elem);
            // Item and delimitation tags are structure, not elements; decode_header reads them
            // as such whatever VR was asked for, so they are not element headers to round-trip.
            prop_assume!(group != 0xFFFE);
            let length = if undefined {
                Length::Undefined
            } else {
                Length::Defined(length)
            };
            let header = Header::Element(ElementHeader { tag, vr, length });

            let long_form = !ts.is_explicit_vr() || uses_long_length_form(vr);
            let expressible = match length {
                Length::Undefined => long_form,
                Length::Defined(n) if long_form => n != 0xFFFF_FFFF,
                Length::Defined(n) => u16::try_from(n).is_ok(),
            };

            let encoded = header_round_trip(header, ts);
            if !expressible {
                prop_assert!(encoded.is_err(), "{header:?} in {ts:?} should not encode");
                return Ok(());
            }
            // Implicit VR does not write the VR: a reader recovers the dictionary's.
            let expected = if ts.is_explicit_vr() {
                header
            } else {
                Header::Element(ElementHeader {
                    tag,
                    vr: implicit_vr(tag),
                    length,
                })
            };
            prop_assert_eq!(encoded, Ok(expected));
        }
    }

    #[test]
    fn length_from_raw_maps_all_ones_to_undefined() {
        assert_eq!(Length::from_raw(0xFFFF_FFFF), Length::Undefined);
        assert_eq!(Length::from_raw(0xFFFF_FFFE), Length::Defined(0xFFFF_FFFE));
        assert_eq!(Length::Defined(7).defined(), Some(7));
        assert_eq!(Length::Undefined.defined(), None);
    }
}
