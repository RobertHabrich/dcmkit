use super::{Directory, DirectoryCode, Record, RecordType};
use crate::core::{Tag, Vr};
use crate::dictionary::{tags, uids};
use crate::object::{DataElement, Dataset, DicomFile, FileMeta};
use proptest::prelude::*;

/// Where record `index` of a generated directory is.
fn at(index: usize) -> u64 {
    1000 + 64 * u64::try_from(index).expect("fits")
}

/// What a generated offset attribute holds.
#[derive(Debug, Clone)]
enum Ptr {
    Zero,
    Record(usize),
    Inside(usize),
    Value(u32),
    Values(Vec<u32>),
    Absent,
    WrongVr,
}

fn ptr() -> impl Strategy<Value = Ptr> {
    prop_oneof![
        2 => Just(Ptr::Zero),
        6 => (0..24_usize).prop_map(Ptr::Record),
        1 => (0..24_usize).prop_map(Ptr::Inside),
        1 => any::<u32>().prop_map(Ptr::Value),
        1 => prop::collection::vec(any::<u32>(), 0..3).prop_map(Ptr::Values),
        1 => Just(Ptr::Absent),
        1 => Just(Ptr::WrongVr),
    ]
}

fn set(dataset: &mut Dataset<'static>, tag: Tag, ptr: &Ptr) {
    let value = |v: u64| u32::try_from(v).expect("fits");
    let values = match ptr {
        Ptr::Zero => vec![0],
        Ptr::Record(index) => vec![value(at(*index))],
        Ptr::Inside(index) => vec![value(at(*index)) + 2],
        Ptr::Value(v) => vec![*v],
        Ptr::Values(values) => values.clone(),
        Ptr::Absent => return,
        Ptr::WrongVr => {
            dataset.insert(DataElement::bytes(tag, Vr::Ob, vec![0; 4]));
            return;
        }
    };
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    dataset.insert(DataElement::bytes(tag, Vr::Ul, bytes));
}

/// A DICOMDIR in memory whose records have the offset attributes `(next, lower, _)`, each at
/// [`at`] its index, unless the third field says it was not read.
fn file(
    first: &Ptr,
    last: &Ptr,
    records: &[(Ptr, Ptr, bool)],
    transfer_syntax: &str,
) -> DicomFile<'static> {
    let mut dataset = Dataset::new();
    set(
        &mut dataset,
        tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        first,
    );
    set(
        &mut dataset,
        tags::OFFSET_OF_THE_LAST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY,
        last,
    );
    let items = records
        .iter()
        .enumerate()
        .map(|(index, (next, lower, unknown))| {
            let mut item = Dataset::new();
            set(&mut item, tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD, next);
            set(
                &mut item,
                tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY,
                lower,
            );
            item.insert(DataElement::bytes(
                tags::DIRECTORY_RECORD_TYPE,
                Vr::Cs,
                &b"IMAGE "[..],
            ));
            item.set_item_offset((!unknown).then(|| at(index)));
            item
        })
        .collect();
    dataset.insert(DataElement::sequence(
        tags::DIRECTORY_RECORD_SEQUENCE,
        items,
    ));
    let mut meta = Dataset::new();
    meta.insert(DataElement::bytes(
        tags::TRANSFER_SYNTAX_UID,
        Vr::Ui,
        format!("{transfer_syntax}\0").into_bytes(),
    ));
    DicomFile::new(FileMeta::new(meta), dataset)
}

/// Every record in the tree, in depth-first order, walked without recursion.
fn placed<'r, 'd, 'a>(directory: &'r Directory<'d, 'a>) -> Vec<Record<'r, 'd, 'a>> {
    let mut out = Vec::new();
    let records = directory.records().count();
    let mut stack: Vec<_> = directory.roots().collect();
    stack.reverse();
    while let Some(record) = stack.pop() {
        out.push(record);
        // A record placed twice could loop forever: stop before.
        assert!(out.len() <= records, "placed twice");
        let mut children: Vec<_> = record.children().collect();
        children.reverse();
        stack.extend(children);
    }
    out
}

