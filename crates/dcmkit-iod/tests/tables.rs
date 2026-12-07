//! The generated IOD, module and macro tables (REQ-VAL-0001) and the SOP Class → IOD mapping
//! (REQ-VAL-0002), with the Enumerated Values and Defined Terms of the attributes (REQ-VAL-0006):
//! known entries of PS3.3 and PS3.4 2026c, and invariants over every table.

use std::collections::HashSet;

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{UidType, tags, uid_entries, uids};
use dcmkit_iod::{
    Attribute, AttributeType, Entry, Iod, Macro, Module, Usage, ValueKind, ValueSet, flatten,
    iod_for_sop_class, iods, module_by_section,
};

fn module_use<'a>(iod: &'a Iod, section: &str) -> &'a dcmkit_iod::ModuleUse {
    iod.modules
        .iter()
        .find(|m| m.module.section == section)
        .unwrap_or_else(|| panic!("{} has no module {section}", iod.name))
}

/// The attribute `tag` at the top level of `module`, through its inclusions.
fn top_level(module: &'static Module, tag: Tag) -> &'static Attribute {
    module
        .flatten()
        .find(|a| a.depth == 0 && a.attribute.tag == tag)
        .unwrap_or_else(|| panic!("{} has no top-level {tag}", module.name))
        .attribute
}

#[test]
fn the_ct_image_iod_has_its_modules_with_their_usage() {
    // Covers: REQ-VAL-0001
    let ct = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("CT Image Storage has an IOD");
    assert_eq!(ct.name, "CT Image IOD");
    assert_eq!(ct.section, "A.3");

    let patient = module_use(ct, "C.7.1.1");
    assert_eq!(patient.ie, "Patient");
    assert_eq!(patient.module.name, "Patient Module");
    assert_eq!(patient.usage, Usage::Mandatory);

    let ct_image = module_use(ct, "C.8.2.1");
    assert_eq!(ct_image.ie, "Image");
    assert_eq!(ct_image.module.name, "CT Image Module");
    assert_eq!(ct_image.usage, Usage::Mandatory);

    assert_eq!(module_use(ct, "C.7.1.3").usage, Usage::UserOption);
    let Usage::Conditional(condition) = module_use(ct, "C.7.6.4").usage else {
        panic!("the Contrast/Bolus Module is conditional");
    };
    assert!(
        condition.starts_with("Required if contrast media"),
        "{condition}"
    );

    // The rows keep the standard's order: Patient first, SOP Common among the last.
    assert_eq!(
        ct.modules.first().map(|m| m.module.section),
        Some("C.7.1.1")
    );
    assert!(ct.modules.iter().any(|m| m.module.section == "C.12.1"));
}

#[test]
fn the_patient_module_has_its_attributes_types_and_nesting() {
    // Covers: REQ-VAL-0001
    let patient = module_by_section("C.7.1.1").expect("the Patient Module");
    assert_eq!(patient.name, "Patient Module");

    let name = top_level(patient, tags::PATIENT_NAME);
    assert_eq!(name.kind, AttributeType::Two);
    assert_eq!(name.condition, None);
    assert!(name.items.is_empty());

    let calendar = top_level(patient, tags::PATIENT_ALTERNATIVE_CALENDAR);
    assert_eq!(calendar.kind, AttributeType::OneC);
    let condition = calendar
        .condition
        .expect("a 1C attribute has its condition");
    assert!(condition.starts_with("Required if"), "{condition}");

    // Other Patient IDs Sequence: its items hold Patient ID, type 1 there (type 2 at the top),
    // and the Issuer of Patient ID Macro, included, not copied in.
    let other_ids = top_level(patient, tags::OTHER_PATIENT_I_DS_SEQUENCE);
    assert_eq!(other_ids.kind, AttributeType::Three);
    let Entry::Attribute(id) = &other_ids.items[0] else {
        panic!("the first item row is an attribute");
    };
    assert_eq!((id.tag, id.kind), (tags::PATIENT_ID, AttributeType::One));
    let Entry::Include(issuer) = &other_ids.items[1] else {
        panic!("the second item row includes the Issuer of Patient ID Macro");
    };
    assert_eq!(issuer.table, "10-18");
    assert_eq!(issuer.name, "Issuer of Patient ID Macro");

    // The same macro at the top level is the same shared definition.
    let Some(Entry::Include(top_issuer)) = patient.entries.get(2) else {
        panic!("the Patient Module includes Table 10-18 after Patient ID");
    };
    assert!(std::ptr::eq(*top_issuer, *issuer));

    // Flattened, the macro's attributes appear in place: Issuer of Patient ID (0010,0021) at
    // the top level, after Patient ID, and in the items of Other Patient IDs Sequence.
    let flat: Vec<(Tag, usize)> = patient
        .flatten()
        .map(|a| (a.attribute.tag, a.depth))
        .collect();
    let position = |entry: (Tag, usize)| flat.iter().position(|e| *e == entry);
    let top_id = position((tags::PATIENT_ID, 0)).expect("Patient ID at the top");
    let top_issuer_at = position((tags::ISSUER_OF_PATIENT_ID, 0)).expect("flattened macro");
    assert!(top_id < top_issuer_at);
    assert!(
        position((tags::ISSUER_OF_PATIENT_ID, 1)).is_some(),
        "in the items"
    );
    let from_macro = patient
        .flatten()
        .find(|a| a.attribute.tag == tags::ISSUER_OF_PATIENT_ID)
        .expect("flattened");
    assert_eq!(from_macro.from.map(|m| m.table), Some("10-18"));
}

#[test]
fn every_storage_sop_class_of_the_registry_has_its_iod() {
    // Covers: REQ-VAL-0002
    // Registered in PS3.6 Table A-1, but defined by NEMA's DICOS and ASTM's DICONDE standards,
    // not by PS3.3: PS3.4 maps no IOD to them.
    let elsewhere = [
        uids::DICOSCT_IMAGE_STORAGE,
        uids::DICOS_THREAT_DETECTION_REPORT_STORAGE,
        uids::DICOS2DAIT_STORAGE,
        uids::DICOS3DAIT_STORAGE,
        uids::DICOS_QUADRUPOLE_RESONANCE_STORAGE,
        uids::DICOS_DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PRESENTATION,
        uids::DICOS_DIGITAL_X_RAY_IMAGE_STORAGE_FOR_PROCESSING,
        uids::EDDY_CURRENT_IMAGE_STORAGE,
        uids::EDDY_CURRENT_MULTI_FRAME_IMAGE_STORAGE,
        uids::THERMOGRAPHY_IMAGE_STORAGE,
        uids::THERMOGRAPHY_MULTI_FRAME_IMAGE_STORAGE,
        uids::ULTRASOUND_WAVEFORM_STORAGE,
    ];
    for uid in elsewhere {
        assert!(iod_for_sop_class(uid).is_none(), "{uid}");
    }
    let mut mapped = 0;
    let mut missing = Vec::new();
    for entry in uid_entries().iter().filter(|e| e.kind == UidType::SopClass) {
        let iod = iod_for_sop_class(entry.value);
        if entry.retired {
            assert!(iod.is_none(), "{}: retired, no IOD in 2026c", entry.name);
            continue;
        }
        if elsewhere.contains(&entry.value) {
            continue;
        }
        if entry.name.ends_with(" Storage") {
            match iod {
                Some(iod) => {
                    assert!(!iod.modules.is_empty(), "{}", iod.name);
                    mapped += 1;
                }
                None => missing.push(format!("{} ({})", entry.name, entry.value)),
            }
        }
    }
    assert!(
        missing.is_empty(),
        "storage SOP Classes without an IOD: {missing:#?}"
    );
    assert!(mapped > 150, "{mapped} storage SOP Classes");

    for (uid, section, name) in [
        (uids::MR_IMAGE_STORAGE, "A.4", "MR Image IOD"),
        (
            uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
            "A.8.1",
            "Secondary Capture Image IOD",
        ),
        (
            uids::ENHANCED_CT_IMAGE_STORAGE,
            "A.38.1",
            "Enhanced CT Image IOD",
        ),
        (uids::BASIC_TEXT_SR_STORAGE, "A.35.1", "Basic Text SR IOD"),
        // Table GG.3-1 and Table I.4-1 of PS3.4.
        (
            uids::HANGING_PROTOCOL_STORAGE,
            "A.44",
            "Hanging Protocol IOD",
        ),
        (
            uids::MEDIA_STORAGE_DIRECTORY_STORAGE,
            "F.3",
            "Basic Directory IOD",
        ),
    ] {
        let iod = iod_for_sop_class(uid).unwrap_or_else(|| panic!("{uid} has an IOD"));
        assert_eq!((iod.section, iod.name), (section, name), "{uid}");
    }

    assert!(
        iod_for_sop_class(uids::VERIFICATION).is_none(),
        "not a storage SOP Class"
    );
    let padded = format!("{}\0", uids::CT_IMAGE_STORAGE);
    assert!(iod_for_sop_class(&padded).is_none(), "compared exactly");
    assert!(iod_for_sop_class("").is_none());
}

#[test]
fn every_module_of_every_iod_is_found_by_its_section() {
    // Covers: REQ-VAL-0001
    assert!(iods().len() > 170, "{} IODs", iods().len());
    for iod in iods() {
        assert!(!iod.modules.is_empty(), "{}", iod.name);
        assert!(iod.name.ends_with(" IOD"), "{}", iod.name);
        for row in iod.modules {
            assert!(!row.ie.is_empty(), "{}: {}", iod.name, row.module.name);
            let found = module_by_section(row.module.section)
                .unwrap_or_else(|| panic!("{} is not found", row.module.section));
            assert!(std::ptr::eq(found, row.module), "{}", row.module.section);
        }
    }
    assert!(module_by_section("C.99.99").is_none());
}

/// Every attribute of every module, through every inclusion, is well formed: a sequence by the
/// dictionary wherever it has item rows, a condition on most conditional ones, and depths that
/// grow by at most one level at a time.
#[test]
fn every_module_flattens_to_well_formed_attributes() {
    // Covers: REQ-VAL-0001
    let mut seen = HashSet::new();
    let (mut attributes, mut conditional, mut with_condition) = (0, 0, 0);
    for module in iods().iter().flat_map(|iod| iod.modules).map(|m| m.module) {
        if !seen.insert(module.section) {
            continue;
        }
        let mut previous_depth = 0;
        for flat in module.flatten() {
            let attribute = flat.attribute;
            assert!(
                flat.depth <= previous_depth + 1,
                "{}: {} nested too deep",
                module.name,
                attribute.tag
            );
            previous_depth = flat.depth;
            attributes += 1;
            if !attribute.items.is_empty()
                && let Some(entry) = dcmkit_dictionary::get(attribute.tag)
            {
                assert!(
                    entry.vrs.contains(&Vr::Sq),
                    "{}: {} has item rows but is no sequence",
                    module.name,
                    attribute.tag
                );
            }
            if attribute.kind.is_conditional() {
                conditional += 1;
                with_condition += usize::from(attribute.condition.is_some());
            } else {
                assert_eq!(
                    attribute.condition, None,
                    "{}: {}",
                    module.name, attribute.tag
                );
            }
        }
    }
    assert!(attributes > 10_000, "{attributes} attributes");
    // UNPARSED.md lists the few conditions the generator could not find.
    assert!(
        with_condition * 100 >= conditional * 98,
        "{with_condition} of {conditional}"
    );
}

/// The content tree of a Structured Report includes itself (PS3.3 §C.17.3): flattening expands
/// each recursive inclusion once on each path, and ends.
#[test]
fn recursive_macros_flatten_finitely() {
    // Covers: REQ-VAL-0001
    let content = module_by_section("C.17.3").expect("the SR Document Content Module");
    let count = content.flatten().count();
    assert!(count > 10 && count < 100_000, "{count} attributes");
    let at = |tag: Tag| -> Vec<usize> {
        content
            .flatten()
            .filter(|a| a.attribute.tag == tag)
            .map(|a| a.depth)
            .collect()
    };
    // The Document Relationship Macro (Table C.17-6) holds Content Sequence, whose items include
    // that macro again, and the Document Content Macro (Table C.17-5): the first is skipped
    // there, the second expanded.
    assert_eq!(at(tags::CONTENT_SEQUENCE), [0]);
    assert_eq!(at(tags::RELATIONSHIP_TYPE), [1]);
    assert_eq!(at(tags::VALUE_TYPE), [0, 1]);

    // The inclusion refers to the macro by its table.
    let Some(Entry::Include(relationship)) = content
        .entries
        .iter()
        .find(|e| matches!(e, Entry::Include(m) if m.table == "C.17-6"))
    else {
        panic!("the module includes Table C.17-6");
    };
    assert_eq!(relationship.name, "Document Relationship Macro");
    assert_eq!(flatten(&[]).count(), 0);
}

/// The macro of `table` that some module of some IOD includes, at any depth.
fn included_macro(table: &str) -> Option<&'static Macro> {
    fn search(
        entries: &'static [Entry],
        table: &str,
        seen: &mut HashSet<*const Macro>,
    ) -> Option<&'static Macro> {
        for entry in entries {
            match entry {
                Entry::Include(m) if m.table == table => return Some(m),
                Entry::Include(m) => {
                    if seen.insert(std::ptr::from_ref(*m))
                        && let Some(found) = search(m.entries, table, seen)
                    {
                        return Some(found);
                    }
                }
                Entry::Attribute(a) => {
                    if let Some(found) = search(a.items, table, seen) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }
    let mut seen = HashSet::new();
    iods()
        .iter()
        .flat_map(|iod| iod.modules)
        .find_map(|m| search(m.module.entries, table, &mut seen))
}

/// The rows of the Image Reference Macro (Table C.18.4-1) one level below its inclusion of the
/// Composite Object Reference Macro (Table C.18.3-1) are in the items of that macro's
/// Referenced SOP Sequence: the sequence is there once, at the top. Likewise the Waveform
/// Reference Macro (Table C.18.5-1).
#[test]
fn rows_below_an_inclusion_extend_the_included_sequence() {
    // Covers: REQ-VAL-0001
    for (table, extension) in [
        ("C.18.4-1", tags::REFERENCED_FRAME_NUMBER),
        ("C.18.5-1", tags::REFERENCED_WAVEFORM_CHANNELS),
    ] {
        let reference = included_macro(table).unwrap_or_else(|| panic!("Table {table} is used"));
        let flat: Vec<(Tag, usize)> = reference
            .flatten()
            .map(|a| (a.attribute.tag, a.depth))
            .collect();
        let top: Vec<Tag> = flat
            .iter()
            .filter(|(_, d)| *d == 0)
            .map(|(t, _)| *t)
            .collect();
        assert_eq!(top, [tags::REFERENCED_SOP_SEQUENCE], "{table}: {flat:?}");
        assert!(flat.contains(&(extension, 1)), "{table}: {flat:?}");
    }
}

#[test]
fn attribute_types_read_as_the_standard_writes_them() {
    let all = [
        (AttributeType::One, "1", false),
        (AttributeType::OneC, "1C", true),
        (AttributeType::Two, "2", false),
        (AttributeType::TwoC, "2C", true),
        (AttributeType::Three, "3", false),
    ];
    for (kind, text, conditional) in all {
        assert_eq!(kind.as_str(), text);
        assert_eq!(kind.to_string(), text);
        assert_eq!(kind.is_conditional(), conditional);
    }
}

#[test]
fn macros_print_by_name_not_by_content() {
    let content = module_by_section("C.17.3").expect("the SR Document Content Module");
    let printed = format!("{content:?}");
    assert!(printed.contains("Macro { name: "), "{printed}");
    assert!(printed.len() < 1_000_000);
}

/// The value lists of the attribute `tag` at the top level of the module of `section`, as
/// `(kind, position, terms)`.
fn lists(section: &str, tag: Tag) -> Vec<(ValueKind, Option<u8>, &'static [&'static str])> {
    let module = module_by_section(section).expect("a module");
    top_level(module, tag)
        .values
        .iter()
        .map(|list: &ValueSet| (list.kind, list.position, list.terms))
        .collect()
}

#[test]
fn attributes_have_the_value_lists_of_their_rows() {
    // Covers: REQ-VAL-0006
    // Patient's Sex: Enumerated Values M, F, O for every value (PS3.3 Table C.7-1).
    assert_eq!(
        lists("C.7.1.1", tags::PATIENT_SEX),
        [(ValueKind::Enumerated, None, &["M", "F", "O"][..])]
    );
    // Image Type in the General Image Module: Value 1 and Value 2, from §C.7.6.1.1.2.
    assert_eq!(
        lists("C.7.6.1", tags::IMAGE_TYPE),
        [
            (ValueKind::Enumerated, Some(1), &["ORIGINAL", "DERIVED"][..]),
            (
                ValueKind::Enumerated,
                Some(2),
                &["PRIMARY", "SECONDARY"][..]
            ),
        ]
    );
    // Modality in the General Series Module: the Defined Terms of §C.7.3.1.1.1, its Retired
    // Defined Terms among them.
    let modality = lists("C.7.3.1", tags::MODALITY);
    let [(ValueKind::Defined, None, terms)] = modality[..] else {
        panic!("one list of Defined Terms: {modality:?}");
    };
    assert!(terms.contains(&"CT") && terms.contains(&"DS"), "{terms:?}");
    // Pixel Representation in the US Image Module, written in hexadecimal (§C.8.5.6.1.3).
    assert_eq!(
        lists("C.8.5.6", tags::PIXEL_REPRESENTATION),
        [(ValueKind::Enumerated, None, &["0000H"][..])]
    );
    // Bits Allocated in the Segmentation Image Module: lists by Segmentation Type only, which
    // UNPARSED.md lists as conditional.
    assert_eq!(lists("C.8.20.2", tags::BITS_ALLOCATED), []);
}

#[test]
fn every_value_list_has_terms_and_a_position_from_one() {
    // Covers: REQ-VAL-0006
    for module in iods().iter().flat_map(|iod| iod.modules).map(|m| m.module) {
        for flat in module.flatten() {
            for list in flat.attribute.values {
                assert!(!list.terms.is_empty(), "{}: {list:?}", module.name);
                assert!(list.position.is_none_or(|p| p >= 1), "{list:?}");
                assert!(list.applies_to(list.position.map_or(1, usize::from)));
            }
        }
    }
}
