//! The DICOMDIR directory model (REQ-OBJ-0014) on files the reader reads: the offset of each
//! sequence item is where its Item tag is in the file, on every read path, and the links of a
//! DICOMDIR resolve against those offsets to a tree — completely for a conformant directory, and
//! for each crafted defect with its diagnostic and the records that still resolve.
//!
//! The crafted DICOMDIRs are built with the typed setters and encoded as they are, read back to
//! learn where each record is, and encoded again with the offsets filled in: offsets are 4-byte
//! UL values, so filling them in moves nothing. They are not written by `write_file`, which writes
//! a DICOMDIR's offsets anew and refuses one that names no record (#132): that writer, and what
//! it makes of a directory, is the last part.
//!
//! The corpus test reads every DICOMDIR of the conformance corpus cache, `$CORPUS_DIR` or else
//! `target/corpus` of this checkout; without a cache it says so on stderr and passes.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, ReadLengths, SequenceLength, TransferSyntax};
use dcmkit::object::dicomdir::{Directory, DirectoryCode, Record};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{
    DirectoryOffsetProblem, ErrorCode, IMPLEMENTATION_CLASS_UID, IdentityPolicy, IllegalElements,
    Implementation, ReadOptions, TranscodeError, WriteError, WriteOptions, encode_dataset,
    read_file, read_file_from, read_file_recovering, read_file_recovering_from, read_file_with,
    transcode, write_file,
};
use proptest::prelude::*;

use crate::common::put_element;

const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
/// The Item tag (FFFE,E000) as it is on the wire in little endian.
const ITEM_TAG: [u8; 4] = [0xFE, 0xFF, 0x00, 0xE0];

/// What an offset attribute of a crafted directory holds.
#[derive(Debug, Clone, Copy)]
enum Ptr {
    /// Zero: no record.
    Zero,
    /// The offset of the record with this index.
    To(usize),
    /// The offset of the record with this index, plus some bytes: inside it.
    Into(usize, u32),
    /// This value.
    Raw(u32),
    /// Two values, the offset of the record with this index twice.
    Twice(usize),
    /// No element at all.
    Absent,
}

/// A directory record of a crafted directory.
#[derive(Debug, Clone, Copy)]
struct Spec {
    kind: &'static str,
    next: Ptr,
    lower: Ptr,
}

const fn spec(kind: &'static str, next: Ptr, lower: Ptr) -> Spec {
    Spec { kind, next, lower }
}

/// `file` as a Part-10 file with its data set in `transfer_syntax`, encoded as `options` say and as
/// it is: its offsets as they are. The File Meta Information is built here from `file.meta`'s
/// Media Storage SOP Class and Instance UIDs; a deflated data set is deflated here (PS3.5 Annex
/// A.5).
fn part10(
    file: &DicomFile<'_>,
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
) -> Vec<u8> {
    let uid = |tag| {
        file.meta
            .elements()
            .get(tag)
            .and_then(DataElement::value_bytes)
            .expect("in the meta")
            .to_vec()
    };
    let mut meta = Dataset::new();
    meta.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_VERSION,
        Vr::Ob,
        vec![0, 1],
    ));
    for tag in [
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
    ] {
        meta.insert(DataElement::bytes(tag, Vr::Ui, uid(tag)));
    }
    meta.set_uid(tags::TRANSFER_SYNTAX_UID, transfer_syntax.uid())
        .expect("UI");
    meta.set_uid(tags::IMPLEMENTATION_CLASS_UID, IMPLEMENTATION_CLASS_UID)
        .expect("UI");
    let mut group = Vec::new();
    encode_dataset(&meta, EXPLICIT, EncodeOptions::new(), &mut group).expect("encodes");
    let mut out = vec![0; 128];
    out.extend_from_slice(b"DICM");
    let length = u32::try_from(group.len()).expect("fits").to_le_bytes();
    let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    put_element(tag, Vr::Ul, &length, EXPLICIT, &mut out);
    out.extend_from_slice(&group);
    let mut dataset = Vec::new();
    encode_dataset(&file.dataset, transfer_syntax, options, &mut dataset).expect("encodes");
    if transfer_syntax.is_deflated() {
        let stream = dcmkit::encoding::deflate(&dataset);
        out.extend_from_slice(&stream);
        if stream.len() % 2 == 1 {
            out.push(0);
        }
    } else {
        out.extend_from_slice(&dataset);
    }
    out
}

/// A DICOMDIR of `records`, whose (0004,1200) is `first` and (0004,1202) `last`, encoded as
/// `options` say in `transfer_syntax`, and the offset of each record in it.
fn build_with(
    records: &[Spec],
    first: Ptr,
    last: Ptr,
    transfer_syntax: TransferSyntax,
    options: EncodeOptions,
) -> (Vec<u8>, Vec<u64>) {
    let zeros: Vec<(Spec, usize)> = records.iter().copied().zip(0..).collect();
    let mut file = dicomdir(&zeros);
    let bytes = part10(&file, transfer_syntax, options);
    let mut offsets = item_offsets(&read_file(&bytes).expect("reads"));
    assert_eq!(offsets.len(), records.len());
    // An absent offset or one of two values moves what follows: a second round places them.
    loop {
        fill(&mut file, records, first, last, &offsets);
        let bytes = part10(&file, transfer_syntax, options);
        let placed = item_offsets(&read_file(&bytes).expect("reads"));
        if placed == offsets {
            return (bytes, offsets);
        }
        offsets = placed;
    }
}

/// Sets the offsets of `file` as `records`, `first` and `last` say, for records at `offsets`.
fn fill(file: &mut DicomFile<'static>, records: &[Spec], first: Ptr, last: Ptr, offsets: &[u64]) {
    let value = |ptr: Ptr| -> Option<Vec<u32>> {
        let at = |index: usize| u32::try_from(offsets[index]).expect("fits");
        match ptr {
            Ptr::Zero => Some(vec![0]),
            Ptr::To(index) => Some(vec![at(index)]),
            Ptr::Into(index, by) => Some(vec![at(index) + by]),
            Ptr::Raw(value) => Some(vec![value]),
            Ptr::Twice(index) => Some(vec![at(index), at(index)]),
            Ptr::Absent => None,
        }
    };
    let set = |dataset: &mut Dataset<'static>, tag, ptr| match value(ptr) {
        Some(values) => dataset.set_u32s(tag, &values).expect("UL"),
        None => drop(dataset.remove(tag)),
    };
    let first_tag = tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
    let last_tag = tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
    set(&mut file.dataset, first_tag, first);
    set(&mut file.dataset, last_tag, last);
    for (index, record) in records.iter().enumerate() {
        let item = file
            .dataset
            .item_mut(tags::DIRECTORY_RECORD_SEQUENCE, index)
            .expect("item");
        set(item, tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, record.next);
        set(
            item,
            tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
            record.lower,
        );
    }
}

/// [`build_with`] in Explicit VR Little Endian, with defined lengths.
fn build(records: &[Spec], first: Ptr, last: Ptr) -> (Vec<u8>, Vec<u64>) {
    build_with(records, first, last, EXPLICIT, EncodeOptions::new())
}

