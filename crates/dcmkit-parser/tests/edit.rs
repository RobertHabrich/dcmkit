//! Minimal-change editing (REQ-PARSE-0014): each edit, each encoding it has to keep, the length
//! fields it adjusts, damaged input, and every refusal.

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{tags, uids};
use dcmkit_encoding::{
    ByteOrder, DecodeError, DeflateLevel, EncodeError, TransferSyntax, deflate, inflate,
};
use dcmkit_object::{ByteRange, DataElement, Dataset, DeferredValue, EncapsulatedPixelData, Value};
use dcmkit_parser::{
    Edit, EditError, EditOptions, EncodingPart, Limits, ParseError, PathStep, ReadOptions, TagPath,
    TokenError, edit_file, edit_file_with, read_file,
};

const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;

const UNDEFINED: u32 = 0xFFFF_FFFF;
const PATIENT_GROUP_LENGTH: Tag = Tag::new(0x0010, 0x0000);
const IMAGE_GROUP_LENGTH: Tag = Tag::new(0x0008, 0x0000);
const PRIVATE_UN: Tag = Tag::new(0x0009, 0x1001);

fn options() -> ReadOptions {
    ReadOptions::new()
}

fn path(steps: &[PathStep]) -> TagPath {
    TagPath::new(steps.to_vec())
}

fn at(tag: Tag) -> TagPath {
    path(&[PathStep::Tag(tag)])
}

fn bytes(tag: Tag, vr: Vr, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.to_vec())
}

fn edit(file: &[u8], edits: &[Edit<'_>]) -> Result<Vec<u8>, EditError> {
    edit_file(file, edits, &options())
}

/// Encodes data set bytes by hand, in one transfer syntax, so that tests control every byte.
#[derive(Clone, Copy)]
struct Enc {
    order: ByteOrder,
    explicit: bool,
}

const LE: Enc = Enc {
    order: ByteOrder::LittleEndian,
    explicit: true,
};
const BE: Enc = Enc {
    order: ByteOrder::BigEndian,
    explicit: true,
};
const IM: Enc = Enc {
    order: ByteOrder::LittleEndian,
    explicit: false,
};

impl Enc {
    fn u16(self, value: u16, out: &mut Vec<u8>) {
        out.extend_from_slice(&match self.order {
            ByteOrder::LittleEndian => value.to_le_bytes(),
            ByteOrder::BigEndian => value.to_be_bytes(),
        });
    }

    fn u32(self, value: u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&match self.order {
            ByteOrder::LittleEndian => value.to_le_bytes(),
            ByteOrder::BigEndian => value.to_be_bytes(),
        });
    }

    fn tag(self, tag: Tag, out: &mut Vec<u8>) {
        self.u16(tag.group, out);
        self.u16(tag.element, out);
    }

    /// An element header with a length field of `length`, in the form `vr` takes.
    fn header(self, tag: Tag, vr: Vr, length: u32, out: &mut Vec<u8>) {
        self.tag(tag, out);
        if !self.explicit {
            self.u32(length, out);
        } else if dcmkit_encoding::uses_long_length_form(vr) {
            out.extend_from_slice(vr.code().as_bytes());
            out.extend_from_slice(&[0, 0]);
            self.u32(length, out);
        } else {
            out.extend_from_slice(vr.code().as_bytes());
            self.u16(u16::try_from(length).expect("short"), out);
        }
    }

    /// An element with `value` exactly as given: odd lengths stay odd, binary values unswapped.
    fn element(self, tag: Tag, vr: Vr, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        self.header(tag, vr, len(value), &mut out);
        out.extend_from_slice(value);
        out
    }

    /// A UL Group Length (gggg,0000) holding `value`.
    fn group_length(self, group: u16, value: u32) -> Vec<u8> {
        let mut field = Vec::new();
        self.u32(value, &mut field);
        self.element(Tag::new(group, 0), Vr::Ul, &field)
    }

    /// A sequence `vr` of `items`, with a defined length if `defined`, else delimited.
    fn sequence(self, tag: Tag, vr: Vr, defined: bool, items: &[Vec<u8>]) -> Vec<u8> {
        let content = items.concat();
        let mut out = Vec::new();
        self.header(
            tag,
            vr,
            if defined { len(&content) } else { UNDEFINED },
            &mut out,
        );
        out.extend_from_slice(&content);
        if !defined {
            self.tag(tags::SEQUENCE_DELIMITATION_ITEM, &mut out);
            self.u32(0, &mut out);
        }
        out
    }

    /// An item around `content`, with a defined length if `defined`, else delimited.
    fn item(self, defined: bool, content: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        self.tag(tags::ITEM, &mut out);
        self.u32(if defined { len(content) } else { UNDEFINED }, &mut out);
        out.extend_from_slice(content);
        if !defined {
            self.tag(tags::ITEM_DELIMITATION_ITEM, &mut out);
            self.u32(0, &mut out);
        }
        out
    }
}

fn len(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len()).expect("fits")
}

/// A Part-10 file of `dataset` declaring `transfer_syntax`, and where its data set starts. The
/// data set of a deflated one is deflated here.
fn part10(transfer_syntax: TransferSyntax, dataset: &[u8]) -> (Vec<u8>, usize) {
    part10_with(transfer_syntax, &[], dataset)
}

/// [`part10`] with `extra` encoded at the end of the File Meta Information.
fn part10_with(transfer_syntax: TransferSyntax, extra: &[u8], dataset: &[u8]) -> (Vec<u8>, usize) {
    let mut uid = transfer_syntax.uid().as_bytes().to_vec();
    if uid.len() % 2 == 1 {
        uid.push(0);
    }
    let meta = [
        LE.element(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3\0"),
        LE.element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, &uid),
        extra.to_vec(),
    ]
    .concat();
    let mut file = vec![0; 128];
    file.extend_from_slice(b"DICM");
    file.extend_from_slice(&LE.group_length(0x0002, len(&meta)));
    file.extend_from_slice(&meta);
    let start = file.len();
    if transfer_syntax.is_deflated() {
        file.extend_from_slice(&deflate(dataset));
    } else {
        file.extend_from_slice(dataset);
    }
    (file, start)
}

fn find(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
        .expect("present")
}

fn value_of<'a>(set: &'a Dataset<'_>, tag: Tag) -> &'a [u8] {
    set.get(tag)
        .and_then(DataElement::value_bytes)
        .expect("a value")
}

#[test]
fn no_edits_and_no_op_replacements_reproduce_the_input() {
    // Covers: REQ-PARSE-0014
    let odd = LE.element(tags::PATIENT_ID, Vr::Lo, b"ODD");
    let dataset = [
        LE.group_length(0x0010, 999), // wrong, and kept so
        LE.element(tags::PATIENT_NAME, Vr::Lo, b"DOE^JOHN"), // an unexpected VR
        odd,
    ]
    .concat();
    for ts in [EXPLICIT, DEFLATED] {
        let (file, _) = part10(ts, &dataset);
        assert_eq!(edit(&file, &[]).expect("edits"), file);
        let no_ops = [
            Edit::replace(
                at(tags::PATIENT_NAME),
                bytes(tags::PATIENT_NAME, Vr::Lo, b"DOE^JOHN"),
            ),
            // Odd, and given as read: not padded, since nothing changes.
            Edit::replace(
                at(tags::PATIENT_ID),
                bytes(tags::PATIENT_ID, Vr::Lo, b"ODD"),
            ),
        ];
        let edited = edit(&file, &no_ops).expect("edits");
        assert_eq!(
            edited, file,
            "{ts:?}: deflated stream copied when nothing changes"
        );
    }
}

#[test]
fn a_replacement_changes_only_its_element_and_the_lengths_enclosing_it() {
    // Covers: REQ-PARSE-0014
    let dataset = [
        LE.group_length(0x0008, 40),
        LE.element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0"),
        LE.element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"),
        LE.group_length(0x0010, 16),
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        LE.element(tags::PATIENT_ID, Vr::Lo, b"ID"),
    ]
    .concat();
    let (file, start) = part10(EXPLICIT, &dataset);
    let edits = [Edit::replace(
        at(tags::PATIENT_NAME),
        bytes(tags::PATIENT_NAME, Vr::Pn, b"ANONYMIZED"),
    )];
    let edited = edit(&file, &edits).expect("edits");

    let expected = [
        LE.group_length(0x0008, 40),
        LE.element(tags::SOP_CLASS_UID, Vr::Ui, b"1.2.3\0"),
        LE.element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"),
        LE.group_length(0x0010, 18), // 16 + 2, though 16 was wrong already
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"ANONYMIZED"),
        LE.element(tags::PATIENT_ID, Vr::Lo, b"ID"),
    ]
    .concat();
    assert_eq!(&edited[..start], &file[..start]);
    assert_eq!(&edited[start..], &expected[..]);

    // An odd value is padded as the writer pads it.
    let edits = [Edit::replace(
        at(tags::PATIENT_ID),
        bytes(tags::PATIENT_ID, Vr::Lo, b"XYZ"),
    )];
    let edited = edit(&file, &edits).expect("edits");
    let read = read_file(&edited).expect("reads");
    assert_eq!(value_of(&read.dataset, tags::PATIENT_ID), b"XYZ ");
    assert_eq!(
        value_of(&read.dataset, PATIENT_GROUP_LENGTH),
        18u32.to_le_bytes()
    );
}

#[test]
fn under_explicit_vr_a_replacement_of_another_vr_rewrites_the_header() {
    // Covers: REQ-PARSE-0014
    for enc in [LE, BE] {
        let ts = if enc.order == ByteOrder::LittleEndian {
            EXPLICIT
        } else {
            BIG_ENDIAN
        };
        let elements = |study: Vec<u8>, frame: Vec<u8>| {
            let rest = [study, frame, enc.element(tags::LATERALITY, Vr::Cs, b"L ")].concat();
            [enc.group_length(0x0020, len(&rest)), rest].concat()
        };
        // UIDs encoded with VRs that are not theirs: UN (long length form) and CS (short).
        let dataset = elements(
            enc.element(tags::STUDY_INSTANCE_UID, Vr::Un, b"1.2.3\0"),
            enc.element(tags::FRAME_OF_REFERENCE_UID, Vr::Cs, b"1.2.34"),
        );
        let (file, start) = part10(
            ts,
            &[enc.element(tags::PATIENT_ID, Vr::Lo, b"ID"), dataset].concat(),
        );
        let edits = [
            Edit::replace(
                at(tags::STUDY_INSTANCE_UID),
                bytes(tags::STUDY_INSTANCE_UID, Vr::Ui, b"9.8.7.6\0"),
            ),
            // Odd: padded with NULL, as UI is (PS3.5 §6.2).
            Edit::replace(
                at(tags::FRAME_OF_REFERENCE_UID),
                bytes(tags::FRAME_OF_REFERENCE_UID, Vr::Ui, b"5.4.3"),
            ),
        ];
        let edited = edit(&file, &edits).expect("edits");
        let expected = elements(
            enc.element(tags::STUDY_INSTANCE_UID, Vr::Ui, b"9.8.7.6\0"),
            enc.element(tags::FRAME_OF_REFERENCE_UID, Vr::Ui, b"5.4.3\0"),
        );
        assert_eq!(&edited[..start], &file[..start], "{ts:?}");
        assert_eq!(
            &edited[start..],
            &[enc.element(tags::PATIENT_ID, Vr::Lo, b"ID"), expected].concat()[..],
            "{ts:?}: the headers rewritten, the group length adjusted, the rest kept"
        );
        let read = read_file(&edited).expect("reads");
        for tag in [tags::STUDY_INSTANCE_UID, tags::FRAME_OF_REFERENCE_UID] {
            assert_eq!(read.dataset.get(tag).expect("present").vr, Vr::Ui, "{ts:?}");
        }
    }
}

