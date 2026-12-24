//! A value of bytes under a tag the dictionary gives VR SQ, written in an Implicit VR frame — the
//! data set of an Implicit VR transfer syntax, or the items of a UN sequence in any (PS3.5
//! §6.2.2) — where a reader takes it for the dictionary's SQ and parses it as items (PS3.5 §7.1.3,
//! §7.5). It is written only as a UN, or an SQ, whose bytes are such items in Implicit VR Little
//! Endian; anything else is refused with `EncodeError::ValueUnderSequenceTag` (REQ-PARSE-0008,
//! REQ-PARSE-0010).

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::encoding::{
    EncodeError, EncodeOptions, SequenceLength, SequenceTagProblem, TransferSyntax, implicit_vr,
};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, PathStep, TagPath, Value};
use dcmkit::parser::{
    Edit, EditError, ReadOptions, TokenReader, TranscodeError, WriteError, WriteOptions, edit_file,
    encode_dataset, read_file, transcode, write_file,
};
use proptest::prelude::*;

const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const GE: TransferSyntax = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;
/// The syntaxes that hold every VR.
const WITH_VRS: [TransferSyntax; 3] = [EXPLICIT, BIG_ENDIAN, DEFLATED];

const SEQUENCE_TAG: Tag = tags::REFERENCED_SERIES_SEQUENCE;
const PRIVATE_CREATOR: Tag = Tag::new(0x0009, 0x0010);
const PRIVATE_SEQUENCE: Tag = Tag::new(0x0009, 0x1002);

/// Item (FFFE,E000), Item Delimitation Item (FFFE,E00D), little endian.
const ITEM: [u8; 4] = [0xFE, 0xFF, 0x00, 0xE0];
const ITEM_END: [u8; 4] = [0xFE, 0xFF, 0x0D, 0xE0];

/// (0010,0010) Patient's Name "AB", in Implicit VR Little Endian.
const NAME: [u8; 10] = [0x10, 0x00, 0x10, 0x00, 2, 0, 0, 0, b'A', b'B'];

/// One defined-length item holding [`NAME`].
fn defined_item() -> Vec<u8> {
    [&ITEM[..], &[10, 0, 0, 0], &NAME].concat()
}

/// One undefined-length item holding [`NAME`].
fn undefined_item() -> Vec<u8> {
    [&ITEM[..], &[0xFF; 4], &NAME, &ITEM_END, &[0; 4]].concat()
}

fn base() -> Dataset<'static> {
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        &b"1.2.3\0"[..],
    ));
    set.insert(DataElement::bytes(
        tags::SOP_INSTANCE_UID,
        Vr::Ui,
        &b"1.2.3.4\0"[..],
    ));
    set
}

