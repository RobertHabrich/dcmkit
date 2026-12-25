//! De-identifying through the minimal-change edit (REQ-DEID-0005): the edit path gives the data
//! set the in-memory path gives, and changes nothing else of the input, defects included, as the
//! edit oracle (`dcmkit-edit-oracle`) checks on its own; input whose rest reading cannot see is
//! refused.

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{Action, DeidError, Deidentifier, Profile, Target, additional_rules, rules};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeOptions, TransferSyntax};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta, Value};
use dcmkit::parser::{
    EditError, EditOptions, IllegalElements, IllegalReason, ParseError, PathStep, ReadOptions,
    TagPath, WriteOptions, encode_dataset, read_file, read_file_with, write_file,
};
use dcmkit_edit_oracle::{ChangeKind, Damage, VrChanges, changes, changes_with, damage, inject};
use proptest::prelude::*;

const UNCOMPRESSED: [TransferSyntax; 4] = [
    TransferSyntax::ExplicitVrLittleEndian,
    TransferSyntax::ImplicitVrLittleEndian,
    TransferSyntax::ExplicitVrBigEndian,
    TransferSyntax::DeflatedExplicitVrLittleEndian,
];

/// A CT instance with identifying attributes at the top level and in an item, a private block,
/// and values of binary VRs.
fn instance() -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1.1")
        .unwrap();
    set.set_uid(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1.2")
        .unwrap();
    set.set_uid(tags::SERIES_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1.3")
        .unwrap();
    set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
    set.set_str(tags::PATIENT_ID, "PAT-0001").unwrap();
    set.set_str(tags::PATIENT_BIRTH_DATE, "19700101").unwrap();
    set.set_str(tags::STUDY_DATE, "20240301").unwrap();
    set.set_str(tags::INSTITUTION_NAME, "General Hospital")
        .unwrap();
    set.set_str(tags::MODALITY, "CT").unwrap();
    set.insert(DataElement::bytes(
        tags::ROWS,
        Vr::Us,
        2u16.to_le_bytes().to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::COLUMNS,
        Vr::Us,
        2u16.to_le_bytes().to_vec(),
    ));
    let mut item = Dataset::new();
    item.set_uid(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    item.set_uid(
        tags::REFERENCED_SOP_INSTANCE_UID,
        "1.2.826.0.1.3680043.2.1125.1.9",
    )
    .unwrap();
    item.set_str(tags::PATIENT_NAME, "Doe^Jane").unwrap();
    set.insert(DataElement::sequence(
        tags::ANATOMIC_REGION_SEQUENCE,
        vec![item],
    ));
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        b"ACME 1.0".to_vec(),
    ));
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Lo,
        b"SECRET".to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::PIXEL_DATA,
        Vr::Ow,
        vec![1, 2, 3, 4, 5, 6, 7, 8],
    ));
    set
}

fn part10(set: &Dataset<'_>, ts: TransferSyntax) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set.clone());
    write_file(&file, ts, WriteOptions::new()).unwrap().bytes
}

