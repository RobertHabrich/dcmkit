//! De-identification of DICOM data sets by the Basic Application Level Confidentiality Profile
//! and its options, PS3.15 Annex E.
//!
//! A [`Deidentifier`] applies a [`Profile`] (the Basic Profile with a set of the options of §E.3
//! that act on attributes, and by default a table of the library's own beside the standard's) to
//! data sets, nested sequence items and private elements included, and records what it did (PS3.15
//! §E.1.1, PS3.16 CID 7050). Inside a sequence that is `D`, such as Content Sequence, the
//! attributes no table lists get dummies too, unless coded or numeric; a sequence that was not
//! read as items is removed rather than kept unseen. A file also gets its preamble zeroed and its
//! File Meta Information reduced to what describes the file and names this library as the
//! de-identifying application ([`Deidentifier::deidentify_file`]). With the Clean Structured
//! Content Option, a Content Sequence, an Acquisition Context Sequence and a Specimen Preparation
//! Sequence are cleaned Content Item by Content Item, by the concept names of Table E.3.4-1
//! (§E.3.4). A DICOMDIR is refused, to be rebuilt from the de-identified files. Through the
//! minimal-change edit of `dcmkit::parser` ([`Deidentifier::deidentify_bytes`]), a file is
//! de-identified in place of being rewritten: only the attributes the profile changes change, and
//! every departure from the encoding rules elsewhere is kept byte for byte (of a deflated data
//! set, in the inflated stream: the compressed bytes are the compressor's), while an input whose
//! rest reading cannot see is refused rather than de-identified in part. It draws replacement
//! UIDs, dummies and date shifts from a [`Mapping`] ([`MemoryMapping`] by default), the same
//! original giving the same replacement in every data set of a run, so that instances stay related
//! (PS3.15 §E.1.1). The options that alter pixel data (Clean Pixel Data, Clean Recognizable Visual
//! Features) are not supported: pixel data is never looked at, and a copy that holds some says so
//! in its De-identification Method. A [`PixelDataDeclaration`] tells whether a data set holds
//! some, and what it declares of burned-in annotation and recognizable visual features.
//!
//! ```
//! use dcmkit::deid::{Deidentifier, Options, Profile, ProfileOption};
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::object::Dataset;
//!
//! let mut set = Dataset::new();
//! set.set_uid(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)?;
//! set.set_str(tags::PATIENT_NAME, "Doe^John")?;
//! set.set_str(tags::PATIENT_AGE, "042Y")?;
//! set.set_str(tags::STUDY_DATE, "20240301")?;
//!
//! let options = Options::NONE.with(ProfileOption::RetainPatientCharacteristics);
//! let mut deidentifier = Deidentifier::new(Profile::new(options)?);
//! deidentifier.deidentify(&mut set)?;
//! assert_eq!(set.get(tags::PATIENT_NAME).unwrap().value_len(), 0);
//! assert_eq!(set.get(tags::PATIENT_AGE).unwrap().strings()?, ["042Y"], "retained");
//! assert_eq!(set.get(tags::PATIENT_IDENTITY_REMOVED).unwrap().strings()?, ["YES"]);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The standard's tables are **generated** from the vendored `DocBook` XML of the pinned edition
//! of the standard ([`dictionary::EDITION`]) by `cargo xtask codegen`; nothing in them is
//! hand-maintained. The rows the generator could not read cleanly, and those that differ from
//! the dictionary, are listed with the reason in `src/deid/generated/UNPARSED.md`.
//!
//! The model of the tables follows PS3.15 §E.1.1:
//! - every row of Table E.1-1 is a [`Rule`]: the attributes it applies to (a [`Target`]: one
//!   tag, a repeating group such as `(60xx,3000)`, or the private attributes), whether they are
//!   retired or in a standard composite IOD, the [`Action`] of the Basic Profile, and the action
//!   of each [`ProfileOption`] that changes it;
//! - an [`Action`] is a code of Table E.1-1a (`D`, `Z`, `X`, `K`, `C`, `U`, and the combined
//!   codes such as `X/Z`, which stay combined: which one applies depends on the attribute's type
//!   in the IOD);
//! - [`Options`] is the set of options selected besides the Basic Profile; an option's action
//!   overrides the Basic Profile's ([`Rule::action`], [`action_for`]).
//!
//! Beside it, PS3.15 Table E.3.4-1, the concept names of the Content Items that the Clean
//! Structured Content Option (§E.3.4) acts on: every row is a [`ContentRule`], shaped like a
//! [`Rule`] but for a concept name and a Value Type rather than a tag, found by its coding scheme
//! designator and code value ([`content_rules_for`]; one row per Value Type the table lists the
//! concept for), or listed in the standard's order ([`content_rules`]). A [`Deidentifier`]
//! applies them under that option to the Content Items of those three sequences, the other
//! attributes there by their rows of Table E.1-1.
//!
//! Beside the standard's table stands one of the library's own, of the attributes Table E.1-1
//! does not list and that can identify the patient or lead back to an original instance, such as
//! Patient's Birth Date in Alternative Calendar (0010,0033) and SOP Instance UID of Concatenation
//! Source (0020,0242): every row is an [`AdditionalRule`], an attribute and the [`Rule`] it is
//! treated as ([`additional_rules`], [`additional_rule_for`], [`additional_action_for`]). It is
//! written by hand, each other attribute of the dictionary that could hold as much having been
//! reviewed and left out for a reason. A [`Deidentifier`] applies it by default, and removes the
//! attributes of the standard groups the dictionary does not know; [`Profile::table_only`]
//! switches both off. [`rules`], [`rule_for`] and [`action_for`] tell the standard's table alone.
//!
//! And PS3.15 Table E.3.10-1 "Safe Private Attributes", the sample list of private data
//! elements thought safe that the Retain Safe Private Option (§E.3.10) may retain: every row is
//! a [`SafePrivate`], found by its private creator, group and offset within the creator's block
//! ([`safe_private`], [`safe_private_tag`]; PS3.5 §7.8.1), or listed in the standard's order
//! ([`safe_private_attributes`]).
//!
//! # Examples
//! ```
//! use dcmkit::core::Tag;
//! use dcmkit::deid::{
//!     Action, Options, ProfileOption, action_for, additional_action_for, rule_for,
//! };
//! use dcmkit::dictionary::tags;
//!
//! // Accession Number is replaced with a zero length value by the Basic Profile.
//! assert_eq!(action_for(tags::ACCESSION_NUMBER, Options::NONE), Some(Action::Zero));
//!
//! // Private attributes are removed, unless the Retain Safe Private Option cleans them.
//! let private = Tag::new(0x0009, 0x1001);
//! assert_eq!(action_for(private, Options::NONE), Some(Action::Remove));
//! let safe = Options::NONE.with(ProfileOption::RetainSafePrivate);
//! assert_eq!(action_for(private, safe), Some(Action::Clean));
//!
//! // (6002,3000) is Overlay Data, as (60xx,3000) in the table.
//! let overlay = rule_for(Tag::new(0x6002, 0x3000)).expect("a repeating group");
//! assert_eq!(overlay.name, "Overlay Data");
//!
//! // Attributes the table does not list, such as Pixel Data, have no action here.
//! assert_eq!(action_for(tags::PIXEL_DATA, Options::NONE), None);
//!
//! // Nor has Segment Label, which the library's own table treats as Annotation Group Label.
//! assert_eq!(action_for(tags::SEGMENT_LABEL, Options::NONE), None);
//! assert_eq!(additional_action_for(tags::SEGMENT_LABEL, Options::NONE), Some(Action::Dummy));
//! ```
//!
//! The safe private attributes are found whatever block number a data set assigned to their
//! creator:
//! ```
//! use dcmkit::core::Tag;
//! use dcmkit::deid::safe_private_tag;
//!
//! // (7053,xx00) of "Philips PET Private Group" is the SUV Factor, here in block 0x11.
//! let suv = safe_private_tag("Philips PET Private Group", Tag::new(0x7053, 0x1100))
//!     .expect("in Table E.3.10-1");
//! assert!(suv.meaning.starts_with("SUV Factor"));
//! // Another creator's element at the same tag is not listed.
//! assert!(safe_private_tag("ACME 1.1", Tag::new(0x7053, 0x1100)).is_none());
//! ```
//!
//! [`dictionary::EDITION`]: crate::dictionary::EDITION