#[test]
fn a_replacement_of_another_vr_in_items_adjusts_the_lengths_enclosing_it() {
    // Covers: REQ-PARSE-0014
    // In items of a defined-length and of an undefined-length sequence, deflated too: the
    // lengths enclosing them adjusted as for any replacement.
    let in_items = |first: Vec<u8>, second: Vec<u8>, third: Vec<u8>| {
        let defined = LE.sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            true,
            &[LE.item(true, &first), LE.item(false, &second)],
        );
        let undefined = LE.sequence(
            tags::SOURCE_IMAGE_SEQUENCE,
            Vr::Sq,
            false,
            &[LE.item(true, &third)],
        );
        let rest = [defined, undefined].concat();
        [
            LE.group_length(0x0008, len(&rest)),
            rest,
            LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        ]
        .concat()
    };
    let uid = |vr: Vr, value: &[u8]| LE.element(tags::REFERENCED_SOP_INSTANCE_UID, vr, value);
    let dataset = in_items(
        uid(Vr::Cs, b"1.2.34"),
        uid(Vr::Lo, b"5.6.78"),
        uid(Vr::Un, b"9.87"),
    );
    let in_item = |sequence: Tag, index: usize| {
        path(&[
            PathStep::Tag(sequence),
            PathStep::Item(index),
            PathStep::Tag(tags::REFERENCED_SOP_INSTANCE_UID),
        ])
    };
    let ui = |value: &[u8]| bytes(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, value);
    let edits = [
        Edit::replace(
            in_item(tags::REFERENCED_IMAGE_SEQUENCE, 0),
            ui(b"1.2.3.4\0"),
        ),
        // Odd: padded with NULL.
        Edit::replace(in_item(tags::REFERENCED_IMAGE_SEQUENCE, 1), ui(b"5.6")),
        Edit::replace(
            in_item(tags::SOURCE_IMAGE_SEQUENCE, 0),
            ui(b"9.8.7.6.5.4\0"),
        ),
    ];
    let expected = in_items(
        uid(Vr::Ui, b"1.2.3.4\0"),
        uid(Vr::Ui, b"5.6\0"),
        uid(Vr::Ui, b"9.8.7.6.5.4\0"),
    );
    for ts in [EXPLICIT, DEFLATED] {
        let (file, start) = part10(ts, &dataset);
        let edited = edit(&file, &edits).unwrap_or_else(|e| panic!("{ts:?}: {e}"));
        assert_eq!(&edited[..start], &file[..start], "{ts:?}");
        let data = if ts == DEFLATED {
            inflate(&edited[start..], usize::MAX).expect("inflates")
        } else {
            edited[start..].to_vec()
        };
        assert_eq!(data, expected, "{ts:?}");
        read_file(&edited).expect("reads");
    }
}

#[test]
fn a_replacement_of_another_vr_in_the_meta_or_too_long_for_its_length_field() {
    // Covers: REQ-PARSE-0014
    // A value the short length field of the new VR cannot hold.
    let long = vec![b'A'; 70_000];
    let (file, _) = part10(EXPLICIT, &LE.element(tags::PATIENT_COMMENTS, Vr::Un, &long));
    assert_eq!(
        edit(
            &file,
            &[Edit::replace(
                at(tags::PATIENT_COMMENTS),
                bytes(tags::PATIENT_COMMENTS, Vr::Lo, &long)
            )]
        ),
        Err(EditError::ValueTooLong {
            path: at(tags::PATIENT_COMMENTS)
        })
    );

    // In the File Meta Information, whose Group Length is adjusted.
    let name = |vr: Vr, value: &[u8]| LE.element(tags::IMPLEMENTATION_VERSION_NAME, vr, value);
    let data = LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    let (file, start) = part10_with(EXPLICIT, &name(Vr::Lo, b"OLD "), &data);
    let edits = [Edit::replace_meta(
        at(tags::IMPLEMENTATION_VERSION_NAME),
        bytes(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"NEWER "),
    )];
    let edited = edit(&file, &edits).expect("edits");
    let (expected, expected_start) = part10_with(EXPLICIT, &name(Vr::Sh, b"NEWER "), &data);
    assert_eq!(edited, expected);
    assert_eq!(expected_start, start + 2);
}

#[test]
fn removal_and_insertion_keep_tag_order_and_adjust_group_lengths() {
    // Covers: REQ-PARSE-0014
    let dataset = [
        LE.group_length(0x0010, 26),
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        LE.element(tags::PATIENT_BIRTH_DATE, Vr::Da, b"19700101"),
    ]
    .concat();
    let (file, start) = part10(EXPLICIT, &dataset);
    let edits = [
        Edit::remove(at(tags::PATIENT_BIRTH_DATE)),
        Edit::insert(TagPath::default(), bytes(tags::PATIENT_ID, Vr::Lo, b"ID")),
        // Group 0012 has no Group Length, and none is created.
        Edit::insert(
            TagPath::default(),
            bytes(tags::PATIENT_IDENTITY_REMOVED, Vr::Cs, b"YES"),
        ),
        Edit::insert(
            TagPath::default(),
            bytes(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100"),
        ),
    ];
    let edited = edit(&file, &edits).expect("edits");
    let expected = [
        LE.element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100"),
        LE.group_length(0x0010, 26 - 16 + 10),
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        LE.element(tags::PATIENT_ID, Vr::Lo, b"ID"),
        LE.element(tags::PATIENT_IDENTITY_REMOVED, Vr::Cs, b"YES "),
    ]
    .concat();
    assert_eq!(&edited[start..], &expected[..]);
}

/// A data set with a defined-length sequence of a defined-length item and an undefined-length
/// item, Group Lengths at both levels, in `enc`.
fn nested(enc: Enc, implicit_items: Option<Enc>) -> Vec<u8> {
    let items = implicit_items.unwrap_or(enc);
    let first = [
        items.element(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
        items.group_length(0x0028, 10),
        items.element(tags::ROWS, Vr::Us, &[0x01, 0x02]),
    ]
    .concat();
    let second = items.element(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"4.5.6\0");
    let (sequence_tag, vr, defined) = match implicit_items {
        // A UN of undefined length holding Implicit VR LE items (PS3.5 §6.2.2).
        Some(_) => (PRIVATE_UN, Vr::Un, false),
        None => (tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, true),
    };
    let sequence = enc.sequence(
        sequence_tag,
        vr,
        defined,
        &[items.item(true, &first), items.item(false, &second)],
    );
    let group = sequence_tag.group;
    [
        enc.group_length(group, len(&sequence)),
        sequence,
        enc.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    ]
    .concat()
}

/// The path of Rows (0028,0010) in the first item of the sequence of [`nested`].
fn rows_in_first_item(sequence: Tag) -> TagPath {
    path(&[
        PathStep::Tag(sequence),
        PathStep::Item(0),
        PathStep::Tag(tags::ROWS),
    ])
}

/// The value of the 4-byte field at `offset` of `bytes`, in `order`.
fn field(bytes: &[u8], offset: usize, order: ByteOrder) -> u32 {
    let field: [u8; 4] = bytes[offset..offset + 4].try_into().expect("four bytes");
    match order {
        ByteOrder::LittleEndian => u32::from_le_bytes(field),
        ByteOrder::BigEndian => u32::from_be_bytes(field),
    }
}

/// Checks that `edited` is `original` with a value of Rows grown by `delta` bytes inside the
/// first item of [`nested`] in `enc`, and with each enclosing length, read in its byte order,
/// grown by the same: sequence (if defined), item, and the Group Lengths at both levels.
fn check_nested_edit(original: &[u8], edited: &[u8], start: usize, enc: Enc, un: bool) {
    check_nested_edits(
        original,
        edited,
        start,
        enc,
        un,
        (edited.len() - original.len(), 0),
    );
}

/// [`check_nested_edit`] for edits of which `group_delta` bytes are in group 0028, and `shift`
/// bytes in front of its Group Length in the item.
fn check_nested_edits(
    original: &[u8],
    edited: &[u8],
    start: usize,
    enc: Enc,
    un: bool,
    (group_delta, shift): (usize, usize),
) {
    let delta = edited.len() - original.len();
    let grown_at = |offset: usize, shift: usize, order: ByteOrder, by: usize| {
        assert_eq!(
            field(edited, offset + shift, order),
            field(original, offset, order) + u32::try_from(by).expect("small"),
            "the length field at {offset}"
        );
    };
    let grown = |offset: usize, order: ByteOrder, by: usize| grown_at(offset, 0, order, by);
    let items = if un { IM } else { enc };
    let sequence_header = if enc.explicit { 12 } else { 8 };
    // A Group Length header is 8 bytes in every syntax, its value 4.
    let outer_group_length = start + 8;
    let sequence_length = start + 12 + sequence_header - 4;
    let item_length = start + 12 + sequence_header + 4;
    // After the item header and the 14-byte UID.
    let inner_group_length = item_length + 4 + 14 + 8;
    grown(outer_group_length, enc.order, delta);
    grown(item_length, items.order, delta);
    grown_at(inner_group_length, shift, items.order, group_delta);
    if !un {
        grown(sequence_length, enc.order, delta);
    }
}

#[test]
fn nested_edits_adjust_the_sequence_item_and_group_lengths_in_each_byte_order() {
    // Covers: REQ-PARSE-0014
    for (ts, enc) in [(EXPLICIT, LE), (BIG_ENDIAN, BE), (IMPLICIT, IM)] {
        let dataset = nested(enc, None);
        let (file, start) = part10(ts, &dataset);
        let rows = rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE);
        let edits = [Edit::replace(
            rows,
            bytes(tags::ROWS, Vr::Us, &[0x00, 0x02, 0x00, 0x04]),
        )];
        let edited = edit(&file, &edits).expect("edits");
        check_nested_edit(&file, &edited, start, enc, false);

        let read = read_file(&edited).expect("reads");
        let item = &read
            .dataset
            .get(tags::REFERENCED_IMAGE_SEQUENCE)
            .unwrap()
            .items()
            .unwrap()[0];
        // Little endian in the model whatever the stream's order.
        assert_eq!(
            value_of(item, tags::ROWS),
            [0x00, 0x02, 0x00, 0x04],
            "{ts:?}"
        );
        assert_eq!(
            read.dataset
                .get(tags::REFERENCED_IMAGE_SEQUENCE)
                .unwrap()
                .items()
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn items_of_an_undefined_length_un_are_edited_in_implicit_vr_little_endian() {
    // Covers: REQ-PARSE-0014
    for (ts, enc) in [(EXPLICIT, LE), (BIG_ENDIAN, BE)] {
        let dataset = nested(enc, Some(IM));
        let (file, start) = part10(ts, &dataset);
        // Under Implicit VR, Rows is US by the dictionary.
        let edits = [Edit::replace(
            rows_in_first_item(PRIVATE_UN),
            bytes(tags::ROWS, Vr::Us, &[0x00, 0x02, 0x00, 0x04]),
        )];
        let edited = edit(&file, &edits).expect("edits");
        check_nested_edit(&file, &edited, start, enc, true);
        // The new value is little endian, as the item is.
        let at = find(&edited, &[0x28, 0x00, 0x10, 0x00, 4, 0, 0, 0]);
        assert_eq!(&edited[at + 8..at + 12], [0x00, 0x02, 0x00, 0x04], "{ts:?}");
    }
}

#[test]
fn a_new_element_in_an_item_is_encoded_in_the_item_s_syntax() {
    // Covers: REQ-PARSE-0014
    let dataset = nested(BE, Some(IM));
    let (file, start) = part10(BIG_ENDIAN, &dataset);
    let item = path(&[PathStep::Tag(PRIVATE_UN), PathStep::Item(1)]);
    let edits = [Edit::insert(
        item,
        bytes(tags::COLUMNS, Vr::Us, &[0x00, 0x01]),
    )];
    let edited = edit(&file, &edits).expect("edits");
    // Implicit VR LE: tag, 4-byte length, the value, after the UID: at the item's end.
    let new = [&[0x28, 0x00, 0x11, 0x00, 2, 0, 0, 0][..], &[0x00, 0x01]].concat();
    let uid = find(&file, b"4.5.6\0") + 6;
    let group_length = start + 8..start + 12;
    assert_eq!(&edited[..group_length.start], &file[..group_length.start]);
    assert_eq!(&edited[group_length.end..uid], &file[group_length.end..uid]);
    assert_eq!(&edited[uid..uid + 10], &new[..]);
    assert_eq!(&edited[uid + 10..], &file[uid..]);
    // The item is delimited, but the UN's own Group Length counts it.
    assert_eq!(
        field(&edited, start + 8, ByteOrder::BigEndian),
        field(&file, start + 8, ByteOrder::BigEndian) + 10
    );
}

#[test]
fn a_sequence_is_replaced_whole_keeping_its_length_form() {
    // Covers: REQ-PARSE-0014
    for defined in [true, false] {
        let uid = LE.element(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3\0");
        let sequence = LE.sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            defined,
            &[LE.item(defined, &uid)],
        );
        let name = LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
        let (file, start) = part10(EXPLICIT, &[sequence, name.clone()].concat());
        let empty = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, Vec::new());
        let edits = [Edit::replace(at(tags::REFERENCED_IMAGE_SEQUENCE), empty)];
        let edited = edit(&file, &edits).expect("edits");
        let expected = [
            LE.sequence(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, defined, &[]),
            name,
        ]
        .concat();
        assert_eq!(&edited[start..], &expected[..], "defined: {defined}");
    }
}

#[test]
fn removing_encapsulated_pixel_data_is_allowed_and_its_fragments_are_not_items() {
    // Covers: REQ-PARSE-0014
    let mut pixels = Vec::new();
    LE.header(tags::PIXEL_DATA, Vr::Ob, UNDEFINED, &mut pixels);
    pixels.extend_from_slice(&LE.item(true, &[]));
    pixels.extend_from_slice(&LE.item(true, &[0xAB; 4]));
    LE.tag(tags::SEQUENCE_DELIMITATION_ITEM, &mut pixels);
    LE.u32(0, &mut pixels);
    let name = LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    let ts = TransferSyntax::from_uid(uids::JPEG2000_LOSSLESS).expect("supported");
    let (file, start) = part10(ts, &[name.clone(), pixels].concat());

    let edited = edit(&file, &[Edit::remove(at(tags::PIXEL_DATA))]).expect("edits");
    assert_eq!(&edited[start..], &name[..]);

    let fragment = path(&[PathStep::Tag(tags::PIXEL_DATA), PathStep::Item(1)]);
    let edits = [Edit::insert(
        fragment.clone(),
        bytes(tags::ROWS, Vr::Us, &[1, 0]),
    )];
    assert_eq!(
        edit(&file, &edits),
        Err(EditError::NotAnItem { path: fragment })
    );

    let other = EncapsulatedPixelData::new(vec![], [vec![0xCD_u8; 6]]);
    let replacement = DataElement::encapsulated_pixel_data(other);
    let edited = edit(&file, &[Edit::replace(at(tags::PIXEL_DATA), replacement)]).expect("edits");
    let read = read_file(&edited).expect("reads");
    let data = read
        .dataset
        .get(tags::PIXEL_DATA)
        .and_then(DataElement::encapsulated);
    assert_eq!(data.expect("fragments").fragments.len(), 1);
}

#[test]
fn deltas_of_edits_in_the_same_item_add_up() {
    // Covers: REQ-PARSE-0014
    let dataset = nested(LE, None);
    let (file, start) = part10(EXPLICIT, &dataset);
    let item = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
    ]);
    let uid = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
        PathStep::Tag(tags::REFERENCED_SOP_INSTANCE_UID),
    ]);
    let edits = [
        Edit::replace(
            rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE),
            bytes(tags::ROWS, Vr::Us, &[1, 0, 2, 0]),
        ),
        Edit::replace(
            uid,
            bytes(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"),
        ),
        Edit::insert(item, bytes(tags::COLUMNS, Vr::Us, &[1, 0])),
    ];
    let edited = edit(&file, &edits).expect("edits");
    assert_eq!(edited.len(), file.len() + 2 + 2 + 10);
    // The UID, 2 bytes longer, is in front of the Group Length of 0028, and not in its group.
    check_nested_edits(&file, &edited, start, LE, false, (2 + 10, 2));
}

