//! Transcoding among the uncompressed transfer syntaxes (REQ-PARSE-0010), and the Explicit VR Big
//! Endian writing it rests on (REQ-ENC-0016): values swapped by VR and otherwise untouched, what a
//! trip there and back keeps, the VRs a read of Implicit VR could not know, Group Lengths
//! recomputed, and what is refused.

use std::io::Cursor;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{
    EncodeError, EncodeOptions, SequenceLength, TransferSyntax, implicit_vr, inflate,
    uses_long_length_form,
};
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, DicomFile,
    EncapsulatedPixelData, FileMeta, TagPath, Value,
};
use dcmkit::parser::{
    DirectoryOffsetProblem, IllegalReason, Implementation, ReadOptions, TranscodeError, WriteError,
    WriteOptions, WriteWarningKind, Written, encode_dataset, read_file, read_file_from,
    read_file_with, transcode, transcode_dataset, write_file,
};
use proptest::prelude::*;

const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;
const ALL: [TransferSyntax; 4] = [IMPLICIT, EXPLICIT, BIG_ENDIAN, DEFLATED];
/// Everything but Implicit VR: the syntaxes that hold every VR.
const WITH_VRS: [TransferSyntax; 3] = [EXPLICIT, BIG_ENDIAN, DEFLATED];

const PASS: WriteOptions = WriteOptions::pass_through();

const PRIVATE_GROUP_LENGTH: Tag = Tag::new(0x0009, 0x0000);
const PRIVATE_CREATOR: Tag = Tag::new(0x0009, 0x0010);
const PRIVATE_VALUE: Tag = Tag::new(0x0009, 0x1001);
const PRIVATE_SEQUENCE: Tag = Tag::new(0x0009, 0x1002);

const PATIENT_GROUP_LENGTH: Tag = Tag::new(0x0010, 0x0000);
const SELECTOR_GROUP_LENGTH: Tag = Tag::new(0x0072, 0x0000);

/// The binary VRs, in a data element the dictionary gives that VR alone, with how wide a unit
/// of it is (PS3.5 Table 6.2-1), and OB and UN, which have no byte order.
const BY_VR: [(Tag, Vr, usize); 16] = [
    (tags::ROWS, Vr::Us, 2),
    (tags::SELECTOR_AT_VALUE, Vr::At, 2),
    (tags::SELECTOR_OB_VALUE, Vr::Ob, 1),
    (tags::SELECTOR_UN_VALUE, Vr::Un, 1),
    (tags::SELECTOR_OW_VALUE, Vr::Ow, 2),
    (tags::SELECTOR_OF_VALUE, Vr::Of, 4),
    (tags::SELECTOR_OD_VALUE, Vr::Od, 8),
    (tags::SELECTOR_FD_VALUE, Vr::Fd, 8),
    (tags::SELECTOR_OL_VALUE, Vr::Ol, 4),
    (tags::SELECTOR_FL_VALUE, Vr::Fl, 4),
    (tags::SELECTOR_UL_VALUE, Vr::Ul, 4),
    (tags::SELECTOR_US_VALUE, Vr::Us, 2),
    (tags::SELECTOR_SL_VALUE, Vr::Sl, 4),
    (tags::SELECTOR_SS_VALUE, Vr::Ss, 2),
    (tags::SELECTOR_OV_VALUE, Vr::Ov, 8),
    (tags::SELECTOR_SV_VALUE, Vr::Sv, 8),
];

/// One more of those: UV.
const UV: (Tag, Vr, usize) = (tags::SELECTOR_UV_VALUE, Vr::Uv, 8);

fn bytes(tag: Tag, vr: Vr, value: impl Into<Vec<u8>>) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.into())
}

fn set_of(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

fn patient_name() -> DataElement<'static> {
    bytes(tags::PATIENT_NAME, Vr::Pn, *b"DOE^JOHN")
}

fn rows() -> DataElement<'static> {
    bytes(tags::ROWS, Vr::Us, 512_u16.to_le_bytes())
}

/// A data set with what the File Meta Information copies, and `elements`.
fn instance(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = set_of(elements);
    set.insert(bytes(tags::SOP_CLASS_UID, Vr::Ui, *b"1.2.3\0"));
    set.insert(bytes(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3.4\0"));
    set
}

/// The bytes of a Part-10 file of `set` in `ts`, as a file from elsewhere would have them.
fn file_in(ts: TransferSyntax, set: &Dataset<'static>) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::default(), set.clone());
    write_file(&file, ts, PASS).expect("writes").bytes
}

/// `set`, in memory, declared as read from `ts`.
fn declared(ts: TransferSyntax, set: Dataset<'static>) -> DicomFile<'static> {
    let mut uid = ts.uid().as_bytes().to_vec();
    if uid.len() % 2 == 1 {
        uid.push(0);
    }
    let meta = FileMeta::new(set_of([bytes(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid)]));
    DicomFile::new(meta, set)
}

fn there(file: &[u8], to: TransferSyntax) -> Vec<u8> {
    let read = read_file(file).expect("reads");
    transcode(&read, to, PASS)
        .unwrap_or_else(|e| panic!("to {to:?}: {e}"))
        .bytes
}

/// What a file's data set is encoded as: what is before it, and its bytes, inflated if deflated.
/// A deflate stream is the compressor's choice (PS3.5 Annex A.5).
fn encoded(file: &[u8], ts: TransferSyntax) -> Vec<u8> {
    if !ts.is_deflated() {
        return file.to_vec();
    }
    let group = u32::from_le_bytes(file[140..144].try_into().expect("4 bytes"));
    let end = 144 + usize::try_from(group).expect("fits");
    let mut out = file[..end].to_vec();
    out.extend_from_slice(&inflate(&file[end..], usize::MAX).expect("inflates"));
    out
}

/// A value of `units` units of `width` bytes, no two bytes alike, little endian as a data set
/// holds it.
fn value_of(width: usize, units: usize) -> Vec<u8> {
    (0..width * units)
        .map(|i| u8::try_from(i + 1).expect("short"))
        .collect()
}

/// `value`, each unit of `width` bytes reversed, as big endian puts it on the wire. Written out
/// here rather than taken from the code under test.
fn reversed(value: &[u8], width: usize) -> Vec<u8> {
    value
        .chunks(width)
        .flat_map(|unit| unit.iter().rev().copied())
        .collect()
}

/// An element of `(tag, vr)` holding `value` as Explicit VR Big Endian encodes it (PS3.5 §7.1.2,
/// Annex A.3), `value` given as it is on the wire.
fn big_endian_element(tag: Tag, vr: Vr, wire: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&tag.group.to_be_bytes());
    out.extend_from_slice(&tag.element.to_be_bytes());
    out.extend_from_slice(vr.code().as_bytes());
    let length = u32::try_from(wire.len()).expect("short");
    if uses_long_length_form(vr) {
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&length.to_be_bytes());
    } else {
        let length = u16::try_from(length).expect("short");
        out.extend_from_slice(&length.to_be_bytes());
    }
    out.extend_from_slice(wire);
    out
}

// ---- Byte order, by VR ----

#[test]
fn the_table_of_vrs_is_what_the_dictionary_says() {
    // Covers: REQ-PARSE-0010
    // So that the same elements read back alike from every syntax, Implicit VR included.
    for (tag, vr, _) in BY_VR.iter().chain([&UV]) {
        assert_eq!(implicit_vr(*tag), *vr, "{tag}");
    }
}

#[test]
fn binary_values_are_swapped_by_vr_at_the_top_level() {
    // Covers: REQ-PARSE-0010, REQ-ENC-0016
    for (tag, vr, width) in BY_VR.iter().copied().chain([UV]) {
        let value = value_of(width, 2);
        let set = instance([bytes(tag, vr, value.clone())]);
        for source in [IMPLICIT, EXPLICIT, DEFLATED] {
            let out = there(&file_in(source, &set), BIG_ENDIAN);
            assert!(
                out.ends_with(&big_endian_element(tag, vr, &reversed(&value, width))),
                "{} from {source:?}",
                vr.code()
            );
            let back = read_file(&out).expect("reads");
            assert_eq!(
                back.dataset.get(tag).and_then(DataElement::value_bytes),
                Some(&value[..]),
                "{} reads back as it was",
                vr.code()
            );
        }
    }
}

#[test]
fn binary_values_are_swapped_by_vr_in_nested_sequences() {
    // Covers: REQ-PARSE-0010, REQ-ENC-0016
    for (tag, vr, width) in BY_VR.iter().copied().chain([UV]) {
        let value = value_of(width, 2);
        let inner = DataElement::sequence(
            tags::REFERENCED_SERIES_SEQUENCE,
            vec![set_of([bytes(tag, vr, value.clone())])],
        );
        let set = instance([DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![set_of([inner])],
        )]);
        // Defined lengths, so that the file ends with the element.
        let file = DicomFile::new(FileMeta::default(), set.clone());
        let written = write_file(&file, EXPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        let out = there(&written, BIG_ENDIAN);
        assert!(
            out.ends_with(&big_endian_element(tag, vr, &reversed(&value, width))),
            "{}",
            vr.code()
        );
        let back = read_file(&out).expect("reads");
        assert_eq!(back.dataset, set, "{}", vr.code());
    }
}

#[test]
fn big_endian_pixel_data_is_swapped_as_ow_and_kept_as_ob() {
    // Covers: REQ-PARSE-0010, REQ-ENC-0016
    let value = vec![1, 2, 3, 4, 5, 6];
    for (vr, wire) in [(Vr::Ow, vec![2, 1, 4, 3, 6, 5]), (Vr::Ob, value.clone())] {
        let set = instance([bytes(tags::PIXEL_DATA, vr, value.clone())]);
        let out = there(&file_in(EXPLICIT, &set), BIG_ENDIAN);
        assert!(
            out.ends_with(&big_endian_element(tags::PIXEL_DATA, vr, &wire)),
            "{}",
            vr.code()
        );
    }
    // Implicit VR reads it as OW (PS3.5 Annex A.1).
    let set = instance([bytes(tags::PIXEL_DATA, Vr::Ow, value)]);
    let out = there(&file_in(IMPLICIT, &set), BIG_ENDIAN);
    assert!(out.ends_with(&big_endian_element(
        tags::PIXEL_DATA,
        Vr::Ow,
        &[2, 1, 4, 3, 6, 5]
    )));
}

#[test]
fn a_big_endian_un_sequence_is_the_hand_encoding() {
    // Covers: REQ-ENC-0016, REQ-PARSE-0010
    // PS3.5 §6.2.2: the header in the outer syntax, the items and their delimiters Implicit VR
    // Little Endian. A big-endian element after it shows the stream going on in the outer one.
    let item = set_of([rows()]);
    let set = instance([
        DataElement::new(PRIVATE_SEQUENCE, Vr::Un, Value::Sequence(vec![item])),
        bytes(tags::STUDY_ID, Vr::Sh, *b"S1"),
    ]);
    let out = there(&file_in(EXPLICIT, &set), BIG_ENDIAN);
    let expected: &[u8] = &[
        0x00, 0x09, 0x10, 0x02, b'U', b'N', 0, 0, 0xFF, 0xFF, 0xFF,
        0xFF, // the UN, big endian
        0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF, // Item
        0x28, 0x00, 0x10, 0x00, 2, 0, 0, 0, 0x00, 0x02, // (0028,0010), Implicit VR LE
        0xFE, 0xFF, 0x0D, 0xE0, 0, 0, 0, 0, // Item Delimitation Item
        0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0, // Sequence Delimitation Item
        0x00, 0x20, 0x00, 0x10, b'S', b'H', 0, 2, b'S', b'1', // big endian again
    ];
    assert!(
        out.ends_with(expected),
        "got {:02X?}",
        &out[out.len() - expected.len()..]
    );
    assert_eq!(read_file(&out).expect("reads").dataset, set);
}

#[test]
fn a_big_endian_file_writes_back_as_it_was() {
    // Covers: REQ-ENC-0016
    let set = instance([
        rows(),
        patient_name(),
        bytes(tags::PIXEL_DATA, Vr::Ow, vec![1, 2, 3, 4]),
    ]);
    let file = file_in(BIG_ENDIAN, &set);
    let read = read_file(&file).expect("reads");
    assert_eq!(read.meta.transfer_syntax(), Some(BIG_ENDIAN));
    assert_eq!(read.dataset, set);
    assert_eq!(
        write_file(&read, BIG_ENDIAN, PASS).expect("writes").bytes,
        file
    );
}

// ---- Typed values ----

/// A data set of the elements whose VR Implicit VR recovers, at the top level and in an item.
fn typed() -> Dataset<'static> {
    let elements = || {
        [
            rows(),
            bytes(tags::SELECTOR_SS_VALUE, Vr::Ss, (-2_i16).to_le_bytes()),
            bytes(tags::SELECTOR_UL_VALUE, Vr::Ul, 70_000_u32.to_le_bytes()),
            bytes(tags::SELECTOR_SL_VALUE, Vr::Sl, (-70_000_i32).to_le_bytes()),
            bytes(tags::SELECTOR_FL_VALUE, Vr::Fl, 1.5_f32.to_le_bytes()),
            bytes(tags::SELECTOR_FD_VALUE, Vr::Fd, 2.5_f64.to_le_bytes()),
            bytes(tags::SELECTOR_UV_VALUE, Vr::Uv, u64::MAX.to_le_bytes()),
            bytes(tags::SELECTOR_SV_VALUE, Vr::Sv, i64::MIN.to_le_bytes()),
            bytes(tags::SELECTOR_AT_VALUE, Vr::At, [0x28, 0x00, 0x10, 0x00]),
            patient_name(),
        ]
    };
    instance(elements().into_iter().chain([DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![set_of(elements())],
    )]))
}

