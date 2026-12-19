# Querying

`dcmkit::query` holds the queries of the Query/Retrieve Service Class (PS3.4 Annex C) without the
network: the information models and their levels, typed matching keys read from and written to
an Identifier, a matcher that applies a query to a data set, and the response Identifier of a
match. An SCP reads the Identifier of a C-FIND request as a `Query`, then either translates it to
its own database or matches its data sets with it; an SCU builds a `Query` and writes its
Identifier. The C-FIND and C-MOVE messages that carry the Identifiers are in
`dcmkit::services::query_retrieve` (with the facade's feature `tokio`), which takes and gives the
same `Query`.

## Models, levels and keys

A query is of one Query/Retrieve Information Model: Patient Root, whose levels are PATIENT,
STUDY, SERIES and IMAGE (PS3.4 §C.6.1.1), or Study Root, which starts at STUDY and keeps the
patient's attributes there (PS3.4 §C.6.2.1). Each level has one Unique Key, which identifies an
entity of it, and Required and Optional Keys (PS3.4 §C.2.2.1), as PS3.4 Tables C.6-1 to C.6-5
list them. `Model`, `Level` and `KeyType` come from those tables, generated into `dcmkit::iod`
(`dcmkit::iod::query`); `dcmkit::query` re-exports them:

```rust
use dcmkit::dictionary::tags;
use dcmkit::query::{KeyType, Level, Model};

assert_eq!(Model::StudyRoot.levels(), [Level::Study, Level::Series, Level::Image]);
assert_eq!(Model::StudyRoot.unique_key(Level::Series), Some(tags::SERIES_INSTANCE_UID));

// Patient's Name is a key of the PATIENT level of Patient Root, and of the STUDY level of Study
// Root, which has no PATIENT level.
let (level, key) = Model::PatientRoot.key(tags::PATIENT_NAME).expect("in Table C.6-1");
assert_eq!((level, key.kind), (Level::Patient, KeyType::Required));
let (level, _) = Model::StudyRoot.key(tags::PATIENT_NAME).expect("in Table C.6-5");
assert_eq!(level, Level::Study);
```

The retired Patient/Study Only model (PS3.4 §C.6.3) is not there.

## Reading an Identifier

`Query::from_identifier` reads the Identifier of a C-FIND request, a data set as the network
delivers it, as a query of the model the request's SOP Class names. Its level is Query/Retrieve
Level (0008,0052); every other element is a key, but for Specific Character Set (0008,0005),
which tells how the keys' text is encoded and is never matched (PS3.4 §C.2.2.2), Timezone Offset
From UTC (0008,0201) and Query/Retrieve View (0008,0053), which the query carries without acting
on them (their roles need Extended Negotiation), and Group Lengths. Text is decoded as it is
read: a key holds it as a `String`.

Each key's kind of matching is read from its value, as PS3.4 §C.2.2.2 tells:

| The key's value | Matching | For the VRs | Defined in |
|-----------------|----------|-------------|-------|
| zero length | `Matching::Universal`: every entity matches, and the response has the value | all | PS3.4 §C.2.2.2.3 |
| one value | `Matching::Single` | all but SQ | PS3.4 §C.2.2.2.1 |
| several UIDs | `Matching::UidList`: any of them | UI | PS3.4 §C.2.2.2.2 |
| a `*` or `?` | `Matching::WildCard`: `*` any run of characters, `?` any one | AE, CS, LO, LT, PN, SH, ST, UC, UR, UT | PS3.4 §C.2.2.2.4 |
| a `-` | `Matching::Range`, either bound open | DA, TM, DT | PS3.4 §C.2.2.2.5 |
| a sequence of one item | `Matching::Sequence`: the keys of the item (no items: Universal) | SQ | PS3.4 §C.2.2.2.6 |

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, SpecificCharacterSet};
use dcmkit::query::{Level, Matching, MatchingKind, Model, Query};

// The Identifier of a C-FIND request in Latin-1: the studies of the first half of 2024 of
// patients whose name starts with MÜLLER, asking for the Study Instance UID of each.
let mut identifier = Dataset::new();
for (tag, vr, value) in [
    (tags::SPECIFIC_CHARACTER_SET, Vr::Cs, &b"ISO_IR 100"[..]),
    (tags::QUERY_RETRIEVE_LEVEL, Vr::Cs, b"STUDY "),
    (tags::STUDY_DATE, Vr::Da, b"20240101-20240630 "),
    (tags::PATIENT_NAME, Vr::Pn, b"M\xDCLLER* "),
    (tags::STUDY_INSTANCE_UID, Vr::Ui, b""),
] {
    identifier.insert(DataElement::bytes(tag, vr, value));
}