fn file_with(element: DataElement<'static>) -> DicomFile<'static> {
    let mut set = base();
    set.insert(element);
    DicomFile::new(FileMeta::default(), set)
}

/// The refusal of `tag` of VR `vr`, for `problem`.
fn refusal(tag: Tag, vr: Vr, problem: SequenceTagProblem) -> EncodeError {
    EncodeError::ValueUnderSequenceTag {
        tag,
        vr: vr.code(),
        problem,
    }
}

/// The encoder's refusal in `result`, which must be one for [`SEQUENCE_TAG`] of VR `vr`.
fn refused_problem(result: Result<Vec<u8>, WriteError>, vr: Vr) -> SequenceTagProblem {
    match result {
        Err(WriteError::Encode(EncodeError::ValueUnderSequenceTag {
            tag,
            vr: code,
            problem,
        })) if tag == SEQUENCE_TAG && code == vr.code() => problem,
        other => panic!("expected a refusal of {SEQUENCE_TAG} {vr}, got {other:?}"),
    }
}

#[test]
fn a_value_of_another_vr_under_a_sequence_tag_is_refused_in_implicit_vr() {
    // Covers: REQ-PARSE-0008, REQ-PARSE-0010
    let cases: [(Vr, &'static [u8]); 4] = [
        (Vr::Ob, &[1, 2, 3, 4]),
        (Vr::Lo, b"AB"),
        (Vr::Ob, &[]),
        // Items, but under a VR that says they are not.
        (Vr::Ob, &[0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0]),
    ];
    for (vr, value) in cases {
        let file = file_with(DataElement::bytes(SEQUENCE_TAG, vr, value));
        for target in [IMPLICIT, GE] {
            let written =
                write_file(&file, target, WriteOptions::new()).map(|written| written.bytes);
            assert_eq!(
                refused_problem(written, vr),
                SequenceTagProblem::NotSequenceVr
            );
        }
        // Read from Explicit VR, where it is what it says, and converted.
        let explicit = write_file(&file, EXPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        let read = read_file(&explicit).expect("reads");
        assert_eq!(
            transcode(&read, IMPLICIT, WriteOptions::pass_through()).map(|written| written.bytes),
            Err(TranscodeError::Write(WriteError::Encode(refusal(
                SEQUENCE_TAG,
                vr,
                SequenceTagProblem::NotSequenceVr
            ))))
        );
    }
}

#[test]
fn a_un_whose_bytes_are_not_items_is_refused_in_implicit_vr() {
    // Covers: REQ-PARSE-0008, REQ-PARSE-0010
    let item = defined_item();
    let cases: [(&str, Vec<u8>, u64); 6] = [
        ("junk", vec![1, 2, 3, 4], 0),
        (
            "an item and trailing junk",
            [&item[..], &[9, 9]].concat(),
            18,
        ),
        ("a truncated item", item[..item.len() - 2].to_vec(), 0),
        (
            "an item whose content is junk",
            [&ITEM[..], &[4, 0, 0, 0], &[1, 2, 3, 4]].concat(),
            8,
        ),
        (
            "an undefined-length item never closed",
            [&ITEM[..], &[0xFF; 4], &NAME].concat(),
            0,
        ),
        // Padded to an even length, as written, a byte is left over after the item.
        ("an item and an odd byte", [&item[..], &[0]].concat(), 18),
    ];
    for (what, value, at) in cases {
        let file = file_with(DataElement::bytes(SEQUENCE_TAG, Vr::Un, value));
        match refused_problem(
            write_file(&file, IMPLICIT, WriteOptions::new()).map(|written| written.bytes),
            Vr::Un,
        ) {
            SequenceTagProblem::NotItems { offset, reason } => {
                assert_eq!(offset, at, "{what}: {reason}");
                assert!(!reason.is_empty());
            }
            other => panic!("{what}: {other:?}"),
        }
        let explicit = write_file(&file, EXPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        let read = read_file(&explicit).expect("reads");
        assert!(
            matches!(
                transcode(&read, IMPLICIT, WriteOptions::new()).map(|written| written.bytes),
                Err(TranscodeError::Write(WriteError::Encode(
                    EncodeError::ValueUnderSequenceTag {
                        problem: SequenceTagProblem::NotItems { .. },
                        ..
                    }
                )))
            ),
            "{what}"
        );
    }
}

#[test]
fn a_un_holding_items_is_written_and_reads_back_as_the_sequence() {
    // Covers: REQ-PARSE-0008, REQ-PARSE-0010
    let two = [defined_item(), undefined_item()].concat();
    for (value, count) in [(defined_item(), 1), (undefined_item(), 1), (two, 2)] {
        let file = file_with(DataElement::bytes(SEQUENCE_TAG, Vr::Un, value.clone()));
        let written = write_file(&file, IMPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        // Tag, length, and the bytes as they are.
        let header = [
            &[0x08, 0x00, 0x15, 0x11][..],
            &u32::try_from(value.len()).expect("short").to_le_bytes(),
        ]
        .concat();
        assert!(written.ends_with(&[&header[..], &value].concat()));
        let back = read_file(&written).expect("reads back");
        let element = back.dataset.get(SEQUENCE_TAG).expect("present");
        assert_eq!(element.vr, Vr::Sq);
        let items = element.items().expect("items");
        assert_eq!(items.len(), count);
        for item in items {
            let name = item
                .get(tags::PATIENT_NAME)
                .and_then(DataElement::value_bytes);
            assert_eq!(name, Some(&b"AB"[..]));
        }

        // Read from Explicit VR and converted alike.
        let explicit = write_file(&file, EXPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        let read = read_file(&explicit).expect("reads");
        let converted = transcode(&read, IMPLICIT, WriteOptions::new())
            .expect("converts")
            .bytes;
        assert!(converted.ends_with(&[&header[..], &value].concat()));

        // The syntaxes that hold the VR keep a UN as it is.
        for target in WITH_VRS {
            let written = write_file(&file, target, WriteOptions::new())
                .expect("writes")
                .bytes;
            let back = read_file(&written).expect("reads back");
            let element = back.dataset.get(SEQUENCE_TAG).expect("present");
            assert_eq!(element.vr, Vr::Un, "{target:?}");
            assert_eq!(element.value_bytes(), Some(&value[..]), "{target:?}");
        }
    }
}

#[test]
fn an_empty_un_is_zero_items() {
    // Covers: REQ-PARSE-0010
    let file = file_with(DataElement::bytes(SEQUENCE_TAG, Vr::Un, Vec::new()));
    let written = write_file(&file, IMPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    let back = read_file(&written).expect("reads back");
    let element = back.dataset.get(SEQUENCE_TAG).expect("present");
    assert_eq!(
        (element.vr, element.items().map(<[_]>::len)),
        (Vr::Sq, Some(0))
    );
}

#[test]
fn an_sq_of_bytes_is_checked_as_a_un_is() {
    // Covers: REQ-PARSE-0010
    let file = file_with(DataElement::bytes(SEQUENCE_TAG, Vr::Sq, defined_item()));
    let written = write_file(&file, IMPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    let back = read_file(&written).expect("reads back");
    assert_eq!(
        back.dataset
            .get(SEQUENCE_TAG)
            .and_then(DataElement::items)
            .map(<[_]>::len),
        Some(1)
    );
    let file = file_with(DataElement::bytes(SEQUENCE_TAG, Vr::Sq, vec![1, 2, 3, 4]));
    assert!(matches!(
        refused_problem(
            write_file(&file, IMPLICIT, WriteOptions::new()).map(|written| written.bytes),
            Vr::Sq
        ),
        SequenceTagProblem::NotItems { offset: 0, .. }
    ));
}

/// A UN under [`SEQUENCE_TAG`] holding `levels` levels of items nested in Implicit VR: each an
/// undefined-length item holding an undefined-length sequence, two frames for the reader.
fn nested_un(levels: usize) -> DataElement<'static> {
    nested_un_ending(levels, false)
}

/// [`nested_un`], with an empty undefined-length item innermost if `empty_item`: one frame more,
/// so that the frames it opens, its own sequence included, total `1 + 2 * levels + 1`.
fn nested_un_ending(levels: usize, empty_item: bool) -> DataElement<'static> {
    let mut value = Vec::new();
    for _ in 0..levels {
        value.extend_from_slice(&ITEM);
        value.extend_from_slice(&[0xFF; 4]);
        value.extend_from_slice(&[0x08, 0x00, 0x15, 0x11, 0xFF, 0xFF, 0xFF, 0xFF]);
    }
    if empty_item {
        value.extend_from_slice(&ITEM);
        value.extend_from_slice(&[0xFF; 4]);
        value.extend_from_slice(&ITEM_END);
        value.extend_from_slice(&[0; 4]);
    }
    for _ in 0..levels {
        value.extend_from_slice(&[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0]);
        value.extend_from_slice(&ITEM_END);
        value.extend_from_slice(&[0; 4]);
    }
    DataElement::bytes(SEQUENCE_TAG, Vr::Un, value)
}

/// `element` in the one item of a Referenced Image Sequence, nested `items` deep.
fn in_items(element: DataElement<'static>, items: usize) -> DicomFile<'static> {
    let mut element = element;
    for _ in 0..items {
        let mut item = Dataset::new();
        item.insert(element);
        element = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]);
    }
    file_with(element)
}

/// The most levels of [`nested_un`] that `write_file` writes `items` items deep, checking that
/// each written file reads back and each refused one is refused as nested too deep.
fn deepest_written(items: usize) -> usize {
    let mut written = 0;
    for levels in 100..=135 {
        let file = in_items(nested_un(levels), items);
        match write_file(&file, IMPLICIT, WriteOptions::new()).map(|written| written.bytes) {
            Ok(bytes) => {
                read_file(&bytes).expect("reads back");
                written = levels;
            }
            Err(error) => {
                assert!(levels > written, "{levels}");
                assert!(matches!(
                    refused_problem(Err(error), Vr::Un),
                    SequenceTagProblem::NotItems { reason, .. } if reason.contains("nest")
                ));
            }
        }
    }
    assert!((100..135).contains(&written), "{written}");
    written
}

#[test]
fn items_nested_beyond_the_readers_limit_are_refused() {
    // Covers: REQ-PARSE-0010
    // The check's limit is the reader's: written up to the depth it reads, refused past it,
    // counted from the root of the stream — one level of items less, two frames, per item the
    // element is in.
    let top = deepest_written(0);
    assert_eq!(deepest_written(1), top - 1);
    assert_eq!(deepest_written(2), top - 2);
}

/// A [`nested_un_ending`] whose frames, with the `enclosing` ones around the element, total
/// `total`.
fn un_of_frames(total: usize, enclosing: usize) -> DataElement<'static> {
    // Its own sequence, two per level, and the empty item if that makes the count even.
    let own = total - enclosing;
    nested_un_ending((own - 1) / 2, own.is_multiple_of(2))
}

#[test]
fn exactly_the_readers_frame_limit_is_written_and_one_more_refused() {
    // Covers: REQ-PARSE-0010
    // TokenReader::MAX_DEPTH frames, counted from the root of the stream, at even and odd totals.
    for items in 0..=2 {
        let enclosing = 2 * items;
        let at_limit = in_items(un_of_frames(TokenReader::MAX_DEPTH, enclosing), items);
        let written = write_file(&at_limit, IMPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        read_file(&written).expect("reads back");
        for total in [TokenReader::MAX_DEPTH + 1, TokenReader::MAX_DEPTH + 2] {
            let past = in_items(un_of_frames(total, enclosing), items);
            assert!(
                matches!(
                    refused_problem(write_file(&past, IMPLICIT, WriteOptions::new()).map(|written| written.bytes), Vr::Un),
                    SequenceTagProblem::NotItems { reason, .. } if reason.contains("nest")
                ),
                "{items} item(s) deep, {total} frames"
            );
        }
        // One frame less, of the other parity, is written too.
        let below = in_items(un_of_frames(TokenReader::MAX_DEPTH - 1, enclosing), items);
        let written = write_file(&below, IMPLICIT, WriteOptions::new())
            .expect("writes")
            .bytes;
        read_file(&written).expect("reads back");
    }
}

#[test]
fn edit_file_counts_the_frames_around_where_it_inserts() {
    // Covers: REQ-PARSE-0010
    let top = deepest_written(0);
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"AB"[..]));
    let implicit = write_file(
        &file_with(DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![item],
        )),
        IMPLICIT,
        WriteOptions::new(),
    )
    .expect("writes")
    .bytes;
    let into = TagPath::new(vec![PathStep::item(tags::REFERENCED_IMAGE_SEQUENCE, 0)]);
    let insert = |levels| {
        let edit = Edit::insert(into.clone(), nested_un(levels));
        edit_file(&implicit, &[edit], &ReadOptions::new()).map(|written| written.bytes)
    };
    let edited = insert(top - 1).expect("inserts as deep as the reader reads");
    read_file(&edited).expect("reads back");
    let too_deep = |result: Result<Vec<u8>, EditError>| {
        matches!(
            result,
            Err(EditError::Unencodable {
                source: EncodeError::ValueUnderSequenceTag {
                    problem: SequenceTagProblem::NotItems { .. },
                    ..
                },
                ..
            })
        )
    };
    assert!(too_deep(insert(top)));

    // At an even total: exactly the limit inserted, one frame more refused.
    let insert_frames = |total| {
        let edit = Edit::insert(into.clone(), un_of_frames(total, 2));
        edit_file(&implicit, &[edit], &ReadOptions::new()).map(|written| written.bytes)
    };
    let edited = insert_frames(TokenReader::MAX_DEPTH).expect("inserts at the limit");
    read_file(&edited).expect("reads back");
    assert!(too_deep(insert_frames(TokenReader::MAX_DEPTH + 1)));
}

/// A private UN sequence whose one item holds `element`.
fn in_private_un(element: DataElement<'static>) -> DicomFile<'static> {
    let mut item = Dataset::new();
    item.insert(element);
    let mut set = base();
    set.insert(DataElement::bytes(PRIVATE_CREATOR, Vr::Lo, &b"ACME"[..]));
    set.insert(DataElement::new(
        PRIVATE_SEQUENCE,
        Vr::Un,
        Value::Sequence(vec![item]),
    ));
    DicomFile::new(FileMeta::default(), set)
}

#[test]
fn the_items_of_a_un_are_an_implicit_vr_frame_in_any_target() {
    // Covers: REQ-PARSE-0008, REQ-PARSE-0010
    let ob = DataElement::bytes(SEQUENCE_TAG, Vr::Ob, &[1u8, 2, 3, 4][..]);
    let file = in_private_un(ob.clone());
    for target in [IMPLICIT, EXPLICIT, BIG_ENDIAN, DEFLATED] {
        assert_eq!(
            refused_problem(
                write_file(&file, target, WriteOptions::new()).map(|written| written.bytes),
                Vr::Ob
            ),
            SequenceTagProblem::NotSequenceVr,
            "{target:?}"
        );
    }
    // Deeper: in an SQ item inside the UN's item.
    let mut inner = Dataset::new();
    inner.insert(ob.clone());
    let file = in_private_un(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![inner],
    ));
    assert_eq!(
        refused_problem(
            write_file(&file, EXPLICIT, WriteOptions::new()).map(|written| written.bytes),
            Vr::Ob
        ),
        SequenceTagProblem::NotSequenceVr
    );

    // A UN of items there is written, and reads back as the sequence.
    let file = in_private_un(DataElement::bytes(SEQUENCE_TAG, Vr::Un, defined_item()));
    let written = write_file(&file, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    let back = read_file(&written).expect("reads back");
    let items = back
        .dataset
        .get(PRIVATE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("items");
    let inner = items[0].get(SEQUENCE_TAG).expect("present");
    assert_eq!(inner.vr, Vr::Sq);
    assert_eq!(inner.items().map(<[_]>::len), Some(1));

    // In an SQ item of an explicit target, Explicit VR carries the OB.
    let mut item = Dataset::new();
    item.insert(ob);
    let mut set = base();
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    let file = DicomFile::new(FileMeta::default(), set);
    for target in WITH_VRS {
        let written = write_file(&file, target, WriteOptions::new())
            .expect("writes")
            .bytes;
        let back = read_file(&written).expect("reads back");
        let items = back
            .dataset
            .get(tags::REFERENCED_IMAGE_SEQUENCE)
            .and_then(DataElement::items)
            .expect("items");
        let element = items[0].get(SEQUENCE_TAG).expect("present");
        assert_eq!(element.vr, Vr::Ob, "{target:?}");
        assert_eq!(element.value_bytes(), Some(&[1u8, 2, 3, 4][..]));
    }
}

#[test]
fn explicit_targets_write_any_vr_under_a_sequence_tag_as_before() {
    // Covers: REQ-PARSE-0008, REQ-PARSE-0010
    for (vr, value) in [
        (Vr::Ob, &[1u8, 2, 3, 4][..]),
        (Vr::Lo, b"AB"),
        (Vr::Un, &[1, 2]),
    ] {
        let file = file_with(DataElement::bytes(SEQUENCE_TAG, vr, value));
        for target in WITH_VRS {
            let written = write_file(&file, target, WriteOptions::new())
                .expect("writes")
                .bytes;
            let back = read_file(&written).expect("reads back");
            let element = back.dataset.get(SEQUENCE_TAG).expect("present");
            assert_eq!((element.vr, element.value_bytes()), (vr, Some(value)));
            // Transcoding among them too.
            for to in WITH_VRS {
                let converted = transcode(&back, to, WriteOptions::new())
                    .expect("converts")
                    .bytes;
                let again = read_file(&converted).expect("reads back");
                let element = again.dataset.get(SEQUENCE_TAG).expect("present");
                assert_eq!((element.vr, element.value_bytes()), (vr, Some(value)));
            }
        }
    }
}

#[test]
fn encode_dataset_refuses_it_before_encoding_anything() {
    // Covers: REQ-PARSE-0010
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"AB"[..]));
    set.insert(DataElement::bytes(SEQUENCE_TAG, Vr::Ob, &[1u8, 2][..]));
    let mut out = Vec::new();
    assert_eq!(
        encode_dataset(&set, IMPLICIT, EncodeOptions::new(), &mut out),
        Err(refusal(
            SEQUENCE_TAG,
            Vr::Ob,
            SequenceTagProblem::NotSequenceVr
        ))
    );
    assert!(out.is_empty());
    encode_dataset(&set, EXPLICIT, EncodeOptions::new(), &mut out).expect("encodes");
}

#[test]
fn edit_file_refuses_to_insert_it_into_an_implicit_vr_frame() {
    // Covers: REQ-PARSE-0008, REQ-PARSE-0010
    let implicit = write_file(
        &DicomFile::new(FileMeta::default(), base()),
        IMPLICIT,
        WriteOptions::new(),
    )
    .expect("writes")
    .bytes;
    let root = TagPath::new(Vec::new());
    let ob = DataElement::bytes(SEQUENCE_TAG, Vr::Ob, &[1u8, 2, 3, 4][..]);
    let edit = Edit::insert(root.clone(), ob.clone());
    assert_eq!(
        edit_file(&implicit, &[edit], &ReadOptions::new()).map(|written| written.bytes),
        Err(EditError::Unencodable {
            path: root.clone(),
            source: refusal(SEQUENCE_TAG, Vr::Ob, SequenceTagProblem::NotSequenceVr),
        })
    );

    // A UN of items is inserted, and reads back as the sequence.
    let un = DataElement::bytes(SEQUENCE_TAG, Vr::Un, undefined_item());
    let edited = edit_file(&implicit, &[Edit::insert(root, un)], &ReadOptions::new())
        .expect("inserts")
        .bytes;
    let back = read_file(&edited).expect("reads back");
    let element = back.dataset.get(SEQUENCE_TAG).expect("present");
    assert_eq!(
        (element.vr, element.items().map(<[_]>::len)),
        (Vr::Sq, Some(1))
    );

    // Into the item of a UN sequence of an Explicit VR file: its items are Implicit VR.
    let explicit = write_file(
        &in_private_un(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"AB"[..])),
        EXPLICIT,
        WriteOptions::new(),
    )
    .expect("writes")
    .bytes;
    let item = TagPath::new(vec![PathStep::item(PRIVATE_SEQUENCE, 0)]);
    let edited = edit_file(&explicit, &[Edit::insert(item, ob)], &ReadOptions::new())
        .map(|written| written.bytes);
    assert!(
        matches!(
            edited,
            Err(EditError::Unencodable {
                source: EncodeError::ValueUnderSequenceTag { .. },
                ..
            })
        ),
        "{edited:?}"
    );
}

// --- Properties ------------------------------------------------------------------------------

/// Tags the dictionary gives SQ alone, of the data set proper: not the File Meta Information, not
/// a command element, not a Media Storage Directory's.
fn sequence_tags() -> Vec<Tag> {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| {
            entry.vrs == [Vr::Sq] && !matches!(entry.tag.group, 0x0000 | 0x0002 | 0x0004)
        })
        .map(|entry| entry.tag)
        .collect()
}

