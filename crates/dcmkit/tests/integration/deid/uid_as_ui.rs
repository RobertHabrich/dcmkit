//! A UID replaced (action `U`, PS3.15 Table E.1-1) is written as UI, the VR the dictionary gives
//! every attribute of that action, whatever VR the input encoded it with: CS, whose repertoire has
//! no `.` (PS3.5 Table 6.2-1), LO or UN. The mapping sees the same UID under any VR, and through
//! the minimal-change edit only that element changes, its header rewritten under Explicit VR.

use dcmkit::core::Vr;
use dcmkit::deid::{Deidentifier, Profile};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{
    EditOptions, PathStep, ReadOptions, TagPath, WriteOptions, read_file, write_file,
};
use dcmkit_edit_oracle::{ChangeKind, VrChanges, changes, changes_with};
use proptest::prelude::*;

/// A made-up instance UID, of odd length so that each VR pads it.
const FRAME: &str = "1.2.826.0.1.3680043.2.1125.1.55";

/// The transfer syntaxes that encode the VR, and Implicit VR, which does not.
const SYNTAXES: [TransferSyntax; 4] = [
    TransferSyntax::ExplicitVrLittleEndian,
    TransferSyntax::ExplicitVrBigEndian,
    TransferSyntax::DeflatedExplicitVrLittleEndian,
    TransferSyntax::ImplicitVrLittleEndian,
];

/// A CT instance whose Frame of Reference UID (0020,0052), of action `U`, is the value field
/// `frame` under `vr`, with a Laterality (0020,0060) after it in its group.
fn instance(vr: Vr, frame: &[u8]) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .unwrap();
    set.set_uid(tags::SOP_INSTANCE_UID, "1.2.826.0.1.3680043.2.1125.1.1")
        .unwrap();
    set.insert(DataElement::bytes(
        tags::FRAME_OF_REFERENCE_UID,
        vr,
        frame.to_vec(),
    ));
    set.set_str(tags::LATERALITY, "L").unwrap();
    set
}

/// `uid` as the value field of `vr`: padded to even length with SPACE for a string VR, with NULL
/// for UI and UN (PS3.5 §6.2).
fn field(vr: Vr, uid: &str) -> Vec<u8> {
    let mut bytes = uid.as_bytes().to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(if matches!(vr, Vr::Ui | Vr::Un) {
            0
        } else {
            b' '
        });
    }
    bytes
}

fn part10(set: &Dataset<'_>, ts: TransferSyntax) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), set.clone());
    write_file(&file, ts, WriteOptions::new()).unwrap().bytes
}

/// The Frame of Reference UID of `set`: its VR and value field.
fn frame(set: &Dataset<'_>) -> (Vr, Vec<u8>) {
    let element = set.get(tags::FRAME_OF_REFERENCE_UID).unwrap();
    (element.vr, element.value_bytes().unwrap().to_vec())
}

// Covers: REQ-DEID-0002, REQ-DEID-0003
#[test]
fn deidentify_writes_a_uid_of_any_vr_as_ui_mapped_as_the_ui_one() {
    for vr in [Vr::Cs, Vr::Un, Vr::Lo] {
        let mut deidentifier = Deidentifier::new(Profile::BASIC);
        let mut as_ui = instance(Vr::Ui, &field(Vr::Ui, FRAME));
        deidentifier.deidentify(&mut as_ui).unwrap();
        let (ui_vr, mapped) = frame(&as_ui);
        assert_eq!(ui_vr, Vr::Ui);
        assert_ne!(mapped, field(Vr::Ui, FRAME), "replaced");

        let mut other = instance(vr, &field(vr, FRAME));
        deidentifier
            .deidentify(&mut other)
            .unwrap_or_else(|e| panic!("{vr}: {e}"));
        assert_eq!(
            frame(&other),
            (Vr::Ui, mapped.clone()),
            "{vr}: as UI, mapped alike"
        );
        assert_eq!(mapped.len() % 2, 0, "{vr}: even");
        if mapped.last() == Some(&0) {
            assert_ne!(mapped[mapped.len() - 2], 0, "{vr}: one NULL of padding");
        }
    }
}

