//! The Directory Record Type of an instance: from the IOD of its SOP Class, by the Information
//! Entity whose SOP Instance the record references (PS3.3 §F.5).

use crate::iod::{Iod, iod_for_sop_class};
use crate::object::dicomdir::RecordType;

/// The instance-level Information Entities of PS3.3 Annex A, each with the type of the Directory
/// Record that references its SOP Instances. Each section of PS3.3 §F.5 says it: "This Directory
/// Record shall be used to reference a … SOP Instance", and finds its keys "in the Modules related
/// to the … IE" of those IODs. The IEs an instance shares with others (Patient, Study, Series,
/// Equipment, Frame of Reference, Acquisition, Multi-Resolution Pyramid, Surface Mesh) are not
/// here; [`IOD_EXCEPTIONS`] decides the IODs whose IE the table does not.
const BY_IE: &[(&str, RecordType)] = &[
    // PS3.3 §F.5.4: an Image SOP Instance, keys of the Image IE of Image IODs.
    ("Image", RecordType::Image),
    // PS3.3 §F.5.19: an RT Dose SOP Instance, keys of the Dose IE.
    ("Dose", RecordType::RtDose),
    // PS3.3 §F.5.20: an RT Structure Set SOP Instance, keys of the Structure Set IE.
    ("Structure Set", RecordType::RtStructureSet),
    // PS3.3 §F.5.40: a Plan SOP Instance with a Modality (0008,0060) of PLAN, keys of the Plan IE,
    // "such as" the RT Beams Delivery Instruction and the RT Brachy Application Setup Delivery
    // Instruction. The RT Plan and RT Ion Plan IODs, of the same IE, are RT PLAN (§F.5.21): see
    // [`IOD_EXCEPTIONS`].
    ("Plan", RecordType::Plan),
    // PS3.3 §F.5.22: an RT Beams, RT Brachy or RT Treatment Summary Record SOP Instance, keys of
    // the Treatment Record IE of the RT Treatment Record IODs (the RT Ion Beams Treatment Record
    // IOD is one of them).
    ("Treatment Record", RecordType::RtTreatRecord),
    // PS3.3 §F.5.23: a Presentation State or a Structured Display SOP Instance, keys of the
    // Presentation State IE.
    ("Presentation State", RecordType::Presentation),
    // PS3.3 §F.5.24: a Waveform SOP Instance, keys of the Waveform IE.
    ("Waveform", RecordType::Waveform),
    // PS3.3 §F.5.25: an SR Document, keys of the SR Document IE of Structured Report IODs. The
    // Key Object Selection Document, of the same IE, is KEY OBJECT DOC (§F.5.26): see
    // [`IOD_EXCEPTIONS`].
    ("SR Document", RecordType::SrDocument),
    // PS3.3 §F.5.27: a Spectroscopy SOP Instance, keys of the MR Spectroscopy IE.
    ("MR Spectroscopy", RecordType::Spectroscopy),
    // PS3.3 §F.5.28: a Raw Data SOP Instance, keys of the Raw Data IE.
    ("Raw Data", RecordType::RawData),
    // PS3.3 §F.5.29: a Spatial Registration SOP Instance, keys of the Spatial Registration IE.
    ("Spatial Registration", RecordType::Registration),
    // PS3.3 §F.5.30: a Spatial Fiducials SOP Instance, keys of the Spatial Fiducials IE.
    ("Spatial Fiducials", RecordType::Fiducial),
    // PS3.3 §F.5.31: a Hanging Protocol SOP Instance, keys of the Hanging Protocol IE.
    ("Hanging Protocol", RecordType::HangingProtocol),
    // PS3.3 §F.5.32: an Encapsulated Document SOP Instance, keys of the Encapsulated Document IE
    // of Encapsulated Document IODs.
    ("Encapsulated Document", RecordType::EncapDoc),
    // PS3.3 §F.5.34: a Real World Value Mapping SOP Instance, keys of its IE.
    ("Real World Value Mapping", RecordType::ValueMap),
    // PS3.3 §F.5.35: a Stereometric Relationship SOP Instance, keys of its IE.
    ("Stereometric Relationship", RecordType::Stereometric),
    // PS3.3 §F.5.36: a Color Palette SOP Instance, keys of the Color Palette IE.
    ("Color Palette", RecordType::Palette),
    // PS3.3 §F.5.37: a Generic Implant Template SOP Instance, keys of the Implant Template IE.
    ("Implant Template", RecordType::Implant),
    // PS3.3 §F.5.38: an Implant Assembly Template SOP Instance, keys of the Implant Assembly IE.
    ("Implant Assembly", RecordType::ImplantAssy),
    // PS3.3 §F.5.39: an Implant Template Group SOP Instance, keys of its IE.
    ("Implant Template Group", RecordType::ImplantGroup),
    // PS3.3 §F.5.41: a Measurement SOP Instance, keys of the Measurements IE.
    ("Measurements", RecordType::Measurement),
    // PS3.3 §F.5.42: a Surface Segmentation SOP Instance, keys of the Surface IE. The Surface
    // Scan Mesh and Point Cloud IODs, of the same IE, are SURFACE SCAN (§F.5.43): see
    // [`IOD_EXCEPTIONS`].
    ("Surface", RecordType::Surface),
    // PS3.3 §F.5.44: a Tractography Results SOP Instance, keys of its IE.
    ("Tractography Results", RecordType::Tract),
    // PS3.3 §F.5.45: a Content Assessment Results SOP Instance, keys of its IE.
    ("Content Assessment Results", RecordType::Assessment),
    // PS3.3 §F.5.46: an RT Second Generation SOP Instance, keys of the instance-level IEs of the
    // RT Second Generation IODs (§A.86.1), which are these six. Those of the Plan IE are PLAN by
    // §F.5.40, which takes its keys from "the Plan IE of the RT-specific Plan IODs", and those
    // of the Image IE (Modality RTIMAGE) IMAGE by §F.5.4. RT Treatment Preparation
    // (§A.86.1.14) has a Modality of PLAN too, but its IE is not the Plan IE, so it stays
    // RADIOTHERAPY: the IE decides, not the Modality.
    ("RT Physician Intent", RecordType::Radiotherapy),
    ("RT Segment Annotation", RecordType::Radiotherapy),
    ("RT Radiation Set", RecordType::Radiotherapy),
    ("RT Radiation", RecordType::Radiotherapy),
    ("RT Delivered Radiation", RecordType::Radiotherapy),
    ("RT Treatment Preparation", RecordType::Radiotherapy),
    // PS3.3 §F.5.47: a Microscopy Bulk Simple Annotations SOP Instance, keys of the Annotation
    // IE.
    ("Annotation", RecordType::Annotation),
    // PS3.3 §F.5.48: an Inventory SOP Instance, keys of the Inventory IE.
    ("Inventory", RecordType::Inventory),
    // PS3.3 §F.5.49: a Waveform Presentation State SOP Instance, keys of its IE.
    ("Waveform Presentation State", RecordType::WfPresentation),
];