fn assert_typed(set: &Dataset<'_>, why: &str) {
    let get = |tag| set.get(tag).unwrap_or_else(|| panic!("{tag}: {why}"));
    assert_eq!(get(tags::ROWS).as_u16s().expect("US")[..], [512], "{why}");
    assert_eq!(
        get(tags::SELECTOR_SS_VALUE).as_i16s().expect("SS")[..],
        [-2],
        "{why}"
    );
    assert_eq!(
        get(tags::SELECTOR_UL_VALUE).as_u32s().expect("UL")[..],
        [70_000],
        "{why}"
    );
    assert_eq!(
        get(tags::SELECTOR_SL_VALUE).as_i32s().expect("SL")[..],
        [-70_000],
        "{why}"
    );
    assert_eq!(
        get(tags::SELECTOR_FL_VALUE).as_f32s().expect("FL")[..],
        [1.5],
        "{why}"
    );
    assert_eq!(
        get(tags::SELECTOR_FD_VALUE).as_f64s().expect("FD")[..],
        [2.5],
        "{why}"
    );
    assert_eq!(
        get(tags::SELECTOR_UV_VALUE).as_u64s().expect("UV")[..],
        [u64::MAX],
        "{why}"
    );
    assert_eq!(
        get(tags::SELECTOR_SV_VALUE).as_i64s().expect("SV")[..],
        [i64::MIN],
        "{why}"
    );
    assert_eq!(
        get(tags::SELECTOR_AT_VALUE).as_tags().expect("AT"),
        [tags::ROWS],
        "{why}"
    );
    assert_eq!(get(tags::PATIENT_NAME).text().expect("PN"), "DOE^JOHN");
}

#[test]
fn typed_values_are_equal_across_all_pairs() {
    // Covers: REQ-PARSE-0010
    let set = typed();
    for from in ALL {
        let file = file_in(from, &set);
        for to in ALL {
            let out = there(&file, to);
            let read = read_file(&out).expect("reads");
            assert_eq!(
                read.meta.transfer_syntax(),
                Some(to),
                "(0002,0010) rewritten"
            );
            let why = format!("{from:?} to {to:?}");
            assert_typed(&read.dataset, &why);
            assert_typed(
                read.dataset
                    .item(tags::REFERENCED_IMAGE_SEQUENCE, 0)
                    .expect("the item"),
                &why,
            );
            assert_eq!(read.dataset, set, "{why}");
        }
    }
}

// ---- What a round trip keeps ----

/// `file`, in `from`, taken to `to` and back.
fn trip(file: &[u8], from: TransferSyntax, to: TransferSyntax) -> Vec<u8> {
    there(&there(file, to), from)
}

/// Asserts that `theirs` and `ours` hold the same tags in the same order, and the same value bytes
/// at every depth, leaving their VRs out of it, and a Group Length's value, which describes the
/// encoding.
fn assert_same_values(theirs: &Dataset<'_>, ours: &Dataset<'_>) {
    let a: Vec<_> = theirs.iter().map(|element| element.tag).collect();
    let b: Vec<_> = ours.iter().map(|element| element.tag).collect();
    assert_eq!(a, b, "tags and order");
    for (x, y) in theirs.iter().zip(ours) {
        match (&x.value, &y.value) {
            (Value::Bytes(_), Value::Bytes(_)) if x.tag.is_group_length() => {}
            (Value::Bytes(p), Value::Bytes(q)) => assert_eq!(p, q, "{}", x.tag),
            (Value::Sequence(p), Value::Sequence(q)) => {
                assert_eq!(p.len(), q.len(), "{}", x.tag);
                for (p, q) in p.iter().zip(q) {
                    assert_same_values(p, q);
                }
            }
            other => panic!("{}: {other:?}", x.tag),
        }
    }
}

#[test]
fn explicit_through_implicit_and_back_keeps_what_the_requirement_says() {
    // Covers: REQ-PARSE-0010
    // Every VR Implicit VR cannot recover (PS3.5 §7.1.3): a private any-VR to UN, a private
    // sequence of defined length to UN items, OB to OW, an SS that no Pixel Representation selects
    // to US, a UN of a known tag to the dictionary's VR, and a group length that changes with the
    // header widths.
    let private_item = set_of([rows(), patient_name()]);
    let set = instance([
        bytes(PRIVATE_CREATOR, Vr::Lo, *b"ACME 1.0"),
        bytes(PRIVATE_VALUE, Vr::Fl, 1.5_f32.to_le_bytes()),
        DataElement::sequence(PRIVATE_SEQUENCE, vec![private_item])
            .with_sequence_length(Some(SequenceLength::Defined)),
        bytes(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Ss, [0xFE, 0xFF]),
        bytes(tags::PATIENT_ID, Vr::Un, *b"P1"),
        bytes(tags::PIXEL_DATA, Vr::Ob, vec![1, 2, 3, 4]),
    ]);
    for source in WITH_VRS {
        let file = file_in(source, &set);
        let read = read_file(&file).expect("reads");
        let through = there(&file, IMPLICIT);
        assert_same_values(&read.dataset, &read_file(&through).expect("reads").dataset);

        let back = there(&through, source);
        let read_back = read_file(&back).expect("reads back");
        assert_same_values(&read.dataset, &read_back.dataset);

        // The VRs went the way Implicit VR takes them.
        let vr = |tag| read_back.dataset.get(tag).expect("present").vr;
        assert_eq!(vr(PRIVATE_VALUE), Vr::Un);
        assert_eq!(vr(PRIVATE_SEQUENCE), Vr::Un, "items, not an opaque value");
        assert_eq!(vr(tags::SMALLEST_IMAGE_PIXEL_VALUE), Vr::Us);
        assert_eq!(vr(tags::PATIENT_ID), Vr::Lo);
        assert_eq!(vr(tags::PIXEL_DATA), Vr::Ow);
        let items = read_back
            .dataset
            .get(PRIVATE_SEQUENCE)
            .and_then(DataElement::items)
            .expect("reads back as items");
        assert_eq!(items[0].get(tags::ROWS).expect("nested").vr, Vr::Us);

        // Byte-identical from the second trip on.
        assert_eq!(
            encoded(&trip(&back, source, IMPLICIT), source),
            encoded(&back, source),
            "{source:?}"
        );
    }
}

#[test]
fn a_private_defined_length_sequence_takes_an_undefined_length_in_implicit_vr() {
    // Covers: REQ-PARSE-0010
    let item = set_of([rows()]);
    let set = instance([DataElement::sequence(PRIVATE_SEQUENCE, vec![item])
        .with_sequence_length(Some(SequenceLength::Defined))]);
    let out = there(&file_in(EXPLICIT, &set), IMPLICIT);
    // The tag and an undefined length, then the item in the form it was in.
    let expected: &[u8] = &[
        0x09, 0x00, 0x02, 0x10, 0xFF, 0xFF, 0xFF, 0xFF, //
        0xFE, 0xFF, 0x00, 0xE0, 10, 0, 0, 0, // Item, of 10 bytes
        0x28, 0x00, 0x10, 0x00, 2, 0, 0, 0, 0x00, 0x02, //
        0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0,
    ];
    assert!(out.ends_with(expected), "{:02X?}", &out[out.len() - 34..]);
    // Plain writing writes what the model says, with nothing to read it back as items.
    let read = read_file(&file_in(EXPLICIT, &set))
        .expect("reads")
        .into_owned();
    let plain = write_file(&read, IMPLICIT, PASS).expect("writes").bytes;
    let plain = read_file(&plain).expect("reads");
    assert!(matches!(
        plain.dataset.get(PRIVATE_SEQUENCE).expect("present").value,
        Value::Bytes(_)
    ));
}

#[test]
fn a_sequence_with_a_dictionary_sq_tag_keeps_its_form_in_implicit_vr() {
    // Covers: REQ-PARSE-0010
    for form in [SequenceLength::Defined, SequenceLength::Undefined] {
        let set = instance([DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![set_of([rows()])],
        )
        .with_sequence_length(Some(form))]);
        let out = there(&file_in(EXPLICIT, &set), IMPLICIT);
        let read = read_file(&out).expect("reads");
        assert_eq!(
            read.dataset
                .get(tags::REFERENCED_IMAGE_SEQUENCE)
                .expect("present")
                .sequence_length(),
            Some(form)
        );
    }
}

#[test]
fn the_preamble_and_identity_go_by_the_options() {
    // Covers: REQ-PARSE-0010, REQ-PARSE-0011
    let read = {
        let meta = FileMeta::new(set_of([bytes(
            tags::IMPLEMENTATION_CLASS_UID,
            Vr::Ui,
            *b"1.2.3.4\0",
        )]));
        let mut preamble = [0; 128];
        preamble[0] = 0x7F;
        let file = DicomFile::new(meta, instance([rows()])).with_preamble(preamble);
        let written = write_file(&file, EXPLICIT, PASS).expect("writes").bytes;
        read_file(&written).expect("reads").into_owned()
    };
    let class_uid = |file: &[u8]| {
        let read = read_file(file).expect("reads");
        let element = read.meta.elements().get(tags::IMPLEMENTATION_CLASS_UID);
        element
            .and_then(DataElement::value_bytes)
            .expect("present")
            .to_vec()
    };
    let kept = transcode(&read, BIG_ENDIAN, PASS)
        .expect("transcodes")
        .bytes;
    assert_eq!(kept[0], 0x7F);
    assert_eq!(class_uid(&kept), b"1.2.3.4\0");

    let stamped = transcode(&read, BIG_ENDIAN, WriteOptions::new())
        .expect("transcodes")
        .bytes;
    assert_eq!(stamped[0], 0);
    assert!(class_uid(&stamped).starts_with(Implementation::LIBRARY.class_uid().as_bytes()));
}

