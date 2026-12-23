//! The elements a stored data set shall not hold (#179): group 0002 elements in the data set
//! (PS3.10 §7.1), the command group 0000 (PS3.5 §7.1) and the groups 0001, 0003, 0005, 0007 and
//! FFFF (PS3.5 §7.1, §7.5.1). `write_file` and `transcode` leave them out by default and report
//! each, at any depth; `pass_through` keeps them, byte for byte; `encode_dataset` writes them all;
//! the minimal-change edit keeps them and reports each kept.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::encoding::{EncodeOptions, TransferSyntax, implicit_vr};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, PathStep, TagPath, Value};
use dcmkit::parser::{
    Edit, EditOptions, IllegalElements, IllegalReason, ReadOptions, WriteOptions, WriteWarning,
    WriteWarningKind, edit_file, edit_file_with, encode_dataset, read_file, read_file_with,
    transcode, write_file,
};
use proptest::prelude::*;

const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;
const ALL: [TransferSyntax; 4] = [IMPLICIT, EXPLICIT, BIG_ENDIAN, DEFLATED];

const KEEP: WriteOptions = WriteOptions::new().with_illegal_elements(IllegalElements::Keep);

/// Elements of the groups that shall not be used, which the dictionary does not name.
const GROUP_0001: Tag = Tag::new(0x0001, 0x0010);
const GROUP_0003: Tag = Tag::new(0x0003, 0x1000);
const GROUP_0005: Tag = Tag::new(0x0005, 0x0010);
const GROUP_0007: Tag = Tag::new(0x0007, 0x0000);
const GROUP_FFFF: Tag = Tag::new(0xFFFF, 0x0002);
/// A Group Length of a standard group, which a data set may hold.
const PATIENT_GROUP_LENGTH: Tag = Tag::new(0x0010, 0x0000);

/// `uid` padded to even length with a NULL byte (PS3.5 §6.2).
fn uid(uid: &str) -> Vec<u8> {
    let mut value = uid.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    value
}

/// An element `tag` with a short even value, under the VR the dictionary gives it (UN for the
/// tags it does not name), so that it reads back alike from Implicit VR.
fn element(tag: Tag) -> DataElement<'static> {
    let vr = implicit_vr(tag);
    let value = match vr {
        Vr::Ul => vec![0, 0, 0, 0],
        Vr::Us => vec![1, 0],
        Vr::Ui => uid("1.2.3.4"),
        _ => b"ABCD".to_vec(),
    };
    DataElement::bytes(tag, vr, value)
}

fn dataset(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

/// A data set with the SOP UIDs the File Meta Information copies, a Patient's Name, and
/// `elements`.
fn instance(elements: impl IntoIterator<Item = DataElement<'static>>) -> DicomFile<'static> {
    let mut set = dataset(elements);
    set.insert(DataElement::bytes(
        tags::SOP_CLASS_UID,
        Vr::Ui,
        uid("1.2.840.99.1"),
    ));
    set.insert(DataElement::bytes(
        tags::SOP_INSTANCE_UID,
        Vr::Ui,
        uid("1.2.840.99.1.2.3"),
    ));
    set.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        &b"DOE^JOHN"[..],
    ));
    DicomFile::new(FileMeta::default(), set)
}

/// The path of the element `tag` in the items `items` lead to.
fn path(items: &[(Tag, usize)], tag: Tag) -> TagPath {
    TagPath::from_element_path(items, tag)
}

/// A warning as the tests compare it: the element's path, and what was done.
type Noted = (TagPath, WriteWarningKind);

/// `warnings` as the tests compare them.
fn noted(warnings: &[WriteWarning]) -> Vec<Noted> {
    warnings
        .iter()
        .map(|warning| (warning.path.clone(), warning.kind))
        .collect()
}

fn dropped(path: TagPath, reason: IllegalReason) -> Noted {
    (path, WriteWarningKind::Dropped(reason))
}

fn kept(path: TagPath, reason: IllegalReason) -> Noted {
    (path, WriteWarningKind::Kept(reason))
}

