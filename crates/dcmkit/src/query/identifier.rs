//! A query: a model, a level and keys, read from and written to an Identifier.

use crate::core::{Tag, Uid, Vr};
use crate::dictionary::tags;
use crate::object::{DataElement, Dataset, SpecificCharacterSet, UtcOffset, Value};

use crate::query::error::{QueryError, ValueProblem};
use crate::query::key::{
    Key, KeyValue, Matching, allows_wild_card, is_key_tag, is_temporal, is_text, split_range, trim,
};
use crate::query::{Level, Model};

/// A query of a Query/Retrieve Information Model: its level and its keys (PS3.4 §C.4.1.1.3.1).
///
/// The SCP side reads one from the Identifier of a C-FIND request with
/// [`from_identifier`](Query::from_identifier), which checks the hierarchical rules of the
/// baseline behavior (PS3.4 §C.4.1.2.1); the SCU side builds one with [`new`](Query::new) and
/// [`with_key`](Query::with_key) and writes the Identifier with
/// [`to_identifier`](Query::to_identifier). [`matches`](Query::matches) and
/// [`response`](Query::response) apply it to a data set.
///
/// The keys are held by tag, ascending, one per tag, as an Identifier holds them. Apart from
/// them the query holds the attributes of an Identifier that are no keys (PS3.4
/// §C.4.1.1.3.1): its Specific Character Set (0008,0005), and Timezone Offset From UTC
/// (0008,0201) and Query/Retrieve View (0008,0053), whose roles need Extended Negotiation
/// (timezone query adjustment, Enhanced Multi-Frame Image Conversion) and which are carried, not
/// acted on.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
///
/// let query = Query::new(Model::StudyRoot, Level::Study)
///     .with_key(Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard("DOE^*".into()))?)
///     .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?);
/// let identifier = query.to_identifier()?;
/// assert_eq!(Query::from_identifier(Model::StudyRoot, &identifier)?, query);
/// # Ok::<(), dcmkit::query::QueryError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    model: Model,
    level: Level,
    character_set: SpecificCharacterSet,
    timezone_offset: Option<UtcOffset>,
    view: Option<View>,
    keys: Vec<Key>,
}

/// A value of Query/Retrieve View (0008,0053) (PS3.4 §C.4.1.2.2.2): the view of the instances
/// a query asks for under Enhanced Multi-Frame Image Conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum View {
    /// `CLASSIC`: Classic single frame instances, converted from Enhanced multi-frame ones if
    /// required.
    Classic,
    /// `ENHANCED`: Enhanced multi-frame instances, converted from Classic single frame ones if
    /// required.
    Enhanced,
}

impl View {
    /// The value in Query/Retrieve View (0008,0053): `CLASSIC` or `ENHANCED`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            View::Classic => "CLASSIC",
            View::Enhanced => "ENHANCED",
        }
    }

    /// The view whose value is `code`, matched exactly (padding stripped already).
    #[must_use]
    pub fn from_code(code: &str) -> Option<View> {
        [View::Classic, View::Enhanced]
            .into_iter()
            .find(|view| view.as_str() == code)
    }
}

impl Query {
    /// A query of `level` in `model` with no keys, in the default character repertoire.
    ///
    /// Nothing is checked until the query is written or read back: see
    /// [`validate`](Query::validate).
    #[must_use]
    pub fn new(model: Model, level: Level) -> Query {
        Query {
            model,
            level,
            character_set: SpecificCharacterSet::Default,
            timezone_offset: None,
            view: None,
            keys: Vec::new(),
        }
    }

    /// The query with `key` added, replacing a key of the same tag.
    #[must_use]
    pub fn with_key(mut self, key: Key) -> Query {
        match self.keys.binary_search_by_key(&key.tag(), Key::tag) {
            Ok(at) => self.keys[at] = key,
            Err(at) => self.keys.insert(at, key),
        }
        self
    }

