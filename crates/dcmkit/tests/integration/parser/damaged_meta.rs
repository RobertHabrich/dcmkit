//! Reading a Part-10 file whose File Meta Information is damaged (REQ-PARSE-0017; PS3.10 §7.1,
//! Table 7.1-1): its Group Length (0002,0000) wrong or missing, or the group in Implicit VR.
//!
//! The group ends where the minimal-change edit finds its end, and is read up to there with a
//! conformance warning naming the defect; a strict read fails as it did before, and a strict
//! recovering read reports the defect as a diagnostic and reads on. A file whose File Meta
//! Information names no transfer syntax reads in one the caller gives.

use std::borrow::Cow;
use std::io::Cursor;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ConformanceWarning, DecodeError, TransferSyntax, WarningKind};
use dcmkit::object::{DataElement, DicomFile, Origin};
use dcmkit::parser::{
    EditError, EditOptions, ErrorCode, ParseError, PathStep, ReadOptions, TagPath, edit_file_with,
    read_file, read_file_from, read_file_recovering, read_file_recovering_from, read_file_with,
    read_for_edit,
};
use proptest::prelude::*;

use crate::common::put_element;

const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
/// Where the File Meta Information starts, after the File Preamble and `DICM` prefix.
const META_START: u64 = 132;
/// The bytes of a Group Length (0002,0000) element in either VR form: tag, VR or reserved bytes
/// and length, and its UL value (PS3.5 §7.1.2, §7.1.3).
const GROUP_LENGTH_LEN: u32 = 12;

/// How a test file's File Meta Information departs from PS3.10 §7.1, if it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Damage {
    /// Conformant.
    Intact,
    /// A Group Length two bytes short of the group: its last element runs past it.
    TooSmall,
    /// A Group Length two bytes past the group: inside the data set's first element.
    TooLarge,
    /// No Group Length.
    Missing,
    /// A Group Length after the File Meta Information Version (0002,0001), not first.
    NotFirst,
    /// The group in Implicit VR Little Endian, its Group Length right.
    Implicit,
    /// The group in Implicit VR Little Endian, without a Group Length.
    ImplicitWithoutLength,
}

const DAMAGED: [Damage; 6] = [
    Damage::TooSmall,
    Damage::TooLarge,
    Damage::Missing,
    Damage::NotFirst,
    Damage::Implicit,
    Damage::ImplicitWithoutLength,
];

/// `text` as a UI value, NUL-padded to even length (PS3.5 §6.2).
fn ui(text: &str) -> Vec<u8> {
    let mut value = text.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(0);
    }
    value
}

fn len(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len()).expect("fits")
}

/// A data element of a test file: tag, VR and value.
type Element<'a> = (Tag, Vr, Cow<'a, [u8]>);

fn element<'a>(tag: Tag, vr: Vr, value: impl Into<Cow<'a, [u8]>>) -> Element<'a> {
    (tag, vr, value.into())
}