#[test]
fn uniform_lengths_are_written_as_the_options_say() {
    // Covers: REQ-PARSE-0010
    let set =
        instance([
            DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![set_of([rows()])])
                .with_sequence_length(Some(SequenceLength::Defined)),
        ]);
    let read = read_file(&file_in(EXPLICIT, &set))
        .expect("reads")
        .into_owned();
    let undefined = WriteOptions::new()
        .with_encoding(EncodeOptions::new().with_sequence_length(SequenceLength::Undefined));
    let out = transcode(&read, BIG_ENDIAN, undefined)
        .expect("transcodes")
        .bytes;
    let again = read_file(&out).expect("reads");
    assert_eq!(
        again
            .dataset
            .get(tags::REFERENCED_IMAGE_SEQUENCE)
            .expect("present")
            .sequence_length(),
        Some(SequenceLength::Undefined)
    );
}

// ---- VRs from Implicit VR ----

/// An element whose entry lists exactly `US or SS`.
fn smallest(value: i16) -> DataElement<'static> {
    bytes(
        tags::SMALLEST_IMAGE_PIXEL_VALUE,
        Vr::Us,
        value.to_le_bytes(),
    )
}

fn pixel_representation(value: u16) -> DataElement<'static> {
    bytes(tags::PIXEL_REPRESENTATION, Vr::Us, value.to_le_bytes())
}

fn smallest_vr(set: &Dataset<'_>) -> Vr {
    set.get(tags::SMALLEST_IMAGE_PIXEL_VALUE)
        .expect("present")
        .vr
}

#[test]
fn us_or_ss_goes_by_the_pixel_representation() {
    // Covers: REQ-PARSE-0010
    for (representation, expected) in [(Some(1), Vr::Ss), (Some(0), Vr::Us), (None, Vr::Us)] {
        let mut set = instance([smallest(-2)]);
        if let Some(representation) = representation {
            set.insert(pixel_representation(representation));
        }
        for to in WITH_VRS {
            let out = there(&file_in(IMPLICIT, &set), to);
            let read = read_file(&out).expect("reads");
            let element = read
                .dataset
                .get(tags::SMALLEST_IMAGE_PIXEL_VALUE)
                .expect("present");
            assert_eq!(element.vr, expected, "{representation:?} to {to:?}");
            assert_eq!(element.value_bytes(), Some(&[0xFE, 0xFF][..]), "untouched");
            if expected == Vr::Ss {
                assert_eq!(element.as_i16s().expect("SS")[..], [-2]);
            }
        }
    }
}

#[test]
fn us_or_ss_looks_in_the_nearest_enclosing_data_set_first() {
    // Covers: REQ-PARSE-0010
    let in_item = |representation: Option<u16>| {
        let mut item = set_of([smallest(-2)]);
        if let Some(representation) = representation {
            item.insert(pixel_representation(representation));
        }
        item
    };
    let nested = |top: Option<u16>, items: Vec<Dataset<'static>>| {
        let mut set = instance([DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            items,
        )]);
        if let Some(top) = top {
            set.insert(pixel_representation(top));
        }
        set
    };
    for (top, item, expected) in [
        (Some(1), None, Vr::Ss),    // inherited
        (Some(1), Some(0), Vr::Us), // the item's own comes first
        (Some(0), Some(1), Vr::Ss), // the item's own comes first
        (None, Some(1), Vr::Ss),    // only the item says
        (Some(0), None, Vr::Us),    // inherited
        (None, None, Vr::Us),       // nobody says
    ] {
        let set = nested(top, vec![in_item(item)]);
        let out = there(&file_in(IMPLICIT, &set), EXPLICIT);
        let read = read_file(&out).expect("reads");
        let item_read = read
            .dataset
            .item(tags::REFERENCED_IMAGE_SEQUENCE, 0)
            .expect("the item");
        assert_eq!(smallest_vr(item_read), expected, "{top:?} / {item:?}");
    }

    // Item by item: a sibling's says nothing about the next one.
    let set = nested(None, vec![in_item(Some(1)), in_item(None)]);
    let out = there(&file_in(IMPLICIT, &set), EXPLICIT);
    let read = read_file(&out).expect("reads");
    for (index, expected) in [(0, Vr::Ss), (1, Vr::Us)] {
        let item_read = read
            .dataset
            .item(tags::REFERENCED_IMAGE_SEQUENCE, index)
            .expect("the item");
        assert_eq!(smallest_vr(item_read), expected, "item {index}");
    }

    // And what an item says stops there.
    let set = {
        let mut set = nested(None, vec![in_item(Some(1))]);
        set.insert(smallest(-2));
        set
    };
    let out = there(&file_in(IMPLICIT, &set), EXPLICIT);
    assert_eq!(
        smallest_vr(&read_file(&out).expect("reads").dataset),
        Vr::Us
    );
}

#[test]
fn refinements_are_for_implicit_sources_and_transcoding_only() {
    // Covers: REQ-PARSE-0010
    let set = instance([smallest(-2), pixel_representation(1)]);

    // An explicit US is what the file says.
    for source in WITH_VRS {
        let out = there(&file_in(source, &set), EXPLICIT);
        assert_eq!(
            smallest_vr(&read_file(&out).expect("reads").dataset),
            Vr::Us
        );
    }

    // Writing it plainly gives the VR the data set has: US here, and SS as read from Implicit VR.
    let plain = file_in(EXPLICIT, &set);
    assert_eq!(
        smallest_vr(&read_file(&plain).expect("reads").dataset),
        Vr::Us
    );
    let file = file_in(IMPLICIT, &set);
    let read = read_file(&file).expect("reads");
    assert_eq!(smallest_vr(&read.dataset), Vr::Ss);
    let plain = write_file(&read, EXPLICIT, PASS).expect("writes").bytes;
    assert_eq!(
        smallest_vr(&read_file(&plain).expect("reads").dataset),
        Vr::Ss
    );

    // A VR someone set on purpose, in a data set declared Implicit VR, stays.
    let mut set = instance([pixel_representation(1)]);
    set.insert(bytes(tags::LUT_DATA, Vr::Ow, vec![1, 2]));
    let out = transcode(&declared(IMPLICIT, set), EXPLICIT, PASS)
        .expect("transcodes")
        .bytes;
    let read = read_file(&out).expect("reads");
    assert_eq!(
        read.dataset.get(tags::LUT_DATA).expect("present").vr,
        Vr::Ow
    );
}

#[test]
fn a_long_value_takes_the_vr_it_lists_with_a_long_length_form() {
    // Covers: REQ-PARSE-0010
    // Under Miri one tag and the two lengths on either side of the limit, to the targets.
    for &tag in sized(
        &[tags::LUT_DATA, tags::GRAY_LOOKUP_TABLE_DATA],
        &[tags::LUT_DATA],
    ) {
        let value = long_value;
        for (len, expected) in [(65_534, Vr::Us), (65_536, Vr::Ow)] {
            let set = instance([bytes(tag, implicit_vr(tag), value(len))]);
            let file = file_in(IMPLICIT, &set);
            for to in WITH_VRS {
                let out = there(&file, to);
                let read = read_file(&out).expect("reads");
                let element = read.dataset.get(tag).expect("present");
                assert_eq!(element.vr, expected, "{tag}, {len} bytes, to {to:?}");
                assert_eq!(element.value_bytes(), Some(&value(len)[..]), "untouched");
                // And home again, byte for byte.
                assert_eq!(there(&out, IMPLICIT), file, "{tag}, {len} bytes, to {to:?}");
            }
        }
    }
}

// ---- UN for a long value ----

/// The longest value of a VR with a 16-bit length field (PS3.5 §6.2.2).
const LONGEST: usize = 65_534;

/// `len` bytes that differ from their neighbors, so that a swap shows; none is a NUL or a space.
/// Copied by the block rather than computed byte by byte, which takes seconds under Miri.
fn long_value(len: usize) -> Vec<u8> {
    let mut value = b"ABCDEFGHIJKLMNOPQRSTUVW".repeat(len.div_ceil(23));
    value.truncate(len);
    value
}

/// The cases of a test of long values: `all`, or `miri`, which has to do under Miri. A value here
/// takes 64 KiB, since the limit is what is tested, so the number of them is what can shrink.
fn sized<'c, T>(all: &'c [T], miri: &'c [T]) -> &'c [T] {
    if cfg!(miri) { miri } else { all }
}

/// A Relabelled warning as the tests compare it: at `tag` in the items `items`, the VR it had.
fn relabelled(items: &[(Tag, usize)], tag: Tag, vr: Vr) -> (TagPath, WriteWarningKind) {
    let path = TagPath::from_element_path(items, tag);
    (path, WriteWarningKind::Relabelled { vr })
}

/// The warnings of `written`, as the tests compare them.
fn noted(written: &Written) -> Vec<(TagPath, WriteWarningKind)> {
    written
        .warnings
        .iter()
        .map(|warning| (warning.path.clone(), warning.kind))
        .collect()
}

/// `set`, read from Implicit VR, converted to `to` by both functions, which have to agree on the
/// data set and on the warnings.
fn from_implicit(
    set: &Dataset<'static>,
    to: TransferSyntax,
    options: WriteOptions,
) -> Result<Written, TranscodeError> {
    let whole = transcode(&declared(IMPLICIT, set.clone()), to, options);
    let bare = transcode_dataset(set, IMPLICIT, to, options);
    match (&whole, &bare) {
        (Ok(whole), Ok(bare)) => {
            assert_eq!(whole.bytes[meta_end(&whole.bytes)..], bare.bytes, "{to:?}");
            assert_eq!(whole.warnings, bare.warnings, "{to:?}");
        }
        (whole, bare) => assert_eq!(whole, bare, "{to:?}"),
    }
    whole
}

/// The refusal of a value of `length` bytes and VR `vr`.
fn too_long(vr: &'static str, length: usize) -> TranscodeError {
    TranscodeError::Write(WriteError::Encode(EncodeError::ValueTooLong { vr, length }))
}

#[test]
fn a_long_value_with_no_long_form_to_take_is_written_as_un() {
    // Covers: REQ-PARSE-0010
    // US or SS lists no long form; a single short-form VR has nothing else to go to.
    let elements = [
        (tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Us),
        (tags::SELECTOR_AT_VALUE, Vr::At),
        (tags::SELECTOR_FD_VALUE, Vr::Fd),
        (tags::PATIENT_NAME, Vr::Pn),
        (tags::SELECTOR_DS_VALUE, Vr::Ds),
        (PATIENT_GROUP_LENGTH, Vr::Ul),
    ];
    for &(tag, vr) in sized(&elements, &elements[..1]) {
        let fits = instance([bytes(tag, vr, long_value(LONGEST))]);
        let long = instance([bytes(tag, vr, long_value(LONGEST + 2))]);
        for &to in sized(&WITH_VRS, &[BIG_ENDIAN]) {
            // Swapping 32767 words three times takes a minute under Miri; the test of the length
            // that counts has a value that fits there.
            if !cfg!(miri) {
                let written = from_implicit(&fits, to, PASS).expect("converts");
                assert_eq!(noted(&written), [], "{tag} to {to:?}");
                let read = read_file(&written.bytes).expect("reads");
                assert_eq!(read.dataset.get(tag).expect("present").vr, vr);
            }

            let written = from_implicit(&long, to, PASS).expect("converts");
            assert_eq!(noted(&written), [relabelled(&[], tag, vr)], "{to:?}");
            let read = read_file(&written.bytes).expect("reads");
            let element = read.dataset.get(tag).expect("present");
            assert_eq!(element.vr, Vr::Un, "{tag} to {to:?}");
            assert_eq!(element.value_bytes(), Some(&long_value(LONGEST + 2)[..]));

            // On the wire, last in the data set: a 32-bit length, and the value little endian in
            // any target.
            let (group, number) = (tag.group, tag.element);
            let mut wire = Vec::new();
            if to == BIG_ENDIAN {
                wire.extend(group.to_be_bytes());
                wire.extend(number.to_be_bytes());
                wire.extend([b'U', b'N', 0, 0, 0x00, 0x01, 0x00, 0x00]);
            } else {
                wire.extend(group.to_le_bytes());
                wire.extend(number.to_le_bytes());
                wire.extend([b'U', b'N', 0, 0, 0x00, 0x00, 0x01, 0x00]);
            }
            wire.extend(long_value(LONGEST + 2));
            let out = encoded(&written.bytes, to);
            assert!(out.ends_with(&wire), "{tag}, {to:?}");

            // And home again, byte for byte.
            let file = file_in(IMPLICIT, &long);
            assert_eq!(trip(&file, IMPLICIT, to), file, "{tag} by {to:?}");
        }
        // Implicit VR has 32 bits of length for it.
        let written = from_implicit(&long, IMPLICIT, PASS).expect("converts");
        assert_eq!(noted(&written), []);
    }
}