/// Tags the dictionary gives one VR, which holds no items, of the data set proper.
fn leaf_tags() -> Vec<Tag> {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| {
            matches!(entry.vrs, [vr] if !matches!(vr, Vr::Sq | Vr::Un))
                && !matches!(entry.tag.group, 0x0000 | 0x0002 | 0x0004)
                && entry.tag.element != 0x0000
        })
        .map(|entry| entry.tag)
        .collect()
}

fn leaf_element() -> impl Strategy<Value = DataElement<'static>> {
    let value = proptest::collection::vec(any::<u8>(), 0..6).prop_map(|mut value| {
        if value.len() % 2 == 1 {
            value.push(0);
        }
        value
    });
    (prop::sample::select(leaf_tags()), value)
        .prop_map(|(tag, value)| DataElement::bytes(tag, implicit_vr(tag), value))
}

/// An item: a few leaf elements, and maybe a sequence of items of leaf elements.
fn item() -> impl Strategy<Value = Dataset<'static>> {
    let leaves = || proptest::collection::vec(leaf_element(), 0..3);
    (
        leaves(),
        proptest::option::of((
            prop::sample::select(sequence_tags()),
            proptest::collection::vec(leaves(), 0..2),
        )),
    )
        .prop_map(|(elements, nested)| {
            let mut item = Dataset::new();
            for element in elements {
                item.insert(element);
            }
            if let Some((tag, items)) = nested {
                let items = items
                    .into_iter()
                    .map(|elements| {
                        let mut item = Dataset::new();
                        for element in elements {
                            item.insert(element);
                        }
                        item
                    })
                    .collect();
                item.insert(DataElement::sequence(tag, items));
            }
            item
        })
}