fn encode(elements: &[Element<'_>], ts: TransferSyntax) -> Vec<u8> {
    let mut out = Vec::new();
    for (tag, vr, value) in elements {
        put_element(*tag, *vr, value, ts, &mut out);
    }
    out
}

/// The File Meta Information elements after the Group Length, the transfer syntax named by
/// `transfer_syntax`, if any.
fn meta_elements(transfer_syntax: Option<&[u8]>) -> Vec<Element<'static>> {
    let mut elements = vec![
        element(tags::FILE_META_INFORMATION_VERSION, Vr::Ob, vec![0, 1]),
        element(
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::Ui,
            ui(uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
        ),
        element(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, Vr::Ui, ui("1.2.3.4")),
    ];
    if let Some(uid) = transfer_syntax {
        elements.push(element(tags::TRANSFER_SYNTAX_UID, Vr::Ui, uid.to_vec()));
    }
    elements.push(element(
        tags::IMPLEMENTATION_CLASS_UID,
        Vr::Ui,
        ui("1.2.3.5"),
    ));
    elements
}

/// The data set of the test files, in Explicit VR Little Endian.
fn dataset() -> Vec<u8> {
    encode(
        &[
            element(
                tags::SOP_CLASS_UID,
                Vr::Ui,
                ui(uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
            ),
            element(tags::SOP_INSTANCE_UID, Vr::Ui, ui("1.2.3.4")),
            element(tags::PATIENT_NAME, Vr::Pn, &b"DOE^JOHN"[..]),
        ],
        EXPLICIT,
    )
}

fn group_length(value: u32, ts: TransferSyntax) -> Vec<u8> {
    let length = element(
        tags::FILE_META_INFORMATION_GROUP_LENGTH,
        Vr::Ul,
        value.to_le_bytes().to_vec(),
    );
    encode(&[length], ts)
}

/// A Part-10 file of `dataset`, its File Meta Information naming `transfer_syntax` and damaged
/// as `damage` says; and the value of its Group Length, if it has one.
fn file_with(damage: Damage, transfer_syntax: Option<&[u8]>, dataset: &[u8]) -> Vec<u8> {
    let elements = meta_elements(transfer_syntax);
    let meta_ts = match damage {
        Damage::Implicit | Damage::ImplicitWithoutLength => IMPLICIT,
        _ => EXPLICIT,
    };
    let group = encode(&elements, meta_ts);
    let mut out = vec![0; DicomFile::PREAMBLE_LEN];
    out.extend_from_slice(b"DICM");
    match damage {
        Damage::Intact | Damage::Implicit => {
            out.extend(group_length(len(&group), meta_ts));
            out.extend_from_slice(&group);
        }
        Damage::TooSmall => {
            out.extend(group_length(len(&group) - 2, meta_ts));
            out.extend_from_slice(&group);
        }
        Damage::TooLarge => {
            out.extend(group_length(len(&group) + 2, meta_ts));
            out.extend_from_slice(&group);
        }
        Damage::Missing | Damage::ImplicitWithoutLength => out.extend_from_slice(&group),
        Damage::NotFirst => {
            let (version, rest) = elements.split_at(1);
            out.extend(encode(version, meta_ts));
            out.extend(group_length(len(&group), meta_ts));
            out.extend(encode(rest, meta_ts));
        }
    }
    out.extend_from_slice(dataset);
    out
}

/// A test file naming Explicit VR Little Endian, damaged as `damage` says.
fn file(damage: Damage) -> Vec<u8> {
    file_with(
        damage,
        Some(&ui(uids::EXPLICIT_VR_LITTLE_ENDIAN)),
        &dataset(),
    )
}

/// The byte count of the File Meta Information after its Group Length of a test file damaged as
/// `damage` says: in Implicit VR, OB takes a shorter header (PS3.5 §7.1.2, §7.1.3).
fn group_len(damage: Damage) -> u32 {
    let implicit = matches!(damage, Damage::Implicit | Damage::ImplicitWithoutLength);
    let ts = if implicit { IMPLICIT } else { EXPLICIT };
    len(&encode(
        &meta_elements(Some(&ui(uids::EXPLICIT_VR_LITTLE_ENDIAN))),
        ts,
    ))
}

/// The warning a lenient read of a test file damaged as `damage` says gives.
fn warning(damage: Damage) -> Option<ConformanceWarning> {
    let length = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    let group = group_len(damage);
    let mismatch = |declared| WarningKind::FileMetaGroupLengthMismatch {
        declared,
        actual: u64::from(group),
    };
    let (tag, kind) = match damage {
        Damage::Intact => return None,
        Damage::TooSmall => (length, mismatch(group - 2)),
        Damage::TooLarge => (length, mismatch(group + 2)),
        Damage::Missing | Damage::NotFirst => (length, WarningKind::MissingFileMetaGroupLength),
        Damage::Implicit => (length, WarningKind::FileMetaNotExplicitVrLittleEndian),
        Damage::ImplicitWithoutLength => (
            tags::FILE_META_INFORMATION_VERSION,
            WarningKind::FileMetaNotExplicitVrLittleEndian,
        ),
    };
    Some(ConformanceWarning::new(META_START, tag, kind))
}

/// The code a strict recovering read reports a test file damaged as `damage` says with.
fn code(damage: Damage) -> ErrorCode {
    match damage {
        Damage::Intact => unreachable!("not damaged"),
        Damage::TooSmall | Damage::TooLarge => ErrorCode::FileMetaGroupLengthMismatch,
        Damage::Missing | Damage::NotFirst => ErrorCode::MissingFileMetaGroupLength,
        Damage::Implicit | Damage::ImplicitWithoutLength => {
            ErrorCode::FileMetaNotExplicitVrLittleEndian
        }
    }
}

/// Where the data set of a test file damaged as `damage` says starts.
fn dataset_start(damage: Damage) -> usize {
    let missing = matches!(damage, Damage::Missing | Damage::ImplicitWithoutLength);
    let length = if missing { 0 } else { GROUP_LENGTH_LEN };
    usize::try_from(META_START + u64::from(length + group_len(damage))).expect("fits")
}

#[test]
fn each_damaged_file_meta_information_reads_to_the_end_of_group_0002_with_a_warning() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0002
    let intact = read_file(&file(Damage::Intact))
        .expect("conformant")
        .into_owned();
    assert!(intact.warnings.is_empty());
    assert!(
        intact
            .meta
            .elements()
            .get(tags::FILE_META_INFORMATION_GROUP_LENGTH)
            .is_none(),
        "a Group Length that ends the group is the encoding's, consumed"
    );
    for damage in DAMAGED {
        let bytes = file(damage);
        let read = read_file(&bytes).unwrap_or_else(|e| panic!("{damage:?}: {e}"));
        assert_eq!(read.dataset, intact.dataset, "{damage:?}");
        assert_eq!(read.meta.transfer_syntax(), Some(EXPLICIT), "{damage:?}");
        assert_eq!(read.warnings, Vec::from_iter(warning(damage)), "{damage:?}");

        // The group as the input holds it: every element, a Group Length as it is, its VRs
        // the ones the encoding found gives, nothing added.
        let meta = read.meta.elements();
        for element in intact.meta.elements() {
            let found = meta.get(element.tag).expect("kept");
            assert_eq!(found.value_bytes(), element.value_bytes(), "{damage:?}");
        }
        let length = meta.get(tags::FILE_META_INFORMATION_GROUP_LENGTH);
        let declared = match damage {
            Damage::TooSmall => Some(group_len(damage) - 2),
            Damage::TooLarge => Some(group_len(damage) + 2),
            Damage::NotFirst | Damage::Implicit => Some(group_len(damage)),
            _ => None,
        };
        let value = length.and_then(DataElement::value_bytes);
        assert_eq!(
            value,
            declared.map(u32::to_le_bytes).as_ref().map(|v| &v[..]),
            "{damage:?}"
        );
        assert_eq!(
            meta.len(),
            intact.meta.elements().len() + usize::from(length.is_some())
        );
    }
}

#[test]
fn a_strict_read_fails_on_a_damaged_file_meta_information_as_before() {
    // Covers: REQ-PARSE-0017
    let strict = ReadOptions::new().with_strict(true);
    for damage in DAMAGED {
        let bytes = file(damage);
        let error = read_file_with(&bytes, strict).expect_err("strict");
        match damage {
            Damage::TooSmall | Damage::TooLarge => {
                assert_eq!(
                    error.code(),
                    ErrorCode::UnexpectedEof,
                    "{damage:?}: {error}"
                );
            }
            Damage::Missing | Damage::NotFirst => {
                assert_eq!(error, ParseError::MissingGroupLength { offset: META_START });
            }
            Damage::Implicit | Damage::ImplicitWithoutLength => assert!(
                matches!(
                    error,
                    ParseError::Decode {
                        offset: META_START,
                        source: DecodeError::UnknownVr(_)
                    }
                ),
                "{damage:?}: {error}"
            ),
            Damage::Intact => unreachable!(),
        }
        assert_eq!(
            read_file_from(&mut Cursor::new(&bytes), strict),
            Err(error),
            "{damage:?}"
        );
    }
    assert!(read_file_with(&file(Damage::Intact), strict).is_ok());
}

#[test]
fn a_recovering_read_reads_on_reporting_the_damage_only_when_strict() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0012
    let intact = read_file(&file(Damage::Intact))
        .expect("conformant")
        .into_owned();
    for damage in DAMAGED {
        let bytes = file(damage);
        let lenient = read_file_recovering(&bytes, ReadOptions::new()).expect("DICOM");
        assert!(lenient.diagnostics.is_empty(), "{damage:?}");
        assert!(lenient.is_complete(), "{damage:?}");
        assert_eq!(Ok(&lenient.file), read_file(&bytes).as_ref());

        let strict = ReadOptions::new().with_strict(true);
        let read = read_file_recovering(&bytes, strict).expect("DICOM");
        assert!(read.is_complete(), "{damage:?}");
        assert_eq!(read.file.dataset, intact.dataset, "{damage:?}");
        assert!(read.file.warnings.is_empty(), "{damage:?}");
        let [diagnostic] = &read.diagnostics[..] else {
            panic!("{damage:?}: {:?}", read.diagnostics)
        };
        let expected = warning(damage).expect("damaged");
        assert_eq!(diagnostic.code, code(damage), "{damage:?}");
        assert_eq!(diagnostic.offset, META_START, "{damage:?}");
        assert_eq!(
            diagnostic.path,
            TagPath::new(vec![PathStep::element(expected.tag)])
        );
        assert_eq!(
            diagnostic.message,
            format!("not conformant: {expected}"),
            "{damage:?}"
        );
        assert_eq!(read.file.meta, lenient.file.meta, "{damage:?}");
    }
}

