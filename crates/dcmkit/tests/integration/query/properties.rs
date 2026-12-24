//! Properties of queries: one built from a data set's own values matches that data set; a query
//! reads back from the Identifier it writes; no Identifier makes reading it panic.

use dcmkit::core::{Tag, Uid, Vr};
use dcmkit::dictionary::tags;
use dcmkit::object::{DataElement, Dataset, SpecificCharacterSet};
use dcmkit::query::{Key, KeyValue, Level, Matching, Model, Query};
use proptest::prelude::*;

/// The VRs the generator writes values of.
const VRS: [Vr; 9] = [
    Vr::Pn,
    Vr::Lo,
    Vr::Sh,
    Vr::Cs,
    Vr::Da,
    Vr::Tm,
    Vr::Dt,
    Vr::Is,
    Vr::Ds,
];

/// The study-level keys of the Study Root model (PS3.4 Table C.6-5) that are not sequences and
/// have one of [`VRS`] in the dictionary, with that VR; the Unique Key apart.
fn study_keys() -> Vec<(Tag, Vr)> {
    Model::StudyRoot
        .keys(Level::Study)
        .expect("a study level")
        .keys
        .iter()
        .filter(|k| k.tag != tags::STUDY_INSTANCE_UID)
        .filter_map(|k| {
            let vr = dcmkit::dictionary::get(k.tag)?.vr()?;
            VRS.contains(&vr).then_some((k.tag, vr))
        })
        .collect()
}

/// A value of `vr`, as text without padding; `unicode` to allow characters beyond ASCII in the
/// VRs Specific Character Set applies to.
fn value(vr: Vr, unicode: bool) -> BoxedStrategy<String> {
    let date =
        (1900u16..2100, 1u8..=12, 1u8..=28).prop_map(|(y, m, d)| format!("{y:04}{m:02}{d:02}"));
    let time = (0u8..24, 0u8..60, 0u8..60).prop_map(|(h, m, s)| format!("{h:02}{m:02}{s:02}"));
    match vr {
        Vr::Pn if unicode => "[A-Za-zÄÖÜäöüß王東]{1,8}(\\^[A-Za-zÄÖÜäöü]{1,8})?".boxed(),
        Vr::Pn => "[A-Za-z]{1,8}(\\^[A-Za-z]{1,8})?".boxed(),
        Vr::Lo if unicode => "[A-Za-z0-9é][A-Za-z0-9 é]{0,8}[A-Za-z0-9]".boxed(),
        Vr::Lo | Vr::Sh => "[A-Za-z0-9][A-Za-z0-9 ]{0,8}[A-Za-z0-9]".boxed(),
        Vr::Cs => "[A-Z0-9_]{1,10}".boxed(),
        Vr::Da => date.boxed(),
        Vr::Tm => time.boxed(),
        Vr::Dt => (date, time).prop_map(|(d, t)| format!("{d}{t}")).boxed(),
        Vr::Is => (-99_999i32..99_999).prop_map(|n| n.to_string()).boxed(),
        _ => (-9_999i32..9_999, 0u8..100)
            .prop_map(|(n, f)| format!("{n}.{f}"))
            .boxed(),
    }
}

/// One attribute of the data set, and the kind of matching to ask of it: 0 Universal, 1 Single
/// Value, 2 Wild Card or Range, 3 the other side of a range or a `*` pattern.
#[derive(Debug, Clone)]
struct Attribute {
    tag: Tag,
    vr: Vr,
    value: String,
    kind: u8,
    /// Where in the value a wild card goes.
    at: usize,
}

fn attribute(unicode: bool) -> impl Strategy<Value = Attribute> {
    prop::sample::select(study_keys()).prop_flat_map(move |(tag, vr)| {
        (value(vr, unicode), 0u8..4, any::<usize>()).prop_map(move |(value, kind, at)| Attribute {
            tag,
            vr,
            value,
            kind,
            at,
        })
    })
}

/// The data set: the Unique Key and the attributes, each tag once.
fn dataset(uid: &str, attributes: &[Attribute], charset: SpecificCharacterSet) -> Dataset<'static> {
    let mut set = Dataset::new();
    if let Some(term) = charset.term() {
        set.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            padded(term.as_bytes().to_vec(), b' '),
        ));
    }
    set.insert(DataElement::bytes(
        tags::STUDY_INSTANCE_UID,
        Vr::Ui,
        padded(uid.as_bytes().to_vec(), 0),
    ));
    for a in attributes {
        let bytes = if a.vr.uses_specific_character_set() {
            charset.encode(&a.value).expect("encodable").into_owned()
        } else {
            a.value.as_bytes().to_vec()
        };
        set.insert(DataElement::bytes(a.tag, a.vr, padded(bytes, b' ')));
    }
    set
}

