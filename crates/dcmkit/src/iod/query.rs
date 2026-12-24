//! The Query/Retrieve Information Models of PS3.4 §C.6: their levels, and the Unique, Required and
//! Optional Keys of each level (PS3.4 §C.2.2.1).
//!
//! The Patient Root model (PS3.4 §C.6.1.1) has four levels, PATIENT, STUDY, SERIES and IMAGE; the
//! Study Root model (PS3.4 §C.6.2.1) the last three. Each level's keys are the rows of a table of
//! PS3.4: Tables C.6-1 to C.6-4 for Patient Root, Table C.6-5 for the study level of Study Root,
//! whose series and image levels are those of Patient Root (PS3.4 §C.6.2.1.3, §C.6.2.1.4). The
//! code sequences of these tables include the keys of Tables C.6-2a and C.6-2b, which are expanded
//! in place here. The last row of each table, "All other Attributes at … Level", names no tag and
//! is not represented: what attributes besides the listed ones belong to a level, the standard
//! does not tabulate.
//!
//! The retired Patient/Study Only model (PS3.4 §C.6.3) is not represented.
//!
//! # Examples
//! ```
//! use dcmkit::dictionary::tags;
//! use dcmkit::iod::query::{KeyType, Level, Model};
//!
//! assert_eq!(Model::StudyRoot.levels(), [Level::Study, Level::Series, Level::Image]);
//! assert_eq!(Model::PatientRoot.unique_key(Level::Patient), Some(tags::PATIENT_ID));
//! assert_eq!(Level::from_code("SERIES"), Some(Level::Series));
//!
//! // Patient's Name is a patient-level key of Patient Root and a study-level key of Study Root.
//! let (level, key) = Model::PatientRoot.key(tags::PATIENT_NAME).expect("in Table C.6-1");
//! assert_eq!((level, key.kind), (Level::Patient, KeyType::Required));
//! let (level, _) = Model::StudyRoot.key(tags::PATIENT_NAME).expect("in Table C.6-5");
//! assert_eq!(level, Level::Study);
//! ```

use crate::core::Tag;

use crate::iod::generated::LEVEL_KEYS;

/// A Query/Retrieve Information Model (PS3.4 §C.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Model {
    /// The Patient Root Query/Retrieve Information Model (PS3.4 §C.6.1.1): patients, their
    /// studies, series and composite object instances.
    PatientRoot,
    /// The Study Root Query/Retrieve Information Model (PS3.4 §C.6.2.1): studies, their series
    /// and composite object instances, with the patient's attributes at the study level.
    StudyRoot,
}

impl Model {
    /// Every model, in the order of PS3.4 §C.6.
    pub const ALL: &'static [Model] = &[Model::PatientRoot, Model::StudyRoot];

    /// The model's levels, from the top of its hierarchy down (PS3.4 Tables C.6.1-1, C.6.2-1).
    #[must_use]
    pub const fn levels(self) -> &'static [Level] {
        match self {
            Model::PatientRoot => &[Level::Patient, Level::Study, Level::Series, Level::Image],
            Model::StudyRoot => &[Level::Study, Level::Series, Level::Image],
        }
    }

    /// Whether `level` is one of the model's: all are but PATIENT in Study Root.
    #[must_use]
    pub const fn has_level(self, level: Level) -> bool {
        !matches!((self, level), (Model::StudyRoot, Level::Patient))
    }

    /// The keys of `level` in this model, as the table of PS3.4 that defines them lists them;
    /// `None` for a level the model does not have.
    #[must_use]
    pub fn keys(self, level: Level) -> Option<&'static LevelKeys> {
        LEVEL_KEYS
            .iter()
            .find(|keys| keys.model == self && keys.level == level)
    }

    /// The Unique Key of `level` in this model (PS3.4 §C.2.2.1.1): Patient ID (0010,0020), Study
    /// Instance UID (0020,000D), Series Instance UID (0020,000E) or SOP Instance UID (0008,0018);
    /// `None` for a level the model does not have.
    #[must_use]
    pub fn unique_key(self, level: Level) -> Option<Tag> {
        self.keys(level)?
            .keys
            .iter()
            .find(|key| key.kind == KeyType::Unique)
            .map(|key| key.tag)
    }

    /// The level whose table lists `tag` as a key of its own (not of a sequence's items), with
    /// that key; `None` if no table of the model lists it. Each tag is a key of one level at
    /// most.
    #[must_use]
    pub fn key(self, tag: Tag) -> Option<(Level, &'static KeyAttribute)> {
        LEVEL_KEYS
            .iter()
            .filter(|keys| keys.model == self)
            .find_map(|keys| {
                keys.keys
                    .iter()
                    .find(|key| key.tag == tag)
                    .map(|key| (keys.level, key))
            })
    }
}

/// A Query/Retrieve Level, the value of Query/Retrieve Level (0008,0052) (PS3.4 Tables C.6.1-1,
/// C.6.2-1). Ordered from the top of the hierarchy down: `Patient < Study < Series < Image`.
///
/// These are the levels of the Patient Root and Study Root models. Others have more, such as
/// `FRAME` of Composite Instance Root Retrieve (PS3.4 Annex Y), so a `match` needs a `_` arm: an
/// SCP refuses such a query, as it does any it cannot answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Level {
    /// `PATIENT`: Patient Information.
    Patient,
    /// `STUDY`: Study Information.
    Study,
    /// `SERIES`: Series Information.
    Series,
    /// `IMAGE`: Composite Object Instance Information, of any kind of instance; the word is
    /// historical (PS3.4 §C.6.1).
    Image,
}