/// A DICOMDIR file in memory of the records `(spec, number)`, every offset zero; an IMAGE
/// record references a file named after its number.
fn dicomdir(records: &[(Spec, usize)]) -> DicomFile<'static> {
    let mut dataset = Dataset::new();
    dataset.set_str(tags::FILE_SET_ID, "CRAFTED").expect("CS");
    for tag in [
        tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    ] {
        dataset.set_u32s(tag, &[0]).expect("UL");
    }
    dataset
        .set_u16s(tags::FILE_SET_CONSISTENCY_FLAG, &[0])
        .expect("US");
    dataset
        .set_sequence(tags::DIRECTORY_RECORD_SEQUENCE, Vec::new())
        .expect("SQ");
    for &(spec, number) in records {
        let mut item = Dataset::new();
        item.set_u32s(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, &[0])
            .expect("UL");
        item.set_u16s(tags::RECORD_IN_USE_FLAG, &[0xFFFF])
            .expect("US");
        item.set_u32s(
            tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
            &[0],
        )
        .expect("UL");
        item.set_str(tags::DIRECTORY_RECORD_TYPE, spec.kind)
            .expect("CS");
        if spec.kind == "IMAGE" {
            let name = format!("IM{number}");
            item.set_strs(tags::REFERENCED_FILE_ID, &["DICOM", "ST1", &name])
                .expect("CS");
            item.set_uid(
                tags::REFERENCED_SOP_CLASS_UID_IN_FILE,
                uids::CT_IMAGE_STORAGE,
            )
            .expect("UI");
            item.set_uid(
                tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE,
                &format!("1.2.826.0.1.3680043.2.1.{number}"),
            )
            .expect("UI");
            item.set_uid(
                tags::REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE,
                uids::EXPLICIT_VR_LITTLE_ENDIAN,
            )
            .expect("UI");
            item.set_str(tags::INSTANCE_NUMBER, &number.to_string())
                .expect("IS");
        } else if spec.kind == "PATIENT" {
            item.set_str(tags::PATIENT_ID, &format!("P{number}"))
                .expect("LO");
        }
        dataset
            .push_item(tags::DIRECTORY_RECORD_SEQUENCE, item)
            .expect("SQ");
    }
    let mut meta = Dataset::new();
    meta.set_uid(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        uids::MEDIA_STORAGE_DIRECTORY_STORAGE,
    )
    .expect("UI");
    meta.set_uid(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.2.1.999",
    )
    .expect("UI");
    DicomFile::new(FileMeta::new(meta), dataset)
}

/// The offsets the reader recorded for the items of the Directory Record Sequence.
fn item_offsets(file: &DicomFile<'_>) -> Vec<u64> {
    file.dataset
        .get(tags::DIRECTORY_RECORD_SEQUENCE)
        .and_then(|e| e.items())
        .unwrap_or_default()
        .iter()
        .map(|item| item.item_offset().expect("read"))
        .collect()
}

fn len(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.len()).expect("fits")
}

fn codes(directory: &Directory<'_, '_>) -> Vec<DirectoryCode> {
    directory.diagnostics().iter().map(|d| d.code).collect()
}

/// A tree as `(offset, parent offset)` of each record, in depth-first order.
type Tree = Vec<(u64, Option<u64>)>;

/// The tree of `directory`.
fn tree(directory: &Directory<'_, '_>) -> Tree {
    let mut out = Vec::new();
    let mut stack: Vec<Record<'_, '_, '_>> = directory.roots().collect();
    stack.reverse();
    while let Some(record) = stack.pop() {
        out.push((record.offset(), record.parent().map(|p| p.offset())));
        let mut children: Vec<_> = record.children().collect();
        children.reverse();
        stack.extend(children);
    }
    out
}

/// The tree whose records, at `offsets`, are in `order`: each record's index and its parent's.
fn expected(offsets: &[u64], order: &[(usize, Option<usize>)]) -> Tree {
    order
        .iter()
        .map(|&(index, parent)| (offsets[index], parent.map(|p| offsets[p])))
        .collect()
}

// ---- The offsets the reader records ----------------------------------------------------------

/// PATIENT → STUDY → SERIES → IMAGE, with siblings at every level, in depth-first order.
fn conformant_records() -> Vec<Spec> {
    use Ptr::{To, Zero};
    vec![
        spec("PATIENT", To(8), To(1)), // 0
        spec("STUDY", To(5), To(2)),   // 1
        spec("SERIES", Zero, To(3)),   // 2
        spec("IMAGE", To(4), Zero),    // 3
        spec("IMAGE", Zero, Zero),     // 4
        spec("STUDY", Zero, To(6)),    // 5
        spec("SERIES", Zero, To(7)),   // 6
        spec("IMAGE", Zero, Zero),     // 7
        spec("PATIENT", Zero, To(9)),  // 8
        spec("STUDY", Zero, To(10)),   // 9
        spec("SERIES", Zero, To(11)),  // 10
        spec("IMAGE", Zero, Zero),     // 11
    ]
}

/// The depth-first order of [`conformant_records`], with each record's parent.
const CONFORMANT_TREE: [(usize, Option<usize>); 12] = [
    (0, None),
    (1, Some(0)),
    (2, Some(1)),
    (3, Some(2)),
    (4, Some(2)),
    (5, Some(0)),
    (6, Some(5)),
    (7, Some(6)),
    (8, None),
    (9, Some(8)),
    (10, Some(9)),
    (11, Some(10)),
];

fn conformant() -> (Vec<u8>, Vec<u64>) {
    build(&conformant_records(), Ptr::To(0), Ptr::To(8))
}

fn assert_items_at_offsets(bytes: &[u8], file: &DicomFile<'_>, base: u64) {
    let offsets = item_offsets(file);
    assert_eq!(offsets.len(), 12);
    for offset in offsets {
        let at = usize::try_from(offset - base).expect("fits");
        assert_eq!(bytes.get(at..at + 4), Some(&ITEM_TAG[..]), "at {offset}");
    }
}

#[test]
fn every_read_path_records_where_each_item_tag_is_in_the_file() {
    // Covers: REQ-OBJ-0014
    let (bytes, offsets) = conformant();
    assert!(
        offsets[0] > 132,
        "counted from the File Preamble's first byte"
    );

    assert_items_at_offsets(&bytes, &read_file(&bytes).expect("reads"), 0);
    let recovered = read_file_recovering(&bytes, ReadOptions::new()).expect("reads");
    assert_items_at_offsets(&bytes, &recovered.file, 0);
    let options = ReadOptions::new().with_defer_values_above(4);
    let deferred =
        read_file_from(&mut BufReader::new(Cursor::new(&bytes)), options).expect("reads");
    assert_items_at_offsets(&bytes, &deferred, 0);
    let recovered_from =
        read_file_recovering_from(&mut Cursor::new(&bytes), ReadOptions::new()).expect("reads");
    assert_items_at_offsets(&bytes, &recovered_from.file, 0);
    assert_items_at_offsets(&bytes, &deferred.clone().into_owned(), 0);

    // A bare data set: positions in the input, which starts where the data set did.
    let meta_end = 132 + 12 + u64::from(u32::from_le_bytes(bytes[140..144].try_into().unwrap()));
    let bare = &bytes[usize::try_from(meta_end).expect("fits")..];
    let raw = read_file_with(bare, ReadOptions::new().with_allow_raw(true)).expect("reads");
    let shifted: Vec<u64> = offsets.iter().map(|o| o - meta_end).collect();
    assert_eq!(item_offsets(&raw), shifted);
    assert_items_at_offsets(bare, &raw, 0);
}