    /// The query with `character_set` as its Specific Character Set (0008,0005), the one its
    /// Identifier is written in.
    #[must_use]
    pub fn with_character_set(mut self, character_set: SpecificCharacterSet) -> Query {
        self.character_set = character_set;
        self
    }

    /// The query with `offset` as its Timezone Offset From UTC (0008,0201), which an SCU sends
    /// when timezone query adjustment was negotiated (PS3.4 §C.2.2.2). It is never matched.
    #[must_use]
    pub fn with_timezone_offset(mut self, offset: UtcOffset) -> Query {
        self.timezone_offset = Some(offset);
        self
    }

    /// The query with `view` as its Query/Retrieve View (0008,0053), which an SCU sends when
    /// Enhanced Multi-Frame Image Conversion was negotiated (PS3.4 §C.4.1.2.2.2). It is never
    /// matched.
    #[must_use]
    pub fn with_view(mut self, view: View) -> Query {
        self.view = Some(view);
        self
    }

    /// The Timezone Offset From UTC (0008,0201) of the Identifier, if it has one.
    #[must_use]
    pub fn timezone_offset(&self) -> Option<UtcOffset> {
        self.timezone_offset
    }

    /// The Query/Retrieve View (0008,0053) of the Identifier, if it has one.
    #[must_use]
    pub fn view(&self) -> Option<View> {
        self.view
    }

    /// The model.
    #[must_use]
    pub fn model(&self) -> Model {
        self.model
    }

    /// The level.
    #[must_use]
    pub fn level(&self) -> Level {
        self.level
    }

    /// The Specific Character Set the Identifier was, or is to be, written in.
    #[must_use]
    pub fn character_set(&self) -> SpecificCharacterSet {
        self.character_set
    }

    /// The keys, by tag.
    #[must_use]
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    /// The key of `tag`, if the query has one.
    #[must_use]
    pub fn key(&self, tag: Tag) -> Option<&Key> {
        self.keys
            .binary_search_by_key(&tag, Key::tag)
            .ok()
            .and_then(|at| self.keys.get(at))
    }

    /// Reads the Identifier of a C-FIND request of `model` (PS3.4 §C.4.1.1.3.1) as a query.
    ///
    /// The level is Query/Retrieve Level (0008,0052). Specific Character Set (0008,0005) tells how
    /// the text of the keys is encoded and is never matched (PS3.4 §C.2.2.2); Timezone Offset
    /// From UTC (0008,0201) and Query/Retrieve View (0008,0053) are read as the query's own (an
    /// empty one as none) and are never matched either. Every other element is a key but the
    /// Group Lengths. Each key's kind of matching is read from
    /// its value as PS3.4 §C.2.2.2 tells: zero length, Universal; a sequence, Sequence Matching
    /// on its one item (none: Universal); several UIDs, a list; a `*` or `?` in a VR that allows
    /// them, a pattern; a `-` in a DA, TM or DT, a range; any other value, Single Value Matching.
    ///
    /// # Errors
    /// [`QueryError::MissingLevel`], [`QueryError::UnknownLevel`] and
    /// [`QueryError::LevelNotInModel`] for the level; [`QueryError::UnsupportedCharacterSet`];
    /// [`QueryError::InvalidValue`] for a Timezone Offset From UTC or Query/Retrieve View that is
    /// none; those of [`Key::new`] for a key; and those of [`validate`](Query::validate) for an
    /// Identifier that breaks the hierarchical rules, which accepts more than PS3.4 §C.4.1.2.1
    /// for the Unique Key of the query level, as it says.
    pub fn from_identifier(model: Model, identifier: &Dataset<'_>) -> Result<Query, QueryError> {
        let level = read_level(identifier)?;
        let character_set = identifier.character_set();
        if !character_set.is_supported() {
            return Err(QueryError::UnsupportedCharacterSet);
        }
        let query = Query {
            model,
            level,
            character_set,
            timezone_offset: read_timezone_offset(identifier)?,
            view: read_view(identifier)?,
            keys: read_keys(identifier)?,
        };
        query.validate()?;
        Ok(query)
    }