/// `set` without Group Length elements, at any depth: the edit keeps them where the in-memory
/// path drops them.
fn without_group_lengths(set: &Dataset<'_>) -> Dataset<'static> {
    let mut out = Dataset::new();
    for element in set {
        if element.tag.is_group_length() {
            continue;
        }
        let element = match &element.value {
            Value::Sequence(items) => DataElement::new(
                element.tag,
                element.vr,
                Value::Sequence(items.iter().map(without_group_lengths).collect()),
            ),
            _ => element.clone().into_owned(),
        };
        out.insert(element.into_owned());
    }
    out
}

fn read() -> ReadOptions {
    ReadOptions::new()
}

fn edit() -> EditOptions {
    EditOptions::new()
}

// Covers: REQ-DEID-0005
#[test]
fn the_edit_path_gives_the_in_memory_data_set() {
    for ts in UNCOMPRESSED {
        let bytes = part10(&instance(), ts);
        let mut deidentifier = Deidentifier::new(Profile::BASIC);
        let out = deidentifier
            .deidentify_bytes(&bytes, &read(), &edit())
            .unwrap_or_else(|e| panic!("{ts:?}: {e}"));
        // The in-memory path, by the same mapping, so that the replacements agree.
        let mut file = read_file(&bytes).unwrap();
        deidentifier.deidentify_file(&mut file).unwrap();

        let edited = read_file(&out).unwrap();
        assert_eq!(
            without_group_lengths(&edited.dataset),
            without_group_lengths(&file.dataset),
            "{ts:?}"
        );
        assert_eq!(
            without_group_lengths(edited.meta.elements()),
            without_group_lengths(file.meta.elements()),
            "{ts:?}"
        );
        assert_eq!(edited.preamble, [0; 128], "{ts:?}: zeroed");

        let found =
            changes(&bytes, &out, &read(), &edit()).unwrap_or_else(|e| panic!("{ts:?}: {e}"));
        let at = |steps: &[PathStep]| TagPath::new(steps.to_vec());
        let name = at(&[PathStep::element(tags::PATIENT_NAME)]);
        assert!(
            found
                .iter()
                .any(|c| c.path == name && c.kind == ChangeKind::Replaced)
        );
        let nested = at(&[
            PathStep::item(tags::ANATOMIC_REGION_SEQUENCE, 0),
            PathStep::element(tags::REFERENCED_SOP_INSTANCE_UID),
        ]);
        assert!(found.iter().any(|c| c.path == nested), "{found:?}");
        let private = at(&[PathStep::element(Tag::new(0x0009, 0x1001))]);
        assert!(
            found
                .iter()
                .any(|c| c.path == private && c.kind == ChangeKind::Removed)
        );
        let removed = at(&[PathStep::element(tags::PATIENT_IDENTITY_REMOVED)]);
        assert!(
            found
                .iter()
                .any(|c| c.path == removed && c.kind == ChangeKind::Inserted)
        );
        assert!(
            found.iter().any(|c| c.meta),
            "the File Meta Information changes"
        );
        // Kept as it was: neither replaced nor in a sequence gone into.
        assert!(
            !found
                .iter()
                .any(|c| c.path.steps()[0].tag == tags::PIXEL_DATA)
        );
    }
}

// Covers: REQ-DEID-0005
#[test]
fn the_oracle_finds_a_byte_changed_outside_the_changes() {
    let bytes = part10(&instance(), TransferSyntax::ExplicitVrLittleEndian);
    let out = Deidentifier::new(Profile::BASIC)
        .deidentify_bytes(&bytes, &read(), &edit())
        .unwrap();
    changes(&bytes, &out, &read(), &edit()).unwrap();
    // A byte of Pixel Data, kept, changed: a replacement the profile does not make.
    let mut tampered = out.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xFF;
    let found = changes(&bytes, &tampered, &read(), &edit()).unwrap();
    let pixels = TagPath::new(vec![PathStep::element(tags::PIXEL_DATA)]);
    assert!(
        found
            .iter()
            .any(|c| c.path == pixels && c.kind == ChangeKind::Replaced)
    );
    // A length field changed by other than the change in size.
    let mut tampered = out.clone();
    let at = tampered
        .windows(4)
        .rposition(|w| w == [0xE0, 0x7F, 0x10, 0x00])
        .unwrap();
    tampered[at + 8] ^= 1;
    assert!(changes(&bytes, &tampered, &read(), &edit()).is_err());
    // A byte of the preamble, which may only be zeroed.
    let mut tampered = out.clone();
    tampered[5] = 1;
    assert!(changes(&bytes, &tampered, &read(), &edit()).is_err());
}

// Covers: REQ-DEID-0005
#[test]
fn one_mapping_across_both_methods() {
    let first = part10(&instance(), TransferSyntax::ExplicitVrLittleEndian);
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    let out = deidentifier
        .deidentify_bytes(&first, &read(), &edit())
        .unwrap();
    let mut second = instance();
    second
        .set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1.4")
        .unwrap();
    deidentifier.deidentify(&mut second).unwrap();
    let study = |set: &Dataset<'_>| {
        set.get(tags::STUDY_INSTANCE_UID)
            .unwrap()
            .strings()
            .unwrap()
            .concat()
    };
    let edited = read_file(&out).unwrap();
    assert_eq!(study(&edited.dataset), study(&second), "the same study");
    assert_ne!(
        edited.dataset.get(tags::SOP_INSTANCE_UID),
        second.get(tags::SOP_INSTANCE_UID),
        "two instances"
    );
    // The Media Storage SOP Instance UID follows the SOP Instance UID.
    let meta = edited
        .meta
        .elements()
        .get(tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
        .unwrap();
    assert_eq!(
        meta.value_bytes(),
        edited
            .dataset
            .get(tags::SOP_INSTANCE_UID)
            .unwrap()
            .value_bytes()
    );
}

// Covers: REQ-DEID-0005
#[test]
fn a_bare_data_set_is_de_identified_as_it_is() {
    let mut set = instance();
    set.remove(tags::PIXEL_DATA);
    let raw = ReadOptions::new().with_allow_raw(true);
    for ts in &UNCOMPRESSED[..3] {
        let mut bytes = Vec::new();
        encode_dataset(&set, *ts, EncodeOptions::new(), &mut bytes).unwrap();
        let mut deidentifier = Deidentifier::new(Profile::BASIC);
        let out = deidentifier
            .deidentify_bytes(&bytes, &raw, &edit())
            .unwrap();
        let mut expected = read_file_with(&bytes, raw).unwrap().dataset;
        deidentifier.deidentify(&mut expected).unwrap();
        let edited = read_file_with(&out, raw).unwrap();
        assert_eq!(edited.dataset, expected, "{ts:?}");
        let found = changes(&bytes, &out, &raw, &edit()).unwrap_or_else(|e| panic!("{ts:?}: {e}"));
        assert!(
            found.iter().all(|c| !c.meta),
            "no File Meta Information to change"
        );
    }
    // Led by its File Meta Information, which is de-identified as a file's is.
    let file = part10(&set, TransferSyntax::ExplicitVrLittleEndian);
    let bare = &file[132..];
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    let out = deidentifier.deidentify_bytes(bare, &raw, &edit()).unwrap();
    let edited = read_file_with(&out, raw).unwrap();
    let implementation = edited
        .meta
        .elements()
        .get(tags::IMPLEMENTATION_CLASS_UID)
        .unwrap()
        .strings()
        .unwrap()
        .concat();
    assert_eq!(implementation, dcmkit::parser::IMPLEMENTATION_CLASS_UID);
    let found = changes(bare, &out, &raw, &edit()).unwrap();
    assert!(found.iter().any(|c| c.meta));
}

// Covers: REQ-DEID-0005
#[test]
fn input_reading_cannot_see_to_its_end_is_refused() {
    let bytes = part10(&instance(), TransferSyntax::ExplicitVrLittleEndian);
    let mut deidentifier = Deidentifier::new(Profile::BASIC);
    // Cut inside Pixel Data: an identifying value could follow.
    let cut = &bytes[..bytes.len() - 3];
    let refused = deidentifier.deidentify_bytes(cut, &read(), &edit());
    let pixel_data = bytes.len() - 12 - 8;
    assert!(
        matches!(refused, Err(DeidError::Unreadable { offset }) if offset == pixel_data as u64),
        "{refused:?}"
    );
    // A deflated data set cut short does not inflate: refused where it starts.
    let deflated = part10(&instance(), TransferSyntax::DeflatedExplicitVrLittleEndian);
    let cut = &deflated[..deflated.len() - 10];
    let refused = deidentifier.deidentify_bytes(cut, &read(), &edit());
    assert!(
        matches!(refused, Err(DeidError::Unreadable { .. })),
        "{refused:?}"
    );
    // Not DICOM: the edit's refusal.
    let refused = deidentifier.deidentify_bytes(b"not a file", &read(), &edit());
    assert!(
        matches!(refused, Err(DeidError::Edit(EditError::Read(_)))),
        "{refused:?}"
    );
    // A File Meta Information that names no transfer syntax, none given.
    let named = damage(&bytes, Damage::NoTransferSyntax).unwrap();
    let refused = deidentifier.deidentify_bytes(&named, &read(), &edit());
    assert!(
        matches!(
            refused,
            Err(DeidError::Edit(EditError::Read(
                ParseError::UnsupportedTransferSyntax { .. }
            )))
        ),
        "{refused:?}"
    );
}

/// Implicit VR Little Endian bytes of an element.
fn implicit(tag: Tag, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&tag.group.to_le_bytes());
    out.extend_from_slice(&tag.element.to_le_bytes());
    out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
    out.extend_from_slice(value);
    out
}