#[test]
fn nested_items_record_their_offsets_too() {
    // Covers: REQ-OBJ-0014
    let mut inner = Dataset::new();
    inner.set_str(tags::CODE_VALUE, "1").expect("SH");
    let mut outer = Dataset::new();
    outer
        .set_sequence(tags::CONCEPT_NAME_CODE_SEQUENCE, vec![inner])
        .expect("SQ");
    let mut dataset = Dataset::new();
    dataset.set_uid(tags::SOP_CLASS_UID, "1.2.3").expect("UI");
    dataset
        .set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4")
        .expect("UI");
    dataset
        .set_sequence(tags::CONTENT_SEQUENCE, vec![outer])
        .expect("SQ");
    let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset);
    let bytes = write_file(
        &file,
        TransferSyntax::ImplicitVrLittleEndian,
        WriteOptions::new(),
    )
    .expect("writes")
    .bytes;
    let read = read_file(&bytes).expect("reads");
    let outer = read.dataset.item(tags::CONTENT_SEQUENCE, 0).expect("item");
    let inner = outer
        .item(tags::CONCEPT_NAME_CODE_SEQUENCE, 0)
        .expect("item");
    for item in [outer, inner] {
        let at = usize::try_from(item.item_offset().expect("read")).expect("fits");
        assert_eq!(bytes[at..at + 4], ITEM_TAG);
    }
    assert!(read.dataset.item_offset().is_none(), "not an item");
}

// ---- A conformant directory --------------------------------------------------------------------

#[test]
fn a_conformant_directory_is_a_complete_tree_without_diagnostics() {
    // Covers: REQ-OBJ-0014
    let (bytes, offsets) = conformant();
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert!(directory.is_consistent(), "{:?}", directory.diagnostics());
    assert_eq!(tree(&directory), expected(&offsets, &CONFORMANT_TREE));
    assert_eq!(directory.records().count(), 12);
    assert_eq!(directory.unreachable().count(), 0);

    let roots: Vec<_> = directory.roots().collect();
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0].record_type(), Some("PATIENT"));
    assert_eq!(roots[0].referenced_file_id(), None);
    assert_eq!(roots[0].referenced_sop_class_uid(), None);
    let id = roots[1].dataset().get(tags::PATIENT_ID).expect("key");
    assert_eq!(id.value_bytes(), Some(&b"P8"[..]));
    let types: Vec<_> = roots[0].children().map(|r| r.record_type()).collect();
    assert_eq!(types, [Some("STUDY"), Some("STUDY")]);

    let series = roots[0].children().next().and_then(|s| s.children().next());
    let images: Vec<_> = series.expect("series").children().collect();
    assert_eq!(images.len(), 2);
    let image = images[1];
    assert_eq!(image.offset(), offsets[4]);
    assert_eq!(image.record_type(), Some("IMAGE"));
    assert_eq!(
        image.referenced_file_id(),
        Some(vec!["DICOM", "ST1", "IM4"])
    );
    assert_eq!(
        image.referenced_sop_class_uid(),
        Some(uids::CT_IMAGE_STORAGE)
    );
    assert_eq!(
        image.referenced_sop_instance_uid(),
        Some("1.2.826.0.1.3680043.2.1.4"),
        "the padding NUL trimmed"
    );
    assert_eq!(
        image.referenced_transfer_syntax_uid(),
        Some(uids::EXPLICIT_VR_LITTLE_ENDIAN)
    );
    let path: Vec<_> = std::iter::successors(Some(image), Record::parent)
        .map(|r| r.record_type().expect("typed"))
        .collect();
    assert_eq!(path, ["IMAGE", "SERIES", "STUDY", "PATIENT"]);
}

#[test]
fn an_empty_directory_is_consistent() {
    // Covers: REQ-OBJ-0014
    let (bytes, _) = build(&[], Ptr::Zero, Ptr::Zero);
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert!(directory.is_consistent(), "{:?}", directory.diagnostics());
    assert_eq!(directory.records().count(), 0);
}

// ---- One defect each --------------------------------------------------------------------------

/// Three patients A (0), B (2), C (3); A has a study (1).
fn simple(change: impl FnOnce(&mut Vec<Spec>)) -> Vec<Spec> {
    use Ptr::{To, Zero};
    let mut records = vec![
        spec("PATIENT", To(2), To(1)),
        spec("STUDY", Zero, Zero),
        spec("PATIENT", To(3), Zero),
        spec("PATIENT", Zero, Zero),
    ];
    change(&mut records);
    records
}

/// The directory of `records` built and read: its codes, its tree, and where the records are.
fn check(records: &[Spec], first: Ptr, last: Ptr) -> (Vec<DirectoryCode>, Tree, Vec<u64>) {
    let (bytes, offsets) = build(records, first, last);
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    for diagnostic in directory.diagnostics() {
        assert!(!diagnostic.message.is_empty());
    }
    (codes(&directory), tree(&directory), offsets)
}

const SIMPLE_TREE: [(usize, Option<usize>); 4] = [(0, None), (1, Some(0)), (2, None), (3, None)];

#[test]
fn simple_is_consistent() {
    // Covers: REQ-OBJ-0014
    let (codes, tree, offsets) = check(&simple(|_| {}), Ptr::To(0), Ptr::To(3));
    assert_eq!(codes, []);
    assert_eq!(tree, expected(&offsets, &SIMPLE_TREE));
}

#[test]
fn an_absent_or_multivalued_offset_drops_its_link() {
    // Covers: REQ-OBJ-0014
    use DirectoryCode::{InvalidOffset, LastRecordMismatch, Unreachable};
    let records = simple(|r| r[0].next = Ptr::Absent);
    let (bytes, offsets) = build(&records, Ptr::To(0), Ptr::To(3));
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert_eq!(
        codes(&directory),
        [InvalidOffset, LastRecordMismatch, Unreachable, Unreachable]
    );
    let invalid = &directory.diagnostics()[0];
    assert_eq!(invalid.record, Some(offsets[0]));
    assert_eq!(
        invalid.pointer,
        Some(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD)
    );
    assert_eq!(invalid.target, None);
    assert_eq!(
        tree(&directory),
        expected(&offsets, &[(0, None), (1, Some(0))])
    );
    let unreachable: Vec<_> = directory.unreachable().map(|r| r.offset()).collect();
    assert_eq!(unreachable, [offsets[2], offsets[3]]);
    assert_eq!(directory.diagnostics()[2].record, Some(offsets[2]));

    let records = simple(|r| r[0].lower = Ptr::Twice(1));
    let (codes, tree, offsets) = check(&records, Ptr::To(0), Ptr::To(3));
    assert_eq!(codes, [InvalidOffset, Unreachable]);
    assert_eq!(tree, expected(&offsets, &[(0, None), (2, None), (3, None)]));

    let (codes, tree, _) = check(&simple(|_| {}), Ptr::Absent, Ptr::Absent);
    assert_eq!(
        codes,
        [
            InvalidOffset,
            InvalidOffset,
            Unreachable,
            Unreachable,
            Unreachable,
            Unreachable
        ]
    );
    assert_eq!(tree, []);
}

#[test]
fn an_offset_outside_the_file_drops_its_link() {
    // Covers: REQ-OBJ-0014
    use DirectoryCode::{LastRecordMismatch, OffsetOutsideFile, Unreachable};
    let records = simple(|r| r[2].next = Ptr::Raw(0x7FFF_FFF0));
    let (bytes, offsets) = build(&records, Ptr::To(0), Ptr::To(3));
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert_eq!(
        codes(&directory),
        [OffsetOutsideFile, LastRecordMismatch, Unreachable]
    );
    let outside = &directory.diagnostics()[0];
    assert_eq!(outside.record, Some(offsets[2]));
    assert_eq!(outside.target, Some(0x7FFF_FFF0));
    let mismatch = &directory.diagnostics()[1];
    assert_eq!(mismatch.record, None);
    assert_eq!(mismatch.target, Some(offsets[3]));
    assert_eq!(
        tree(&directory),
        expected(&offsets, &[(0, None), (1, Some(0)), (2, None)])
    );

    // Exactly the file's length is outside it.
    let at_end = u32::try_from(bytes.len()).expect("fits");
    let records = simple(|r| r[2].next = Ptr::Raw(at_end));
    let (codes, _, _) = check(&records, Ptr::To(0), Ptr::To(3));
    assert_eq!(codes, [OffsetOutsideFile, LastRecordMismatch, Unreachable]);
}

