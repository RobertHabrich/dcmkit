//! Attribute presence by type (REQ-VAL-0003, PS3.5 §7.4) in the modules of an IOD (PS3.3 §A.1.3).
//!
//! Which modules are checked:
//! - a Mandatory module always (PS3.3 §A.1.3.1);
//! - a Conditional or User Option module when it is present (§A.1.3.2, §A.1.3.3). Whether a
//!   Conditional module is *required* depends on its condition, which is the standard's text and
//!   not evaluated here: an absent one is reported as [`Rule::UnverifiedModuleCondition`], an
//!   absent User Option module is not reported.
//!
//! A Conditional or User Option module **counts as present** when at least one of its top-level
//! attributes (macro inclusions expanded, outside any sequence item) is in the data set and no
//! Mandatory module of the same IOD lists that attribute at its top level too. An attribute both
//! share, such as one of the General Image Module's that a modality module repeats, says nothing
//! about the optional module.
//!
//! In a checked module, by type (PS3.5 §7.4):
//! - Type 1 absent: [`Rule::TypeOneAbsent`]; present without a value: [`Rule::TypeOneEmpty`].
//!   Without a value is zero length, a sequence without an item, and, as the notes of §7.4.1
//!   have it, a character string of padding alone, of value delimiters (`\`) alone, or a PN of
//!   component and component group delimiters (`^`, `=`) and spaces alone;
//! - Type 2 absent: [`Rule::TypeTwoAbsent`];
//! - Type 1C and 2C absent: [`Rule::UnverifiedCondition`], the condition not being evaluated; a
//!   Type 1C present without a value: [`Rule::TypeOneEmpty`], since a Type 1C attribute, when
//!   present, needs a value (§7.4.2); present otherwise, nothing;
//! - Type 3: nothing.
//!
//! The items of a sequence that is present are checked against the rows of the table that
//! describe them, recursively, whatever the sequence's own type (§7.4.6).
//!
//! An attribute some modules of the IOD list more than once (the same attribute in two modules,
//! or one sequence whose items two modules describe) is reported once per path. That is a policy
//! of this validator, not a rule of the standard: the strictest finding wins (the most serious,
//! and of equal severities the rule with the lowest number, Type 1 before Type 2), in the place
//! of the first finding about the attribute.
//!
//! The walk checks the values of the attributes it meets against their rows' Enumerated Values and
//! Defined Terms too ([`enumerated`](crate::enumerated), REQ-VAL-0006), once the walk of the module
//! is done: an attribute two rows of the module describe in the same data set or item is one of
//! alternatives the tables do not keep the conditions of (#248), whose value need be in the lists
//! of one row only. A Conditional or User Option module that counts as present only by attributes
//! other modules of the IOD list too has its values not checked: the Floating Point and the Double
//! Floating Point Image Pixel Modules (PS3.3 §C.7.6.24, §C.7.6.25) share Bits Allocated, and only
//! the one whose Pixel Data is there applies. The policy leaves some lists of present modules
//! unchecked too, where every attribute of the module that has lists is one another module of the
//! IOD lists as well: Filter Type (0018,1160) of the X-Ray Filtration Module in the DX, MG and
//! IO IODs; the lists of the RT Beams and RT Ion Beams Modules that their Salvage Record
//! modules repeat; Mask Selection Mode (0028,9454); and Contrast/Bolus Ingredient Opaque
//! (0018,9425) in the Legacy Converted Enhanced CT and MR Image IODs.
//!
//! A repeating-group attribute, such as Overlay Rows `(60xx,0010)` (PS3.5 §7.6), is checked in
//! every group of the range that the data set holds an element of: a module of such attributes is
//! checked once per overlay.

use std::collections::{BTreeSet, HashMap, HashSet};

use dcmkit_core::{CharacterRepertoire, Tag, Vr};
use dcmkit_iod::{Attribute, AttributeType, Entry, Iod, Macro, Module, Usage, ValueSet};
use dcmkit_object::{DataElement, Dataset, split_values};

use crate::collect::{AttributeKey, Collector};
use crate::enumerated::{self, Breach};
use crate::finding::{Finding, PathStep, Rule, TagPath};

