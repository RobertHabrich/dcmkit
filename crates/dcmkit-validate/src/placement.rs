//! Data elements of group 0002 in the data set (REQ-VAL-0003): "Data Elements with a group of
//! 0002 shall not be used in Data Sets other than within the File Meta Information" (PS3.10
//! §7.1), and "Data Elements with a group of 0000, 0002 and 0006 shall not be present within
//! Sequence Items" (PS3.5 §7.5.1).
//!
//! Every element `(0002,xxxx)` of the data set is a [`Rule::FileMetaElementInDataset`], at any
//! level, once per occurrence: the File Meta Information Group Length (0002,0000), tags the data
//! dictionary does not know and the RTV Meta Information elements included. One at the top level
//! has the clause `PS3.10 §7.1`, one in a sequence item `PS3.5 §7.5.1`. Whatever else the
//! validator checks of the element, its VR, VM and value, it checks as of any other.

use dcmkit_core::Tag;
use dcmkit_dictionary::tags;
use dcmkit_object::Dataset;

use crate::collect::Collector;
use crate::finding::{Finding, PathStep, Rule, TagPath};

/// How deep in sequence items the walk goes, as the VR and VM checks do
/// ([`vr_vm`](crate::vr_vm)): items nested deeper are not checked.
const MAX_DEPTH: usize = 256;

/// The group of the File Meta Information (PS3.10 §7.1), whose elements do not belong in the
/// data set.
pub(crate) const META_GROUP: u16 = tags::FILE_META_INFORMATION_GROUP_LENGTH.group;

/// The clause of a group-0002 element in a sequence item.
const IN_ITEM: &str = "PS3.5 §7.5.1";

/// Collects a finding for each data element of group 0002 in `dataset`, nested items included,
/// until `found` is full.
pub(crate) fn check(dataset: &Dataset<'_>, found: &mut Collector<'_>) {
    walk(dataset, &mut Vec::new(), found);
}

/// Checks the elements of `dataset`, the item `path` leads to, and its items.
fn walk(dataset: &Dataset<'_>, path: &mut Vec<PathStep>, found: &mut Collector<'_>) {
    for element in dataset {
        if found.is_truncated() {
            return;
        }
        if element.tag.group == META_GROUP {
            report(element.tag, path, found);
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

/// Reports the element `tag` of the item `path` leads to, or of the top level.
fn report(tag: Tag, path: &[PathStep], found: &mut Collector<'_>) {
    let what = match dcmkit_dictionary::get(tag).filter(|entry| !entry.name.is_empty()) {
        Some(entry) => format!("{} {tag}", entry.name),
        None => tag.to_string(),
    };
    let (message, clause) = if path.is_empty() {
        (
            format!(
                "{what}, of group 0002, is in the data set: PS3.10 §7.1 allows data elements \
                 of group 0002 only in the File Meta Information"
            ),
            Rule::FileMetaElementInDataset.clause(),
        )
    } else {
        (
            format!(
                "{what}, of group 0002, is in a sequence item, where PS3.5 §7.5.1 forbids \
                 data elements of group 0002"
            ),
            IN_ITEM,
        )
    };
    let path: TagPath = path
        .iter()
        .copied()
        .chain(std::iter::once(PathStep::element(tag)))
        .collect();
    found.push(Finding::new(Rule::FileMetaElementInDataset, path, message).with_clause(clause));
}
