use std::collections::BTreeMap;

use crate::dictionary::{sop_classes, uids};
use crate::iod::{Iod, iod_for_sop_class, iods};
use crate::object::dicomdir::RecordType;

use super::{BY_IE, IOD_EXCEPTIONS, record_type_for_iod, record_type_for_sop_class};
use crate::fileset::keys::key_table;

/// The IODs with a storage SOP Class that no Directory Record Type references, by their section
/// of PS3.3 Annex A, each with the reason.
const NO_RECORD_TYPE: &[(&str, &str)] = &[
    (
        "A.82.1",
        "CT Performed Procedure Protocol: Table F.4-1 has no record type for a protocol",
    ),
    (
        "A.82.2",
        "CT Defined Procedure Protocol: Table F.4-1 has no record type for a protocol",
    ),
    (
        "A.82.3.1",
        "Protocol Approval: Table F.4-1 has no record type for an approval",
    ),
    (
        "A.82.4",
        "XA Performed Procedure Protocol: Table F.4-1 has no record type for a protocol",
    ),
    (
        "A.82.5",
        "XA Defined Procedure Protocol: Table F.4-1 has no record type for a protocol",
    ),
    (
        "F.3",
        "the Basic Directory IOD: a DICOMDIR is the directory, not a file in it",
    ),
];

/// The record types that PS3.3 Table F.4-1 places nowhere but under a PRIVATE record: neither in
/// the root directory entity nor under a SERIES record. A defect of the table: §F.5.43 defines
/// SURFACE SCAN for instances that have a series like any other.
const PLACED_NOWHERE: &[RecordType] = &[RecordType::SurfaceScan];

/// Every IOD that a storage SOP Class of the dictionary stores, by its section.
fn iods_with_a_sop_class() -> BTreeMap<&'static str, &'static Iod> {
    sop_classes()
        .filter_map(|entry| iod_for_sop_class(entry.value))
        .map(|iod| (iod.section, iod))
        .collect()
}

#[test]
// Not under Miri: it walks the tables of every IOD, which takes long there; the lookups of the
// last test run there.
#[cfg_attr(miri, ignore)]
fn every_iod_with_a_sop_class_has_a_record_type_or_a_reason() {
    // Covers: REQ-PARSE-0015
    let mut unexplained = Vec::new();
    let mut stale = Vec::new();
    for (section, iod) in iods_with_a_sop_class() {
        let listed = NO_RECORD_TYPE.iter().any(|(s, _)| *s == section);
        match (record_type_for_iod(iod), listed) {
            (Some(record_type), true) => stale.push(format!("{section} {record_type}")),
            (None, false) => unexplained.push(format!("{section} {}", iod.name)),
            _ => {}
        }
    }
    assert!(unexplained.is_empty(), "no record type: {unexplained:?}");
    assert!(
        stale.is_empty(),
        "listed without one, but has one: {stale:?}"
    );
    for (section, _) in NO_RECORD_TYPE {
        assert!(
            iods().iter().any(|iod| iod.section == *section),
            "{section} is no IOD"
        );
    }
}

#[test]
// Not under Miri: it walks the tables of every IOD, which takes long there; the lookups of the
// last test run there.
#[cfg_attr(miri, ignore)]
fn each_record_type_has_its_key_table_and_a_place() {
    // Covers: REQ-PARSE-0015
    for (section, iod) in iods_with_a_sop_class() {
        let Some(record_type) = record_type_for_iod(iod) else {
            continue;
        };
        assert!(
            key_table(record_type).is_some(),
            "{section}: no key table for {record_type}"
        );
        let placed =
            record_type.may_be_under(None) || record_type.may_be_under(Some(RecordType::Series));
        assert_eq!(
            placed,
            !PLACED_NOWHERE.contains(&record_type),
            "{section}: {record_type} in the root directory entity or under a SERIES record"
        );
    }
}

#[test]
// Not under Miri: it walks the tables of every IOD, which takes long there; the lookups of the
// last test run there.
#[cfg_attr(miri, ignore)]
fn each_row_of_the_tables_is_used() {
    let iods = iods_with_a_sop_class();
    for (ie, record_type) in BY_IE {
        assert!(
            iods.values()
                .any(|iod| record_type_for_iod(iod) == Some(*record_type)
                    && iod.modules.iter().any(|m| m.ie == *ie)),
            "no IOD gives {record_type} by the {ie} IE"
        );
    }
    for (section, record_type) in IOD_EXCEPTIONS {
        let iod = iods.get(section).expect("an IOD with a SOP Class");
        assert_eq!(record_type_for_iod(iod), Some(*record_type));
    }
}

