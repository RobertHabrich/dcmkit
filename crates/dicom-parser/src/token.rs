//! Pull-based token reader over a DICOM data-set byte stream (PS3.5 §7.1, §7.5, Annex A.4).

use dicom_encoding::{
    ByteReader, DecodeError, ElementHeader, Length, TransferSyntax, decode_element_header,
};

/// One structural unit of a data-set byte stream, with the offset of its first byte.
///
/// Offsets are absolute positions in the source the reader was created over (see
/// [`TokenReader::with_base_offset`]), so a consumer can report them in errors and warnings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Token {
    /// The header of a data element (PS3.5 §7.1). The value bytes follow: consume them with
    /// [`TokenReader::read_value`] or [`TokenReader::skip_value`] before the next token.
    Element {
        /// Offset of the element's tag.
        offset: u64,
        /// Tag, VR, and length of the element.
        header: ElementHeader,
    },
    /// An Item (FFFE,E000) opening a nested data set inside a sequence (PS3.5 §7.5.1).
    ///
    /// Deferred (#20): not yet produced; sequences currently fail with a typed error.
    ItemStart {
        /// Offset of the item tag.
        offset: u64,
        /// Length of the item's nested data set, or undefined until a [`Token::ItemEnd`].
        length: Length,
    },
    /// An Item Delimitation Item (FFFE,E00D) closing an undefined-length item (PS3.5 §7.5.1).
    ///
    /// Deferred (#20): not yet produced.
    ItemEnd {
        /// Offset of the delimiter tag.
        offset: u64,
    },
    /// A Sequence Delimitation Item (FFFE,E0DD) closing an undefined-length sequence or
    /// encapsulated pixel data (PS3.5 §7.5.2, Annex A.4).
    ///
    /// Deferred (#20): not yet produced.
    SequenceEnd {
        /// Offset of the delimiter tag.
        offset: u64,
    },
    /// A pixel-data fragment item inside undefined-length Pixel Data (PS3.5 Annex A.4). The
    /// fragment bytes follow: consume them with [`TokenReader::read_value`] or
    /// [`TokenReader::skip_value`].
    ///
    /// Deferred (#21): not yet produced.
    Fragment {
        /// Offset of the fragment's item tag.
        offset: u64,
        /// Byte length of the fragment.
        length: u32,
    },
}

impl Token {
    /// The offset of the token's first byte.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        match self {
            Self::Element { offset, .. }
            | Self::ItemStart { offset, .. }
            | Self::ItemEnd { offset }
            | Self::SequenceEnd { offset }
            | Self::Fragment { offset, .. } => *offset,
        }
    }
}

/// A pull-based reader that yields [`Token`]s from a data-set byte stream without materializing
/// the data set.
///
/// Headers and values are separate steps: [`next_token`](Self::next_token) yields a
/// [`Token::Element`] (or, later, [`Token::Fragment`]) and leaves the reader positioned at the
/// value, which the caller then borrows with [`read_value`](Self::read_value) or discards with
/// [`skip_value`](Self::skip_value). A value left unconsumed is skipped by the next
/// `next_token` call. This split is what keeps memory bounded regardless of value sizes, and it
/// is the shape a `std::io::Read`- or async-backed reader will share: only `read_value`'s return
/// type changes for a source that cannot lend out its buffer.
///
/// The reader decodes the little-endian transfer syntaxes, explicit and implicit VR; undefined
/// lengths are rejected with [`DecodeError::UndefinedLengthUnsupported`] until sequences (#20)
/// and encapsulated pixel data (#21) land.
///
/// # Examples
/// ```
/// use dicom_encoding::TransferSyntax;
/// use dicom_parser::{Token, TokenReader};
///
/// // (0010,0010) PN, length 4, "DOE " — one Explicit VR LE element.
/// let bytes = [0x10, 0x00, 0x10, 0x00, b'P', b'N', 0x04, 0x00, b'D', b'O', b'E', b' '];
/// let mut tokens = TokenReader::new(&bytes, TransferSyntax::ExplicitVrLittleEndian);
///
/// let Some(Token::Element { offset, header }) = tokens.next_token()? else { unreachable!() };
/// assert_eq!(offset, 0);
/// assert_eq!(header.tag.to_string(), "(0010,0010)");
/// assert_eq!(tokens.read_value()?, b"DOE ");
/// assert_eq!(tokens.next_token()?, None);
/// # Ok::<(), dicom_encoding::DecodeError>(())
/// ```
#[derive(Debug, Clone)]
pub struct TokenReader<'a> {
    reader: ByteReader<'a>,
    transfer_syntax: TransferSyntax,
    base_offset: u64,
    /// Byte length of a value the last token announced and the caller has not consumed yet.
    pending_value: Option<usize>,
}