// Covers: REQ-DEID-0005, REQ-DEID-0003
#[test]
fn deidentify_bytes_rewrites_only_the_uid_element_as_ui() {
    for ts in SYNTAXES {
        for vr in [Vr::Cs, Vr::Un, Vr::Lo] {
            let input = part10(&instance(vr, &field(vr, FRAME)), ts);
            let mut deidentifier = Deidentifier::new(Profile::BASIC);
            let out = deidentifier
                .deidentify_bytes(&input, &ReadOptions::new(), &EditOptions::new())
                .unwrap_or_else(|e| panic!("{ts:?} {vr}: {e}"));

            // The in-memory path and a UI-encoded copy, by the same mapping, agree.
            let mut as_ui = instance(Vr::Ui, &field(Vr::Ui, FRAME));
            deidentifier.deidentify(&mut as_ui).unwrap();
            let edited = read_file(&out).unwrap();
            assert_eq!(frame(&edited.dataset), frame(&as_ui), "{ts:?} {vr}");
            assert_eq!(frame(&edited.dataset).0, Vr::Ui, "{ts:?} {vr}");

            // Nothing changed but what the profile changes, the Laterality after the UID kept;
            // the VR changed to UI, which the strict oracle refuses where the header holds it.
            let (read, edit) = (ReadOptions::new(), EditOptions::new());
            let found = changes_with(&input, &out, &read, &edit, VrChanges::ToUi)
                .unwrap_or_else(|e| panic!("{ts:?} {vr}: {e}"));
            assert_eq!(
                changes(&input, &out, &read, &edit).is_ok(),
                !ts.is_explicit_vr(),
                "{ts:?} {vr}"
            );
            let at = |tag| TagPath::new(vec![PathStep::element(tag)]);
            assert!(
                found.iter().any(|c| !c.meta
                    && c.path == at(tags::FRAME_OF_REFERENCE_UID)
                    && c.kind == ChangeKind::Replaced),
                "{ts:?} {vr}: {found:?}"
            );
            assert!(
                !found.iter().any(|c| c.path == at(tags::LATERALITY)),
                "{ts:?} {vr}"
            );
        }
    }
}

/// A made-up UID: a root and up to four components.
fn uid() -> impl Strategy<Value = String> {
    prop::collection::vec(0u32..100_000, 1..5).prop_map(|parts| {
        let tail: Vec<String> = parts.iter().map(u32::to_string).collect();
        format!("1.2.826.0.1.3680043.2.1125.{}", tail.join("."))
    })
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    // Covers: REQ-DEID-0002, REQ-DEID-0003
    #[test]
    fn a_uid_maps_alike_whatever_vr_padding_and_spaces_it_comes_with(
        values in prop::collection::vec(uid(), 1..4),
        vr in prop::sample::select(vec![Vr::Ui, Vr::Cs, Vr::Lo, Vr::Sh, Vr::Un]),
        lead in 0..3usize,
        pad in prop::sample::select(vec![0u8, b' ']),
    ) {
        // The values as the conformant UI holds them, and as an encoder of `vr` may have: each
        // with spaces before it, the field padded with SPACE or NULL.
        let conformant = field(Vr::Ui, &values.join("\\"));
        let mut other: Vec<u8> = values
            .iter()
            .map(|v| format!("{}{v}", " ".repeat(lead)))
            .collect::<Vec<_>>()
            .join("\\")
            .into_bytes();
        if other.len() % 2 == 1 {
            other.push(pad);
        }

        let mut deidentifier = Deidentifier::new(Profile::BASIC);
        let mut as_ui = instance(Vr::Ui, &conformant);
        deidentifier.deidentify(&mut as_ui).unwrap();
        let mut as_other = instance(vr, &other);
        deidentifier.deidentify(&mut as_other).unwrap();
        let (out_vr, mapped) = frame(&as_other);
        prop_assert_eq!(out_vr, Vr::Ui);
        prop_assert_eq!(&mapped, &frame(&as_ui).1);
        let read = as_other.get(tags::FRAME_OF_REFERENCE_UID).unwrap().strings().unwrap();
        prop_assert_eq!(read.len(), values.len(), "one UID for each");
        for (new, old) in read.iter().zip(&values) {
            prop_assert_ne!(new.as_ref(), old.as_str());
        }
    }
}
