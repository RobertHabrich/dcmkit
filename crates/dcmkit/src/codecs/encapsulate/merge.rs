//! The attributes of two data sets in one, whose texts can be in different character sets (PS3.3
//! §C.12.1.1.2, PS3.5 §6.1.2.3).
//!
//! What becomes of the texts is decided here and nowhere else.

use crate::core::{Tag, Vr};
use crate::dictionary::{self, tags};
use crate::iod::{Entry, flatten, iod_for_sop_class};
use crate::object::{DataElement, Dataset, SpecificCharacterSet, Value};

use super::{EncapsulateJpegError, SOP_CLASS};

/// The term of UTF-8.
const UNICODE: &str = "ISO_IR 192";

/// What the instance of the source says of itself, not of the patient, although it is in the Patient
/// Module (PS3.3 §C.7.1.1): that and how the identity was removed from it. Of the new one it is not
/// known.
const OF_THE_SOURCE: [Tag; 3] = [
    tags::PATIENT_IDENTITY_REMOVED,
    tags::DEIDENTIFICATION_METHOD,
    tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE,
];

/// What both data sets have to have the same value of: whose image it is, by an identifier and who issued
/// it, of which study, and what all dates and times are relative to.
const COMMON: [Tag; 4] = [
    tags::PATIENT_ID,
    tags::ISSUER_OF_PATIENT_ID,
    tags::STUDY_INSTANCE_UID,
    tags::TIMEZONE_OFFSET_FROM_UTC,
];

/// The elements of `attributes`, and those of the patient and study of `source` that it has not, with the
/// timezone of its dates and times.
///
/// The bytes stay as they are if there is a character set, that of one of the two, in which every text
/// reads as it does now. Otherwise the texts of both are converted to UTF-8. An item with a character
/// set of its own is right in either case, and stays as it is.
pub(super) fn merged<'v>(
    attributes: &Dataset<'v>,
    source: Option<&Dataset<'v>>,
) -> Result<Dataset<'v>, EncapsulateJpegError> {
    let mut parts = vec![Part::whole(attributes)?];
    if let Some(source) = source {
        parts.push(Part::patient_and_study(source, attributes)?);
    }
    // A data set that declares a set comes first: it may name one for the texts to come.
    let declared = |part: &&Part<'_>| part.declared.is_some();
    let candidates = parts.iter().filter(declared);
    let candidates = candidates.chain(parts.iter().filter(|part| !declared(part)));
    let common = candidates
        .into_iter()
        .find(|part| parts.iter().all(|other| other.reads_the_same_in(part)));

    let mut merged = Dataset::new();
    if let Some(part) = common {
        if let Some(element) = &part.declared {
            merged.insert(element.clone());
        }
    } else {
        merged.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            UNICODE.as_bytes(),
        ));
        for part in &mut parts {
            to_unicode(&mut part.elements)?;
        }
    }
    // Both can only have an attribute of which the first one has an empty value.
    for part in parts {
        for element in &part.elements {
            merged.insert(element.clone());
        }
    }
    Ok(merged)
}

/// What one of the data sets gives.
struct Part<'v> {
    /// Without a Specific Character Set (0008,0005).
    elements: Dataset<'v>,
    /// That of the data set, if it has one.
    declared: Option<DataElement<'v>>,
    character_set: SpecificCharacterSet,
}

impl<'v> Part<'v> {
    /// All of `dataset` but its Group Lengths, which are wrong in another data set.
    fn whole(dataset: &Dataset<'v>) -> Result<Self, EncapsulateJpegError> {
        check_read(dataset, None)?;
        let mut elements = Dataset::inheriting(dataset.character_set());
        for element in dataset {
            if element.tag != tags::SPECIFIC_CHARACTER_SET && !element.tag.is_group_length() {
                elements.insert(copied(element, None)?);
            }
        }
        Self::new(dataset, elements)
    }