#[test]
fn meta_edits_adjust_the_file_meta_information_group_length() {
    // Covers: REQ-PARSE-0014
    let dataset = LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    let (file, start) = part10(EXPLICIT, &dataset);
    let edits = [
        Edit::replace_meta(
            at(tags::MEDIA_STORAGE_SOP_CLASS_UID),
            bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4.5\0"),
        ),
        Edit::insert_meta(
            TagPath::default(),
            bytes(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"EDITED"),
        ),
    ];
    let edited = edit(&file, &edits).expect("edits");
    assert_eq!(edited.len(), file.len() + 4 + 14);
    assert_eq!(
        field(&edited, 140, ByteOrder::LittleEndian),
        field(&file, 140, ByteOrder::LittleEndian) + 18
    );
    assert_eq!(
        &edited[start + 18..],
        &file[start..],
        "the data set as it was"
    );
    let read = read_file(&edited).expect("reads");
    assert_eq!(
        value_of(read.meta.elements(), tags::IMPLEMENTATION_VERSION_NAME),
        b"EDITED"
    );

    for protected in [
        tags::TRANSFER_SYNTAX_UID,
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
    ] {
        let edits = [Edit::remove_meta(at(protected))];
        assert_eq!(
            edit(&file, &edits),
            Err(EditError::ProtectedElement {
                path: at(protected)
            })
        );
    }
}

#[test]
fn a_deflated_data_set_is_edited_inflated_and_deflated_again() {
    // Covers: REQ-PARSE-0014
    let dataset = nested(LE, None);
    let (file, start) = part10(DEFLATED, &dataset);
    let rows = rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE);
    let edits = [Edit::replace(
        rows,
        bytes(tags::ROWS, Vr::Us, &[1, 0, 2, 0]),
    )];
    let edited = edit(&file, &edits).expect("edits");
    assert_eq!(
        &edited[..start],
        &file[..start],
        "preamble and meta as they were"
    );

    let inflated = inflate(&edited[start..], usize::MAX).expect("inflates");
    let (plain, plain_start) = part10(EXPLICIT, &dataset);
    let expected = edit(&plain, &edits).expect("edits");
    assert_eq!(inflated, &expected[plain_start..]);

    // Inflation is bounded by the options' limit.
    let tight = ReadOptions::new().with_limits(Limits::new().with_max_inflated_len(16));
    assert_eq!(
        edit_file(&file, &edits, &tight),
        Err(EditError::Read(ParseError::Decode {
            offset: u64::try_from(start).expect("fits"),
            source: DecodeError::InflatedSizeExceeded { limit: 16 }
        }))
    );
}

#[test]
fn an_edited_deflated_data_set_is_deflated_again_at_the_level_asked() {
    // Covers: REQ-PARSE-0014
    // A data set that compresses: stored (level 0) it cannot come out as small as at level 9.
    let dataset = [
        nested(LE, None),
        LE.element(tags::PATIENT_COMMENTS, Vr::Lt, &b"DEFLATE ".repeat(64)),
    ]
    .concat();
    let (file, start) = part10(DEFLATED, &dataset);
    let edits = [Edit::replace(
        rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE),
        bytes(tags::ROWS, Vr::Us, &[1, 0, 2, 0]),
    )];
    let at_level = |level: DeflateLevel| {
        let chosen = EditOptions::new().with_deflate_level(level);
        edit_file_with(&file, &edits, &options(), &chosen).expect("edits")
    };
    let stored = at_level(DeflateLevel::NONE);
    let best = at_level(DeflateLevel::BEST);
    assert!(
        best.len() < stored.len(),
        "level 9 ({} bytes) compresses more than level 0 ({} bytes)",
        best.len(),
        stored.len()
    );

    // Both are the edit applied: the same inflated stream, and the same data set read back.
    let (plain, plain_start) = part10(EXPLICIT, &dataset);
    let expected = edit(&plain, &edits).expect("edits");
    let expected_set = read_file(&expected).expect("reads").dataset;
    for edited in [&stored, &best] {
        assert_eq!(
            &edited[..start],
            &file[..start],
            "preamble and meta as they were"
        );
        let inflated = inflate(&edited[start..], usize::MAX).expect("inflates");
        assert_eq!(inflated, &expected[plain_start..]);
        assert_eq!(read_file(edited).expect("reads").dataset, expected_set);
    }
}

#[test]
fn edit_file_is_edit_file_with_the_default_options() {
    // Covers: REQ-PARSE-0014
    // This pins the delegation; that the default output itself is unchanged is pinned by the
    // deflate_pad tests, which compare `edit_file` with `deflate` at the default level.
    let dataset = nested(LE, None);
    let edits = [Edit::replace(
        rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE),
        bytes(tags::ROWS, Vr::Us, &[1, 0, 2, 0]),
    )];
    assert_eq!(EditOptions::default(), EditOptions::new());
    assert_eq!(EditOptions::new().deflate_level, DeflateLevel::DEFAULT);
    for ts in [EXPLICIT, DEFLATED] {
        let (file, _) = part10(ts, &dataset);
        for edits in [&edits[..], &[][..]] {
            assert_eq!(
                edit_file_with(&file, edits, &options(), &EditOptions::new()),
                edit(&file, edits),
                "{ts:?}: byte for byte"
            );
        }
    }
}

#[test]
fn without_data_set_edits_a_deflated_data_set_is_copied_whatever_the_level() {
    // Covers: REQ-PARSE-0014
    let (file, start) = part10(DEFLATED, &nested(LE, None));
    let stored = EditOptions::new().with_deflate_level(DeflateLevel::NONE);
    assert_eq!(
        edit_file_with(&file, &[], &options(), &stored).expect("edits"),
        file
    );
    let title = bytes(tags::SOURCE_APPLICATION_ENTITY_TITLE, Vr::Ae, b"STATION1");
    let meta_only = [Edit::insert_meta(TagPath::default(), title)];
    let edited = edit_file_with(&file, &meta_only, &options(), &stored).expect("edits");
    let grown = edited.len() - file.len();
    assert_eq!(
        &edited[start + grown..],
        &file[start..],
        "the compressed bytes as they were"
    );
}

#[test]
fn a_damaged_file_is_edited_up_to_the_defect_and_copied_from_there() {
    // Covers: REQ-PARSE-0014
    let uid = LE.element(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3\0");
    // A VR code no VR has: the header does not decode, and nothing after it can be read.
    let mut damaged = LE.element(tags::ROWS, Vr::Us, &[1, 0]);
    damaged[4..6].copy_from_slice(b"ZZ");
    let item = LE.item(true, &[uid, damaged].concat());
    let sequence = LE.sequence(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, true, &[item]);
    let dataset = [
        LE.group_length(0x0008, len(&sequence)),
        sequence,
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    ]
    .concat();
    let (file, start) = part10(EXPLICIT, &dataset);
    let uid_path = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
        PathStep::Tag(tags::REFERENCED_SOP_INSTANCE_UID),
    ]);
    let edits = [Edit::replace(
        uid_path,
        bytes(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"),
    )];
    let edited = edit(&file, &edits).expect("edits before the defect");
    assert_eq!(edited.len(), file.len() + 2);
    // The lengths of the sequence and the item open at the defect are adjusted all the same.
    for offset in [start + 8, start + 12 + 8, start + 12 + 12 + 4] {
        assert_eq!(
            field(&edited, offset, ByteOrder::LittleEndian),
            field(&file, offset, ByteOrder::LittleEndian) + 2,
            "at {offset}"
        );
    }
    let rows_at = find(&file, &[0x28, 0x00, 0x10, 0x00]);
    assert_eq!(
        &edited[rows_at + 2..],
        &file[rows_at..],
        "the tail as it was"
    );

    let defect = u64::try_from(rows_at).expect("fits");
    let rows_path = rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE);
    let beyond = |path: TagPath| {
        Err(EditError::BeyondDefect {
            path,
            offset: defect,
        })
    };
    assert_eq!(
        edit(&file, &[Edit::remove(rows_path.clone())]),
        beyond(rows_path)
    );
    let name = at(tags::PATIENT_NAME);
    assert_eq!(edit(&file, &[Edit::remove(name.clone())]), beyond(name));
    // Its place is past the defect too: nothing with a greater tag was read.
    let id = bytes(tags::PATIENT_ID, Vr::Lo, b"ID");
    let top = TagPath::default();
    assert_eq!(edit(&file, &[Edit::insert(top.clone(), id)]), beyond(top));
    // An element read before the defect goes; the sequence open at it cannot.
    let group_length = at(IMAGE_GROUP_LENGTH);
    let edited = edit(&file, &[Edit::remove(group_length)]).expect("edits");
    assert_eq!(&edited[start..], &file[start + 12..]);
    let sequence = at(tags::REFERENCED_IMAGE_SEQUENCE);
    assert_eq!(
        edit(&file, &[Edit::remove(sequence.clone())]),
        beyond(sequence)
    );
}