#[test]
fn a_damaged_file_meta_information_reads_from_a_source_as_from_memory() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0013
    for damage in DAMAGED {
        let bytes = file(damage);
        for options in [
            ReadOptions::new(),
            ReadOptions::new().with_strict(true),
            ReadOptions::new().with_defer_values_above(4),
            ReadOptions::new().with_stop_before(tags::PATIENT_NAME),
        ] {
            let from_source = read_file_from(&mut Cursor::new(&bytes), options);
            let from_memory = read_file_with(&bytes, options).map(DicomFile::into_owned);
            assert_eq!(from_source, from_memory, "{damage:?} {options:?}");
            let from_source = read_file_recovering_from(&mut Cursor::new(&bytes), options);
            let from_memory = read_file_recovering(&bytes, options)
                .map(dcmkit::parser::RecoveredFile::into_owned);
            assert_eq!(from_source, from_memory, "{damage:?} {options:?}");
        }
    }
}

#[test]
fn the_reader_and_the_edit_find_the_same_end() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0014
    for damage in DAMAGED {
        let bytes = file(damage);
        let read = read_file(&bytes).expect("reads");
        let view = read_for_edit(&bytes, &ReadOptions::new(), &EditOptions::new()).expect("view");
        assert_eq!(view.file.stopped_at, None, "{damage:?}");
        assert_eq!(view.file.file.dataset, read.dataset, "{damage:?}");
        assert_eq!(view.file.file.meta, read.meta, "{damage:?}");
        let first = read.dataset.iter().next().expect("an element");
        assert_eq!(
            first.tag,
            tags::SOP_CLASS_UID,
            "{damage:?}: the data set starts at byte {}",
            dataset_start(damage)
        );
    }
}