#[test]
fn the_sections_of_f_5_name_these_types() {
    // Covers: REQ-PARSE-0015
    for (uid, expected) in [
        (uids::CT_IMAGE_STORAGE, RecordType::Image),
        (uids::ENHANCED_RT_IMAGE_STORAGE, RecordType::Image),
        (uids::RT_DOSE_STORAGE, RecordType::RtDose),
        (uids::RT_STRUCTURE_SET_STORAGE, RecordType::RtStructureSet),
        (uids::RT_PLAN_STORAGE, RecordType::RtPlan),
        (uids::RT_ION_PLAN_STORAGE, RecordType::RtPlan),
        (
            uids::RT_BEAMS_DELIVERY_INSTRUCTION_STORAGE,
            RecordType::Plan,
        ),
        (
            uids::RT_ION_BEAMS_TREATMENT_RECORD_STORAGE,
            RecordType::RtTreatRecord,
        ),
        (
            uids::GRAYSCALE_SOFTCOPY_PRESENTATION_STATE_STORAGE,
            RecordType::Presentation,
        ),
        (
            uids::BASIC_STRUCTURED_DISPLAY_STORAGE,
            RecordType::Presentation,
        ),
        (uids::TWELVE_LEAD_ECG_WAVEFORM_STORAGE, RecordType::Waveform),
        (uids::COMPREHENSIVE_SR_STORAGE, RecordType::SrDocument),
        (
            uids::KEY_OBJECT_SELECTION_DOCUMENT_STORAGE,
            RecordType::KeyObjectDoc,
        ),
        (uids::MR_SPECTROSCOPY_STORAGE, RecordType::Spectroscopy),
        (uids::RAW_DATA_STORAGE, RecordType::RawData),
        (uids::SPATIAL_REGISTRATION_STORAGE, RecordType::Registration),
        (uids::SPATIAL_FIDUCIALS_STORAGE, RecordType::Fiducial),
        (uids::HANGING_PROTOCOL_STORAGE, RecordType::HangingProtocol),
        (uids::ENCAPSULATED_PDF_STORAGE, RecordType::EncapDoc),
        (uids::REAL_WORLD_VALUE_MAPPING_STORAGE, RecordType::ValueMap),
        (
            uids::STEREOMETRIC_RELATIONSHIP_STORAGE,
            RecordType::Stereometric,
        ),
        (uids::COLOR_PALETTE_STORAGE, RecordType::Palette),
        (uids::GENERIC_IMPLANT_TEMPLATE_STORAGE, RecordType::Implant),
        (
            uids::IMPLANT_ASSEMBLY_TEMPLATE_STORAGE,
            RecordType::ImplantAssy,
        ),
        (
            uids::IMPLANT_TEMPLATE_GROUP_STORAGE,
            RecordType::ImplantGroup,
        ),
        (
            uids::LENSOMETRY_MEASUREMENTS_STORAGE,
            RecordType::Measurement,
        ),
        (uids::SURFACE_SEGMENTATION_STORAGE, RecordType::Surface),
        (uids::SURFACE_SCAN_MESH_STORAGE, RecordType::SurfaceScan),
        (uids::TRACTOGRAPHY_RESULTS_STORAGE, RecordType::Tract),
        (
            uids::CONTENT_ASSESSMENT_RESULTS_STORAGE,
            RecordType::Assessment,
        ),
        (uids::RT_PHYSICIAN_INTENT_STORAGE, RecordType::Radiotherapy),
        // Modality PLAN, but not of the Plan IE (§F.5.40): RADIOTHERAPY.
        (
            uids::RT_TREATMENT_PREPARATION_STORAGE,
            RecordType::Radiotherapy,
        ),
        (
            uids::RT_RADIATION_RECORD_SET_STORAGE,
            RecordType::Radiotherapy,
        ),
        (
            uids::MICROSCOPY_BULK_SIMPLE_ANNOTATIONS_STORAGE,
            RecordType::Annotation,
        ),
        (uids::INVENTORY_STORAGE, RecordType::Inventory),
        (
            uids::WAVEFORM_PRESENTATION_STATE_STORAGE,
            RecordType::WfPresentation,
        ),
    ] {
        assert_eq!(record_type_for_sop_class(uid), Some(expected), "{uid}");
    }
    // Retired: no IOD in the edition, so no type (ADR 0003).
    assert_eq!(
        record_type_for_sop_class(uids::ULTRASOUND_IMAGE_STORAGE_RETIRED),
        None
    );
    assert_eq!(record_type_for_sop_class("1.2.3.4"), None);
}