/// How deep in sequence items the walk goes: as deep as the parser reads
/// (`dcmkit_parser::TokenReader::MAX_DEPTH`). Items nested deeper, which only a data set built in
/// memory can have, are not checked, so that the walk's recursion stays bounded.
const MAX_DEPTH: usize = 256;

/// Collects the findings about attribute and module presence in `dataset` against `iod`, until
/// `found` is full.
pub(crate) fn check(dataset: &Dataset<'_>, iod: &'static Iod, found: &mut Collector) {
    let mandatory: HashSet<Tag> = iod
        .modules
        .iter()
        .filter(|row| row.usage == Usage::Mandatory)
        .flat_map(|row| row.module.flatten())
        .filter(|flat| flat.depth == 0)
        .map(|flat| flat.attribute.tag)
        .collect();
    // How many modules of the IOD list each attribute at their top level.
    let mut listed: HashMap<Tag, usize> = HashMap::new();
    for row in iod.modules {
        let tags: HashSet<Tag> = top_level(row.module).collect();
        for tag in tags {
            *listed.entry(tag).or_default() += 1;
        }
    }
    for row in iod.modules {
        if found.is_truncated() {
            return;
        }
        let module = row.module;
        match row.usage {
            Usage::Mandatory => {}
            Usage::Conditional(condition) => {
                if !is_present(module, &mandatory, dataset) {
                    let message = format!(
                        "The {} (PS3.3 §{}), Conditional in the {}, is absent; its condition was \
                         not evaluated: {condition}",
                        module.name, module.section, iod.name
                    );
                    found.push(
                        Finding::new(Rule::UnverifiedModuleCondition, TagPath::root(), message)
                            .in_module(module),
                    );
                    continue;
                }
            }
            Usage::UserOption => {
                if !is_present(module, &mandatory, dataset) {
                    continue;
                }
            }
        }
        // A Conditional or User Option module that holds no attribute of its own may count as
        // present for attributes it shares with other optional modules alone, such as the
        // Floating Point and the Double Floating Point Image Pixel Modules: its value lists are
        // checked only when it holds one (see the module documentation above).
        let values = row.usage == Usage::Mandatory
            || top_level(module).any(|tag| listed.get(&tag) == Some(&1) && holds(dataset, tag));
        for delta in group_deltas(module, dataset) {
            let mut walk = Walk {
                found: &mut *found,
                module,
                items: Vec::new(),
                values,
                pending: Vec::new(),
            };
            walk.entries(module.entries, dataset, delta, None, &mut Vec::new());
            walk.flush_values();
        }
    }
}

/// The walk of one module's table over a data set, whose elements borrow for `'d`.
struct Walk<'f, 'd, 'a> {
    found: &'f mut Collector,
    module: &'static Module,
    /// The items the walk is in, outermost first: the sequence's tag, the item's index, and the
    /// item's number in the collector once a finding needed it.
    items: Vec<(Tag, usize, Option<u32>)>,
    /// Whether the values are checked against the module's value lists.
    values: bool,
    /// The elements met whose rows have value lists, checked once the walk is done.
    pending: Vec<Pending<'d, 'a>>,
}

/// An element of the data set that a row with value lists describes.
struct Pending<'d, 'a> {
    key: AttributeKey,
    tag: Tag,
    element: &'d DataElement<'a>,
    lists: &'static [ValueSet],
    /// The macro whose row it is, `None` for the module's.
    from: Option<&'static Macro>,
    path: Vec<PathStep>,
}