#[test]
fn a_truncated_file_is_edited_up_to_where_it_ends() {
    // Covers: REQ-PARSE-0014
    let uid = LE.element(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3\0");
    let rows = LE.element(tags::ROWS, Vr::Us, &[1, 0]);
    let item = LE.item(false, &[uid, rows].concat());
    let sequence = LE.sequence(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, false, &[item]);
    let dataset = [
        LE.element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2\0"),
        sequence,
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    ]
    .concat();
    let (mut file, start) = part10(EXPLICIT, &dataset);
    // Cut inside the value of Rows: its length runs past the end of the input.
    let rows_at = find(&file, &[0x28, 0x00, 0x10, 0x00]);
    file.truncate(rows_at + 9);
    let edits = [Edit::replace(
        at(tags::SOP_INSTANCE_UID),
        bytes(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3.4\0"),
    )];
    let edited = edit(&file, &edits).expect("edits before the cut");
    assert_eq!(
        &edited[start + 12 + 4..],
        &file[start + 12..],
        "the rest as it was"
    );
    let rows = rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE);
    assert_eq!(
        edit(&file, &[Edit::remove(rows.clone())]),
        Err(EditError::BeyondDefect {
            path: rows,
            offset: u64::try_from(rows_at).expect("fits")
        })
    );
}

/// A file for the refusals: a Group Length of 0, a UN of defined length, a Group Length of 2
/// bytes. Returns it and the offset of each of its top-level elements.
fn refusals() -> (Vec<u8>, Vec<u64>) {
    let parts = [
        LE.group_length(0x0008, 0),
        LE.element(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2\0"),
        LE.element(PRIVATE_UN, Vr::Un, &[1, 2, 3, 4]),
        LE.element(PATIENT_GROUP_LENGTH, Vr::Ul, &[0, 0]), // not 4 bytes
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        LE.element(tags::ROWS, Vr::Us, &[1, 0]),
    ];
    let (file, start) = part10(EXPLICIT, &parts.concat());
    let offsets = (0..parts.len())
        .map(|part| {
            let before: usize = parts[..part].iter().map(Vec::len).sum();
            u64::try_from(start + before).expect("fits")
        })
        .collect();
    (file, offsets)
}

fn pn(value: &[u8]) -> DataElement<'static> {
    bytes(tags::PATIENT_NAME, Vr::Pn, value)
}

#[test]
fn edits_of_what_is_not_there_or_not_reachable_are_refused() {
    // Covers: REQ-PARSE-0014
    let (file, _) = refusals();
    let missing = at(tags::PATIENT_ID);
    assert_eq!(
        edit(&file, &[Edit::remove(missing.clone())]),
        Err(EditError::NotFound { path: missing })
    );
    let in_item = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
    ]);
    assert_eq!(
        edit(&file, &[Edit::insert(in_item.clone(), pn(b"X "))]),
        Err(EditError::NotFound { path: in_item })
    );
    assert_eq!(
        edit(
            &file,
            &[Edit::insert(
                TagPath::default(),
                bytes(tags::ROWS, Vr::Us, &[2, 0])
            )]
        ),
        Err(EditError::AlreadyPresent {
            path: TagPath::default(),
            tag: tags::ROWS
        })
    );
    let through_blob = path(&[
        PathStep::Tag(PRIVATE_UN),
        PathStep::Item(0),
        PathStep::Tag(tags::ROWS),
    ]);
    assert_eq!(
        edit(&file, &[Edit::remove(through_blob.clone())]),
        Err(EditError::NotAnItem { path: through_blob })
    );
    for invalid in [
        TagPath::default(),
        path(&[PathStep::Item(0)]),
        path(&[PathStep::Tag(PRIVATE_UN), PathStep::Tag(tags::ROWS)]),
    ] {
        assert_eq!(
            edit(&file, &[Edit::remove(invalid.clone())]),
            Err(EditError::InvalidPath { path: invalid })
        );
    }
    // A replacement names its own element.
    assert_eq!(
        edit(&file, &[Edit::replace(at(tags::ROWS), pn(b"X "))]),
        Err(EditError::InvalidPath {
            path: at(tags::ROWS)
        })
    );
    let mut no_dicm = file.clone();
    no_dicm[128] = b'X';
    assert_eq!(
        edit(&no_dicm, &[]),
        Err(EditError::Read(ParseError::MissingMagic { offset: 128 }))
    );
}

#[test]
fn another_vr_is_refused_where_the_header_cannot_take_it() {
    // Covers: REQ-PARSE-0014
    let (file, _) = refusals();
    let name = at(tags::PATIENT_NAME);
    // Implicit VR has no VR in the header to rewrite: the reader would assign PN again.
    let (implicit, _) = part10(
        IMPLICIT,
        &IM.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    );
    assert_eq!(
        edit(
            &implicit,
            &[Edit::replace(
                name.clone(),
                bytes(tags::PATIENT_NAME, Vr::Lo, b"X ")
            )]
        ),
        Err(EditError::VrMismatch {
            path: name.clone(),
            read: Vr::Pn,
            given: Vr::Lo
        })
    );
    // Nor is a plain value given VR SQ, whose value is items, not bytes.
    assert_eq!(
        edit(
            &file,
            &[Edit::replace(
                name.clone(),
                bytes(tags::PATIENT_NAME, Vr::Sq, b"garbage!")
            )]
        ),
        Err(EditError::VrMismatch {
            path: name.clone(),
            read: Vr::Pn,
            given: Vr::Sq
        })
    );
    // Nor is the VR of anything but a plain value changed.
    assert_eq!(
        edit(
            &file,
            &[Edit::replace(
                name.clone(),
                DataElement::new(tags::PATIENT_NAME, Vr::Sq, Value::Sequence(vec![]))
            )]
        ),
        Err(EditError::VrMismatch {
            path: name.clone(),
            read: Vr::Pn,
            given: Vr::Sq
        })
    );
}

#[test]
fn values_the_element_cannot_take_are_refused() {
    // Covers: REQ-PARSE-0014
    let (file, _) = refusals();
    assert_eq!(
        edit(
            &file,
            &[Edit::replace(
                at(tags::ROWS),
                DataElement::new(tags::ROWS, Vr::Us, Value::Sequence(vec![]))
            )]
        ),
        Err(EditError::ValueKindMismatch {
            path: at(tags::ROWS)
        })
    );
    let long = vec![b'A'; 70_000];
    assert_eq!(
        edit(
            &file,
            &[Edit::replace(
                at(tags::ROWS),
                bytes(tags::ROWS, Vr::Us, &long)
            )]
        ),
        Err(EditError::ValueTooLong {
            path: at(tags::ROWS)
        })
    );
    assert_eq!(
        edit(
            &file,
            &[Edit::replace(
                at(tags::ROWS),
                bytes(tags::ROWS, Vr::Us, &[1, 2, 3])
            )]
        ),
        Err(EditError::Unencodable {
            path: at(tags::ROWS),
            source: EncodeError::OddLengthValue {
                vr: "US",
                length: 3
            }
        })
    );
    let deferred = DeferredValue {
        range: ByteRange {
            offset: 0,
            length: 4,
        },
        byte_order: ByteOrder::LittleEndian,
    };
    assert_eq!(
        edit(
            &file,
            &[Edit::replace(
                at(tags::ROWS),
                DataElement::new(tags::ROWS, Vr::Us, Value::Deferred(deferred))
            )]
        ),
        Err(EditError::Unencodable {
            path: at(tags::ROWS),
            source: EncodeError::DeferredValue { tag: tags::ROWS }
        })
    );
}

#[test]
fn lengths_that_cannot_be_adjusted_and_conflicting_edits_are_refused() {
    // Covers: REQ-PARSE-0014
    let (file, offsets) = refusals();
    let name = at(tags::PATIENT_NAME);
    assert_eq!(
        edit(
            &file,
            &[
                Edit::remove(name.clone()),
                Edit::replace(name.clone(), pn(b"X "))
            ]
        ),
        Err(EditError::Conflicting { path: name.clone() })
    );
    // (0008,0000) holds 0: removing from its group would take it below zero.
    let uid = at(tags::SOP_INSTANCE_UID);
    assert_eq!(
        edit(&file, &[Edit::remove(uid.clone())]),
        Err(EditError::LengthOverflow {
            path: uid,
            offset: offsets[0] + 8
        })
    );
    assert_eq!(
        edit(&file, &[Edit::replace(name.clone(), pn(b"ANONYMOUS "))]),
        Err(EditError::UnreadableGroupLength {
            path: name.clone(),
            offset: offsets[3]
        })
    );
}

#[test]
fn a_replacement_shrinking_more_than_a_short_group_length_holds_is_refused() {
    // Covers: REQ-PARSE-0014
    // As in a corpus file (#156): a sequence whose Group Length (PS3.5 §7.2) counts less than the
    // group, and in its item a value replaced by a shorter one. The editor adjusts a Group Length
    // by the change in size and never recomputes it (REQ-PARSE-0014, the design of #92), so a
    // shrink past what it holds takes it below zero.
    for (ts, enc) in [
        (EXPLICIT, LE),
        (BIG_ENDIAN, BE),
        (IMPLICIT, IM),
        (DEFLATED, LE),
    ] {
        // A deflated data set is edited inflated, and offsets are the inflated stream's.
        let deflated = ts.is_deflated();
        let stream = |bytes: &[u8], start: usize| {
            if deflated {
                inflate(&bytes[start..], usize::MAX).expect("inflates")
            } else {
                bytes.to_vec()
            }
        };
        let vr = if enc.explicit { Vr::Ob } else { Vr::Ow };
        let item = enc.item(true, &enc.element(tags::PIXEL_DATA, vr, &[7; 16]));
        let sequence = enc.sequence(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, true, &[item]);
        // 12: less than the 16 bytes the value shrinks by, and than the sequence.
        let dataset = [enc.group_length(0x0008, 12), sequence].concat();
        let (file, start) = part10(ts, &dataset);
        let pixels = path(&[
            PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
            PathStep::Item(0),
            PathStep::Tag(tags::PIXEL_DATA),
        ]);
        let base = if deflated { 0 } else { start };
        let group_length = base + 8;
        assert_eq!(
            edit(
                &file,
                &[Edit::replace(
                    pixels.clone(),
                    bytes(tags::PIXEL_DATA, vr, &[])
                )]
            ),
            Err(EditError::LengthOverflow {
                path: pixels.clone(),
                offset: u64::try_from(group_length).expect("fits")
            }),
            "{ts:?}"
        );

        // Shrinking by no more than it holds adjusts it, the sequence and the item alike.
        let edited = edit(
            &file,
            &[Edit::replace(pixels, bytes(tags::PIXEL_DATA, vr, &[7; 4]))],
        )
        .expect("edits");
        let (before, after) = (stream(&file, start), stream(&edited, start));
        assert_eq!(before.len() - after.len(), 12, "{ts:?}");
        let sequence_length = base + 12 + if enc.explicit { 8 } else { 4 };
        let item_length = sequence_length + 8;
        for offset in [group_length, sequence_length, item_length] {
            assert_eq!(
                field(&after, offset, enc.order) + 12,
                field(&before, offset, enc.order),
                "{ts:?}: the length field at {offset}"
            );
        }
    }
}

#[test]
fn edits_inside_what_another_edit_replaces_or_removes_conflict() {
    // Covers: REQ-PARSE-0014
    let dataset = nested(LE, None);
    let (file, _) = part10(EXPLICIT, &dataset);
    let sequence = at(tags::REFERENCED_IMAGE_SEQUENCE);
    let item = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
    ]);
    let rows = rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE);
    let columns = || bytes(tags::COLUMNS, Vr::Us, &[1, 0]);
    let cases = [
        vec![Edit::remove(sequence.clone()), Edit::remove(rows.clone())],
        vec![Edit::remove(rows.clone()), Edit::remove(sequence.clone())],
        vec![
            Edit::remove(sequence.clone()),
            Edit::insert(item.clone(), columns()),
        ],
        vec![
            Edit::insert(item.clone(), columns()),
            Edit::insert(item.clone(), columns()),
        ],
    ];
    for edits in cases {
        let later = edits[1].path().clone();
        assert_eq!(
            edit(&file, &edits),
            Err(EditError::Conflicting { path: later })
        );
    }
    // Inserting into one item while removing an element of another is fine.
    let other = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(1),
    ]);
    assert!(edit(&file, &[Edit::remove(rows), Edit::insert(other, columns())]).is_ok());
}

/// A UID element for the item tests: (0008,1155) "1.2.3".
fn uid_element() -> Vec<u8> {
    LE.element(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, b"1.2.3 ")
}

fn columns() -> DataElement<'static> {
    bytes(tags::COLUMNS, Vr::Us, &[1, 0])
}

fn columns_element() -> Vec<u8> {
    LE.element(tags::COLUMNS, Vr::Us, &[1, 0])
}

#[test]
fn insertions_where_a_defined_length_item_ends_and_the_next_element_starts_stay_apart() {
    // Covers: REQ-PARSE-0014
    // The item, and the sequence, end where Patient's Name starts: both insertions go there.
    let sequence = |content: &[u8]| {
        LE.sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            true,
            &[LE.item(true, content)],
        )
    };
    let name = LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    let (file, start) = part10(EXPLICIT, &[sequence(&uid_element()), name.clone()].concat());
    let item = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
    ]);
    let class = bytes(tags::REFERENCED_SOP_CLASS_UID, Vr::Ui, b"1.2\0");
    // In either order.
    for edits in [
        [
            Edit::insert(TagPath::default(), class.clone()),
            Edit::insert(item.clone(), columns()),
        ],
        [
            Edit::insert(item.clone(), columns()),
            Edit::insert(TagPath::default(), class.clone()),
        ],
    ] {
        let edited = edit(&file, &edits).expect("edits");
        let expected = [
            sequence(&[uid_element(), columns_element()].concat()),
            LE.element(tags::REFERENCED_SOP_CLASS_UID, Vr::Ui, b"1.2\0"),
            name.clone(),
        ]
        .concat();
        assert_eq!(&edited[start..], &expected[..]);
        assert!(read_file(&edited).is_ok());
    }
}