/// The IODs whose record type is not that of their instance-level IE in [`BY_IE`], by their
/// section of PS3.3 Annex A.
const IOD_EXCEPTIONS: &[(&str, RecordType)] = &[
    // PS3.3 §F.5.21: an RT Plan or RT Ion Plan SOP Instance, keys of the Plan IE of the
    // RT-specific Plan IODs.
    ("A.20", RecordType::RtPlan),
    ("A.49", RecordType::RtPlan),
    // PS3.3 §F.5.26: a Key Object Selection Document, keys of the SR Document IE of the Key
    // Object Selection Document IOD.
    ("A.35.4", RecordType::KeyObjectDoc),
    // PS3.3 §F.5.43: a Surface Scan Mesh or Surface Scan Point Cloud SOP Instance, keys of the
    // Surface IE of those two IODs.
    ("A.68", RecordType::SurfaceScan),
    ("A.69", RecordType::SurfaceScan),
];

/// The type of the Directory Record that references an instance of `iod` (PS3.3 §F.5), or
/// `None` for an IOD that no type of PS3.3 Table F.4-1 references: the Procedure Protocol IODs
/// (§A.82), the Protocol Approval IOD and the Basic Directory IOD itself.
///
/// The type is that of the IOD's instance-level Information Entity, the one whose SOP Instance
/// the record references, as each section of §F.5 names it: IMAGE for the Image IE, SR DOCUMENT
/// for the SR Document IE, and so on; but RT PLAN for the RT Plan and RT Ion Plan IODs, of the
/// Plan IE, which is otherwise PLAN (§F.5.21, §F.5.40), KEY OBJECT DOC for the Key Object
/// Selection Document IOD (§F.5.26), SURFACE SCAN for the Surface Scan Mesh and Point Cloud IODs
/// (§F.5.43), and RADIOTHERAPY for the IEs of the RT Second Generation IODs but Plan and Image
/// (§F.5.46). The IE decides, not the Modality: RT Treatment Preparation (§A.86.1.14) has a
/// Modality of PLAN, but its IE is not the Plan IE that §F.5.40 takes PLAN's keys from, so it is
/// RADIOTHERAPY.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::uids;
/// use dcmkit::fileset::record_type_for_iod;
/// use dcmkit::iod::iod_for_sop_class;
/// use dcmkit::object::dicomdir::RecordType;
///
/// let ct = iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("an IOD");
/// assert_eq!(record_type_for_iod(ct), Some(RecordType::Image));
/// let ko = iod_for_sop_class(uids::KEY_OBJECT_SELECTION_DOCUMENT_STORAGE).expect("an IOD");
/// assert_eq!(record_type_for_iod(ko), Some(RecordType::KeyObjectDoc));
/// ```
#[must_use]
pub fn record_type_for_iod(iod: &Iod) -> Option<RecordType> {
    if let Some(&(_, record_type)) = IOD_EXCEPTIONS
        .iter()
        .find(|(section, _)| *section == iod.section)
    {
        return Some(record_type);
    }
    let mut found = None;
    for module in iod.modules {
        if let Some(&(_, record_type)) = BY_IE.iter().find(|(ie, _)| *ie == module.ie) {
            match found {
                None => found = Some(record_type),
                // Two instance-level IEs that reference different types: no IOD of the edition
                // has them, and a test keeps it so; none is chosen over the other.
                Some(other) if other != record_type => return None,
                Some(_) => {}
            }
        }
    }
    found
}

/// The type of the Directory Record that references an instance of the SOP Class `uid`: that of
/// its IOD ([`record_type_for_iod`] of [`iod_for_sop_class`]); `None` for a SOP Class without
/// one, or whose IOD no type references. `uid` is compared exactly: strip the padding of a stored
/// value first.
///
/// A retired SOP Class has no IOD in the pinned edition ([`iod_for_sop_class`]), so no type
/// either.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::uids;
/// use dcmkit::fileset::record_type_for_sop_class;
/// use dcmkit::object::dicomdir::RecordType;
///
/// assert_eq!(record_type_for_sop_class(uids::RT_PLAN_STORAGE), Some(RecordType::RtPlan));
/// assert_eq!(record_type_for_sop_class(uids::CT_DEFINED_PROCEDURE_PROTOCOL_STORAGE), None);
/// ```
#[must_use]
pub fn record_type_for_sop_class(uid: &str) -> Option<RecordType> {
    iod_for_sop_class(uid).and_then(record_type_for_iod)
}

#[cfg(test)]
mod tests;