#[test]
fn an_offset_inside_the_file_at_no_record_drops_its_link() {
    // Covers: REQ-OBJ-0014
    use DirectoryCode::{OffsetNotAtRecord, Unreachable};
    let records = simple(|r| r[0].lower = Ptr::Into(1, 2));
    let (codes, tree, offsets) = check(&records, Ptr::To(0), Ptr::To(3));
    assert_eq!(codes, [OffsetNotAtRecord, Unreachable]);
    assert_eq!(tree, expected(&offsets, &[(0, None), (2, None), (3, None)]));

    // The File Meta Information is in the file, and holds no record.
    let records = simple(|r| r[0].lower = Ptr::Raw(132));
    let (codes, _, _) = check(&records, Ptr::To(0), Ptr::To(3));
    assert_eq!(codes, [OffsetNotAtRecord, Unreachable]);
}

#[test]
fn a_link_back_onto_the_path_is_a_cycle_and_dropped() {
    // Covers: REQ-OBJ-0014
    use DirectoryCode::Cycle;
    // The study's next record is its own patient; the last patient's is itself.
    let records = simple(|r| {
        r[1].next = Ptr::To(0);
        r[3].next = Ptr::To(3);
    });
    let (bytes, offsets) = build(&records, Ptr::To(0), Ptr::To(3));
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert_eq!(codes(&directory), [Cycle, Cycle]);
    assert_eq!(tree(&directory), expected(&offsets, &SIMPLE_TREE));
    let [study, last] = directory.diagnostics() else {
        panic!("two")
    };
    assert_eq!(
        (study.record, study.target),
        (Some(offsets[1]), Some(offsets[0]))
    );
    assert_eq!(
        (last.record, last.target),
        (Some(offsets[3]), Some(offsets[3]))
    );

    // A lower level that starts with its own record, or the patient before it.
    let records = simple(|r| r[2].lower = Ptr::To(2));
    assert_eq!(check(&records, Ptr::To(0), Ptr::To(3)).0, [Cycle]);
    let records = simple(|r| r[2].lower = Ptr::To(0));
    assert_eq!(check(&records, Ptr::To(0), Ptr::To(3)).0, [Cycle]);
}

#[test]
fn a_record_linked_twice_stays_where_it_was_placed_first() {
    // Covers: REQ-OBJ-0014
    use DirectoryCode::MultiplyReferenced;
    let records = simple(|r| r[2].lower = Ptr::To(1));
    let (bytes, offsets) = build(&records, Ptr::To(0), Ptr::To(3));
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert_eq!(codes(&directory), [MultiplyReferenced]);
    let diagnostic = &directory.diagnostics()[0];
    assert_eq!(diagnostic.record, Some(offsets[2]));
    assert_eq!(
        diagnostic.pointer,
        Some(tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY)
    );
    assert_eq!(diagnostic.target, Some(offsets[1]));
    assert_eq!(tree(&directory), expected(&offsets, &SIMPLE_TREE));
}

#[test]
fn a_last_root_offset_that_is_not_the_last_root_is_reported() {
    // Covers: REQ-OBJ-0014
    use DirectoryCode::LastRecordMismatch;
    let (codes, tree, offsets) = check(&simple(|_| {}), Ptr::To(0), Ptr::To(2));
    assert_eq!(codes, [LastRecordMismatch]);
    assert_eq!(tree, expected(&offsets, &SIMPLE_TREE));
    let (codes, _, _) = check(&simple(|_| {}), Ptr::To(0), Ptr::Zero);
    assert_eq!(codes, [LastRecordMismatch]);
    // An empty root names no last record either.
    let (codes, _, _) = check(&[], Ptr::Zero, Ptr::Raw(400));
    assert_eq!(codes, [LastRecordMismatch]);
}

#[test]
fn a_record_no_link_reaches_is_kept_and_reported() {
    // Covers: REQ-OBJ-0014
    let records = simple(|r| r.push(spec("PATIENT", Ptr::Zero, Ptr::Zero)));
    let (bytes, offsets) = build(&records, Ptr::To(0), Ptr::To(3));
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert_eq!(codes(&directory), [DirectoryCode::Unreachable]);
    assert_eq!(directory.diagnostics()[0].record, Some(offsets[4]));
    assert_eq!(tree(&directory), expected(&offsets, &SIMPLE_TREE));
    let [orphan] = directory.unreachable().collect::<Vec<_>>()[..] else {
        panic!("one")
    };
    assert_eq!(orphan.offset(), offsets[4]);
    assert!(orphan.parent().is_none());
    assert_eq!(directory.records().count(), 5);
}

#[test]
fn a_data_set_without_records_is_an_empty_tree() {
    // Covers: REQ-OBJ-0014
    let (bytes, _) = conformant();
    let mut file = read_file(&bytes).expect("reads");
    file.dataset.remove(tags::DIRECTORY_RECORD_SEQUENCE);
    let directory = Directory::new(&file, len(&bytes), None);
    assert_eq!(codes(&directory), [DirectoryCode::NoRecordSequence]);
    assert_eq!(directory.records().count(), 0);
    assert_eq!(directory.roots().count(), 0);
}

#[test]
fn a_directory_in_another_transfer_syntax_is_reported_and_resolved() {
    // Covers: REQ-OBJ-0014
    let implicit = TransferSyntax::ImplicitVrLittleEndian;
    let (bytes, offsets) = build_with(
        &conformant_records(),
        Ptr::To(0),
        Ptr::To(8),
        implicit,
        EncodeOptions::new(),
    );
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    assert_eq!(
        codes(&directory),
        [DirectoryCode::NotExplicitVrLittleEndian]
    );
    assert_eq!(tree(&directory), expected(&offsets, &CONFORMANT_TREE));

    // Deflated: the items' positions are in the inflated stream, not the file.
    let (bytes, _) = conformant();
    let file = read_file(&bytes).expect("reads");
    let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
    let bytes = part10(&file, deflated, EncodeOptions::new());
    let file = read_file(&bytes).expect("reads");
    let directory = Directory::new(&file, len(&bytes), None);
    let found = codes(&directory);
    assert_eq!(found[0], DirectoryCode::NotExplicitVrLittleEndian);
    assert!(directory.diagnostics()[0].message.contains("inflated"));
    assert!(!directory.is_consistent());
}

#[test]
fn records_built_in_memory_have_no_offsets() {
    // Covers: REQ-OBJ-0014
    let (bytes, _) = conformant();
    let read = read_file(&bytes).expect("reads");
    let file = read.clone().into_owned();
    let mut built = file.clone();
    let items = built
        .dataset
        .get(tags::DIRECTORY_RECORD_SEQUENCE)
        .and_then(|e| e.items())
        .expect("items")
        .to_vec();
    built
        .dataset
        .set_sequence(tags::DIRECTORY_RECORD_SEQUENCE, items)
        .expect("SQ");
    let directory = Directory::new(&built, len(&bytes), None);
    assert_eq!(codes(&directory), [DirectoryCode::OffsetsUnknown]);
    assert_eq!(directory.roots().count(), 0);
    assert_eq!(directory.unreachable().count(), 12);
    assert!(directory.records().all(|r| r.offset() == 0));

    // One record pushed onto what was read.
    let mut pushed = file;
    pushed
        .dataset
        .push_item(tags::DIRECTORY_RECORD_SEQUENCE, Dataset::new())
        .expect("SQ");
    let directory = Directory::new(&pushed, len(&bytes), None);
    assert_eq!(codes(&directory), [DirectoryCode::OffsetsUnknown]);
    assert_eq!(tree(&directory).len(), 12);
    assert_eq!(directory.unreachable().count(), 1);
}