#[test]
fn the_vr_reported_is_the_one_that_would_have_been_written() {
    // Covers: REQ-PARSE-0010
    let tag = tags::SMALLEST_IMAGE_PIXEL_VALUE;
    let long = bytes(tag, Vr::Us, long_value(LONGEST + 2));
    let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
    let set = instance([
        pixel_representation(1),
        long.clone(),
        DataElement::sequence(sequence, vec![set_of([long])]),
    ]);
    let written = from_implicit(&set, EXPLICIT, PASS).expect("converts");
    assert_eq!(
        noted(&written),
        [
            relabelled(&[(sequence, 0)], tag, Vr::Ss),
            relabelled(&[], tag, Vr::Ss)
        ]
    );
    assert_eq!(
        written.warnings[1].to_string(),
        "(0028,0106): relabelled: VR SS written as UN, its value being longer than 65534 bytes \
         (PS3.5 §6.2.2)"
    );
}

#[test]
fn the_length_that_counts_is_the_one_padded_as_its_own_vr() {
    // Covers: REQ-PARSE-0010
    let elements = [
        (tags::PATIENT_NAME, Vr::Pn, b' '),
        (tags::SOP_INSTANCE_UID, Vr::Ui, 0),
    ];
    for &(tag, vr, pad) in sized(&elements, &elements[..1]) {
        for (len, expected) in [
            (LONGEST - 1, vr),
            (LONGEST, vr),
            (LONGEST + 1, Vr::Un),
            (LONGEST + 2, Vr::Un),
        ] {
            let set = set_of([bytes(tag, vr, long_value(len))]);
            let straight = transcode_dataset(&set, IMPLICIT, IMPLICIT, PASS).expect("converts");
            for &to in sized(&WITH_VRS, &[EXPLICIT]) {
                let written = transcode_dataset(&set, IMPLICIT, to, PASS).expect("converts");
                let why = format!("{len} bytes of {vr} to {to:?}");
                // Behind a File Meta Information of its own, whose UIDs are short.
                let mut file = file_in(to, &instance([]));
                file.truncate(meta_end(&file));
                file.extend_from_slice(&written.bytes);
                let read = read_file(&file).expect("reads");
                let element = read.dataset.get(tag).expect("present");
                assert_eq!(element.vr, expected, "{why}");
                assert_eq!(written.warnings.len(), usize::from(expected == Vr::Un));
                let mut value = long_value(len);
                if len % 2 == 1 {
                    value.push(pad);
                }
                assert_eq!(element.value_bytes(), Some(&value[..]), "{why}");
                let back = transcode_dataset(&read.dataset, to, IMPLICIT, PASS).expect("back");
                assert_eq!(back.bytes, straight.bytes, "{why}");
            }
        }
    }
    // No padding byte: not made even as a UN would be.
    let set = instance([bytes(tags::ROWS, Vr::Us, long_value(LONGEST + 1))]);
    for &to in sized(&ALL, &[EXPLICIT]) {
        assert_eq!(
            from_implicit(&set, to, PASS),
            Err(TranscodeError::Write(WriteError::Encode(
                EncodeError::OddLengthValue {
                    vr: "US",
                    length: LONGEST + 1
                }
            ))),
            "{to:?}"
        );
    }
}

#[test]
fn the_lengths_around_a_relabelled_element_count_its_long_header() {
    // Covers: REQ-PARSE-0010
    let long = LONGEST + 2;
    let ds = || bytes(tags::SELECTOR_DS_VALUE, Vr::Ds, long_value(long));
    let group = || {
        [
            group_length(SELECTOR_GROUP_LENGTH, 1),
            ds(),
            bytes(tags::SELECTOR_US_VALUE, Vr::Us, vec![5, 6]),
        ]
    };
    let (outer, inner) = (
        tags::REFERENCED_SERIES_SEQUENCE,
        tags::REFERENCED_IMAGE_SEQUENCE,
    );
    let depth_one = set_of(
        group()
            .into_iter()
            .chain([DataElement::sequence(inner, vec![set_of(group())]), rows()]),
    );
    let set = instance(
        group()
            .into_iter()
            .chain([DataElement::sequence(outer, vec![set_of([]), depth_one])]),
    );
    let explicit = u32::try_from((12 + long) + (8 + 2)).expect("fits");
    let implicit = u32::try_from((8 + long) + (8 + 2)).expect("fits");
    let forms = [SequenceLength::Defined, SequenceLength::Undefined];
    for &form in sized(&forms, &forms[..1]) {
        let encoding = EncodeOptions::new().with_sequence_length(form);
        let options = WriteOptions::new().with_encoding(encoding);
        for &to in sized(&ALL, &[BIG_ENDIAN]) {
            let written = from_implicit(&set, to, options).expect("converts");
            // It reads back only if the lengths of the sequences and items hold.
            let read = read_file(&written.bytes).expect("reads");
            let one = read.dataset.item(outer, 1).expect("depth one");
            let two = one.item(inner, 0).expect("depth two");
            let expected = if to.is_explicit_vr() {
                explicit
            } else {
                implicit
            };
            for at in [&read.dataset, one, two] {
                assert_eq!(declared_group_length(at, SELECTOR_GROUP_LENGTH), expected);
            }
            assert_same_but_group_lengths(&set, &read.dataset);
            let paths = [
                relabelled(&[(outer, 1), (inner, 0)], tags::SELECTOR_DS_VALUE, Vr::Ds),
                relabelled(&[(outer, 1)], tags::SELECTOR_DS_VALUE, Vr::Ds),
                relabelled(&[], tags::SELECTOR_DS_VALUE, Vr::Ds),
            ];
            let paths = if to.is_explicit_vr() { &paths[..] } else { &[] };
            assert_eq!(noted(&written), paths, "{form:?} to {to:?}");
        }
    }
}

/// Asserts that `theirs` and `ours` hold the same tags and values, Group Lengths not compared.
fn assert_same_but_group_lengths(theirs: &Dataset<'_>, ours: &Dataset<'_>) {
    assert_eq!(theirs.iter().count(), ours.iter().count());
    for (a, b) in theirs.iter().zip(ours) {
        assert_eq!(a.tag, b.tag);
        match (a.items(), b.items()) {
            (Some(x), Some(y)) => {
                assert_eq!(x.len(), y.len(), "{}", a.tag);
                for (x, y) in x.iter().zip(y) {
                    assert_same_but_group_lengths(x, y);
                }
            }
            _ if a.tag.is_group_length() => {}
            _ => assert!(a.value_bytes() == b.value_bytes(), "{}", a.tag),
        }
    }
}

#[test]
fn a_long_value_in_the_items_of_a_un_stays_as_it_is() {
    // Covers: REQ-PARSE-0010
    // They are Implicit VR in any target, with 32 bits of length (PS3.5 §6.2.2), also in a
    // sequence inside.
    let long = || bytes(tags::PATIENT_NAME, Vr::Pn, long_value(LONGEST + 2));
    let item = set_of([long(), nested(long())]);
    let set = instance([DataElement::new(
        PRIVATE_SEQUENCE,
        Vr::Un,
        Value::Sequence(vec![item]),
    )]);
    for &to in sized(&ALL, &[BIG_ENDIAN]) {
        let written = from_implicit(&set, to, PASS).expect("converts");
        assert_eq!(noted(&written), [], "{to:?}");
        let read = read_file(&written.bytes).expect("reads");
        let item = read.dataset.item(PRIVATE_SEQUENCE, 0).expect("the item");
        let element = item.get(tags::PATIENT_NAME).expect("present");
        assert_eq!(element.vr, Vr::Pn, "{to:?}");
        assert_same_values(&set, &read.dataset);
    }
}

#[test]
fn a_long_value_of_a_long_form_vr_is_not_reported() {
    // Covers: REQ-PARSE-0010
    // UN from the read, for a private and an unknown tag, and the long form the dictionary lists.
    let long = |tag| bytes(tag, implicit_vr(tag), long_value(LONGEST + 2));
    let set = instance([
        long(PRIVATE_VALUE),
        long(Tag::new(0x0008, 0x0002)),
        long(tags::LUT_DATA),
        long(tags::PIXEL_DATA),
    ]);
    for &to in sized(&ALL, &[EXPLICIT]) {
        let written = from_implicit(&set, to, PASS).expect("converts");
        assert_eq!(noted(&written), [], "{to:?}");
    }
}

#[test]
fn a_long_value_that_may_not_be_un_is_refused() {
    // Covers: REQ-PARSE-0010
    // PS3.5 §6.2.2: no Private Creator, and nothing of group 0002.
    let length = LONGEST + 2;
    let creator = bytes(PRIVATE_CREATOR, Vr::Lo, long_value(length));
    let meta = bytes(tags::TRANSFER_SYNTAX_UID, Vr::Ui, long_value(length));
    for &to in sized(&WITH_VRS, &[EXPLICIT]) {
        for (element, vr) in [(&creator, "LO"), (&meta, "UI")] {
            for set in [
                instance([element.clone()]),
                instance([nested(element.clone())]),
            ] {
                assert_eq!(
                    from_implicit(&set, to, PASS),
                    Err(too_long(vr, length)),
                    "{to:?}"
                );
            }
        }
        // A VR the caller set, where the dictionary lists a long form: not a case of §6.2.2.
        let set = instance([bytes(tags::LUT_DATA, Vr::Ss, long_value(length))]);
        assert_eq!(from_implicit(&set, to, PASS), Err(too_long("SS", length)));
    }
    // In Implicit VR each has its 32-bit length.
    let set = instance([creator, meta]);
    assert!(from_implicit(&set, IMPLICIT, PASS).is_ok());
}

#[test]
fn a_long_value_not_from_implicit_vr_is_refused() {
    // Covers: REQ-PARSE-0010
    let length = LONGEST + 2;
    let set = instance([bytes(tags::PATIENT_NAME, Vr::Pn, long_value(length))]);
    for &from in sized(&WITH_VRS, &[EXPLICIT]) {
        for &to in sized(&WITH_VRS, &[EXPLICIT]) {
            assert_eq!(
                transcode(&declared(from, set.clone()), to, PASS),
                Err(too_long("PN", length)),
                "{from:?} to {to:?}"
            );
            assert_eq!(
                transcode_dataset(&set, from, to, PASS),
                Err(too_long("PN", length)),
                "{from:?} to {to:?}"
            );
        }
    }
    // The plain writers write what the data set says, wherever it is from.
    let refused = EncodeError::ValueTooLong { vr: "PN", length };
    let file = declared(IMPLICIT, set.clone());
    for &to in sized(&WITH_VRS, &[EXPLICIT]) {
        assert_eq!(
            write_file(&file, to, PASS),
            Err(WriteError::Encode(refused.clone()))
        );
        assert_eq!(
            encode_dataset(&set, to, EncodeOptions::new(), &mut Vec::new()),
            Err(refused.clone())
        );
    }
}