/// The content of a sequence `tag` holding `items`, in Implicit VR Little Endian in `form`, which
/// its items and nested sequences take too.
fn implicit_items(tag: Tag, items: Vec<Dataset<'static>>, form: SequenceLength) -> Vec<u8> {
    let mut set = Dataset::new();
    set.insert(DataElement::sequence(tag, items));
    let mut out = Vec::new();
    let options = EncodeOptions::new().with_sequence_length(form);
    encode_dataset(&set, IMPLICIT, options, &mut out).expect("encodes");
    // Tag and length before the items; after them, of an undefined length, the Sequence
    // Delimitation Item.
    let end = match form {
        SequenceLength::Defined => out.len(),
        SequenceLength::Undefined => out.len() - 8,
        other => unreachable!("{other:?}"),
    };
    out[8..end].to_vec()
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    #[test]
    fn items_as_un_bytes_write_to_implicit_vr_and_read_back_as_those_items(
        // Covers: REQ-PARSE-0010
        tag in prop::sample::select(sequence_tags()),
        items in proptest::collection::vec(item(), 0..3),
        undefined in any::<bool>(),
    ) {
        let form = if undefined { SequenceLength::Undefined } else { SequenceLength::Defined };
        let count = items.len();
        let value = implicit_items(tag, items, form);
        let file = file_with(DataElement::bytes(tag, Vr::Un, value.clone()));
        let written = write_file(&file, IMPLICIT, WriteOptions::new()).expect("writes").bytes;
        let back = read_file(&written).expect("reads back");
        let element = back.dataset.get(tag).expect("present");
        prop_assert_eq!(element.vr, Vr::Sq);
        prop_assert_eq!(element.items().map(<[_]>::len), Some(count));
        // The sequence read back is the bytes written: written back as read, it is the same file.
        prop_assert_eq!(write_file(&back, IMPLICIT, WriteOptions::pass_through()).map(|written| written.bytes), Ok(written));
    }

    #[test]
    fn bytes_under_a_sequence_tag_are_refused_or_read_back(
        // Covers: REQ-PARSE-0010
        tag in prop::sample::select(sequence_tags()),
        item_first in any::<bool>(),
        rest in proptest::collection::vec(any::<u8>(), 0..40),
    ) {
        // Starting with an Item tag often enough to get past the first header.
        let value = if item_first { [&ITEM[..], &rest].concat() } else { rest };
        let file = file_with(DataElement::bytes(tag, Vr::Un, value));
        match write_file(&file, IMPLICIT, WriteOptions::new()).map(|written| written.bytes) {
            Ok(written) => {
                let back = read_file(&written).expect("what is written reads back");
                prop_assert!(back.dataset.get(tag).and_then(DataElement::items).is_some());
            }
            Err(WriteError::Encode(EncodeError::ValueUnderSequenceTag { tag: refused, .. })) => {
                prop_assert_eq!(refused, tag);
            }
            Err(other) => prop_assert!(false, "unexpected {other:?}"),
        }
    }
}