// ---- Truncated and rewritten files -----------------------------------------------------------

#[test]
fn a_truncated_directory_resolves_up_to_the_cut() {
    // Covers: REQ-OBJ-0014
    use DirectoryCode::{LastRecordMismatch, OffsetBeyondReadData};
    let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
    let (bytes, offsets) = build_with(
        &conformant_records(),
        Ptr::To(0),
        Ptr::To(8),
        EXPLICIT,
        undefined,
    );
    let cut = &bytes[..usize::try_from(offsets[6]).expect("fits")];
    let read = read_file_recovering(cut, ReadOptions::new()).expect("reads");
    assert_eq!(read.diagnostics[0].code, ErrorCode::UnterminatedSequence);
    let stopped_at = read.stopped_at.expect("stopped");
    assert_eq!(stopped_at, offsets[6]);

    // The cut file's own length ...
    let directory = Directory::new(&read.file, len(cut), read.stopped_at);
    assert_eq!(
        codes(&directory),
        [
            OffsetBeyondReadData,
            OffsetBeyondReadData,
            LastRecordMismatch
        ]
    );
    let beyond = &directory.diagnostics()[0];
    assert_eq!(beyond.record, Some(offsets[5]));
    assert_eq!(beyond.target, Some(offsets[6]));
    assert_eq!(directory.diagnostics()[1].record, Some(offsets[0]));
    assert_eq!(
        tree(&directory),
        expected(
            &offsets,
            &[
                (0, None),
                (1, Some(0)),
                (2, Some(1)),
                (3, Some(2)),
                (4, Some(2)),
                (5, Some(0))
            ]
        )
    );

    // ... or the length the file once had: past the cut is beyond what was read either way.
    let directory = Directory::new(&read.file, len(&bytes), read.stopped_at);
    assert_eq!(
        codes(&directory),
        [
            OffsetBeyondReadData,
            OffsetBeyondReadData,
            LastRecordMismatch
        ]
    );
}

#[test]
fn encoding_with_other_lengths_leaves_offsets_at_no_record() {
    // Covers: REQ-OBJ-0014
    // A bare data set cannot know where its records will be in a file: encoded as it is, with
    // other lengths, the offsets name where the records were. This pins what the model makes of
    // that.
    let (bytes, _) = conformant();
    let read = read_file(&bytes).expect("reads");
    let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
    let rewritten = part10(&read, EXPLICIT, undefined);
    assert_ne!(rewritten.len(), bytes.len());
    let file = read_file(&rewritten).expect("reads");
    let directory = Directory::new(&file, len(&rewritten), None);
    let found = codes(&directory);
    assert!(
        found.contains(&DirectoryCode::OffsetNotAtRecord),
        "{found:?}"
    );
    assert!(found.contains(&DirectoryCode::Unreachable), "{found:?}");
    assert_eq!(
        directory.unreachable().count() + tree(&directory).len(),
        12,
        "every record either placed or unreachable"
    );
}

// ---- Writing a directory anew (#132) ----------------------------------------------------------

/// The tree of `directory` as the index of each record in the Directory Record Sequence and its
/// parent's, in depth-first order: the same for a directory written anew, wherever its records
/// went.
fn shape(directory: &Directory<'_, '_>) -> Vec<(usize, Option<usize>)> {
    let index: HashMap<u64, usize> = directory
        .records()
        .enumerate()
        .map(|(index, record)| (record.offset(), index))
        .collect();
    tree(directory)
        .into_iter()
        .map(|(offset, parent)| (index[&offset], parent.map(|p| index[&p])))
        .collect()
}

/// `bytes`, a DICOMDIR read: its directory's codes and shape.
fn written(bytes: &[u8]) -> (Vec<DirectoryCode>, Vec<(usize, Option<usize>)>) {
    let file = read_file(bytes).expect("reads");
    let directory = Directory::new(&file, len(bytes), None);
    (codes(&directory), shape(&directory))
}

/// The value of the offset attribute `tag` of `dataset`.
fn offset_of(dataset: &Dataset<'_>, tag: Tag) -> u32 {
    let bytes = dataset
        .get(tag)
        .and_then(DataElement::value_bytes)
        .expect("a value");
    u32::from_le_bytes(bytes.try_into().expect("4 bytes"))
}

/// `dataset`, a DICOMDIR's, with every offset it and its records hold set to zero: what writing
/// it anew leaves as it is.
fn without_offsets(dataset: &Dataset<'_>) -> Dataset<'static> {
    let mut dataset = dataset.clone().into_owned();
    let zero = |dataset: &mut Dataset<'static>, tags: [Tag; 2]| {
        for tag in tags {
            if dataset.get(tag).is_some() {
                dataset.set_u32s(tag, &[0]).expect("UL");
            }
        }
    };
    zero(
        &mut dataset,
        [
            tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
            tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        ],
    );
    let count = dataset
        .get(tags::DIRECTORY_RECORD_SEQUENCE)
        .and_then(|e| e.items())
        .map_or(0, <[_]>::len);
    for index in 0..count {
        let item = dataset
            .item_mut(tags::DIRECTORY_RECORD_SEQUENCE, index)
            .expect("item");
        zero(
            item,
            [
                tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD,
                tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
            ],
        );
    }
    dataset
}

/// Write options that move every record of a directory read with undefined lengths and written
/// by [`part10`]: other sequence and item lengths, another identity, which changes the length of
/// the File Meta Information.
fn moving_options() -> Vec<WriteOptions> {
    let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
    let identity =
        Implementation::new("1.2.826.0.1.3680043.9.9999.132", "A_LONGER_NAME").expect("valid");
    vec![
        WriteOptions::new(),
        WriteOptions::new().with_encoding(undefined),
        WriteOptions::pass_through().with_identity(IdentityPolicy::Stamp),
        WriteOptions::new()
            .with_encoding(undefined)
            .with_implementation(identity),
    ]
}

/// The conformant directory with undefined lengths, which every one of [`moving_options`] moves.
fn conformant_undefined() -> (Vec<u8>, Vec<u64>) {
    let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
    build_with(
        &conformant_records(),
        Ptr::To(0),
        Ptr::To(8),
        EXPLICIT,
        undefined,
    )
}

#[test]
fn writing_a_directory_anew_writes_its_offsets_anew() {
    // Covers: REQ-PARSE-0018
    let (bytes, offsets) = conformant_undefined();
    let read = read_file(&bytes).expect("reads");
    for options in moving_options() {
        let out = write_file(&read, EXPLICIT, options).expect("writes").bytes;
        let (codes, shape) = written(&out);
        assert_eq!(codes, [], "{options:?}");
        assert_eq!(shape, CONFORMANT_TREE, "{options:?}");

        // Each offset is where its record's Item tag is now, counted from byte 0; zero stays.
        let file = read_file(&out).expect("reads");
        let at = item_offsets(&file);
        assert_ne!(at, offsets, "{options:?}: the records moved");
        let item = |index| {
            file.dataset
                .item(tags::DIRECTORY_RECORD_SEQUENCE, index)
                .expect("item")
        };
        let position = |index: usize| u32::try_from(at[index]).expect("fits");
        let first = tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
        let last = tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
        let next = tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD;
        let lower = tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY;
        assert_eq!(offset_of(&file.dataset, first), position(0));
        assert_eq!(offset_of(&file.dataset, last), position(8));
        assert_eq!(offset_of(item(0), next), position(8));
        assert_eq!(offset_of(item(0), lower), position(1));
        assert_eq!(offset_of(item(3), next), position(4));
        assert_eq!(
            (offset_of(item(11), next), offset_of(item(11), lower)),
            (0, 0)
        );
        assert_eq!(
            without_offsets(&file.dataset),
            without_offsets(&read.dataset),
            "{options:?}: nothing else changes"
        );

        // As does a transcode to the same syntax.
        let out = transcode(&read, EXPLICIT, options)
            .expect("transcodes")
            .bytes;
        assert_eq!(
            written(&out),
            (vec![], CONFORMANT_TREE.to_vec()),
            "{options:?}"
        );
    }
}