/// The paths of the elements of `dataset`, at any depth, that a stored data set shall not hold,
/// with why; not those inside one.
fn illegal(dataset: &Dataset<'_>) -> Vec<(TagPath, IllegalReason)> {
    fn walk(
        dataset: &Dataset<'_>,
        at: &mut Vec<PathStep>,
        found: &mut Vec<(TagPath, IllegalReason)>,
    ) {
        for element in dataset {
            if let Some(reason) = IllegalReason::of(element.tag) {
                at.push(PathStep::element(element.tag));
                found.push((TagPath::new(at.clone()), reason));
                at.pop();
            } else if let Some(items) = element.items() {
                for (index, item) in items.iter().enumerate() {
                    at.push(PathStep::item(element.tag, index));
                    walk(item, at, found);
                    at.pop();
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(dataset, &mut Vec::new(), &mut found);
    found
}

/// `dataset` without the elements a stored data set shall not hold, at any depth.
fn stripped(dataset: &Dataset<'_>) -> Dataset<'static> {
    let mut out = Dataset::new();
    for element in dataset {
        if IllegalReason::of(element.tag).is_some() {
            continue;
        }
        let element = match &element.value {
            Value::Sequence(items) => DataElement::new(
                element.tag,
                element.vr,
                Value::Sequence(items.iter().map(stripped).collect()),
            ),
            _ => element.clone().into_owned(),
        };
        out.insert(element);
    }
    out
}

#[test]
fn each_kind_is_dropped_from_the_top_level_and_reported() {
    // Covers: REQ-PARSE-0008
    let file = instance([
        element(tags::COMMAND_GROUP_LENGTH),
        element(tags::COMMAND_FIELD),
        element(GROUP_0001),
        element(tags::TRANSFER_SYNTAX_UID),
        element(GROUP_0003),
        element(GROUP_0005),
        element(GROUP_0007),
        element(PATIENT_GROUP_LENGTH),
        element(GROUP_FFFF),
    ]);
    for ts in ALL {
        let written = write_file(&file, ts, WriteOptions::new()).expect("writes");
        assert_eq!(
            noted(&written.warnings),
            [
                dropped(
                    path(&[], tags::COMMAND_GROUP_LENGTH),
                    IllegalReason::CommandGroup
                ),
                dropped(path(&[], tags::COMMAND_FIELD), IllegalReason::CommandGroup),
                dropped(path(&[], GROUP_0001), IllegalReason::IllegalGroup),
                dropped(
                    path(&[], tags::TRANSFER_SYNTAX_UID),
                    IllegalReason::FileMetaGroup
                ),
                dropped(path(&[], GROUP_0003), IllegalReason::IllegalGroup),
                dropped(path(&[], GROUP_0005), IllegalReason::IllegalGroup),
                dropped(path(&[], GROUP_0007), IllegalReason::IllegalGroup),
                dropped(path(&[], GROUP_FFFF), IllegalReason::IllegalGroup),
            ],
            "{ts:?}"
        );
        let read = read_file(&written.bytes).expect("reads");
        assert_eq!(read.dataset, stripped(&file.dataset), "{ts:?}");
        assert!(
            read.dataset.get(PATIENT_GROUP_LENGTH).is_some(),
            "another group's Group Length stays"
        );
        // The File Meta Information is the writer's, as ever.
        assert_eq!(read.meta.transfer_syntax(), Some(ts));
    }
}

#[test]
fn they_are_dropped_from_items_at_any_depth() {
    // Covers: REQ-PARSE-0008
    let inner = dataset([
        element(tags::REFERENCED_SOP_INSTANCE_UID),
        element(GROUP_0005),
    ]);
    let middle = dataset([
        element(tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        element(tags::REFERENCED_SOP_CLASS_UID),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![Dataset::new(), inner]),
    ]);
    // A UN sequence's items are Implicit VR Little Endian in any transfer syntax (PS3.5 §6.2.2).
    let in_un = dataset([
        element(tags::COMMAND_GROUP_LENGTH),
        element(tags::REFERENCED_SOP_CLASS_UID),
    ]);
    let file = instance([
        DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![middle]),
        DataElement::new(
            tags::SOURCE_IMAGE_SEQUENCE,
            Vr::Un,
            Value::Sequence(vec![in_un]),
        ),
    ]);
    let expected = [
        dropped(
            path(
                &[
                    (tags::REFERENCED_SERIES_SEQUENCE, 0),
                    (tags::REFERENCED_IMAGE_SEQUENCE, 1),
                ],
                GROUP_0005,
            ),
            IllegalReason::IllegalGroup,
        ),
        dropped(
            path(
                &[(tags::REFERENCED_SERIES_SEQUENCE, 0)],
                tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            ),
            IllegalReason::FileMetaGroup,
        ),
        dropped(
            path(
                &[(tags::SOURCE_IMAGE_SEQUENCE, 0)],
                tags::COMMAND_GROUP_LENGTH,
            ),
            IllegalReason::CommandGroup,
        ),
    ];
    for ts in [EXPLICIT, BIG_ENDIAN, DEFLATED] {
        let written = write_file(&file, ts, WriteOptions::new()).expect("writes");
        let mut warnings = noted(&written.warnings);
        warnings.sort_by(|a, b| a.0.cmp(&b.0));
        let mut sorted = expected.to_vec();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(warnings, sorted, "{ts:?}");
        let read = read_file(&written.bytes).expect("reads");
        assert_eq!(illegal(&read.dataset), [], "{ts:?}");
        assert_eq!(read.dataset, stripped(&file.dataset), "{ts:?}");
    }
    let shown: Vec<String> = write_file(&file, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        shown[0],
        "(0008,1115)[0].(0002,0003): dropped: group 0002 belongs in the File Meta Information \
         alone (PS3.10 §7.1)"
    );
}

#[test]
fn a_sequence_dropped_takes_its_items_with_it_and_is_reported_alone() {
    // Covers: REQ-PARSE-0008
    let item = dataset([element(tags::TRANSFER_SYNTAX_UID), element(GROUP_0003)]);
    let file = instance([DataElement::new(
        GROUP_0001,
        Vr::Sq,
        Value::Sequence(vec![item]),
    )]);
    let written = write_file(&file, EXPLICIT, WriteOptions::new()).expect("writes");
    assert_eq!(
        noted(&written.warnings),
        [dropped(path(&[], GROUP_0001), IllegalReason::IllegalGroup)]
    );
    let read = read_file(&written.bytes).expect("reads");
    assert_eq!(read.dataset, stripped(&file.dataset));
}

#[test]
fn keep_writes_them_as_they_are_and_reports_them_kept() {
    // Covers: REQ-PARSE-0008
    let item = dataset([element(tags::COMMAND_FIELD), element(tags::ROWS)]);
    let file = instance([
        element(tags::TRANSFER_SYNTAX_UID),
        element(GROUP_0007),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]),
    ]);
    for ts in [EXPLICIT, BIG_ENDIAN, DEFLATED] {
        let written = write_file(&file, ts, KEEP).expect("writes");
        assert_eq!(
            noted(&written.warnings),
            [
                kept(
                    path(&[], tags::TRANSFER_SYNTAX_UID),
                    IllegalReason::FileMetaGroup
                ),
                kept(path(&[], GROUP_0007), IllegalReason::IllegalGroup),
                kept(
                    path(&[(tags::REFERENCED_IMAGE_SEQUENCE, 0)], tags::COMMAND_FIELD),
                    IllegalReason::CommandGroup
                ),
            ],
            "{ts:?}"
        );
        assert_eq!(
            read_file(&written.bytes).expect("reads").dataset,
            file.dataset,
            "{ts:?}"
        );
    }
}

#[test]
fn pass_through_writes_a_file_holding_them_back_byte_for_byte() {
    // Covers: REQ-PARSE-0009
    let item = dataset([element(tags::TRANSFER_SYNTAX_UID), element(tags::ROWS)]);
    let file = instance([
        element(tags::COMMAND_FIELD),
        element(tags::MEDIA_STORAGE_SOP_CLASS_UID),
        element(GROUP_0003),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]),
        element(GROUP_FFFF),
    ]);
    for ts in [IMPLICIT, EXPLICIT, BIG_ENDIAN] {
        let bytes = write_file(&file, ts, KEEP).expect("writes").bytes;
        let read = read_file(&bytes).expect("reads");
        let back = write_file(&read, ts, WriteOptions::pass_through()).expect("writes");
        assert!(back.bytes == bytes, "{ts:?}: byte for byte");
        assert_eq!(back.warnings.len(), 5, "{ts:?}: each kept, and reported");
        assert!(
            back.warnings
                .iter()
                .all(|warning| matches!(warning.kind, WriteWarningKind::Kept(_))),
            "{ts:?}"
        );
        let again = transcode(&read, ts, WriteOptions::pass_through()).expect("transcodes");
        assert!(again.bytes == bytes, "{ts:?}: a transcode too");
    }
}