proptest! {
    #[test]
    fn any_pointer_graph_places_each_record_once_or_reports_it(
        first in ptr(),
        last in ptr(),
        records in prop::collection::vec((ptr(), ptr(), prop::bool::weighted(0.05)), 0..24),
        file_len in 900_u64..3000,
        stopped_at in prop::option::of(900_u64..3000),
        explicit in prop::bool::weighted(0.9),
    ) {
        // Covers: REQ-OBJ-0014
        let syntax = if explicit {
            uids::EXPLICIT_VR_LITTLE_ENDIAN
        } else {
            uids::IMPLICIT_VR_LITTLE_ENDIAN
        };
        let file = file(&first, &last, &records, syntax);
        let directory = Directory::new(&file, file_len, stopped_at);
        let placed = placed(&directory);
        let mut seen: Vec<u64> = placed.iter().map(Record::offset).collect();
        seen.sort_unstable();
        let before = seen.len();
        seen.dedup();
        prop_assert_eq!(seen.len(), before, "each record placed once");
        prop_assert_eq!(placed.len() + directory.unreachable().count(), records.len());
        for record in &placed {
            for child in record.children() {
                prop_assert_eq!(child.parent().map(|p| p.offset()), Some(record.offset()));
            }
            prop_assert!(record.offset() != 0, "only records read are linked");
        }
        let reported: Vec<u64> = directory
            .diagnostics()
            .iter()
            .filter(|d| d.code == DirectoryCode::Unreachable)
            .filter_map(|d| d.record)
            .collect();
        let unreachable: Vec<u64> = directory
            .unreachable()
            .map(|r| r.offset())
            .filter(|&offset| offset != 0)
            .collect();
        prop_assert_eq!(reported, unreachable, "each unreachable record reported once");
        prop_assert_eq!(directory.is_consistent(), directory.diagnostics().is_empty());
        for diagnostic in directory.diagnostics() {
            prop_assert!(DirectoryCode::ALL.contains(&diagnostic.code));
            prop_assert!(!diagnostic.message.is_empty());
        }
    }
}

#[test]
fn a_long_chain_and_a_deep_tree_are_walked_without_recursion() {
    // Covers: REQ-OBJ-0014
    let n = if cfg!(miri) { 200 } else { 20_000 };
    for deep in [false, true] {
        let records: Vec<_> = (0..n)
            .map(|i| {
                let link = if i + 1 < n {
                    Ptr::Record(i + 1)
                } else {
                    Ptr::Zero
                };
                if deep {
                    (Ptr::Zero, link, false)
                } else {
                    (link, Ptr::Zero, false)
                }
            })
            .collect();
        let last = if deep {
            Ptr::Record(0)
        } else {
            Ptr::Record(n - 1)
        };
        let file = file(
            &Ptr::Record(0),
            &last,
            &records,
            uids::EXPLICIT_VR_LITTLE_ENDIAN,
        );
        let directory = Directory::new(&file, at(n), None);
        assert!(directory.is_consistent(), "{:?}", directory.diagnostics());
        assert_eq!(placed(&directory).len(), n);
    }
}

/// A directory of one record holding `elements`, at offset 500.
fn one_record(elements: Vec<DataElement<'static>>) -> DicomFile<'static> {
    let mut item = Dataset::new();
    for element in elements {
        item.insert(element);
    }
    item.set_item_offset(Some(500));
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::sequence(
        tags::DIRECTORY_RECORD_SEQUENCE,
        vec![item],
    ));
    DicomFile::new(FileMeta::new(Dataset::new()), dataset)
}