#[test]
fn writing_a_directory_back_unchanged_keeps_its_bytes() {
    // Covers: REQ-PARSE-0009
    for (bytes, _) in [conformant(), conformant_undefined()] {
        let read = read_file(&bytes).expect("reads");
        let out = write_file(&read, EXPLICIT, WriteOptions::pass_through())
            .expect("writes")
            .bytes;
        assert!(out == bytes, "byte for byte");
        let out = transcode(&read, EXPLICIT, WriteOptions::pass_through())
            .expect("transcodes")
            .bytes;
        assert!(out == bytes, "byte for byte");
    }
}

#[test]
fn a_link_to_the_wrong_record_still_names_that_record() {
    // Covers: REQ-PARSE-0018
    // As dclunie's charsettests/DICOMDIR has it: (0004,1202) at a record that is not the last of
    // the root entity. Translated, not repaired; a cycle stays a cycle, an orphan an orphan.
    let records = simple(|r| {
        r[3].next = Ptr::To(3);
        r.push(spec("PATIENT", Ptr::Zero, Ptr::Zero));
    });
    let (bytes, offsets) = build(&records, Ptr::To(0), Ptr::To(2));
    let (before, shape_before) = written(&bytes);
    assert_eq!(
        before,
        [
            DirectoryCode::Cycle,
            DirectoryCode::LastRecordMismatch,
            DirectoryCode::Unreachable
        ]
    );
    let read = read_file(&bytes).expect("reads");
    let out = write_file(&read, EXPLICIT, moving_options()[3])
        .expect("writes")
        .bytes;
    assert_eq!(written(&out), (before, shape_before));
    let file = read_file(&out).expect("reads");
    let at = item_offsets(&file);
    assert_ne!(at, offsets);
    let last = tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
    assert_eq!(
        u64::from(offset_of(&file.dataset, last)),
        at[2],
        "the record it named"
    );
}