    /// The attributes of the patient and the study of `source` that `given` has not, and in the items
    /// of a sequence those that the standard has there.
    fn patient_and_study(
        source: &Dataset<'v>,
        given: &Dataset<'_>,
    ) -> Result<Self, EncapsulateJpegError> {
        let mut elements = Dataset::inheriting(source.character_set());
        for tag in COMMON {
            check_read(source, Some(tag))?;
            check_same(tag, given, source)?;
        }
        check_read(source, Some(tags::ISSUER_OF_PATIENT_ID_QUALIFIERS_SEQUENCE))?;
        check_same_issuer(given, source)?;
        let modules = iod_for_sop_class(SOP_CLASS).map_or(&[][..], |iod| iod.modules);
        let modules = modules.iter();
        let modules = modules.filter(|module| matches!(module.ie, "Patient" | "Study"));
        let attributes = modules
            .flat_map(|module| flatten(module.module.entries))
            .filter(|flat| flat.depth == 0)
            .map(|flat| (flat.attribute.tag, flat.attribute.items))
            .filter(|(tag, _)| !OF_THE_SOURCE.contains(tag));
        for (tag, items) in attributes.chain([(tags::TIMEZONE_OFFSET_FROM_UTC, &[][..])]) {
            check_read(source, Some(tag))?;
            // An empty value of these is none.
            let needs_value = matches!(
                tag,
                tags::STUDY_INSTANCE_UID | tags::TIMEZONE_OFFSET_FROM_UTC
            );
            let is_given = given
                .get(tag)
                .is_some_and(|element| !needs_value || !trimmed(element).is_empty());
            if let Some(element) = source.get(tag).filter(|_| !is_given) {
                elements.insert(copied(element, Some(items))?);
            }
        }
        Self::new(source, elements)
    }

    fn new(dataset: &Dataset<'v>, elements: Dataset<'v>) -> Result<Self, EncapsulateJpegError> {
        let declared = dataset.get(tags::SPECIFIC_CHARACTER_SET);
        if declared.is_some_and(DataElement::is_deferred) {
            return Err(EncapsulateJpegError::Unread {
                tag: tags::SPECIFIC_CHARACTER_SET,
            });
        }
        Ok(Self {
            elements,
            // An empty one says no more than none: the default repertoire.
            declared: declared
                .filter(|element| super::has_value(element))
                .cloned(),
            character_set: dataset.character_set(),
        })
    }

    /// Whether every text of this part, copied as it is, reads in the character set of `other` as it
    /// does in its own.
    fn reads_the_same_in(&self, other: &Self) -> bool {
        // Two sets that the library does not know are only the same if they are named the same.
        if self.character_set == other.character_set
            && (self.character_set.is_supported() || self.declared == other.declared)
        {
            return true;
        }
        reads_the_same(&self.elements, other.character_set)
    }
}

/// Whether each text of `dataset`, and of the items that inherit its character set, can be read in
/// `other`, and is the same there.
fn reads_the_same(dataset: &Dataset<'_>, other: SpecificCharacterSet) -> bool {
    let own = dataset.character_set();
    dataset.iter().all(|element| match &element.value {
        Value::Sequence(items) => items.iter().all(|item| {
            item.get(tags::SPECIFIC_CHARACTER_SET).is_some() || reads_the_same(item, other)
        }),
        // Padding alone is the same in all of them.
        Value::Bytes(_) if is_text(element) => {
            match (element.strings_in(own), element.strings_in(other)) {
                (Ok(before), Ok(after)) => before == after,
                _ => false,
            }
        }
        _ => true,
    })
}

/// Whether `element` has a text, not only padding, that is read by the character set.
fn is_text(element: &DataElement<'_>) -> bool {
    element.vr.uses_specific_character_set() && !trimmed(element).is_empty()
}