let query = Query::from_identifier(Model::StudyRoot, &identifier)?;
assert_eq!(query.level(), Level::Study);
assert_eq!(query.character_set(), SpecificCharacterSet::IsoIr100);
let name = query.key(tags::PATIENT_NAME).expect("a key");
assert_eq!(name.matching(), &Matching::WildCard("MÜLLER*".into()));
let date = query.key(tags::STUDY_DATE).expect("a key");
let range = Matching::Range { from: Some("20240101".into()), to: Some("20240630".into()) };
assert_eq!(date.matching(), &range);
assert!(query.key(tags::SPECIFIC_CHARACTER_SET).is_none(), "no key");

// The keys, by tag; an SCP that translates the query walks them.
let kinds: Vec<MatchingKind> = query.keys().iter().map(|key| key.matching().kind()).collect();
assert_eq!(kinds, [MatchingKind::Range, MatchingKind::WildCard, MatchingKind::Universal]);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`MatchingKind::as_str` names a kind as the standard does (`"Wild Card"`, `"List of UID"`), for
logs and messages.

### What is refused

An Identifier is refused, with a `QueryError`, where it breaks the hierarchical rules of the
baseline behavior (PS3.4 §C.4.1.2.1): the Unique Key of each level above the query level must be
there with a single value, and no other key of those levels; the Unique Key of the query level
must be there; and no key of a level below it. A key that no table of the model lists, a private
attribute or any other, is taken to be of the query level. One rule is relaxed: the Unique Key of
the query level may ask for any matching its VR allows, a wild card on Patient ID (0010,0020)
too, which SCUs commonly send, where PS3.4 §C.4.1.2.1 lists only Single Value, Universal and
List of UID Matching.

A key is refused where its value does not fit its kind of matching: a date that is no date, a
range that ends before it begins, a sequence of more than one item, or several values in a key
other than a UID, whose meaning the standard leaves undefined without Extended Negotiation of
Multiple Value Matching (PS3.4 §C.2.2.2.8) (`QueryError::InvalidValue`, with a `ValueProblem`
that says which). A `-` outside DA, TM and DT asks for no range, and a `*` or `?` outside the
VRs of Wild Card Matching for no pattern (PS3.4 §C.2.2.2.5, §C.2.2.2.4): they are read as part
of a single value, and checked as one. The Identifier itself is refused without a Query/Retrieve
Level (0008,0052) (`QueryError::MissingLevel`), with one that is no level
(`QueryError::UnknownLevel`) or none of the model's (`QueryError::LevelNotInModel`), with a
Specific Character Set this library does not decode (`QueryError::UnsupportedCharacterSet`;
PS3.4 §C.2.2.2 leaves matching under one undefined), and with a Timezone Offset From UTC or
Query/Retrieve View that is no valid one (`QueryError::InvalidValue`). Untrusted input never
panics.

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::query::{Level, Model, Query, QueryError, ValueProblem};

let mut identifier = Dataset::new();
for (tag, vr, value) in [
    (tags::QUERY_RETRIEVE_LEVEL, Vr::Cs, &b"STUDY "[..]),
    (tags::PATIENT_ID, Vr::Lo, b"12345 "),
    (tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN"),
    (tags::STUDY_INSTANCE_UID, Vr::Ui, b""),
] {
    identifier.insert(DataElement::bytes(tag, vr, value));
}

// In Patient Root, Patient's Name is a key of the PATIENT level, above the query level.
let refused = Query::from_identifier(Model::PatientRoot, &identifier);
assert_eq!(
    refused,
    Err(QueryError::KeyAboveLevel {
        tag: tags::PATIENT_NAME,
        key_level: Level::Patient,
        level: Level::Study,
    })
);
// In Study Root it is a key of the STUDY level.
assert!(Query::from_identifier(Model::StudyRoot, &identifier).is_ok());

// Two values of Modalities in Study.
identifier.insert(DataElement::bytes(tags::MODALITIES_IN_STUDY, Vr::Cs, &b"CT\\MR "[..]));
assert!(matches!(
    Query::from_identifier(Model::StudyRoot, &identifier),
    Err(QueryError::InvalidValue { problem: ValueProblem::MultipleValues, .. })
));
```

Many SCUs send keys of the levels above the query level, which `from_identifier` refuses with
`QueryError::KeyAboveLevel`; an option for them is tracked in
[#670](https://github.com/RobertHabrich/dcmkit/issues/670).

## Building a query

An SCU builds a query with `Query::new` and `with_key`. A `Key` is valid by construction:
`Key::new` refuses a kind of matching its VR does not allow (`QueryError::MatchingNotAllowed`:
a range on a VR other than DA, TM and DT, a pattern on one without Wild Card Matching) and a
value that does not fit its kind (`QueryError::InvalidValue`), and normalizes what an Identifier
cannot tell apart (the spaces around a value, the order of a sequence's keys), so that a key
written to an Identifier reads back as itself.
`Key::universal` asks for an attribute's value without matching on it.

`to_identifier` writes the Identifier: the keys, Query/Retrieve Level (0008,0052), Specific
Character Set (0008,0005) unless the query is in the default repertoire, and Timezone Offset
From UTC (0008,0201) and Query/Retrieve View (0008,0053) if the query has them
(`with_timezone_offset`, `with_view`), each value padded to even length. It does not check the
hierarchical rules; `validate` does, as `from_identifier` does on reading.

```rust
use dcmkit::core::{Uid, Vr};
use dcmkit::dictionary::tags;
use dcmkit::object::SpecificCharacterSet;
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};