#[test]
fn insertions_where_nested_items_end_together_go_in_from_the_innermost_out() {
    // Covers: REQ-PARSE-0014
    // Two sequences and their items, all of defined length, all ending at the end of the input.
    let file_of = |inner: &[u8], outer_extra: &[u8], top_extra: &[u8]| {
        let inner_item = LE.item(true, inner);
        let inner_sequence = LE.sequence(
            tags::REFERENCED_SERIES_SEQUENCE,
            Vr::Sq,
            true,
            &[inner_item],
        );
        let outer_item = LE.item(true, &[inner_sequence, outer_extra.to_vec()].concat());
        let outer_sequence =
            LE.sequence(tags::REFERENCED_STUDY_SEQUENCE, Vr::Sq, true, &[outer_item]);
        [outer_sequence, top_extra.to_vec()].concat()
    };
    let (file, start) = part10(EXPLICIT, &file_of(&uid_element(), &[], &[]));
    let outer = [
        PathStep::Tag(tags::REFERENCED_STUDY_SEQUENCE),
        PathStep::Item(0),
    ];
    let inner = [
        &outer[..],
        &[
            PathStep::Tag(tags::REFERENCED_SERIES_SEQUENCE),
            PathStep::Item(0),
        ],
    ]
    .concat();
    let name = bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    let id = bytes(tags::PATIENT_ID, Vr::Lo, b"ID");
    let edits = [
        Edit::insert(TagPath::default(), name),
        Edit::insert(path(&outer), id),
        Edit::insert(path(&inner), columns()),
    ];
    let edited = edit(&file, &edits).expect("edits");
    let expected = file_of(
        &[uid_element(), columns_element()].concat(),
        &LE.element(tags::PATIENT_ID, Vr::Lo, b"ID"),
        &LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    );
    assert_eq!(&edited[start..], &expected[..]);
    assert!(read_file(&edited).is_ok());
}

#[test]
fn an_append_after_a_trailing_defined_length_sequence_goes_after_its_last_item() {
    // Covers: REQ-PARSE-0014
    let sequence = |content: &[u8]| {
        LE.sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            Vr::Sq,
            true,
            &[LE.item(true, content)],
        )
    };
    let (file, start) = part10(EXPLICIT, &sequence(&uid_element()));
    let item = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
    ]);
    let edits = [
        Edit::insert(
            TagPath::default(),
            bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        ),
        Edit::insert(item, columns()),
    ];
    let edited = edit(&file, &edits).expect("edits");
    let expected = [
        sequence(&[uid_element(), columns_element()].concat()),
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    ]
    .concat();
    assert_eq!(&edited[start..], &expected[..]);
}

#[test]
fn meta_edits_adjust_the_meta_group_length_whatever_the_group_edited() {
    // Covers: REQ-PARSE-0014
    // A stray element of another group in the File Meta Information is still counted by
    // (0002,0000), which bounds the region it is in.
    let stray = LE.element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100");
    let name = LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    let (file, start) = part10_with(EXPLICIT, &stray, &name);
    let meta_length = |bytes: &[u8]| field(bytes, 140, ByteOrder::LittleEndian);
    let charset = at(tags::SPECIFIC_CHARACTER_SET);

    let edited = edit(&file, &[Edit::remove_meta(charset.clone())]).expect("edits");
    assert_eq!(meta_length(&edited), meta_length(&file) - 18);
    assert_eq!(&edited[start - 18..], &name[..]);
    let read = read_file(&edited).expect("reads");
    assert!(
        read.meta
            .elements()
            .get(tags::SPECIFIC_CHARACTER_SET)
            .is_none()
    );

    let latin = bytes(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 192");
    let edited = edit(&file, &[Edit::replace_meta(charset, latin)]).expect("edits");
    assert_eq!(meta_length(&edited), meta_length(&file));
    let longer = bytes(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO 2022 IR 100");
    let charset = at(tags::SPECIFIC_CHARACTER_SET);
    let edited = edit(&file, &[Edit::replace_meta(charset, longer)]).expect("edits");
    assert_eq!(meta_length(&edited), meta_length(&file) + 6);
    assert_eq!(read_file(&edited).expect("reads").dataset.len(), 1);

    // Nothing outside group 0002 is put in.
    let top = TagPath::default();
    let id = bytes(tags::PATIENT_ID, Vr::Lo, b"ID");
    assert_eq!(
        edit(&file, &[Edit::insert_meta(top.clone(), id)]),
        Err(EditError::InvalidPath { path: top })
    );
}

#[test]
fn group_0002_goes_into_the_file_meta_information_only() {
    // Covers: REQ-PARSE-0014
    let dataset = nested(LE, None);
    let (file, _) = part10(EXPLICIT, &dataset);
    let source = || bytes(tags::SOURCE_APPLICATION_ENTITY_TITLE, Vr::Ae, b"EDITOR");
    let item = path(&[
        PathStep::Tag(tags::REFERENCED_IMAGE_SEQUENCE),
        PathStep::Item(0),
    ]);
    for path in [TagPath::default(), item] {
        assert_eq!(
            edit(&file, &[Edit::insert(path.clone(), source())]),
            Err(EditError::InvalidPath { path })
        );
    }
}

#[test]
fn an_insertion_at_the_end_of_the_meta_and_one_at_the_start_of_the_data_set_stay_apart() {
    // Covers: REQ-PARSE-0014
    // Both go where the File Meta Information ends and the data set starts. The data set's has
    // the lower tag — a command element no data set should hold, but nothing refuses it — so tag
    // order alone would put it into the File Meta Information. Group 0002 cannot be inserted into
    // the data set, so a group-0000 tag is the closest case the public API reaches.
    let error_comment = Tag::new(0x0000, 0x0902);
    let name = LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN");
    let (file, start) = part10(EXPLICIT, &name);
    let creator = || bytes(tags::PRIVATE_INFORMATION_CREATOR_UID, Vr::Ui, b"1.2.3\0");
    let comment = || bytes(error_comment, Vr::Lo, b"X ");
    for edits in [
        [
            Edit::insert_meta(TagPath::default(), creator()),
            Edit::insert(TagPath::default(), comment()),
        ],
        [
            Edit::insert(TagPath::default(), comment()),
            Edit::insert_meta(TagPath::default(), creator()),
        ],
    ] {
        let edited = edit(&file, &edits).expect("edits");
        let meta_element = LE.element(tags::PRIVATE_INFORMATION_CREATOR_UID, Vr::Ui, b"1.2.3\0");
        let dataset_element = LE.element(error_comment, Vr::Lo, b"X ");
        let expected_meta_length = field(&file, 140, ByteOrder::LittleEndian) + len(&meta_element);
        assert_eq!(
            field(&edited, 140, ByteOrder::LittleEndian),
            expected_meta_length
        );
        let expected = [
            &file[..140],
            &expected_meta_length.to_le_bytes()[..],
            &file[144..start],
            &meta_element,
            &dataset_element,
            &name,
        ]
        .concat();
        assert_eq!(edited, expected);
        let read = read_file(&edited).expect("reads");
        assert!(
            read.meta
                .elements()
                .get(tags::PRIVATE_INFORMATION_CREATOR_UID)
                .is_some()
        );
        assert!(read.dataset.get(error_comment).is_some());
    }
}

// ---- Bare data sets (REQ-PARSE-0007) ------------------------------------------------------------

/// Reading that takes a bare data set, as [`edit_file`] then edits one.
fn raw() -> ReadOptions {
    ReadOptions::new().with_allow_raw(true)
}

/// Edit options giving `given` as the transfer syntax of a bare data set, if it is given.
fn edit_options(given: Option<TransferSyntax>) -> EditOptions {
    given.map_or_else(EditOptions::new, |ts| {
        EditOptions::new().with_transfer_syntax(ts)
    })
}

/// [`edit_file_with`] on a bare data set, its transfer syntax given if `given` is.
fn edit_bare(
    bare: &[u8],
    edits: &[Edit<'_>],
    given: Option<TransferSyntax>,
) -> Result<Vec<u8>, EditError> {
    edit_file_with(bare, edits, &raw(), &edit_options(given))
}

/// The edit of Rows in the first item of [`nested`] that grows it by two bytes.
fn rows_edit() -> Edit<'static> {
    Edit::replace(
        rows_in_first_item(tags::REFERENCED_IMAGE_SEQUENCE),
        bytes(tags::ROWS, Vr::Us, &[0x00, 0x02, 0x00, 0x04]),
    )
}

/// The leading group-0002 elements of a bare data set, with their Group Length, in `enc`:
/// Media Storage SOP Class UID, and a Transfer Syntax UID naming `declared` if given.
fn meta_group(enc: Enc, declared: Option<TransferSyntax>) -> Vec<u8> {
    let mut elements = enc.element(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3\0");
    if let Some(ts) = declared {
        let mut uid = ts.uid().as_bytes().to_vec();
        if uid.len() % 2 == 1 {
            uid.push(0);
        }
        elements.extend(enc.element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, &uid));
    }
    [enc.group_length(0x0002, len(&elements)), elements].concat()
}

/// Two empty values, which read as well byte-swapped, as (0800,2000) and (1000,1000): nothing
/// tells the byte order, so no encoding is inferred.
fn ambiguous() -> Vec<u8> {
    [
        LE.element(tags::STUDY_DATE, Vr::Da, b""),
        LE.element(tags::PATIENT_NAME, Vr::Pn, b""),
    ]
    .concat()
}

#[test]
fn a_bare_data_set_is_edited_in_the_encoding_inferred_as_its_part10_twin_is() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    for (ts, enc) in [(IMPLICIT, IM), (EXPLICIT, LE), (BIG_ENDIAN, BE)] {
        let bare = nested(enc, None);
        let (file, start) = part10(ts, &bare);
        let edited = edit_bare(&bare, &[rows_edit()], None).expect("edits");
        let twin = edit(&file, &[rows_edit()]).expect("edits");
        assert_eq!(
            edited,
            &twin[start..],
            "{ts:?}: as the data set of its twin"
        );
        check_nested_edit(&bare, &edited, 0, enc, false);

        let read = dcmkit_parser::read_file_with(&edited, raw()).expect("reads");
        assert_eq!(read.meta.transfer_syntax(), Some(ts));
        let item = &read
            .dataset
            .get(tags::REFERENCED_IMAGE_SEQUENCE)
            .and_then(DataElement::items)
            .expect("items")[0];
        assert_eq!(
            value_of(item, tags::ROWS),
            [0x00, 0x02, 0x00, 0x04],
            "{ts:?}"
        );

        // So too, given the transfer syntax it is in.
        assert_eq!(edit_bare(&bare, &[rows_edit()], Some(ts)), Ok(edited));
    }
}

#[test]
fn a_bare_data_set_comes_back_byte_for_byte_without_edits() {
    // Covers: REQ-PARSE-0014
    let odd = LE.element(tags::PATIENT_ID, Vr::Lo, b"ODD");
    for (ts, bare) in [
        (IMPLICIT, nested(IM, None)),
        (EXPLICIT, [nested(LE, None), odd].concat()),
        (BIG_ENDIAN, nested(BE, None)),
        (
            IMPLICIT,
            [meta_group(LE, Some(IMPLICIT)), nested(IM, None)].concat(),
        ),
    ] {
        for given in [None, Some(ts)] {
            assert_eq!(edit_bare(&bare, &[], given).as_ref(), Ok(&bare), "{ts:?}");
        }
        let no_op = Edit::replace(
            at(tags::PATIENT_NAME),
            bytes(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
        );
        assert_eq!(
            edit_bare(&bare, &[no_op], None).as_ref(),
            Ok(&bare),
            "{ts:?}"
        );
    }
    let deflated = deflate(&nested(LE, None));
    assert_eq!(
        edit_bare(&deflated, &[], Some(DEFLATED)).as_ref(),
        Ok(&deflated)
    );
}

#[test]
fn a_given_transfer_syntax_edits_a_bare_data_set_that_reads_more_than_one_way() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    let bare = ambiguous();
    let name = || Edit::replace(at(tags::PATIENT_NAME), pn(b"ANON"));
    assert_eq!(
        edit_bare(&bare, &[name()], None),
        Err(EditError::Read(ParseError::UnrecognizedEncoding {
            offset: 0,
            part: EncodingPart::Dataset,
        }))
    );
    let edited = edit_bare(&bare, &[name()], Some(EXPLICIT)).expect("edits");
    let (file, start) = part10(EXPLICIT, &bare);
    assert_eq!(edited, &edit(&file, &[name()]).expect("edits")[start..]);

    // Given the other byte order, the same bytes are another data set, in which the path names
    // nothing.
    assert_eq!(
        edit_bare(&bare, &[name()], Some(BIG_ENDIAN)),
        Err(EditError::NotFound {
            path: at(tags::PATIENT_NAME)
        })
    );
}

#[test]
fn a_bare_deflated_data_set_given_is_inflated_edited_and_deflated_again() {
    // Covers: REQ-PARSE-0014
    let plain = nested(LE, None);
    let bare = deflate(&plain);
    let edited = edit_bare(&bare, &[rows_edit()], Some(DEFLATED)).expect("edits");
    let inflated = inflate(&edited, usize::MAX).expect("inflates");
    assert_eq!(
        inflated,
        edit_bare(&plain, &[rows_edit()], None).expect("edits")
    );
    // Deflated, the first bytes read as no data set: nothing is inferred.
    assert_eq!(
        edit_bare(&bare, &[rows_edit()], None),
        Err(EditError::Read(ParseError::UnrecognizedEncoding {
            offset: 0,
            part: EncodingPart::Dataset,
        }))
    );

    // Inflation is bounded by the options' limit.
    let tight = raw().with_limits(Limits::new().with_max_inflated_len(16));
    let given = EditOptions::new().with_transfer_syntax(DEFLATED);
    assert_eq!(
        edit_file_with(&bare, &[rows_edit()], &tight, &given),
        Err(EditError::Read(ParseError::Decode {
            offset: 0,
            source: DecodeError::InflatedSizeExceeded { limit: 16 }
        }))
    );

    // After leading group-0002 elements that declare it, the data set is inflated as in a
    // Part-10 file.
    let meta = meta_group(LE, Some(DEFLATED));
    let bare = [meta.clone(), deflate(&plain)].concat();
    let edited = edit_bare(&bare, &[rows_edit()], None).expect("edits");
    assert_eq!(&edited[..meta.len()], &meta[..]);
    let (file, start) = part10(DEFLATED, &plain);
    let twin = edit(&file, &[rows_edit()]).expect("edits");
    assert_eq!(&edited[meta.len()..], &twin[start..]);
}

#[test]
fn input_that_is_no_data_set_is_refused_as_the_reader_refuses_it() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    let text = b"Patient: DOE^JOHN\nStudy: CT chest\n".repeat(8);
    let edits = [Edit::remove(at(tags::PATIENT_NAME))];
    for (input, short) in [(&text[..], false), (&b"DICOM"[..], true)] {
        assert_eq!(
            edit_bare(input, &edits, None),
            Err(EditError::Read(ParseError::UnrecognizedEncoding {
                offset: 0,
                part: EncodingPart::Dataset,
            }))
        );
        assert_eq!(
            dcmkit_parser::read_file_with(input, raw()).err(),
            Some(ParseError::UnrecognizedEncoding {
                offset: 0,
                part: EncodingPart::Dataset,
            })
        );
        // Without allow_raw, as before: no Part-10 file, whatever transfer syntax is given.
        let expected = if short {
            ParseError::Truncated { offset: 5 }
        } else {
            ParseError::MissingMagic { offset: 128 }
        };
        assert_eq!(
            edit_file_with(input, &edits, &options(), &edit_options(Some(EXPLICIT))),
            Err(EditError::Read(expected))
        );
    }
    // A bare data set lacks the Part-10 header: without allow_raw it is no input to edit.
    let bare = [
        nested(LE, None),
        LE.element(tags::PATIENT_COMMENTS, Vr::Lt, &[b'A'; 32]),
    ]
    .concat();
    assert!(bare.len() > 132, "longer than File Preamble and `DICM`");
    assert_eq!(
        edit(&bare, &[]),
        Err(EditError::Read(ParseError::MissingMagic { offset: 128 }))
    );
    assert_eq!(edit_bare(&bare, &[], None).as_ref(), Ok(&bare));
}