impl<'d, 'a> Walk<'_, 'd, 'a> {
    /// Checks `dataset`, the item that `self.items` leads to, against `entries`, the rows of the
    /// macro `from` (`None`: of the module). `delta` is added to the group of repeating-group
    /// attributes; `included` the macros being expanded at this level, whose inclusion inside
    /// themselves is skipped.
    fn entries(
        &mut self,
        entries: &'static [Entry],
        dataset: &'d Dataset<'a>,
        delta: u16,
        from: Option<&'static Macro>,
        included: &mut Vec<&'static Macro>,
    ) {
        for entry in entries {
            if self.found.is_truncated() {
                return;
            }
            match entry {
                Entry::Attribute(attribute) => self.attribute(attribute, dataset, delta, from),
                Entry::Include(table) => {
                    if included.contains(table) {
                        continue;
                    }
                    // Deferred (#248): an inclusion with a condition of its own ("Include … if and
                    // only if Value Type (0040,A040) is CODE", PS3.3 Table C.17-5) has lost it in
                    // the tables, so its attributes are checked as if it held: SR content items
                    // get findings for the attributes of value types they are not.
                    included.push(table);
                    self.entries(table.entries, dataset, delta, Some(table), included);
                    included.pop();
                }
            }
        }
    }

    /// Checks one attribute of `dataset`, a row of the macro `from` (`None`: of the module): its
    /// presence, its values against the row's value lists, and the items of the sequence it is,
    /// if it is one.
    fn attribute(
        &mut self,
        attribute: &'static Attribute,
        dataset: &'d Dataset<'a>,
        delta: u16,
        from: Option<&'static Macro>,
    ) {
        let tag = in_group(attribute.tag, delta);
        let element = dataset.get(tag);
        let rule = match (attribute.kind, element) {
            (AttributeType::One, None) => Some(Rule::TypeOneAbsent),
            (AttributeType::Two, None) => Some(Rule::TypeTwoAbsent),
            (AttributeType::OneC | AttributeType::TwoC, None) => Some(Rule::UnverifiedCondition),
            (AttributeType::One | AttributeType::OneC, Some(element)) if is_empty(element) => {
                Some(Rule::TypeOneEmpty)
            }
            _ => None,
        };
        if let Some(rule) = rule {
            let key = (self.item_number(), tag);
            let module = self.module;
            let items = &self.items;
            self.found.attribute(
                key,
                rule,
                module,
                || message(module, rule, attribute, tag, element),
                || {
                    items
                        .iter()
                        .map(|&(sequence, index, _)| PathStep::item(sequence, index))
                        .chain(std::iter::once(PathStep::element(tag)))
                        .collect()
                },
            );
        }

        if let Some(element) = element {
            self.values(attribute, tag, element, from);
        }

        let Some(sequence) = element.and_then(DataElement::items) else {
            return;
        };
        if attribute.items.is_empty() || self.items.len() >= MAX_DEPTH {
            return;
        }
        for (index, item) in sequence.iter().enumerate() {
            if self.found.is_truncated() {
                return;
            }
            self.items.push((tag, index, None));
            // Repeating groups are top-level; macros expanded around the sequence start over in
            // its items, where a recursive macro (the content tree of an SR) goes on.
            self.entries(attribute.items, item, 0, from, &mut Vec::new());
            self.items.pop();
        }
    }

    /// Keeps `element`, the attribute `attribute` at `tag`, a row of the macro `from` or of the
    /// module, to check its values against the row's lists once the walk is done
    /// ([`flush_values`](Self::flush_values)).
    fn values(
        &mut self,
        attribute: &'static Attribute,
        tag: Tag,
        element: &'d DataElement<'a>,
        from: Option<&'static Macro>,
    ) {
        if !self.values || attribute.values.is_empty() {
            return;
        }
        let key = (self.item_number(), tag);
        let path = self
            .items
            .iter()
            .map(|&(sequence, index, _)| PathStep::item(sequence, index))
            .chain(std::iter::once(PathStep::element(tag)))
            .collect();
        self.pending.push(Pending {
            key,
            tag,
            element,
            lists: attribute.values,
            from,
            path,
        });
    }

    /// Checks the values of the elements kept by [`values`](Self::values) (REQ-VAL-0006).
    ///
    /// An element that several rows of the module's walk describe in the same data set or item
    /// is one the table lists more than once at one level, which it does only for alternatives
    /// whose conditions the tables do not keep (the macros of the value types of an SR content
    /// item, PS3.3 Table C.17-5; #248): a rule is reported only if the values breach it against
    /// the lists of each such row, about the first.
    fn flush_values(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        // The rows of each element, grouped in one pass, in the order the elements were met.
        let mut groups: Vec<(AttributeKey, Vec<&Pending<'_, '_>>)> = Vec::new();
        let mut by_key: HashMap<AttributeKey, usize> = HashMap::new();
        for entry in &pending {
            let index = *by_key.entry(entry.key).or_insert_with(|| {
                groups.push((entry.key, Vec::new()));
                groups.len() - 1
            });
            if let Some((_, rows)) = groups.get_mut(index) {
                rows.push(entry);
            }
        }
        let module = self.module;
        for (key, rows) in groups {
            let breaches: Vec<Vec<Breach>> = rows
                .iter()
                .map(|row| {
                    let owner = match row.from {
                        Some(table) => format!("the {} (PS3.3 Table {})", table.name, table.table),
                        None => format!("the {} (PS3.3 §{})", module.name, module.section),
                    };
                    enumerated::breaches(row.tag, row.element, row.lists, &owner)
                })
                .collect();
            let Some((first, others)) = breaches.split_first() else {
                continue;
            };
            let Some(row) = rows.first() else {
                continue;
            };
            for breach in first {
                if !others
                    .iter()
                    .all(|other| other.iter().any(|b| b.rule == breach.rule))
                {
                    continue;
                }
                let what = describe(row.tag);
                self.found.value(
                    key,
                    breach.rule,
                    module,
                    || match breach.count {
                        0 | 1 => format!("{what}: {}", breach.message),
                        2 => format!("{what}: {}; and 1 more value", breach.message),
                        more => format!("{what}: {}; and {} more values", breach.message, more - 1),
                    },
                    || row.path.iter().copied().collect(),
                );
            }
        }
    }

    /// The collector's number of the item the walk is in, `None` at the top level: each item of
    /// the chain is numbered once, the first time a finding is in it or below it.
    fn item_number(&mut self) -> Option<u32> {
        let mut parent = None;
        for (sequence, index, number) in &mut self.items {
            let item = *number.get_or_insert_with(|| self.found.item(parent, *sequence, *index));
            parent = Some(item);
        }
        parent
    }
}

