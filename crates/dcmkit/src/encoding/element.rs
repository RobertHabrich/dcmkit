use std::borrow::Cow;

use crate::core::{Tag, Vr};

use crate::encoding::byte_order::swap_words;
use crate::encoding::error::{DecodeError, EncodeError};
use crate::encoding::header::{
    ElementHeader, Length, decode_element_header, encode_element_header,
};
use crate::encoding::padding::padding_for;
use crate::encoding::reader::ByteReader;
use crate::encoding::transfer_syntax::TransferSyntax;

/// A data element as it appears on the wire: a tag, its VR, and the raw value bytes (PS3.5 §7.1).
///
/// The value is kept as encoded, in little-endian byte order — [`decode_element`] swaps the
/// binary values of a big-endian stream on the way in (PS3.5 §7.3). Sequences are not descended
/// into and typed interpretation of the bytes is a higher layer's job (`dcmkit::object` builds its
/// `DataElement` from this).
///
/// The value borrows from the input buffer (`'a`) whenever it can — [`decode_element`] copies
/// only a value it has to byte-swap — so decoding a large element does not duplicate its bytes.
/// A `RawElement<'static>` owns its value outright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawElement<'a> {
    /// The element tag.
    pub tag: Tag,
    /// The value representation.
    pub vr: Vr,
    /// The raw value bytes. In a well-formed stream this length is always even.
    pub value: Cow<'a, [u8]>,
}

impl<'a> RawElement<'a> {
    /// Creates a data element from its tag, VR, and raw value bytes — borrowed (`&[u8]`) or owned
    /// (`Vec<u8>`).
    #[must_use]
    pub fn new(tag: Tag, vr: Vr, value: impl Into<Cow<'a, [u8]>>) -> Self {
        Self {
            tag,
            vr,
            value: value.into(),
        }
    }

    /// Detaches the element from the buffer it borrows from, copying the value if it was
    /// borrowed.
    #[must_use]
    pub fn into_owned(self) -> RawElement<'static> {
        RawElement {
            tag: self.tag,
            vr: self.vr,
            value: Cow::Owned(self.value.into_owned()),
        }
    }
}

/// Decodes one data element from `reader` in the given `transfer_syntax` (PS3.5 §7.1.2, §7.1.3).
///
/// The value borrows from the reader's buffer, except that the value of a binary VR read big
/// endian — from [`TransferSyntax::ExplicitVrBigEndian`], or Pixel Data from
/// [`TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData`], as
/// [`TransferSyntax::value_swap_size`] says — is copied and byte-swapped to little endian (PS3.5
/// §7.3, [`swap_words`]), so the returned element does not depend on the transfer syntax it
/// came from. Undefined-length values are rejected with
/// [`DecodeError::UndefinedLengthUnsupported`]; the streaming token reader in `dcmkit::parser` is
/// where sequences and fragments are handled.
pub fn decode_element<'a>(
    reader: &mut ByteReader<'a>,
    transfer_syntax: TransferSyntax,
) -> Result<RawElement<'a>, DecodeError> {
    let header = decode_element_header(reader, transfer_syntax)?;
    let length = match header.length {
        Length::Defined(n) => usize::try_from(n).map_err(|_| DecodeError::UnexpectedEof)?,
        Length::Undefined => return Err(DecodeError::UndefinedLengthUnsupported),
    };
    let bytes = reader.read_bytes(length)?;
    let word_size = transfer_syntax.value_swap_size(header.tag, header.vr);
    let value = if word_size > 1 {
        let mut owned = bytes.to_vec();
        swap_words(word_size, &mut owned);
        Cow::Owned(owned)
    } else {
        Cow::Borrowed(bytes)
    };
    Ok(RawElement::new(header.tag, header.vr, value))
}