#[test]
fn a_meta_edit_of_a_bare_data_set_without_group_0002_finds_nothing() {
    // Covers: REQ-PARSE-0014
    let bare = nested(LE, None);
    let class = || bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3\0");
    let class_path = || at(tags::MEDIA_STORAGE_SOP_CLASS_UID);
    for (edit, path) in [
        (Edit::replace_meta(class_path(), class()), class_path()),
        (Edit::remove_meta(class_path()), class_path()),
        (
            Edit::insert_meta(TagPath::default(), class()),
            TagPath::default(),
        ),
    ] {
        for given in [None, Some(EXPLICIT)] {
            assert_eq!(
                edit_bare(&bare, std::slice::from_ref(&edit), given),
                Err(EditError::NotFound { path: path.clone() })
            );
        }
    }
    // Nor does group 0002 go into the data set, where it would make File Meta Information.
    assert_eq!(
        edit_bare(&bare, &[Edit::insert(TagPath::default(), class())], None),
        Err(EditError::InvalidPath {
            path: TagPath::default()
        })
    );
}

#[test]
fn leading_group_0002_elements_are_edited_as_file_meta_information() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    // Explicit VR LE elements declaring Implicit VR LE for the data set, as in a Part-10 file:
    // the bare data set is the Part-10 twin without File Preamble and `DICM`.
    let plain = nested(IM, None);
    let (file, start) = part10(IMPLICIT, &plain);
    let bare = file[132..].to_vec();
    let edits = [
        Edit::replace_meta(
            at(tags::MEDIA_STORAGE_SOP_CLASS_UID),
            bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4.5\0"),
        ),
        Edit::insert_meta(
            TagPath::default(),
            bytes(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"EDITED"),
        ),
        rows_edit(),
    ];
    let twin = edit(&file, &edits).expect("edits");
    for given in [None, Some(EXPLICIT), Some(DEFLATED)] {
        let edited = edit_bare(&bare, &edits, given).expect("edits");
        assert_eq!(
            edited,
            &twin[132..],
            "{given:?}: as its twin, in the transfer syntax declared"
        );
        assert_eq!(
            field(&edited, 8, ByteOrder::LittleEndian),
            field(&bare, 8, ByteOrder::LittleEndian) + 4 + 14
        );
        check_nested_edit(
            &bare[start - 132..],
            &edited[start - 132 + 18..],
            0,
            IM,
            false,
        );
    }
    for protected in [
        tags::TRANSFER_SYNTAX_UID,
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
    ] {
        assert_eq!(
            edit_bare(&bare, &[Edit::remove_meta(at(protected))], None),
            Err(EditError::ProtectedElement {
                path: at(protected)
            })
        );
    }
    // Only group 0002 goes in there.
    assert_eq!(
        edit_bare(
            &bare,
            &[Edit::insert_meta(TagPath::default(), pn(b"DOE"))],
            None
        ),
        Err(EditError::InvalidPath {
            path: TagPath::default()
        })
    );
}

#[test]
fn after_group_0002_naming_no_transfer_syntax_the_data_set_is_inferred_anew_or_given() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    // The group in Implicit VR LE, the data set after it in Explicit VR Big Endian: each
    // encoding is inferred on its own, as the reader infers them.
    let meta = meta_group(IM, None);
    let plain = nested(BE, None);
    let bare = [meta.clone(), plain.clone()].concat();
    let class = Edit::replace_meta(
        at(tags::MEDIA_STORAGE_SOP_CLASS_UID),
        bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4\0"),
    );
    let edited = edit_bare(&bare, &[class, rows_edit()], None).expect("edits");
    let expected_meta = [
        IM.group_length(0x0002, field(&meta, 8, ByteOrder::LittleEndian) + 2),
        IM.element(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4\0"),
    ]
    .concat();
    assert_eq!(&edited[..expected_meta.len()], &expected_meta[..]);
    assert_eq!(
        &edited[expected_meta.len()..],
        edit_bare(&plain, &[rows_edit()], None).expect("edits")
    );
    let read = dcmkit_parser::read_file_with(&edited, raw()).expect("reads");
    assert_eq!(read.meta.transfer_syntax(), Some(BIG_ENDIAN));

    // A transfer syntax given is the data set's where none is inferred.
    let bare = [meta.clone(), ambiguous()].concat();
    let name = || Edit::replace(at(tags::PATIENT_NAME), pn(b"ANON"));
    let offset = u64::try_from(meta.len()).expect("fits");
    assert_eq!(
        edit_bare(&bare, &[name()], None),
        Err(EditError::Read(ParseError::UnrecognizedEncoding {
            offset,
            part: EncodingPart::Dataset,
        }))
    );
    assert_eq!(
        dcmkit_parser::read_file_with(&bare, raw()).err(),
        Some(ParseError::UnrecognizedEncoding {
            offset,
            part: EncodingPart::Dataset,
        })
    );
    let edited = edit_bare(&bare, &[name()], Some(EXPLICIT)).expect("edits");
    assert_eq!(&edited[..meta.len()], &meta[..]);
    assert_eq!(
        &edited[meta.len()..],
        edit_bare(&ambiguous(), &[name()], Some(EXPLICIT)).expect("edits")
    );
}

#[test]
fn group_0002_naming_an_unsupported_transfer_syntax_is_refused_as_the_reader_refuses_it() {
    // Covers: REQ-PARSE-0014
    let uid = LE.element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, b"1.2.3.4\0");
    let bare = [uid, nested(LE, None)].concat();
    let expected = ParseError::UnsupportedTransferSyntax {
        offset: 0,
        uid: Some("1.2.3.4".into()),
    };
    assert_eq!(
        dcmkit_parser::read_file_with(&bare, raw()).err(),
        Some(expected.clone())
    );
    for given in [None, Some(EXPLICIT)] {
        assert_eq!(
            edit_bare(&bare, &[], given),
            Err(EditError::Read(expected.clone()))
        );
    }
}

#[test]
fn a_part10_file_is_edited_as_before_whatever_allow_raw_and_the_transfer_syntax_given() {
    // Covers: REQ-PARSE-0014
    let class = Edit::replace_meta(
        at(tags::MEDIA_STORAGE_SOP_CLASS_UID),
        bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4\0"),
    );
    let mut files: Vec<Vec<u8>> = [
        (EXPLICIT, LE),
        (BIG_ENDIAN, BE),
        (IMPLICIT, IM),
        (DEFLATED, LE),
    ]
    .into_iter()
    .map(|(ts, enc)| part10(ts, &nested(enc, None)).0)
    .collect();
    // Damaged: cut short in the data set, and with no File Meta Information Group Length.
    let whole = files[0].clone();
    files.push(whole[..whole.len() - 3].to_vec());
    let mut no_group_length = whole.clone();
    no_group_length[132..136].copy_from_slice(&[0x02, 0x00, 0x01, 0x00]);
    files.push(no_group_length);
    let edit_sets: [&[Edit<'_>]; 4] = [
        &[],
        &[rows_edit()],
        &[class, rows_edit()],
        &[Edit::remove_meta(at(tags::TRANSFER_SYNTAX_UID))],
    ];
    for file in &files {
        for edits in edit_sets {
            let before = edit(file, edits);
            for read in [options(), raw()] {
                for given in [None, Some(IMPLICIT), Some(BIG_ENDIAN), Some(DEFLATED)] {
                    assert_eq!(
                        edit_file_with(file, edits, &read, &edit_options(given)),
                        before,
                        "allow_raw {}, given {given:?}",
                        read.allow_raw
                    );
                }
            }
        }
    }
}

// ---- The encoding a bare data set infers (REQ-PARSE-0007) ---------------------------------------

/// The leading group-0002 elements of a bare data set, as a refusal names them.
const META_GROUP: EncodingPart = EncodingPart::MetaGroup;
/// The data set of a bare data set, as a refusal names it.
const DATASET: EncodingPart = EncodingPart::Dataset;

/// [`EditError::EncodingChanged`] for the `part` at `offset`.
fn changed(
    offset: u64,
    part: EncodingPart,
    was: Option<TransferSyntax>,
    now: Option<TransferSyntax>,
) -> EditError {
    EditError::EncodingChanged {
        offset,
        part,
        was,
        now,
    }
}

/// Study Date, empty, and Patient's Name `DOE `, in Explicit VR Little Endian: only that byte
/// order reads the name's length as one the input holds, so the encoding infers.
fn study_and_name() -> Vec<u8> {
    [
        LE.element(tags::STUDY_DATE, Vr::Da, b""),
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE "),
    ]
    .concat()
}

/// An element of `tag` with an empty value in Explicit VR Little Endian, its VR CS whatever the
/// tag: it reads as well byte-swapped.
fn empty(tag: Tag) -> Vec<u8> {
    LE.element(tag, Vr::Cs, b"")
}

#[test]
fn an_edit_after_which_the_first_elements_infer_no_encoding_is_refused() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    let bare = study_and_name();
    let name = |value: &[u8]| Edit::replace(at(tags::PATIENT_NAME), pn(value));
    for given in [None, Some(EXPLICIT)] {
        // Emptied, the name reads as well byte-swapped: the output infers nothing. Giving the
        // transfer syntax exempts no first elements that infer one.
        assert_eq!(
            edit_bare(&bare, &[name(b"")], given),
            Err(changed(0, DATASET, Some(EXPLICIT), None)),
            "{given:?}"
        );
        assert_eq!(
            edit_bare(&bare, &[Edit::remove(at(tags::PATIENT_NAME))], given),
            Err(changed(0, DATASET, Some(EXPLICIT), None)),
            "{given:?}"
        );
        // Another name of a length only Little Endian holds: inferred as before.
        let edited = edit_bare(&bare, &[name(b"ANON")], given).expect("edits");
        let read = dcmkit_parser::read_file_with(&edited, raw()).expect("reads");
        assert_eq!(read.meta.transfer_syntax(), Some(EXPLICIT));
    }
    // A Part-10 file declares its transfer syntax: nothing is inferred, nothing refused.
    let (file, start) = part10(EXPLICIT, &bare);
    let edited = edit(&file, &[name(b"")]).expect("edits");
    assert_eq!(&edited[start..], ambiguous());
}

