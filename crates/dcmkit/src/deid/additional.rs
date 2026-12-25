//! The library's own table beside PS3.15 Table E.1-1: attributes the standard's table does not
//! list, and that can identify the patient or lead back to an original instance (REQ-DEID-0002,
//! ADR 0011). PS3.15 §E.1.1: the listed attributes "may not be sufficient to guarantee
//! confidentiality of patient identity", and it is the de-identifier's responsibility to remove
//! what else identifies.
//!
//! An attribute has a row if by its definition it
//! - names or describes a person, an organization, a place, or an individual device or system or
//!   its network address;
//! - is the UID of an instance, or of anything else created for the patient;
//! - is a date or time of the patient or the examination;
//! - is a text a user writes about the patient, the examination or this instance: a label, a
//!   description, a comment.
//!
//! It has none if it tells a kind of equipment, a technique, an algorithm or a preset, or is a
//! code, one of the standard's own terms, or a class UID (PS3.15 §E.1.1). Every attribute of the
//! dictionary whose VR could hold more than that, and that neither table lists, is in the list
//! `tests/integration/deid/reviewed.rs` with the reason it is kept; the test there fails for one
//! that is in none of the three.
//!
//! The counterpart of a row is the attribute of Table E.1-1 closest to it in meaning whose action
//! leaves a value where an IOD requires one, and whose options suit the attribute: a device goes
//! with Retain Device Identity, a text with Clean Descriptors, a UID with Retain UIDs.

use crate::core::Tag;
use crate::dictionary::tags;

use crate::deid::rule::option_action;
use crate::deid::{Action, Options, Rule, Target, generated};

/// One row of the library's own table beside PS3.15 Table E.1-1: an attribute the standard's table
/// does not list, and the row of the standard's table it is treated as
/// ([`additional_rules`](crate::deid::additional_rules)).
///
/// The library makes up no action: the Basic Profile's and every option's are the counterpart's.
///
/// The row of Text Value (0040,A160) has one exception. It is for the Content Items outside the
/// content trees of the Clean Structured Content Option, such as those of a Protocol Context
/// Sequence (0040,0440). Where that option goes through a TEXT Content Item, PS3.15 Table E.3.4-1
/// decides on the text ([`Deidentifier`](crate::deid::Deidentifier)), and inside a sequence that is
/// `D` the text gets a dummy under every other option too.
///
/// # Examples
/// ```
/// use dcmkit::deid::{Action, Options, ProfileOption, additional_rule_for};
/// use dcmkit::dictionary::tags;
///
/// let rule = additional_rule_for(tags::SEGMENT_LABEL).expect("in the library's table");
/// assert_eq!(rule.name, "Segment Label");
/// assert_eq!(rule.counterpart.name, "Annotation Group Label");
/// assert_eq!(rule.action(Options::NONE), Action::Dummy);
/// assert_eq!(rule.action(ProfileOption::CleanDescriptors.into()), Action::Clean);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AdditionalRule {
    /// The name of the attribute, as the dictionary has it, e.g. `"Segment Label"`.
    pub name: &'static str,
    /// The attributes the rule applies to: one tag, or a repeating group, which matches as wide as
    /// one of Table E.1-1 does ([`Target::Masked`]).
    pub target: Target,
    /// The row of PS3.15 Table E.1-1 the attribute is treated as.
    pub counterpart: &'static Rule,
}

impl AdditionalRule {
    /// The action for the selected `options`: the counterpart's ([`Rule::action`]).
    ///
    /// Which alternative of a combined code such as `X/D` applies depends on the type of the
    /// attribute itself in the IOD, not on the counterpart's.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::deid::{Action, Options, ProfileOption, additional_rule_for};
    /// use dcmkit::dictionary::tags;
    ///
    /// let rule = additional_rule_for(tags::TARGET_FRAME_OF_REFERENCE_UID).expect("a UID");
    /// assert_eq!(rule.action(Options::NONE), Action::Uid);
    /// assert_eq!(rule.action(ProfileOption::RetainUids.into()), Action::Keep);
    /// ```
    #[must_use]
    pub fn action(&self, options: Options) -> Action {
        option_action(self.counterpart.basic, self.counterpart.options, options)
    }
}

/// The row of the library's table for `tag`: the row of that tag, or else the row of a repeating
/// group the tag is in.
pub(in crate::deid) fn find(tag: Tag) -> Option<&'static AdditionalRule> {
    if let Ok(index) = ADDITIONAL_RULES.binary_search_by_key(&Some(tag), AdditionalRule::first_tag)
    {
        return ADDITIONAL_RULES.get(index);
    }
    // The rows of the repeating groups are the last.
    ADDITIONAL_RULES
        .iter()
        .rev()
        .take_while(|row| matches!(row.target, Target::Masked { .. }))
        .find(|row| row.target.matches(tag))
}

impl AdditionalRule {
    /// The tag the rows are sorted by: that of the target, the placeholder digits zero.
    const fn first_tag(&self) -> Option<Tag> {
        match self.target {
            Target::Tag(tag) | Target::Masked { tag, .. } => Some(tag),
            Target::Private => None,
        }
    }
}

/// The row of an attribute, treated as the attribute `counterpart` of Table E.1-1.
const fn row(tag: Tag, name: &'static str, counterpart: Tag) -> AdditionalRule {
    AdditionalRule {
        name,
        target: Target::Tag(tag),
        counterpart: listed(counterpart),
    }
}

