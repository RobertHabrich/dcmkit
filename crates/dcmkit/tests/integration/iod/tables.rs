//! The generated IOD, module and macro tables (REQ-VAL-0001) and the SOP Class → IOD mapping
//! (REQ-VAL-0002), with the Enumerated Values and Defined Terms of the attributes (REQ-VAL-0006):
//! known entries of PS3.3 and PS3.4 2026e, and invariants over every table.

use std::collections::HashSet;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uid_entries, uids};
use dcmkit::iod::{
    Attribute, AttributeType, Entry, Inclusion, Iod, Macro, Module, Usage, ValueKind, ValueSet,
    flatten, iod_for_sop_class, iods, module_by_section, replacement_sop_class,
};

fn module_use<'a>(iod: &'a Iod, section: &str) -> &'a dcmkit::iod::ModuleUse {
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
    assert_eq!(issuer.table.table, "10-18");
    assert_eq!(issuer.table.name, "Issuer of Patient ID Macro");
    assert_eq!(issuer.condition, None, "an unconditional inclusion");

    // The same macro at the top level is the same shared definition.
    let Some(Entry::Include(top_issuer)) = patient.entries.get(2) else {
        panic!("the Patient Module includes Table 10-18 after Patient ID");
    };
    assert!(std::ptr::eq(top_issuer.table, issuer.table));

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
    for entry in uid_entries().iter().filter(|e| e.is_sop_class()) {
        let iod = iod_for_sop_class(entry.value);
        if entry.retired {
            assert!(iod.is_none(), "{}: retired, no IOD in 2026e", entry.name);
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

/// The type of the attribute at `path` in `entries`, inclusions expanded, if they list it.
fn type_at(entries: &'static [Entry], path: &[Tag]) -> Option<AttributeType> {
    let (tag, inner) = path.split_first()?;
    let attribute = flatten(entries)
        .find(|a| a.depth == 0 && a.attribute.tag == *tag)?
        .attribute;
    if inner.is_empty() {
        Some(attribute.kind)
    } else {
        type_at(attribute.items, inner)
    }
}

#[test]
fn the_type_overrides_are_the_standards() {
    // Covers: REQ-VAL-0001
    use AttributeType::{One, OneC, Three, Two};
    // Per override: the module, the attribute, its type there, and the modules overridden, each
    // with its type.
    type Row = (
        &'static str,
        &'static [Tag],
        AttributeType,
        &'static str,
        Option<AttributeType>,
    );
    let mut found: Vec<Row> = Vec::new();
    let mut seen = HashSet::new();
    for row in iods().iter().flat_map(|iod| iod.modules) {
        let module = row.module;
        if !seen.insert(module.section) {
            continue;
        }
        for one in module.type_overrides {
            let kind = type_at(module.entries, one.attribute)
                .unwrap_or_else(|| panic!("{} lists {:?}", module.name, one.attribute));
            assert!(one.text.contains("overrid"), "{}", one.text);
            for &section in one.modules {
                let other = module_by_section(section).expect("a module of an IOD");
                found.push((
                    module.section,
                    one.attribute,
                    kind,
                    section,
                    type_at(other.entries, one.attribute),
                ));
            }
        }
    }
    found.sort_unstable_by_key(|&(section, attribute, _, other, _)| (section, attribute, other));
    let value: &'static [Tag] = &[tags::SHUTTER_PRESENTATION_VALUE];
    let color: &'static [Tag] = &[tags::SHUTTER_PRESENTATION_COLOR_CIE_LAB_VALUE];
    let averaging: &'static [Tag] = &[
        tags::MASK_SUBTRACTION_SEQUENCE,
        tags::CONTRAST_FRAME_AVERAGING,
    ];
    let expected: [Row; 8] = [
        ("C.11.12", value, OneC, "C.7.6.11", Some(Three)),
        ("C.11.12", color, OneC, "C.7.6.11", Some(Three)),
        ("C.11.12", color, OneC, "C.7.6.15", Some(Three)),
        (
            "C.11.13",
            &[tags::RECOMMENDED_VIEWING_MODE],
            OneC,
            "C.7.6.10",
            Some(Two),
        ),
        ("C.11.13", averaging, OneC, "C.7.6.10", Some(Three)),
        ("C.24.1", &[tags::MODALITY], One, "C.8.6.1", Some(Three)),
        ("C.8.6.1", &[tags::MODALITY], Three, "C.7.3.1", Some(One)),
        (
            "C.8.6.3",
            &[tags::FRAME_INCREMENT_POINTER],
            OneC,
            "C.7.6.6",
            Some(One),
        ),
    ];
    assert_eq!(found, expected);

    // The clause that says so is no part of the condition.
    let sc_multi_frame = module_by_section("C.8.6.3").expect("the SC Multi-frame Image Module");
    assert_eq!(
        top_level(sc_multi_frame, tags::FRAME_INCREMENT_POINTER).condition,
        Some("Shall be present if Number of Frames is greater than 1.")
    );
}

/// Every attribute of every module, through every inclusion, is well formed: a sequence by the
/// dictionary wherever it has item rows, a condition on every conditional one, and depths that
/// grow by at most one level at a time.
#[test]
fn every_module_flattens_to_well_formed_attributes() {
    // Covers: REQ-VAL-0001
    let mut seen = HashSet::new();
    let mut attributes = 0;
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
                && let Some(entry) = dcmkit::dictionary::get(attribute.tag)
            {
                assert!(
                    entry.vrs.contains(&Vr::Sq),
                    "{}: {} has item rows but is no sequence",
                    module.name,
                    attribute.tag
                );
            }
            if attribute.kind.is_conditional() {
                // Every 1C and 2C attribute of PS3.3 2026e has its condition: UNPARSED.md lists
                // none whose condition the generator could not find.
                assert!(
                    attribute.condition.is_some(),
                    "{}: {} has no condition",
                    module.name,
                    attribute.tag
                );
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
        .find(|e| matches!(e, Entry::Include(m) if m.table.table == "C.17-6"))
    else {
        panic!("the module includes Table C.17-6");
    };
    assert_eq!(relationship.table.name, "Document Relationship Macro");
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
                Entry::Include(m) if m.table.table == table => return Some(m.table),
                Entry::Include(m) => {
                    if seen.insert(std::ptr::from_ref(m.table))
                        && let Some(found) = search(m.table.entries, table, seen)
                    {
                        return Some(found);
                    }
                }
                Entry::Attribute(a) => {
                    if let Some(found) = search(a.items, table, seen) {
                        return Some(found);
                    }
                }
                _ => {}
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

/// Every inclusion of the macro of `table` in the tables, at any depth, each once.
fn inclusions_of(table: &str) -> Vec<&'static Inclusion> {
    fn search(
        entries: &'static [Entry],
        table: &str,
        seen: &mut HashSet<*const Macro>,
        out: &mut Vec<&'static Inclusion>,
    ) {
        for entry in entries {
            match entry {
                Entry::Include(inclusion) => {
                    if inclusion.table.table == table
                        && !out.iter().any(|i| std::ptr::eq(*i, inclusion))
                    {
                        out.push(inclusion);
                    }
                    if seen.insert(std::ptr::from_ref(inclusion.table)) {
                        search(inclusion.table.entries, table, seen, out);
                    }
                }
                Entry::Attribute(a) => search(a.items, table, seen, out),
                _ => {}
            }
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for module in iods().iter().flat_map(|iod| iod.modules) {
        search(module.module.entries, table, &mut seen, &mut out);
    }
    out
}

/// The Document Content Macro (PS3.3 Table C.17-5) includes the macro of each value type "if and
/// only if Value Type (0040,A040) is …": the inclusions keep those conditions.
#[test]
fn inclusions_keep_their_conditions_from_the_include_cell() {
    // Covers: REQ-VAL-0001
    let content = included_macro("C.17-5").expect("Table C.17-5 is used");
    let conditions: Vec<(&str, Option<&str>)> = content
        .entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Include(inclusion) => Some((inclusion.table.table, inclusion.condition)),
            _ => None,
        })
        .collect();
    let expected = [
        ("C.18.1-1", "NUM"),
        ("C.18.2-1", "CODE"),
        ("C.18.3-1", "COMPOSITE"),
        ("C.18.4-1", "IMAGE"),
        ("C.18.5-1", "WAVEFORM"),
        ("C.18.6-1", "SCOORD"),
        ("C.18.9-1", "SCOORD3D"),
        ("C.18.7-1", "TCOORD"),
        ("C.18.8-1", "CONTAINER"),
        ("C.18.10-1", "TABLE"),
    ];
    assert_eq!(conditions.len(), expected.len(), "{conditions:?}");
    for ((table, condition), (want_table, value_type)) in conditions.iter().zip(expected) {
        assert_eq!(*table, want_table);
        let want = format!("if and only if Value Type (0040,A040) is {value_type}.");
        assert_eq!(*condition, Some(want.as_str()));
    }

    // The Document Relationship Macro (Table C.17-6) includes itself and C.17-5 in the items of
    // Content Sequence (0040,A730) for a by-value content item only.
    let by_value = "if the Target Content Item is included by-value in the Source Content Item. \
                    The Macro shall not be present if the relationship is by-reference.";
    for table in ["C.17-5", "C.17-6"] {
        let nested: Vec<Option<&str>> = inclusions_of(table)
            .iter()
            .map(|inclusion| inclusion.condition)
            .collect();
        assert!(nested.contains(&Some(by_value)), "{table}: {nested:?}");
        assert!(nested.contains(&None), "{table}: {nested:?}");
    }

    // The Modality LUT Macro in the Softcopy VOI LUT Module's sibling, Table C.11.14-1.
    let modality_lut: Vec<Option<&str>> = inclusions_of("C.11-1b")
        .iter()
        .map(|inclusion| inclusion.condition)
        .collect();
    assert!(
        modality_lut.contains(&Some(
            "if a Modality LUT is to be applied to referenced image(s)."
        )),
        "{modality_lut:?}"
    );
}

/// Every conditional inclusion of the tables, as `(including table, included table)`: the
/// including table is a macro's (`"Table C.17-5"`) or a module's (`"§C.7.6.3"`). Each inclusion
/// row is counted once, however many tables include the one it is in.
fn conditional_inclusions() -> Vec<(String, &'static str)> {
    fn walk(
        owner: &str,
        entries: &'static [Entry],
        seen: &mut HashSet<*const Macro>,
        out: &mut Vec<(String, &'static str)>,
    ) {
        for entry in entries {
            match entry {
                Entry::Include(inclusion) => {
                    if inclusion.condition.is_some() {
                        out.push((owner.to_owned(), inclusion.table.table));
                    }
                    if seen.insert(std::ptr::from_ref(inclusion.table)) {
                        let table = format!("Table {}", inclusion.table.table);
                        walk(&table, inclusion.table.entries, seen, out);
                    }
                }
                Entry::Attribute(attribute) => walk(owner, attribute.items, seen, out),
                _ => {}
            }
        }
    }
    let mut seen = HashSet::new();
    let mut modules = HashSet::new();
    let mut out = Vec::new();
    for row in iods().iter().flat_map(|iod| iod.modules) {
        if modules.insert(std::ptr::from_ref(row.module)) {
            let owner = format!("§{}", row.module.section);
            walk(&owner, row.module.entries, &mut seen, &mut out);
        }
    }
    out.sort();
    out
}

/// The conditional inclusions of PS3.3 2026e are these 16: an invocation note of a later
/// edition taken for a condition, or a condition lost, fails here.
#[test]
fn the_conditional_inclusions_are_the_standards() {
    // Covers: REQ-VAL-0001
    let mut expected: Vec<(String, &str)> = [
        ("§C.7.6.3", "C.7-11c"),
        ("§C.8.28.2", "C.7.6.16-12"),
        ("§C.10.5", "C.10-5c"),
        ("§C.11.14", "C.11-1b"),
        ("Table C.17-5", "C.18.1-1"),
        ("Table C.17-5", "C.18.2-1"),
        ("Table C.17-5", "C.18.3-1"),
        ("Table C.17-5", "C.18.4-1"),
        ("Table C.17-5", "C.18.5-1"),
        ("Table C.17-5", "C.18.6-1"),
        ("Table C.17-5", "C.18.7-1"),
        ("Table C.17-5", "C.18.8-1"),
        ("Table C.17-5", "C.18.9-1"),
        ("Table C.17-5", "C.18.10-1"),
        ("Table C.17-6", "C.17-5"),
        ("Table C.17-6", "C.17-6"),
    ]
    .into_iter()
    .map(|(owner, table)| (owner.to_owned(), table))
    .collect();
    expected.sort();
    assert_eq!(conditional_inclusions(), expected);
}

/// An inclusion whose condition is in the description of its row keeps it as the standard
/// words it, completing paragraphs included.
#[test]
fn inclusions_keep_their_conditions_from_the_description() {
    // Covers: REQ-VAL-0001
    // The Image Pixel Module (PS3.3 Table C.7-11a) includes the Image Pixel Description Macro
    // (Table C.7-11c) under a condition of the transfer.
    let pixel = module_by_section("C.7.6.3").expect("the Image Pixel Module");
    let Some(Entry::Include(description)) = pixel.entries.first() else {
        panic!("the Image Pixel Module starts with an inclusion");
    };
    assert_eq!(description.table.table, "C.7-11c");
    assert_eq!(
        description.condition,
        Some(
            "Required if the IOD is not being transferred in a STOW-RS Request and is not \
             encoded as metadata and compressed bulk pixel data. May be present otherwise."
        )
    );

    // The Graphic Annotation Module (Table C.10-5) includes the Fill Style Sequence Macro
    // (Table C.10-5c) in its graphic objects if they are filled.
    let fill: Vec<Option<&str>> = inclusions_of("C.10-5c")
        .iter()
        .map(|inclusion| inclusion.condition)
        .collect();
    assert!(
        fill.contains(&Some("Required if Graphic Filled (0070,0024) equals Y.")),
        "{fill:?}"
    );

    // "Include if …" (Table C.8.28.2-1).
    let thickness: Vec<Option<&str>> = inclusions_of("C.7.6.16-12")
        .iter()
        .filter_map(|inclusion| inclusion.condition)
        .map(Some)
        .collect();
    assert!(
        thickness.iter().flatten().any(|c| c.starts_with(
            "Include if Ophthalmic Thickness Map Type Code Sequence (0022,1436) contains"
        ) && c.ends_with("May be present otherwise.")),
        "{thickness:?}"
    );
}

/// Flattening carries the condition of the innermost conditional inclusion on each attribute's
/// path.
#[test]
fn flattened_attributes_carry_the_condition_of_their_inclusion() {
    // Covers: REQ-VAL-0001
    let content = module_by_section("C.17.3").expect("the SR Document Content Module");
    let condition = |tag: Tag, depth: usize| {
        content
            .flatten()
            .find(|a| a.attribute.tag == tag && a.depth == depth)
            .unwrap_or_else(|| panic!("{tag} at depth {depth}"))
            .inclusion_condition
    };
    assert_eq!(condition(tags::VALUE_TYPE, 0), None);
    assert_eq!(
        condition(tags::CONCEPT_CODE_SEQUENCE, 0),
        Some("if and only if Value Type (0040,A040) is CODE.")
    );
    // In the items of the Concept Code Sequence, still under the inclusion's condition.
    let flat: Vec<_> = content.flatten().collect();
    let code = flat
        .iter()
        .position(|a| a.attribute.tag == tags::CONCEPT_CODE_SEQUENCE && a.depth == 0)
        .expect("Concept Code Sequence");
    let item = &flat[code + 1];
    assert_eq!(item.depth, 1);
    assert_eq!(
        item.inclusion_condition,
        condition(tags::CONCEPT_CODE_SEQUENCE, 0)
    );
    assert!(
        condition(tags::VALUE_TYPE, 1).is_some_and(|c| c.contains("by-value")),
        "a nested content item's Value Type is under the by-value inclusion"
    );
    assert_eq!(condition(tags::RELATIONSHIP_TYPE, 1), None);
}

/// The text after the `M` or `U` of a module's usage is kept as its note.
#[test]
fn module_usages_keep_their_notes() {
    // Covers: REQ-VAL-0001
    let microscopic = iod_for_sop_class(uids::VL_MICROSCOPIC_IMAGE_STORAGE).expect("an IOD");
    let icc = module_use(microscopic, "C.11.15");
    assert_eq!(icc.module.name, "ICC Profile Module");
    assert_eq!(icc.usage, Usage::UserOption);
    assert_eq!(
        icc.note,
        Some("Shall not be present if the Optical Path Module is present.")
    );
    let ct = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("an IOD");
    assert!(ct.modules.iter().all(|m| m.note.is_none()));
    // A Conditional module's text is its condition, not a note.
    assert!(
        iods()
            .iter()
            .flat_map(|iod| iod.modules)
            .filter(|m| matches!(m.usage, Usage::Conditional(_)))
            .all(|m| m.note.is_none())
    );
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
    // Under Miri every 8th IOD: the walk takes 20 minutes there, and that reaches a third of the modules.
    let every = if cfg!(miri) { 8 } else { 1 };
    for module in iods()
        .iter()
        .step_by(every)
        .flat_map(|iod| iod.modules)
        .map(|m| m.module)
    {
        for flat in module.flatten() {
            for list in flat.attribute.values {
                assert!(!list.terms.is_empty(), "{}: {list:?}", module.name);
                assert!(list.position.is_none_or(|p| p >= 1), "{list:?}");
                assert!(list.applies_to(list.position.map_or(1, usize::from)));
            }
        }
    }
}

#[test]
fn retired_storage_sop_classes_name_their_replacement() {
    // Covers: REQ-VAL-0002
    // PS3.4 Table B.6-1, each with the class of Table B.5-1 of its name.
    let replaced = [
        (
            uids::NUCLEAR_MEDICINE_IMAGE_STORAGE_RETIRED,
            uids::NUCLEAR_MEDICINE_IMAGE_STORAGE,
        ),
        (
            uids::ULTRASOUND_IMAGE_STORAGE_RETIRED,
            uids::ULTRASOUND_IMAGE_STORAGE,
        ),
        (
            uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE_RETIRED,
            uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE,
        ),
    ];
    for (retired, replacement) in replaced {
        assert!(iod_for_sop_class(retired).is_none(), "{retired}");
        assert_eq!(
            replacement_sop_class(retired),
            Some(replacement),
            "{retired}"
        );
        assert!(iod_for_sop_class(replacement).is_some(), "{replacement}");
    }
    // Not in Table B.6-1; in it, but no class of Table B.5-1 has its name; not retired.
    assert_eq!(
        replacement_sop_class(uids::HARDCOPY_COLOR_IMAGE_STORAGE),
        None
    );
    assert_eq!(
        replacement_sop_class(uids::X_RAY_ANGIOGRAPHIC_BI_PLANE_IMAGE_STORAGE),
        None
    );
    assert_eq!(replacement_sop_class(uids::ULTRASOUND_IMAGE_STORAGE), None);
    assert_eq!(replacement_sop_class("1.2.3.4"), None);
    // Every class that has a replacement is a retired SOP Class of PS3.6.
    for entry in uid_entries() {
        if replacement_sop_class(entry.value).is_some() {
            assert!(entry.is_sop_class() && entry.retired, "{}", entry.name);
        }
    }
}