#[test]
fn a_group_cut_short_is_no_damaged_group() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0012
    // Cut between two elements of the group: its Group Length says it goes on, and nothing of
    // another group follows, so where it would end is not known.
    let bytes = file(Damage::Intact);
    let cut = dataset_start(Damage::Intact) - 16; // before (0002,0012), "1.2.3.5\0"
    let cut_short = &bytes[..cut];
    let error = read_file(cut_short).expect_err("cut short");
    assert_eq!(error.code(), ErrorCode::UnexpectedEof, "{error}");
    let read = read_file_recovering(cut_short, ReadOptions::new()).expect("DICOM");
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, ErrorCode::UnexpectedEof);
    assert!(read.file.warnings.is_empty());
    assert_eq!(read.file.meta.elements().len(), 4, "what precedes the cut");
}

#[test]
fn a_group_in_implicit_vr_cut_short_is_refused_too() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0012
    // Its Group Length right, its value where it is in Explicit VR: the group says it goes on.
    // Its end not found, a strict read reads it as long as its Group Length says, in Explicit VR,
    // and fails at its first element; a lenient read and a recovering one fail as the edit does,
    // naming the cut.
    let bytes = file(Damage::Implicit);
    let cut_short = &bytes[..dataset_start(Damage::Implicit) - 16]; // before (0002,0012)
    let unreadable = ParseError::Decode {
        offset: META_START,
        source: DecodeError::UnknownVr([4, 0]),
    };
    let cut = ParseError::Decode {
        offset: META_START + 12,
        source: DecodeError::UnexpectedEof,
    };
    let strict = ReadOptions::new().with_strict(true);
    assert_eq!(read_file_with(cut_short, strict).err(), Some(unreadable));
    assert_eq!(read_file(cut_short).err(), Some(cut.clone()));
    let read = read_file_recovering(cut_short, ReadOptions::new()).expect("DICOM");
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, cut.code());
    assert_eq!(
        diagnostic.offset,
        u64::try_from(cut_short.len()).expect("fits")
    );
    assert!(read.file.warnings.is_empty());
    let refused = read_for_edit(cut_short, &ReadOptions::new(), &EditOptions::new()).err();
    assert_eq!(
        refused,
        Some(EditError::Read(ParseError::Decode {
            offset: META_START + 12,
            source: DecodeError::UnexpectedEof,
        }))
    );
}