mod action;
mod additional;
mod content;
mod dates;
mod deidentify;
mod generated;
mod iod_types;
mod mapping;
mod options;
mod pixel_data;
mod profile;
mod rule;
mod safe_private;

pub use action::Action;
pub use additional::AdditionalRule;
pub use content::{ContentRule, content_rules, content_rules_for};
pub use deidentify::{DeidError, Deidentifier};
pub use mapping::{Mapping, MappingError, MemoryMapping};
pub use options::{Options, ProfileOption};
pub use pixel_data::PixelDataDeclaration;
pub use profile::{Profile, ProfileError};
pub use rule::{Rule, Target};
pub use safe_private::{SafePrivate, safe_private, safe_private_attributes, safe_private_tag};

use crate::core::Tag;

/// Every row of PS3.15 Table E.1-1, in the standard's order (alphabetical by attribute name).
#[must_use]
pub fn rules() -> &'static [Rule] {
    &generated::RULES
}

/// The row of PS3.15 Table E.1-1 for `tag`: the row of that tag, or else, for a private tag, the
/// row of the private attributes, or else the row of a repeating group the tag is in (as
/// `(6002,3000)` is in `(60xx,3000)`). `None` for a tag the table does not list, such as one of
/// the groups 0001, 0003, 0005, 0007 and FFFF, which are not private groups
/// ([`Tag::is_illegal_group`]; [`Deidentifier`] removes those whatever the options).
///
/// # Examples
/// ```
/// use dcmkit::deid::{Action, rule_for};
/// use dcmkit::dictionary::tags;
///
/// let rule = rule_for(tags::PATIENT_NAME).expect("in Table E.1-1");
/// assert_eq!(rule.name, "Patient's Name");
/// assert_eq!(rule.basic, Action::Zero);
/// ```
#[must_use]
pub fn rule_for(tag: Tag) -> Option<&'static Rule> {
    let index = if let Ok(i) = generated::BY_TAG.binary_search_by_key(&tag, |&(t, _)| t) {
        generated::BY_TAG.get(i).map(|&(_, index)| index)
    } else if tag.is_private() {
        generated::PRIVATE
    } else if tag.is_illegal_group() {
        None
    } else {
        generated::PATTERNS.iter().copied().find(|&index| {
            generated::RULES
                .get(usize::from(index))
                .is_some_and(|rule| rule.target.matches(tag))
        })
    };
    index.and_then(|index| generated::RULES.get(usize::from(index)))
}