#[test]
fn relabelled_and_illegal_elements_are_reported_in_the_order_of_the_data_set() {
    // Covers: REQ-PARSE-0010
    let long = |tag, vr| bytes(tag, vr, long_value(LONGEST + 2));
    let (odd, odd_sequence) = (Tag::new(0x0003, 0x0010), Tag::new(0x0003, 0x0020));
    let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
    let name = tags::PATIENT_NAME;
    let set = instance([
        long(tags::AFFECTED_SOP_CLASS_UID, Vr::Ui),
        bytes(odd, Vr::Lo, *b"ODD "),
        // An illegal element in an illegal one goes where that goes, and is not reported.
        DataElement::sequence(
            odd_sequence,
            vec![set_of([bytes(odd, Vr::Lo, *b"ODD "), long(name, Vr::Pn)])],
        ),
        DataElement::sequence(
            sequence,
            vec![set_of([
                bytes(odd, Vr::Lo, *b"ODD "),
                long(name, Vr::Pn),
                long(tags::SELECTOR_DS_VALUE, Vr::Ds),
            ])],
        ),
        long(name, Vr::Pn),
    ]);
    let illegal = |items: &[(Tag, usize)], tag, kind: fn(IllegalReason) -> WriteWarningKind| {
        let reason = IllegalReason::of(tag).expect("illegal");
        (TagPath::from_element_path(items, tag), kind(reason))
    };
    let command = tags::AFFECTED_SOP_CLASS_UID;
    let item = [(sequence, 0)];
    for &to in sized(&WITH_VRS, &[EXPLICIT]) {
        let kept = WriteWarningKind::Kept;
        assert_eq!(
            noted(&from_implicit(&set, to, PASS).expect("converts")),
            [
                illegal(&[], command, kept),
                relabelled(&[], command, Vr::Ui),
                illegal(&[], odd, kept),
                illegal(&[], odd_sequence, kept),
                relabelled(&[(odd_sequence, 0)], name, Vr::Pn),
                illegal(&item, odd, kept),
                relabelled(&item, name, Vr::Pn),
                relabelled(&item, tags::SELECTOR_DS_VALUE, Vr::Ds),
                relabelled(&[], name, Vr::Pn),
            ],
            "kept, to {to:?}"
        );
        let dropped = WriteWarningKind::Dropped;
        assert_eq!(
            noted(&from_implicit(&set, to, WriteOptions::new()).expect("converts")),
            [
                illegal(&[], command, dropped),
                illegal(&[], odd, dropped),
                illegal(&[], odd_sequence, dropped),
                illegal(&item, odd, dropped),
                relabelled(&item, name, Vr::Pn),
                relabelled(&item, tags::SELECTOR_DS_VALUE, Vr::Ds),
                relabelled(&[], name, Vr::Pn),
            ],
            "dropped, to {to:?}"
        );
    }
}

#[test]
fn a_long_un_goes_through_implicit_vr_and_back() {
    // Covers: REQ-PARSE-0010
    let set = instance([
        bytes(tags::PATIENT_NAME, Vr::Un, long_value(LONGEST + 2)),
        bytes(tags::SELECTOR_US_VALUE, Vr::Un, long_value(LONGEST + 2)),
    ]);
    for &from in sized(&WITH_VRS, &[BIG_ENDIAN]) {
        let file = file_in(from, &set);
        let back = trip(&file, from, IMPLICIT);
        assert_eq!(encoded(&back, from), encoded(&file, from), "{from:?}");
    }
}

// ---- Group Length ----

/// A group length whose value says `declared`.
fn group_length(tag: Tag, declared: u32) -> DataElement<'static> {
    bytes(tag, Vr::Ul, declared.to_le_bytes())
}

fn declared_group_length(set: &Dataset<'_>, tag: Tag) -> u32 {
    let value = set
        .get(tag)
        .and_then(DataElement::value_bytes)
        .unwrap_or_else(|| panic!("{tag}"));
    u32::from_le_bytes(value.try_into().expect("4 bytes"))
}

/// The bytes the data elements of the "selector" group below take in `ts`: an OB of 4 bytes with
/// the long form or none, and a US of 2.
fn selector_group_bytes(ts: TransferSyntax) -> u32 {
    if ts.is_explicit_vr() {
        (12 + 4) + (8 + 2)
    } else {
        (8 + 4) + (8 + 2)
    }
}

/// A Group Length of `declared` over elements of a size that depends on the encoding.
fn selector_group(declared: u32) -> [DataElement<'static>; 3] {
    [
        group_length(SELECTOR_GROUP_LENGTH, declared),
        bytes(tags::SELECTOR_OB_VALUE, Vr::Ob, vec![1, 2, 3, 4]),
        bytes(tags::SELECTOR_US_VALUE, Vr::Us, vec![5, 6]),
    ]
}

#[test]
fn group_lengths_are_recomputed_in_each_syntax_at_depth() {
    // Covers: REQ-PARSE-0010
    // Everything starts wrong: each value below is corrected, at each depth, in a standard group
    // and a private one, and one element of another group follows each.
    let depth_two = set_of(selector_group(1).into_iter().chain([bytes(
        tags::PIXEL_DATA,
        Vr::Ow,
        vec![1, 2],
    )]));
    let depth_one = set_of(selector_group(2).into_iter().chain([
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![depth_two]),
        rows(),
        group_length(PATIENT_GROUP_LENGTH, 3),
        patient_name(),
    ]));
    let set = instance(selector_group(4).into_iter().chain([
        group_length(PRIVATE_GROUP_LENGTH, 5),
        bytes(PRIVATE_CREATOR, Vr::Lo, *b"ACME 1.0"),
        bytes(PRIVATE_VALUE, Vr::Un, vec![1, 2, 3, 4, 5, 6]),
        DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![depth_one]),
        group_length(PATIENT_GROUP_LENGTH, 6),
        patient_name(),
    ]));
    for source in ALL {
        let file = file_in(source, &set);
        for to in ALL {
            let out = there(&file, to);
            let read = read_file(&out).expect("reads");
            let why = format!("{source:?} to {to:?}");
            let top = &read.dataset;
            let selector = selector_group_bytes(to);
            let one = top
                .item(tags::REFERENCED_SERIES_SEQUENCE, 0)
                .expect("depth one");
            let two = one
                .item(tags::REFERENCED_IMAGE_SEQUENCE, 0)
                .expect("depth two");
            assert_eq!(
                declared_group_length(top, SELECTOR_GROUP_LENGTH),
                selector,
                "{why}"
            );
            assert_eq!(
                declared_group_length(one, SELECTOR_GROUP_LENGTH),
                selector,
                "{why}"
            );
            assert_eq!(
                declared_group_length(two, SELECTOR_GROUP_LENGTH),
                selector,
                "{why}"
            );
            // A PN of 8 bytes has a short header in the explicit syntaxes, and 8 in Implicit VR.
            assert_eq!(
                declared_group_length(top, PATIENT_GROUP_LENGTH),
                16,
                "{why}"
            );
            assert_eq!(
                declared_group_length(one, PATIENT_GROUP_LENGTH),
                16,
                "{why}"
            );
            // A LO creator of 8 and a long-form UN of 6, or two 4-byte-length headers.
            let private = if to.is_explicit_vr() {
                (8 + 8) + (12 + 6)
            } else {
                (8 + 8) + (8 + 6)
            };
            assert_eq!(
                declared_group_length(top, PRIVATE_GROUP_LENGTH),
                private,
                "{why}"
            );
        }
    }
}

#[test]
fn a_group_length_counts_a_whole_sequence_of_its_group() {
    // Covers: REQ-PARSE-0010
    let item = set_of([rows()]);
    let set = instance([
        group_length(Tag::new(0x0008, 0x0000), 0),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]),
    ]);
    // The UIDs: UI of 6 and 8. The sequence: a header, an item header, and a US in the item.
    for (to, expected) in [
        (EXPLICIT, (8 + 6) + (8 + 8) + (12 + 8 + 8 + 2)),
        (BIG_ENDIAN, (8 + 6) + (8 + 8) + (12 + 8 + 8 + 2)),
        (DEFLATED, (8 + 6) + (8 + 8) + (12 + 8 + 8 + 2)),
        (IMPLICIT, (8 + 6) + (8 + 8) + (8 + 8 + 8 + 2)),
    ] {
        let read = read_file(&file_in(EXPLICIT, &set))
            .expect("reads")
            .into_owned();
        // With either length form: delimiters count too.
        let defined = transcode(&read, to, WriteOptions::new())
            .expect("transcodes")
            .bytes;
        assert_eq!(
            declared_group_length(
                &read_file(&defined).expect("reads").dataset,
                Tag::new(0x0008, 0x0000)
            ),
            expected,
            "{to:?}"
        );
        let undefined = WriteOptions::new()
            .with_encoding(EncodeOptions::new().with_sequence_length(SequenceLength::Undefined));
        let out = transcode(&read, to, undefined).expect("transcodes").bytes;
        assert_eq!(
            declared_group_length(
                &read_file(&out).expect("reads").dataset,
                Tag::new(0x0008, 0x0000)
            ),
            expected + 8 + 8,
            "{to:?}"
        );
    }
}

#[test]
fn a_group_length_is_written_in_the_target_s_byte_order() {
    // Covers: REQ-PARSE-0010, REQ-ENC-0016
    let set = instance(selector_group(0));
    let out = there(&file_in(EXPLICIT, &set), BIG_ENDIAN);
    let expected = big_endian_element(SELECTOR_GROUP_LENGTH, Vr::Ul, &26_u32.to_be_bytes());
    assert!(out.windows(expected.len()).any(|w| w == expected));
}

#[test]
fn a_group_length_inside_a_un_sequence_is_little_endian() {
    // Covers: REQ-PARSE-0010, REQ-ENC-0016
    // Its frame is Implicit VR Little Endian (PS3.5 §6.2.2), so it counts and is written so.
    let item = set_of(selector_group(0));
    let set = instance([DataElement::new(
        PRIVATE_SEQUENCE,
        Vr::Un,
        Value::Sequence(vec![item]),
    )]);
    let out = there(&file_in(EXPLICIT, &set), BIG_ENDIAN);
    let read = read_file(&out).expect("reads");
    let nested = read.dataset.item(PRIVATE_SEQUENCE, 0).expect("the item");
    assert_eq!(
        declared_group_length(nested, SELECTOR_GROUP_LENGTH),
        selector_group_bytes(IMPLICIT)
    );
    let mut wire = vec![0x72, 0x00, 0x00, 0x00, 4, 0, 0, 0];
    wire.extend_from_slice(&selector_group_bytes(IMPLICIT).to_le_bytes());
    assert!(out.windows(wire.len()).any(|w| w == wire));
}

#[test]
fn a_wrong_group_length_comes_back_corrected() {
    // Covers: REQ-PARSE-0010
    let wrong = instance(selector_group(7));
    let right = instance(selector_group(selector_group_bytes(EXPLICIT)));
    let file = file_in(EXPLICIT, &wrong);
    let read = read_file(&file).expect("reads");
    assert_eq!(
        declared_group_length(&read.dataset, SELECTOR_GROUP_LENGTH),
        7
    );
    for to in ALL {
        assert_eq!(
            trip(&file, EXPLICIT, to).len(),
            file.len(),
            "the same size, to {to:?}"
        );
        assert_ne!(trip(&file, EXPLICIT, to), file);
        assert_eq!(
            trip(&file, EXPLICIT, to),
            file_in(EXPLICIT, &right),
            "corrected, to {to:?}"
        );
    }
}

