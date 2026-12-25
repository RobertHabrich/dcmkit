//! The Clean Structured Content Option (PS3.15 §E.3.4): the Content Items of a content tree
//! de-identified by the concept names of Table E.3.4-1.

use crate::core::{Tag, Vr};
use crate::dictionary::sr::ValueType;
use crate::dictionary::tags;
use crate::object::{DataElement, Dataset, Value};

use super::references::Tree;
use super::{DeidError, Run, is_undecoded_sequence, read, set_text};
use crate::deid::iod_types::Scope;
use crate::deid::{Action, ContentRule, Mapping, ProfileOption, content_rules_for};

/// The sequences of content trees the option cleans (PS3.15 §E.3.4): an SR's Content Sequence,
/// and the structured content of other SOP Classes in the Acquisition Context and Specimen
/// Preparation Sequences.
const CLEANED_SEQUENCES: [Tag; 3] = [
    tags::CONTENT_SEQUENCE,
    tags::ACQUISITION_CONTEXT_SEQUENCE,
    tags::SPECIMEN_PREPARATION_SEQUENCE,
];

/// The sequences without a row of Table E.1-1 whose items are Content Items, gone through as
/// content inside a content tree being cleaned: the steps of a Specimen Preparation Sequence
/// item (PS3.3 §C.7.6.22, Table C.7.6.22-1) and the modifiers of a Content Item (PS3.3 §10.2.1,
/// Content Item With Modifiers Macro).
pub(super) const CONTENT_ITEM_SEQUENCES: [Tag; 2] = [
    tags::SPECIMEN_PREPARATION_STEP_CONTENT_ITEM_SEQUENCE,
    tags::CONTENT_ITEM_MODIFIER_SEQUENCE,
];

/// What is done to the value of a Content Item that Table E.3.4-1 lists, a combined code
/// resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentStep {
    /// The Content Item goes, with its children.
    Remove,
    /// The value gets a dummy by Value Type.
    Dummy,
    /// The value stays.
    Keep,
    /// The value is cleaned.
    Clean,
}

/// The step of `action` on a Content Item: an action with a `D` among its alternatives is `D`,
/// one with an `X` or `Z` and no `D` removes the item (an empty value would say nothing either,
/// and the table has no `Z`), `U` is `D` (a dummy UID).
fn content_step(action: Action) -> ContentStep {
    match action {
        Action::Keep => ContentStep::Keep,
        Action::Clean => ContentStep::Clean,
        Action::Remove | Action::Zero | Action::RemoveOrZero | Action::RemoveOrZeroOrUid => {
            ContentStep::Remove
        }
        Action::Dummy
        | Action::RemoveOrDummy
        | Action::ZeroOrDummy
        | Action::RemoveOrZeroOrDummy
        | Action::Uid => ContentStep::Dummy,
    }
}

/// The value attributes of a Content Item of `value_type` that are not sequences (PS3.3
/// §C.17.3.2.1, §C.18, §10.2), which the row of Table E.3.4-1 acts on in place of their own rows of
/// Table E.1-1.
fn value_tags(value_type: ValueType) -> &'static [Tag] {
    match value_type {
        ValueType::Text => &[tags::TEXT_VALUE],
        ValueType::PName => &[tags::PERSON_NAME],
        ValueType::Date => &[tags::DATE],
        ValueType::Time => &[tags::TIME],
        ValueType::DateTime => &[tags::DATE_TIME],
        ValueType::UidRef => &[tags::UID],
        _ => &[],
    }
}

/// The text of `element`, its padding (spaces, and NULLs) removed at both ends; `None` if left
/// unread, or not UTF-8.
fn text<'e>(element: &'e DataElement<'_>) -> Option<&'e str> {
    let bytes = element.value_bytes()?;
    let text = std::str::from_utf8(bytes).ok()?;
    Some(text.trim_matches([' ', '\0']))
}

/// A Value Type (0040,A040) as text: `NUMERIC`, the Content Item Macro's term for `NUM` (PS3.3
/// Table 10-2, as in an Acquisition Context Sequence), is `NUM`.
fn parse_value_type(code: &str) -> Option<ValueType> {
    match code {
        "NUMERIC" => Some(ValueType::Num),
        code => ValueType::from_code(code),
    }
}

/// Whether the Content Item `item` is a TEXT one, whose value its Text Value (0040,A160) is. A Value
/// Type absent or not to be read is none; one left unread fails in [`concept`].
fn is_text(item: &Dataset<'_>) -> bool {
    item.get(tags::VALUE_TYPE)
        .and_then(text)
        .and_then(parse_value_type)
        == Some(ValueType::Text)
}