    /// Checks the query against the hierarchical rules of the baseline behavior (PS3.4
    /// §C.4.1.2.1): its level is one of its model's; the Unique Key of each level above it holds
    /// a single value, and no other key of those levels is there; the Unique Key of its level is
    /// there; no key of a level below it is there. A key no table of the model lists, a private
    /// attribute or any other, is taken to be of the query level.
    ///
    /// The Unique Key of the query level may ask for any matching its VR allows, a wild card on
    /// Patient ID (0010,0020) too. That goes beyond PS3.4 §C.4.1.2.1, which lists Single Value,
    /// Universal and List of UID Matching for that key; SCUs commonly send patterns there.
    ///
    /// # Errors
    /// [`QueryError::LevelNotInModel`], [`QueryError::UniqueKeyNotSingle`],
    /// [`QueryError::KeyAboveLevel`], [`QueryError::MissingUniqueKey`] and
    /// [`QueryError::KeyBelowLevel`].
    pub fn validate(&self) -> Result<(), QueryError> {
        let (model, level) = (self.model, self.level);
        if !model.has_level(level) {
            return Err(QueryError::LevelNotInModel { model, level });
        }
        for key in &self.keys {
            let Some((key_level, _)) = model.key(key.tag()) else {
                continue;
            };
            if key_level > level {
                return Err(QueryError::KeyBelowLevel {
                    tag: key.tag(),
                    key_level,
                    level,
                });
            }
            if key_level < level {
                if model.unique_key(key_level) != Some(key.tag()) {
                    return Err(QueryError::KeyAboveLevel {
                        tag: key.tag(),
                        key_level,
                        level,
                    });
                }
                if !matches!(key.matching(), Matching::Single(_)) {
                    return Err(QueryError::UniqueKeyNotSingle {
                        level: key_level,
                        tag: key.tag(),
                    });
                }
            }
        }
        for &above in model.levels().iter().take_while(|&&l| l <= level) {
            if let Some(tag) = model.unique_key(above)
                && self.key(tag).is_none()
            {
                return Err(QueryError::MissingUniqueKey { level: above, tag });
            }
        }
        Ok(())
    }

    /// Writes the query as the Identifier of a C-FIND request (PS3.4 §C.4.1.1.3.1): its keys,
    /// Query/Retrieve Level (0008,0052), and Specific Character Set (0008,0005) unless the
    /// character set is the default repertoire. Each value field is padded to even length; the
    /// text of the VRs Specific Character Set applies to is encoded in the query's, that of the
    /// other character-string VRs must be ASCII.
    ///
    /// [`from_identifier`](Query::from_identifier) reads what this writes back as the same query,
    /// if the query is [valid](Query::validate); this does not check that.
    ///
    /// # Errors
    /// [`QueryError::UnsupportedCharacterSet`] for a character set without Defined Terms, and
    /// [`QueryError::Unencodable`] for a value with a character it cannot encode.
    pub fn to_identifier(&self) -> Result<Dataset<'static>, QueryError> {
        let mut identifier = Dataset::new();
        if let Some(value) = character_set_value(self.character_set)? {
            identifier.insert(text_element(
                tags::SPECIFIC_CHARACTER_SET,
                Vr::Cs,
                value.into_bytes(),
            ));
        }
        identifier.insert(text_element(
            tags::QUERY_RETRIEVE_LEVEL,
            Vr::Cs,
            self.level.as_str().as_bytes().to_vec(),
        ));
        if let Some(offset) = self.timezone_offset {
            identifier.insert(text_element(
                tags::TIMEZONE_OFFSET_FROM_UTC,
                Vr::Sh,
                offset.to_string().into_bytes(),
            ));
        }
        if let Some(view) = self.view {
            identifier.insert(text_element(
                tags::QUERY_RETRIEVE_VIEW,
                Vr::Cs,
                view.as_str().as_bytes().to_vec(),
            ));
        }
        for key in &self.keys {
            identifier.insert(write_key(key, self.character_set)?);
        }
        Ok(identifier)
    }
}