#[test]
fn an_insertion_that_pushes_the_telling_element_out_of_the_first_eight_is_refused() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    // Seven empty values, then the name, the eighth element: only it tells the byte order.
    let bare = [
        empty(tags::IMAGE_TYPE),
        empty(tags::INSTANCE_CREATION_DATE),
        empty(tags::INSTANCE_CREATION_TIME),
        empty(tags::SOP_CLASS_UID),
        empty(tags::SOP_INSTANCE_UID),
        empty(tags::STUDY_DATE),
        empty(tags::SERIES_DATE),
        LE.element(tags::PATIENT_NAME, Vr::Pn, b"DOE "),
    ]
    .concat();
    let insert = |tag| Edit::insert(TagPath::default(), bytes(tag, Vr::Cs, b""));
    assert_eq!(
        edit_bare(&bare, &[insert(tags::SPECIFIC_CHARACTER_SET)], None),
        Err(changed(0, DATASET, Some(EXPLICIT), None))
    );
    // One inserted after the first eight changes nothing the reader infers from.
    let edited = edit_bare(&bare, &[insert(tags::PATIENT_ID)], None).expect("edits");
    assert_eq!(&edited[..bare.len()], &bare[..]);
}

#[test]
fn an_edit_after_which_the_first_elements_infer_another_encoding_is_refused() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    // Empty values whose tags ascend among the first eight in Little Endian, which Extended Code
    // Value breaks byte-swapped, as (0800,0101) after (0800,2000). Series Number, the ninth, goes
    // back in Little Endian, (0020,0011) after (0020,0100), and on byte-swapped, (2000,1100)
    // after (2000,0001).
    let bare = [
        empty(tags::RECOGNITION_CODE),
        empty(tags::STUDY_DATE),
        empty(tags::EXTENDED_CODE_VALUE),
        empty(tags::PATIENT_NAME),
        empty(tags::PATIENT_ID),
        empty(tags::CONTRAST_BOLUS_AGENT),
        empty(tags::SCANNING_SEQUENCE),
        empty(tags::TEMPORAL_POSITION_IDENTIFIER),
        empty(tags::SERIES_NUMBER),
    ]
    .concat();
    let read = dcmkit_parser::read_file_with(&bare, raw()).expect("reads");
    assert_eq!(read.meta.transfer_syntax(), Some(EXPLICIT));
    // Without Extended Code Value, Series Number comes among the first eight, which then ascend
    // byte-swapped only: the output reads as Explicit VR Big Endian.
    let removal = Edit::remove(at(tags::EXTENDED_CODE_VALUE));
    let refused = Err(changed(0, DATASET, Some(EXPLICIT), Some(BIG_ENDIAN)));
    assert_eq!(
        edit_bare(&bare, std::slice::from_ref(&removal), None),
        refused
    );
    assert_eq!(
        edit_bare(&bare, std::slice::from_ref(&removal), Some(EXPLICIT)),
        refused
    );
    let (file, start) = part10(EXPLICIT, &bare);
    let edited = edit(&file, &[removal]).expect("a Part-10 file infers nothing");
    let output = &edited[start..];
    let read = dcmkit_parser::read_file_with(output, raw()).expect("reads");
    assert_eq!(read.meta.transfer_syntax(), Some(BIG_ENDIAN), "as refused");
}

#[test]
fn first_elements_that_infer_nothing_may_come_to_infer_the_transfer_syntax_given_only() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    // (0100,0010), (0100,0008) and Patient ID, empty: descending in either byte order, so they
    // infer nothing, and are edited in the transfer syntax given.
    let first = Tag::new(0x0100, 0x0010);
    let second = Tag::new(0x0100, 0x0008);
    let bare = [empty(first), empty(second), empty(tags::PATIENT_ID)].concat();
    assert_eq!(
        edit_bare(&bare, &[], None),
        Err(EditError::Read(ParseError::UnrecognizedEncoding {
            offset: 0,
            part: EncodingPart::Dataset,
        }))
    );
    // Still none: an empty Patient's Birth Date goes first, and the rest descends as before.
    let birth_date = Edit::insert(
        TagPath::default(),
        bytes(tags::PATIENT_BIRTH_DATE, Vr::Da, b""),
    );
    let edited = edit_bare(&bare, &[birth_date], Some(EXPLICIT)).expect("edits");
    assert_eq!(edited.len(), bare.len() + 8);
    // Without the second, they ascend byte-swapped, as (0001,1000) and (1000,2000): Explicit VR
    // Big Endian, not the one given.
    assert_eq!(
        edit_bare(&bare, &[Edit::remove(at(second))], Some(EXPLICIT)),
        Err(changed(0, DATASET, None, Some(BIG_ENDIAN)))
    );
    // Given that one, the output infers it: taken.
    let given = edit_bare(&ambiguous(), &[], Some(BIG_ENDIAN)).expect("taken");
    assert_eq!(given, ambiguous());
    let name = Edit::replace(at(tags::PATIENT_NAME), pn(b"ANON"));
    let edited = edit_bare(&ambiguous(), &[name], Some(EXPLICIT)).expect("edits");
    let read = dcmkit_parser::read_file_with(&edited, raw()).expect("reads");
    assert_eq!(read.meta.transfer_syntax(), Some(EXPLICIT));
}

#[test]
fn the_data_set_after_group_0002_naming_no_transfer_syntax_must_infer_as_before() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    let name = Edit::replace(at(tags::PATIENT_NAME), pn(b""));
    let meta = meta_group(LE, None);
    let bare = [meta.clone(), study_and_name()].concat();
    let offset = u64::try_from(meta.len()).expect("fits");
    // The data set after them infers on its own, and no longer does once the name is empty.
    assert_eq!(
        edit_bare(&bare, std::slice::from_ref(&name), None),
        Err(changed(offset, DATASET, Some(EXPLICIT), None))
    );
    // Given, the data set is in the one given, inferred or not.
    let edited = edit_bare(&bare, std::slice::from_ref(&name), Some(EXPLICIT)).expect("edits");
    assert_eq!(&edited[meta.len()..], ambiguous());
    // Named by the group, it is not inferred either.
    let meta = meta_group(LE, Some(EXPLICIT));
    let bare = [meta.clone(), study_and_name()].concat();
    let edited = edit_bare(&bare, &[name], None).expect("edits");
    assert_eq!(&edited[meta.len()..], ambiguous());
}

#[test]
fn a_refusal_names_the_part_whose_encoding_does_not_infer() {
    // Covers: REQ-PARSE-0007, REQ-PARSE-0014
    // A leading Media Storage SOP Class UID cut short: group 0002 leads, its end is not found,
    // and its first element reads in no encoding, its value running past the end of the input.
    let class = LE.element(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4\0");
    let cut_group = class[..class.len() - 4].to_vec();
    // Text: no group 0002 leads, and the data set at offset 0 reads in no encoding.
    let text = b"Patient: DOE^JOHN\nStudy: CT chest\n".repeat(8);
    // Group 0002 naming no transfer syntax, then a data set that reads more than one way.
    let meta = meta_group(LE, None);
    let after_group = [meta.clone(), ambiguous()].concat();
    let end = u64::try_from(meta.len()).expect("fits");
    for (name, input, offset, part) in [
        ("cut group", &cut_group, 0, EncodingPart::MetaGroup),
        ("text", &text, 0, EncodingPart::Dataset),
        ("after group", &after_group, end, EncodingPart::Dataset),
    ] {
        let unrecognized = ParseError::UnrecognizedEncoding { offset, part };
        assert_eq!(
            dcmkit_parser::read_file_with(input, raw()).err(),
            Some(unrecognized.clone()),
            "{name}"
        );
        assert_eq!(
            edit_bare(input, &[], None),
            Err(EditError::Read(unrecognized.clone())),
            "{name}"
        );
        let message = unrecognized.to_string();
        let named = match part {
            EncodingPart::MetaGroup => "leading group 0002",
            _ => "data set",
        };
        assert!(
            message.contains(&format!("the {named} at byte offset {offset}")),
            "{message}"
        );
    }
    // Input not recognizably DICOM leaves a recovering read nothing to recover: refused alike.
    assert_eq!(
        dcmkit_parser::read_file_recovering(&cut_group, raw()).map(drop),
        Err(ParseError::UnrecognizedEncoding {
            offset: 0,
            part: EncodingPart::MetaGroup,
        })
    );

    // An edit that changes what a part infers names the part as well.
    let error = changed(0, META_GROUP, Some(EXPLICIT), None).to_string();
    assert!(
        error.contains("leading group 0002 at byte offset 0"),
        "{error}"
    );
    let error = changed(end, DATASET, Some(EXPLICIT), None).to_string();
    assert!(
        error.contains(&format!("data set at byte offset {end}")),
        "{error}"
    );
}

#[test]
fn an_edit_that_lays_a_bare_data_set_out_otherwise_is_refused() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    // Led by one group-0002 element and no Group Length: without it, the data set alone.
    let class = LE.element(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3\0");
    let bare = [class, study_and_name()].concat();
    let read = dcmkit_parser::read_file_with(&bare, raw()).expect("reads");
    assert!(
        read.meta
            .elements()
            .get(tags::MEDIA_STORAGE_SOP_CLASS_UID)
            .is_some()
    );
    let removal = Edit::remove_meta(at(tags::MEDIA_STORAGE_SOP_CLASS_UID));
    assert_eq!(
        edit_bare(&bare, &[removal], None),
        Err(changed(0, META_GROUP, Some(EXPLICIT), Some(EXPLICIT)))
    );
    // Replaced, it leads still.
    let replacement = Edit::replace_meta(
        at(tags::MEDIA_STORAGE_SOP_CLASS_UID),
        bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4\0"),
    );
    let edited = edit_bare(&bare, &[replacement], None).expect("edits");
    assert_eq!(edited.len(), bare.len() + 2);
}

// ---- Damaged File Meta Information (REQ-DEID-0005) ----------------------------------------------

/// Media Storage SOP Class UID (0002,0002) holding `uid`, in `enc`.
fn class_element(enc: Enc, uid: &[u8]) -> Vec<u8> {
    enc.element(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, uid)
}

/// Transfer Syntax UID (0002,0010) naming `uid`, in `enc`, NUL-padded to even length.
fn ts_element(enc: Enc, uid: &str) -> Vec<u8> {
    let mut value = uid.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    enc.element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, &value)
}

/// Implementation Version Name (0002,0013) as [`version`] inserts it, in `enc`.
fn version_element(enc: Enc) -> Vec<u8> {
    enc.element(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"EDITED")
}

/// A Part-10 file of the File Preamble, `DICM`, then `meta` and `dataset` exactly as given.
fn with_meta(meta: &[u8], dataset: &[u8]) -> Vec<u8> {
    [&[0; 128][..], b"DICM", meta, dataset].concat()
}

/// The data set of the damaged files: Patient's Name, in `enc`.
fn doe(enc: Enc) -> Vec<u8> {
    enc.element(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN")
}

/// An edit of the data set that shrinks it by four bytes.
fn anon() -> Edit<'static> {
    Edit::replace(
        at(tags::PATIENT_NAME),
        bytes(tags::PATIENT_NAME, Vr::Pn, b"ANON"),
    )
}

/// Two edits of the File Meta Information that grow it by sixteen bytes: Media Storage SOP Class
/// UID replaced by a longer one, and Implementation Version Name inserted after the Transfer
/// Syntax UID.
fn meta_edits() -> [Edit<'static>; 2] {
    [
        Edit::replace_meta(
            at(tags::MEDIA_STORAGE_SOP_CLASS_UID),
            bytes(tags::MEDIA_STORAGE_SOP_CLASS_UID, Vr::Ui, b"1.2.3.4\0"),
        ),
        Edit::insert_meta(
            TagPath::default(),
            bytes(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"EDITED"),
        ),
    ]
}