/// What Table E.3.4-1 says of a Content Item.
#[derive(Debug, Clone, Copy)]
enum Concept {
    /// The row of its concept name and Value Type.
    Listed(&'static ContentRule),
    /// The table does not list it: its concept name, or its Value Type for that concept name.
    Unlisted,
    /// Its concept name cannot be read, or the table lists its concept name but its Value Type
    /// cannot be read: it could be a listed one.
    Unreadable,
}

/// Fails with [`DeidError::Deferred`] if the element `tag` of `dataset` is there but left
/// unread.
fn read_or_fail(dataset: &Dataset<'_>, tag: Tag) -> Result<(), DeidError> {
    match dataset.get(tag) {
        Some(element) if element.is_deferred() => Err(DeidError::Deferred { tag }),
        _ => Ok(()),
    }
}

/// What Table E.3.4-1 says of the Content Item `item`, found by the Code Value (0008,0100) and
/// Coding Scheme Designator (0008,0102) of the first item of its Concept Name Code Sequence
/// (0040,A043), their padding removed, and its Value Type (0040,A040). The Coding Scheme Version
/// (0008,0103) is not compared: the designator identifies the coding scheme as a whole (PS3.3
/// §8.2), and [`content_rules_for`] does not compare the version the table gives either (PS3.16
/// §6.1).
///
/// It fails closed where it cannot tell:
/// - a Value Type, Code Value or Coding Scheme Designator left unread is a
///   [`DeidError::Deferred`], as for any value an action needs;
/// - a Concept Name Code Sequence not read as items (a UN sequence kept as bytes, or left
///   unread), a Code Value or Coding Scheme Designator that is not text, and a concept name the
///   table lists with a Value Type absent, not text or unknown (such as `PROSE`, or `text` in
///   lower case) are [`Concept::Unreadable`].
///
/// A concept name that is absent is [`Concept::Unlisted`]: no Concept Name Code Sequence, one
/// without items, or a code in a Long Code Value (0008,0119) or URN Code Value (0008,0120) only.
fn concept(item: &Dataset<'_>) -> Result<Concept, DeidError> {
    read_or_fail(item, tags::VALUE_TYPE)?;
    let name = match item.get(tags::CONCEPT_NAME_CODE_SEQUENCE).map(|e| &e.value) {
        None => return Ok(Concept::Unlisted),
        Some(Value::Sequence(names)) => match names.first() {
            None => return Ok(Concept::Unlisted),
            Some(name) => name,
        },
        Some(_) => return Ok(Concept::Unreadable),
    };
    read_or_fail(name, tags::CODE_VALUE)?;
    read_or_fail(name, tags::CODING_SCHEME_DESIGNATOR)?;
    let (Some(value), Some(scheme)) = (
        name.get(tags::CODE_VALUE),
        name.get(tags::CODING_SCHEME_DESIGNATOR),
    ) else {
        return Ok(Concept::Unlisted);
    };
    let (Some(value), Some(scheme)) = (text(value), text(scheme)) else {
        return Ok(Concept::Unreadable);
    };
    let rules = content_rules_for(scheme, value);
    if rules.is_empty() {
        return Ok(Concept::Unlisted);
    }
    let Some(value_type) = item
        .get(tags::VALUE_TYPE)
        .and_then(text)
        .and_then(parse_value_type)
    else {
        return Ok(Concept::Unreadable);
    };
    Ok(rules
        .iter()
        .find(|rule| rule.value_type == value_type)
        .map_or(Concept::Unlisted, Concept::Listed))
}

impl<M: Mapping> Run<'_, M> {
    /// Notes that the element `tag` of `dataset`, about to be acted on, is a Content Sequence
    /// (0040,A730) of the content tree being cleaned that was not read as items: whatever
    /// becomes of it, the Content Items it may hold are not the tree's any more.
    pub(super) fn note_unread_content(&mut self, dataset: &Dataset<'_>, tag: Tag) {
        if tag != tags::CONTENT_SEQUENCE {
            return;
        }
        let unread = dataset.get(tag).is_some_and(|element| {
            !matches!(element.value, Value::Sequence(_)) && element.value_len() > 0
        });
        if unread
            && let Some(tree) = &mut self.tree
            && tree.holds_positions(dataset)
        {
            tree.prune();
        }
    }

    /// Whether `C` on the sequence `tag` cleans its content tree by Table E.3.4-1: the Clean
    /// Structured Content Option is selected, and the sequence is one of §E.3.4.
    pub(super) fn cleans_content(&self, tag: Tag) -> bool {
        self.options.contains(ProfileOption::CleanStructuredContent)
            && CLEANED_SEQUENCES.contains(&tag)
    }