#[test]
fn an_element_of_the_group_running_past_the_input_fails_as_the_edit_does() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0012
    // The Implementation Class UID, the group's last element, says it goes on past the input.
    let bytes = file(Damage::Missing);
    let cut_short = &bytes[..bytes.len() - 8]; // the data set gone, and the last value cut
    let cut_short = &cut_short[..dataset_start(Damage::Missing) - 4];
    let refused =
        read_for_edit(cut_short, &ReadOptions::new(), &EditOptions::new()).expect_err("refused");
    let EditError::Read(error) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!(read_file(cut_short).err(), Some(error.clone()));
    let read = read_file_recovering(cut_short, ReadOptions::new()).expect("DICOM");
    let [diagnostic] = &read.diagnostics[..] else {
        panic!("{:?}", read.diagnostics)
    };
    assert_eq!(diagnostic.code, error.code());
    assert_eq!(
        diagnostic.offset,
        u64::try_from(cut_short.len()).expect("fits")
    );
}

#[test]
fn a_file_meta_information_without_a_transfer_syntax_reads_in_the_one_given() {
    // Covers: REQ-PARSE-0017, REQ-PARSE-0003
    let intact = read_file(&file(Damage::Intact))
        .expect("conformant")
        .into_owned();
    let implicit_dataset = {
        let mut set = Vec::new();
        for element in &intact.dataset {
            let value = element.value_bytes().expect("value");
            put_element(element.tag, element.vr, value, IMPLICIT, &mut set);
        }
        set
    };
    let given = ReadOptions::new().with_transfer_syntax(IMPLICIT);
    let empty = [0_u8; 2];
    for (name, uid) in [
        ("absent", None),
        ("empty", Some(&empty[..])),
        ("zero length", Some(&[][..])),
    ] {
        let bytes = file_with(Damage::Intact, uid, &implicit_dataset);
        let refused = read_file(&bytes);
        assert!(
            matches!(
                refused,
                Err(ParseError::UnsupportedTransferSyntax {
                    offset: META_START,
                    ..
                })
            ),
            "{name}: {refused:?}"
        );
        let read = read_file_with(&bytes, given).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(read.dataset, intact.dataset, "{name}");
        assert_eq!(read.meta.transfer_syntax(), None, "{name}: kept as read");
        assert!(read.warnings.is_empty(), "{name}");
        assert_eq!(
            read_file_from(&mut Cursor::new(&bytes), given),
            Ok(read.into_owned()),
            "{name}"
        );

        // Damaged as well: both at once.
        let bytes = file_with(Damage::Missing, uid, &implicit_dataset);
        let read = read_file_with(&bytes, given).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(read.dataset, intact.dataset, "{name}");
        assert_eq!(read.warnings, Vec::from_iter(warning(Damage::Missing)));
    }

    // One the File Meta Information names wins, supported or not.
    let named = read_file_with(&file(Damage::Intact), given)
        .expect("reads")
        .into_owned();
    assert_eq!(named.dataset, intact.dataset);
    let unknown = file_with(Damage::Intact, Some(&ui("1.2.3")), &dataset());
    assert_eq!(
        read_file_with(&unknown, given),
        Err(ParseError::UnsupportedTransferSyntax {
            offset: META_START,
            uid: Some("1.2.3".into()),
        })
    );
}

/// Dictionary tags of text VRs, ascending, with their VR, for generated data sets.
const TEXT_TAGS: &[(Tag, Vr)] = &[
    (tags::STUDY_DATE, Vr::Da),
    (tags::MODALITY, Vr::Cs),
    (tags::STUDY_DESCRIPTION, Vr::Lo),
    (tags::PATIENT_NAME, Vr::Pn),
    (tags::PATIENT_ID, Vr::Lo),
    (tags::STUDY_INSTANCE_UID, Vr::Ui),
    (tags::SERIES_NUMBER, Vr::Is),
];