/// The level of `identifier`'s Query/Retrieve Level (0008,0052).
fn read_level(identifier: &Dataset<'_>) -> Result<Level, QueryError> {
    let element = identifier
        .get(tags::QUERY_RETRIEVE_LEVEL)
        .ok_or(QueryError::MissingLevel)?;
    let text = element.text().map_err(|e| QueryError::InvalidValue {
        tag: tags::QUERY_RETRIEVE_LEVEL,
        problem: ValueProblem::Undecodable(e),
    })?;
    let value = text.trim_matches(' ');
    if value.is_empty() {
        return Err(QueryError::MissingLevel);
    }
    Level::from_code(value).ok_or_else(|| QueryError::UnknownLevel {
        value: value.to_owned(),
    })
}

/// The text of the element `tag` of `identifier`, padding stripped; `None` if it is absent or
/// empty.
fn identifier_text(identifier: &Dataset<'_>, tag: Tag) -> Result<Option<String>, QueryError> {
    let Some(element) = identifier.get(tag) else {
        return Ok(None);
    };
    let text = element.text().map_err(|e| QueryError::InvalidValue {
        tag,
        problem: ValueProblem::Undecodable(e),
    })?;
    let text = text.trim_matches(' ');
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// The Timezone Offset From UTC (0008,0201) of `identifier`.
fn read_timezone_offset(identifier: &Dataset<'_>) -> Result<Option<UtcOffset>, QueryError> {
    identifier_text(identifier, tags::TIMEZONE_OFFSET_FROM_UTC)?
        .map(|text| {
            text.parse().map_err(|e| QueryError::InvalidValue {
                tag: tags::TIMEZONE_OFFSET_FROM_UTC,
                problem: ValueProblem::Temporal(e),
            })
        })
        .transpose()
}

/// The Query/Retrieve View (0008,0053) of `identifier`.
fn read_view(identifier: &Dataset<'_>) -> Result<Option<View>, QueryError> {
    identifier_text(identifier, tags::QUERY_RETRIEVE_VIEW)?
        .map(|text| {
            View::from_code(&text).ok_or(QueryError::InvalidValue {
                tag: tags::QUERY_RETRIEVE_VIEW,
                problem: ValueProblem::UnknownTerm(text),
            })
        })
        .transpose()
}

/// The keys of `dataset`, an Identifier or the item of a sequence key, decoded in its character
/// set.
fn read_keys(dataset: &Dataset<'_>) -> Result<Vec<Key>, QueryError> {
    dataset
        .iter()
        .filter(|element| is_key_tag(element.tag))
        .map(|element| read_key(element, dataset.character_set()))
        .collect()
}

/// The key `element` asks for, its text decoded in `charset`.
fn read_key(element: &DataElement<'_>, charset: SpecificCharacterSet) -> Result<Key, QueryError> {
    let (tag, vr) = (element.tag, element.vr);
    let invalid = |problem| QueryError::InvalidValue { tag, problem };
    let matching = if let Value::Sequence(items) = &element.value {
        match items.as_slice() {
            [] => Matching::Universal,
            [item] => Matching::Sequence(read_keys(item)?),
            _ => return Err(invalid(ValueProblem::Items { count: items.len() })),
        }
    } else if matches!(
        element.value,
        Value::Deferred(_) | Value::DeferredEncapsulated(_)
    ) {
        return Err(invalid(ValueProblem::Unread));
    } else if element.value_len() == 0 {
        Matching::Universal
    } else if is_text(vr) {
        read_text(element, charset).map_err(|problem| QueryError::InvalidValue { tag, problem })?
    } else {
        let bytes = element.value_bytes().ok_or(invalid(ValueProblem::Unread))?;
        Matching::Single(KeyValue::Binary(bytes.to_vec()))
    };
    Key::new(tag, vr, matching)
}

/// The matching the value of `element`, of a character-string VR, asks for (PS3.4 §C.2.2.2).
fn read_text(
    element: &DataElement<'_>,
    charset: SpecificCharacterSet,
) -> Result<Matching, ValueProblem> {
    let vr = element.vr;
    let value = if vr.is_backslash_delimited() {
        let values = element
            .strings_in(charset)
            .map_err(ValueProblem::Undecodable)?;
        match values.as_slice() {
            [] => return Ok(Matching::Universal),
            [one] => one.to_string(),
            several if vr == Vr::Ui => {
                let uids = several
                    .iter()
                    .map(|uid| Uid::new(trim(vr, uid)).map_err(ValueProblem::Uid))
                    .collect::<Result<Vec<Uid>, ValueProblem>>()?;
                return Ok(Matching::UidList(uids));
            }
            _ => return Err(ValueProblem::MultipleValues),
        }
    } else {
        element
            .text_in(charset)
            .map_err(ValueProblem::Undecodable)?
            .into_owned()
    };
    if trim(vr, &value).is_empty() {
        Ok(Matching::Universal)
    } else if allows_wild_card(vr) && value.contains(['*', '?']) {
        Ok(Matching::WildCard(value))
    } else if is_temporal(vr) && value.contains('-') {
        let (from, to) = split_range(vr, &value).ok_or(ValueProblem::Range)?;
        Ok(Matching::Range { from, to })
    } else {
        Ok(Matching::Single(KeyValue::Text(value)))
    }
}

/// The value of Specific Character Set (0008,0005) for `charset`; `None` for the default
/// repertoire, which is written as no element.
fn character_set_value(charset: SpecificCharacterSet) -> Result<Option<String>, QueryError> {
    match charset {
        SpecificCharacterSet::Default => Ok(None),
        SpecificCharacterSet::CodeExtensions(extensions) => {
            Ok(Some(extensions.terms().collect::<Vec<_>>().join("\\")))
        }
        other => other
            .term()
            .map(|term| Some(term.to_owned()))
            .ok_or(QueryError::UnsupportedCharacterSet),
    }
}

/// The element of `key`, its text encoded in `charset`.
fn write_key(key: &Key, charset: SpecificCharacterSet) -> Result<DataElement<'static>, QueryError> {
    let (tag, vr) = (key.tag(), key.vr());
    let text = match key.matching() {
        Matching::Universal if vr == Vr::Sq => return Ok(DataElement::sequence(tag, Vec::new())),
        Matching::Universal => return Ok(DataElement::bytes(tag, vr, Vec::new())),
        Matching::Sequence(keys) => {
            let mut item = Dataset::inheriting(charset);
            for key in keys {
                item.insert(write_key(key, charset)?);
            }
            return Ok(DataElement::sequence(tag, vec![item]));
        }
        Matching::Single(KeyValue::Binary(bytes)) => {
            return Ok(DataElement::bytes(tag, vr, bytes.clone()));
        }
        Matching::Single(KeyValue::Text(text)) | Matching::WildCard(text) => text.clone(),
        Matching::UidList(uids) => uids.iter().map(Uid::as_str).collect::<Vec<_>>().join("\\"),
        Matching::Range { from, to } => format!(
            "{}-{}",
            from.as_deref().unwrap_or_default(),
            to.as_deref().unwrap_or_default()
        ),
    };
    let bytes = if vr.uses_specific_character_set() {
        charset
            .encode(&text)
            .map_err(|_| QueryError::Unencodable { tag })?
            .into_owned()
    } else if text.is_ascii() {
        text.into_bytes()
    } else {
        return Err(QueryError::Unencodable { tag });
    };
    Ok(text_element(tag, vr, bytes))
}

/// A character-string element of `bytes`, padded to even length with the VR's padding.
fn text_element(tag: Tag, vr: Vr, mut bytes: Vec<u8>) -> DataElement<'static> {
    if !bytes.len().is_multiple_of(2) {
        bytes.push(vr.padding().unwrap_or(b' '));
    }
    DataElement::bytes(tag, vr, bytes)
}
