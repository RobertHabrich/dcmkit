//! Why an Identifier or a key is refused.

use crate::core::{Tag, UidError, Vr};
use crate::object::{TextError, ValueError};

use crate::query::{Level, MatchingKind, Model};

/// Why an Identifier does not read as a query, or a key or query is not a valid one.
///
/// The hierarchical rules are those of the baseline behavior of PS3.4 §C.4.1.2.1: a single value
/// in the Unique Key of each level above the query level and no other key of those levels, the
/// Unique Key of the query level present, and no key of a level below it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum QueryError {
    /// The Identifier has no Query/Retrieve Level (0008,0052), or an empty one (PS3.4
    /// §C.4.1.1.3.1).
    #[error("the Identifier has no Query/Retrieve Level (0008,0052)")]
    MissingLevel,

    /// Query/Retrieve Level (0008,0052) is none of `PATIENT`, `STUDY`, `SERIES` and `IMAGE`
    /// (PS3.4 Tables C.6.1-1, C.6.2-1).
    #[error("Query/Retrieve Level (0008,0052) {value:?} is no level")]
    UnknownLevel {
        /// The value, as decoded, its padding stripped.
        value: String,
    },

    /// The level is not one of the model's: PATIENT in Study Root (PS3.4 Table C.6.2-1).
    #[error("the {model:?} model has no {} level", level.as_str())]
    LevelNotInModel {
        /// The model.
        model: Model,
        /// The level.
        level: Level,
    },

    /// The Unique Key of a level above the query level, or of the query level, is not in the
    /// Identifier (PS3.4 §C.4.1.2.1).
    #[error("the Unique Key {tag} of the {} level is missing", level.as_str())]
    MissingUniqueKey {
        /// The level whose Unique Key is missing.
        level: Level,
        /// That Unique Key.
        tag: Tag,
    },

    /// The Unique Key of a level above the query level asks for other than a single value
    /// (PS3.4 §C.4.1.2.1): the hierarchical search follows one entity down each level.
    #[error("the Unique Key {tag} of the {} level, above the query level, is not one value", level.as_str())]
    UniqueKeyNotSingle {
        /// The level of the key.
        level: Level,
        /// The key.
        tag: Tag,
    },

    /// A Required or Optional Key of a level above the query level is in the Identifier
    /// (PS3.4 §C.4.1.2.1: "No Required or Optional Keys shall be specified that are associated
    /// with levels above the Query/Retrieve level").
    #[error("{tag} is a key of the {} level, above the {} query level", key_level.as_str(), level.as_str())]
    KeyAboveLevel {
        /// The key.
        tag: Tag,
        /// The level the model's tables give the key.
        key_level: Level,
        /// The query level.
        level: Level,
    },

    /// A key of a level below the query level is in the Identifier: the query matches entities of
    /// its level, which do not have that key (PS3.4 §C.4.1.3.1.1).
    #[error("{tag} is a key of the {} level, below the {} query level", key_level.as_str(), level.as_str())]
    KeyBelowLevel {
        /// The key.
        tag: Tag,
        /// The level the model's tables give the key.
        key_level: Level,
        /// The query level.
        level: Level,
    },

    /// The kind of matching is not defined for the key's VR (PS3.4 §C.2.2.2): Range Matching
    /// is for DA, TM and DT; List of UID Matching for UI; Wild Card Matching for AE, CS, LO, LT,
    /// PN, SH, ST, UC, UR and UT; Sequence Matching for SQ, which allows no matching but that
    /// and Universal Matching.
    #[error("{} matching is not defined for {tag}, of VR {vr}", matching.as_str())]
    MatchingNotAllowed {
        /// The key.
        tag: Tag,
        /// The key's VR.
        vr: Vr,
        /// The kind of matching.
        matching: MatchingKind,
    },

    /// The value of a key is not a valid one for its kind of matching.
    #[error("the value of {tag} is not valid: {problem}")]
    InvalidValue {
        /// The key.
        tag: Tag,
        /// What is wrong with it.
        problem: ValueProblem,
    },

    /// The tag is no key: Specific Character Set (0008,0005), Query/Retrieve Level (0008,0052),
    /// Timezone Offset From UTC (0008,0201) and Query/Retrieve View (0008,0053), which a query
    /// holds apart from its keys (PS3.4 §C.4.1.1.3.1), a Group Length (gggg,0000), or an
    /// item or delimitation tag of group FFFE.
    #[error("{tag} is no key")]
    NotAKey {
        /// The tag.
        tag: Tag,
    },

    /// The Identifier's Specific Character Set (0008,0005) is not one this library decodes, so
    /// its keys cannot be read; or a query to be written has such a character set (PS3.4
    /// §C.2.2.2 leaves matching under one undefined).
    #[error("the Specific Character Set is not supported")]
    UnsupportedCharacterSet,

    /// The value of a key has a character the query's Specific Character Set cannot encode, so
    /// no Identifier can be written of it.
    #[error("the value of {tag} has a character the Specific Character Set cannot encode")]
    Unencodable {
        /// The key.
        tag: Tag,
    },
}