/// Encodes `element` in `transfer_syntax`, appending to `out`. Inverse of [`decode_element`].
///
/// With an explicit-VR transfer syntax the element is written as tag, VR, and a 2- or 4-byte
/// length depending on the VR (PS3.5 §7.1.2); with Implicit VR Little Endian as tag and a 4-byte
/// length, the VR going unwritten because a reader resolves it from the data dictionary (PS3.5
/// §7.1.3). An odd-length value is padded to even length with the padding byte of its VR before
/// the length is computed, so the length written is always the padded one
/// ([`padding_for`](crate::encoding::padding_for), PS3.5 §6.2, §7.1).
///
/// [`RawElement`] holds values little endian, and they are written so, except that a binary VR's
/// value written big endian — under [`TransferSyntax::ExplicitVrBigEndian`], and Pixel Data under
/// [`TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData`]
/// ([`TransferSyntax::value_swap_size`]) — is byte-swapped in place on the bytes just appended,
/// nothing cloned (PS3.5 §7.3, [`swap_words`]). A trailing partial unit
/// stays as [`decode_element`] leaves it, so that it round-trips, and UN is not swapped (PS3.5
/// §6.2.2), but for that private syntax's Pixel Data, swapped by 16-bit words whatever VR it is
/// held as. No VR that swaps by its own word size has a padding byte; an odd OB or UN Pixel Data
/// under that private syntax is padded first, its padding byte swapped into the last word, as a
/// reader of the 16-bit words finds it.
///
/// Encoding into an implicit-VR transfer syntax discards `element.vr`, keeping only its padding
/// rule; a reader recovers the VR from the dictionary
/// ([`implicit_vr`](crate::encoding::implicit_vr)), which reproduces the element only where the two
/// agree.
///
/// # Errors
/// - [`EncodeError::ValueTooLong`] if the padded value does not fit the element's length field:
///   more than 65534 bytes under a short-form VR, or a length that would collide with the
///   undefined-length marker `0xFFFFFFFF` under a long-form or implicit-VR one.
/// - [`EncodeError::OddLengthValue`] if the value is of odd length and its VR has no padding byte.
///
/// A [`RawElement`] always has a value, so its length is always defined; write a sequence or
/// encapsulated Pixel Data with [`encode_element_header`] and the framing of
/// [`encode_header`](crate::encoding::encode_header) instead.
pub fn encode_element(
    element: &RawElement<'_>,
    transfer_syntax: TransferSyntax,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let pad = padding_for(element.vr, element.value.len())?;
    let length = element.value.len() + usize::from(pad.is_some());
    let length = u32::try_from(length).map_err(|_| EncodeError::ValueTooLong {
        vr: element.vr.code(),
        length,
    })?;

    encode_element_header(
        &ElementHeader {
            tag: element.tag,
            vr: element.vr,
            length: Length::Defined(length),
        },
        transfer_syntax,
        out,
    )?;
    let value_at = out.len();
    out.extend_from_slice(&element.value);
    out.extend(pad);
    swap_words(
        transfer_syntax.value_swap_size(element.tag, element.vr),
        &mut out[value_at..],
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ElementHeader, Length, RawElement, decode_element, encode_element};
    use crate::core::{Tag, Vr};
    use crate::dictionary::tags;
    use crate::encoding::byte_order::swap_word_size;
    use crate::encoding::error::{DecodeError, EncodeError};
    use crate::encoding::header::encode_element_header;
    use crate::encoding::implicit_vr::implicit_vr;
    use crate::encoding::reader::ByteReader;
    use crate::encoding::transfer_syntax::TransferSyntax;
    use proptest::prelude::*;
    use std::borrow::Cow;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
    const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
    const GE: TransferSyntax = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;

    /// Encodes `(tag, value)` as Implicit VR Little Endian, taking the VR from the dictionary as
    /// a reader will (PS3.5 §7.1.3).
    fn encode_implicit(tag: Tag, value: &[u8], out: &mut Vec<u8>) {
        let element = RawElement::new(tag, implicit_vr(tag), value);
        encode_element(&element, IMPLICIT, out).expect("encodes");
    }

    #[test]
    fn short_vr_uses_two_byte_length() {
        // Covers: REQ-ENC-0002
        let element = RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec());
        let mut buf = Vec::new();
        encode_element(&element, EXPLICIT, &mut buf).expect("encodes");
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
        encode_element(&element, EXPLICIT, &mut buf).expect("encodes");
        assert_eq!(&buf[4..6], b"OB");
        assert_eq!(&buf[6..8], &[0x00, 0x00], "reserved bytes");
        let len = usize::try_from(u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]])).unwrap();
        assert_eq!(len, element.value.len());
        assert_eq!(buf.len(), 12 + element.value.len());
    }

    #[test]
    fn sv_and_uv_values_decode_after_the_32_bit_length() {
        // Covers: REQ-ENC-0002, REQ-ENC-0005
        // (0072,0082) SV = [-2, 3] then (0072,0083) UV = [2^40], then (0010,0010) PN "DOE "; the
        // SV and UV headers are tag, VR, reserved 0000H, 32-bit length (PS3.5 §7.1.2), the values
        // 64-bit integers in the stream's byte order (PS3.5 §7.3).
        let sv = [(-2_i64), 3];
        let uv = 1_u64 << 40;
        let little: Vec<u8> = [
            &[
                0x72, 0x00, 0x82, 0x00, b'S', b'V', 0x00, 0x00, 0x10, 0x00, 0x00, 0x00,
            ][..],
            &sv[0].to_le_bytes(),
            &sv[1].to_le_bytes(),
            &[
                0x72, 0x00, 0x83, 0x00, b'U', b'V', 0x00, 0x00, 0x08, 0x00, 0x00, 0x00,
            ],
            &uv.to_le_bytes(),
            &[0x10, 0x00, 0x10, 0x00, b'P', b'N', 0x04, 0x00],
            b"DOE ",
        ]
        .concat();
        let big: Vec<u8> = [
            &[
                0x00, 0x72, 0x00, 0x82, b'S', b'V', 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
            ][..],
            &sv[0].to_be_bytes(),
            &sv[1].to_be_bytes(),
            &[
                0x00, 0x72, 0x00, 0x83, b'U', b'V', 0x00, 0x00, 0x00, 0x00, 0x00, 0x08,
            ],
            &uv.to_be_bytes(),
            &[0x00, 0x10, 0x00, 0x10, b'P', b'N', 0x00, 0x04],
            b"DOE ",
        ]
        .concat();
        let sv_le = [sv[0].to_le_bytes(), sv[1].to_le_bytes()].concat();
        let expected = [
            RawElement::new(tags::SELECTOR_SV_VALUE, Vr::Sv, sv_le),
            RawElement::new(tags::SELECTOR_UV_VALUE, Vr::Uv, uv.to_le_bytes().to_vec()),
            RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE ".to_vec()),
        ];
        for (ts, bytes) in [(EXPLICIT, &little), (BIG_ENDIAN, &big)] {
            let mut reader = ByteReader::new(bytes);
            for element in &expected {
                assert_eq!(
                    decode_element(&mut reader, ts).as_ref(),
                    Ok(element),
                    "{ts:?}"
                );
            }
            assert!(reader.is_empty(), "{ts:?}");

            // And back: the encoder writes the same bytes.
            let mut out = Vec::new();
            for element in &expected {
                encode_element(element, ts, &mut out).expect("encodes");
            }
            assert_eq!(&out, bytes, "{ts:?}");
        }
    }

    #[test]
    fn sv_and_uv_values_are_not_capped_by_a_16_bit_length() {
        // Covers: REQ-ENC-0002
        // 8192 64-bit values: one unit past what a 16-bit length field can count.
        let value = vec![0x5A; 0x1_0000];
        for (tag, vr) in [
            (tags::SELECTOR_SV_VALUE, Vr::Sv),
            (tags::SELECTOR_UV_VALUE, Vr::Uv),
        ] {
            for ts in [EXPLICIT, BIG_ENDIAN] {
                let element = RawElement::new(tag, vr, value.as_slice());
                let mut out = Vec::new();
                encode_element(&element, ts, &mut out).expect("encodes");
                assert_eq!(out.len(), 12 + value.len(), "{} in {ts:?}", vr.code());
                let mut reader = ByteReader::new(&out);
                assert_eq!(
                    decode_element(&mut reader, ts),
                    Ok(element),
                    "{} in {ts:?}",
                    vr.code()
                );
            }
        }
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

    /// Hand-encodes an element as Explicit VR Big Endian: tag, VR and length big endian, `value`
    /// given in big-endian order as it would be on the wire.
    fn encode_big_endian(tag: Tag, vr: Vr, value: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(&tag.group.to_be_bytes());
        out.extend_from_slice(&tag.element.to_be_bytes());
        out.extend_from_slice(vr.code().as_bytes());
        if crate::encoding::length::uses_long_length_form(vr) {
            out.extend_from_slice(&[0x00, 0x00]);
            out.extend_from_slice(&u32::try_from(value.len()).expect("fits").to_be_bytes());
        } else {
            out.extend_from_slice(&u16::try_from(value.len()).expect("fits").to_be_bytes());
        }
        out.extend_from_slice(value);
    }

    #[test]
    fn big_endian_values_are_normalized_to_little_endian() {
        // Covers: REQ-ENC-0005
        let mut buf = Vec::new();
        encode_big_endian(tags::ROWS, Vr::Us, &512_u16.to_be_bytes(), &mut buf);
        encode_big_endian(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            Vr::Ul,
            &0x0001_0203_u32.to_be_bytes(),
            &mut buf,
        );
        encode_big_endian(tags::SLICE_THICKNESS, Vr::Ds, b"2.5 ", &mut buf);
        encode_big_endian(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN", &mut buf);
        encode_big_endian(
            tags::FRAME_INCREMENT_POINTER,
            Vr::At,
            &[0x00, 0x18, 0x10, 0x63],
            &mut buf,
        );
        let mut fd = Vec::new();
        fd.extend_from_slice(&1.5_f64.to_be_bytes());
        fd.extend_from_slice(&(-2.0_f64).to_be_bytes());
        encode_big_endian(tags::REAL_WORLD_VALUE_SLOPE, Vr::Fd, &fd, &mut buf);
        encode_big_endian(
            tags::PIXEL_DATA,
            Vr::Ow,
            &[0x01, 0x02, 0x03, 0x04],
            &mut buf,
        );
        encode_big_endian(
            tags::PIXEL_DATA,
            Vr::Ob,
            &[0x01, 0x02, 0x03, 0x04],
            &mut buf,
        );

        let mut reader = ByteReader::new(&buf);
        let mut decoded = Vec::new();
        while !reader.is_empty() {
            decoded.push(decode_element(&mut reader, BIG_ENDIAN).expect("decodes"));
        }
        assert_eq!(
            decoded,
            [
                RawElement::new(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
                RawElement::new(
                    tags::FILE_META_INFORMATION_GROUP_LENGTH,
                    Vr::Ul,
                    0x0001_0203_u32.to_le_bytes().to_vec()
                ),
                RawElement::new(tags::SLICE_THICKNESS, Vr::Ds, b"2.5 ".to_vec()),
                RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
                RawElement::new(
                    tags::FRAME_INCREMENT_POINTER,
                    Vr::At,
                    vec![0x18, 0x00, 0x63, 0x10]
                ),
                RawElement::new(
                    tags::REAL_WORLD_VALUE_SLOPE,
                    Vr::Fd,
                    [1.5_f64.to_le_bytes(), (-2.0_f64).to_le_bytes()].concat()
                ),
                RawElement::new(tags::PIXEL_DATA, Vr::Ow, vec![0x02, 0x01, 0x04, 0x03]),
                RawElement::new(tags::PIXEL_DATA, Vr::Ob, vec![0x01, 0x02, 0x03, 0x04]),
            ]
        );
    }

    fn decode_all(bytes: &[u8], ts: TransferSyntax) -> Vec<RawElement<'_>> {
        let mut reader = ByteReader::new(bytes);
        let mut out = Vec::new();
        while !reader.is_empty() {
            out.push(decode_element(&mut reader, ts).expect("decodes"));
        }
        out
    }

    #[test]
    fn big_endian_twin_decodes_to_the_same_elements_as_little_endian() {
        // Covers: REQ-ENC-0005
        // The same logical elements, encoded both ways; decoding must agree byte for byte.
        let elements = [
            RawElement::new(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
            RawElement::new(tags::COLUMNS, Vr::Us, 256_u16.to_le_bytes().to_vec()),
            RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
            RawElement::new(
                tags::PIXEL_DATA,
                Vr::Ow,
                [0x1234_u16, 0xABCD]
                    .iter()
                    .flat_map(|w| w.to_le_bytes())
                    .collect::<Vec<u8>>(),
            ),
        ];
        let mut le = Vec::new();
        let mut be = Vec::new();
        for element in &elements {
            encode_element(element, EXPLICIT, &mut le).expect("encodes");
            let mut swapped = element.value.to_vec();
            crate::encoding::swap_value_bytes(element.vr, &mut swapped);
            encode_big_endian(element.tag, element.vr, &swapped, &mut be);
        }
        assert_ne!(le, be);

        let from_little = decode_all(&le, EXPLICIT);
        assert_eq!(from_little, elements);
        assert!(
            from_little
                .iter()
                .all(|e| matches!(e.value, Cow::Borrowed(_))),
            "little-endian values borrow from the input"
        );
        let from_big = decode_all(&be, BIG_ENDIAN);
        assert_eq!(from_big, elements);
        for element in &from_big {
            let swapped = swap_word_size(element.vr) > 1;
            assert_eq!(
                matches!(element.value, Cow::Owned(_)),
                swapped,
                "{}: only byte-swapped values are copied",
                element.vr.code()
            );
        }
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
        assert_eq!(&creator.value[..], b"ACME 1.0");
        let private = decode_element(&mut reader, IMPLICIT).expect("decodes");
        assert_eq!(private.vr, Vr::Un);
        assert_eq!(&private.value[..], [0x01, 0x02, 0x03, 0x04]);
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

    #[test]
    fn implicit_vr_encoding_is_tag_and_four_byte_length() {
        // Covers: REQ-ENC-0012
        let element = RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec());
        let mut buf = Vec::new();
        encode_element(&element, IMPLICIT, &mut buf).expect("encodes");
        assert_eq!(
            buf,
            [
                &0x0010_u16.to_le_bytes()[..],
                &0x0010_u16.to_le_bytes()[..],
                &8_u32.to_le_bytes()[..],
                b"DOE^JOHN",
            ]
            .concat(),
            "no VR field, and a 4-byte length"
        );
    }

    #[test]
    fn implicit_vr_encoding_uses_the_four_byte_length_for_short_form_vrs() {
        // Covers: REQ-ENC-0012
        // Under Explicit VR a PN value is capped at 65535 bytes; Implicit VR always has 32 bits.
        let value = vec![b'A'; 0x1_0000];
        let element = RawElement::new(tags::PATIENT_NAME, Vr::Pn, value);

        let mut buf = Vec::new();
        encode_element(&element, IMPLICIT, &mut buf).expect("encodes");
        assert_eq!(decode_all(&buf, IMPLICIT), std::slice::from_ref(&element));

        assert_eq!(
            encode_element(&element, EXPLICIT, &mut Vec::new()),
            Err(EncodeError::ValueTooLong {
                vr: "PN",
                length: 0x1_0000,
            })
        );
    }

    #[test]
    fn implicit_vr_encoding_ignores_the_elements_vr_but_not_its_padding() {
        // Covers: REQ-ENC-0012, REQ-ENC-0014
        // Nothing of the VR reaches the wire except the byte it pads with, so an element whose
        // VR disagrees with the dictionary comes back with the dictionary's.
        let element = RawElement::new(tags::PATIENT_NAME, Vr::Lo, b"WARD 3".to_vec());
        let mut buf = Vec::new();
        encode_element(&element, IMPLICIT, &mut buf).expect("encodes");
        assert_eq!(
            decode_all(&buf, IMPLICIT),
            [RawElement::new(
                tags::PATIENT_NAME,
                Vr::Pn,
                b"WARD 3".to_vec()
            )]
        );
    }

    #[test]
    fn odd_length_values_are_padded_per_vr_in_both_transfer_syntaxes() {
        // Covers: REQ-ENC-0014
        // (VR, tag, value, the byte it must be padded with.)
        let cases: [(Vr, Tag, &[u8], u8); 4] = [
            (Vr::Ui, tags::SOP_CLASS_UID, b"1.2.3", 0x00),
            (Vr::Pn, tags::PATIENT_NAME, b"DOE^JOHN^", b' '),
            (Vr::Ob, tags::PIXEL_DATA, &[0xAB; 3], 0x00),
            (Vr::Un, Tag::new(0x0009, 0x1001), &[0x01], 0x00),
        ];
        for (vr, tag, value, pad) in cases {
            let element = RawElement::new(tag, vr, value);
            let padded = [value, &[pad]].concat();
            for ts in [EXPLICIT, IMPLICIT] {
                let mut buf = Vec::new();
                encode_element(&element, ts, &mut buf).expect("encodes");
                let decoded = decode_all(&buf, ts);
                assert_eq!(decoded.len(), 1, "{}", vr.code());
                assert_eq!(
                    &decoded[0].value[..],
                    &padded[..],
                    "{} decodes to the padded value",
                    vr.code()
                );
                assert_eq!(
                    decoded[0].value.len() % 2,
                    0,
                    "{}: the length field counts the padding",
                    vr.code()
                );
            }
        }
    }

    #[test]
    fn odd_length_value_of_a_vr_without_padding_is_rejected() {
        // Covers: REQ-ENC-0014
        let element = RawElement::new(tags::PIXEL_DATA, Vr::Ow, vec![0x01, 0x02, 0x03]);
        for ts in [EXPLICIT, IMPLICIT] {
            let mut buf = Vec::new();
            assert_eq!(
                encode_element(&element, ts, &mut buf),
                Err(EncodeError::OddLengthValue {
                    vr: "OW",
                    length: 3,
                })
            );
        }
    }

    #[test]
    fn big_endian_encoding_is_the_hand_encoding() {
        // Covers: REQ-ENC-0016
        let cases: [(Tag, Vr, Vec<u8>); 6] = [
            (tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
            (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
            (
                tags::REAL_WORLD_VALUE_SLOPE,
                Vr::Fd,
                1.5_f64.to_le_bytes().to_vec(),
            ),
            (
                tags::FRAME_INCREMENT_POINTER,
                Vr::At,
                vec![0x18, 0x00, 0x63, 0x10],
            ),
            (tags::PIXEL_DATA, Vr::Ow, vec![1, 2, 3, 4]),
            (tags::PIXEL_DATA, Vr::Ob, vec![1, 2, 3, 4]),
        ];
        for (tag, vr, value) in cases {
            let mut swapped = value.clone();
            crate::encoding::swap_value_bytes(vr, &mut swapped);
            let mut expected = Vec::new();
            encode_big_endian(tag, vr, &swapped, &mut expected);

            let mut buf = vec![0xAB];
            encode_element(
                &RawElement::new(tag, vr, value.clone()),
                BIG_ENDIAN,
                &mut buf,
            )
            .expect("encodes");
            assert_eq!(buf[0], 0xAB, "appends");
            assert_eq!(&buf[1..], expected, "{}", vr.code());
            assert_eq!(
                decode_all(&buf[1..], BIG_ENDIAN),
                [RawElement::new(tag, vr, value)]
            );
        }
    }

    #[test]
    fn big_endian_rows_are_the_bytes_annex_a3_gives_them() {
        // Covers: REQ-ENC-0016
        let element = RawElement::new(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec());
        let mut buf = Vec::new();
        encode_element(&element, BIG_ENDIAN, &mut buf).expect("encodes");
        assert_eq!(
            buf,
            [0x00, 0x28, 0x00, 0x10, b'U', b'S', 0x00, 0x02, 0x02, 0x00]
        );
    }

    #[test]
    fn no_vr_that_swaps_has_a_padding_byte() {
        // Covers: REQ-ENC-0016
        // So the order of swapping and padding cannot matter: a padded value is never swapped,
        // and an odd value of a VR that swaps is refused.
        for vr in Vr::ALL.iter().copied() {
            assert!(
                swap_word_size(vr) == 1 || vr.padding().is_none(),
                "{}",
                vr.code()
            );
        }
        let odd = RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE".to_vec());
        let mut buf = Vec::new();
        encode_element(&odd, BIG_ENDIAN, &mut buf).expect("encodes");
        assert!(buf.ends_with(b"DOE "), "padded after the value, unswapped");
        assert_eq!(
            encode_element(
                &RawElement::new(tags::ROWS, Vr::Us, vec![1, 2, 3]),
                BIG_ENDIAN,
                &mut Vec::new()
            ),
            Err(EncodeError::OddLengthValue {
                vr: "US",
                length: 3
            })
        );
    }

    #[test]
    fn a_trailing_partial_unit_round_trips_big_endian() {
        // Covers: REQ-ENC-0016, REQ-ENC-0005
        // Six bytes of UL: one unit and two bytes over, left as the reader leaves them.
        let wire = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        let mut bytes = Vec::new();
        encode_big_endian(tags::SIMPLE_FRAME_LIST, Vr::Ul, &wire, &mut bytes);
        let decoded = decode_all(&bytes, BIG_ENDIAN);
        assert_eq!(&decoded[0].value[..], [0x04, 0x03, 0x02, 0x01, 0x05, 0x06]);
        let mut written = Vec::new();
        encode_element(&decoded[0], BIG_ENDIAN, &mut written).expect("encodes");
        assert_eq!(written, bytes);
    }

    #[test]
    fn un_stays_as_it_is_in_big_endian() {
        // Covers: REQ-ENC-0016
        // PS3.5 §6.2.2: the value of a UN element is Implicit VR Little Endian.
        let tag = Tag::new(0x0009, 0x1001);
        let mut buf = Vec::new();
        encode_element(
            &RawElement::new(tag, Vr::Un, vec![1, 2, 3, 4]),
            BIG_ENDIAN,
            &mut buf,
        )
        .expect("encodes");
        assert_eq!(
            buf,
            [
                0x00, 0x09, 0x10, 0x01, b'U', b'N', 0, 0, 0, 0, 0, 4, 1, 2, 3, 4
            ]
        );
    }

    #[test]
    fn a_length_that_would_read_as_undefined_is_rejected() {
        // Covers: REQ-ENC-0012
        // 0xFFFFFFFF in the length field means "undefined" (PS3.5 7.1.3), so no value may be
        // that long. Checked on the header alone, without allocating a value that size.
        let header = |length| ElementHeader {
            tag: tags::PIXEL_DATA,
            vr: Vr::Ob,
            length,
        };
        assert_eq!(
            encode_element_header(
                &header(Length::Defined(0xFFFF_FFFF)),
                EXPLICIT,
                &mut Vec::new()
            ),
            Err(EncodeError::ValueTooLong {
                vr: "OB",
                length: 0xFFFF_FFFF,
            })
        );
        let mut buf = Vec::new();
        assert!(
            encode_element_header(&header(Length::Defined(0xFFFF_FFFE)), EXPLICIT, &mut buf)
                .is_ok()
        );
        assert_eq!(&buf[8..12], &0xFFFF_FFFE_u32.to_le_bytes());
    }

    #[test]
    fn private_ge_pixel_data_is_big_endian_words_and_the_rest_implicit_le() {
        // Covers: REQ-ENC-0017
        let rows = RawElement::new(tags::ROWS, Vr::Us, 512u16.to_le_bytes().to_vec());
        // Two words, 0x0102 and 0x0304, held little endian.
        let pixels = RawElement::new(tags::PIXEL_DATA, Vr::Ow, vec![0x02, 0x01, 0x04, 0x03]);
        let mut buf = Vec::new();
        encode_element(&rows, GE, &mut buf).expect("encodes");
        encode_element(&pixels, GE, &mut buf).expect("encodes");

        let mut implicit = Vec::new();
        encode_implicit(tags::ROWS, &512u16.to_le_bytes(), &mut implicit);
        assert_eq!(
            &buf[..10],
            &implicit[..],
            "Rows as Implicit VR Little Endian has it"
        );
        assert_eq!(
            &buf[10..],
            &[0xE0, 0x7F, 0x10, 0x00, 4, 0, 0, 0, 0x01, 0x02, 0x03, 0x04],
            "Pixel Data: tag and length little endian, the words big endian"
        );

        let mut reader = ByteReader::new(&buf);
        assert_eq!(decode_element(&mut reader, GE), Ok(rows));
        assert_eq!(decode_element(&mut reader, GE), Ok(pixels));
        assert!(reader.is_empty());
    }

    #[test]
    fn private_ge_swaps_pixel_data_by_words_whatever_its_vr() {
        // Covers: REQ-ENC-0017
        // Held as OB or UN, as Explicit VR or an application may give it, Pixel Data is still
        // 16-bit big-endian words on the wire, and reads back as the OW of Implicit VR.
        for vr in [Vr::Ob, Vr::Un, Vr::Ow] {
            let pixels = RawElement::new(tags::PIXEL_DATA, vr, vec![0x01, 0x02, 0x03, 0x04]);
            let mut buf = Vec::new();
            encode_element(&pixels, GE, &mut buf).expect("encodes");
            assert_eq!(&buf[8..], &[0x02, 0x01, 0x04, 0x03], "{vr:?}");
            let decoded = decode_element(&mut ByteReader::new(&buf), GE).expect("decodes");
            assert_eq!(decoded.vr, Vr::Ow);
            assert_eq!(decoded.value, pixels.value, "{vr:?}");
        }
        // Any other binary value is little endian.
        let overlay = RawElement::new(tags::OVERLAY_DATA, Vr::Ow, vec![0x02, 0x01]);
        let mut buf = Vec::new();
        encode_element(&overlay, GE, &mut buf).expect("encodes");
        assert_eq!(&buf[8..], &[0x02, 0x01]);
    }

    #[test]
    fn private_ge_odd_pixel_data_swaps_whole_words_only() {
        // Covers: REQ-ENC-0017
        // An odd OB value is padded, and the padding byte swapped into the last word.
        let odd = RawElement::new(tags::PIXEL_DATA, Vr::Ob, vec![0x01, 0x02, 0x03]);
        let mut buf = Vec::new();
        encode_element(&odd, GE, &mut buf).expect("encodes");
        assert_eq!(&buf[4..8], &4u32.to_le_bytes());
        assert_eq!(&buf[8..], &[0x02, 0x01, 0x00, 0x03]);
        let decoded = decode_element(&mut ByteReader::new(&buf), GE).expect("decodes");
        assert_eq!(&*decoded.value, &[0x01, 0x02, 0x03, 0x00]);
        // An odd length on the wire, which no writer produces, leaves the trailing byte as is.
        let mut wire = Vec::new();
        wire.extend_from_slice(&[0xE0, 0x7F, 0x10, 0x00]);
        wire.extend_from_slice(&3u32.to_le_bytes());
        wire.extend_from_slice(&[0x01, 0x02, 0x03]);
        let decoded = decode_element(&mut ByteReader::new(&wire), GE).expect("decodes");
        assert_eq!(&*decoded.value, &[0x02, 0x01, 0x03]);
    }

    proptest! {
        #[test]
        fn private_ge_round_trip(
            // Covers: REQ-ENC-0017
            entry in prop::sample::select(crate::dictionary::entries()),
            pixel_data in any::<bool>(),
            pixel_vr in prop::sample::select(vec![Vr::Ow, Vr::Ob, Vr::Un]),
            value in proptest::collection::vec(any::<u8>(), 0..128),
        ) {
            // Over dictionary tags in their Implicit VR, and Pixel Data held as OW, OB or UN;
            // even values, as a well-formed stream has them.
            let tag = if pixel_data { tags::PIXEL_DATA } else { entry.tag };
            let mut value = value;
            if value.len() % 2 == 1 {
                value.push(0);
            }
            let vr = if pixel_data { pixel_vr } else { implicit_vr(tag) };
            let original = RawElement::new(tag, vr, value);

            let mut buf = Vec::new();
            encode_element(&original, GE, &mut buf).expect("encodes");
            let mut implicit = Vec::new();
            encode_element(&original, IMPLICIT, &mut implicit).expect("encodes");
            if tag == tags::PIXEL_DATA {
                prop_assert_eq!(&buf[..8], &implicit[..8]);
                let mut swapped = implicit[8..].to_vec();
                crate::encoding::swap_value_bytes(Vr::Ow, &mut swapped);
                prop_assert_eq!(&buf[8..], &swapped[..]);
            } else {
                prop_assert_eq!(&buf, &implicit, "as Implicit VR Little Endian");
            }

            let mut reader = ByteReader::new(&buf);
            let decoded = decode_element(&mut reader, GE).expect("decodes");
            prop_assert_eq!(decoded, RawElement::new(tag, implicit_vr(tag), original.value));
            prop_assert!(reader.is_empty());
        }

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
            encode_element(&original, EXPLICIT, &mut buf).expect("encodes");

            let mut reader = ByteReader::new(&buf);
            let decoded = decode_element(&mut reader, EXPLICIT).expect("decodes");
            prop_assert_eq!(decoded, original);
            prop_assert!(reader.is_empty());
        }

        #[test]
        fn implicit_encode_decode_round_trip(
            // Covers: REQ-ENC-0012
            group in any::<u16>(),
            elem in any::<u16>(),
            value in proptest::collection::vec(any::<u8>(), 0..128),
        ) {
            // The VR is not written, so the element round-trips exactly when its VR is the one
            // the dictionary gives the tag (PS3.5 7.1.3).
            let tag = Tag::new(group, elem);
            let mut value = value;
            if value.len() % 2 == 1 {
                value.push(0);
            }
            let original = RawElement::new(tag, implicit_vr(tag), value);

            let mut buf = Vec::new();
            encode_element(&original, IMPLICIT, &mut buf).expect("encodes");

            let mut reader = ByteReader::new(&buf);
            let decoded = decode_element(&mut reader, IMPLICIT).expect("decodes");
            prop_assert_eq!(decoded, original);
            prop_assert!(reader.is_empty());
        }

        #[test]
        fn odd_values_round_trip_as_their_padded_selves(
            // Covers: REQ-ENC-0014
            vr_index in any::<prop::sample::Index>(),
            group in any::<u16>(),
            elem in any::<u16>(),
            value in proptest::collection::vec(any::<u8>(), 1..128),
        ) {
            // Over every VR that has a padding byte; the rest reject an odd value outright.
            let padded_vrs: Vec<Vr> = Vr::ALL
                .iter()
                .copied()
                .filter(|vr| vr.padding().is_some())
                .collect();
            let vr = *vr_index.get(&padded_vrs);
            let original = RawElement::new(Tag::new(group, elem), vr, value.clone());

            let mut expected = value;
            if expected.len() % 2 == 1 {
                expected.push(vr.padding().expect("filtered to the VRs that have one"));
            }

            for ts in [EXPLICIT, IMPLICIT] {
                let mut buf = Vec::new();
                // A short-form VR caps the value at 65534 bytes under Explicit VR; 128 fits.
                encode_element(&original, ts, &mut buf).expect("encodes");
                let mut reader = ByteReader::new(&buf);
                let decoded = decode_element(&mut reader, ts).expect("decodes");
                prop_assert_eq!(&decoded.value[..], &expected[..]);
                prop_assert_eq!(decoded.value.len() % 2, 0);
                prop_assert!(reader.is_empty());
            }
        }
    }
}
