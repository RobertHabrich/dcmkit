//! The rows of the attribute tables of PS3.3 2026e that name no single attribute
//! (REQ-VAL-0001): the rows that stand for any number of attributes of a kind ([`Entry::Any`],
//! Tables C.12.1.1.9-1, C.19-1, C.36.23-1, C.38.2-1), the Record Selection Keys of the Basic
//! Directory IOD ([`Entry::Select`], Table F.3-3, §F.5), and the subheadings of Tables 8.8-1 and
//! 8.8-1a, which are not represented.

use std::collections::HashSet;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::iod::{
    AnyAttributes, AnyOf, Attribute, AttributeType, Entry, Macro, Selection, iods,
    module_by_section,
};

/// `UNPARSED.md` of the generated tables.
const UNPARSED: &str = include_str!("../../../src/iod/generated/UNPARSED.md");

/// The macro of `table` that some module of some IOD includes or selects, at any depth.
fn macro_of(table: &str) -> &'static Macro {
    fn search(
        entries: &'static [Entry],
        table: &str,
        seen: &mut HashSet<*const Macro>,
    ) -> Option<&'static Macro> {
        for entry in entries {
            let found = match entry {
                Entry::Include(inclusion) => visit(inclusion.table, table, seen),
                Entry::Select(selection) => selection
                    .cases
                    .iter()
                    .find_map(|case| visit(case.table, table, seen)),
                Entry::Attribute(attribute) => search(attribute.items, table, seen),
                _ => None,
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
    fn visit(
        candidate: &'static Macro,
        table: &str,
        seen: &mut HashSet<*const Macro>,
    ) -> Option<&'static Macro> {
        if candidate.table == table {
            return Some(candidate);
        }
        if seen.insert(std::ptr::from_ref(candidate)) {
            return search(candidate.entries, table, seen);
        }
        None
    }
    let mut seen = HashSet::new();
    iods()
        .iter()
        .flat_map(|iod| iod.modules)
        .find_map(|m| search(m.module.entries, table, &mut seen))
        .unwrap_or_else(|| panic!("no macro of Table {table}"))
}