    /// The items of the sequence `tag`, each a Content Item de-identified in `scope` by
    /// [`content_item`](Self::content_item), `dummied` as [`level`](Self::level) has it; an item
    /// whose action is `X` is removed from the sequence.
    ///
    /// The outermost Content Sequence (0040,A730) cleaned is a content tree whose root is
    /// `dataset`: once it is cleaned, if it lost Content Items, its by-reference relationships
    /// are repaired ([`Tree::repair`]).
    pub(super) fn content_items(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        scope: &Scope,
        dummied: bool,
    ) -> Result<(), DeidError> {
        let starts = tag == tags::CONTENT_SEQUENCE && self.tree.is_none();
        if starts {
            self.tree = Some(Tree::new(dataset));
        }
        let positions = tag == tags::CONTENT_SEQUENCE
            && self
                .tree
                .as_ref()
                .is_some_and(|tree| tree.holds_positions(dataset));
        self.content_depth = self.content_depth.saturating_add(1);
        let mut result = self.each_content_item(dataset, tag, scope, dummied, positions);
        self.content_depth = self.content_depth.saturating_sub(1);
        if starts && let Some(tree) = self.tree.take() {
            result = result.and_then(|()| tree.repair(dataset));
        }
        result
    }

    /// [`content_items`](Self::content_items); `positions` if the items are Content Items of the
    /// tree, whose removal the tree records.
    fn each_content_item(
        &mut self,
        dataset: &mut Dataset<'_>,
        tag: Tag,
        scope: &Scope,
        dummied: bool,
        positions: bool,
    ) -> Result<(), DeidError> {
        let mut index = 0;
        while let Some(item) = dataset.item_mut(tag, index) {
            if positions && let Some(tree) = &mut self.tree {
                tree.enter(item);
            }
            let outer = std::mem::replace(&mut self.text_item, is_text(item));
            let kept = self.content_item(item, scope, dummied)?;
            self.text_item = outer;
            if positions && let Some(tree) = &mut self.tree {
                tree.leave(kept);
            }
            if kept {
                index += 1;
            } else {
                dataset
                    .remove_item(tag, index)
                    .map_err(|source| DeidError::Set { tag, source })?;
            }
        }
        Ok(())
    }

    /// One Content Item: each attribute by its own row of Table E.1-1, as in a kept sequence,
    /// except that the row of Table E.3.4-1 of its concept name, if the table lists it, decides
    /// its value. Whether the item stays.
    fn content_item(
        &mut self,
        item: &mut Dataset<'_>,
        scope: &Scope,
        dummied: bool,
    ) -> Result<bool, DeidError> {
        let rule = match concept(item)? {
            Concept::Listed(rule) => rule,
            Concept::Unlisted => {
                self.level(item, scope, dummied)?;
                return Ok(true);
            }
            // It could be listed: as in a sequence that is `D`, the Basic Profile's action.
            Concept::Unreadable => {
                self.level(item, scope, true)?;
                return Ok(true);
            }
        };
        let mut step = content_step(rule.action(self.options));
        if step == ContentStep::Clean {
            step = if self.clean_content(item, rule)? {
                ContentStep::Keep
            } else {
                match content_step(rule.basic) {
                    // No row cleans in the Basic Profile; should one, removing is safe.
                    ContentStep::Clean => ContentStep::Remove,
                    basic => basic,
                }
            };
        }
        let value_type = rule.value_type;
        match step {
            ContentStep::Remove => Ok(false),
            // No dummy value: the table gives these no `D`; should a later edition, the item goes.
            ContentStep::Dummy
                if !matches!(
                    value_type,
                    ValueType::Text
                        | ValueType::PName
                        | ValueType::Date
                        | ValueType::Time
                        | ValueType::DateTime
                        | ValueType::UidRef
                        | ValueType::Composite
                        | ValueType::Image
                        | ValueType::Waveform
                ) =>
            {
                Ok(false)
            }
            ContentStep::Dummy if value_type_references(value_type) => {
                let skip = [tags::REFERENCED_SOP_SEQUENCE];
                self.level_except(item, scope, dummied, &skip)?;
                let references = scope.items(tags::REFERENCED_SOP_SEQUENCE);
                self.dummy_references(item, &references, dummied)?;
                Ok(true)
            }
            ContentStep::Dummy => {
                self.level_except(item, scope, dummied, value_tags(value_type))?;
                self.dummy_value(item, value_type)?;
                Ok(true)
            }
            // A cleaned value is in place already.
            ContentStep::Keep | ContentStep::Clean => {
                self.level_except(item, scope, dummied, value_tags(value_type))?;
                Ok(true)
            }
        }
    }