/// The row of an attribute of the overlay groups 60xx, treated as Overlay Comments (60xx,4000).
const fn overlay(tag: Tag, name: &'static str) -> AdditionalRule {
    AdditionalRule {
        name,
        target: Target::Masked {
            tag,
            mask: 0xFF00_FFFF,
        },
        counterpart: listed(tags::OVERLAY_COMMENTS),
    }
}

/// The row of Table E.1-1 whose target is `tag`, or a repeating group written so. It fails to
/// compile without one: an edition that drops a counterpart asks for another.
const fn listed(tag: Tag) -> &'static Rule {
    let mut index = 0;
    while index < generated::PATTERNS.len() {
        let rule = &generated::RULES[generated::PATTERNS[index] as usize];
        if let Target::Masked { tag: first, .. } = rule.target
            && first.as_u32() == tag.as_u32()
        {
            return rule;
        }
        index += 1;
    }
    let (mut low, mut high) = (0, generated::BY_TAG.len());
    while low < high {
        let middle = low.midpoint(high);
        let (found, index) = generated::BY_TAG[middle];
        if found.as_u32() == tag.as_u32() {
            return &generated::RULES[index as usize];
        }
        if found.as_u32() < tag.as_u32() {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    panic!("the counterpart is not in Table E.1-1")
}

/// The rows, by tag, those of the repeating groups last.
pub(in crate::deid) static ADDITIONAL_RULES: [AdditionalRule; 236] = [
    row(
        tags::CONTEXT_GROUP_EXTENSION_CREATOR_UID,
        "Context Group Extension Creator UID",
        tags::INSTANCE_CREATOR_UID,
    ),
    row(
        tags::CODING_SCHEME_RESPONSIBLE_ORGANIZATION,
        "Coding Scheme Responsible Organization",
        tags::INSTITUTION_ADDRESS,
    ),
    row(
        tags::INVENTORY_PURPOSE,
        "Inventory Purpose",
        tags::LABEL_TEXT,
    ),
    row(
        tags::INVENTORY_INSTANCE_DESCRIPTION,
        "Inventory Instance Description",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::ITEM_INVENTORY_DATE_TIME,
        "Item Inventory DateTime",
        tags::INSTANCE_CREATION_DATE,
    ),
    row(
        tags::STORED_INSTANCE_BASE_URI,
        "Stored Instance Base URI",
        tags::DISPLAY_URI,
    ),
    row(
        tags::FOLDER_ACCESS_URI,
        "Folder Access URI",
        tags::DISPLAY_URI,
    ),
    row(
        tags::FILE_ACCESS_URI,
        "File Access URI",
        tags::SELECTOR_UR_VALUE,
    ),
    row(
        tags::FILENAME_IN_CONTAINER,
        "Filename in Container",
        tags::SELECTOR_UR_VALUE,
    ),
    row(
        tags::EXPIRATION_DATE_TIME,
        "Expiration DateTime",
        tags::ASSERTION_EXPIRATION_DATE_TIME,
    ),
    row(
        tags::TRANSACTION_STATUS_COMMENT,
        "Transaction Status Comment",
        tags::COMMENTS_ON_THE_PERFORMED_PROCEDURE_STEP,
    ),
    row(tags::RECORD_KEY, "Record Key", tags::FLOW_IDENTIFIER),
    row(
        tags::PRIOR_RECORD_KEY,
        "Prior Record Key",
        tags::FLOW_IDENTIFIER,
    ),
    row(
        tags::STUDY_UPDATE_DATE_TIME,
        "Study Update DateTime",
        tags::INSTANCE_CREATION_DATE,
    ),
    row(
        tags::MULTI_FRAME_SOURCE_SOP_INSTANCE_UID,
        "Multi-frame Source SOP Instance UID",
        tags::REFERENCED_SOP_INSTANCE_UID,
    ),
    row(tags::RETRIEVE_URL, "Retrieve URL", tags::SELECTOR_UR_VALUE),
    row(
        tags::RADIOPHARMACEUTICAL_ADMINISTRATION_EVENT_UID,
        "Radiopharmaceutical Administration Event UID",
        tags::IRRADIATION_EVENT_UID,
    ),
    row(
        tags::CREATOR_VERSION_UID,
        "Creator-Version UID",
        tags::MANUFACTURER_DEVICE_CLASS_UID,
    ),
    row(
        tags::PATIENT_BIRTH_DATE_IN_ALTERNATIVE_CALENDAR,
        "Patient's Birth Date in Alternative Calendar",
        tags::PATIENT_BIRTH_DATE,
    ),
    row(
        tags::PATIENT_DEATH_DATE_IN_ALTERNATIVE_CALENDAR,
        "Patient's Death Date in Alternative Calendar",
        tags::PATIENT_BIRTH_DATE,
    ),
    row(
        tags::STRAIN_SOURCE,
        "Strain Source",
        tags::VERIFYING_ORGANIZATION,
    ),
    row(
        tags::STRAIN_ADDITIONAL_INFORMATION,
        "Strain Additional Information",
        tags::PATIENT_COMMENTS,
    ),
    row(
        tags::BREED_REGISTRATION_NUMBER,
        "Breed Registration Number",
        tags::PATIENT_ID,
    ),
    row(tags::MATERIAL_NOTES, "Material Notes", tags::IMAGE_COMMENTS),
    row(
        tags::COMPONENT_WELDER_I_DS,
        "Component Welder IDs",
        tags::OPERATORS_NAME,
    ),
    row(
        tags::SECONDARY_REVIEW_DATE,
        "Secondary Review Date",
        tags::REVIEW_DATE,
    ),
    row(
        tags::SECONDARY_REVIEW_TIME,
        "Secondary Review Time",
        tags::REVIEW_TIME,
    ),
    row(
        tags::SECONDARY_REVIEWER_NAME,
        "Secondary Reviewer Name",
        tags::REVIEWER_NAME,
    ),
    row(tags::REPAIR_ID, "Repair ID", tags::SERVICE_EPISODE_ID),
    row(
        tags::ACTUAL_ENVIRONMENTAL_CONDITIONS,
        "Actual Environmental Conditions",
        tags::ACQUISITION_CONTEXT_DESCRIPTION,
    ),
    row(
        tags::EXPIRY_DATE,
        "Expiry Date",
        tags::PRODUCT_EXPIRATION_DATE_TIME,
    ),
    row(
        tags::ENVIRONMENTAL_CONDITIONS,
        "Environmental Conditions",
        tags::ACQUISITION_CONTEXT_DESCRIPTION,
    ),
    row(tags::EVALUATOR_NAME, "Evaluator Name", tags::REVIEWER_NAME),
    row(
        tags::INDICATION_LABEL,
        "Indication Label",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(
        tags::INDICATION_DESCRIPTION,
        "Indication Description",
        tags::ANNOTATION_GROUP_DESCRIPTION,
    ),
    row(tags::SENSOR_NAME, "Sensor Name", tags::CHANNEL_LABEL),
    row(
        tags::DATE_OF_GAIN_CALIBRATION,
        "Date of Gain Calibration",
        tags::CALIBRATION_DATE,
    ),
    row(
        tags::TIME_OF_GAIN_CALIBRATION,
        "Time of Gain Calibration",
        tags::CALIBRATION_TIME,
    ),
    row(
        tags::CALIBRATION_NOTES,
        "Calibration Notes",
        tags::IMAGE_COMMENTS,
    ),
    row(tags::PULSER_NOTES, "Pulser Notes", tags::IMAGE_COMMENTS),
    row(tags::RECEIVER_NOTES, "Receiver Notes", tags::IMAGE_COMMENTS),
    row(
        tags::PRE_AMPLIFIER_NOTES,
        "Pre-Amplifier Notes",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::CALIBRATION_PROCEDURE,
        "Calibration Procedure",
        tags::PROTOCOL_NAME,
    ),
    row(
        tags::PROCEDURE_CREATION_DATE,
        "Procedure Creation Date",
        tags::CREATION_DATE,
    ),
    row(
        tags::PROCEDURE_EXPIRATION_DATE,
        "Procedure Expiration Date",
        tags::PRODUCT_EXPIRATION_DATE_TIME,
    ),
    row(
        tags::PROCEDURE_LAST_MODIFIED_DATE,
        "Procedure Last Modified Date",
        tags::CREATION_DATE,
    ),
    row(
        tags::PROBE_DRIVE_NOTES,
        "Probe Drive Notes",
        tags::IMAGE_COMMENTS,
    ),
    row(tags::SCAN_PROCEDURE, "Scan Procedure", tags::PROTOCOL_NAME),
    row(
        tags::WEDGE_DESCRIPTION,
        "Wedge Description",
        tags::DEVICE_DESCRIPTION,
    ),
    row(
        tags::HEAT_SOURCE_DESCRIPTION,
        "Heat Source Description",
        tags::DEVICE_DESCRIPTION,
    ),
    row(
        tags::INTERVENTION_DESCRIPTION,
        "Intervention Description",
        tags::PRESCRIPTION_DESCRIPTION,
    ),
    row(tags::DEVICE_ID, "Device ID", tags::GENERATOR_ID),
    row(tags::GRID_ID, "Grid ID", tags::PLATE_ID),
    row(
        tags::TRIGGER_SOURCE_OR_TYPE,
        "Trigger Source or Type",
        tags::GENERATOR_ID,
    ),
    row(
        tags::TIME_SOURCE,
        "Time Source",
        tags::PERFORMED_STATION_NAME,
    ),
    row(
        tags::NTP_SOURCE_ADDRESS,
        "NTP Source Address",
        tags::STATION_AE_TITLE,
    ),
    row(
        tags::FRAME_LABEL_VECTOR,
        "Frame Label Vector",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(
        tags::DISPLAY_WINDOW_LABEL_VECTOR,
        "Display Window Label Vector",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(tags::TARGET_LABEL, "Target Label", tags::ROI_DESCRIPTION),
    row(
        tags::DETECTOR_DESCRIPTION,
        "Detector Description",
        tags::DEVICE_DESCRIPTION,
    ),
    row(
        tags::RESPIRATORY_SIGNAL_SOURCE_ID,
        "Respiratory Signal Source ID",
        tags::GENERATOR_ID,
    ),
    row(
        tags::ACQUISITION_PROTOCOL_NAME,
        "Acquisition Protocol Name",
        tags::PROTOCOL_NAME,
    ),
    row(
        tags::RECONSTRUCTION_DESCRIPTION,
        "Reconstruction Description",
        tags::ACQUISITION_PROTOCOL_DESCRIPTION,
    ),
    row(
        tags::INSTRUCTION_PERFORMANCE_COMMENT,
        "Instruction Performance Comment",
        tags::COMMENTS_ON_THE_PERFORMED_PROCEDURE_STEP,
    ),
    row(
        tags::TARGET_FRAME_OF_REFERENCE_UID,
        "Target Frame of Reference UID",
        tags::FRAME_OF_REFERENCE_UID,
    ),
    row(
        tags::SOP_INSTANCE_UID_OF_CONCATENATION_SOURCE,
        "SOP Instance UID of Concatenation Source",
        tags::REFERENCED_SOP_INSTANCE_UID,
    ),
    row(
        tags::VOLUME_FRAME_OF_REFERENCE_UID,
        "Volume Frame of Reference UID",
        tags::FRAME_OF_REFERENCE_UID,
    ),
    row(
        tags::TABLE_FRAME_OF_REFERENCE_UID,
        "Table Frame of Reference UID",
        tags::FRAME_OF_REFERENCE_UID,
    ),
    row(tags::FRAME_LABEL, "Frame Label", tags::FRAME_COMMENTS),
    row(
        tags::LENS_STATUS_DESCRIPTION,
        "Lens Status Description",
        tags::PATIENT_STATE,
    ),
    row(
        tags::VITREOUS_STATUS_DESCRIPTION,
        "Vitreous Status Description",
        tags::PATIENT_STATE,
    ),
    row(
        tags::CALCULATION_COMMENT,
        "Calculation Comment",
        tags::UNFORMATTED_TEXT_VALUE,
    ),
    row(
        tags::COMMENTS_ON_PATIENT_PERFORMANCE_OF_VISUAL_FIELD,
        "Comments on Patient's Performance of Visual Field",
        tags::PATIENT_COMMENTS,
    ),
    row(
        tags::PATIENT_RELIABILITY_INDICATOR,
        "Patient Reliability Indicator",
        tags::PATIENT_COMMENTS,
    ),
    row(
        tags::PIXEL_SPACING_CALIBRATION_DESCRIPTION,
        "Pixel Spacing Calibration Description",
        tags::ACQUISITION_DEVICE_PROCESSING_DESCRIPTION,
    ),
    row(
        tags::PARTIAL_VIEW_DESCRIPTION,
        "Partial View Description",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::FRAME_OF_INTEREST_DESCRIPTION,
        "Frame of Interest Description",
        tags::FRAME_COMMENTS,
    ),
    row(
        tags::DISPLAY_SUBSYSTEM_NAME,
        "Display Subsystem Name",
        tags::PERFORMED_STATION_NAME,
    ),
    row(
        tags::DISPLAY_SUBSYSTEM_DESCRIPTION,
        "Display Subsystem Description",
        tags::DEVICE_DESCRIPTION,
    ),
    row(
        tags::SYSTEM_STATUS_COMMENT,
        "System Status Comment",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::TEST_RESULT_COMMENT,
        "Test Result Comment",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::PIXEL_DATA_PROVIDER_URL,
        "Pixel Data Provider URL",
        tags::SELECTOR_UR_VALUE,
    ),
    row(
        tags::RESOURCE_DESCRIPTION,
        "Resource Description",
        tags::REQUESTED_PROCEDURE_DESCRIPTION,
    ),
    row(
        tags::LOCAL_NAMESPACE_ENTITY_ID,
        "Local Namespace Entity ID",
        tags::VERIFYING_ORGANIZATION,
    ),
    row(
        tags::UNIVERSAL_ENTITY_ID,
        "Universal Entity ID",
        tags::VERIFYING_ORGANIZATION,
    ),
    row(
        tags::PERFORMED_PROCEDURE_TYPE_DESCRIPTION,
        "Performed Procedure Type Description",
        tags::PERFORMED_PROCEDURE_STEP_DESCRIPTION,
    ),
    row(
        tags::COMMENTS_ON_THE_SCHEDULED_PROCEDURE_STEP,
        "Comments on the Scheduled Procedure Step",
        tags::COMMENTS_ON_THE_PERFORMED_PROCEDURE_STEP,
    ),
    row(
        tags::SPECIMEN_DESCRIPTION_TRIAL,
        "Specimen Description (Trial)",
        tags::SPECIMEN_SHORT_DESCRIPTION,
    ),
    row(
        tags::PLACER_ORDER_NUMBER_PROCEDURE,
        "Placer Order Number / Procedure",
        tags::PLACER_ORDER_NUMBER_IMAGING_SERVICE_REQUEST,
    ),
    row(
        tags::FILLER_ORDER_NUMBER_PROCEDURE,
        "Filler Order Number / Procedure",
        tags::FILLER_ORDER_NUMBER_IMAGING_SERVICE_REQUEST,
    ),
    row(
        tags::CONFIDENTIALITY_CODE,
        "Confidentiality Code",
        tags::CONFIDENTIALITY_CONSTRAINT_ON_PATIENT_DATA_DESCRIPTION,
    ),
    row(
        tags::REQUESTED_PROCEDURE_DESCRIPTION_TRIAL,
        "Requested Procedure Description (Trial)",
        tags::REQUESTED_PROCEDURE_DESCRIPTION,
    ),
    row(
        tags::PLACER_ORDER_NUMBER_IMAGING_SERVICE_REQUEST_RETIRED,
        "Placer Order Number / Imaging Service Request (Retired)",
        tags::PLACER_ORDER_NUMBER_IMAGING_SERVICE_REQUEST,
    ),
    row(
        tags::FILLER_ORDER_NUMBER_IMAGING_SERVICE_REQUEST_RETIRED,
        "Filler Order Number / Imaging Service Request (Retired)",
        tags::FILLER_ORDER_NUMBER_IMAGING_SERVICE_REQUEST,
    ),
    row(tags::STORAGE_URL, "Storage URL", tags::SELECTOR_UR_VALUE),
    row(
        tags::FINDINGS_GROUP_UID_TRIAL,
        "Findings Group UID (Trial)",
        tags::OBSERVATION_SUBJECT_UID_TRIAL,
    ),
    row(
        tags::REFERENCED_FINDINGS_GROUP_UID_TRIAL,
        "Referenced Findings Group UID (Trial)",
        tags::OBSERVATION_SUBJECT_UID_TRIAL,
    ),
    row(
        tags::DOCUMENT_AUTHOR_TRIAL,
        "Document Author (Trial)",
        tags::INTERPRETATION_AUTHOR,
    ),
    row(
        tags::OBJECT_BINARY_IDENTIFIER_TRIAL,
        "Object Binary Identifier (Trial)",
        tags::FLOW_IDENTIFIER,
    ),
    row(
        tags::OBJECT_DIRECTORY_BINARY_IDENTIFIER_TRIAL,
        "Object Directory Binary Identifier (Trial)",
        tags::FLOW_IDENTIFIER,
    ),
    // Not in a TEXT Content Item that the Clean Structured Content Option cleans by Table E.3.4-1, which
    // decides there (`Run::rule`).
    row(tags::TEXT_VALUE, "Text Value", tags::UNFORMATTED_TEXT_VALUE),
    row(
        tags::IDENTIFICATION_DESCRIPTION_TRIAL,
        "Identification Description (Trial)",
        tags::IDENTIFYING_COMMENTS,
    ),
    row(
        tags::REPORT_STATUS_COMMENT_TRIAL,
        "Report Status Comment (Trial)",
        tags::RESULTS_COMMENTS,
    ),
    row(
        tags::COMPLETION_FLAG_DESCRIPTION,
        "Completion Flag Description",
        tags::RESULTS_COMMENTS,
    ),
    row(
        tags::UNIFORM_RESOURCE_LOCATOR_TRIAL,
        "Uniform Resource Locator (Trial)",
        tags::DISPLAY_URI,
    ),
    row(
        tags::HL7_INSTANCE_IDENTIFIER,
        "HL7 Instance Identifier",
        tags::CONTAINER_IDENTIFIER,
    ),
    row(tags::RETRIEVE_URI, "Retrieve URI", tags::SELECTOR_UR_VALUE),
    row(
        tags::RETRIEVE_LOCATION_UID,
        "Retrieve Location UID",
        tags::DEVICE_UID,
    ),
    row(
        tags::REPOSITORY_UNIQUE_ID,
        "Repository Unique ID",
        tags::DEVICE_UID,
    ),
    row(
        tags::HOME_COMMUNITY_ID,
        "Home Community ID",
        tags::INSTANCE_CREATOR_UID,
    ),
    row(
        tags::DOCUMENT_TITLE,
        "Document Title",
        tags::REQUESTED_PROCEDURE_DESCRIPTION,
    ),
    row(
        tags::PRODUCT_PACKAGE_IDENTIFIER,
        "Product Package Identifier",
        tags::BARCODE_VALUE,
    ),
    row(
        tags::APPROVAL_STATUS_FURTHER_DESCRIPTION,
        "Approval Status Further Description",
        tags::MEDICAL_ALERTS,
    ),
    row(
        tags::PRODUCT_LOT_IDENTIFIER,
        "Product Lot Identifier",
        tags::BARCODE_VALUE,
    ),
    row(
        tags::SUBSTANCE_ADMINISTRATION_NOTES,
        "Substance Administration Notes",
        tags::COMMENTS_ON_THE_PERFORMED_PROCEDURE_STEP,
    ),
    row(
        tags::SUBSTANCE_ADMINISTRATION_DEVICE_ID,
        "Substance Administration Device ID",
        tags::GENERATOR_ID,
    ),
    row(tags::ASSERTION_UID, "Assertion UID", tags::OBSERVATION_UID),
    row(
        tags::ASSERTION_COMMENTS,
        "Assertion Comments",
        tags::CONTRIBUTION_DESCRIPTION,
    ),
    row(
        tags::REFERENCED_ASSERTION_UID,
        "Referenced Assertion UID",
        tags::OBSERVATION_UID,
    ),
    row(tags::LENS_DESCRIPTION, "Lens Description", tags::LABEL_TEXT),
    row(
        tags::CONTAINER_COMPONENT_DESCRIPTION,
        "Container Component Description",
        tags::CONTAINER_DESCRIPTION,
    ),
    row(tags::IMAGE_ID, "Image ID", tags::STUDY_ID),
    row(
        tags::SEGMENT_LABEL,
        "Segment Label",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(
        tags::SEGMENT_DESCRIPTION,
        "Segment Description",
        tags::ANNOTATION_GROUP_DESCRIPTION,
    ),
    row(
        tags::TRACKING_ID,
        "Tracking ID",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(
        tags::SURFACE_COMMENTS,
        "Surface Comments",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::TRACK_SET_LABEL,
        "Track Set Label",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(
        tags::TRACK_SET_DESCRIPTION,
        "Track Set Description",
        tags::ANNOTATION_GROUP_DESCRIPTION,
    ),
    row(tags::MODEL_GROUP_UID, "Model Group UID", tags::PYRAMID_UID),
    row(
        tags::RELATIVE_URI_REFERENCE_WITHIN_ENCAPSULATED_DOCUMENT,
        "Relative URI Reference Within Encapsulated Document",
        tags::SELECTOR_UR_VALUE,
    ),
    row(
        tags::GRAPHIC_LAYER_DESCRIPTION,
        "Graphic Layer Description",
        tags::ANNOTATION_GROUP_DESCRIPTION,
    ),
    row(
        tags::CONTENT_DESCRIPTION,
        "Content Description",
        tags::ACQUISITION_DEVICE_PROCESSING_DESCRIPTION,
    ),
    row(
        tags::GRAPHIC_GROUP_LABEL,
        "Graphic Group Label",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(
        tags::GRAPHIC_GROUP_DESCRIPTION,
        "Graphic Group Description",
        tags::ANNOTATION_GROUP_DESCRIPTION,
    ),
    row(
        tags::FIDUCIAL_DESCRIPTION,
        "Fiducial Description",
        tags::ANNOTATION_GROUP_DESCRIPTION,
    ),
    row(
        tags::REFERENCED_FIDUCIAL_UID,
        "Referenced Fiducial UID",
        tags::FIDUCIAL_UID,
    ),
    row(
        tags::VOLUMETRIC_PRESENTATION_INPUT_SET_UID,
        "Volumetric Presentation Input Set UID",
        tags::PRESENTATION_DISPLAY_COLLECTION_UID,
    ),
    row(
        tags::REFERENCED_CONTENT_ITEM,
        "Referenced Content Item",
        tags::OBSERVATION_UID,
    ),
    row(
        tags::HANGING_PROTOCOL_CREATOR,
        "Hanging Protocol Creator",
        tags::CONTENT_CREATOR_NAME,
    ),
    row(
        tags::HANGING_PROTOCOL_USER_GROUP_NAME,
        "Hanging Protocol User Group Name",
        tags::INSTITUTIONAL_DEPARTMENT_NAME,
    ),
    row(
        tags::SELECTOR_UC_VALUE,
        "Selector UC Value",
        tags::SELECTOR_UT_VALUE,
    ),
    row(
        tags::SELECTOR_UI_VALUE,
        "Selector UI Value",
        tags::REFERENCED_SOP_INSTANCE_UID,
    ),
    row(
        tags::PROCEDURE_STEP_PROGRESS_DESCRIPTION,
        "Procedure Step Progress Description",
        tags::COMMENTS_ON_THE_PERFORMED_PROCEDURE_STEP,
    ),
    row(
        tags::CONTACT_URI,
        "Contact URI",
        tags::PERSON_TELECOM_INFORMATION,
    ),
    row(
        tags::CONTACT_DISPLAY_NAME,
        "Contact Display Name",
        tags::HUMAN_PERFORMER_NAME,
    ),
    row(
        tags::WORKLIST_LABEL,
        "Worklist Label",
        tags::SCHEDULED_PROCEDURE_STEP_DESCRIPTION,
    ),
    row(
        tags::PROCEDURE_STEP_LABEL,
        "Procedure Step Label",
        tags::SCHEDULED_PROCEDURE_STEP_DESCRIPTION,
    ),
    row(
        tags::REASON_FOR_CANCELLATION,
        "Reason for Cancellation",
        tags::COMMENTS_ON_THE_PERFORMED_PROCEDURE_STEP,
    ),
    row(
        tags::REASON_FOR_CHANNEL_OMISSION_DESCRIPTION,
        "Reason for Channel Omission Description",
        tags::REASON_FOR_OMISSION_DESCRIPTION,
    ),
    row(
        tags::IMPLANT_ASSEMBLY_TEMPLATE_ISSUER,
        "Implant Assembly Template Issuer",
        tags::CONTENT_CREATOR_NAME,
    ),
    row(
        tags::IMPLANT_TEMPLATE_GROUP_ISSUER,
        "Implant Template Group Issuer",
        tags::CONTENT_CREATOR_NAME,
    ),
    row(
        tags::ASSESSMENT_SUMMARY_DESCRIPTION,
        "Assessment Summary Description",
        tags::RESULTS_COMMENTS,
    ),
    row(
        tags::OBSERVATION_DESCRIPTION,
        "Observation Description",
        tags::UNFORMATTED_TEXT_VALUE,
    ),
    row(tags::ASSESSMENT_SET_ID, "Assessment Set ID", tags::STUDY_ID),
    row(
        tags::ASSESSMENT_LABEL,
        "Assessment Label",
        tags::ANNOTATION_GROUP_LABEL,
    ),
    row(
        tags::STORAGE_MEDIA_FILE_SET_ID,
        "Storage Media File-set ID",
        tags::STUDY_ID,
    ),
    row(
        tags::SOP_AUTHORIZATION_COMMENT,
        "SOP Authorization Comment",
        tags::CONTRIBUTION_DESCRIPTION,
    ),
    row(
        tags::AUTHORIZATION_EQUIPMENT_CERTIFICATION_NUMBER,
        "Authorization Equipment Certification Number",
        tags::GENERATOR_ID,
    ),
    row(tags::SIGNATURE, "Signature", tags::CERTIFICATE_OF_SIGNER),
    row(
        tags::FILM_SESSION_LABEL,
        "Film Session Label",
        tags::STUDY_DESCRIPTION,
    ),
    row(tags::PRINT_JOB_ID, "Print Job ID", tags::STUDY_ID),
    row(tags::OWNER_ID, "Owner ID", tags::HUMAN_PERFORMER_NAME),
    row(
        tags::PRINTER_NAME,
        "Printer Name",
        tags::PERFORMED_STATION_NAME,
    ),
    row(
        tags::PRINT_QUEUE_ID,
        "Print Queue ID",
        tags::PERFORMED_STATION_NAME,
    ),
    row(
        tags::MEDIA_DISPOSITION,
        "Media Disposition",
        tags::NAMES_OF_INTENDED_RECIPIENTS_OF_RESULTS,
    ),
    row(tags::RT_IMAGE_LABEL, "RT Image Label", tags::RT_PLAN_LABEL),
    row(tags::RT_IMAGE_NAME, "RT Image Name", tags::RT_PLAN_NAME),
    row(
        tags::RT_IMAGE_DESCRIPTION,
        "RT Image Description",
        tags::RT_PLAN_DESCRIPTION,
    ),
    row(
        tags::RADIATION_MACHINE_NAME,
        "Radiation Machine Name",
        tags::TREATMENT_MACHINE_NAME,
    ),
    row(tags::DOSE_COMMENT, "Dose Comment", tags::IMAGE_COMMENTS),
    row(
        tags::FRAME_OF_REFERENCE_TRANSFORMATION_COMMENT,
        "Frame of Reference Transformation Comment",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::MEASURED_DOSE_DESCRIPTION,
        "Measured Dose Description",
        tags::DOSE_REFERENCE_DESCRIPTION,
    ),
    row(
        tags::OVERRIDE_REASON,
        "Override Reason",
        tags::REASON_FOR_SUPERSEDING,
    ),
    row(
        tags::CALCULATED_DOSE_REFERENCE_DESCRIPTION,
        "Calculated Dose Reference Description",
        tags::DOSE_REFERENCE_DESCRIPTION,
    ),
    row(
        tags::TREATMENT_STATUS_COMMENT,
        "Treatment Status Comment",
        tags::COMMENTS_ON_THE_PERFORMED_PROCEDURE_STEP,
    ),
    row(
        tags::TREATMENT_PROTOCOLS,
        "Treatment Protocols",
        tags::PROTOCOL_NAME,
    ),
    row(
        tags::TOLERANCE_TABLE_LABEL,
        "Tolerance Table Label",
        tags::RT_TOLERANCE_SET_LABEL,
    ),
    row(
        tags::BEAM_NAME,
        "Beam Name",
        tags::RT_TREATMENT_APPROACH_LABEL,
    ),
    row(tags::WEDGE_ID, "Wedge ID", tags::DETECTOR_ID),
    row(tags::BOLUS_ID, "Bolus ID", tags::DETECTOR_ID),
    row(tags::COMPENSATOR_ID, "Compensator ID", tags::DETECTOR_ID),
    row(
        tags::COMPENSATOR_TRAY_ID,
        "Compensator Tray ID",
        tags::DETECTOR_ID,
    ),
    row(tags::BLOCK_TRAY_ID, "Block Tray ID", tags::DETECTOR_ID),
    row(tags::ACCESSORY_CODE, "Accessory Code", tags::DETECTOR_ID),
    row(tags::BLOCK_NAME, "Block Name", tags::DETECTOR_ID),
    row(tags::APPLICATOR_ID, "Applicator ID", tags::DETECTOR_ID),
    row(
        tags::APPLICATOR_DESCRIPTION,
        "Applicator Description",
        tags::FIXATION_DEVICE_DESCRIPTION,
    ),
    row(
        tags::PATIENT_SETUP_LABEL,
        "Patient Setup Label",
        tags::TREATMENT_POSITION_GROUP_LABEL,
    ),
    row(
        tags::PATIENT_ADDITIONAL_POSITION,
        "Patient Additional Position",
        tags::TREATMENT_POSITION_GROUP_LABEL,
    ),
    row(
        tags::FIXATION_DEVICE_LABEL,
        "Fixation Device Label",
        tags::DETECTOR_ID,
    ),
    row(
        tags::SHIELDING_DEVICE_LABEL,
        "Shielding Device Label",
        tags::DETECTOR_ID,
    ),
    row(
        tags::SETUP_DEVICE_LABEL,
        "Setup Device Label",
        tags::DETECTOR_ID,
    ),
    row(
        tags::SETUP_DEVICE_DESCRIPTION,
        "Setup Device Description",
        tags::FIXATION_DEVICE_DESCRIPTION,
    ),
    row(
        tags::SETUP_REFERENCE_DESCRIPTION,
        "Setup Reference Description",
        tags::SETUP_TECHNIQUE_DESCRIPTION,
    ),
    row(
        tags::SOURCE_DESCRIPTION,
        "Source Description",
        tags::FIXATION_DEVICE_DESCRIPTION,
    ),
    row(
        tags::APPLICATION_SETUP_NAME,
        "Application Setup Name",
        tags::RT_TREATMENT_APPROACH_LABEL,
    ),
    row(tags::TEMPLATE_NAME, "Template Name", tags::DETECTOR_ID),
    row(
        tags::BRACHY_ACCESSORY_DEVICE_ID,
        "Brachy Accessory Device ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::BRACHY_ACCESSORY_DEVICE_NAME,
        "Brachy Accessory Device Name",
        tags::DETECTOR_ID,
    ),
    row(
        tags::SOURCE_APPLICATOR_ID,
        "Source Applicator ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::SOURCE_APPLICATOR_NAME,
        "Source Applicator Name",
        tags::DETECTOR_ID,
    ),
    row(
        tags::CHANNEL_SHIELD_ID,
        "Channel Shield ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::CHANNEL_SHIELD_NAME,
        "Channel Shield Name",
        tags::DETECTOR_ID,
    ),
    row(tags::SNOUT_ID, "Snout ID", tags::DETECTOR_ID),
    row(
        tags::RANGE_SHIFTER_ID,
        "Range Shifter ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::RANGE_SHIFTER_DESCRIPTION,
        "Range Shifter Description",
        tags::FIXATION_DEVICE_DESCRIPTION,
    ),
    row(
        tags::LATERAL_SPREADING_DEVICE_ID,
        "Lateral Spreading Device ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::LATERAL_SPREADING_DEVICE_DESCRIPTION,
        "Lateral Spreading Device Description",
        tags::FIXATION_DEVICE_DESCRIPTION,
    ),
    row(
        tags::RANGE_MODULATOR_ID,
        "Range Modulator ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::RANGE_MODULATOR_DESCRIPTION,
        "Range Modulator Description",
        tags::FIXATION_DEVICE_DESCRIPTION,
    ),
    row(
        tags::PATIENT_SUPPORT_ID,
        "Patient Support ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::PATIENT_SUPPORT_ACCESSORY_CODE,
        "Patient Support Accessory Code",
        tags::DETECTOR_ID,
    ),
    row(
        tags::TRAY_ACCESSORY_CODE,
        "Tray Accessory Code",
        tags::DETECTOR_ID,
    ),
    row(
        tags::SETUP_IMAGE_COMMENT,
        "Setup Image Comment",
        tags::IMAGE_COMMENTS,
    ),
    row(
        tags::GENERAL_ACCESSORY_ID,
        "General Accessory ID",
        tags::DETECTOR_ID,
    ),
    row(
        tags::GENERAL_ACCESSORY_DESCRIPTION,
        "General Accessory Description",
        tags::FIXATION_DEVICE_DESCRIPTION,
    ),
    row(
        tags::EQUIPMENT_FRAME_OF_REFERENCE_UID,
        "Equipment Frame of Reference UID",
        tags::FRAME_OF_REFERENCE_UID,
    ),
    row(
        tags::TREATMENT_TERMINATION_DESCRIPTION,
        "Treatment Termination Description",
        tags::TREATMENT_TOLERANCE_VIOLATION_DESCRIPTION,
    ),
    row(
        tags::REFERENCE_TO_RECORDED_SOUND,
        "Reference to Recorded Sound",
        tags::INTERPRETATION_ID,
    ),
    row(
        tags::ROUTE_SEGMENT_ID,
        "Route Segment ID",
        tags::ADMISSION_ID,
    ),
    row(
        tags::BOARDING_PASS_ID,
        "Boarding Pass ID",
        tags::ADMISSION_ID,
    ),
    row(
        tags::ROUTE_SEGMENT_START_LOCATION_ID,
        "Route Segment Start Location ID",
        tags::CURRENT_PATIENT_LOCATION,
    ),
    row(
        tags::ROUTE_SEGMENT_END_LOCATION_ID,
        "Route Segment End Location ID",
        tags::CURRENT_PATIENT_LOCATION,
    ),
    row(
        tags::ROUTE_SEGMENT_START_TIME,
        "Route Segment Start Time",
        tags::PERFORMED_PROCEDURE_STEP_START_DATE_TIME,
    ),
    row(
        tags::ROUTE_SEGMENT_END_TIME,
        "Route Segment End Time",
        tags::PERFORMED_PROCEDURE_STEP_END_DATE_TIME,
    ),
    row(
        tags::ASSIGNED_LOCATION,
        "Assigned Location",
        tags::CURRENT_PATIENT_LOCATION,
    ),
    row(
        tags::ALARM_DECISION_TIME,
        "Alarm Decision Time",
        tags::APPROVAL_STATUS_DATE_TIME,
    ),
    row(
        tags::OOI_OWNER_CREATION_TIME,
        "OOI Owner Creation Time",
        tags::OBSERVATION_START_DATE_TIME,
    ),
    row(tags::ITINERARY_ID, "Itinerary ID", tags::ADMISSION_ID),
    row(
        tags::ITINERARY_ID_ASSIGNING_AUTHORITY,
        "Itinerary ID Assigning Authority",
        tags::ISSUER_OF_ADMISSION_ID,
    ),
    row(tags::ROUTE_ID, "Route ID", tags::ADMISSION_ID),
    row(
        tags::ROUTE_ID_ASSIGNING_AUTHORITY,
        "Route ID Assigning Authority",
        tags::ISSUER_OF_ADMISSION_ID,
    ),
    row(
        tags::CARRIER_ID,
        "Carrier ID",
        tags::RESPONSIBLE_ORGANIZATION,
    ),
    row(
        tags::PTO_LOCATION_DESCRIPTION,
        "PTO Location Description",
        tags::ANNOTATION_GROUP_DESCRIPTION,
    ),
    overlay(tags::OVERLAY_DESCRIPTION, "Overlay Description"),
    overlay(tags::OVERLAY_LABEL, "Overlay Label"),
];