/// The attribute `tag` among `entries`, at their level.
fn attribute(entries: &'static [Entry], tag: Tag) -> &'static Attribute {
    entries
        .iter()
        .find_map(|e| match e {
            Entry::Attribute(a) if a.tag == tag => Some(a),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no attribute {tag}"))
}

/// The [`Entry::Any`] rows among `entries`, at their level.
fn any_rows(entries: &'static [Entry]) -> Vec<&'static AnyAttributes> {
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::Any(any) => Some(any),
            _ => None,
        })
        .collect()
}

/// The [`Entry::Select`] rows among `entries`, at their level.
fn selections(entries: &'static [Entry]) -> Vec<&'static Selection> {
    entries
        .iter()
        .filter_map(|e| match e {
            Entry::Select(selection) => Some(selection),
            _ => None,
        })
        .collect()
}

/// The items of each matching sequence of the Scope of Inventory Macro hold one row for the Key
/// Attributes (PS3.3 Table C.38.2-1): of the date and time VRs, of UI, or any.
#[test]
fn the_matching_sequences_hold_any_key_attribute() {
    // Covers: REQ-VAL-0001
    let scope = macro_of("C.38.2-1");
    let items = attribute(scope.entries, tags::SCOPE_OF_INVENTORY_SEQUENCE).items;
    let expected: [(Tag, AttributeType, AnyOf, &str); 4] = [
        (
            tags::RANGE_MATCHING_SEQUENCE,
            AttributeType::Two,
            AnyOf::Vr(&[Vr::Da, Vr::Dt, Vr::Tm]),
            "Any DA, DT, or TM Attributes\nKey Attribute Values for matching. Multiple \
             Attributes may be present.",
        ),
        (
            tags::LIST_OF_UID_MATCHING_SEQUENCE,
            AttributeType::One,
            AnyOf::Vr(&[Vr::Ui]),
            "Any UI Key Attribute\nKey Attribute Value for matching.",
        ),
        (
            tags::EMPTY_VALUE_MATCHING_SEQUENCE,
            AttributeType::Two,
            AnyOf::Any,
            "Any Attributes\nKey Attributes with zero-length Values. Multiple Attributes may be \
             present.",
        ),
        (
            tags::GENERAL_MATCHING_SEQUENCE,
            AttributeType::One,
            AnyOf::Any,
            "Any Attributes\nKey Attribute Values for matching. Multiple Attributes may be \
             present.",
        ),
    ];
    for (sequence, kind, of, description) in expected {
        let rows = any_rows(attribute(items, sequence).items);
        let [row] = rows.as_slice() else {
            panic!("{sequence}: {rows:?}");
        };
        assert_eq!((row.kind, row.of, row.description), (kind, of, description));
    }
}

/// The items of the Modified Attributes Sequence hold any attribute of the top-level data set,
/// type 2 (PS3.3 Table C.12.1.1.9-1).
#[test]
fn the_modified_attributes_sequence_holds_any_top_level_attribute() {
    // Covers: REQ-VAL-0001
    let original = macro_of("C.12.1.1.9-1");
    let items = attribute(original.entries, tags::ORIGINAL_ATTRIBUTES_SEQUENCE).items;
    let modified = attribute(items, tags::MODIFIED_ATTRIBUTES_SEQUENCE);
    let rows = any_rows(modified.items);
    let [row] = rows.as_slice() else {
        panic!("{rows:?}");
    };
    assert_eq!(row.kind, AttributeType::Two);
    assert_eq!(row.of, AnyOf::TopLevelDataset);
    assert_eq!(
        row.description,
        "Any Attribute from the top level Data Set that was modified or removed.\nMay include \
         Sequence Attributes and their Items."
    );
}

/// The Raw Data Module ends with its private attributes, type 3 as the row has no Type (PS3.3
/// Table C.19-1, §C.19.1.1).
#[test]
fn the_raw_data_module_has_any_private_attributes() {
    // Covers: REQ-VAL-0001
    let raw = module_by_section("C.19.1").expect("the Raw Data Module");
    let Some(Entry::Any(row)) = raw.entries.last() else {
        panic!("{:?}", raw.entries.last());
    };
    assert_eq!(row.kind, AttributeType::Three);
    assert_eq!(row.of, AnyOf::Private);
    assert_eq!(
        row.description,
        "Include any Private Attributes that contain Raw Data information. See Section C.19.1.1 \
         for further explanation."
    );
}

/// The RT Radiation Salvage Record Module may hold the other attributes of the RT Radiation SOP
/// Instance it references, at Instance level and at RT Control Point level, type 3 as the rows
/// have no Type (PS3.3 Table C.36.23-1, §C.36.23.1.1).
#[test]
fn the_salvage_record_has_the_attributes_of_the_referenced_instance() {
    // Covers: REQ-VAL-0001
    let salvage = module_by_section("C.36.23").expect("the RT Radiation Salvage Record Module");
    let referenced = AnyOf::ReferencedInstance(tags::REFERENCED_RT_INSTANCE_SEQUENCE);

    let rows = any_rows(salvage.entries);
    let [instance] = rows.as_slice() else {
        panic!("{rows:?}");
    };
    assert_eq!(
        (instance.kind, instance.of),
        (AttributeType::Three, referenced)
    );
    assert!(
        instance
            .description
            .starts_with("Optionally, all other Attributes at Instance level")
    );

    let control_points = attribute(
        salvage.entries,
        tags::RT_RADIATION_SALVAGE_RECORD_CONTROL_POINT_SEQUENCE,
    );
    let rows = any_rows(control_points.items);
    let [control_point] = rows.as_slice() else {
        panic!("{rows:?}");
    };
    assert_eq!(
        (control_point.kind, control_point.of),
        (AttributeType::Three, referenced)
    );
    assert!(
        control_point
            .description
            .starts_with("Optionally, all other Attributes at RT Control Point level")
    );
}

/// Each Directory Record holds the keys of its type: the table of PS3.3 §F.5 that Directory
/// Record Type (0004,1430) selects (Table F.3-3, ">Include Record Selection Keys").
#[test]
fn a_directory_record_holds_the_keys_of_its_type() {
    // Covers: REQ-VAL-0001
    let directory = module_by_section("F.3.2.2").expect("the Directory Information Module");
    let records = attribute(directory.entries, tags::DIRECTORY_RECORD_SEQUENCE);
    let found = selections(records.items);
    let [keys] = found.as_slice() else {
        panic!("{found:?}");
    };
    assert_eq!(keys.by, tags::DIRECTORY_RECORD_TYPE);

    // Each type of Directory Record of §F.5 with a key table, in the standard's order: 34 of
    // its 49 sections, the others retired (and the HL7 Structured Document's).
    assert_eq!(keys.cases.len(), 34);
    let values: Vec<&str> = keys.cases.iter().map(|c| c.value).collect();
    assert_eq!(
        values[..4],
        ["PATIENT", "STUDY", "SERIES", "IMAGE"],
        "{values:?}"
    );
    assert_eq!(values.last(), Some(&"WF PRESENTATION"));
    assert_eq!(values.iter().collect::<HashSet<_>>().len(), values.len());
    assert!(
        keys.cases
            .iter()
            .all(|c| c.table.section.starts_with("F.5.") && c.table.table.starts_with("F.5-"))
    );

    let patient = keys.case("PATIENT").expect("the Patient Keys");
    assert_eq!(
        (patient.name, patient.section, patient.table),
        ("Patient Keys", "F.5.1", "F.5-1")
    );
    assert_eq!(
        attribute(patient.entries, tags::PATIENT_NAME).kind,
        AttributeType::Two
    );
    assert_eq!(
        attribute(patient.entries, tags::PATIENT_ID).kind,
        AttributeType::One
    );
    assert_eq!(
        keys.case("RT DOSE").map(|m| m.table),
        Some("F.5-19"),
        "§F.5.19"
    );
    // No table for a retired type, nor for PRIVATE, nor for a padded value.
    assert!(keys.case("TOPIC").is_none());
    assert!(keys.case("PRIVATE").is_none());
    assert!(keys.case("PATIENT ").is_none());
}

/// Counts the attributes and the `Entry::Any` rows of `entries`, the inclusions expanded.
fn count(entries: &'static [Entry], attributes: &mut usize, any: &mut usize) {
    for entry in entries {
        match entry {
            Entry::Attribute(a) => {
                *attributes += 1;
                count(a.items, attributes, any);
            }
            Entry::Include(inclusion) => count(inclusion.table.entries, attributes, any),
            Entry::Any(_) => *any += 1,
            _ => {}
        }
    }
}

/// [`flatten`](dcmkit::iod::flatten) yields only attributes: not the rows that stand for any
/// attribute of a kind, nor the keys a selection may choose.
#[test]
fn flatten_yields_neither_any_nor_selected_rows() {
    // Covers: REQ-VAL-0001
    let directory = module_by_section("F.3.2.2").expect("the Directory Information Module");
    assert!(
        directory
            .flatten()
            .all(|a| a.attribute.tag != tags::PATIENT_NAME)
    );
    assert!(
        directory
            .flatten()
            .any(|a| a.attribute.tag == tags::DIRECTORY_RECORD_TYPE)
    );

    // The Scope of Inventory Macro: its attributes, and four rows of any attribute that add none.
    let scope = macro_of("C.38.2-1");
    let (mut attributes, mut any) = (0, 0);
    count(scope.entries, &mut attributes, &mut any);
    assert_eq!(any, 4);
    assert_eq!(scope.flatten().count(), attributes);
}

/// The subheadings of the Code Sequence Macros name no attribute and are not represented
/// (PS3.3 Tables 8.8-1 and 8.8-1a): each table starts with the standard's first row after its
/// subheading, Code Value (0008,0100) in the Basic Code Sequence Macro, the inclusion of that
/// macro in the Code Sequence Macro.
#[test]
fn the_subheadings_of_the_code_sequence_macros_are_skipped() {
    // Covers: REQ-VAL-0001
    let basic = macro_of("8.8-1a");
    assert!(
        matches!(basic.entries.first(), Some(Entry::Attribute(a)) if a.tag == tags::CODE_VALUE),
        "{:?}",
        basic.entries.first()
    );
    let code = macro_of("8.8-1");
    assert!(
        matches!(code.entries.first(), Some(Entry::Include(i)) if i.table == basic),
        "{:?}",
        code.entries.first()
    );
    for table in [basic, code] {
        assert!(
            table
                .entries
                .iter()
                .all(|e| matches!(e, Entry::Attribute(_) | Entry::Include(_)))
        );
    }
}

/// The key tables of the Directory Records end, but for four, with a row of any other attribute
/// of the modules of an Information Entity, or of one module but an attribute, type 3 (PS3.3
/// §F.5): "Any other Attribute of the Patient IE Modules", Table F.5-1.
#[test]
fn the_key_tables_end_with_any_other_attribute() {
    // Covers: REQ-VAL-0001
    let directory = module_by_section("F.3.2.2").expect("the Directory Information Module");
    let records = attribute(directory.entries, tags::DIRECTORY_RECORD_SEQUENCE);
    let found = selections(records.items);
    let [keys] = found.as_slice() else {
        panic!("{found:?}");
    };
    let last = |value: &str| -> Option<&'static AnyAttributes> {
        match keys.case(value).expect(value).entries.last() {
            Some(Entry::Any(any)) => Some(any),
            _ => None,
        }
    };

    let patient = last("PATIENT").expect("Table F.5-1");
    assert_eq!(patient.kind, AttributeType::Three);
    assert_eq!(patient.of, AnyOf::IeModules("Patient"));
    assert_eq!(
        patient.description,
        "Any other Attribute of the Patient IE Modules"
    );
    // Tables F.5-25 and F.5-26 word it without "other".
    let sr = last("SR DOCUMENT").expect("Table F.5-25");
    assert_eq!(sr.of, AnyOf::IeModules("SR Document"));
    assert_eq!(
        sr.description,
        "Any Attribute of the SR Document IE Modules"
    );
    assert_eq!(
        last("KEY OBJECT DOC").map(|a| a.of),
        Some(AnyOf::IeModules("SR Document"))
    );
    // Table F.5-49's row has no Type cell: type 3.
    let presentation = last("WF PRESENTATION").expect("Table F.5-49");
    assert_eq!(
        (presentation.kind, presentation.of),
        (
            AttributeType::Three,
            AnyOf::IeModules("Waveform Presentation State")
        )
    );
    // Table F.5-32: the Encapsulated Document Module but Encapsulated Document (0042,0011).
    let document = last("ENCAP DOC").expect("Table F.5-32");
    assert_eq!(document.kind, AttributeType::Three);
    let AnyOf::Module {
        section, except, ..
    } = document.of
    else {
        panic!("{:?}", document.of);
    };
    assert_eq!(
        (section, except),
        ("C.24.2", &[tags::ENCAPSULATED_DOCUMENT][..])
    );

    let ending: Vec<&str> = keys
        .cases
        .iter()
        .filter(|c| !matches!(c.table.entries.last(), Some(Entry::Any(_))))
        .map(|c| c.value)
        .collect();
    assert_eq!(ending.len(), 4, "{ending:?}");
}

/// None of the rows `dcmkit::iod` now represents, or skips as subheadings, is left in
/// `UNPARSED.md`.
#[test]
fn unparsed_lists_none_of_them() {
    // Covers: REQ-VAL-0001
    for row in [
        "BASIC CODED ENTRY ATTRIBUTES",
        "ENHANCED ENCODING MODE",
        "Any Attribute from the top level Data Set that was modified or removed.",
        "Any DA, DT, or TM Attributes",
        "Any UI Key Attribute",
        ">>Any Attributes",
        "Optionally, all other Attributes",
        "Include any Private Attributes",
        "Include Record Selection Keys \\|",
        "Any other Attribute of the",
        "IE Modules",
    ] {
        assert!(!UNPARSED.contains(row), "{row}");
    }
    assert!(!UNPARSED.contains("| Table F.5-"));
    // Nor any other row of the tables that hold them but Table F.3-3, whose other findings are
    // attribute rows, nor any row of the key tables of §F.5.
    for table in [
        "8.8-1",
        "8.8-1a",
        "C.12.1.1.9-1",
        "C.19-1",
        "C.36.23-1",
        "C.38.2-1",
    ] {
        assert!(
            !UNPARSED.contains(&format!("| Table {table} |")),
            "Table {table}"
        );
    }
}