    /// `C` on the value of `item`, a Content Item of the row `rule`: with the option that gave
    /// the `C` Retain Longitudinal Temporal Information With Modified Dates, a DATE or DATETIME
    /// moved by the patient's shift and a TIME kept; with another, a TEXT cleaned by
    /// [`Mapping::clean`]. Whether the value is done: `false` where nothing cleans it, for the
    /// row's Basic Profile action to apply. An absent value is done.
    fn clean_content(
        &mut self,
        item: &mut Dataset<'_>,
        rule: &ContentRule,
    ) -> Result<bool, DeidError> {
        let by_dates = rule
            .options
            .iter()
            .find(|(option, _)| self.options.contains(*option))
            .is_some_and(|&(option, action)| {
                option == ProfileOption::RetainLongitudinalModifiedDates && action == Action::Clean
            });
        let (tag, vr) = match (rule.value_type, by_dates) {
            (ValueType::Time, true) => return Ok(true),
            (ValueType::Date, true) => (tags::DATE, Vr::Da),
            (ValueType::DateTime, true) => (tags::DATE_TIME, Vr::Dt),
            (ValueType::Text, false) => (tags::TEXT_VALUE, Vr::Ut),
            _ => return Ok(false),
        };
        if item.get(tag).is_none() {
            return Ok(true);
        }
        let value = read(item, tag)?;
        let cleaned = if by_dates {
            self.shifted(tag, vr, &value)?
        } else {
            self.mapping
                .clean(tag, vr, &value)
                .map_err(|source| DeidError::Mapping { tag, source })?
                .map(|value| vec![value])
        };
        match cleaned {
            Some(values) => {
                set_text(item, tag, vr, &values)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `D` on the value of `item`, of `value_type`, one with a value element: a dummy of the
    /// value's VR, as [`dummy`](Self::dummy) and [`uid`](Self::uid) give it. An absent value stays
    /// absent.
    fn dummy_value(
        &mut self,
        item: &mut Dataset<'_>,
        value_type: ValueType,
    ) -> Result<(), DeidError> {
        let (tag, vr) = match value_type {
            ValueType::Text => (tags::TEXT_VALUE, Vr::Ut),
            ValueType::PName => (tags::PERSON_NAME, Vr::Pn),
            ValueType::Date => (tags::DATE, Vr::Da),
            ValueType::Time => (tags::TIME, Vr::Tm),
            ValueType::DateTime => (tags::DATE_TIME, Vr::Dt),
            ValueType::UidRef => (tags::UID, Vr::Ui),
            _ => return Ok(()),
        };
        if item.get(tag).is_none() {
            return Ok(());
        }
        self.dummy(item, tag, vr)
    }

    /// `D` on a COMPOSITE, IMAGE or WAVEFORM `item`: its Referenced SOP Sequence (0008,1199)
    /// stays, each Referenced SOP Instance UID (0008,1155) in its items replaced through
    /// [`Mapping::uid`], so that the reference stays consistent with the rest of the run, and
    /// every other attribute there by its own row (a class UID kept). A sequence not read as
    /// items is removed, as everywhere.
    fn dummy_references(
        &mut self,
        item: &mut Dataset<'_>,
        scope: &Scope,
        dummied: bool,
    ) -> Result<(), DeidError> {
        let tag = tags::REFERENCED_SOP_SEQUENCE;
        let count = match item.get(tag) {
            None => return Ok(()),
            Some(element) if is_undecoded_sequence(element) => {
                item.remove(tag);
                return Ok(());
            }
            Some(DataElement {
                value: Value::Sequence(items),
                ..
            }) => items.len(),
            // Bytes under a tag the dictionary does not read as a sequence: nothing to keep.
            Some(_) => {
                item.remove(tag);
                return Ok(());
            }
        };
        let instance = tags::REFERENCED_SOP_INSTANCE_UID;
        let outer = std::mem::replace(&mut self.text_item, false);
        for index in 0..count {
            if let Some(reference) = item.item_mut(tag, index) {
                self.level_except(reference, scope, dummied, &[instance])?;
                self.uid(reference, instance)?;
            }
        }
        self.text_item = outer;
        Ok(())
    }
}

/// Whether a Content Item of `value_type` holds its value as a reference to an instance: in a
/// Referenced SOP Sequence (0008,1199) (PS3.3 §C.18.3 to §C.18.5, §10.2).
fn value_type_references(value_type: ValueType) -> bool {
    matches!(
        value_type,
        ValueType::Composite | ValueType::Image | ValueType::Waveform
    )
}
