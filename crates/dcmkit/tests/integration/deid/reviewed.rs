//! The review of ADR 0011: every attribute of the dictionary that could hold something
//! identifying is in PS3.15 Table E.1-1, in the library's own table beside it, or in the list here
//! of those reviewed and kept, with the reason (REQ-DEID-0002).

use std::collections::{BTreeMap, BTreeSet};

use dcmkit::core::{Tag, Vr};
use dcmkit::deid::{Target, additional_rule_for, additional_rules, rule_for};
use dcmkit::dictionary::{self, tags};

/// The attributes that neither table lists and that are kept, by the reason: what the attribute
/// is, by its definition in PS3.3, or by its name where no part defines it. Those of the groups
/// 0000, 0002 and 0004 are not kept, but no table has to say so.
const KEPT: &[(&str, &[Tag])] = &[
    (
        "of the command group 0000, removed whole at every depth (PS3.5 §7.1)",
        &[
            tags::AFFECTED_SOP_CLASS_UID,
            tags::REQUESTED_SOP_CLASS_UID,
            tags::COMMAND_RECOGNITION_CODE,
            tags::INITIATOR,
            tags::RECEIVER,
            tags::FIND_LOCATION,
            tags::MOVE_DESTINATION,
            tags::ERROR_COMMENT,
            tags::MOVE_ORIGINATOR_APPLICATION_ENTITY_TITLE,
            tags::DIALOG_RECEIVER,
            tags::TERMINAL_TYPE,
            tags::MESSAGE_SET_ID,
            tags::END_MESSAGE_ID,
            tags::DISPLAY_FORMAT,
            tags::PAGE_POSITION_ID,
        ],
    ),
    (
        "of the File Meta Information, group 0002: de-identified on its own in a file, removed whole from a data set (PS3.10 §7.1)",
        &[
            tags::FILE_META_INFORMATION_VERSION,
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            tags::TRANSFER_SYNTAX_UID,
            tags::IMPLEMENTATION_CLASS_UID,
            tags::IMPLEMENTATION_VERSION_NAME,
            tags::SOURCE_APPLICATION_ENTITY_TITLE,
            tags::SENDING_APPLICATION_ENTITY_TITLE,
            tags::RECEIVING_APPLICATION_ENTITY_TITLE,
            tags::SOURCE_PRESENTATION_ADDRESS,
            tags::SENDING_PRESENTATION_ADDRESS,
            tags::RECEIVING_PRESENTATION_ADDRESS,
            tags::RTV_META_INFORMATION_VERSION,
            tags::RTV_COMMUNICATION_SOP_CLASS_UID,
            tags::RTV_COMMUNICATION_SOP_INSTANCE_UID,
            tags::RTV_SOURCE_IDENTIFIER,
            tags::RTV_FLOW_IDENTIFIER,
            tags::PRIVATE_INFORMATION_CREATOR_UID,
            tags::PRIVATE_INFORMATION,
        ],
    ),
    (
        "of a DICOMDIR, group 0004, removed whole at every depth (PS3.15 §E.1.1)",
        &[
            tags::PRIVATE_RECORD_UID,
            tags::REFERENCED_SOP_CLASS_UID_IN_FILE,
            tags::REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE,
            tags::REFERENCED_RELATED_GENERAL_SOP_CLASS_UID_IN_FILE,
        ],
    ),
    (
        "the UID of a SOP Class or a transfer syntax",
        &[
            tags::SOP_CLASS_UID,
            tags::RELATED_GENERAL_SOP_CLASS_UID,
            tags::ORIGINAL_SPECIALIZED_SOP_CLASS_UID,
            tags::SOP_CLASSES_IN_STUDY,
            tags::STORED_INSTANCE_TRANSFER_SYNTAX_UID,
            tags::REFERENCED_SOP_CLASS_UID,
            tags::SOP_CLASSES_SUPPORTED,
            tags::AVAILABLE_TRANSFER_SYNTAX_UID,
            tags::FLOW_TRANSFER_SYNTAX_UID,
            tags::MAC_CALCULATION_TRANSFER_SYNTAX_UID,
            tags::ENCRYPTED_CONTENT_TRANSFER_SYNTAX_UID,
            tags::PERTINENT_SOP_CLASSES_IN_STUDY,
            tags::PERTINENT_SOP_CLASSES_IN_SERIES,
        ],
    ),
    (
        "a code, or what defines codes: a code says nothing identifying, a private one included (PS3.15 §E.1.1)",
        &[
            tags::CODE_VALUE,
            tags::EXTENDED_CODE_VALUE,
            tags::CODING_SCHEME_DESIGNATOR,
            tags::CODING_SCHEME_VERSION,
            tags::CODE_MEANING,
            tags::EXTENDED_CODE_MEANING,
            tags::CODING_SCHEME_UID,
            tags::CODING_SCHEME_URL,
            tags::CODING_SCHEME_REGISTRY,
            tags::CODING_SCHEME_EXTERNAL_ID,
            tags::CODING_SCHEME_NAME,
            tags::CONTEXT_UID,
            tags::MAPPING_RESOURCE_UID,
            tags::LONG_CODE_VALUE,
            tags::URN_CODE_VALUE,
            tags::MAPPING_RESOURCE_NAME,
            tags::ACQUISITION_DEVICE_PROCESSING_CODE,
            tags::TREATMENT_TERMINATION_CODE,
        ],
    ),
    (
        "tells how the identity was removed, at any depth, and is to stay when it is removed again (PS3.15 §E.1.1)",
        &[tags::DEIDENTIFICATION_METHOD],
    ),
    (
        "pixel data, waveforms and sample values: the options that clean pixel data are another matter (PS3.15 §E.3.1)",
        &[
            tags::COORDINATE_SYSTEM_AXIS_VALUES,
            tags::DARK_CURRENT_COUNTS,
            tags::AIR_COUNTS,
            tags::BAD_PIXEL_IMAGE,
            tags::BYTE_NUMERIC_VALUE,
            tags::THREAT_ROI_BITMAP,
            tags::DETECTOR_CALIBRATION_DATA,
            tags::CHANNEL_MINIMUM_VALUE,
            tags::CHANNEL_MAXIMUM_VALUE,
            tags::WAVEFORM_PADDING_VALUE,
            tags::WAVEFORM_DATA,
            tags::VARIABLE_PIXEL_DATA,
            tags::PIXEL_DATA,
        ],
    ),
    (
        "holds the originals encrypted, for whoever has the key (PS3.15 §E.1.1)",
        &[tags::ENCRYPTED_CONTENT],
    ),
    (
        "the maker, model or version of a kind of equipment, material, software or product",
        &[
            tags::MANUFACTURER,
            tags::MANUFACTURER_RELATED_MODEL_GROUP,
            tags::MANUFACTURER_MODEL_NAME,
            tags::COMPONENT_MANUFACTURING_PROCEDURE,
            tags::COMPONENT_MANUFACTURER,
            tags::MATERIAL_GRADE,
            tags::MATERIAL_PROPERTIES_DESCRIPTION,
            tags::FILTER_MATERIAL_USED_IN_GAIN_CALIBRATION,
            tags::IMAGE_QUALITY_INDICATOR_TYPE,
            tags::IMAGE_QUALITY_INDICATOR_MATERIAL,
            tags::IMAGE_QUALITY_INDICATOR_SIZE,
            tags::WEDGE_MODEL_NUMBER,
            tags::WEDGE_MATERIAL,
            tags::WEDGE_NAME,
            tags::WEDGE_MANUFACTURER_NAME,
            tags::LENS_FILTER_MANUFACTURER,
            tags::LASER_MANUFACTURER,
            tags::LASER_MODEL_NUMBER,
            tags::LASER_TYPE_DESCRIPTION,
            tags::GAS_USED_FOR_HEATING_COOLING_PART,
            tags::PROBE_MANUFACTURER,
            tags::PROBE_MODEL_NUMBER,
            tags::OPTICAL_COATING_TYPE,
            tags::EXIF_VERSION,
            tags::INTEROPERABILITY_VERSION,
            tags::SECONDARY_CAPTURE_DEVICE_MANUFACTURER,
            tags::HARDCOPY_DEVICE_MANUFACTURER,
            tags::SECONDARY_CAPTURE_DEVICE_MANUFACTURER_MODEL_NAME,
            tags::SECONDARY_CAPTURE_DEVICE_SOFTWARE_VERSIONS,
            tags::HARDCOPY_DEVICE_SOFTWARE_VERSION,
            tags::HARDCOPY_DEVICE_MANUFACTURER_MODEL_NAME,
            tags::SOFTWARE_VERSIONS,
            tags::FILTER_TYPE,
            tags::TYPE_OF_FILTERS,
            tags::COLLIMATOR_GRID_NAME,
            tags::PADDLE_DESCRIPTION,
            tags::RECEIVE_COIL_NAME,
            tags::TRANSMIT_COIL_NAME,
            tags::PLATE_TYPE,
            tags::PHOSPHOR_TYPE,
            tags::TRANSDUCER_DATA,
            tags::DETECTOR_MANUFACTURER_NAME,
            tags::DETECTOR_MANUFACTURER_MODEL_NAME,
            tags::GRID_ABSORBING_MATERIAL,
            tags::GRID_SPACING_MATERIAL,
            tags::RECEIVE_COIL_MANUFACTURER_NAME,
            tags::MULTI_COIL_CONFIGURATION,
            tags::MULTI_COIL_ELEMENT_NAME,
            tags::TRANSMIT_COIL_MANUFACTURER_NAME,
            tags::APPLICATION_NAME,
            tags::APPLICATION_VERSION,
            tags::APPLICATION_MANUFACTURER,
            tags::MODIFYING_DEVICE_MANUFACTURER,
            tags::IOL_MANUFACTURER,
            tags::IMPLANT_NAME,
            tags::IMPLANT_PART_NUMBER,
            tags::PRODUCT_NAME,
            tags::PRODUCT_DESCRIPTION,
            tags::MATERIAL_ID,
            tags::SOURCE_MODEL_ID,
            tags::SOURCE_ISOTOPE_NAME,
            tags::APPLICATION_SETUP_MANUFACTURER,
            tags::TEMPLATE_TYPE,
            tags::SOURCE_APPLICATOR_MANUFACTURER,
            tags::MANUFACTURER_MODEL_VERSION,
            tags::DEVICE_ALTERNATE_IDENTIFIER_FORMAT,
        ],
    ),
    (
        "a drug or radionuclide by its name, or how it was given",
        &[
            tags::RADIONUCLIDE,
            tags::RADIOPHARMACEUTICAL,
            tags::INTERVENTION_DRUG_NAME,
            tags::IMAGED_NUCLEUS,
            tags::CONTRAST_BOLUS_ROUTE,
            tags::RADIOPHARMACEUTICAL_ROUTE,
        ],
    ),
    (
        "the species, breed or strain of an animal, a kind and not the individual",
        &[
            tags::STRAIN_DESCRIPTION,
            tags::STRAIN_NOMENCLATURE,
            tags::STRAIN_STOCK_NUMBER,
            tags::GENETIC_MODIFICATIONS_DESCRIPTION,
            tags::GENETIC_MODIFICATIONS_NOMENCLATURE,
            tags::PATIENT_SPECIES_DESCRIPTION,
            tags::PATIENT_BREED_DESCRIPTION,
        ],
    ),
    (
        "a technique, an algorithm, or a setting of the equipment",
        &[
            tags::RECOGNITION_CODE,
            tags::ICC_PROFILE,
            tags::DATA_SET_SUBTYPE,
            tags::STAGE_NAME,
            tags::VIEW_NAME,
            tags::EVENT_TIMER_NAMES,
            tags::COORDINATE_SYSTEM_AXIS_DESCRIPTION,
            tags::TRANSFORM_DESCRIPTION,
            tags::LINEARITY_CORRECTION_TECHNIQUE,
            tags::BEAM_HARDENING_CORRECTION_TECHNIQUE,
            tags::COUPLING_TECHNIQUE,
            tags::COUPLING_MEDIUM,
            tags::DELAY_LAW_IDENTIFIER,
            tags::PROCEDURE_VERSION,
            tags::WAVE_DIMENSION_DESCRIPTION,
            tags::DATA_STREAMING_PROTOCOL,
            tags::COIL_CONFIGURATION_ID,
            tags::FLASH_SYNCHRONIZATION_PROTOCOL,
            tags::BATTERY_LEVEL,
            tags::OECF_COLUMN_NAMES,
            tags::SPATIAL_FREQUENCY_RESPONSE_COLUMN_NAMES,
            tags::SPECTRAL_SENSITIVITY,
            tags::SEQUENCE_NAME,
            tags::VIDEO_IMAGE_FORMAT_ACQUIRED,
            tags::DIGITAL_IMAGE_FORMAT_ACQUIRED,
            tags::CARDIAC_FRAMING_TYPE,
            tags::PVC_REJECTION,
            tags::ACQUISITION_MODE,
            tags::DOSE_MODE_NAME,
            tags::CONVOLUTION_KERNEL,
            tags::OUTPUT_POWER,
            tags::PROCESSING_FUNCTION,
            tags::POSTPROCESSING_FUNCTION,
            tags::DETECTOR_MODE,
            tags::EXPOSURE_CONTROL_MODE_DESCRIPTION,
            tags::PULSE_SEQUENCE_NAME,
            tags::METABOLITE_MAP_DESCRIPTION,
            tags::APPLICABLE_SAFETY_STANDARD_DESCRIPTION,
            tags::ASL_TECHNIQUE_DESCRIPTION,
            tags::ASL_CRUSHER_DESCRIPTION,
            tags::ASL_BOLUS_CUTOFF_TECHNIQUE,
            tags::IMAGE_FILTER,
            tags::FIELD_OF_VIEW_DESCRIPTION,
            tags::ALGORITHM_DESCRIPTION,
            tags::IMAGE_FILTER_DESCRIPTION,
            tags::IOL_FORMULA_DETAIL,
            tags::LENS_CONSTANT_DESCRIPTION,
            tags::MANIPULATED_IMAGE,
            tags::COMPRESSION_RECOGNITION_CODE,
            tags::COMPRESSION_ORIGINATOR,
            tags::COMPRESSION_LABEL,
            tags::COMPRESSION_DESCRIPTION,
            tags::ROWS_FOR_NTH_ORDER_COEFFICIENTS,
            tags::COLUMNS_FOR_NTH_ORDER_COEFFICIENTS,
            tags::COEFFICIENT_CODING,
            tags::COEFFICIENT_CODING_POINTERS,
            tags::DCT_LABEL,
            tags::ALGORITHM_DESCRIPTION_TRIAL,
            tags::OPTICAL_PATH_DESCRIPTION,
            tags::ENERGY_WINDOW_NAME,
            tags::ATTENUATION_CORRECTION_METHOD,
            tags::RECONSTRUCTION_METHOD,
            tags::DETECTOR_LINES_OF_RESPONSE_USED,
            tags::SCATTER_CORRECTION_METHOD,
            tags::SEGMENT_ALGORITHM_NAME,
            tags::SURFACE_PROCESSING_DESCRIPTION,
            tags::ALGORITHM_VERSION,
            tags::ALGORITHM_PARAMETERS,
            tags::ALGORITHM_NAME,
            tags::IMAGING_DEVICE_SPECIFIC_ACQUISITION_PARAMETERS,
            tags::BEAM_CURRENT_MODULATION_ID,
            tags::RANGE_SHIFTER_SETTING,
            tags::LATERAL_SPREADING_DEVICE_SETTING,
            tags::SCAN_SPOT_TUNE_ID,
            tags::FLUENCE_MODE_ID,
            tags::EFFECTIVE_DOSE_CALCULATION_METHOD_DESCRIPTION,
            tags::THREAT_DETECTION_ALGORITHM_AND_VERSION,
            tags::OVERLAY_COMPRESSION_ORIGINATOR,
            tags::OVERLAY_COMPRESSION_LABEL,
        ],
    ),
    (
        "says what the values beside it mean or how they were measured",
        &[
            tags::PROPERTY_LABEL,
            tags::IMAGE_GEOMETRY_TYPE,
            tags::DIMENSION_DESCRIPTION_LABEL,
            tags::OPHTHALMIC_AXIAL_LENGTH_DATA_SOURCE_DESCRIPTION,
            tags::OPHTHALMIC_AXIAL_LENGTH_QUALITY_METRIC_TYPE_DESCRIPTION,
            tags::PIXEL_VALUE_MAPPING_EXPLANATION,
            tags::OPHTHALMIC_IMAGE_TYPE_DESCRIPTION,
            tags::RESCALE_TYPE,
            tags::WINDOW_CENTER_WIDTH_EXPLANATION,
            tags::LUT_EXPLANATION,
            tags::MODALITY_LUT_TYPE,
            tags::MASK_OPERATION_EXPLANATION,
            tags::LUMINANCE_RESPONSE_DESCRIPTION,
            tags::LUT_LABEL,
            tags::MEASUREMENT_PRECISION_DESCRIPTION_TRIAL,
            tags::SEQUENCING_INDICATOR_TRIAL,
            tags::OPTOTYPE_DETAILED_DEFINITION,
            tags::HISTOGRAM_EXPLANATION,
            tags::TICK_LABEL,
            tags::WEIGHTING_LOOKUP_TABLE_DATA,
            tags::RGBA_TRANSFER_FUNCTION_DESCRIPTION,
            tags::TREATMENT_TOLERANCE_VIOLATION_IDENTIFICATION,
            tags::OVERLAY_SUBTYPE,
        ],
    ),
    (
        "a position or place on the body, the equipment or the imaged object",
        &[
            tags::ANATOMIC_PERSPECTIVE_DESCRIPTION_TRIAL,
            tags::ANATOMIC_LOCATION_OF_EXAMINING_INSTRUMENT_DESCRIPTION_TRIAL,
            tags::COMPONENT_REFERENCE_SYSTEM,
            tags::REFERENCE_LOCATION_LABEL,
            tags::REFERENCE_LOCATION_DESCRIPTION,
            tags::REFERENCE,
            tags::TARGET_POSITION_REFERENCE_INDICATOR,
            tags::POSITION_REFERENCE_INDICATOR,
            tags::FIXATION_DEVICE_POSITION,
            tags::SHIELDING_DEVICE_POSITION,
        ],
    ),
    (
        "a preset: a protocol, template, hanging protocol or printer configuration made for any patient",
        &[
            tags::POTENTIAL_REASONS_FOR_PROCEDURE,
            tags::POTENTIAL_DIAGNOSTIC_TASKS,
            tags::PROTOCOL_PLANNING_INFORMATION,
            tags::PROTOCOL_DESIGN_RATIONALE,
            tags::INSTRUCTION_TEXT,
            tags::INSTRUCTION_DESCRIPTION,
            tags::PROTOCOL_ELEMENT_NAME,
            tags::PROTOCOL_ELEMENT_CHARACTERISTICS_SUMMARY,
            tags::PROTOCOL_ELEMENT_PURPOSE,
            tags::CONFIGURATION_NAME,
            tags::CONFIGURATION_DESCRIPTION,
            tags::IMPLANT_SIZE,
            tags::IMPLANT_TEMPLATE_VERSION,
            tags::INFORMATION_SUMMARY,
            tags::HPGL_DOCUMENT_LABEL,
            tags::HPGL_DOCUMENT,
            tags::HPGL_PEN_LABEL,
            tags::HPGL_PEN_DESCRIPTION,
            tags::SURFACE_MODEL_LABEL,
            tags::MATING_FEATURE_SET_LABEL,
            tags::PLANNING_LANDMARK_DESCRIPTION,
            tags::HANGING_PROTOCOL_NAME,
            tags::HANGING_PROTOCOL_DESCRIPTION,
            tags::IMAGE_SET_LABEL,
            tags::DISPLAY_SET_LABEL,
            tags::DISPLAY_SET_PRESENTATION_GROUP_DESCRIPTION,
            tags::IMPLANT_ASSEMBLY_TEMPLATE_NAME,
            tags::IMPLANT_ASSEMBLY_TEMPLATE_VERSION,
            tags::SURGICAL_TECHNIQUE,
            tags::IMPLANT_TEMPLATE_GROUP_NAME,
            tags::IMPLANT_TEMPLATE_GROUP_DESCRIPTION,
            tags::IMPLANT_TEMPLATE_GROUP_VERSION,
            tags::IMPLANT_TEMPLATE_GROUP_VARIATION_DIMENSION_NAME,
            tags::SPECIFICATION_SELECTION_GUIDANCE,
            tags::CONSTRAINT_VIOLATION_CONDITION,
            tags::CONFIGURATION_INFORMATION,
            tags::CONFIGURATION_INFORMATION_DESCRIPTION,
            tags::POSITION_ACQUISITION_TEMPLATE_ID,
            tags::SEGMENTATION_CREATION_TEMPLATE_LABEL,
            tags::SEGMENTATION_TEMPLATE_UID,
        ],
    ),
    (
        "names, defines or belongs to an attribute, not to the patient",
        &[
            tags::PRIVATE_CREATOR_REFERENCE,
            tags::PRIVATE_DATA_ELEMENT_NAME,
            tags::PRIVATE_DATA_ELEMENT_KEYWORD,
            tags::PRIVATE_DATA_ELEMENT_DESCRIPTION,
            tags::PRIVATE_DATA_ELEMENT_ENCODING,
            tags::DATA_ELEMENT_NAME,
            tags::DATA_ELEMENT_DESCRIPTION,
            tags::DIMENSION_INDEX_PRIVATE_CREATOR,
            tags::FUNCTIONAL_GROUP_PRIVATE_CREATOR,
            tags::SELECTOR_SEQUENCE_POINTER_PRIVATE_CREATOR,
            tags::SELECTOR_ATTRIBUTE_PRIVATE_CREATOR,
            tags::ATTRIBUTE_OCCURRENCE_PRIVATE_CREATOR,
            tags::SELECTOR_ATTRIBUTE_NAME,
            tags::SELECTOR_ATTRIBUTE_KEYWORD,
        ],
    ),
    (
        "ties parts of the instance to each other",
        &[
            tags::STACK_ID,
            tags::OPTICAL_PATH_IDENTIFIER,
            tags::REFERENCED_OPTICAL_PATH_IDENTIFIER,
            tags::FIDUCIAL_IDENTIFIER,
            tags::TEXTURE_LABEL,
            tags::AFTERLOADER_CHANNEL_ID,
            tags::CONCEPTUAL_VOLUME_COMBINATION_EXPRESSION,
        ],
    ),
    (
        "the UID of an instance, the exception: a preset, and mostly one of the well-known palettes the standard registers (PS3.6)",
        &[tags::REFERENCED_COLOR_PALETTE_INSTANCE_UID],
    ),
    (
        "a published algorithm, data set or text: a name in it is the publisher's",
        &[
            tags::ALGORITHM_SOURCE,
            tags::DATA_SET_NAME,
            tags::DATA_SET_VERSION,
            tags::DATA_SET_SOURCE,
            tags::DATA_SET_DESCRIPTION,
            tags::BIBLIOGRAPHIC_CITATION_TRIAL,
        ],
    ),
    (
        "a format, a font, or a term from a short list",
        &[
            tags::CAD_FILE_FORMAT,
            tags::MATERIAL_PROPERTIES_FILE_FORMAT_RETIRED,
            tags::ORIGINAL_IMAGE_IDENTIFICATION_NOMENCLATURE,
            tags::ROUTE_OF_ADMISSIONS,
            tags::REQUESTED_PROCEDURE_PRIORITY,
            tags::REPORTING_PRIORITY,
            tags::MIME_TYPE_OF_ENCAPSULATED_DOCUMENT,
            tags::LIST_OF_MIME_TYPES,
            tags::FONT_NAME,
            tags::CSS_FONT_NAME,
            tags::FILL_PATTERN,
            tags::PROCEDURE_STEP_RELATIONSHIP_TYPE,
            tags::DELETION_LOCK,
            tags::IMAGE_DISPLAY_FORMAT,
            tags::REQUESTED_MEDIA_APPLICATION_PROFILE,
            tags::FRACTION_PATTERN,
            tags::INTENDED_START_DAY_OF_WEEK,
            tags::THREAT_CATEGORY_DESCRIPTION,
            tags::ITINERARY_ID_TYPE,
            tags::OOI_TYPE_DESCRIPTOR,
        ],
    ),
];