/// What is wrong with the value of a key ([`QueryError::InvalidValue`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ValueProblem {
    /// The value field is not text in the Identifier's character set.
    #[error("{0}")]
    Undecodable(ValueError),

    /// The value was left unread by the reader, and is not there to be matched.
    #[error("the value was left unread")]
    Unread,

    /// The key has more than one value: Multiple Value Matching needs Extended Negotiation
    /// (PS3.4 §C.2.2.2.8), and List of UID Matching is for UI alone. A binary key of a VR of
    /// fixed value size holds more than one value.
    #[error("more than one value")]
    MultipleValues,

    /// A single value or pattern is empty, or only spaces: that is Universal Matching.
    #[error("the value is empty")]
    Empty,

    /// A single value or pattern of a VR whose values the backslash delimits contains one.
    #[error("the value contains a backslash")]
    Delimiter,

    /// A single value of a VR that allows Wild Card Matching contains `*` or `?`, which make it
    /// a pattern (PS3.4 §C.2.2.2.4).
    #[error("a single value contains a wild card character")]
    WildCardCharacter,

    /// A pattern contains neither `*` nor `?`: that is Single Value Matching.
    #[error("the pattern has no wild card character")]
    NoWildCard,

    /// A single DA, TM or DT value contains `-`, which makes it a range (PS3.4 §C.2.2.2.1).
    #[error("a single date or time value contains '-'")]
    RangeCharacter,

    /// A UID is not valid (PS3.5 §9.1).
    #[error("{0}")]
    Uid(UidError),

    /// A DA, TM or DT value, or a bound of a range, is not a value of the VR (PS3.5 Table 6.2-1).
    #[error("{0}")]
    Temporal(TextError),

    /// The value of a DA, TM or DT key with a `-` splits into a range in no way, or in more than
    /// one (a DT bound may carry a negative UTC offset).
    #[error("the value does not split into one range")]
    Range,

    /// A range has neither bound.
    #[error("the range has no bound")]
    OpenRange,

    /// The first bound of a range is after the second (PS3.4 §C.2.2.2.5).
    #[error("the range ends before it begins")]
    ReversedRange,

    /// A list of UIDs has fewer than two: one is Single Value Matching.
    #[error("a list of UIDs needs two or more")]
    ShortUidList,

    /// A sequence key has more than one item; Sequence Matching takes one (PS3.4 §C.2.2.2.6).
    #[error("the sequence has {count} items, not one")]
    Items {
        /// The number of items.
        count: usize,
    },

    /// The item of a sequence key has two keys of this tag.
    #[error("the item has two keys {0}")]
    DuplicateKey(Tag),

    /// A text value is given for a binary VR, or a binary one for a character-string VR.
    #[error("the value is not of the kind the VR holds")]
    WrongKind,

    /// The value is none of the Defined Terms of the attribute: a Query/Retrieve View other than
    /// `CLASSIC` and `ENHANCED`.
    #[error("{0:?} is no Defined Term of the attribute")]
    UnknownTerm(String),

    /// A binary value has an odd number of bytes.
    #[error("the binary value has an odd length")]
    OddLength,

    /// A binary value of a VR of fixed value size is shorter than one value.
    #[error("the binary value is shorter than one value of its VR")]
    PartialValue,
}