/// Converts each text of `dataset`, and of the items that inherit its character set, to UTF-8.
fn to_unicode(dataset: &mut Dataset<'_>) -> Result<(), EncapsulateJpegError> {
    let own = dataset.character_set();
    let sorted: Vec<Tag> = dataset.iter().map(|element| element.tag).collect();
    for tag in sorted {
        let Some(mut element) = dataset.remove(tag) else {
            continue;
        };
        if let Value::Sequence(items) = &mut element.value {
            for item in items {
                if item.get(tags::SPECIFIC_CHARACTER_SET).is_none() {
                    to_unicode(item)?;
                }
            }
        } else if is_text(&element) {
            let texts = element
                .strings_in(own)
                .map_err(|source| EncapsulateJpegError::Text { tag, source })?;
            // The delimiter is the same byte, and no value has one: a text that did would have been
            // two.
            element = DataElement::bytes(tag, element.vr, texts.join("\\").into_bytes());
        }
        dataset.insert(element);
    }
    Ok(())
}

/// Checks that `given` and `source` have the same value of `tag`, if both have one.
fn check_same(
    tag: Tag,
    given: &Dataset<'_>,
    source: &Dataset<'_>,
) -> Result<(), EncapsulateJpegError> {
    let given = Compared::of(tag, given, given)?;
    let source = Compared::of(tag, source, source)?;
    if differ(given, source)? {
        return Err(EncapsulateJpegError::SourcesDiffer { tag });
    }
    Ok(())
}

/// Checks that the Issuer of Patient ID Qualifiers Sequence (0010,0024) of `given` and of `source` name
/// the same universal entity, by its identifier and the type of that, if both name one (PS3.3 §10.14).
fn check_same_issuer(
    given: &Dataset<'_>,
    source: &Dataset<'_>,
) -> Result<(), EncapsulateJpegError> {
    let sequence = tags::ISSUER_OF_PATIENT_ID_QUALIFIERS_SEQUENCE;
    let (Some(one), Some(other)) = (first_item(sequence, given)?, first_item(sequence, source)?)
    else {
        return Ok(());
    };
    // Without an identifier there is nothing that a type is of.
    let id = tags::UNIVERSAL_ENTITY_ID;
    let ids = (
        Compared::of(id, one, given)?,
        Compared::of(id, other, source)?,
    );
    if ids.0.is_none() || ids.1.is_none() {
        return Ok(());
    }
    let kind = tags::UNIVERSAL_ENTITY_ID_TYPE;
    let kinds = (
        Compared::of(kind, one, given)?,
        Compared::of(kind, other, source)?,
    );
    if differ(ids.0, ids.1)? || differ(kinds.0, kinds.1)? {
        return Err(EncapsulateJpegError::SourcesDiffer { tag: sequence });
    }
    Ok(())
}

/// The first item of the sequence `tag`, which has no more than one, in `dataset`.
fn first_item<'d>(
    tag: Tag,
    dataset: &'d Dataset<'_>,
) -> Result<Option<&'d Dataset<'d>>, EncapsulateJpegError> {
    let Some(element) = dataset.get(tag) else {
        return Ok(None);
    };
    if element.is_deferred() {
        return Err(EncapsulateJpegError::Unread { tag });
    }
    Ok(element.items().and_then(<[_]>::first))
}

/// A value that is there, to be compared with that of another data set. It need not be readable.
struct Compared<'d> {
    /// Without padding.
    bytes: &'d [u8],
    /// Never UN.
    vr: Vr,
    tag: Tag,
    character_set: SpecificCharacterSet,
    /// How the data set names its character set, if it does.
    named: Option<&'d [u8]>,
}