// Covers: REQ-DEID-0005
#[test]
fn an_element_a_data_set_cannot_hold_is_refused() {
    let implicit_ts = TransferSyntax::ImplicitVrLittleEndian;
    let raw = ReadOptions::new().with_allow_raw(true);
    let given = EditOptions::new().with_transfer_syntax(implicit_ts);
    let mut deidentifier = Deidentifier::new(Profile::BASIC);

    // Patient's Name twice at the top level.
    let bytes = [
        implicit(tags::PATIENT_NAME, b"Doe^John"),
        implicit(tags::PATIENT_NAME, b"Roe^Rick"),
    ]
    .concat();
    let refused = deidentifier.deidentify_bytes(&bytes, &raw, &given);
    let name = TagPath::new(vec![PathStep::element(tags::PATIENT_NAME)]);
    assert!(
        matches!(&refused, Err(DeidError::Unrepresented { path }) if *path == name),
        "{refused:?}"
    );

    // And in the item of a sequence of undefined length.
    let item = [
        implicit(tags::PATIENT_NAME, b"Doe^John"),
        implicit(tags::PATIENT_NAME, b"Roe^Rick"),
    ]
    .concat();
    let mut sequence = Vec::new();
    for (tag, length) in [
        (tags::REFERENCED_PATIENT_SEQUENCE, u32::MAX),
        (tags::ITEM, u32::try_from(item.len()).unwrap()),
    ] {
        sequence.extend_from_slice(&tag.group.to_le_bytes());
        sequence.extend_from_slice(&tag.element.to_le_bytes());
        sequence.extend_from_slice(&length.to_le_bytes());
    }
    sequence.extend_from_slice(&item);
    sequence.extend_from_slice(&tags::SEQUENCE_DELIMITATION_ITEM.group.to_le_bytes());
    sequence.extend_from_slice(&tags::SEQUENCE_DELIMITATION_ITEM.element.to_le_bytes());
    sequence.extend_from_slice(&0u32.to_le_bytes());
    let bytes = [implicit(tags::PATIENT_ID, b"PAT-0001"), sequence].concat();
    let refused = deidentifier.deidentify_bytes(&bytes, &raw, &given);
    let nested = TagPath::new(vec![
        PathStep::item(tags::REFERENCED_PATIENT_SEQUENCE, 0),
        PathStep::element(tags::PATIENT_NAME),
    ]);
    assert!(
        matches!(&refused, Err(DeidError::Unrepresented { path }) if *path == nested),
        "{refused:?}"
    );

    // Out of order, each tag once: nothing is lost, and nothing refused.
    let bytes = [
        implicit(tags::PATIENT_NAME, b"Doe^John"),
        implicit(tags::PATIENT_ID, b"PAT-0001"),
        implicit(tags::STUDY_DATE, b"20240301"),
    ]
    .concat();
    let out = deidentifier.deidentify_bytes(&bytes, &raw, &given).unwrap();
    let found = changes(&bytes, &out, &raw, &given).unwrap();
    let replaced = found
        .iter()
        .filter(|c| c.kind == ChangeKind::Replaced)
        .count();
    assert_eq!(replaced, 3, "{found:?}");
}