#[test]
fn a_un_group_length_is_recomputed_and_little_endian_in_every_target() {
    // Covers: REQ-PARSE-0010, REQ-ENC-0016
    // As gdcm/fffc0000UN.dcm has one: its VR stays, and a UN's bytes are not swapped. In Implicit
    // VR the VR is gone, and a reader takes it as UL.
    let [_, ob, us] = selector_group(0);
    let stale = bytes(SELECTOR_GROUP_LENGTH, Vr::Un, 7_u32.to_le_bytes());
    let set = instance([stale, ob, us]);
    for source in [EXPLICIT, BIG_ENDIAN, DEFLATED] {
        let file = file_in(source, &set);
        for to in ALL {
            let out = there(&file, to);
            let read = read_file(&out).expect("reads");
            let why = format!("{source:?} to {to:?}");
            let expected = selector_group_bytes(to);
            assert_eq!(
                declared_group_length(&read.dataset, SELECTOR_GROUP_LENGTH),
                expected,
                "{why}"
            );
            let element = read.dataset.get(SELECTOR_GROUP_LENGTH).expect("present");
            let vr = if to.is_explicit_vr() { Vr::Un } else { Vr::Ul };
            assert_eq!(element.vr, vr, "{why}");
            // On the wire, where it is not deflated.
            if to == BIG_ENDIAN {
                let wire =
                    big_endian_element(SELECTOR_GROUP_LENGTH, Vr::Un, &expected.to_le_bytes());
                assert!(out.windows(wire.len()).any(|w| w == wire), "{why}");
            }
            if to == EXPLICIT {
                let mut wire = vec![0x72, 0x00, 0x00, 0x00, b'U', b'N', 0, 0, 4, 0, 0, 0];
                wire.extend_from_slice(&expected.to_le_bytes());
                assert!(out.windows(wire.len()).any(|w| w == wire), "{why}");
            }
            if to == IMPLICIT {
                let mut wire = vec![0x72, 0x00, 0x00, 0x00, 4, 0, 0, 0];
                wire.extend_from_slice(&expected.to_le_bytes());
                assert!(out.windows(wire.len()).any(|w| w == wire), "{why}");
            }
        }
    }
}

#[test]
fn another_vr_is_recomputed_only_in_an_implicit_vr_frame() {
    // Covers: REQ-PARSE-0010
    // 4 bytes of LO: under an explicit VR no Group Length, but in Implicit VR the VR is gone, and a
    // reader would take the stale value as a UL.
    let [_, ob, us] = selector_group(0);
    let odd = bytes(SELECTOR_GROUP_LENGTH, Vr::Lo, *b"ABCD");
    let set = instance([odd.clone(), ob, us]);
    let file = file_in(EXPLICIT, &set);
    for to in WITH_VRS {
        let read = read_file(&there(&file, to)).expect("reads").into_owned();
        let element = read.dataset.get(SELECTOR_GROUP_LENGTH).expect("present");
        assert_eq!(element.vr, Vr::Lo, "{to:?}");
        assert_eq!(element.value_bytes(), odd.value_bytes(), "{to:?}");
    }
    let read = read_file(&there(&file, IMPLICIT))
        .expect("reads")
        .into_owned();
    assert_eq!(
        declared_group_length(&read.dataset, SELECTOR_GROUP_LENGTH),
        selector_group_bytes(IMPLICIT)
    );
}

#[test]
fn a_group_length_not_of_4_bytes_stays_as_it_is_in_every_target() {
    // Covers: REQ-PARSE-0010
    // Whatever its VR, and in Implicit VR too: it holds no length a reader could use.
    let tag = SELECTOR_GROUP_LENGTH;
    let selector = bytes(tags::SELECTOR_US_VALUE, Vr::Us, vec![5, 6]);
    for odd in [
        bytes(tag, Vr::Ul, vec![7, 0, 0, 0, 8, 0, 0, 0]),
        bytes(tag, Vr::Ul, vec![]),
        bytes(tag, Vr::Un, vec![7, 0, 0, 0, 8, 0, 0, 0]),
        bytes(tag, Vr::Un, vec![]),
    ] {
        let set = instance([odd.clone(), selector.clone()]);
        let file = file_in(EXPLICIT, &set);
        for to in ALL {
            let read = read_file(&there(&file, to)).expect("reads").into_owned();
            let element = read.dataset.get(tag).expect("present");
            let vr = if to.is_explicit_vr() { odd.vr } else { Vr::Ul };
            assert_eq!(element.vr, vr, "{to:?}");
            assert_eq!(element.value_bytes(), odd.value_bytes(), "{to:?}");
        }
    }
}

#[test]
fn a_group_length_is_never_added() {
    // Covers: REQ-PARSE-0010
    let set = instance([rows(), patient_name()]);
    for to in ALL {
        let read = read_file(&there(&file_in(EXPLICIT, &set), to))
            .expect("reads")
            .into_owned();
        assert!(
            read.dataset.iter().all(|e| !e.tag.is_group_length()),
            "{to:?}"
        );
    }
}

// ---- Refusals ----

/// A nested `element`.
fn nested(element: DataElement<'static>) -> DataElement<'static> {
    DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![set_of([element])])
}

fn jpeg() -> TransferSyntax {
    TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("registered")
}

fn fragments() -> DataElement<'static> {
    DataElement::encapsulated_pixel_data(EncapsulatedPixelData::new(vec![0], [vec![0xAB; 4]]))
}

#[test]
fn encapsulated_transfer_syntaxes_are_refused() {
    // Covers: REQ-PARSE-0010
    let uid = jpeg().uid();
    let compressed = declared(jpeg(), instance([fragments()]));
    for to in ALL.into_iter().chain([jpeg()]) {
        assert_eq!(
            transcode(&compressed, to, PASS).map(|written| written.bytes),
            Err(TranscodeError::EncapsulatedTransferSyntax { uid }),
            "{to:?}"
        );
    }
    let plain = declared(EXPLICIT, instance([rows()]));
    assert_eq!(
        transcode(&plain, jpeg(), PASS).map(|written| written.bytes),
        Err(TranscodeError::EncapsulatedTransferSyntax { uid })
    );
}

#[test]
fn fragments_under_an_uncompressed_source_are_refused_at_any_depth() {
    // Covers: REQ-PARSE-0010
    let unread = DataElement::new(
        tags::PIXEL_DATA,
        Vr::Ob,
        Value::DeferredEncapsulated(DeferredPixelData::default()),
    );
    for element in [fragments(), unread] {
        for element in [element.clone(), nested(element)] {
            let file = declared(EXPLICIT, instance([element]));
            for to in ALL {
                assert_eq!(
                    transcode(&file, to, PASS).map(|written| written.bytes),
                    Err(TranscodeError::EncapsulatedPixelData {
                        tag: tags::PIXEL_DATA
                    }),
                    "{to:?}"
                );
            }
        }
    }
}

#[test]
fn a_file_that_names_no_transfer_syntax_is_refused() {
    // Covers: REQ-PARSE-0010
    let nothing = DicomFile::new(FileMeta::default(), instance([rows()]));
    let unknown = DicomFile::new(
        FileMeta::new(set_of([bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            *b"1.2.3\0",
        )])),
        instance([rows()]),
    );
    for file in [nothing, unknown] {
        assert_eq!(
            transcode(&file, EXPLICIT, PASS).map(|written| written.bytes),
            Err(TranscodeError::NoSourceTransferSyntax)
        );
    }
}

#[test]
fn a_bare_data_set_read_raw_transcodes_from_the_encoding_inferred() {
    // Covers: REQ-PARSE-0010, REQ-PARSE-0007
    // A raw read records what it inferred in the File Meta Information it makes up.
    let set = instance([rows()]);
    let mut body = Vec::new();
    dcmkit::parser::encode_dataset(&set, BIG_ENDIAN, EncodeOptions::new(), &mut body)
        .expect("encodes");
    let read = read_file_with(&body, ReadOptions::new().with_allow_raw(true)).expect("reads");
    assert_eq!(read.meta.transfer_syntax(), Some(BIG_ENDIAN));
    let out = transcode(&read, EXPLICIT, PASS).expect("transcodes").bytes;
    assert_eq!(read_file(&out).expect("reads").dataset, set);
}

#[test]
fn a_media_storage_directory_is_converted_to_explicit_vr_little_endian_only() {
    // Covers: REQ-PARSE-0018
    // A DICOMDIR is in Explicit VR Little Endian (PS3.10 §8.6): that is the one target.
    let meta = |ts: TransferSyntax| {
        let mut uid = ts.uid().as_bytes().to_vec();
        if uid.len() % 2 == 1 {
            uid.push(0);
        }
        FileMeta::new(set_of([
            bytes(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid),
            bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, *b"1.2.3\0"),
            bytes(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3.4\0"),
        ]))
    };
    let set = set_of([DataElement::sequence(
        tags::DIRECTORY_RECORD_SEQUENCE,
        vec![set_of([bytes(
            tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
            Vr::Ul,
            0_u32.to_le_bytes(),
        )])],
    )]);
    for source in ALL {
        let file = DicomFile::new(meta(source), set.clone());
        for to in ALL {
            let result = transcode(&file, to, PASS).map(|written| written.bytes);
            if to == EXPLICIT {
                assert!(result.is_ok(), "{source:?} -> {to:?}");
            } else {
                assert_eq!(
                    result,
                    Err(TranscodeError::Write(WriteError::DirectoryTransferSyntax {
                        uid: to.uid()
                    })),
                    "{source:?} -> {to:?}"
                );
            }
        }
    }
}

#[test]
fn a_file_meta_naming_a_media_storage_directory_is_one_too() {
    // Covers: REQ-PARSE-0018
    // As a recovering read can leave it: no Directory Record Sequence, and the root offsets, which
    // are byte offsets, kept (PS3.3 Annex F). With no record, a non-zero one names none.
    let meta = |ts: TransferSyntax, class: &[u8]| {
        let mut uid = ts.uid().as_bytes().to_vec();
        if uid.len() % 2 == 1 {
            uid.push(0);
        }
        FileMeta::new(set_of([
            bytes(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid),
            bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, class.to_vec()),
            bytes(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3.4\0"),
        ]))
    };
    let first = tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
    let root_offset = |offset: u32| bytes(first, Vr::Ul, offset.to_le_bytes());
    let directory = uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes();
    let padded = [directory, b"\0\0"].concat();
    for class in [directory, &padded[..]] {
        for source in ALL {
            for to in ALL {
                let file = DicomFile::new(meta(source, class), set_of([root_offset(400)]));
                let result = transcode(&file, to, PASS).map(|written| written.bytes);
                let file = DicomFile::new(meta(source, class), set_of([root_offset(0)]));
                let empty = transcode(&file, to, PASS).map(|written| written.bytes);
                if to == EXPLICIT {
                    assert_eq!(
                        result,
                        Err(TranscodeError::Write(WriteError::DirectoryOffset {
                            record: None,
                            tag: first,
                            problem: DirectoryOffsetProblem::NamesNoRecord { offset: 400 },
                        })),
                        "{source:?}"
                    );
                    assert!(empty.is_ok(), "{source:?}: zero names nothing");
                } else {
                    let refused = Err(TranscodeError::Write(WriteError::DirectoryTransferSyntax {
                        uid: to.uid(),
                    }));
                    assert_eq!(result, refused, "{source:?} -> {to:?}");
                    assert_eq!(empty, refused, "{source:?} -> {to:?}");
                }
            }
        }
    }
    // Another SOP Class is no directory.
    let file = DicomFile::new(
        meta(EXPLICIT, uids::CT_IMAGE_STORAGE.as_bytes()),
        set_of([root_offset(400)]),
    );
    assert!(
        transcode(&file, BIG_ENDIAN, PASS)
            .map(|written| written.bytes)
            .is_ok()
    );
}

#[test]
fn a_sequence_implicit_vr_could_not_carry_is_refused() {
    // Covers: REQ-PARSE-0010
    // A reader takes Rows for a US: it could not read the items back (PS3.5 §7.1.3).
    let sequence = DataElement::new(
        tags::ROWS,
        Vr::Sq,
        Value::Sequence(vec![set_of([patient_name()])]),
    );
    let top = declared(EXPLICIT, instance([sequence.clone()]));
    let deep = declared(EXPLICIT, instance([nested(sequence.clone())]));
    for file in [&top, &deep] {
        assert_eq!(
            transcode(file, IMPLICIT, PASS).map(|written| written.bytes),
            Err(TranscodeError::SequenceUnderValueTag {
                tag: tags::ROWS,
                vr: "US"
            })
        );
        assert!(
            transcode(file, BIG_ENDIAN, PASS)
                .map(|written| written.bytes)
                .is_ok()
        );
    }
    // Nor can a UN's items, whatever the target, as they are Implicit VR too.
    let un = DataElement::new(
        PRIVATE_SEQUENCE,
        Vr::Un,
        Value::Sequence(vec![set_of([sequence])]),
    );
    assert_eq!(
        transcode(&declared(EXPLICIT, instance([un])), BIG_ENDIAN, PASS)
            .map(|written| written.bytes),
        Err(TranscodeError::SequenceUnderValueTag {
            tag: tags::ROWS,
            vr: "US"
        })
    );
}