#[test]
fn a_transcode_drops_them_by_default() {
    // Covers: REQ-PARSE-0010
    let item = dataset([element(GROUP_0005), element(tags::ROWS)]);
    let file = instance([
        element(tags::COMMAND_FIELD),
        element(tags::TRANSFER_SYNTAX_UID),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]),
    ]);
    let bytes = write_file(&file, IMPLICIT, KEEP).expect("writes").bytes;
    let read = read_file(&bytes).expect("reads");
    for to in ALL {
        let written = transcode(&read, to, WriteOptions::new()).expect("transcodes");
        assert_eq!(written.warnings.len(), 3, "{to:?}");
        let back = read_file(&written.bytes).expect("reads");
        assert_eq!(illegal(&back.dataset), [], "{to:?}");
        assert!(back.dataset.get(tags::ROWS).is_none());
        let rows = back
            .dataset
            .item(tags::REFERENCED_IMAGE_SEQUENCE, 0)
            .and_then(|item| item.get(tags::ROWS));
        assert!(rows.is_some(), "{to:?}: the rest stays");
    }
}

#[test]
fn encode_dataset_writes_every_element_a_command_set_s_group_0000_included() {
    // Covers: REQ-ENC-0012
    // A DIMSE command set is group 0000 (PS3.7 §6.3): the bare encoder leaves nothing out.
    let command = dataset([
        element(tags::COMMAND_GROUP_LENGTH),
        element(tags::COMMAND_FIELD),
        element(GROUP_0003),
        element(tags::TRANSFER_SYNTAX_UID),
    ]);
    let mut bytes = Vec::new();
    encode_dataset(&command, IMPLICIT, EncodeOptions::new(), &mut bytes).expect("encodes");
    let mut each = Vec::new();
    for element in &command {
        let alone = dataset([element.clone()]);
        encode_dataset(&alone, IMPLICIT, EncodeOptions::new(), &mut each).expect("encodes");
    }
    assert_eq!(bytes, each, "every element, in order");
}