#[test]
fn records_that_grow_or_shrink_move_what_follows() {
    // Covers: REQ-PARSE-0018
    let (bytes, _) = conformant();
    let mut file = read_file(&bytes).expect("reads").into_owned();
    let records = tags::DIRECTORY_RECORD_SEQUENCE;
    file.dataset
        .item_mut(records, 2)
        .expect("item")
        .set_str(
            tags::SERIES_DESCRIPTION,
            "A DESCRIPTION LONG ENOUGH TO MOVE IT",
        )
        .expect("LO");
    file.dataset
        .item_mut(records, 8)
        .expect("item")
        .remove(tags::PATIENT_ID);
    file.dataset
        .set_str(tags::FILE_SET_ID, "LONGER_FILE_SET")
        .expect("CS");
    let out = write_file(&file, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    assert_eq!(written(&out), (vec![], CONFORMANT_TREE.to_vec()));
}

#[test]
fn elements_dropped_from_records_leave_the_offsets_right() {
    // Covers: REQ-PARSE-0018, REQ-PARSE-0008
    // What the writer leaves out of a record moves every record after it: the offsets follow.
    let (bytes, _) = conformant_undefined();
    let mut file = read_file(&bytes).expect("reads").into_owned();
    let records = tags::DIRECTORY_RECORD_SEQUENCE;
    let odd = Tag::new(0x0003, 0x0010);
    for index in [0, 2, 8] {
        let item = file.dataset.item_mut(records, index).expect("item");
        item.insert(DataElement::bytes(odd, Vr::Lo, &b"ILLEGAL GROUP"[..]));
        item.set_uid(tags::TRANSFER_SYNTAX_UID, uids::EXPLICIT_VR_LITTLE_ENDIAN)
            .expect("UI");
    }
    file.dataset
        .set_u16s(tags::COMMAND_FIELD, &[1])
        .expect("US");
    for options in moving_options() {
        let out = write_file(&file, EXPLICIT, options).expect("writes");
        assert_eq!(out.warnings.len(), 7, "{options:?}");
        assert_eq!(
            written(&out.bytes),
            (vec![], CONFORMANT_TREE.to_vec()),
            "{options:?}"
        );
        // Kept (one of the options passes through), they hold together as well.
        let kept = options.illegal_elements == IllegalElements::Keep;
        let read = read_file(&out.bytes).expect("reads");
        let item = read.dataset.item(records, 2).expect("item");
        assert_eq!(item.get(odd).is_some(), kept, "{options:?}");
        assert_eq!(item.get(tags::TRANSFER_SYNTAX_UID).is_some(), kept);
        assert_eq!(read.dataset.get(tags::COMMAND_FIELD).is_some(), kept);
    }
}

#[test]
fn a_directory_read_in_another_syntax_converts_to_explicit_vr_little_endian() {
    // Covers: REQ-PARSE-0018
    // Its offsets name where its records were read, in its own encoding: in a deflated one, in the
    // inflated stream (PS3.5 Annex A.5). That is all the translation goes by.
    for source in [
        TransferSyntax::ImplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ] {
        let (bytes, _) = build_with(
            &conformant_records(),
            Ptr::To(0),
            Ptr::To(8),
            source,
            EncodeOptions::new(),
        );
        let read = read_file(&bytes).expect("reads");
        // Positions in the inflated stream may lie past the end of the deflated file.
        let directory = Directory::new(&read, u64::MAX, None);
        assert_eq!(
            (codes(&directory), shape(&directory)),
            (
                vec![DirectoryCode::NotExplicitVrLittleEndian],
                CONFORMANT_TREE.to_vec()
            ),
            "{source:?}: resolved where it was read"
        );
        for options in [WriteOptions::new(), WriteOptions::pass_through()] {
            let out = transcode(&read, EXPLICIT, options)
                .expect("transcodes")
                .bytes;
            assert_eq!(
                written(&out),
                (vec![], CONFORMANT_TREE.to_vec()),
                "{source:?}"
            );
            let out = write_file(&read, EXPLICIT, options).expect("writes").bytes;
            assert_eq!(
                written(&out),
                (vec![], CONFORMANT_TREE.to_vec()),
                "{source:?}"
            );
        }
    }
}

#[test]
fn a_directory_is_written_in_explicit_vr_little_endian_only() {
    // Covers: REQ-PARSE-0018
    let (bytes, _) = conformant();
    let read = read_file(&bytes).expect("reads");
    for to in [
        TransferSyntax::ImplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ] {
        let refused = WriteError::DirectoryTransferSyntax { uid: to.uid() };
        assert_eq!(
            write_file(&read, to, WriteOptions::new()).map(|written| written.bytes),
            Err(refused.clone())
        );
        assert_eq!(
            transcode(&read, to, WriteOptions::pass_through()).map(|written| written.bytes),
            Err(TranscodeError::Write(refused))
        );
    }
    // Known by its File Meta Information alone, too.
    let mut lost = read.clone();
    lost.dataset.remove(tags::DIRECTORY_RECORD_SEQUENCE);
    for tag in [
        tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
    ] {
        lost.dataset.set_u32s(tag, &[0]).expect("UL");
    }
    let implicit = TransferSyntax::ImplicitVrLittleEndian;
    assert_eq!(
        write_file(&lost, implicit, WriteOptions::new()).map(|written| written.bytes),
        Err(WriteError::DirectoryTransferSyntax {
            uid: implicit.uid()
        })
    );
    assert!(
        write_file(&lost, EXPLICIT, WriteOptions::new())
            .map(|written| written.bytes)
            .is_ok()
    );
}

/// What writing the directory of `records` refuses.
fn refusal(records: &[Spec], first: Ptr, last: Ptr) -> WriteError {
    let (bytes, _) = build(records, first, last);
    let read = read_file(&bytes).expect("reads");
    let refused = write_file(&read, EXPLICIT, WriteOptions::new())
        .map(|written| written.bytes)
        .expect_err("refused");
    let pass = write_file(&read, EXPLICIT, WriteOptions::pass_through())
        .map(|written| written.bytes)
        .expect_err("refused");
    assert_eq!(pass, refused, "whatever the options");
    let transcoded = transcode(&read, EXPLICIT, WriteOptions::new())
        .map(|written| written.bytes)
        .expect_err("refused");
    assert_eq!(transcoded, TranscodeError::Write(refused.clone()));
    refused
}

#[test]
fn an_offset_that_names_no_record_is_refused() {
    // Covers: REQ-PARSE-0018
    let next = tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD;
    let lower = tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY;
    let (_, offsets) = build(&simple(|_| {}), Ptr::To(0), Ptr::To(3));
    let inside = u32::try_from(offsets[1]).expect("fits") + 2;
    assert_eq!(
        refusal(
            &simple(|r| r[0].lower = Ptr::Into(1, 2)),
            Ptr::To(0),
            Ptr::To(3)
        ),
        WriteError::DirectoryOffset {
            record: Some(0),
            tag: lower,
            problem: DirectoryOffsetProblem::NamesNoRecord { offset: inside },
        }
    );
    assert_eq!(
        refusal(
            &simple(|r| r[2].next = Ptr::Raw(0x7FFF_FFF0)),
            Ptr::To(0),
            Ptr::To(3)
        ),
        WriteError::DirectoryOffset {
            record: Some(2),
            tag: next,
            problem: DirectoryOffsetProblem::NamesNoRecord {
                offset: 0x7FFF_FFF0
            },
        }
    );
    let last = tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
    assert_eq!(
        refusal(&simple(|_| {}), Ptr::To(0), Ptr::Raw(132)),
        WriteError::DirectoryOffset {
            record: None,
            tag: last,
            problem: DirectoryOffsetProblem::NamesNoRecord { offset: 132 },
        }
    );
    // Two values: there is no telling which names what.
    assert_eq!(
        refusal(
            &simple(|r| r[0].lower = Ptr::Twice(1)),
            Ptr::To(0),
            Ptr::To(3)
        ),
        WriteError::DirectoryOffset {
            record: Some(0),
            tag: lower,
            problem: DirectoryOffsetProblem::NotOneUl,
        }
    );
    // An absent offset has nothing to name.
    let (bytes, _) = build(&simple(|r| r[0].next = Ptr::Absent), Ptr::To(0), Ptr::To(3));
    let read = read_file(&bytes).expect("reads");
    assert!(
        write_file(&read, EXPLICIT, WriteOptions::new())
            .map(|written| written.bytes)
            .is_ok()
    );
}

#[test]
fn an_offset_naming_a_record_built_in_memory_is_refused() {
    // Covers: REQ-PARSE-0018
    let (bytes, offsets) = conformant();
    let read = read_file(&bytes).expect("reads");
    // The study record replaced by a copy made in memory, which was read nowhere.
    let mut replaced = read.clone();
    let study = replaced
        .dataset
        .item_mut(tags::DIRECTORY_RECORD_SEQUENCE, 1)
        .expect("item");
    let mut copy = Dataset::new();
    for element in &*study {
        copy.insert(element.clone());
    }
    assert_eq!((&copy, copy.item_offset()), (&*study, None));
    *study = copy;
    let named = u32::try_from(offsets[1]).expect("fits");
    assert_eq!(
        write_file(&replaced, EXPLICIT, WriteOptions::new()).map(|written| written.bytes),
        Err(WriteError::DirectoryOffset {
            record: Some(0),
            tag: tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
            problem: DirectoryOffsetProblem::NamesNoRecord { offset: named },
        })
    );

    // A record built in memory that no offset names, and that names none, is written: no link
    // reaches it.
    let mut pushed = read.clone();
    let mut record = Dataset::new();
    record
        .set_u32s(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, &[0])
        .expect("UL");
    record
        .set_u32s(
            tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
            &[0],
        )
        .expect("UL");
    record
        .set_str(tags::DIRECTORY_RECORD_TYPE, "PATIENT")
        .expect("CS");
    pushed
        .dataset
        .push_item(tags::DIRECTORY_RECORD_SEQUENCE, record.clone())
        .expect("SQ");
    let out = write_file(&pushed, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    assert_eq!(
        written(&out),
        (vec![DirectoryCode::Unreachable], CONFORMANT_TREE.to_vec())
    );

    // Copies of one record read: an offset naming the place names neither.
    let mut copied = read;
    let copy = copied
        .dataset
        .item(tags::DIRECTORY_RECORD_SEQUENCE, 8)
        .expect("item")
        .clone();
    copied
        .dataset
        .push_item(tags::DIRECTORY_RECORD_SEQUENCE, copy)
        .expect("SQ");
    let named = u32::try_from(offsets[8]).expect("fits");
    assert_eq!(
        write_file(&copied, EXPLICIT, WriteOptions::new()).map(|written| written.bytes),
        Err(WriteError::DirectoryOffset {
            record: None,
            tag: tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
            problem: DirectoryOffsetProblem::NamesSeveralRecords { offset: named },
        })
    );
}

/// A change to the conformant directory before it is written again: what each record and the
/// top-level data set get as an element of some length, and how it is written.
#[derive(Debug, Clone)]
struct Change {
    /// Per record, the length of Image Comments to give it, or none.
    descriptions: Vec<Option<usize>>,
    /// The length of the File-set ID, 0 to 16.
    file_set_id: usize,
    /// The length of the Implementation Version Name, 1 to 16.
    version_name: usize,
    undefined: bool,
    keep_read_lengths: bool,
}

fn change() -> impl Strategy<Value = Change> {
    (
        proptest::collection::vec(proptest::option::of(0_usize..300), 12),
        0_usize..=16,
        1_usize..=16,
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(descriptions, file_set_id, version_name, undefined, keep_read_lengths)| Change {
                descriptions,
                file_set_id,
                version_name,
                undefined,
                keep_read_lengths,
            },
        )
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    #[test]
    fn a_directory_written_anew_holds_together(change in change()) {
        // Covers: REQ-PARSE-0018
        let (bytes, _) = conformant_undefined();
        let mut file = read_file(&bytes).expect("reads").into_owned();
        for (index, length) in change.descriptions.iter().enumerate() {
            let item = file
                .dataset
                .item_mut(tags::DIRECTORY_RECORD_SEQUENCE, index)
                .expect("item");
            match length {
                Some(length) => item
                    .set_str(tags::IMAGE_COMMENTS, &"D".repeat(*length))
                    .expect("LT"),
                None => drop(item.remove(tags::IMAGE_COMMENTS)),
            }
        }
        file.dataset
            .set_str(tags::FILE_SET_ID, &"F".repeat(change.file_set_id))
            .expect("CS");
        let identity = Implementation::new(
            "1.2.826.0.1.3680043.9.9999.132",
            &"V".repeat(change.version_name),
        )
        .expect("valid");
        let form = if change.undefined {
            SequenceLength::Undefined
        } else {
            SequenceLength::Defined
        };
        let read_lengths = if change.keep_read_lengths {
            ReadLengths::Keep
        } else {
            ReadLengths::Ignore
        };
        let options = WriteOptions::new()
            .with_implementation(identity)
            .with_encoding(
                EncodeOptions::new()
                    .with_sequence_length(form)
                    .with_read_lengths(read_lengths),
            );
        let out = write_file(&file, EXPLICIT, options).expect("writes").bytes;
        prop_assert_eq!(written(&out), (vec![], CONFORMANT_TREE.to_vec()));
        let back = read_file(&out).expect("reads");
        prop_assert_eq!(without_offsets(&back.dataset), without_offsets(&file.dataset));
    }
}

// ---- The corpus ---------------------------------------------------------------------------------

/// The corpus cache, if there is one.
fn corpus_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    dir.is_dir().then_some(dir)
}

/// The DICOMDIRs the corpus manifest lists, by the name of their file in the cache (its SHA-256).
const MANIFEST_DICOMDIRS: [&str; 8] = [
    "08f60807b01268bf96ee6fc5ab37854df5ce5c6d2c003ab51b523ce2a1dcefbe", // gdcm/DICOMDIR
    "a55ac49ef4b4548562119d246953916f590f615c43ad4ce0b6c29042431267c4", // gdcm/DICOMDIR-Philips-EasyVision-4200-Entries
    "a4e58f1ba12aaa1b744d04960b45d52b24c8bad27c8ae305902ef4c6366d5a81", // gdcm/DICOMDIR_MR_B_VA12A
    "64d14590e54a97ad7c86a82f4ee56222a3f8db0352196502150bdff837d17d58", // gdcm/dicomdir_Acusson_WithPrivate_WithSR
    "766278d24269bf602cd79af8ea8bd5a630a45ed38a2c3e737826bb25ca1c78eb", // gdcm/dicomdir_Pms_WithVisit_WithPrivate_WithStudyComponents
    "f3561b3fb72d6dafe96e05d8d597349a43eb9626f05f36aace101c624dd086e9", // gdcm/dicomdir_Pms_With_heavy_embedded_sequence
    "d702473c33b64ae4d0a3794f28f1fc92ed10d6c5a7c0de3b0470350d2d5d6ae3", // gdcm/dicomdir_With_embedded_icons
    "6a29028f8b6833e04b28211c9f22360b34f533131c66017b27392a2d71b3d37f", // dclunie-charset/charsettests/DICOMDIR
];

/// Whether the file at `path` is a Part-10 Media Storage Directory: its File Meta Information
/// read, and as little of the rest as the reader can. An error if it cannot be read as DICOM.
fn is_dicomdir(path: &Path) -> Result<bool, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let options = ReadOptions::new()
        .with_defer_values_above(64)
        .with_stop_before(tags::SPECIFIC_CHARACTER_SET);
    let read =
        read_file_recovering_from(&mut BufReader::new(file), options).map_err(|e| e.to_string())?;
    Ok(read
        .file
        .meta
        .elements()
        .get(tags::MEDIA_STORAGE_SOP_CLASS_UID)
        .and_then(|e| e.value_bytes())
        .and_then(|v| dcmkit::object::trim_padding(dcmkit::core::Vr::Ui, v))
        == Some(uids::MEDIA_STORAGE_DIRECTORY_STORAGE.as_bytes()))
}