proptest! {
    #[test]
    fn any_damage_reads_the_data_set_of_its_intact_twin_with_one_warning(
        values in prop::collection::vec(
            proptest::option::of("[0-9A-Z]{0,7}"),
            TEXT_TAGS.len(),
        ),
        damage in prop::sample::select(&DAMAGED[..]),
    ) {
        // Covers: REQ-PARSE-0017
        prop_assume!(values.iter().any(Option::is_some), "a data set after the group");
        let mut dataset = Vec::new();
        for (&(tag, vr), text) in TEXT_TAGS.iter().zip(&values) {
            let Some(text) = text else { continue };
            let mut value = text.as_bytes().to_vec();
            if value.len() % 2 == 1 {
                value.push(if vr == Vr::Ui { 0 } else { b' ' });
            }
            dataset.extend(encode(&[element(tag, vr, value)], EXPLICIT));
        }
        let uid = ui(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let intact = read_file(&file_with(Damage::Intact, Some(&uid), &dataset)).expect("reads").into_owned();
        let bytes = file_with(damage, Some(&uid), &dataset);
        let read = read_file(&bytes).expect("reads");
        prop_assert_eq!(&read.dataset, &intact.dataset);
        prop_assert_eq!(&read.warnings, &Vec::from_iter(warning(damage)));
        prop_assert_eq!(
            read_file_from(&mut Cursor::new(&bytes), ReadOptions::new()),
            Ok(read.into_owned())
        );
        let strict = ReadOptions::new().with_strict(true);
        let recovered = read_file_recovering(&bytes, strict).expect("DICOM");
        prop_assert!(recovered.is_complete());
        let codes: Vec<ErrorCode> = recovered.diagnostics.iter().map(|d| d.code).collect();
        prop_assert_eq!(codes, vec![code(damage)]);
        prop_assert!(read_file_with(&bytes, strict).is_err());
    }
}

// ---- Bare data sets led by File Meta Information (REQ-PARSE-0007) -----------------------------

/// The bare form of a test file damaged as `damage` says: without its File Preamble and `DICM`
/// prefix, led by its File Meta Information.
fn bare(damage: Damage) -> Vec<u8> {
    file(damage)[DicomFile::PREAMBLE_LEN + 4..].to_vec()
}

/// The warning a lenient read of the bare form of a test file damaged as `damage` says gives:
/// that of the Part-10 file, where the bare form starts.
fn bare_warning(damage: Damage) -> Option<ConformanceWarning> {
    warning(damage).map(|warning| ConformanceWarning::new(0, warning.tag, warning.kind))
}

/// The encoding of the File Meta Information of a test file damaged as `damage` says.
fn meta_encoding(damage: Damage) -> TransferSyntax {
    match damage {
        Damage::Implicit | Damage::ImplicitWithoutLength => IMPLICIT,
        _ => EXPLICIT,
    }
}

#[test]
fn a_bare_data_set_led_by_a_damaged_file_meta_information_reads_as_its_part10_file() {
    // Covers: REQ-PARSE-0007, REQ-PARSE-0017
    let raw = ReadOptions::new().with_allow_raw(true);
    let intact = read_file(&file(Damage::Intact))
        .expect("conformant")
        .into_owned();
    for damage in [Damage::Intact].into_iter().chain(DAMAGED) {
        let bytes = bare(damage);
        let read = read_file_with(&bytes, raw).unwrap_or_else(|e| panic!("{damage:?}: {e}"));
        assert_eq!(read.dataset, intact.dataset, "{damage:?}");
        // The group as the Part-10 file has it, but for a Group Length that ends it, which the
        // Part-10 read takes for the encoding's, and a bare read keeps as an element.
        let part10 = read_file(&file(damage)).expect("reads").into_owned();
        let meta = read.meta.elements();
        for element in part10.meta.elements() {
            assert_eq!(meta.get(element.tag), Some(element), "{damage:?}");
        }
        let kept = usize::from(damage == Damage::Intact);
        assert_eq!(
            meta.len(),
            part10.meta.elements().len() + kept,
            "{damage:?}"
        );
        assert_eq!(read.meta.transfer_syntax(), Some(EXPLICIT), "{damage:?}");
        assert_eq!(
            read.origin,
            Origin::Raw {
                inferred: meta_encoding(damage),
                meta_group: true,
                transfer_syntax_declared: true,
            },
            "{damage:?}"
        );
        assert_eq!(
            read.warnings,
            Vec::from_iter(bare_warning(damage)),
            "{damage:?}"
        );
        assert_eq!(
            read_file_from(&mut Cursor::new(&bytes), raw),
            Ok(read.into_owned()),
            "{damage:?}"
        );
    }
}

#[test]
fn a_bare_data_set_led_by_a_damaged_file_meta_information_is_strict_as_a_part10_file() {
    // Covers: REQ-PARSE-0007, REQ-PARSE-0017, REQ-PARSE-0012
    let strict = ReadOptions::new().with_allow_raw(true).with_strict(true);
    let intact = read_file(&file(Damage::Intact))
        .expect("conformant")
        .into_owned();
    assert!(read_file_with(&bare(Damage::Intact), strict).is_ok());
    for damage in DAMAGED {
        let bytes = bare(damage);
        let expected = bare_warning(damage).expect("damaged");
        assert_eq!(
            read_file_with(&bytes, strict),
            Err(ParseError::NonConformant(expected)),
            "{damage:?}"
        );

        let read = read_file_recovering(&bytes, strict).expect("DICOM");
        assert!(read.is_complete(), "{damage:?}");
        assert_eq!(read.file.dataset, intact.dataset, "{damage:?}");
        assert!(read.file.warnings.is_empty(), "{damage:?}");
        let [diagnostic] = &read.diagnostics[..] else {
            panic!("{damage:?}: {:?}", read.diagnostics)
        };
        assert_eq!(diagnostic.code, code(damage), "{damage:?}");
        assert_eq!(diagnostic.offset, 0, "{damage:?}");
        assert_eq!(
            diagnostic.path,
            TagPath::new(vec![PathStep::element(expected.tag)])
        );
    }
}

#[test]
fn the_reader_and_the_edit_find_the_same_end_of_a_bare_file_meta_information() {
    // Covers: REQ-PARSE-0007, REQ-PARSE-0014
    let raw = ReadOptions::new().with_allow_raw(true);
    for damage in [Damage::Intact].into_iter().chain(DAMAGED) {
        let bytes = bare(damage);
        let read = read_file_with(&bytes, raw).expect("reads");
        let view = read_for_edit(&bytes, &raw, &EditOptions::new()).expect("view");
        assert_eq!(view.file.stopped_at, None, "{damage:?}");
        assert_eq!(view.file.file.dataset, read.dataset, "{damage:?}");
        assert_eq!(view.file.file.meta, read.meta, "{damage:?}");
        assert_eq!(
            edit_file_with(&bytes, &[], &raw, &EditOptions::new()).map(|written| written.bytes),
            Ok(bytes.clone()),
            "{damage:?}: comes back as it was"
        );
    }
}

#[test]
fn a_bare_file_meta_information_without_a_group_length_need_not_infer() {
    // Covers: REQ-PARSE-0007
    // Without its Group Length, the group's first element is the File Meta Information Version,
    // OB of two bytes, whose VR and length read in Implicit VR as a 4-byte length (0x0000_424F)
    // that the input may well hold, followed by no group-0002 tag: the first elements read in
    // either VR form, and no encoding infers. Found as a Part-10 file's is, the group is in
    // Explicit VR, as its first header shows.
    let pixels = vec![0; 0x5000];
    let mut dataset = dataset();
    dataset.extend(encode(
        &[element(tags::PIXEL_DATA, Vr::Ob, &pixels[..])],
        EXPLICIT,
    ));
    let uid = ui(uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let bytes =
        file_with(Damage::Missing, Some(&uid), &dataset)[DicomFile::PREAMBLE_LEN + 4..].to_vec();
    let read = read_file_with(&bytes, ReadOptions::new().with_allow_raw(true)).expect("reads");
    assert_eq!(
        read.dataset
            .get(tags::PIXEL_DATA)
            .and_then(DataElement::value_bytes),
        Some(&pixels[..])
    );
    assert_eq!(read.warnings, Vec::from_iter(bare_warning(Damage::Missing)));
}