// Covers: REQ-DEID-0005
#[test]
fn a_dicomdir_is_refused() {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::MEDIA_STORAGE_DIRECTORY_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.3.4").unwrap();
    set.set_str(tags::FILE_SET_ID, "SET").unwrap();
    let bytes = part10(&set, TransferSyntax::ExplicitVrLittleEndian);
    let refused = Deidentifier::new(Profile::BASIC).deidentify_bytes(&bytes, &read(), &edit());
    assert!(matches!(refused, Err(DeidError::Directory)), "{refused:?}");
}

// Covers: REQ-DEID-0005
#[test]
fn an_element_keeps_the_vr_it_was_read_with() {
    let mut set = instance();
    // Patient Identity Removed as UN: its replacement keeps the header.
    set.insert(DataElement::bytes(
        tags::PATIENT_IDENTITY_REMOVED,
        Vr::Un,
        b"NO".to_vec(),
    ));
    let bytes = part10(&set, TransferSyntax::ExplicitVrLittleEndian);
    let out = Deidentifier::new(Profile::BASIC)
        .deidentify_bytes(&bytes, &read(), &edit())
        .unwrap();
    let edited = read_file(&out).unwrap();
    let removed = edited.dataset.get(tags::PATIENT_IDENTITY_REMOVED).unwrap();
    assert_eq!(
        (removed.vr, removed.value_bytes()),
        (Vr::Un, Some(&b"YES "[..]))
    );
    changes(&bytes, &out, &read(), &edit()).unwrap();
}