/// The message of a finding of `rule` about `attribute` of `module`, at `tag`.
fn message(
    module: &Module,
    rule: Rule,
    attribute: &Attribute,
    tag: Tag,
    element: Option<&DataElement<'_>>,
) -> String {
    let what = format!(
        "{}, Type {} in the {},",
        describe(tag),
        attribute.kind,
        module.name
    );
    match rule {
        Rule::TypeOneEmpty => {
            let empty = element
                .and_then(emptiness)
                .unwrap_or("is present without a value");
            if attribute.kind == AttributeType::OneC {
                format!("{what} {empty}: a Type 1C attribute, when present, needs a value")
            } else {
                format!("{what} {empty}")
            }
        }
        Rule::UnverifiedCondition => match attribute.condition {
            Some(condition) => {
                format!("{what} is absent; its condition was not evaluated: {condition}")
            }
            None => format!(
                "{what} is absent; its condition, which the tables do not give, was not \
                 evaluated"
            ),
        },
        _ => format!("{what} is absent"),
    }
}

/// The attribute's name and tag, e.g. `"Patient's Name (0010,0010)"`, or the tag alone.
fn describe(tag: Tag) -> String {
    match dcmkit_dictionary::get(tag).filter(|entry| !entry.name.is_empty()) {
        Some(entry) => format!("{} {tag}", entry.name),
        None => tag.to_string(),
    }
}

/// Whether a present element has no value ([`emptiness`]).
fn is_empty(element: &DataElement<'_>) -> bool {
    emptiness(element).is_some()
}

