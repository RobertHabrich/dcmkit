//! Data elements of groups the standard keeps out of where they are: "Data Elements with a group
//! of 0002 shall not be used in Data Sets other than within the File Meta Information" (PS3.10
//! §7.1), and "Data Elements with a group of 0000, 0002 and 0006 shall not be present within
//! Sequence Items" (PS3.5 §7.5.1), REQ-VAL-0003; and data elements of the groups 0001, 0003,
//! 0005, 0007 and FFFF, which are not private groups (PS3.5 §7.1) and "shall not be used"
//! (PS3.5 §7.8.1), anywhere.
//!
//! Every element `(0002,xxxx)` at the top level of the data set is a
//! [`Rule::FileMetaElementInDataset`]; every element of group 0000, 0002 or 0006 in a sequence
//! item, at any depth, a [`Rule::ForbiddenGroupInItem`], and only that. Each is reported once per
//! occurrence: Group Lengths, tags the data dictionary does not know and the RTV Meta Information
//! elements included. Groups 0000 and 0006 at the top level are not reported: PS3.3 §C.7.6.27
//! places the Current Frame Functional Groups Sequence (0006,0001) there, and nothing of PS3.5
//! or PS3.10 forbids group 0000 there. Whatever else the validator checks of such an element,
//! its VR, VM and value, it checks as of any other.
//!
//! Every element of group 0001, 0003, 0005, 0007 or FFFF, at the top level and in sequence items
//! at any depth, is a [`Rule::IllegalGroup`], reported once per occurrence likewise.

use crate::core::Tag;
use crate::dictionary::tags;
use crate::object::Dataset;

use crate::object::{PathStep, TagPath};
use crate::validate::collect::Collector;
use crate::validate::finding::{Finding, Rule};

/// How deep in sequence items the walk goes, as the VR and VM checks do
/// ([`vr_vm`](crate::validate::vr_vm)): items nested deeper are not checked.
const MAX_DEPTH: usize = 256;

/// The group of the File Meta Information (PS3.10 §7.1), whose elements do not belong in the
/// data set.
pub(in crate::validate) const META_GROUP: u16 = tags::FILE_META_INFORMATION_GROUP_LENGTH.group;

/// The group of the command elements (PS3.7 Annex E), which belong to the Command Set of a DIMSE
/// message (PS3.7 §6.3), not to a data set.
pub(in crate::validate) const COMMAND_GROUP: u16 = tags::COMMAND_GROUP_LENGTH.group;

/// The groups whose elements shall not be in a sequence item (PS3.5 §7.5.1): the command
/// elements of group 0000 (PS3.7), the File Meta Information, group 0002, and the Dynamic RTP
/// Payload elements of group 0006 (PS3.6 Table 9-1).
const NOT_IN_ITEMS: [u16; 3] = [
    COMMAND_GROUP,
    META_GROUP,
    tags::CURRENT_FRAME_FUNCTIONAL_GROUPS_SEQUENCE.group,
];

/// Whether `tag` is an attribute a Standard Extended SOP Class keeps out of private sequences
/// (PS3.5 §7.8.2): Pixel Data, Float Pixel Data, Double Float Pixel Data, Waveform Data, or
/// Overlay Data (60xx,3000) of an even group 6000 to 601E (PS3.5 §7.6).
fn is_bulk_data(tag: Tag) -> bool {
    tag == tags::PIXEL_DATA
        || tag == tags::FLOAT_PIXEL_DATA
        || tag == tags::DOUBLE_FLOAT_PIXEL_DATA
        || tag == tags::WAVEFORM_DATA
        || (tag.element == tags::OVERLAY_DATA.element && tag.group & 0xFFE1 == 0x6000)
}

/// Collects a finding for each data element of group 0002 at the top level of `dataset`, of
/// group 0000, 0002 or 0006 in its sequence items, and of an illegal group anywhere, until
/// `found` is full; where `standard` says the SOP Class of the data set is one the standard
/// defines, also each bulk data element in a private sequence (PS3.5 §7.8.2).
pub(in crate::validate) fn check(
    dataset: &Dataset<'_>,
    standard: Option<&str>,
    found: &mut Collector<'_>,
) {
    let mut walk = Walk {
        standard,
        path: Vec::new(),
        private_depth: 0,
    };
    walk.level(dataset, found);
}

/// The state of the walk through the sequence items.
struct Walk<'a> {
    /// The SOP Class UID of the data set, where it is one the standard defines.
    standard: Option<&'a str>,
    /// The path of the item being checked.
    path: Vec<PathStep>,
    /// How many of the sequences `path` leads through are private.
    private_depth: usize,
}

impl Walk<'_> {
    /// Checks the elements of `dataset`, the item `self.path` leads to, and its items.
    fn level(&mut self, dataset: &Dataset<'_>, found: &mut Collector<'_>) {
        for element in dataset {
            if found.is_truncated() {
                return;
            }
            let group = element.tag.group;
            if self.path.is_empty() && group == META_GROUP {
                report_top_level(element.tag, found);
            } else if !self.path.is_empty() && NOT_IN_ITEMS.contains(&group) {
                report_in_item(element.tag, &self.path, found);
            } else if element.tag.is_illegal_group() {
                report_illegal(element.tag, &self.path, found);
            }
            if let Some(sop_class) = self.standard
                && self.private_depth > 0
                && is_bulk_data(element.tag)
            {
                report_bulk_data(element.tag, sop_class, &self.path, found);
            }
            let Some(items) = element.items() else {
                continue;
            };
            if self.path.len() >= MAX_DEPTH {
                continue;
            }
            let private = element.tag.is_private();
            self.private_depth += usize::from(private);
            for (index, item) in items.iter().enumerate() {
                if found.is_truncated() {
                    break;
                }
                self.path.push(PathStep::item(element.tag, index));
                self.level(item, found);
                self.path.pop();
            }
            self.private_depth -= usize::from(private);
        }
    }
}

/// The element `tag` for the messages: its name where the data dictionary gives one, and the
/// tag.
fn describe(tag: Tag) -> String {
    match crate::dictionary::get(tag).filter(|entry| !entry.name.is_empty()) {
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

/// Reports the element `tag` of an illegal group (PS3.5 §7.1, §7.8.1) in the data set or the
/// item `path` leads to.
fn report_illegal(tag: Tag, path: &[PathStep], found: &mut Collector<'_>) {
    let message = format!(
        "{tag}, of group {:04X}, is in the data set: PS3.5 §7.1 makes the groups 0001, 0003, \
         0005, 0007 and FFFF no private groups, and PS3.5 §7.8.1 says their elements shall not \
         be used",
        tag.group
    );
    let path: TagPath = path
        .iter()
        .copied()
        .chain(std::iter::once(PathStep::element(tag)))
        .collect();
    found.push(Finding::new(Rule::IllegalGroup, path, message));
}

/// Reports the bulk data element `tag` in the item `path` leads to, which is below a private
/// sequence, in a data set of a Standard Extended SOP Class.
fn report_bulk_data(tag: Tag, sop_class: &str, path: &[PathStep], found: &mut Collector<'_>) {
    let message = format!(
        "{} is in an item of a private sequence, or of a standard sequence nested in one, which \
         PS3.5 §7.8.2 does not allow for a Standard Extended SOP Class (SOP Class UID \
         {sop_class})",
        describe(tag)
    );
    let path: TagPath = path
        .iter()
        .copied()
        .chain(std::iter::once(PathStep::element(tag)))
        .collect();
    found.push(Finding::new(Rule::BulkDataInPrivateSequence, path, message));
}