// Covers: REQ-DEID-0005
#[test]
fn a_damaged_file_meta_information_is_kept_as_damaged() {
    let bytes = part10(&instance(), TransferSyntax::ExplicitVrLittleEndian);
    for damaged in Damage::all(6) {
        let input = damage(&bytes, damaged).unwrap();
        let options = if damaged == Damage::NoTransferSyntax {
            EditOptions::new().with_transfer_syntax(TransferSyntax::ExplicitVrLittleEndian)
        } else {
            EditOptions::new()
        };
        let out = Deidentifier::new(Profile::BASIC)
            .deidentify_bytes(&input, &read(), &options)
            .unwrap_or_else(|e| panic!("{damaged:?}: {e}"));
        let found =
            changes(&input, &out, &read(), &options).unwrap_or_else(|e| panic!("{damaged:?}: {e}"));
        assert!(found.iter().any(|c| c.meta), "{damaged:?}");
        assert!(found.iter().any(|c| !c.meta), "{damaged:?}");
    }
}

// Covers: REQ-DEID-0005
#[test]
fn a_wrong_group_length_stays_as_wrong() {
    let mut set = instance();
    // (0010,0000) counts 1000 bytes the group does not hold.
    set.insert(DataElement::bytes(
        Tag::new(0x0010, 0x0000),
        Vr::Ul,
        1000u32.to_le_bytes().to_vec(),
    ));
    // (0009,0000) counts 4 bytes of a private group of more, which the profile removes whole:
    // adjusted, it would be negative; it goes with its group instead.
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0000),
        Vr::Ul,
        4u32.to_le_bytes().to_vec(),
    ));
    let bytes = part10(&set, TransferSyntax::ExplicitVrLittleEndian);
    let out = Deidentifier::new(Profile::BASIC)
        .deidentify_bytes(&bytes, &read(), &edit())
        .unwrap();
    // The oracle checks (0010,0000) is adjusted by the change in size, as wrong as before.
    let found = changes(&bytes, &out, &read(), &edit()).unwrap();
    let private = TagPath::new(vec![PathStep::element(Tag::new(0x0009, 0x0000))]);
    assert!(
        found
            .iter()
            .any(|c| c.path == private && c.kind == ChangeKind::Removed)
    );
    let edited = read_file(&out).unwrap();
    let length = edited
        .dataset
        .get(Tag::new(0x0010, 0x0000))
        .unwrap()
        .value_bytes()
        .unwrap();
    let length = u32::from_le_bytes(length.try_into().unwrap());
    assert_ne!(length, 1000, "adjusted");
    assert!(edited.dataset.get(Tag::new(0x0009, 0x0000)).is_none());
}

/// The rows of Table E.1-1 of one standard tag, and every row of the library's own table, whose
/// dictionary VR is a character string, with that VR, which the Basic Profile removes or replaces.
fn text_rows() -> Vec<(Tag, Vr)> {
    rules()
        .iter()
        .filter(|rule| !matches!(rule.basic, Action::Keep | Action::Clean))
        .filter_map(|rule| match rule.target {
            Target::Tag(tag) if !matches!(tag.group, 0x0000 | 0x0002 | 0x0004) => Some(tag),
            _ => None,
        })
        .chain(
            additional_rules()
                .iter()
                .filter_map(|row| match row.target {
                    Target::Tag(tag) | Target::Masked { tag, .. } => Some(tag),
                    _ => None,
                }),
        )
        .filter_map(|tag| {
            let vr = dcmkit::dictionary::get(tag)?.vr()?;
            let text = vr.padding().is_some() && !matches!(vr, Vr::Ob | Vr::Un);
            text.then_some((tag, vr))
        })
        .collect()
}