fn padded(mut bytes: Vec<u8>, pad: u8) -> Vec<u8> {
    if !bytes.len().is_multiple_of(2) {
        bytes.push(pad);
    }
    bytes
}

/// The matching of `a` built from its own value.
fn matching(a: &Attribute) -> Matching {
    let single = Matching::Single(KeyValue::Text(a.value.clone()));
    match (a.kind, a.vr) {
        (0, _) => Matching::Universal,
        (2, Vr::Da | Vr::Tm | Vr::Dt) => Matching::Range {
            from: Some(a.value.clone()),
            to: Some(a.value.clone()),
        },
        (3, Vr::Da | Vr::Tm | Vr::Dt) => {
            if a.at.is_multiple_of(2) {
                Matching::Range {
                    from: Some(a.value.clone()),
                    to: None,
                }
            } else {
                Matching::Range {
                    from: None,
                    to: Some(a.value.clone()),
                }
            }
        }
        (2, Vr::Pn | Vr::Lo | Vr::Sh | Vr::Cs) => {
            let chars: Vec<char> = a.value.chars().collect();
            let at = a.at % chars.len();
            let pattern: String = chars
                .iter()
                .enumerate()
                .map(|(i, &c)| if i == at { '?' } else { c })
                .collect();
            Matching::WildCard(pattern)
        }
        (3, Vr::Pn | Vr::Lo | Vr::Sh | Vr::Cs) => {
            let chars: Vec<char> = a.value.chars().collect();
            let at = a.at % chars.len();
            let mut pattern: String = chars[..at].iter().collect();
            pattern.push('*');
            Matching::WildCard(pattern)
        }
        _ => single,
    }
}

/// A query of the study level with a key for each attribute, built from its value.
fn query(uid: &str, attributes: &[Attribute], charset: SpecificCharacterSet) -> Query {
    let unique = Key::new(
        tags::STUDY_INSTANCE_UID,
        Vr::Ui,
        Matching::Single(KeyValue::Text(uid.to_owned())),
    )
    .expect("a valid UID");
    let mut query = Query::new(Model::StudyRoot, Level::Study)
        .with_character_set(charset)
        .with_key(unique);
    for a in attributes {
        let key = Key::new(a.tag, a.vr, matching(a)).expect("a valid key");
        query = query.with_key(key);
    }
    query
}

/// Attributes of distinct tags.
fn attributes(unicode: bool) -> impl Strategy<Value = Vec<Attribute>> {
    prop::collection::vec(attribute(unicode), 0..8).prop_map(|mut list| {
        list.sort_by_key(|a| a.tag);
        list.dedup_by_key(|a| a.tag);
        list
    })
}

/// A character set, and attributes whose values it encodes: beyond ASCII only under UTF-8.
fn charset_and_attributes() -> impl Strategy<Value = (SpecificCharacterSet, Vec<Attribute>)> {
    prop_oneof![
        Just((SpecificCharacterSet::Default, false)),
        Just((SpecificCharacterSet::IsoIr192, true)),
    ]
    .prop_flat_map(|(charset, unicode)| (Just(charset), attributes(unicode)))
}

/// The UID of the study.
fn uid() -> impl Strategy<Value = String> {
    "1\\.2\\.[1-9][0-9]{0,6}\\.[0-9]"
}