impl<'a> TokenReader<'a> {
    /// Creates a reader over `bytes` encoded in `transfer_syntax`, reporting offsets relative to
    /// its start.
    #[must_use]
    pub const fn new(bytes: &'a [u8], transfer_syntax: TransferSyntax) -> Self {
        Self::with_base_offset(bytes, transfer_syntax, 0)
    }

    /// Creates a reader over `bytes` that is a slice of a larger source starting at
    /// `base_offset`, so that token offsets refer to positions in that source.
    #[must_use]
    pub const fn with_base_offset(
        bytes: &'a [u8],
        transfer_syntax: TransferSyntax,
        base_offset: u64,
    ) -> Self {
        Self {
            reader: ByteReader::new(bytes),
            transfer_syntax,
            base_offset,
            pending_value: None,
        }
    }

    /// The transfer syntax the stream is decoded in.
    #[must_use]
    pub const fn transfer_syntax(&self) -> TransferSyntax {
        self.transfer_syntax
    }

    /// The absolute offset of the next byte to be read.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.base_offset + stream_offset(self.reader.position())
    }

    /// The number of bytes not yet consumed, including any pending value.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.reader.remaining()
    }

    /// Yields the next token, or `None` once the input is exactly exhausted.
    ///
    /// An unconsumed value from the previous token is skipped first. Input that ends in the
    /// middle of a header or value yields [`DecodeError::UnexpectedEof`].
    pub fn next_token(&mut self) -> Result<Option<Token>, DecodeError> {
        self.skip_value()?;
        if self.reader.is_empty() {
            return Ok(None);
        }

        let offset = self.position();
        let header = decode_element_header(&mut self.reader, self.transfer_syntax)?;
        match header.length {
            Length::Defined(n) => {
                // Validate the length against the remaining input before announcing the value,
                // so a consumer never allocates for a value that cannot exist.
                let n = usize::try_from(n).map_err(|_| DecodeError::UnexpectedEof)?;
                if n > self.reader.remaining() {
                    return Err(DecodeError::UnexpectedEof);
                }
                self.pending_value = Some(n);
            }
            // Deferred (#20, #21): sequences, items, and fragments.
            Length::Undefined => return Err(DecodeError::UndefinedLengthUnsupported),
        }
        Ok(Some(Token::Element { offset, header }))
    }

    /// Borrows the value announced by the last token, zero-copy, and advances past it.
    ///
    /// Returns an empty slice if no value is pending (the last token had none, or it was already
    /// consumed).
    pub fn read_value(&mut self) -> Result<&'a [u8], DecodeError> {
        match self.pending_value.take() {
            Some(n) => self.reader.read_bytes(n),
            None => Ok(&[]),
        }
    }

    /// Advances past the value announced by the last token without touching its bytes.
    ///
    /// Does nothing if no value is pending.
    pub fn skip_value(&mut self) -> Result<(), DecodeError> {
        self.read_value().map(drop)
    }
}