/// The marker value of element number `index`, unique and found nowhere a replacement could put
/// it; even, so that an injected odd length cuts its last byte.
fn marker(index: usize, vr: Vr) -> Vec<u8> {
    if vr == Vr::Ui {
        format!("9.{}.7", 1000 + index).into_bytes()
    } else {
        format!("QZX{index:04}Q").into_bytes()
    }
}

/// Every byte value of `set`, at every depth, one after another.
fn all_bytes(set: &Dataset<'_>, out: &mut Vec<u8>) {
    for element in set {
        match &element.value {
            Value::Bytes(bytes) => {
                out.extend_from_slice(bytes);
                out.push(b'|');
            }
            Value::Sequence(items) => {
                for item in items {
                    all_bytes(item, out);
                }
            }
            _ => {}
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// A sequence Table E.1-1 does not list.
const UNLISTED_SEQUENCE: Tag = tags::ANATOMIC_REGION_SEQUENCE;

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(48, 2))]

    // Covers: REQ-DEID-0005
    #[test]
    fn defects_are_kept_and_no_original_value_remains(
        picks in prop::collection::vec((any::<prop::sample::Index>(), any::<bool>()), 1..24),
        ts in 0..UNCOMPRESSED.len(),
        injected in prop::option::of(any::<u64>()),
        damaged in prop::option::of(0..4usize),
    ) {
        let rows = text_rows();
        let ts = UNCOMPRESSED[ts];
        let mut set = Dataset::new();
        set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE).unwrap();
        set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1.1").unwrap();
        let mut item = Dataset::new();
        let mut markers = Vec::new();
        for (index, (pick, nested)) in picks.iter().enumerate() {
            let (tag, vr) = rows[pick.index(rows.len())];
            let value = marker(index, vr);
            let target = if *nested { &mut item } else { &mut set };
            if target.get(tag).is_none() {
                target.insert(DataElement::bytes(tag, vr, value.clone()));
                markers.push(value);
            }
        }
        if !item.is_empty() {
            // A sequence the table does not list: kept, its item de-identified.
            prop_assert!(dcmkit::deid::rule_for(UNLISTED_SEQUENCE).is_none());
            set.insert(DataElement::sequence(UNLISTED_SEQUENCE, vec![item]));
        }
        let mut bytes = part10(&set, ts);
        if let Some(seed) = injected {
            bytes = inject(&bytes, seed).unwrap_or(bytes);
        }
        let mut options = EditOptions::new();
        if let Some(kind) = damaged {
            let kind = Damage::all(4)[kind];
            if let Some(damaged) = damage(&bytes, kind) {
                bytes = damaged;
                if kind == Damage::NoTransferSyntax {
                    options = options.with_transfer_syntax(ts);
                }
            }
        }
        let out = Deidentifier::new(Profile::BASIC)
            .deidentify_bytes(&bytes, &read(), &options)
            .map_err(|e| TestCaseError::fail(format!("{e}")))?;
        // An injected unexpected VR on a UID comes out as UI.
        let found = changes_with(&bytes, &out, &read(), &options, VrChanges::ToUi)
            .map_err(TestCaseError::fail)?;
        prop_assert!(!found.is_empty());

        let edited = dcmkit::parser::read_for_edit(&out, &read(), &options).unwrap();
        prop_assert_eq!(edited.file.stopped_at, None);
        let mut all = Vec::new();
        all_bytes(edited.file.file.meta.elements(), &mut all);
        all_bytes(&edited.file.file.dataset, &mut all);
        for value in &markers {
            // An injected odd length cuts the last byte.
            let cut = &value[..value.len() - 1];
            prop_assert!(!contains(&all, cut), "{} remains", String::from_utf8_lossy(cut));
        }
    }
}

/// The elements of `set`, at any depth, that a stored data set shall not hold.
fn misplaced(set: &Dataset<'_>) -> Vec<Tag> {
    let mut found = Vec::new();
    for element in set {
        if IllegalReason::of(element.tag).is_some() {
            found.push(element.tag);
        }
        for item in element.items().unwrap_or_default() {
            found.extend(misplaced(item));
        }
    }
    found
}

