//! Validation of a DICOM data set against the Information Object Definition of its SOP Class
//! (PS3.3 Annex A), reported as structured findings (REQ-VAL-0007).
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::validate`. The IOD, module and attribute tables it checks against are those of
//! [`dcmkit_iod`].
//!
//! [`validate`] finds the IOD from the data set's SOP Class UID (0008,0016)
//! ([`dcmkit_iod::iod_for_sop_class`]); [`validate_against`] takes the IOD. [`validate_with`] and
//! [`validate_against_with`] do the same with [`ValidateOptions`], which bound the number of
//! findings (10 000 by default). Each gives a [`Report`]: the IOD, and a list of [`Finding`]s,
//! each with
//! - a stable [`Rule`] identifier, `V` and four digits such as `V0101`;
//! - a [`Severity`]: error, warning, or info;
//! - the [`TagPath`] of the attribute concerned, into nested sequence items;
//! - a message for people;
//! - the clause of the standard the rule enforces, such as `PS3.5 §7.4.1`;
//! - the module of the IOD the requirement comes from.
//!
//! [`Report::to_json`] writes the report as JSON.
//!
//! # What is checked
//! The presence of attributes by their type (PS3.5 §7.4), in the IOD's Mandatory modules and in
//! the Conditional and User Option modules the data set holds, nested sequence items included:
//! a Type 1 attribute absent or empty, a Type 2 attribute absent. The conditions of Type 1C and
//! 2C attributes and of Conditional modules are the standard's text, not evaluated: an absent
//! conditional attribute or module is reported as an unverified condition, of severity info. The
//! data set holds a Conditional or User Option module, by this validator's policy, when it holds
//! an attribute of the module that no other module of the IOD lists: Rows (0028,0010), say, which
//! the Image Pixel and the Floating Point Image Pixel Modules both list, says nothing about which
//! of them is there (PS3.3 Table A.75-1). The
//! rules and their numbers are listed at [`Rule`]; the details of the presence checks are those
//! of the rules' documentation.
//!
//! An attribute that several modules of the IOD list is reported once, with the strictest
//! finding: a policy of this validator, not a rule of the standard.
//!
//! **Known limitation:** the tables have lost the condition of a macro inclusion whose condition
//! is in its own row, such as "Include Table C.18.2-1 … if and only if Value Type (0040,A040) is
//! CODE" (PS3.3 Table C.17-5): the attributes of such a macro are checked as if the inclusion
//! held. Each content item of a Structured Report so gets false findings for the attributes of
//! the value types it is not, such as Concept Code Sequence (0040,A168) as Type 1. Modelling
//! those conditions is #248.
//!
//! The Value Representation and Value Multiplicity of every data element, nested items included,
//! against the data dictionary (PS3.5 §6.2, §6.4; PS3.6 §6), whatever the IOD lists and whether
//! an IOD was found or not: an encoded VR that is none of the entry's ("US or SS" accepts
//! either), a number of values outside the entry's VM, a binary value that is not a whole number
//! of values, and, for information, a known tag encoded as UN. The VR or VM of a retired element
//! that differs from the dictionary's is a warning, not an error: PS3.6 §6 gives the VR and VM of
//! the retired elements that were in ACR-NEMA 1.0 and 2.0 as a recommendation only, and this
//! validator, by its own policy, treats every retired element so. A Group Length is checked as
//! UL (PS3.5 §7.2) and a Private Creator as LO (PS3.5 §7.8.1), each VM 1; other private data
//! elements, and standard tags the dictionary does not know, are not checked. Values are counted
//! under the Specific Character Set in effect, so that a backslash byte inside a multi-byte
//! character is no delimiter.
//!
//! The value of every data element, nested items included, against the format of the VR it is
//! encoded with (PS3.5 §6.2 Table 6.2-1, §6.1.2, §9.1), whatever the IOD lists and whether an
//! IOD was found or not: a value longer than its VR allows, a character outside its VR's
//! repertoire (for the VRs that use the Specific Character Set (0008,0005), decoded under the
//! one in effect, a byte it does not define and an escape sequence to a set it does not declare
//! included), and a value not of its VR's grammar, such as a DA that is no date of the calendar
//! or a UI component with a leading zero. The ACR-NEMA forms of DA and TM and NULL padding are
//! warnings, by this validator's policy; text under a Specific Character Set the library does
//! not decode is reported, for information, as not checked. UN, binary values, sequences and
//! values left unread have no format to check.
//!
//! The value of each attribute of the IOD's modules against the Enumerated Values and Defined
//! Terms its module or macro gives it in PS3.3 ([`dcmkit_iod::ValueSet`]; PS3.5 §6.3), along the
//! modules the presence checks walk, nested sequence items included, so only with an IOD: a value
//! none of the Enumerated Values for its position is an error, one none of the Defined Terms a
//! warning, implementers being allowed to add to those. Each value of a multi-valued element is
//! compared with the lists for its position, a character string exactly without its padding (and
//! for AE, CS, LO and SH its leading spaces), a number by its value, and an empty value not at all; an
//! attribute that several modules list is checked against the lists of each, and is reported
//! once per rule. Lists PS3.3 gives under a condition are not in the tables, and are not checked
//! (see `src/generated/UNPARSED.md` of `dcmkit-iod`). By this validator's policy, a Conditional or
//! User Option module that holds only attributes other modules of the IOD list too is not held,
//! so its lists are not checked; and an attribute that two rows of one module describe in the
//! same data set or item (the macros of the value types of an SR content item, whose conditions
//! the tables do not keep) is reported only if its value breaches the lists of each.
//!
//! Not checked yet: an attribute of a module the IOD does not include.
//!
//! The presence checks read no values, only their lengths: a value left unread by the parser
//! (deferred) counts as present with its length. The VM of an unread binary value is counted
//! from its length; that of an unread text value is not checked. A data set that holds its SOP
//! Class UID unread cannot be matched to an IOD by [`validate`].
//!
//! # Examples
//! ```
//! use dcmkit_dictionary::{tags, uids};
//! use dcmkit_object::DatasetBuilder;
//! use dcmkit_validate::{Rule, Severity, validate};
//!
//! let dataset = DatasetBuilder::new()
//!     .sop_class_uid(uids::CT_IMAGE_STORAGE)
//!     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
//!     .patient_id("12345")
//!     .build()?;
//! let report = validate(&dataset);
//! assert_eq!(report.iod.map(|iod| iod.name), Some("CT Image IOD"));
//!
//! // Patient's Name is Type 2 in the Patient Module, which the CT Image IOD requires.
//! let name = report
//!     .findings
//!     .iter()
//!     .find(|f| f.path.to_string() == "(0010,0010)")
//!     .expect("reported");
//! assert_eq!(name.rule, Rule::TypeTwoAbsent);
//! assert_eq!(name.severity, Severity::Error);
//! assert_eq!(name.clause, "PS3.5 §7.4.3");
//! assert_eq!(name.module.map(|m| m.section), Some("C.7.1.1"));
//! assert!(report.to_json().contains(r#""rule":"V0103""#));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod collect;
mod enumerated;
mod finding;
mod json;
mod options;
mod presence;
mod report;
mod values;
mod vr_vm;