/// The corpus DICOMDIRs whose directory has a defect of its own, by the name of their file in the
/// cache (its SHA-256), with the codes they yield.
const KNOWN_DEFECTS: &[(&str, &[DirectoryCode])] = &[
    // dclunie-charset/charsettests/DICOMDIR: (0004,1202) holds 8686, the offset of the file's
    // last record, an IMAGE record; the last record of the root entity is the PATIENT at 8112.
    (
        "6a29028f8b6833e04b28211c9f22360b34f533131c66017b27392a2d71b3d37f",
        &[DirectoryCode::LastRecordMismatch],
    ),
];

#[test]
fn every_corpus_dicomdir_is_a_tree_without_diagnostics() {
    // Covers: REQ-OBJ-0014
    if cfg!(miri) {
        return;
    }
    let Some(dir) = corpus_dir() else {
        eprintln!("no corpus cache: no corpus DICOMDIR checked");
        return;
    };
    let mut failures = Vec::new();
    let file_name = |path: &Path| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("listable") {
        let path = entry.expect("listed").path();
        if !path.is_file() {
            continue;
        }
        let listed = MANIFEST_DICOMDIRS.contains(&file_name(&path).as_str());
        match is_dicomdir(&path) {
            Ok(true) => paths.push(path),
            Ok(false) if listed => {
                failures.push(format!(
                    "{}: listed, not found a DICOMDIR",
                    file_name(&path)
                ));
            }
            Err(error) if listed => failures.push(format!("{}: {error}", file_name(&path))),
            Ok(false) | Err(_) => {}
        }
    }
    paths.sort();
    for name in MANIFEST_DICOMDIRS {
        if !paths.iter().any(|path| file_name(path) == name) {
            failures.push(format!(
                "{name}: a DICOMDIR of the manifest, not found in the cache"
            ));
        }
    }
    assert!(
        paths.len() >= MANIFEST_DICOMDIRS.len(),
        "{} DICOMDIRs found: {failures:#?}",
        paths.len()
    );
    let mut records = 0;
    for path in &paths {
        let bytes = std::fs::read(path).expect("readable");
        let read = read_file_recovering(&bytes, ReadOptions::new()).expect("DICOM");
        let directory = Directory::new(&read.file, len(&bytes), read.stopped_at);
        records += directory.records().count();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for diagnostic in &read.diagnostics {
            failures.push(format!("{name}: read: {diagnostic}"));
        }
        let known = KNOWN_DEFECTS
            .iter()
            .find(|(file, _)| *file == name)
            .map_or(&[][..], |(_, codes)| *codes);
        if codes(&directory) != known {
            for diagnostic in directory.diagnostics() {
                failures.push(format!("{name}: {diagnostic}"));
            }
        }
        let placed = tree(&directory).len();
        if placed + directory.unreachable().count() != directory.records().count() {
            failures.push(format!("{name}: a record placed twice"));
        }
    }
    eprintln!(
        "{} corpus DICOMDIRs, {records} directory records, {} unexpected diagnostics",
        paths.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn every_corpus_dicomdir_written_anew_holds_together_as_before() {
    // Covers: REQ-PARSE-0018
    if cfg!(miri) {
        return;
    }
    let Some(dir) = corpus_dir() else {
        eprintln!("no corpus cache: no corpus DICOMDIR written");
        return;
    };
    let undefined = EncodeOptions::new().with_sequence_length(SequenceLength::Undefined);
    let mut failures = Vec::new();
    for name in MANIFEST_DICOMDIRS {
        let Ok(bytes) = std::fs::read(dir.join(name)) else {
            failures.push(format!("{name}: not in the cache"));
            continue;
        };
        let read = read_file(&bytes).expect("reads");
        let before = written(&bytes);
        let known = KNOWN_DEFECTS
            .iter()
            .find(|(file, _)| *file == name)
            .map_or(&[][..], |(_, codes)| *codes);
        assert_eq!(before.0, known, "{name}");
        let mut outputs = Vec::new();
        for options in [
            WriteOptions::new(),
            WriteOptions::new().with_encoding(undefined),
        ] {
            match write_file(&read, EXPLICIT, options).map(|written| written.bytes) {
                Ok(out) => outputs.push((format!("write_file {options:?}"), out)),
                Err(e) => failures.push(format!("{name}: write_file {options:?}: {e}")),
            }
            match transcode(&read, EXPLICIT, options).map(|written| written.bytes) {
                Ok(out) => outputs.push((format!("transcode {options:?}"), out)),
                Err(e) => failures.push(format!("{name}: transcode {options:?}: {e}")),
            }
        }
        for (how, out) in outputs {
            if written(&out) != before {
                failures.push(format!("{name}: {how}: another directory read back"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