// The series of one study whose Series Instance UID is one of two, with their modality.
let study = KeyValue::Text("1.2.826.0.1.3680043.9.9999.1".into());
let series = Matching::UidList(vec![
    Uid::new("1.2.826.0.1.3680043.9.9999.1.1")?,
    Uid::new("1.2.826.0.1.3680043.9.9999.1.2")?,
]);
let query = Query::new(Model::StudyRoot, Level::Series)
    .with_key(Key::new(tags::STUDY_INSTANCE_UID, Vr::Ui, Matching::Single(study))?)
    .with_key(Key::new(tags::SERIES_INSTANCE_UID, Vr::Ui, series)?)
    .with_key(Key::universal(tags::MODALITY, Vr::Cs)?)
    .with_character_set(SpecificCharacterSet::IsoIr192);
query.validate()?;

let identifier = query.to_identifier()?;
assert_eq!(identifier.get(tags::QUERY_RETRIEVE_LEVEL).unwrap().strings()?, ["SERIES"]);
assert_eq!(identifier.get(tags::SPECIFIC_CHARACTER_SET).unwrap().strings()?, ["ISO_IR 192"]);
assert_eq!(Query::from_identifier(Model::StudyRoot, &identifier)?, query);

// Without the Study Instance UID, the study above the query level is not identified.
let partial = Query::new(Model::StudyRoot, Level::Series)
    .with_key(Key::universal(tags::SERIES_INSTANCE_UID, Vr::Ui)?);