#[test]
fn what_the_writer_refuses_comes_through() {
    // Covers: REQ-PARSE-0010
    // No SOP Instance to name, nor one in the File Meta Information.
    let bare = declared(EXPLICIT, set_of([rows()]));
    assert_eq!(
        transcode(&bare, BIG_ENDIAN, PASS).map(|written| written.bytes),
        Err(TranscodeError::Write(WriteError::MissingSopClassUid))
    );

    let mut no_instance = set_of([rows()]);
    no_instance.insert(bytes(tags::SOP_CLASS_UID, Vr::Ui, *b"1.2.3\0"));
    assert_eq!(
        transcode(&declared(EXPLICIT, no_instance), BIG_ENDIAN, PASS).map(|written| written.bytes),
        Err(TranscodeError::Write(WriteError::MissingSopInstanceUid))
    );

    // A value that is odd where its VR has no padding byte.
    let odd = declared(
        EXPLICIT,
        instance([bytes(tags::ROWS, Vr::Us, vec![1, 2, 3])]),
    );
    assert_eq!(
        transcode(&odd, BIG_ENDIAN, PASS).map(|written| written.bytes),
        Err(TranscodeError::Write(WriteError::Encode(
            EncodeError::OddLengthValue {
                vr: "US",
                length: 3
            }
        )))
    );
}

// ---- Values left unread ----

fn deferred_element() -> DataElement<'static> {
    DataElement::new(
        tags::LUT_DATA,
        Vr::Ow,
        Value::Deferred(DeferredValue::new(
            ByteRange {
                offset: 10,
                length: 4,
            },
            dcmkit::encoding::ByteOrder::LittleEndian,
        )),
    )
}

#[test]
fn a_value_left_unread_is_refused_at_any_depth() {
    // Covers: REQ-PARSE-0010
    for element in [deferred_element(), nested(deferred_element())] {
        let file = declared(EXPLICIT, instance([element]));
        for to in ALL {
            assert_eq!(
                transcode(&file, to, PASS).map(|written| written.bytes),
                Err(TranscodeError::Write(WriteError::DeferredValue {
                    tag: tags::LUT_DATA
                })),
                "{to:?}"
            );
        }
    }
}

#[test]
fn after_loading_deferred_values_the_result_is_an_eager_read_s() {
    // Covers: REQ-PARSE-0010, REQ-PARSE-0013
    let big = |fill: u8| vec![fill; 64];
    let set = instance([
        DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![set_of([
                bytes(tags::SELECTOR_OW_VALUE, Vr::Ow, big(0x11)),
                bytes(tags::SELECTOR_OD_VALUE, Vr::Od, big(0x22)),
                rows(),
            ])],
        ),
        bytes(tags::PIXEL_DATA, Vr::Ow, (0..64).collect::<Vec<u8>>()),
    ]);
    for source in [IMPLICIT, EXPLICIT, BIG_ENDIAN] {
        let file = file_in(source, &set);
        let options = ReadOptions::new().with_defer_values_above(16);
        let lazy = read_file_from(&mut Cursor::new(&file), options).expect("reads");
        assert!(
            lazy.dataset
                .get(tags::PIXEL_DATA)
                .expect("present")
                .is_deferred()
        );
        for to in ALL {
            assert_eq!(
                transcode(&lazy, to, PASS).map(|written| written.bytes),
                Err(TranscodeError::Write(WriteError::DeferredValue {
                    tag: tags::SELECTOR_OW_VALUE
                })),
                "{source:?} to {to:?}"
            );
        }

        let mut loaded = lazy.clone();
        loaded.dataset = lazy
            .dataset
            .load_deferred(&mut Cursor::new(&file))
            .expect("loads");
        let eager = read_file(&file).expect("reads");
        for to in ALL {
            assert_eq!(
                encoded(&transcode(&loaded, to, PASS).expect("transcodes").bytes, to),
                encoded(&transcode(&eager, to, PASS).expect("transcodes").bytes, to),
                "{source:?} to {to:?}"
            );
        }
    }
}

// ---- Properties ----

/// A value of whole `width`-byte units.
fn units(width: usize) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 0..4).prop_map(move |seed| {
        seed.iter()
            .flat_map(|&b| std::iter::repeat_n(b, width))
            .collect()
    })
}

/// An even-length text value.
fn text() -> impl Strategy<Value = Vec<u8>> {
    "[A-Z0-9]{0,8}".prop_map(|text| {
        let mut value = text.into_bytes();
        if value.len() % 2 == 1 {
            value.push(b' ');
        }
        value
    })
}

/// A real dictionary tag with its only VR, and a value of it: what every syntax holds alike.
fn leaf() -> impl Strategy<Value = DataElement<'static>> {
    let binary = prop::sample::select(&BY_VR[..]).prop_flat_map(|(tag, vr, width)| {
        // OB and UN are of even length too, or they would come back padded.
        units(width.max(2)).prop_map(move |value| bytes(tag, vr, value))
    });
    let strings = (
        prop::sample::select(
            &[
                tags::PATIENT_NAME,
                tags::PATIENT_ID,
                tags::STUDY_ID,
                tags::SERIES_DESCRIPTION,
            ][..],
        ),
        text(),
    )
        .prop_map(|(tag, value)| bytes(tag, implicit_vr(tag), value));
    let pixels = units(2).prop_map(|value| bytes(tags::PIXEL_DATA, Vr::Ow, value));
    // UN of a defined length under a private tag: what Implicit VR reads a private value as.
    let private = units(2).prop_map(|value| bytes(PRIVATE_VALUE, Vr::Un, value));
    // A right or wrong Group Length: only ever recomputed.
    let length = any::<u32>().prop_map(|declared| group_length(PATIENT_GROUP_LENGTH, declared));
    prop_oneof![
        4 => binary,
        2 => strings,
        1 => pixels,
        1 => private,
        1 => length,
    ]
}

fn length_form() -> impl Strategy<Value = SequenceLength> {
    prop::sample::select(&[SequenceLength::Defined, SequenceLength::Undefined][..])
}

/// A data set of [`leaf`] elements, nested up to three levels deep, each sequence and item in a
/// length form of its own, under a dictionary SQ tag or as the items of a private UN.
fn dataset() -> impl Strategy<Value = Dataset<'static>> {
    let leaves = proptest::collection::vec(leaf(), 0..5).prop_map(set_of);
    leaves.prop_recursive(3, 24, 3, |inner| {
        let item = (inner, length_form())
            .prop_map(|(mut item, form)| {
                item.set_item_length(Some(form));
                item
            })
            .boxed();
        (
            proptest::collection::vec(leaf(), 0..4),
            proptest::collection::vec(item.clone(), 0..3),
            length_form(),
            proptest::collection::vec(item, 0..2),
        )
            .prop_map(|(elements, items, form, private_items)| {
                let mut set = set_of(elements);
                set.insert(
                    DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, items)
                        .with_sequence_length(Some(form)),
                );
                set.insert(
                    DataElement::new(PRIVATE_SEQUENCE, Vr::Un, Value::Sequence(private_items))
                        .with_sequence_length(Some(SequenceLength::Undefined)),
                );
                set
            })
    })
}

/// What only a syntax with VRs holds: any VR for a private element, a private sequence of either
/// form, OB Pixel Data, SS for US or SS, a UN under a known tag.
fn explicit_only() -> impl Strategy<Value = Vec<DataElement<'static>>> {
    (
        prop::sample::select(&[Vr::Fl, Vr::Lo, Vr::Us, Vr::Ob, Vr::Ul][..]),
        units(4),
        dataset(),
        length_form(),
        any::<bool>(),
        any::<i16>(),
    )
        .prop_map(|(vr, value, item, form, ob, smallest)| {
            let mut value = value;
            if vr == Vr::Lo {
                value.fill(b'A');
            }
            vec![
                bytes(PRIVATE_VALUE, vr, value),
                DataElement::sequence(PRIVATE_SEQUENCE, vec![item])
                    .with_sequence_length(Some(form)),
                bytes(
                    tags::SMALLEST_IMAGE_PIXEL_VALUE,
                    Vr::Ss,
                    smallest.to_le_bytes(),
                ),
                bytes(tags::PATIENT_ID, Vr::Un, *b"P1"),
                bytes(
                    tags::PIXEL_DATA,
                    if ob { Vr::Ob } else { Vr::Ow },
                    vec![1, 2, 3, 4],
                ),
            ]
        })
}

/// Its baseline: `file` with its Group Lengths recomputed.
fn baseline(file: &[u8], ts: TransferSyntax) -> Vec<u8> {
    encoded(&there(file, ts), ts)
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    #[test]
    fn implicit_there_and_back_is_byte_identical(
        // Covers: REQ-PARSE-0010
        set in dataset(),
    ) {
        let set = instance(set.iter().cloned());
        let file = file_in(IMPLICIT, &set);
        let expected = baseline(&file, IMPLICIT);
        for to in ALL {
            prop_assert_eq!(&trip(&file, IMPLICIT, to), &expected, "{:?}", to);
        }
    }

    #[test]
    fn with_vrs_there_and_back_is_byte_identical(
        // Covers: REQ-PARSE-0010, REQ-ENC-0016
        set in dataset(),
        more in explicit_only(),
    ) {
        let mut set = instance(set.iter().cloned());
        for element in more {
            set.insert(element);
        }
        for from in WITH_VRS {
            let file = file_in(from, &set);
            let expected = baseline(&file, from);
            for to in WITH_VRS {
                prop_assert_eq!(
                    encoded(&trip(&file, from, to), from),
                    expected.clone(),
                    "{:?} to {:?}", from, to
                );
            }
        }
    }

    #[test]
    fn through_implicit_keeps_values_and_settles_after_one_trip(
        // Covers: REQ-PARSE-0010
        set in dataset(),
        more in explicit_only(),
    ) {
        let mut set = instance(set.iter().cloned());
        for element in more {
            set.insert(element);
        }
        for from in WITH_VRS {
            let file = file_in(from, &set);
            let read = read_file(&file).expect("reads").into_owned();
            let back = trip(&file, from, IMPLICIT);
            let read_back = read_file(&back).expect("reads back");
            prop_assert_eq!(read_back.meta.transfer_syntax(), Some(from));
            assert_same_values(&read.dataset, &read_back.dataset);
            prop_assert_eq!(
                encoded(&trip(&back, from, IMPLICIT), from),
                encoded(&back, from),
                "second trip from {:?}", from
            );
        }
    }

    #[test]
    fn big_endian_reads_back_what_was_written(
        // Covers: REQ-ENC-0016
        set in dataset(),
    ) {
        let set = instance(set.iter().cloned());
        let file = file_in(BIG_ENDIAN, &set);
        let read = read_file(&file).expect("reads");
        prop_assert_eq!(&read.dataset, &set);
        prop_assert_eq!(write_file(&read, BIG_ENDIAN, PASS).expect("writes").bytes, file);
    }
}

// ---- A bare data set ----

/// Where the data set of `file`, a Part-10 file, starts: past its File Meta Information.
fn meta_end(file: &[u8]) -> usize {
    let group = u32::from_le_bytes(file[140..144].try_into().expect("4 bytes"));
    144 + usize::try_from(group).expect("fits")
}

/// The data set of `file`, read from `from`, converted bare to `to`.
fn bare(file: &[u8], to: TransferSyntax) -> Vec<u8> {
    let read = read_file(file).expect("reads");
    let from = read.meta.transfer_syntax().expect("named");
    transcode_dataset(&read.dataset, from, to, PASS)
        .unwrap_or_else(|e| panic!("{from:?} to {to:?}: {e}"))
        .bytes
}

