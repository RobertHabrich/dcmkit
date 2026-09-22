//! Encoding an in-memory data set back to a byte stream (PS3.5 §7.1, §7.5, Annex A.4).

use dicom_core::{Tag, Vr};
use dicom_encoding::{
    ElementHeader, EncodeError, EncodeOptions, Header, Length, RawElement, SequenceLength,
    TransferSyntax, encode_element, encode_element_header, encode_header, padding_for,
};
use dicom_object::{Dataset, EncapsulatedPixelData, Value};

/// The width of the 4-byte length field an item or a long-form element header ends with.
const LENGTH_FIELD: usize = 4;

/// Encodes `dataset` in `transfer_syntax`, appending to `out`. Inverse of the decoding side of
/// [`read_file`](crate::read_file).
///
/// Elements are written in ascending tag order, as [`Dataset`] iterates them (PS3.5 §7.1).
/// Sequences are descended into recursively and their items written in either length form,
/// as `options` says; encapsulated Pixel Data is written back as its offset table and fragments
/// (PS3.5 Annex A.4). Values are written as the data set holds them — little endian — and an
/// odd-length one is padded per its VR (PS3.5 §6.2).
///
/// This writes a bare data set: the Part-10 preamble and File Meta Information are the file
/// writer's business, and a deflated transfer syntax names the encoding of the bytes produced
/// here, which the file writer deflates (PS3.5 Annex A.5).
///
/// # Errors
/// Anything [`encode_element`] rejects — a value too long for its length field, an odd-length
/// value whose VR has no padding byte, or [`TransferSyntax::ExplicitVrBigEndian`], which is
/// retired and written by nothing — plus [`EncodeError::NotASequenceVr`] for an element that
/// holds items under a VR that cannot carry them, and [`EncodeError::ValueTooLong`] for a
/// sequence or item whose encoded content exceeds 4 GiB.
pub fn encode_dataset(
    dataset: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    for element in dataset {
        match &element.value {
            Value::Bytes(bytes) => {
                let raw = RawElement::new(element.tag, element.vr, &bytes[..]);
                encode_element(&raw, transfer_syntax, out)?;
            }
            Value::Sequence(items) => encode_sequence(
                element.tag,
                element.vr,
                items,
                transfer_syntax,
                options,
                out,
            )?,
            Value::Encapsulated(data) => {
                encode_encapsulated(element.tag, element.vr, data, transfer_syntax, out)?;
            }
        }
    }
    Ok(())
}