/// The group-0002 elements of the damaged files after the Group Length, in `enc`, as read, and as
/// [`meta_edits`] leave them.
fn meta_before_and_after(enc: Enc) -> (Vec<u8>, Vec<u8>) {
    let ts = ts_element(enc, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let before = [class_element(enc, b"1.2.3\0"), ts.clone()].concat();
    let after = [class_element(enc, b"1.2.3.4\0"), ts, version_element(enc)].concat();
    (before, after)
}

#[test]
fn a_wrong_meta_group_length_is_adjusted_by_the_change_and_stays_as_wrong() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    let (elements, edited_elements) = meta_before_and_after(LE);
    let dataset = doe(LE);
    // Too small, so that the Transfer Syntax UID straddles the end it gives, as some files have
    // it; too large, so that the end falls inside the data set's first element.
    for off in [-4, 2] {
        let wrong = len(&elements).checked_add_signed(off).expect("fits");
        let file = with_meta(
            &[LE.group_length(0x0002, wrong), elements.clone()].concat(),
            &dataset,
        );
        let start = file.len() - dataset.len();
        assert_eq!(edit(&file, &[]), Ok(file.clone()), "off by {off}");
        assert_eq!(
            edit(&file, &[anon()]),
            Ok([
                &file[..start],
                &LE.element(tags::PATIENT_NAME, Vr::Pn, b"ANON")
            ]
            .concat()),
            "off by {off}"
        );
        let expected = [
            &file[..140],
            &(wrong + 16).to_le_bytes()[..],
            &edited_elements,
            &dataset,
        ]
        .concat();
        assert_eq!(edit(&file, &meta_edits()), Ok(expected), "off by {off}");
    }

    // Too large by exactly the data set's first element, the group reads up to where the Group
    // Length says: the File Meta Information ends there, as in every file not damaged, and the
    // element is in it.
    let study_date = LE.element(tags::STUDY_DATE, Vr::Da, b"20260101");
    let swallowing = len(&elements) + len(&dataset);
    let file = with_meta(
        &[LE.group_length(0x0002, swallowing), elements].concat(),
        &[dataset, study_date].concat(),
    );
    assert_eq!(
        edit(&file, &[anon()]),
        Err(EditError::NotFound {
            path: at(tags::PATIENT_NAME)
        })
    );
    let in_meta = Edit::replace_meta(at(tags::PATIENT_NAME), pn(b"ANON"));
    assert!(edit(&file, &[in_meta]).is_ok());
}

#[test]
fn a_meta_group_length_ending_between_elements_or_at_the_end_is_laid_out_as_before() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    let (elements, _) = meta_before_and_after(LE);
    let version = version_element(LE);
    let dataset = doe(LE);

    // Too small by exactly the last group-0002 element: the group reads up to where the Group
    // Length says, so the File Meta Information ends there, as it always has, and the element
    // left over is the data set's first.
    let file = with_meta(
        &[LE.group_length(0x0002, len(&elements)), elements.clone()].concat(),
        &[version.clone(), dataset.clone()].concat(),
    );
    let start = 144 + elements.len();
    assert_eq!(edit(&file, &[]), Ok(file.clone()));
    let anonymous = LE.element(tags::PATIENT_NAME, Vr::Pn, b"ANON");
    assert_eq!(
        edit(&file, &[anon()]),
        Ok([&file[..start], &version, &anonymous].concat())
    );
    let renamed = Edit::replace(
        at(tags::IMPLEMENTATION_VERSION_NAME),
        bytes(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"OTHER "),
    );
    let other = LE.element(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"OTHER ");
    assert_eq!(
        edit(&file, &[renamed]),
        Ok([&file[..start], &other, &dataset].concat())
    );
    let into_dataset = Edit::insert(
        TagPath::default(),
        bytes(tags::PRIVATE_INFORMATION_CREATOR_UID, Vr::Ui, b"1.2.3\0"),
    );
    assert_eq!(
        edit(&file, &[into_dataset]),
        Err(EditError::InvalidPath {
            path: TagPath::default()
        })
    );

    // Ending exactly at the end of the input: an empty data set.
    let file = with_meta(
        &[LE.group_length(0x0002, len(&elements)), elements.clone()].concat(),
        &[],
    );
    assert_eq!(edit(&file, &[]), Ok(file.clone()));
    let [_, insert_version] = meta_edits();
    assert_eq!(
        edit(&file, &[insert_version]),
        Ok([
            &file[..140],
            &(len(&elements) + len(&version)).to_le_bytes()[..],
            &elements,
            &version,
        ]
        .concat())
    );
    let appended = Edit::insert(TagPath::default(), pn(b"ANON"));
    assert_eq!(
        edit(&file, &[appended]),
        Ok([&file[..], &anonymous].concat())
    );
}

#[test]
fn a_missing_meta_group_length_is_not_created() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    let (elements, edited_elements) = meta_before_and_after(LE);
    let dataset = doe(LE);
    let file = with_meta(&elements, &dataset);
    let start = file.len() - dataset.len();
    assert_eq!(edit(&file, &[]), Ok(file.clone()));
    assert_eq!(
        edit(&file, &[anon()]),
        Ok([
            &file[..start],
            &LE.element(tags::PATIENT_NAME, Vr::Pn, b"ANON")
        ]
        .concat())
    );
    assert_eq!(
        edit(&file, &meta_edits()),
        Ok([&file[..132], &edited_elements, &dataset].concat())
    );
}

#[test]
fn a_meta_in_implicit_vr_is_edited_in_implicit_vr() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    let (elements, edited_elements) = meta_before_and_after(IM);
    let group_length = len(&elements);
    // A data set in the transfer syntax the group names, Explicit VR Little Endian.
    let dataset = doe(LE);
    let file = with_meta(
        &[IM.group_length(0x0002, group_length), elements].concat(),
        &dataset,
    );
    let start = file.len() - dataset.len();
    assert_eq!(edit(&file, &[]), Ok(file.clone()));
    assert_eq!(
        edit(&file, &[anon()]),
        Ok([
            &file[..start],
            &LE.element(tags::PATIENT_NAME, Vr::Pn, b"ANON")
        ]
        .concat())
    );
    let expected = [
        &file[..140],
        &(group_length + 16).to_le_bytes()[..],
        &edited_elements,
        &dataset,
    ]
    .concat();
    assert_eq!(edit(&file, &meta_edits()), Ok(expected));
}

#[test]
fn a_damaged_meta_keeps_its_protections() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    let (explicit, _) = meta_before_and_after(LE);
    let (implicit, _) = meta_before_and_after(IM);
    let files = [
        with_meta(
            &[
                LE.group_length(0x0002, len(&explicit) - 4),
                explicit.clone(),
            ]
            .concat(),
            &doe(LE),
        ),
        with_meta(&explicit, &doe(LE)),
        with_meta(
            &[IM.group_length(0x0002, len(&implicit)), implicit].concat(),
            &doe(LE),
        ),
    ];
    for file in &files {
        for protected in [
            tags::TRANSFER_SYNTAX_UID,
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
        ] {
            assert_eq!(
                edit(file, &[Edit::remove_meta(at(protected))]),
                Err(EditError::ProtectedElement {
                    path: at(protected)
                })
            );
        }
        let into_meta = Edit::insert_meta(TagPath::default(), pn(b"ANON"));
        assert_eq!(
            edit(file, &[into_meta]),
            Err(EditError::InvalidPath {
                path: TagPath::default()
            })
        );
        let into_dataset = Edit::insert(
            TagPath::default(),
            bytes(tags::IMPLEMENTATION_VERSION_NAME, Vr::Sh, b"EDITED"),
        );
        assert_eq!(
            edit(file, &[into_dataset]),
            Err(EditError::InvalidPath {
                path: TagPath::default()
            })
        );
    }
}

#[test]
fn a_meta_naming_no_transfer_syntax_is_edited_only_given_one() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    let class = class_element(LE, b"1.2.3\0");
    let empty_ts = LE.element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, b"");
    for (ts, enc) in [(IMPLICIT, IM), (EXPLICIT, LE)] {
        let dataset = doe(enc);
        let anonymous = enc.element(tags::PATIENT_NAME, Vr::Pn, b"ANON");
        // No Transfer Syntax UID, an empty one, and no File Meta Information at all.
        for (meta, uid) in [
            (
                [LE.group_length(0x0002, len(&class)), class.clone()].concat(),
                None,
            ),
            (
                [
                    LE.group_length(0x0002, len(&class) + len(&empty_ts)),
                    class.clone(),
                    empty_ts.clone(),
                ]
                .concat(),
                Some(String::new()),
            ),
            (Vec::new(), None),
        ] {
            let file = with_meta(&meta, &dataset);
            let start = file.len() - dataset.len();
            let refused = Err(EditError::Read(ParseError::UnsupportedTransferSyntax {
                offset: 132,
                uid: uid.clone(),
            }));
            assert_eq!(edit(&file, &[]), refused, "{ts:?}, {uid:?}");
            assert_eq!(edit(&file, &[anon()]), refused, "{ts:?}, {uid:?}");
            for read in [options(), raw()] {
                let given = edit_file_with(&file, &[anon()], &read, &edit_options(Some(ts)));
                assert_eq!(
                    given,
                    Ok([&file[..start], &anonymous].concat()),
                    "{ts:?}, {uid:?}"
                );
            }
        }
    }
}

#[test]
fn a_meta_naming_an_unsupported_transfer_syntax_is_refused_whatever_is_given() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    // A private transfer syntax the library does not know, in a group in Implicit VR, as some old
    // files have it.
    let private = "1.2.3.4.5.6.7.8";
    let elements = [class_element(IM, b"1.2.3\0"), ts_element(IM, private)].concat();
    let file = with_meta(
        &[IM.group_length(0x0002, len(&elements)), elements].concat(),
        &doe(IM),
    );
    let refused = Err(EditError::Read(ParseError::UnsupportedTransferSyntax {
        offset: 132,
        uid: Some(private.into()),
    }));
    for given in [None, Some(IMPLICIT)] {
        let edited = edit_file_with(&file, &[anon()], &options(), &edit_options(given));
        assert_eq!(edited, refused, "{given:?}");
    }
}

#[test]
fn a_damaged_meta_whose_end_is_not_found_is_refused() {
    // Covers: REQ-PARSE-0014, REQ-DEID-0005
    let class = class_element(LE, b"1.2.3\0");
    let uid = ts_element(LE, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    // No Group Length, and the Transfer Syntax UID cut short by the end of the input.
    let cut = with_meta(
        &[class.clone(), uid[..uid.len() - 2].to_vec()].concat(),
        &[],
    );
    // A Group Length too small, and an element straddling its end whose VR is no VR.
    let mut unreadable = uid.clone();
    unreadable[4..6].copy_from_slice(b"\0\0");
    let unreadable = with_meta(
        &[
            LE.group_length(0x0002, len(&class) + 2),
            class.clone(),
            unreadable,
        ]
        .concat(),
        &doe(LE),
    );
    // In Implicit VR, an element whose length runs past the end of the input.
    let mut implicit = [
        class_element(IM, b"1.2.3\0"),
        ts_element(IM, uids::IMPLICIT_VR_LITTLE_ENDIAN),
    ]
    .concat();
    let long = len(&implicit) + 100;
    implicit.splice(4..8, long.to_le_bytes());
    let past_end = with_meta(&implicit, &doe(IM));
    // Each refused where reading stopped: at the element that does not read.
    for (file, offset, source) in [
        (cut, 146, DecodeError::UnexpectedEof),
        (unreadable, 158, DecodeError::UnknownVr([0, 0])),
        (past_end, 132, DecodeError::UnexpectedEof),
    ] {
        let refused = Err(EditError::Read(ParseError::Token(TokenError::Decode {
            offset,
            source,
        })));
        assert_eq!(edit(&file, &[anon()]), refused);
        assert_eq!(edit(&file, &meta_edits()), refused);
    }
}

#[test]
fn a_meta_cut_short_is_refused_in_either_vr() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0017
    // A right Group Length, the input cut between two group-0002 elements with nothing after
    // them: where the group would end is not known, in Explicit as in Implicit VR, whose Group
    // Length's value sits at the same bytes.
    for enc in [LE, IM] {
        let (elements, _) = meta_before_and_after(enc);
        let file = with_meta(
            &[enc.group_length(0x0002, len(&elements)), elements].concat(),
            &[],
        );
        let cut = &file[..file.len() - ts_element(enc, uids::EXPLICIT_VR_LITTLE_ENDIAN).len()];
        let refused = Err(EditError::Read(ParseError::Decode {
            offset: 144,
            source: DecodeError::UnexpectedEof,
        }));
        assert_eq!(
            edit_file(cut, &[], &options()),
            refused,
            "explicit: {}",
            enc.explicit
        );
        assert_eq!(
            edit(cut, &meta_edits()),
            refused,
            "explicit: {}",
            enc.explicit
        );
        // Whole, it is edited.
        assert_eq!(
            edit_file(&file, &[], &options()),
            Ok(file.clone()),
            "explicit: {}",
            enc.explicit
        );
    }
}