/// Widens a slice position to a stream offset.
pub(crate) fn stream_offset(position: usize) -> u64 {
    // `usize` is at most 64 bits on every supported target, so this never saturates.
    u64::try_from(position).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Token, TokenReader};
    use dicom_core::{Tag, Vr};
    use dicom_encoding::{DataElement, DecodeError, Length, TransferSyntax, encode_element};
    use proptest::prelude::*;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;

    fn encode_all(elements: &[DataElement]) -> Vec<u8> {
        let mut buf = Vec::new();
        for element in elements {
            encode_element(element, &mut buf).expect("encodes");
        }
        buf
    }

    fn element(group: u16, elem: u16, vr: Vr, value: &[u8]) -> DataElement {
        DataElement::new(Tag::new(group, elem), vr, value.to_vec())
    }

    fn next_element(tokens: &mut TokenReader<'_>) -> Token {
        match tokens.next_token().expect("token") {
            Some(token @ Token::Element { .. }) => token,
            other => panic!("expected an element token, got {other:?}"),
        }
    }

    #[test]
    fn yields_headers_then_values_with_offsets() {
        // Covers: REQ-PARSE-0005
        let elements = [
            element(0x0008, 0x0016, Vr::Ui, b"1.2.3\0"),
            element(0x0010, 0x0010, Vr::Pn, b"DOE^JOHN"),
            element(0x7FE0, 0x0010, Vr::Ob, &[0xAB; 6]),
        ];
        let bytes = encode_all(&elements);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);

        // (0008,0016): 8-byte short-form header + 6-byte value.
        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 0);
        assert_eq!(header.tag, Tag::new(0x0008, 0x0016));
        assert_eq!(header.length, Length::Defined(6));
        assert_eq!(tokens.read_value().expect("value"), b"1.2.3\0");

        // (0010,0010): starts right after, 8 + 8 bytes.
        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 14);
        assert_eq!(header.vr, Vr::Pn);
        assert_eq!(tokens.read_value().expect("value"), b"DOE^JOHN");

        // (7FE0,0010): long-form header of 12 bytes.
        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 30);
        assert_eq!(header.length, Length::Defined(6));
        assert_eq!(tokens.position(), 42);
        assert_eq!(tokens.read_value().expect("value"), &[0xAB; 6]);

        assert_eq!(tokens.next_token().expect("end"), None);
        assert_eq!(tokens.remaining(), 0);
    }

    #[test]
    fn implicit_vr_stream_resolves_vrs_and_offsets() {
        // Covers: REQ-ENC-0004, REQ-PARSE-0005
        // Hand-built Implicit VR LE: every header is tag + 4-byte length, 8 bytes.
        let mut bytes = Vec::new();
        for (tag, value) in [
            (Tag::new(0x0010, 0x0010), &b"DOE^JOHN"[..]),
            (Tag::new(0x0028, 0x0010), &[0x00, 0x02]),
            (Tag::new(0x7FE0, 0x0010), &[0xAB; 6]),
        ] {
            bytes.extend_from_slice(&tag.group.to_le_bytes());
            bytes.extend_from_slice(&tag.element.to_le_bytes());
            bytes.extend_from_slice(&u32::try_from(value.len()).expect("fits").to_le_bytes());
            bytes.extend_from_slice(value);
        }
        let mut tokens = TokenReader::new(&bytes, IMPLICIT);
        assert_eq!(tokens.transfer_syntax(), IMPLICIT);

        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 0);
        assert_eq!(header.vr, Vr::Pn);
        assert_eq!(header.length, Length::Defined(8));
        assert_eq!(tokens.read_value().expect("value"), b"DOE^JOHN");

        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 16);
        assert_eq!(header.vr, Vr::Us);

        let Token::Element { offset, header } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(offset, 26);
        assert_eq!(header.vr, Vr::Ow, "Pixel Data is OW under Implicit VR");
        assert_eq!(tokens.read_value().expect("value"), &[0xAB; 6]);
        assert_eq!(tokens.next_token().expect("end"), None);
    }

    #[test]
    fn unconsumed_value_is_skipped_by_next_token() {
        // Covers: REQ-PARSE-0005
        let bytes = encode_all(&[
            element(0x0010, 0x0010, Vr::Pn, b"DOE^JOHN"),
            element(0x0010, 0x0020, Vr::Lo, b"ID"),
        ]);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);

        next_element(&mut tokens);
        // Neither read nor skipped: the reader still moves on to the next element.
        let Token::Element { header, .. } = next_element(&mut tokens) else {
            unreachable!()
        };
        assert_eq!(header.tag, Tag::new(0x0010, 0x0020));
        tokens.skip_value().expect("skips");
        assert_eq!(tokens.read_value().expect("nothing pending"), b"");
        assert_eq!(tokens.next_token().expect("end"), None);
    }

    #[test]
    fn values_are_borrowed_from_the_input() {
        // Covers: REQ-PARSE-0005
        let bytes = encode_all(&[element(0x7FE0, 0x0010, Vr::Ob, &[1, 2, 3, 4])]);
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        next_element(&mut tokens);
        let value = tokens.read_value().expect("value");

        let input = bytes.as_ptr_range();
        assert!(
            input.contains(&value.as_ptr()),
            "value must alias the input"
        );
        assert_eq!(value, &bytes[12..16]);
    }

    #[test]
    fn base_offset_shifts_reported_offsets() {
        // Covers: REQ-PARSE-0005
        let bytes = encode_all(&[
            element(0x0010, 0x0010, Vr::Pn, b"DOE "),
            element(0x0010, 0x0020, Vr::Lo, b"ID"),
        ]);
        let mut tokens = TokenReader::with_base_offset(&bytes, EXPLICIT, 1000);
        assert_eq!(tokens.position(), 1000);
        assert_eq!(next_element(&mut tokens).offset(), 1000);
        assert_eq!(next_element(&mut tokens).offset(), 1012);
    }

    #[test]
    fn value_longer_than_input_fails_before_the_value_is_announced() {
        // Covers: REQ-PARSE-0005, REQ-PARSE-0006
        let mut bytes = encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE^JOHN")]);
        bytes.truncate(10); // header intact, value cut short
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        assert_eq!(tokens.next_token(), Err(DecodeError::UnexpectedEof));
    }

    #[test]
    fn truncated_header_is_an_error_not_end_of_input() {
        // Covers: REQ-PARSE-0005, REQ-PARSE-0006
        let bytes = encode_all(&[element(0x0010, 0x0010, Vr::Pn, b"DOE ")]);
        let mut tokens = TokenReader::new(&bytes[..5], EXPLICIT);
        assert_eq!(tokens.next_token(), Err(DecodeError::UnexpectedEof));
    }

    #[test]
    fn undefined_length_is_rejected_until_sequences_land() {
        // Covers: REQ-PARSE-0005
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0x7FE0_u16.to_le_bytes());
        bytes.extend_from_slice(&0x0010_u16.to_le_bytes());
        bytes.extend_from_slice(b"OB");
        bytes.extend_from_slice(&[0x00, 0x00]);
        bytes.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());
        let mut tokens = TokenReader::new(&bytes, EXPLICIT);
        assert_eq!(
            tokens.next_token(),
            Err(DecodeError::UndefinedLengthUnsupported)
        );
    }

    fn arb_element() -> impl Strategy<Value = DataElement> {
        (
            any::<u16>(),
            any::<u16>(),
            any::<bool>(),
            proptest::collection::vec(any::<u8>(), 0..64),
        )
            .prop_map(|(group, elem, long_form, mut value)| {
                if value.len() % 2 == 1 {
                    value.push(0);
                }
                let vr = if long_form { Vr::Ob } else { Vr::Lo };
                DataElement::new(Tag::new(group, elem), vr, value)
            })
    }

    proptest! {
        #[test]
        fn tokens_reproduce_the_encoded_elements_and_offsets(
            // Covers: REQ-PARSE-0005
            elements in proptest::collection::vec(arb_element(), 0..16),
        ) {
            let bytes = encode_all(&elements);
            let mut tokens = TokenReader::new(&bytes, EXPLICIT);

            let mut expected_offset = 0_u64;
            for element in &elements {
                let Some(Token::Element { offset, header }) = tokens.next_token()? else {
                    panic!("expected an element");
                };
                prop_assert_eq!(offset, expected_offset);
                prop_assert_eq!(header.tag, element.tag);
                prop_assert_eq!(header.vr, element.vr);
                let value_len = u32::try_from(element.value.len()).expect("fits");
                prop_assert_eq!(header.length, Length::Defined(value_len));
                prop_assert_eq!(tokens.read_value()?, element.value.as_slice());

                let header_len = if element.vr == Vr::Ob { 12 } else { 8 };
                expected_offset += header_len + u64::from(value_len);
                prop_assert_eq!(tokens.position(), expected_offset);
            }
            prop_assert_eq!(tokens.next_token()?, None);
        }

        #[test]
        fn skipping_and_reading_visit_the_same_offsets(
            // Covers: REQ-PARSE-0005
            elements in proptest::collection::vec(arb_element(), 0..16),
        ) {
            let bytes = encode_all(&elements);
            let mut reading = TokenReader::new(&bytes, EXPLICIT);
            let mut skipping = TokenReader::new(&bytes, EXPLICIT);
            loop {
                let (a, b) = (reading.next_token()?, skipping.next_token()?);
                prop_assert_eq!(a, b);
                if a.is_none() {
                    break;
                }
                reading.read_value()?;
                skipping.skip_value()?;
                prop_assert_eq!(reading.position(), skipping.position());
            }
        }
    }
}