#[test]
fn group_0002_and_the_command_group_are_removed_through_the_edit() {
    // Covers: REQ-DEID-0002, REQ-DEID-0005
    // PS3.10 §7.1, PS3.5 §7.1, §7.5.1. A Group Length left alone in its group goes too.
    let mut set = instance();
    set.insert(DataElement::bytes(
        tags::COMMAND_GROUP_LENGTH,
        Vr::Ul,
        vec![0; 4],
    ));
    // The typed setter forgets the group's Group Length, which goes in after.
    set.set_str(tags::SOURCE_APPLICATION_ENTITY_TITLE, "HOSPITAL_AE")
        .unwrap();
    set.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        vec![0; 4],
    ));
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(tags::COMMAND_FIELD, Vr::Us, vec![1, 0]));
    item.insert(DataElement::bytes(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        vec![0; 4],
    ));
    item.set_uid(tags::REFERENCED_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![item])
        .unwrap();
    let keep = WriteOptions::new().with_illegal_elements(IllegalElements::Keep);
    for ts in UNCOMPRESSED {
        let file = DicomFile::new(FileMeta::new(Dataset::new()), set.clone());
        let bytes = write_file(&file, ts, keep).unwrap().bytes;
        assert_eq!(misplaced(&read_file(&bytes).unwrap().dataset).len(), 5);
        let out = Deidentifier::new(Profile::BASIC)
            .deidentify_bytes(&bytes, &read(), &edit())
            .unwrap();
        let back = read_file(&out).unwrap();
        assert_eq!(misplaced(&back.dataset), [], "{ts:?}");
        assert_eq!(back.meta.transfer_syntax(), Some(ts), "{ts:?}");

        // The oracle takes the lone Group Lengths removed with their groups.
        let found = changes_with(&bytes, &out, &read(), &edit(), VrChanges::ToUi)
            .unwrap_or_else(|e| panic!("{ts:?}: {e}"));
        let lone = [
            TagPath::element(tags::COMMAND_GROUP_LENGTH),
            TagPath::from_element_path(
                &[(tags::REFERENCED_SERIES_SEQUENCE, 0)],
                tags::FILE_META_INFORMATION_GROUP_LENGTH,
            ),
        ];
        for path in lone {
            assert!(
                found
                    .iter()
                    .any(|c| c.path == path && !c.meta && c.kind == ChangeKind::Removed),
                "{ts:?}: {path} removed"
            );
        }
    }
}

#[test]
fn the_oracle_refuses_a_lone_group_length_of_another_group_removed() {
    // Covers: REQ-DEID-0005
    // Only a group a stored data set shall not hold goes whole with a Group Length alone in it;
    // any other Group Length stays, adjusted.
    let mut meta = Dataset::new();
    meta.set_uid(tags::MEDIA_STORAGE_SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    meta.set_uid(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, "1.2.3.4")
        .unwrap();
    let identifying = Tag::new(0x0008, 0x0000);
    for (lone, rejected) in [(identifying, true), (tags::COMMAND_GROUP_LENGTH, false)] {
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(lone, Vr::Ul, vec![0; 4]));
        set.set_str(tags::PATIENT_NAME, "Doe^John").unwrap();
        let file = DicomFile::new(FileMeta::new(meta.clone()), set);
        let explicit = TransferSyntax::ExplicitVrLittleEndian;
        let keep = WriteOptions::new().with_illegal_elements(IllegalElements::Keep);
        let bytes = write_file(&file, explicit, keep).unwrap().bytes;
        let removed = [dcmkit::parser::Edit::remove(TagPath::element(lone))];
        let out = dcmkit::parser::edit_file(&bytes, &removed, &read())
            .unwrap()
            .bytes;
        let found = changes(&bytes, &out, &read(), &edit());
        match found {
            Err(e) => assert!(
                rejected && e.contains("its group not emptied"),
                "{lone}: {e}"
            ),
            Ok(found) => assert!(!rejected && found.len() == 1, "{lone}: {found:?}"),
        }
    }
}