impl<'d> Compared<'d> {
    /// The value of `tag` in `set`, which is `root` or an item in it. `None` if it has none, or only
    /// padding.
    fn of(
        tag: Tag,
        set: &'d Dataset<'_>,
        root: &'d Dataset<'_>,
    ) -> Result<Option<Self>, EncapsulateJpegError> {
        check_read(set, Some(tag))?;
        let Some(element) = set.get(tag) else {
            return Ok(None);
        };
        if element.is_deferred() {
            return Err(EncapsulateJpegError::Unread { tag });
        }
        let bytes = trimmed(element);
        if bytes.is_empty() {
            return Ok(None);
        }
        let known = dictionary::get(tag).and_then(|entry| entry.vrs.first());
        let charset = tags::SPECIFIC_CHARACTER_SET;
        let named = set.get(charset).or_else(|| root.get(charset));
        Ok(Some(Self {
            bytes,
            vr: match known {
                Some(known) if element.vr == Vr::Un => *known,
                _ => element.vr,
            },
            tag,
            character_set: set.character_set(),
            named: named.and_then(DataElement::value_bytes),
        }))
    }

    /// The values without padding, as they read.
    fn texts(&self) -> Result<Vec<String>, EncapsulateJpegError> {
        let tag = self.tag;
        let element = DataElement::bytes(tag, self.vr, self.bytes);
        let texts = element
            .strings_in(self.character_set)
            .map_err(|source| EncapsulateJpegError::Text { tag, source })?;
        let trimmed = texts.iter().map(|text| text.trim_matches(' ').to_owned());
        Ok(trimmed.collect())
    }
}

/// Whether both values are there and are not the same. One alone is not read.
fn differ(
    given: Option<Compared<'_>>,
    source: Option<Compared<'_>>,
) -> Result<bool, EncapsulateJpegError> {
    let (Some(given), Some(source)) = (given, source) else {
        return Ok(false);
    };
    // The same bytes are the same in the same set, also where they cannot be read.
    let same_set = given.character_set == source.character_set
        && (given.character_set.is_supported() || given.named == source.named);
    if same_set && given.bytes == source.bytes {
        return Ok(false);
    }
    Ok(given.texts()? != source.texts()?)
}

/// The bytes of the value of `element` without padding, SPACE or NULL whatever the VR; none if it has no
/// bytes.
fn trimmed<'d>(element: &'d DataElement<'_>) -> &'d [u8] {
    let mut bytes = element.value_bytes().unwrap_or_default();
    while let [b' ' | 0, rest @ ..] | [rest @ .., b' ' | 0] = bytes {
        bytes = rest;
    }
    bytes
}

/// Checks that `dataset` was read as far as it has `tag`, or as a whole.
fn check_read(dataset: &Dataset<'_>, tag: Option<Tag>) -> Result<(), EncapsulateJpegError> {
    match dataset.unread_from() {
        Some(from) if tag.is_none_or(|tag| tag >= from) => {
            Err(EncapsulateJpegError::Unread { tag: from })
        }
        _ => Ok(()),
    }
}

/// `element` as it is. In its items are only the attributes that `entries` name, at
/// any depth, if there are some, and a Specific Character Set, by which the others are read.
fn copied<'v>(
    element: &DataElement<'v>,
    entries: Option<&'static [Entry]>,
) -> Result<DataElement<'v>, EncapsulateJpegError> {
    if element.is_deferred() {
        return Err(EncapsulateJpegError::Unread { tag: element.tag });
    }
    let Value::Sequence(items) = &element.value else {
        return Ok(element.clone());
    };
    let items = items.iter().map(|item| {
        check_read(item, None)?;
        let mut copy = Dataset::inheriting(item.character_set());
        match entries {
            None => {
                for element in item {
                    if !element.tag.is_group_length() {
                        copy.insert(copied(element, None)?);
                    }
                }
            }
            Some(entries) => {
                if let Some(element) = item.get(tags::SPECIFIC_CHARACTER_SET) {
                    copy.insert(copied(element, None)?);
                }
                for flat in flatten(entries).filter(|flat| flat.depth == 0) {
                    if let Some(element) = item.get(flat.attribute.tag) {
                        copy.insert(copied(element, Some(flat.attribute.items))?);
                    }
                }
            }
        }
        Ok(copy)
    });
    let items = items.collect::<Result<_, EncapsulateJpegError>>()?;
    Ok(DataElement::new(
        element.tag,
        element.vr,
        Value::Sequence(items),
    ))
}