impl Level {
    /// Every level, from the top down.
    pub const ALL: &'static [Level] = &[Level::Patient, Level::Study, Level::Series, Level::Image];

    /// The level's value in Query/Retrieve Level (0008,0052): `PATIENT`, `STUDY`, `SERIES` or
    /// `IMAGE`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Level::Patient => "PATIENT",
            Level::Study => "STUDY",
            Level::Series => "SERIES",
            Level::Image => "IMAGE",
        }
    }

    /// The level whose value is `code`, matched exactly (a Code String's padding stripped
    /// already); `None` for any other text.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Level> {
        Level::ALL
            .iter()
            .copied()
            .find(|level| level.as_str() == code)
    }
}

/// The type of a key (PS3.4 §C.2.2.1), the column "Type" of PS3.4 Tables C.6-1 to C.6-5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyType {
    /// `U`: the Unique Key of its level, whose single value identifies one entity of it
    /// (PS3.4 §C.2.2.1.1).
    Unique,
    /// `R`: a Required Key, which every C-FIND SCP matches on (PS3.4 §C.2.2.1.2).
    Required,
    /// `O`: an Optional Key, which a C-FIND SCP may support (PS3.4 §C.2.2.1.3). The rows of
    /// Table C.6-2b that may be present only under a condition (`OC`) are Optional Keys too; the
    /// condition, about the value of the code, is not kept.
    Optional,
}

/// A key of a Query/Retrieve level: a row of one of PS3.4 Tables C.6-1 to C.6-5.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeyAttribute {
    /// The key's tag.
    pub tag: Tag,
    /// The key's type.
    pub kind: KeyType,
    /// For a sequence, the keys of its items (the rows with one more `>` than this one); empty
    /// otherwise.
    pub items: &'static [KeyAttribute],
}

/// The keys of one level of one model.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LevelKeys {
    /// The model.
    pub model: Model,
    /// The level.
    pub level: Level,
    /// The section of PS3.4 that defines the level's keys, such as `"C.6.2.1.3"`.
    pub section: &'static str,
    /// The table of PS3.4 that lists them, such as `"C.6-3"`.
    pub table: &'static str,
    /// The keys, in the table's order.
    pub keys: &'static [KeyAttribute],
}

#[cfg(test)]
mod tests {
    use crate::dictionary::tags;

    use super::*;

    #[test]
    fn every_level_of_every_model_has_one_unique_key() {
        for &model in Model::ALL {
            for &level in model.levels() {
                let keys = model.keys(level).expect("a table per level");
                let unique = keys
                    .keys
                    .iter()
                    .filter(|k| k.kind == KeyType::Unique)
                    .count();
                assert_eq!(unique, 1, "{model:?} {level:?}");
            }
        }
        assert_eq!(Model::StudyRoot.keys(Level::Patient), None);
        assert_eq!(Model::StudyRoot.unique_key(Level::Patient), None);
    }

    #[test]
    fn the_unique_keys_are_those_of_the_standard() {
        let expected = [
            (Level::Patient, tags::PATIENT_ID),
            (Level::Study, tags::STUDY_INSTANCE_UID),
            (Level::Series, tags::SERIES_INSTANCE_UID),
            (Level::Image, tags::SOP_INSTANCE_UID),
        ];
        for (level, tag) in expected {
            assert_eq!(Model::PatientRoot.unique_key(level), Some(tag));
        }
        for (level, tag) in &expected[1..] {
            assert_eq!(Model::StudyRoot.unique_key(*level), Some(*tag));
        }
    }

    #[test]
    fn study_root_reuses_the_series_and_image_tables() {
        for level in [Level::Series, Level::Image] {
            let patient = Model::PatientRoot.keys(level).expect("a table");
            let study = Model::StudyRoot.keys(level).expect("a table");
            assert_eq!(patient.table, study.table);
            assert!(std::ptr::eq(patient.keys, study.keys));
        }
        let study = Model::StudyRoot.keys(Level::Study).expect("a table");
        assert_eq!((study.table, study.section), ("C.6-5", "C.6.2.1.2"));
    }

    #[test]
    fn levels_read_and_write_their_codes() {
        for &level in Level::ALL {
            assert_eq!(Level::from_code(level.as_str()), Some(level));
        }
        assert_eq!(Level::from_code("study"), None);
        assert!(Level::Patient < Level::Image);
        assert!(Level::ALL.is_sorted(), "from the top down");
    }

    #[test]
    fn code_sequences_carry_the_included_code_keys() {
        let (level, key) = Model::StudyRoot
            .key(tags::PROCEDURE_CODE_SEQUENCE)
            .expect("in Table C.6-5");
        assert_eq!(level, Level::Study);
        // Table C.6-2a: Table C.6-2b's keys and Equivalent Code Sequence, which includes them.
        assert!(key.items.iter().any(|k| k.tag == tags::CODE_VALUE));
        let equivalent = key
            .items
            .iter()
            .find(|k| k.tag == tags::EQUIVALENT_CODE_SEQUENCE)
            .expect("in Table C.6-2a");
        assert!(equivalent.items.iter().any(|k| k.tag == tags::CODE_MEANING));
    }
}