#[test]
fn a_bare_data_set_is_what_transcode_writes_after_the_file_meta() {
    // Covers: REQ-PARSE-0010
    let set = instance([
        rows(),
        patient_name(),
        smallest(-1),
        pixel_representation(1),
        bytes(PRIVATE_CREATOR, Vr::Lo, *b"ACME"),
        bytes(PRIVATE_VALUE, Vr::Ul, 7_u32.to_le_bytes()),
        group_length(PATIENT_GROUP_LENGTH, 1),
        nested(patient_name()),
    ]);
    for from in ALL {
        let file = file_in(from, &set);
        for to in ALL {
            let whole = there(&file, to);
            assert_eq!(
                bare(&file, to),
                whole[meta_end(&whole)..],
                "{from:?} to {to:?}"
            );
        }
    }
}

#[test]
fn implicit_to_explicit_takes_the_vrs_of_the_dictionary_and_un_for_private_tags() {
    // Covers: REQ-PARSE-0010
    let set = instance([
        rows(),
        smallest(-1),
        pixel_representation(1),
        bytes(PRIVATE_CREATOR, Vr::Lo, *b"ACME"),
        bytes(PRIVATE_VALUE, Vr::Ul, 7_u32.to_le_bytes()),
    ]);
    let stored = file_in(IMPLICIT, &set);
    let read = read_file(&stored).expect("reads");
    let explicit = transcode_dataset(&read.dataset, IMPLICIT, EXPLICIT, PASS).expect("converts");
    let mut file = there(&stored, EXPLICIT);
    let end = meta_end(&file);
    file.truncate(end);
    file.extend_from_slice(&explicit.bytes);
    let back = read_file(&file).expect("reads back");
    let vr_of = |tag| back.dataset.get(tag).expect("present").vr;
    assert_eq!(vr_of(tags::ROWS), Vr::Us);
    assert_eq!(vr_of(tags::SMALLEST_IMAGE_PIXEL_VALUE), Vr::Ss);
    assert_eq!(vr_of(PRIVATE_VALUE), Vr::Un, "Implicit VR could not say");
    assert_same_values(&read.dataset, &back.dataset);
}

#[test]
fn a_bare_data_set_drops_or_keeps_what_a_stored_one_shall_not_hold() {
    // Covers: REQ-PARSE-0010
    let illegal = Tag::new(0x0003, 0x0010);
    let set = set_of([rows(), bytes(illegal, Vr::Lo, *b"ODD ")]);
    let dropped =
        transcode_dataset(&set, EXPLICIT, IMPLICIT, WriteOptions::new()).expect("converts");
    let [warning] = &dropped.warnings[..] else {
        panic!("one warning: {:?}", dropped.warnings)
    };
    assert_eq!(
        warning.kind,
        dcmkit::parser::WriteWarningKind::Dropped(dcmkit::parser::IllegalReason::IllegalGroup)
    );
    let mut rows_only = Vec::new();
    dcmkit::parser::encode_dataset(
        &set_of([rows()]),
        IMPLICIT,
        EncodeOptions::new(),
        &mut rows_only,
    )
    .expect("encodes");
    assert_eq!(dropped.bytes, rows_only);

    let kept = transcode_dataset(&set, EXPLICIT, IMPLICIT, PASS).expect("converts");
    let mut everything = Vec::new();
    dcmkit::parser::encode_dataset(&set, IMPLICIT, EncodeOptions::new(), &mut everything)
        .expect("encodes");
    assert_eq!(kept.bytes, everything);
    assert_eq!(kept.warnings.len(), 1, "reported as kept");
}

#[test]
fn a_bare_deflated_data_set_is_deflated_and_even() {
    // Covers: REQ-PARSE-0010
    let set = instance([rows(), patient_name()]);
    let deflated = transcode_dataset(&set, IMPLICIT, DEFLATED, PASS).expect("converts");
    assert_eq!(deflated.bytes.len() % 2, 0);
    let explicit = transcode_dataset(&set, IMPLICIT, EXPLICIT, PASS).expect("converts");
    assert_eq!(
        inflate(&deflated.bytes, usize::MAX).expect("inflates"),
        explicit.bytes
    );
}

#[test]
fn a_bare_directory_converts_to_explicit_vr_little_endian_only_with_its_offsets_as_they_are() {
    // Covers: REQ-PARSE-0010, REQ-PARSE-0018
    let offset = bytes(
        tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        Vr::Ul,
        1234_u32.to_le_bytes(),
    );
    let set = set_of([
        offset,
        DataElement::sequence(tags::DIRECTORY_RECORD_SEQUENCE, vec![set_of([rows()])]),
    ]);
    for from in ALL {
        let written = transcode_dataset(&set, from, EXPLICIT, PASS).expect("converts");
        let mut expected = Vec::new();
        dcmkit::parser::encode_dataset(&set, EXPLICIT, EncodeOptions::new(), &mut expected)
            .expect("encodes");
        assert_eq!(written.bytes, expected, "from {from:?}");
    }
    for to in [IMPLICIT, BIG_ENDIAN, DEFLATED] {
        assert_eq!(
            transcode_dataset(&set, EXPLICIT, to, PASS).map(|written| written.bytes),
            Err(TranscodeError::Write(WriteError::DirectoryTransferSyntax {
                uid: to.uid()
            })),
            "{to:?}"
        );
    }
}

#[test]
fn a_bare_data_set_is_refused_as_a_file_is() {
    // Covers: REQ-PARSE-0010
    let uid = jpeg().uid();
    let plain = instance([rows()]);
    for (from, to) in [(jpeg(), EXPLICIT), (EXPLICIT, jpeg())] {
        assert_eq!(
            transcode_dataset(&plain, from, to, PASS).map(|written| written.bytes),
            Err(TranscodeError::EncapsulatedTransferSyntax { uid })
        );
    }
    let with_fragments = instance([nested(fragments())]);
    assert_eq!(
        transcode_dataset(&with_fragments, EXPLICIT, IMPLICIT, PASS).map(|written| written.bytes),
        Err(TranscodeError::EncapsulatedPixelData {
            tag: tags::PIXEL_DATA
        })
    );
    let sequence = DataElement::new(
        tags::ROWS,
        Vr::Sq,
        Value::Sequence(vec![set_of([patient_name()])]),
    );
    assert_eq!(
        transcode_dataset(&instance([sequence]), EXPLICIT, IMPLICIT, PASS)
            .map(|written| written.bytes),
        Err(TranscodeError::SequenceUnderValueTag {
            tag: tags::ROWS,
            vr: "US"
        })
    );
    assert_eq!(
        transcode_dataset(
            &instance([nested(deferred_element())]),
            EXPLICIT,
            IMPLICIT,
            PASS
        )
        .map(|written| written.bytes),
        Err(TranscodeError::Write(WriteError::DeferredValue {
            tag: tags::LUT_DATA
        }))
    );
    let mut partly = instance([rows()]);
    partly.set_unread_from(Some(tags::PIXEL_DATA));
    assert_eq!(
        transcode_dataset(&partly, EXPLICIT, IMPLICIT, PASS).map(|written| written.bytes),
        Err(TranscodeError::Write(WriteError::PartlyRead {
            from: tags::PIXEL_DATA
        }))
    );
    let odd = set_of([bytes(tags::ROWS, Vr::Us, vec![1, 2, 3])]);
    assert_eq!(
        transcode_dataset(&odd, EXPLICIT, BIG_ENDIAN, PASS).map(|written| written.bytes),
        Err(TranscodeError::Write(WriteError::Encode(
            EncodeError::OddLengthValue {
                vr: "US",
                length: 3
            }
        )))
    );
    // A bare data set needs no SOP UIDs: it has no File Meta Information to copy them into.
    assert!(transcode_dataset(&set_of([rows()]), EXPLICIT, IMPLICIT, PASS).is_ok());
}

/// A value around the 65534 bytes a 16-bit length holds, of whole units of its VR, under a real
/// dictionary tag with that VR alone.
fn around_the_limit() -> impl Strategy<Value = DataElement<'static>> {
    let elements = [
        (tags::PATIENT_NAME, 1),
        (tags::SELECTOR_DS_VALUE, 1),
        (tags::SELECTOR_US_VALUE, 2),
        (tags::SELECTOR_AT_VALUE, 4),
        (tags::SELECTOR_FD_VALUE, 8),
        (tags::SELECTOR_OW_VALUE, 2),
        (tags::SELECTOR_UT_VALUE, 1),
    ];
    (prop::sample::select(elements.to_vec()), 0..5_usize).prop_map(|((tag, width), more)| {
        let units = (LONGEST - 3).div_ceil(width) + more;
        bytes(tag, implicit_vr(tag), long_value(units * width))
    })
}

proptest! {
    // Each value takes 64 KiB, and has to: the limit is what is tested. Few under Miri, then.
    #![proptest_config(dcmkit_test_support::proptest_config(64, 1))]

    #[test]
    fn values_around_the_limit_come_back_from_any_explicit_syntax(
        // Covers: REQ-PARSE-0010
        top in proptest::collection::vec(around_the_limit(), 1..3),
        item in proptest::collection::vec(around_the_limit(), 0..2),
        form in length_form(),
    ) {
        let mut set = instance(top);
        set.insert(group_length(SELECTOR_GROUP_LENGTH, 0));
        set.insert(
            DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![set_of(item)])
                .with_sequence_length(Some(form)),
        );
        let straight = from_implicit(&set, IMPLICIT, PASS).expect("converts").bytes;
        for &to in sized(&WITH_VRS, &[BIG_ENDIAN]) {
            let written = from_implicit(&set, to, PASS).expect("converts");
            prop_assert!(there(&written.bytes, IMPLICIT) == straight, "{:?}", to);

            // One warning for each UN, and only for those: none was one before.
            let read = read_file(&written.bytes).expect("reads");
            let item = read.dataset.item(tags::REFERENCED_IMAGE_SEQUENCE, 0).expect("the item");
            let un = read.dataset.iter().chain(item).filter(|e| e.vr == Vr::Un);
            let mut long = 0;
            for element in un {
                prop_assert!(element.value_bytes().expect("bytes").len() > LONGEST);
                long += 1;
            }
            prop_assert_eq!(written.warnings.len(), long, "{:?}", to);
        }
    }
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    #[test]
    fn a_bare_data_set_agrees_with_transcode(
        // Covers: REQ-PARSE-0010
        set in dataset(),
    ) {
        let set = instance(set.iter().cloned());
        for from in ALL {
            let file = file_in(from, &set);
            for to in ALL {
                let whole = there(&file, to);
                prop_assert_eq!(
                    &bare(&file, to),
                    &whole[meta_end(&whole)..],
                    "{:?} to {:?}", from, to
                );
            }
        }
    }

    #[test]
    fn a_bare_data_set_implicit_to_explicit_and_back_is_byte_identical(
        // Covers: REQ-PARSE-0010
        set in dataset(),
    ) {
        let set = instance(set.iter().cloned());
        let file = file_in(IMPLICIT, &set);
        // Its Group Lengths recomputed: what any conversion writes.
        let stored = baseline(&file, IMPLICIT);
        let stored = &stored[meta_end(&stored)..];

        let read = read_file(&file).expect("reads");
        let explicit = transcode_dataset(&read.dataset, IMPLICIT, EXPLICIT, PASS)
            .expect("converts")
            .bytes;
        // Read back as the data set of an Explicit VR Little Endian file.
        let mut explicit_file = there(&file, EXPLICIT);
        let end = meta_end(&explicit_file);
        explicit_file.truncate(end);
        explicit_file.extend_from_slice(&explicit);
        let read = read_file(&explicit_file).expect("reads back");
        let back = transcode_dataset(&read.dataset, EXPLICIT, IMPLICIT, PASS)
            .expect("converts back")
            .bytes;
        prop_assert_eq!(&back[..], stored);
    }
}