#[test]
fn values_are_trimmed_of_their_padding() {
    // Covers: REQ-OBJ-0014
    let file = one_record(vec![
        DataElement::bytes(tags::DIRECTORY_RECORD_TYPE, Vr::Cs, &b" SR DOCUMENT  "[..]),
        DataElement::bytes(
            tags::REFERENCED_FILE_ID,
            Vr::Cs,
            &b"DIR \\ SUB\\FILE0001  "[..],
        ),
        DataElement::bytes(
            tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE,
            Vr::Ui,
            &b"1.2.3\0"[..],
        ),
        DataElement::bytes(
            tags::REFERENCED_SOP_CLASS_UID_IN_FILE,
            Vr::Ui,
            &b"\xFF\0"[..],
        ),
        DataElement::bytes(
            tags::REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE,
            Vr::Ui,
            &b""[..],
        ),
    ]);
    let directory = Directory::new(&file, 1000, None);
    let record = directory.records().next().expect("one");
    assert_eq!(record.offset(), 500);
    assert_eq!(record.record_type(), Some("SR DOCUMENT"));
    assert_eq!(
        record.referenced_file_id(),
        Some(vec!["DIR", "SUB", "FILE0001"])
    );
    assert_eq!(record.referenced_sop_instance_uid(), Some("1.2.3"));
    assert_eq!(record.referenced_sop_class_uid(), None, "not text");
    assert_eq!(record.referenced_transfer_syntax_uid(), Some(""));
    assert!(format!("{record:?}").contains("SR DOCUMENT"));

    let file = one_record(vec![DataElement::bytes(
        tags::REFERENCED_FILE_ID,
        Vr::Cs,
        &b"  "[..],
    )]);
    let directory = Directory::new(&file, 1000, None);
    let record = directory.records().next().expect("one");
    assert_eq!(record.referenced_file_id(), None, "no components");
    assert_eq!(record.record_type(), None, "absent");
}

#[test]
fn a_record_type_reads_as_a_type_of_table_f_4_1() {
    // Covers: REQ-OBJ-0014
    let typed = |code: &'static [u8]| {
        let file = one_record(vec![DataElement::bytes(
            tags::DIRECTORY_RECORD_TYPE,
            Vr::Cs,
            code,
        )]);
        let directory = Directory::new(&file, 1000, None);
        let record = directory.records().next().expect("one");
        (
            record.known_record_type(),
            record.record_type().map(str::to_owned),
        )
    };
    assert_eq!(
        typed(b"RT DOSE "),
        (Some(RecordType::RtDose), Some("RT DOSE".to_owned()))
    );
    assert_eq!(
        typed(b"VISIT "),
        (None, Some("VISIT".to_owned())),
        "retired: the text only"
    );
    assert_eq!(typed(b"patient "), (None, Some("patient".to_owned())));
    assert_eq!(RecordType::RtStructureSet.to_string(), "RT STRUCTURE SET");
    assert!(RecordType::Patient.may_be_under(None));
    assert!(!RecordType::Image.may_be_under(Some(RecordType::Study)));
}

#[test]
fn codes_have_stable_numbers_and_text() {
    // Covers: REQ-OBJ-0014
    for window in DirectoryCode::ALL.windows(2) {
        assert!(window[0].number() < window[1].number());
    }
    for &code in DirectoryCode::ALL {
        assert_eq!(DirectoryCode::from_number(code.number()), Some(code));
        assert_eq!(code.to_string(), format!("D{:04}", code.number()));
    }
    assert_eq!(DirectoryCode::OffsetNotAtRecord.to_string(), "D0104");
    assert_eq!(DirectoryCode::Unreachable.number(), 201);
    assert_eq!(DirectoryCode::from_number(0), None);
}

#[test]
fn a_diagnostic_displays_its_code_and_message() {
    // Covers: REQ-OBJ-0014
    let file = DicomFile::new(FileMeta::new(Dataset::new()), Dataset::new());
    let directory = Directory::new(&file, 0, None);
    let text: Vec<String> = directory
        .diagnostics()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(text.len(), 2, "{text:?}");
    assert!(
        text[0].starts_with("D0002: the file declares no transfer syntax"),
        "{text:?}"
    );
    assert!(text[1].starts_with("D0001: "), "{text:?}");
}
