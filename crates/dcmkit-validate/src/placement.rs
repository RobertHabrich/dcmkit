//! Data elements of groups the standard keeps out of where they are: "Data Elements with a group
//! of 0002 shall not be used in Data Sets other than within the File Meta Information" (PS3.10
//! §7.1), and "Data Elements with a group of 0000, 0002 and 0006 shall not be present within
//! Sequence Items" (PS3.5 §7.5.1), REQ-VAL-0003.
//!
//! Every element `(0002,xxxx)` at the top level of the data set is a
//! [`Rule::FileMetaElementInDataset`]; every element of group 0000, 0002 or 0006 in a sequence
//! item, at any depth, a [`Rule::ForbiddenGroupInItem`], and only that. Each is reported once per
//! occurrence: Group Lengths, tags the data dictionary does not know and the RTV Meta Information
//! elements included. Groups 0000 and 0006 at the top level are not reported: PS3.3 §C.7.6.27
//! places the Current Frame Functional Groups Sequence (0006,0001) there, and nothing of PS3.5
//! or PS3.10 forbids group 0000 there. Whatever else the validator checks of such an element,
//! its VR, VM and value, it checks as of any other.

use dcmkit_core::Tag;
use dcmkit_dictionary::tags;
use dcmkit_object::Dataset;

use crate::collect::Collector;
use crate::finding::{Finding, Rule};
use dcmkit_object::{PathStep, TagPath};

/// How deep in sequence items the walk goes, as the VR and VM checks do
/// ([`vr_vm`](crate::vr_vm)): items nested deeper are not checked.
const MAX_DEPTH: usize = 256;

/// The group of the File Meta Information (PS3.10 §7.1), whose elements do not belong in the
/// data set.
pub(crate) const META_GROUP: u16 = tags::FILE_META_INFORMATION_GROUP_LENGTH.group;

/// The group of the command elements (PS3.7 Annex E), which belong to the Command Set of a DIMSE
/// message (PS3.7 §6.3), not to a data set.
pub(crate) const COMMAND_GROUP: u16 = tags::COMMAND_GROUP_LENGTH.group;

/// The groups whose elements shall not be in a sequence item (PS3.5 §7.5.1): the command
/// elements of group 0000 (PS3.7), the File Meta Information, group 0002, and the Dynamic RTP
/// Payload elements of group 0006 (PS3.6 Table 9-1).
const NOT_IN_ITEMS: [u16; 3] = [
    COMMAND_GROUP,
    META_GROUP,
    tags::CURRENT_FRAME_FUNCTIONAL_GROUPS_SEQUENCE.group,
];

/// Collects a finding for each data element of group 0002 at the top level of `dataset`, and of
/// group 0000, 0002 or 0006 in its sequence items, until `found` is full.
pub(crate) fn check(dataset: &Dataset<'_>, found: &mut Collector<'_>) {
    walk(dataset, &mut Vec::new(), found);
}

/// Checks the elements of `dataset`, the item `path` leads to, and its items.
fn walk(dataset: &Dataset<'_>, path: &mut Vec<PathStep>, found: &mut Collector<'_>) {
    for element in dataset {
        if found.is_truncated() {
            return;
        }
        let group = element.tag.group;
        if path.is_empty() && group == META_GROUP {
            report_top_level(element.tag, found);
        } else if !path.is_empty() && NOT_IN_ITEMS.contains(&group) {
            report_in_item(element.tag, path, found);
        }
        let Some(items) = element.items() else {
            continue;
        };
        if path.len() >= MAX_DEPTH {
            continue;
        }
        for (index, item) in items.iter().enumerate() {
            if found.is_truncated() {
                return;
            }
            path.push(PathStep::item(element.tag, index));
            walk(item, path, found);
            path.pop();
        }
    }
}

/// The element `tag` for the messages: its name where the data dictionary gives one, and the
/// tag.
fn describe(tag: Tag) -> String {
    match dcmkit_dictionary::get(tag).filter(|entry| !entry.name.is_empty()) {
        Some(entry) => format!("{} {tag}", entry.name),
        None => tag.to_string(),
    }
}

/// Reports the group-0002 element `tag` at the top level of the data set.
fn report_top_level(tag: Tag, found: &mut Collector<'_>) {
    let message = format!(
        "{}, of group 0002, is in the data set: PS3.10 §7.1 allows data elements of group 0002 \
         only in the File Meta Information",
        describe(tag)
    );
    found.push(Finding::new(
        Rule::FileMetaElementInDataset,
        TagPath::element(tag),
        message,
    ));
}

/// Reports the element `tag` of group 0000, 0002 or 0006 in the item `path` leads to.
fn report_in_item(tag: Tag, path: &[PathStep], found: &mut Collector<'_>) {
    let message = format!(
        "{}, of group {:04X}, is in a sequence item, where PS3.5 §7.5.1 forbids data elements of \
         groups 0000, 0002 and 0006",
        describe(tag),
        tag.group
    );
    let path: TagPath = path
        .iter()
        .copied()
        .chain(std::iter::once(PathStep::element(tag)))
        .collect();
    found.push(Finding::new(Rule::ForbiddenGroupInItem, path, message));
}