use dcmkit_core::Vr;
use dcmkit_dictionary::{UidType, tags};
use dcmkit_iod::{Iod, iod_for_sop_class};
use dcmkit_object::{Dataset, trim_padding};

pub use finding::{Finding, PathStep, Rule, Severity, TagPath};
pub use options::ValidateOptions;
pub use report::Report;

use crate::collect::Collector;

/// Validates `dataset` against the IOD its SOP Class UID (0008,0016) names
/// ([`dcmkit_iod::iod_for_sop_class`]), with the default [`ValidateOptions`].
///
/// When the data set has no readable SOP Class UID the report has one [`Rule::NoSopClass`]
/// finding, an error; when the UID names no IOD of the tables (a retired, private or non-storage
/// SOP Class), one [`Rule::UnknownSopClass`] finding, a warning. Either way the report's `iod` is
/// `None`, and only the checks that need no IOD follow: the VRs and VMs of the data elements
/// against the data dictionary.
#[must_use]
pub fn validate(dataset: &Dataset<'_>) -> Report {
    validate_with(dataset, &ValidateOptions::default())
}

/// [`validate`], with `options`.
#[must_use]
pub fn validate_with(dataset: &Dataset<'_>, options: &ValidateOptions) -> Report {
    let path = TagPath::element(tags::SOP_CLASS_UID);
    let mut found = Collector::new(*options);
    let uid = match sop_class(dataset) {
        Ok(uid) => uid,
        Err(problem) => {
            let message =
                format!("SOP Class UID (0008,0016) {problem}: no IOD to validate against");
            found.push(Finding::new(Rule::NoSopClass, path, message));
            vr_vm::check(dataset, &mut found);
            values::check(dataset, &mut found);
            return Report::new(None, found.into_findings());
        }
    };
    if let Some(iod) = iod_for_sop_class(uid) {
        return validate_against_with(dataset, iod, options);
    }
    let known = dcmkit_dictionary::uid(uid).filter(|entry| entry.kind == UidType::SopClass);
    let what = match known {
        Some(entry) if entry.retired => format!("the retired SOP Class {}", entry.name),
        Some(entry) => format!(
            "the SOP Class {}, which stores no composite IOD",
            entry.name
        ),
        None => "no SOP Class of the standard".to_owned(),
    };
    let message = format!(
        "SOP Class UID (0008,0016) {uid} is {what}: no IOD of PS3.3 {} to validate against",
        dcmkit_dictionary::EDITION
    );
    found.push(Finding::new(Rule::UnknownSopClass, path, message));
    vr_vm::check(dataset, &mut found);
    values::check(dataset, &mut found);
    Report::new(None, found.into_findings())
}

/// Validates `dataset` against `iod`, whatever its SOP Class UID says, with the default
/// [`ValidateOptions`].
#[must_use]
pub fn validate_against(dataset: &Dataset<'_>, iod: &'static Iod) -> Report {
    validate_against_with(dataset, iod, &ValidateOptions::default())
}

/// [`validate_against`], with `options`.
#[must_use]
pub fn validate_against_with(
    dataset: &Dataset<'_>,
    iod: &'static Iod,
    options: &ValidateOptions,
) -> Report {
    let mut found = Collector::new(*options);
    presence::check(dataset, iod, &mut found);
    vr_vm::check(dataset, &mut found);
    values::check(dataset, &mut found);
    Report::new(Some(iod), found.into_findings())
}

/// The SOP Class UID of `dataset`, its padding removed, or what is wrong with it.
fn sop_class<'d>(dataset: &'d Dataset<'_>) -> Result<&'d str, &'static str> {
    let element = dataset.get(tags::SOP_CLASS_UID).ok_or("is absent")?;
    let bytes = element
        .value_bytes()
        .ok_or("holds no value that can be read: a sequence, or a value not read yet")?;
    let bytes = trim_padding(Vr::Ui, bytes).unwrap_or(bytes);
    let uid = std::str::from_utf8(bytes).map_err(|_| "is not text")?;
    if uid.is_empty() {
        return Err("is empty");
    }
    Ok(uid)
}