/// The VRs whose values could identify: names, texts, dates, times, UIDs, links, AE titles and
/// opaque bytes. A code string or a number is taken not to (PS3.15 §E.1.1).
const REVIEWED: [Vr; 15] = [
    Vr::Ae,
    Vr::Da,
    Vr::Dt,
    Vr::Lo,
    Vr::Lt,
    Vr::Ob,
    Vr::Pn,
    Vr::Sh,
    Vr::St,
    Vr::Tm,
    Vr::Uc,
    Vr::Ui,
    Vr::Un,
    Vr::Ur,
    Vr::Ut,
];

/// The attributes of the dictionary to review, by tag with their names, those of a repeating group
/// by its lowest tag.
fn to_review() -> BTreeMap<Tag, &'static str> {
    dictionary::entries()
        .iter()
        .chain(dictionary::repeating_entries())
        .filter(|entry| entry.vrs.iter().any(|vr| REVIEWED.contains(vr)))
        .map(|entry| (entry.tag, entry.name))
        .collect()
}

/// `tag` with its name.
fn named(tag: Tag) -> String {
    let name = dictionary::get(tag).map_or("not in the dictionary", |entry| entry.name);
    format!("{tag} {name}")
}

// Covers: REQ-DEID-0002
#[test]
fn every_attribute_is_in_one_of_the_tables_or_reviewed_and_kept() {
    let kept: Vec<Tag> = KEPT.iter().flat_map(|(_, tags)| *tags).copied().collect();
    let mut problems = Vec::new();
    for (&tag, name) in &to_review() {
        let places = usize::from(rule_for(tag).is_some())
            + usize::from(additional_rule_for(tag).is_some())
            + kept.iter().filter(|&&kept| kept == tag).count();
        if places == 0 {
            problems.push(format!(
                "{tag} {name} is not reviewed: read its definition in PS3.3 and, by the criteria \
                 of ADR 0011, give it a row in src/deid/additional.rs or add it to KEPT here \
                 with the reason"
            ));
        } else if places > 1 {
            problems.push(format!(
                "{tag} {name} is in more than one of Table E.1-1, src/deid/additional.rs and \
                 KEPT, or twice in KEPT: leave it in one, Table E.1-1 before the others"
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

// Covers: REQ-DEID-0002
#[test]
fn the_review_has_no_stale_entry() {
    let to_review = to_review();
    let rows = additional_rules()
        .iter()
        .filter_map(|row| match row.target {
            Target::Tag(tag) | Target::Masked { tag, .. } => Some(tag),
            _ => None,
        });
    let kept = KEPT.iter().flat_map(|(_, tags)| *tags).copied();
    let stale: Vec<String> = rows
        .chain(kept)
        .filter(|tag| !to_review.contains_key(tag))
        .map(named)
        .collect();
    assert!(
        stale.is_empty(),
        "no attribute to review, by the dictionary; remove from src/deid/additional.rs or KEPT: \
         {stale:?}"
    );
    let reasons: BTreeSet<_> = KEPT.iter().map(|(reason, _)| reason).collect();
    assert_eq!(reasons.len(), KEPT.len(), "one entry per reason");
}
