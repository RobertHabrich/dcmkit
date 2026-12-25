//! The type of an attribute in the IOD of the instance, for the combined action codes of PS3.15
//! Table E.1-1a (`Z/D`, `X/Z`, …), which choose by it.

use std::collections::HashMap;

use crate::core::Tag;
use crate::iod::{AttributeType, Entry, Iod, Macro};

/// How strictly an IOD requires an attribute (PS3.5 §7.4): Type 1 and 1C need a value, Type 2
/// and 2C need the attribute present, Type 3 is optional. Conditions are not evaluated: a 1C
/// counts as a 1 and a 2C as a 2, which is conformant whether the condition holds or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::deid) enum Requirement {
    /// Type 1 or 1C.
    Value,
    /// Type 2 or 2C.
    Present,
    /// Type 3.
    Optional,
}

impl From<AttributeType> for Requirement {
    fn from(kind: AttributeType) -> Requirement {
        match kind {
            AttributeType::One | AttributeType::OneC => Requirement::Value,
            AttributeType::Two | AttributeType::TwoC => Requirement::Present,
            AttributeType::Three => Requirement::Optional,
        }
    }
}

/// The attributes an IOD defines at one level of a data set: the top level (every module of the
/// IOD), or the items of a sequence (the item rows of that sequence's attribute, wherever along
/// the path the IOD's tables define it). Macro inclusions are expanded.
#[derive(Debug, Default)]
pub(in crate::deid) struct Scope {
    /// Per tag, the strictest requirement among the rows that define it here, and the item rows
    /// of each of those rows.
    attributes: HashMap<Tag, (Requirement, Vec<&'static [Entry]>)>,
}

impl Scope {
    /// The top level of `iod`, or an empty scope without an IOD.
    pub(in crate::deid) fn top(iod: Option<&'static Iod>) -> Scope {
        let lists: Vec<&'static [Entry]> = iod
            .map(|iod| iod.modules.iter().map(|m| m.module.entries).collect())
            .unwrap_or_default();
        Scope::of(&lists)
    }

    /// The items of the sequence `tag` of this scope; empty if the scope does not define it.
    pub(in crate::deid) fn items(&self, tag: Tag) -> Scope {
        self.attributes
            .get(&key(tag))
            .map_or_else(Scope::default, |(_, items)| Scope::of(items))
    }

    /// The strictest requirement this scope has for `tag`; `None` if it does not define it.
    pub(in crate::deid) fn requirement(&self, tag: Tag) -> Option<Requirement> {
        self.attributes.get(&key(tag)).map(|&(r, _)| r)
    }

    /// Each attribute of this scope with its strictest requirement, and what tells the scope of
    /// its items from another: the item rows it is made of.
    #[cfg(test)]
    pub(in crate::deid) fn attributes(
        &self,
    ) -> impl Iterator<Item = (Tag, Requirement, Vec<*const Entry>)> {
        self.attributes
            .iter()
            .map(|(&tag, (r, items))| (tag, *r, items.iter().map(|rows| rows.as_ptr()).collect()))
    }

    fn of(lists: &[&'static [Entry]]) -> Scope {
        let mut scope = Scope::default();
        let mut including = Vec::new();
        for entries in lists {
            scope.add(entries, &mut including);
        }
        scope
    }

    /// Adds the attributes of `entries`, expanding inclusions; `including` holds the macros
    /// being expanded, so that one that includes itself is expanded once on a path.
    fn add(&mut self, entries: &'static [Entry], including: &mut Vec<&'static Macro>) {
        for entry in entries {
            match entry {
                Entry::Attribute(attribute) => {
                    let requirement = Requirement::from(attribute.kind);
                    let (strictest, items) = self
                        .attributes
                        .entry(attribute.tag)
                        .or_insert((requirement, Vec::new()));
                    *strictest = (*strictest).min(requirement);
                    if !attribute.items.is_empty() {
                        items.push(attribute.items);
                    }
                }
                Entry::Include(inclusion) if !including.contains(&inclusion.table) => {
                    let included = inclusion.table;
                    including.push(included);
                    self.add(included.entries, including);
                    including.pop();
                }
                // An inclusion being expanded; the rows that name no single attribute
                // (`Entry::Any`, `Entry::Select`) add no attribute to the scope.
                _ => {}
            }
        }
    }
}

/// The tag the IOD tables name `tag` by: a repeating-group attribute such as `(6002,3000)` by the
/// group's lowest tag, `(6000,3000)`, as the dictionary does (PS3.5 §7.6).
fn key(tag: Tag) -> Tag {
    match crate::dictionary::get(tag) {
        Some(entry) if entry.tag_mask != u32::MAX => entry.tag,
        _ => tag,
    }
}

#[cfg(test)]
mod tests {
    use crate::core::Tag;
    use crate::dictionary::{tags, uids};
    use crate::iod::iod_for_sop_class;

    use super::{Requirement, Scope};

    #[test]
    fn finds_the_type_at_each_level() {
        let ct = Scope::top(iod_for_sop_class(uids::CT_IMAGE_STORAGE));
        assert_eq!(ct.requirement(tags::PATIENT_ID), Some(Requirement::Present));
        assert_eq!(
            ct.requirement(tags::STUDY_INSTANCE_UID),
            Some(Requirement::Value)
        );
        assert_eq!(
            ct.requirement(tags::PATIENT_NAME),
            Some(Requirement::Present)
        );
        assert_eq!(
            ct.requirement(tags::REFERENCED_SOP_INSTANCE_UID),
            None,
            "nested only"
        );
        let referenced = ct.items(tags::REFERENCED_IMAGE_SEQUENCE);
        assert_eq!(
            referenced.requirement(tags::REFERENCED_SOP_INSTANCE_UID),
            Some(Requirement::Value)
        );
        assert_eq!(Scope::top(None).requirement(tags::PATIENT_ID), None);
        assert_eq!(
            ct.items(tags::PATIENT_ID).requirement(tags::PATIENT_ID),
            None
        );
    }

    #[test]
    fn a_repeating_group_is_found_by_its_lowest_tag() {
        let ct = Scope::top(iod_for_sop_class(uids::CT_IMAGE_STORAGE));
        let overlay = ct.requirement(tags::OVERLAY_DATA);
        assert!(overlay.is_some());
        assert_eq!(ct.requirement(Tag::new(0x6002, 0x3000)), overlay);
    }
}
