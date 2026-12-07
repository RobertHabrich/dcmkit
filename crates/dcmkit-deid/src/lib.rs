//! De-identification of DICOM data sets: the actions of the Basic Application Level
//! Confidentiality Profile and of its options, PS3.15 Annex E.
//!
//! Part of [dcmkit](https://roberthabrich.github.io/dcmkit/api/dcmkit/), which re-exports it as
//! `dcmkit::deid`. For now the crate holds the profile's tables; applying them to a data set is
//! yet to come.
//!
//! The tables are **generated** from the vendored `DocBook` XML of the pinned edition of the
//! standard ([`dcmkit_dictionary::EDITION`]) by `cargo xtask codegen`; nothing in them is
//! hand-maintained. The rows the generator could not read cleanly, and those that differ from
//! the dictionary, are listed with the reason in `src/generated/UNPARSED.md` of this crate.
//!
//! The model follows PS3.15 §E.1.1:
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
//! # Examples
//! ```
//! use dcmkit_core::Tag;
//! use dcmkit_deid::{Action, Options, ProfileOption, action_for, rule_for};
//! use dcmkit_dictionary::tags;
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
//! ```

mod action;
mod generated;
mod options;
mod rule;

pub use action::Action;
pub use options::{Options, ProfileOption};
pub use rule::{Rule, Target};

use dcmkit_core::Tag;

/// Every row of PS3.15 Table E.1-1, in the standard's order (alphabetical by attribute name).
#[must_use]
pub fn rules() -> &'static [Rule] {
    &generated::RULES
}

/// The row of PS3.15 Table E.1-1 for `tag`: the row of that tag, or else, for a private tag, the
/// row of the private attributes, or else the row of a repeating group the tag is in (as
/// `(6002,3000)` is in `(60xx,3000)`). `None` for a tag the table does not list.
///
/// # Examples
/// ```
/// use dcmkit_deid::{Action, rule_for};
/// use dcmkit_dictionary::tags;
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
/// use dcmkit_deid::{Action, Options, ProfileOption, action_for};
/// use dcmkit_dictionary::tags;
///
/// let options = Options::NONE.with(ProfileOption::RetainPatientCharacteristics);
/// assert_eq!(action_for(tags::PATIENT_AGE, Options::NONE), Some(Action::Remove));
/// assert_eq!(action_for(tags::PATIENT_AGE, options), Some(Action::Keep));
/// ```
#[must_use]
pub fn action_for(tag: Tag, options: Options) -> Option<Action> {
    rule_for(tag).map(|rule| rule.action(options))
}