#[test]
fn the_edit_keeps_them_and_reports_each_kept_where_it_is_in_the_output() {
    // Covers: REQ-PARSE-0014
    let item = dataset([element(tags::COMMAND_FIELD), element(tags::ROWS)]);
    let file = instance([
        element(tags::TRANSFER_SYNTAX_UID),
        element(GROUP_0007),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![Dataset::new(), item]),
    ]);
    let in_item = path(&[(tags::REFERENCED_IMAGE_SEQUENCE, 1)], tags::COMMAND_FIELD);
    let all = [
        kept(
            path(&[], tags::TRANSFER_SYNTAX_UID),
            IllegalReason::FileMetaGroup,
        ),
        kept(path(&[], GROUP_0007), IllegalReason::IllegalGroup),
        kept(in_item.clone(), IllegalReason::CommandGroup),
    ];
    let name = TagPath::element(tags::PATIENT_NAME);
    let anonymous = Edit::replace(
        name,
        DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, &b"ANON"[..]),
    );
    // A File Meta Information grown by an edit moves the data set: the paths are where they are.
    let source = Edit::insert_meta(
        TagPath::default(),
        DataElement::bytes(
            tags::SOURCE_APPLICATION_ENTITY_TITLE,
            Vr::Ae,
            &b"SOURCE"[..],
        ),
    );
    for ts in [IMPLICIT, EXPLICIT, BIG_ENDIAN, DEFLATED] {
        let bytes = write_file(&file, ts, KEEP).expect("writes").bytes;
        let read = ReadOptions::new();
        let unedited = edit_file(&bytes, &[], &read).expect("edits");
        assert!(unedited.bytes == bytes, "{ts:?}: nothing to change");
        assert_eq!(noted(&unedited.warnings), all, "{ts:?}");

        let edits = [anonymous.clone(), source.clone()];
        let edited = edit_file(&bytes, &edits, &read).expect("edits");
        assert_eq!(noted(&edited.warnings), all, "{ts:?}");
        let back = read_file(&edited.bytes).expect("reads");
        assert_eq!(illegal(&back.dataset).len(), 3, "{ts:?}: kept");

        // An element the edit removes is not in the output, nor reported.
        let removed = Edit::remove(in_item.clone());
        let options = EditOptions::new();
        let edited = edit_file_with(&bytes, &[removed], &read, &options).expect("edits");
        assert_eq!(noted(&edited.warnings), all[..2], "{ts:?}");
    }
}