fn case_changed(value: &str, upper: bool) -> String {
    if upper {
        value.to_uppercase()
    } else {
        value.to_lowercase()
    }
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// A query built from a data set's own values, by every kind of matching its VRs allow,
    /// matches that data set (PS3.4 §C.2.2.2).
    // Covers: REQ-SVC-0003
    #[test]
    fn a_query_of_a_data_sets_own_values_matches_it(
        uid in uid(),
        (charset, attributes) in charset_and_attributes(),
    ) {
        let set = dataset(&uid, &attributes, charset);
        let query = query(&uid, &attributes, charset);
        prop_assert!(query.matches(&set), "{query:?}\n{set:?}");

        // The response holds the keys asked for, with the data set's values.
        let response = query.response(&set);
        for a in &attributes {
            prop_assert_eq!(response.get(a.tag), set.get(a.tag));
        }
    }

    /// Person names match whatever their case, by default.
    // Covers: REQ-SVC-0003
    #[test]
    fn person_names_match_in_any_case(
        uid in uid(),
        name in value(Vr::Pn, false),
        upper: bool,
    ) {
        let stored = person_name(name.clone());
        let set = dataset(&uid, &[stored], SpecificCharacterSet::Default);
        let asked = person_name(case_changed(&name, upper));
        let query = query(&uid, &[asked], SpecificCharacterSet::Default);
        prop_assert!(query.matches(&set));
    }

    /// A valid query reads back from the Identifier it writes as itself.
    // Covers: REQ-SVC-0003
    #[test]
    fn a_query_reads_back_from_its_identifier(
        uid in uid(),
        (charset, attributes) in charset_and_attributes(),
        code in prop::option::of("[A-Z0-9]{1,8}"),
        uids in prop::collection::vec("1\\.2\\.[1-9][0-9]{0,4}", 2..4),
    ) {
        let mut query = query(&uid, &attributes, charset);
        if let Some(code) = code {
            let value = Key::new(tags::CODE_VALUE, Vr::Sh, Matching::Single(KeyValue::Text(code)))
                .expect("a key");
            let meaning = Key::universal(tags::CODE_MEANING, Vr::Lo).expect("a key");
            let sequence = Matching::Sequence(vec![meaning, value]);
            query = query.with_key(
                Key::new(tags::PROCEDURE_CODE_SEQUENCE, Vr::Sq, sequence).expect("a key"),
            );
        }
        let list: Vec<Uid> = uids.iter().map(|u| Uid::new(u).expect("a UID")).collect();
        query = query.with_key(
            Key::new(tags::SOP_CLASSES_IN_STUDY, Vr::Ui, Matching::UidList(list)).expect("a key"),
        );
        query.validate().expect("valid");
        let identifier = query.to_identifier().expect("encodable");
        prop_assert_eq!(Query::from_identifier(Model::StudyRoot, &identifier), Ok(query));
    }

    /// Reading an Identifier of arbitrary elements returns a query or an error, and never panics.
    #[test]
    fn reading_any_identifier_never_panics(
        elements in prop::collection::vec(
            (
                prop::sample::select(all_key_tags()),
                prop::sample::select(ALL_VRS.to_vec()),
                prop::collection::vec(any::<u8>(), 0..24),
            ),
            0..12,
        ),
        level in prop::sample::select(vec!["PATIENT", "STUDY", "SERIES", "IMAGE", "", "X"]),
        model in prop::sample::select(Model::ALL.to_vec()),
    ) {
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(tags::QUERY_RETRIEVE_LEVEL, Vr::Cs, level.as_bytes().to_vec()));
        for (tag, vr, bytes) in elements {
            if vr == Vr::Sq {
                let mut item = Dataset::new();
                item.insert(DataElement::bytes(tags::CODE_VALUE, Vr::Sh, bytes));
                set.insert(DataElement::sequence(tag, vec![item]));
            } else {
                set.insert(DataElement::bytes(tag, vr, bytes));
            }
        }
        if let Ok(query) = Query::from_identifier(model, &set) {
            let _ = query.matches(&set);
            let _ = query.response(&set);
            let _ = query.to_identifier();
        }
    }
}

/// Patient's Name `name`, asked for by Single Value Matching.
fn person_name(name: String) -> Attribute {
    Attribute {
        tag: tags::PATIENT_NAME,
        vr: Vr::Pn,
        value: name,
        kind: 1,
        at: 0,
    }
}

const ALL_VRS: [Vr; 13] = [
    Vr::Pn,
    Vr::Lo,
    Vr::Cs,
    Vr::Da,
    Vr::Tm,
    Vr::Dt,
    Vr::Ui,
    Vr::Is,
    Vr::Us,
    Vr::Sq,
    Vr::Un,
    Vr::Lt,
    Vr::Ae,
];

/// The keys of every level of both models, and the Specific Character Set.
fn all_key_tags() -> Vec<Tag> {
    let mut all = vec![tags::SPECIFIC_CHARACTER_SET];
    for &model in Model::ALL {
        for &level in model.levels() {
            all.extend(
                model
                    .keys(level)
                    .expect("a level")
                    .keys
                    .iter()
                    .map(|k| k.tag),
            );
        }
    }
    all.sort();
    all.dedup();
    all
}