assert!(partial.validate().is_err());
# Ok::<(), Box<dyn std::error::Error>>(())
```

A value with a character the query's Specific Character Set cannot encode is refused with
`QueryError::Unencodable`. A PN key under ISO 2022 code extensions is not yet written with the
escapes each component group needs ([#672](https://github.com/RobertHabrich/dcmkit/issues/672)).

## Matching a data set

`Query::matches` tells whether a data set, an entity of the query's level with the attributes of
the levels above it, matches every key (PS3.4 §C.2.2.2). Its text is decoded in its own Specific
Character Set, so the two sides need not share one. The rules a reader may not expect:

- An attribute the data set does not have, or has empty, matches any key: its value is unknown
  (PS3.4 §C.2.2.1.2). A Unique Key is the exception, whose value every entity has (PS3.4
  §C.2.2.1.1): there, it matches Universal Matching only.
- Of an attribute with several values, one matching value is enough (PS3.4 §C.2.2.3).
- Person names match regardless of case by default, which PS3.4 §C.2.2.2.1.1 allows, and
  without the empty trailing components a name may omit (PS3.5 §6.2.1).
  `MatchOptions::with_case_sensitive_person_names` with `matches_with` makes PN matching
  case-sensitive.
- Dates and times match by meaning, the TM `"2230"` being `"223000"` (PS3.4 §C.2.2.2.1.3), and a
  bound of a range stands for all it covers: `"1030"` ends at 10:30:59.999999 (PS3.4
  §C.2.2.2.5). DS and IS values match as numbers.
- Sequence Matching needs one item of the attribute to match every key of the key's item (PS3.4
  §C.2.2.2.6).

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::Dataset;
use dcmkit::query::{Key, Level, MatchOptions, Matching, Model, Query};

let query = Query::new(Model::StudyRoot, Level::Study)
    .with_key(Key::new(tags::PATIENT_NAME, Vr::Pn, Matching::WildCard("DOE^J*".into()))?)
    .with_key(Key::new(
        tags::STUDY_TIME,
        Vr::Tm,
        Matching::Range { from: Some("08".into()), to: Some("1030".into()) },
    )?)
    .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?)
    .with_key(Key::universal(tags::ACCESSION_NUMBER, Vr::Sh)?);

let mut study = Dataset::new();
study.set_str(tags::PATIENT_NAME, "Doe^Jane")?;
study.set_str(tags::STUDY_TIME, "103042")?;
study.set_str(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")?;
assert!(query.matches(&study), "10:30:42 is within 10:30, and case is ignored in names");
assert!(!query.matches_with(&study, MatchOptions::new().with_case_sensitive_person_names(true)));

// No Study Time: its value is unknown, and matches the range.
study.remove(tags::STUDY_TIME);
assert!(query.matches(&study));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Matching that needs Extended Negotiation is not implemented: relational queries, combined
date-time matching, fuzzy semantic matching of person names, and empty value and multiple value
matching. Two DT values are compared in UTC only when both carry an offset from UTC; a data set's
Timezone Offset From UTC (0008,0201) is not yet taken for a DT value without one
([#671](https://github.com/RobertHabrich/dcmkit/issues/671)).

## Building the response

`Query::response` builds the response Identifier of a matching data set (PS3.4 §C.4.1.1.3.2):
each key of the query with the data set's value, zero length where it has none, and nothing the
query did not ask for; Query/Retrieve Level (0008,0052); and the data set's Specific Character
Set (0008,0005), if it has one, in which the values copied are encoded. For a sequence key with
keys of its own, the response has the items of the data set's sequence that match them, each
with only the attributes they ask for. It does not check that the data set matches: call
`matches` first. The C-FIND SCP's default handler, `dcmkit::services::query_retrieve::Records`,
matches records held in memory and answers with their responses this way, each entity once
(see [Query/Retrieve services](query-retrieve-services.md) for the services).

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, SetError};
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};

// Studies with a procedure coded 71250 in any scheme, with their Accession Number.
let code = Key::new(tags::CODE_VALUE, Vr::Sh, Matching::Single(KeyValue::Text("71250".into())))?;
let query = Query::new(Model::StudyRoot, Level::Study)
    .with_key(Key::universal(tags::STUDY_INSTANCE_UID, Vr::Ui)?)
    .with_key(Key::universal(tags::ACCESSION_NUMBER, Vr::Sh)?)
    .with_key(Key::new(
        tags::PROCEDURE_CODE_SEQUENCE,
        Vr::Sq,
        Matching::Sequence(vec![code, Key::universal(tags::CODE_MEANING, Vr::Lo)?]),
    )?);

fn procedure(value: &str, meaning: &str) -> Result<Dataset<'static>, SetError> {
    let mut item = Dataset::new();
    item.set_str(tags::CODE_VALUE, value)?;
    item.set_str(tags::CODING_SCHEME_DESIGNATOR, "CPT4")?;
    item.set_str(tags::CODE_MEANING, meaning)?;
    Ok(item)
}
let mut study = Dataset::new();
study.set_str(tags::STUDY_INSTANCE_UID, "1.2.826.0.1.3680043.9.9999.1")?;
study.set_str(tags::PATIENT_NAME, "Doe^Jane")?;
study.insert(DataElement::sequence(
    tags::PROCEDURE_CODE_SEQUENCE,
    vec![procedure("71260", "CT chest with contrast")?, procedure("71250", "CT chest")?],
));

// An SCP answers each data set that matches with its response.
let responses: Vec<Dataset<'_>> = [study]
    .iter()
    .filter(|dataset| query.matches(dataset))
    .map(|dataset| query.response(dataset))
    .collect();
assert_eq!(responses.len(), 1);
let response = &responses[0];

assert_eq!(response.get(tags::QUERY_RETRIEVE_LEVEL).unwrap().strings()?, ["STUDY"]);
assert_eq!(response.get(tags::ACCESSION_NUMBER).unwrap().value_len(), 0, "asked for, none");
assert!(response.get(tags::PATIENT_NAME).is_none(), "not asked for");
let items = response.get(tags::PROCEDURE_CODE_SEQUENCE).unwrap().items().unwrap();
assert_eq!(items.len(), 1, "the one item that matches");
let item = &items[0];
assert_eq!(item.get(tags::CODE_MEANING).unwrap().strings()?, ["CT chest"]);
assert!(item.get(tags::CODING_SCHEME_DESIGNATOR).is_none(), "not asked for");
# Ok::<(), Box<dyn std::error::Error>>(())
```

`response_with` takes `MatchOptions` for the items of a sequence, as `matches_with` does for the
data set. If the query has a Timezone Offset From UTC (0008,0201), the response has the data
set's, where it has one with a value, and not otherwise, even where the response carries times
([#671](https://github.com/RobertHabrich/dcmkit/issues/671)); if the query has a Query/Retrieve
View (0008,0053), the response has that view.