#[test]
fn the_edit_of_a_bare_data_set_reports_them_too() {
    // Covers: REQ-PARSE-0014
    let mut bare = dataset([element(tags::STUDY_DATE), element(tags::PATIENT_NAME)]);
    bare.insert(element(GROUP_0003));
    let mut bytes = Vec::new();
    encode_dataset(&bare, EXPLICIT, EncodeOptions::new(), &mut bytes).expect("encodes");
    let raw = ReadOptions::new().with_allow_raw(true);
    let given = EditOptions::new().with_transfer_syntax(EXPLICIT);
    let edited = edit_file_with(&bytes, &[], &raw, &given).expect("edits");
    assert_eq!(
        noted(&edited.warnings),
        [kept(path(&[], GROUP_0003), IllegalReason::IllegalGroup)]
    );
    assert!(read_file_with(&edited.bytes, raw).is_ok());
}

/// An element a stored data set shall not hold, under the VR the dictionary gives it.
fn illegal_element() -> impl Strategy<Value = DataElement<'static>> {
    const ILLEGAL: [Tag; 9] = [
        tags::COMMAND_GROUP_LENGTH,
        tags::COMMAND_FIELD,
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        tags::TRANSFER_SYNTAX_UID,
        GROUP_0001,
        GROUP_0003,
        GROUP_0005,
        GROUP_0007,
        GROUP_FFFF,
    ];
    prop::sample::select(&ILLEGAL[..]).prop_map(element)
}

/// An element a data set may hold, from the dictionary, its Group Length included.
fn legal_element() -> impl Strategy<Value = DataElement<'static>> {
    const LEGAL: [Tag; 6] = [
        PATIENT_GROUP_LENGTH,
        tags::PATIENT_ID,
        tags::STUDY_DATE,
        tags::ROWS,
        tags::REFERENCED_SOP_CLASS_UID,
        tags::SERIES_DESCRIPTION,
    ];
    prop::sample::select(&LEGAL[..]).prop_map(element)
}

/// A data set mixing both, nested up to three sequence levels deep.
fn mixed_dataset() -> impl Strategy<Value = Dataset<'static>> {
    let leaf = prop_oneof![legal_element(), illegal_element()];
    let leaves = proptest::collection::vec(leaf.clone(), 0..5).prop_map(dataset);
    leaves.prop_recursive(3, 24, 3, move |inner| {
        (
            proptest::collection::vec(leaf.clone(), 0..4),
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
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    #[test]
    fn dropping_writes_what_keeping_writes_of_the_data_set_without_them(
        // Covers: REQ-PARSE-0008
        set in mixed_dataset(),
    ) {
        let file = instance(set.iter().cloned());
        let without = DicomFile::new(FileMeta::default(), stripped(&file.dataset));
        let found = illegal(&file.dataset);
        for ts in [IMPLICIT, EXPLICIT, BIG_ENDIAN, DEFLATED] {
            let dropped = write_file(&file, ts, WriteOptions::new()).expect("writes");
            let kept = write_file(&without, ts, KEEP).expect("writes");
            prop_assert_eq!(kept.warnings, vec![]);
            if ts == DEFLATED {
                // Compared read: the stream is the compressor's.
                let read = |bytes: &[u8]| read_file(bytes).expect("reads").dataset.into_owned();
                prop_assert_eq!(read(&dropped.bytes), read(&kept.bytes));
            } else {
                prop_assert!(dropped.bytes == kept.bytes, "{:?}", ts);
            }
            let warned: Vec<_> = dropped
                .warnings
                .iter()
                .map(|warning| match warning.kind {
                    WriteWarningKind::Dropped(reason) => (warning.path.clone(), reason),
                    other => panic!("not dropped: {other:?}"),
                })
                .collect();
            prop_assert_eq!(&warned, &found);
            let read = read_file(&dropped.bytes).expect("reads");
            prop_assert_eq!(illegal(&read.dataset), vec![]);
        }
    }
}