/// How a present element has no value, for a message, or `None` if it has one (PS3.5 §7.4.1
/// and its notes): zero length; a sequence without items; or a character string of padding
/// alone, of value delimiters (`\`) alone, or, for a PN, of component and component group
/// delimiters (`^`, `=`) and spaces alone. The length of a value left unread counts, its bytes
/// not being known.
///
/// Padding is what [`split_values`] strips: trailing SPACEs, and for UI NULL. NULL at the end of
/// a value field of another VR counts as padding too: an ACR-NEMA form the value checks report
/// as [`Rule::LegacyForm`] and otherwise treat as the standard's.
fn emptiness(element: &DataElement<'_>) -> Option<&'static str> {
    if let Some(items) = element.items() {
        return items.is_empty().then_some("is a sequence without items");
    }
    if element.value_len() == 0 {
        return Some("is present with zero length");
    }
    let vr = element.vr;
    let bytes = element.value_bytes()?;
    if vr.repertoire() == CharacterRepertoire::NotApplicable {
        return None;
    }
    let end = bytes
        .iter()
        .rposition(|&byte| byte != 0 && byte != b' ')
        .map_or(0, |at| at + 1);
    let field = bytes.get(..end).unwrap_or(bytes);
    let values = split_values(vr, field)?;
    if values.is_empty() {
        return Some(if field.contains(&b'\\') {
            "has value delimiters (\\) alone, which is no value (PS3.5 §6.4)"
        } else {
            "has padding alone, which is no value"
        });
    }
    // Delimiters and spaces are ASCII, which is the same in every character set: a value of
    // them alone has no byte of a multi-byte character.
    let delimiters_alone =
        |value: &[u8]| value.iter().all(|&byte| matches!(byte, b'^' | b'=' | b' '));
    (vr == Vr::Pn && values.iter().all(|value| delimiters_alone(value)))
        .then_some("has PN component and component group delimiters (^, =) alone, which is no name")
}

/// The mask of the repeating group `tag` is the lowest tag of, as the tables give such an
/// attribute (`(6000,0010)` for Overlay Rows `(60xx,0010)`), or `None` for any other tag.
fn repeating_mask(tag: Tag) -> Option<u32> {
    dcmkit_dictionary::get(tag)
        .filter(|entry| entry.is_repeating() && entry.tag == tag)
        .map(|entry| entry.tag_mask)
}

/// Whether `element_tag` is in the repeating group whose lowest tag is `tag`, with `mask`.
fn in_repeating_group(element_tag: Tag, tag: Tag, mask: u32) -> bool {
    !element_tag.is_private() && element_tag.as_u32() & mask == tag.as_u32()
}

/// `tag` moved `delta` groups up if it is the lowest tag of a repeating group, else `tag`.
fn in_group(tag: Tag, delta: u16) -> Tag {
    if delta == 0 || repeating_mask(tag).is_none() {
        return tag;
    }
    tag.group
        .checked_add(delta)
        .map_or(tag, |group| Tag::new(group, tag.element))
}

/// The group offsets to check the module at: one per repeating group of its attributes that the
/// data set holds an element of, e.g. `0` and `2` for overlays in groups 6000 and 6002; `0` alone
/// for a module without repeating-group attributes, or none of them present.
fn group_deltas(module: &'static Module, dataset: &Dataset<'_>) -> BTreeSet<u16> {
    let patterns: Vec<(Tag, u32)> = module
        .flatten()
        .filter(|flat| flat.depth == 0)
        .filter_map(|flat| {
            let tag = flat.attribute.tag;
            repeating_mask(tag).map(|mask| (tag, mask))
        })
        .collect();
    let mut deltas: BTreeSet<u16> = if patterns.is_empty() {
        BTreeSet::new()
    } else {
        dataset
            .iter()
            .filter_map(|element| {
                patterns
                    .iter()
                    .find(|&&(tag, mask)| in_repeating_group(element.tag, tag, mask))
                    .map(|&(tag, _)| element.tag.group.wrapping_sub(tag.group))
            })
            .collect()
    };
    if deltas.is_empty() {
        deltas.insert(0);
    }
    deltas
}

/// The tags of the attributes at the top level of `module`, macro inclusions expanded.
fn top_level(module: &'static Module) -> impl Iterator<Item = Tag> {
    module
        .flatten()
        .filter(|flat| flat.depth == 0)
        .map(|flat| flat.attribute.tag)
}

/// Whether `dataset` holds the attribute `tag`: for a repeating-group attribute, in any group of
/// its range.
fn holds(dataset: &Dataset<'_>, tag: Tag) -> bool {
    match repeating_mask(tag) {
        Some(mask) => dataset
            .iter()
            .any(|element| in_repeating_group(element.tag, tag, mask)),
        None => dataset.get(tag).is_some(),
    }
}

/// Whether the module counts as present in `dataset` (see the module documentation):
/// `mandatory` holds the top-level tags of the IOD's Mandatory modules.
fn is_present(module: &'static Module, mandatory: &HashSet<Tag>, dataset: &Dataset<'_>) -> bool {
    top_level(module)
        .filter(|tag| !mandatory.contains(tag))
        .any(|tag| holds(dataset, tag))
}