/// The action for `tag` with the selected `options`: [`Rule::action`] of [`rule_for`]. `None`
/// for a tag the table does not list.
///
/// # Examples
/// ```
/// use dcmkit::deid::{Action, Options, ProfileOption, action_for};
/// use dcmkit::dictionary::tags;
///
/// let options = Options::NONE.with(ProfileOption::RetainPatientCharacteristics);
/// assert_eq!(action_for(tags::PATIENT_AGE, Options::NONE), Some(Action::Remove));
/// assert_eq!(action_for(tags::PATIENT_AGE, options), Some(Action::Keep));
/// ```
#[must_use]
pub fn action_for(tag: Tag, options: Options) -> Option<Action> {
    rule_for(tag).map(|rule| rule.action(options))
}

/// Every row of the library's own table beside Table E.1-1: the attributes the standard's table
/// does not list, and that can identify the patient or lead back to an original instance, each
/// with the row of Table E.1-1 it is treated as. By tag, those of the repeating groups last.
///
/// A [`Deidentifier`] goes by both tables, unless its [`Profile`] is by the standard's alone
/// ([`Profile::table_only`]).
#[must_use]
pub fn additional_rules() -> &'static [AdditionalRule] {
    &additional::ADDITIONAL_RULES
}

/// The row of the library's own table for `tag`: the row of that tag, or the row of a repeating
/// group the tag is in. `None` for a tag it does not list, those of Table E.1-1 among them
/// ([`rule_for`]).
///
/// # Examples
/// ```
/// use dcmkit::deid::{additional_rule_for, rule_for};
/// use dcmkit::dictionary::tags;
///
/// let rule = additional_rule_for(tags::RETRIEVE_URL).expect("in the library's table");
/// assert_eq!(rule.name, "Retrieve URL");
/// assert!(rule_for(tags::RETRIEVE_URL).is_none(), "not in the standard's");
/// assert!(additional_rule_for(tags::PATIENT_NAME).is_none(), "in the standard's");
/// assert!(additional_rule_for(tags::ROWS).is_none(), "in neither: kept");
/// ```
#[must_use]
pub fn additional_rule_for(tag: Tag) -> Option<&'static AdditionalRule> {
    additional::find(tag)
}

/// The action for `tag` with the selected `options` by the library's own table:
/// [`AdditionalRule::action`] of [`additional_rule_for`]. `None` for a tag it does not list.
///
/// For Text Value (0040,A160) this is the action outside the content trees that the Clean
/// Structured Content Option cleans: in a TEXT Content Item there, PS3.15 Table E.3.4-1 decides
/// ([`AdditionalRule`]).
///
/// # Examples
/// ```
/// use dcmkit::deid::{Action, Options, ProfileOption, additional_action_for};
/// use dcmkit::dictionary::tags;
///
/// let options = Options::NONE.with(ProfileOption::RetainDeviceIdentity);
/// assert_eq!(additional_action_for(tags::DEVICE_ID, Options::NONE), Some(Action::Remove));
/// assert_eq!(additional_action_for(tags::DEVICE_ID, options), Some(Action::Keep));
/// ```
#[must_use]
pub fn additional_action_for(tag: Tag, options: Options) -> Option<Action> {
    additional_rule_for(tag).map(|rule| rule.action(options))
}