/// Encodes a sequence element and its items (PS3.5 §7.5.1, §7.5.2).
///
/// An element with VR UN that holds items is a sequence whose items are Implicit VR Little Endian
/// and which has no defined-length form (PS3.5 §6.2.2), so it is written with an undefined length
/// whatever `options` says — the shape a reader turns back into the same items.
fn encode_sequence(
    tag: Tag,
    vr: Vr,
    items: &[Dataset<'_>],
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    let (item_syntax, length_form) = match vr {
        Vr::Sq => (transfer_syntax, options.sequence_length),
        Vr::Un => (
            TransferSyntax::ImplicitVrLittleEndian,
            SequenceLength::Undefined,
        ),
        other => return Err(EncodeError::NotASequenceVr { vr: other.code() }),
    };

    match length_form {
        SequenceLength::Undefined => {
            encode_element_header(&undefined(tag, vr), transfer_syntax, out)?;
            for item in items {
                encode_item(item, item_syntax, options, length_form, out)?;
            }
            encode_header(&Header::SequenceDelimiter, transfer_syntax, out)?;
        }
        SequenceLength::Defined => {
            // SQ uses the long length form in every transfer syntax, so the length field is the
            // last four bytes of the header: write a placeholder and fill it in once the content
            // is encoded, rather than encoding the items into a buffer of their own.
            encode_element_header(&defined(tag, vr, 0), transfer_syntax, out)?;
            let content = backpatch_from(out);
            for item in items {
                encode_item(item, item_syntax, options, length_form, out)?;
            }
            content.finish(vr, out)?;
        }
    }
    Ok(())
}

/// Encodes one sequence item and the nested data set it holds (PS3.5 §7.5.1).
fn encode_item(
    item: &Dataset<'_>,
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
    length_form: SequenceLength,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    match length_form {
        SequenceLength::Undefined => {
            encode_header(&Header::Item(Length::Undefined), transfer_syntax, out)?;
            encode_dataset(item, transfer_syntax, options, out)?;
            encode_header(&Header::ItemDelimiter, transfer_syntax, out)?;
        }
        SequenceLength::Defined => {
            // An item header is tag plus a 4-byte length in every transfer syntax (Table 7.5-3).
            encode_header(&Header::Item(Length::Defined(0)), transfer_syntax, out)?;
            let content = backpatch_from(out);
            encode_dataset(item, transfer_syntax, options, out)?;
            // An item is not an element, so no VR names its limit; SQ names the field it shares.
            content.finish(Vr::Sq, out)?;
        }
    }
    Ok(())
}

/// Encodes encapsulated Pixel Data: an undefined-length element holding a Basic Offset Table item
/// and one item per fragment, closed by a Sequence Delimitation Item (PS3.5 Annex A.4,
/// Tables A.4-1 and A.4-2).
fn encode_encapsulated(
    tag: Tag,
    vr: Vr,
    data: &EncapsulatedPixelData<'_>,
    transfer_syntax: TransferSyntax,
    out: &mut Vec<u8>,
) -> Result<(), EncodeError> {
    encode_element_header(&undefined(tag, vr), transfer_syntax, out)?;

    // Basic Offset Table: 32-bit little-endian byte offsets, one per frame, or an empty item.
    let table_length = length_of(vr, data.offset_table.len() * 4)?;
    encode_header(
        &Header::Item(Length::Defined(table_length)),
        transfer_syntax,
        out,
    )?;
    for offset in &data.offset_table {
        out.extend_from_slice(&offset.to_le_bytes());
    }

    for fragment in &data.fragments {
        // A fragment is an octet stream and is padded to even length like OB (PS3.5 §7.1).
        let pad = padding_for(Vr::Ob, fragment.len())?;
        let length = length_of(vr, fragment.len() + usize::from(pad.is_some()))?;
        encode_header(&Header::Item(Length::Defined(length)), transfer_syntax, out)?;
        out.extend_from_slice(fragment);
        out.extend(pad);
    }

    encode_header(&Header::SequenceDelimiter, transfer_syntax, out)
}

/// A header whose length field is defined.
const fn defined(tag: Tag, vr: Vr, length: u32) -> ElementHeader {
    ElementHeader {
        tag,
        vr,
        length: Length::Defined(length),
    }
}

/// A header whose length field is undefined, closed by a delimitation item.
const fn undefined(tag: Tag, vr: Vr) -> ElementHeader {
    ElementHeader {
        tag,
        vr,
        length: Length::Undefined,
    }
}

/// `length` as a length field, or [`EncodeError::ValueTooLong`] if it does not fit one.
fn length_of(vr: Vr, length: usize) -> Result<u32, EncodeError> {
    u32::try_from(length).map_err(|_| EncodeError::ValueTooLong {
        vr: vr.code(),
        length,
    })
}

/// A length field written as a placeholder, to be filled in once its content is encoded.
struct Backpatch {
    /// Offset of the 4-byte length field in the output.
    length_at: usize,
}

/// Records the placeholder length field the last four bytes of `out` hold, and where its content
/// begins.
fn backpatch_from(out: &[u8]) -> Backpatch {
    Backpatch {
        length_at: out.len() - LENGTH_FIELD,
    }
}

impl Backpatch {
    /// Writes the byte count of everything appended since into the placeholder.
    fn finish(self, vr: Vr, out: &mut [u8]) -> Result<(), EncodeError> {
        let content = out.len() - (self.length_at + LENGTH_FIELD);
        let length = u32::try_from(content).map_err(|_| EncodeError::ValueTooLong {
            vr: vr.code(),
            length: content,
        })?;
        if length == u32::MAX {
            // A reader would take the filled-in field for an undefined length (PS3.5 §7.1.3).
            return Err(EncodeError::ValueTooLong {
                vr: vr.code(),
                length: content,
            });
        }
        out[self.length_at..self.length_at + LENGTH_FIELD].copy_from_slice(&length.to_le_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::encode_dataset;
    use crate::decode_dataset;
    use dicom_core::{Tag, Vr};
    use dicom_dictionary::tags;
    use dicom_encoding::{EncodeError, EncodeOptions, SequenceLength, TransferSyntax, implicit_vr};
    use dicom_object::{DataElement, Dataset, EncapsulatedPixelData, Value};
    use proptest::prelude::*;

    const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
    const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
    const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;

    const DEFINED: EncodeOptions = EncodeOptions::new();
    const UNDEFINED: EncodeOptions =
        EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);

    fn encode(
        set: &Dataset<'_>,
        ts: TransferSyntax,
        options: EncodeOptions,
    ) -> Result<Vec<u8>, EncodeError> {
        let mut out = Vec::new();
        encode_dataset(set, ts, options, &mut out)?;
        Ok(out)
    }

    /// Encodes and reads back, which must reproduce the data set.
    fn round_trip(set: &Dataset<'static>, ts: TransferSyntax, options: EncodeOptions) {
        let bytes = encode(set, ts, options).expect("encodes");
        let decoded = decode_dataset(&bytes, ts, 0).expect("decodes").into_owned();
        assert_eq!(&decoded, set, "{ts:?} / {:?}", options.sequence_length);
    }

    fn dataset(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
        let mut set = Dataset::new();
        for element in elements {
            set.insert(element);
        }
        set
    }

    fn patient_name() -> DataElement<'static> {
        DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec())
    }

    #[test]
    fn defined_sequence_length_counts_the_encoded_items() {
        // Covers: REQ-ENC-0013
        let item = dataset(vec![patient_name()]);
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![item],
        )]);
        let bytes = encode(&set, EXPLICIT, DEFINED).expect("encodes");

        // (0008,1140) SQ, two reserved bytes, then the 4-byte length of the item bytes.
        assert_eq!(&bytes[4..6], b"SQ");
        let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(
            length,
            bytes.len() - 12,
            "the length spans exactly the items"
        );
        // Item header (8) + the PN element (8 + 8); no delimiters in the defined form.
        assert_eq!(length, 8 + 16);
        assert!(!bytes.ends_with(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]));
        round_trip(&set, EXPLICIT, DEFINED);
    }

    #[test]
    fn undefined_sequence_length_uses_delimitation_items() {
        // Covers: REQ-ENC-0013
        let item = dataset(vec![patient_name()]);
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![item],
        )]);
        let bytes = encode(&set, EXPLICIT, UNDEFINED).expect("encodes");

        assert_eq!(&bytes[8..12], &0xFFFF_FFFF_u32.to_le_bytes(), "sequence");
        assert_eq!(&bytes[12..16], &[0xFE, 0xFF, 0x00, 0xE0], "item tag");
        assert_eq!(&bytes[16..20], &0xFFFF_FFFF_u32.to_le_bytes(), "item");
        // ... the PN element ... then an item delimiter and a sequence delimiter, both empty.
        assert_eq!(
            &bytes[bytes.len() - 16..],
            &[
                0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0, // Item Delimitation Item
                0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0, // Sequence Delimitation Item
            ]
        );
        round_trip(&set, EXPLICIT, UNDEFINED);
    }

    #[test]
    fn both_length_forms_read_back_as_the_same_data_set() {
        // Covers: REQ-ENC-0013
        let set = dataset(vec![
            patient_name(),
            DataElement::sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                vec![
                    dataset(vec![DataElement::bytes(
                        tags::REFERENCED_SOP_INSTANCE_UID,
                        Vr::Ui,
                        b"1.2.3\0".to_vec(),
                    )]),
                    dataset(vec![]),
                ],
            ),
        ]);
        for ts in [EXPLICIT, IMPLICIT] {
            let defined = encode(&set, ts, DEFINED).expect("encodes");
            let undefined = encode(&set, ts, UNDEFINED).expect("encodes");
            assert_ne!(defined, undefined, "the two forms differ on the wire");
            round_trip(&set, ts, DEFINED);
            round_trip(&set, ts, UNDEFINED);
        }
    }

    #[test]
    fn empty_sequence_round_trips_in_both_forms() {
        // Covers: REQ-ENC-0013
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![],
        )]);
        for ts in [EXPLICIT, IMPLICIT] {
            for options in [DEFINED, UNDEFINED] {
                round_trip(&set, ts, options);
            }
        }
        // A defined-length empty sequence is a bare header with a zero length.
        assert_eq!(
            encode(&set, EXPLICIT, DEFINED).expect("encodes"),
            [0x08, 0x00, 0x40, 0x11, b'S', b'Q', 0x00, 0x00, 0, 0, 0, 0]
        );
    }

    #[test]
    fn nested_sequences_round_trip() {
        // Covers: REQ-ENC-0013
        // Referenced Image Sequence > item > Referenced Series Sequence > item > UID.
        let inner = DataElement::sequence(
            tags::REFERENCED_SERIES_SEQUENCE,
            vec![dataset(vec![DataElement::bytes(
                tags::REFERENCED_SOP_INSTANCE_UID,
                Vr::Ui,
                b"9.9\0".to_vec(),
            )])],
        );
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![patient_name(), inner])],
        )]);
        for ts in [EXPLICIT, IMPLICIT] {
            for options in [DEFINED, UNDEFINED] {
                round_trip(&set, ts, options);
            }
        }
    }

    #[test]
    fn nested_defined_lengths_include_the_inner_sequence() {
        // Covers: REQ-ENC-0013
        // The outer length must span the inner sequence's header and content, not just its own
        // elements: a backpatched length that ignored the recursion would come out short.
        let inner_items = vec![dataset(vec![DataElement::bytes(
            tags::REFERENCED_SOP_INSTANCE_UID,
            Vr::Ui,
            b"9.9\0".to_vec(),
        )])];
        let inner = DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, inner_items);
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![inner])],
        )]);
        let bytes = encode(&set, EXPLICIT, DEFINED).expect("encodes");

        let outer_length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(outer_length, bytes.len() - 12);
        // outer item header (8) + inner SQ header (12) + inner item header (8) + UID (8 + 4).
        assert_eq!(outer_length, 8 + 12 + 8 + 12);
    }

    #[test]
    fn un_with_items_is_written_undefined_with_implicit_vr_items() {
        // Covers: REQ-ENC-0013, REQ-ENC-0011
        // PS3.5 §6.2.2: a UN of undefined length is a sequence whose items are Implicit VR LE.
        // It has no defined-length form, so the Defined option does not apply to it.
        let tag = Tag::new(0x0009, 0x1010);
        let item = dataset(vec![patient_name()]);
        let set = dataset(vec![DataElement::new(
            tag,
            Vr::Un,
            Value::Sequence(vec![item]),
        )]);

        for options in [DEFINED, UNDEFINED] {
            let bytes = encode(&set, EXPLICIT, options).expect("encodes");
            assert_eq!(&bytes[4..6], b"UN");
            assert_eq!(
                &bytes[8..12],
                &0xFFFF_FFFF_u32.to_le_bytes(),
                "always undefined"
            );
            // UN header (12) + item header (8), then the item's PN element: under Implicit VR
            // LE it is tag and a 4-byte length, with no VR field.
            assert_eq!(&bytes[12..16], &[0xFE, 0xFF, 0x00, 0xE0], "item tag");
            assert_eq!(&bytes[20..24], &[0x10, 0x00, 0x10, 0x00], "(0010,0010)");
            assert_eq!(
                &bytes[24..28],
                &8_u32.to_le_bytes(),
                "implicit length field"
            );
            assert_eq!(&bytes[28..36], b"DOE^JOHN");
            round_trip(&set, EXPLICIT, options);
        }
    }

    #[test]
    fn sequence_items_under_a_vr_that_cannot_hold_them_are_rejected() {
        // Covers: REQ-ENC-0013
        let set = dataset(vec![DataElement::new(
            tags::PATIENT_NAME,
            Vr::Pn,
            Value::Sequence(vec![dataset(vec![])]),
        )]);
        assert_eq!(
            encode(&set, EXPLICIT, DEFINED),
            Err(EncodeError::NotASequenceVr { vr: "PN" })
        );
    }

    #[test]
    fn big_endian_is_never_written() {
        // Covers: REQ-ENC-0005
        let set = dataset(vec![DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![dataset(vec![patient_name()])],
        )]);
        assert!(matches!(
            encode(&set, BIG_ENDIAN, DEFINED),
            Err(EncodeError::ReadOnlyTransferSyntax { .. })
        ));
    }

    #[test]
    fn encapsulated_pixel_data_round_trips_as_offset_table_and_fragments() {
        // Covers: REQ-ENC-0008
        let ts = TransferSyntax::from_uid(dicom_dictionary::uids::JPEG_BASELINE8_BIT)
            .expect("registered");
        let data = EncapsulatedPixelData::new(vec![0, 8], [vec![0xAB; 4], vec![0xCD; 2]]);
        let set = dataset(vec![DataElement::encapsulated_pixel_data(data)]);

        let bytes = encode(&set, ts, DEFINED).expect("encodes");
        assert_eq!(&bytes[4..6], b"OB");
        assert_eq!(&bytes[8..12], &0xFFFF_FFFF_u32.to_le_bytes(), "undefined");
        assert_eq!(
            &bytes[12..16],
            &[0xFE, 0xFF, 0x00, 0xE0],
            "offset table item"
        );
        assert_eq!(&bytes[16..20], &8_u32.to_le_bytes(), "two 32-bit offsets");
        assert_eq!(
            &bytes[bytes.len() - 8..],
            &[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0],
            "closed by a Sequence Delimitation Item"
        );
        round_trip(&set, ts, DEFINED);
    }

    /// A data set of `depth` nesting levels, each item holding one element and, above the last
    /// level, one more sequence.
    fn nested(depth: usize) -> Dataset<'static> {
        let mut set = dataset(vec![patient_name()]);
        for _ in 0..depth {
            set = dataset(vec![DataElement::sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                vec![set],
            )]);
        }
        set
    }

    #[test]
    fn deep_nesting_round_trips() {
        // Covers: REQ-ENC-0013
        let set = nested(24);
        for options in [DEFINED, UNDEFINED] {
            round_trip(&set, EXPLICIT, options);
        }
    }

    /// An arbitrary element value: even-length bytes, so padding does not change it.
    fn value_bytes() -> impl Strategy<Value = Vec<u8>> {
        proptest::collection::vec(any::<u8>(), 0..16).prop_map(|mut v| {
            if v.len() % 2 == 1 {
                v.push(0);
            }
            v
        })
    }

    /// Dictionary tags spanning the short and long length forms and both padding rules. Taking
    /// the VR from the dictionary is what lets a generated element survive an implicit-VR round
    /// trip, which does not write the VR (PS3.5 §7.1.3).
    const LEAF_TAGS: &[Tag] = &[
        tags::SPECIFIC_CHARACTER_SET,     // CS, short form, SPACE-padded
        tags::SOP_CLASS_UID,              // UI, short form, NULL-padded
        tags::STUDY_DATE,                 // DA, short form
        tags::PATIENT_NAME,               // PN, short form
        tags::SLICE_THICKNESS,            // DS, short form
        tags::FRAME_INCREMENT_POINTER,    // AT, short form
        tags::ROWS,                       // US, short form
        tags::COLUMNS,                    // US, short form
        tags::SMALLEST_IMAGE_PIXEL_VALUE, // US or SS, resolved to US
        tags::REAL_WORLD_VALUE_SLOPE,     // FD, short form
        tags::PIXEL_DATA,                 // OW, long form
    ];

    /// An arbitrary non-sequence element drawn from [`LEAF_TAGS`].
    fn leaf_element() -> impl Strategy<Value = DataElement<'static>> {
        (prop::sample::select(LEAF_TAGS), value_bytes()).prop_map(|(tag, value)| {
            let vr = implicit_vr(tag);
            assert!(vr != Vr::Sq && vr != Vr::Un, "{tag} is not a leaf");
            DataElement::bytes(tag, vr, value)
        })
    }

    /// An arbitrary data set, nested up to three sequence levels deep.
    fn arbitrary_dataset() -> impl Strategy<Value = Dataset<'static>> {
        let leaves = proptest::collection::vec(leaf_element(), 0..4).prop_map(dataset);
        leaves.prop_recursive(3, 16, 2, |inner| {
            (
                proptest::collection::vec(leaf_element(), 0..3),
                proptest::collection::vec(inner, 0..3),
            )
                .prop_map(|(elements, items)| {
                    let mut set = dataset(elements);
                    set.insert(DataElement::sequence(
                        tags::REFERENCED_IMAGE_SEQUENCE,
                        items,
                    ));
                    set
                })
        })
    }

    proptest! {
        #[test]
        fn nested_data_sets_round_trip_in_both_forms_and_both_transfer_syntaxes(
            // Covers: REQ-ENC-0013
            set in arbitrary_dataset(),
        ) {
            for ts in [EXPLICIT, IMPLICIT] {
                for options in [DEFINED, UNDEFINED] {
                    let mut bytes = Vec::new();
                    encode_dataset(&set, ts, options, &mut bytes).expect("encodes");
                    let decoded = decode_dataset(&bytes, ts, 0).expect("decodes");
                    prop_assert_eq!(&decoded, &set);
                }
            }
        }

        #[test]
        fn the_two_length_forms_agree_on_what_they_mean(
            // Covers: REQ-ENC-0013
            set in arbitrary_dataset(),
        ) {
            // Different bytes, same data set: the length form is a matter of encoding only.
            let defined = {
                let mut out = Vec::new();
                encode_dataset(&set, EXPLICIT, DEFINED, &mut out).expect("encodes");
                out
            };
            let undefined = {
                let mut out = Vec::new();
                encode_dataset(&set, EXPLICIT, UNDEFINED, &mut out).expect("encodes");
                out
            };
            prop_assert_eq!(
                decode_dataset(&defined, EXPLICIT, 0).expect("decodes"),
                decode_dataset(&undefined, EXPLICIT, 0).expect("decodes")
            );
        }
    }
}
