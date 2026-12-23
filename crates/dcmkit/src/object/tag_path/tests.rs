use super::{PathStep, TagPath};
use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::object::dataset::Dataset;
use crate::object::element::DataElement;
use proptest::prelude::*;

#[test]
fn paths_are_written_as_dcmtk_writes_them() {
    let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
    let path = TagPath::new(vec![
        PathStep::item(sequence, 0),
        PathStep::item(sequence, 12),
        PathStep::element(tags::REFERENCED_SOP_INSTANCE_UID),
    ]);
    assert_eq!(
        path.to_string(),
        "(0008,1140)[0].(0008,1140)[12].(0008,1155)"
    );
    assert_eq!(
        TagPath::new(vec![PathStep::item(tags::PIXEL_DATA, 0)]).to_string(),
        "(7FE0,0010)[0]"
    );
    assert_eq!(
        TagPath::new(vec![
            PathStep::element(sequence),
            PathStep::element(Tag::new(0x0009, 0x1001)),
        ])
        .to_string(),
        "(0008,1140).(0009,1001)",
        "an element found directly inside a sequence"
    );
    assert_eq!(
        TagPath::element(tags::PATIENT_ID).to_string(),
        "(0010,0020)"
    );
    assert_eq!(TagPath::root().to_string(), "");
    assert!(TagPath::root().is_empty());
    assert_eq!(TagPath::default(), TagPath::root());
}

#[test]
fn element_paths_name_data_elements_only() {
    let element = TagPath::element(tags::PATIENT_ID);
    assert_eq!(element.element_path(), Some((vec![], tags::PATIENT_ID)));
    assert_eq!(TagPath::root().element_path(), None);
    let item = TagPath::new(vec![PathStep::item(tags::REFERENCED_STUDY_SEQUENCE, 0)]);
    assert_eq!(item.element_path(), None, "names an item");
    let gap = TagPath::new(vec![
        PathStep::element(tags::REFERENCED_STUDY_SEQUENCE),
        PathStep::element(tags::REFERENCED_SOP_CLASS_UID),
    ]);
    assert_eq!(gap.element_path(), None, "no item on an inner step");
}

#[test]
fn push_and_pop_go_one_level_in_and_out() {
    let mut path = TagPath::root();
    path.push(PathStep::item(tags::CONTENT_SEQUENCE, 1));
    path.push(PathStep::element(tags::CODE_VALUE));
    assert_eq!(path.to_string(), "(0040,A730)[1].(0008,0100)");
    assert_eq!(path.pop(), Some(PathStep::element(tags::CODE_VALUE)));
    assert_eq!(path.pop(), Some(PathStep::item(tags::CONTENT_SEQUENCE, 1)));
    assert_eq!(path.pop(), None);
}

/// The steps of `text`, read by the grammar [`TagPath`]'s text form documents: `None` where
/// `text` does not follow it.
fn read_grammar(text: &str) -> Option<Vec<PathStep>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    text.split('.')
        .map(|step| {
            let (tag, rest) = (step.get(..11)?, step.get(11..)?);
            let hex = |field: &str| {
                (field.len() == 4
                    && field
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)))
                .then(|| u16::from_str_radix(field, 16).ok())
                .flatten()
            };
            let inner = tag.strip_prefix('(')?.strip_suffix(')')?;
            let (group, element) = inner.split_once(',')?;
            let tag = Tag::new(hex(group)?, hex(element)?);
            let item = if rest.is_empty() {
                None
            } else {
                let digits = rest.strip_prefix('[')?.strip_suffix(']')?;
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                Some(digits.parse().ok()?)
            };
            Some(PathStep { tag, item })
        })
        .collect()
}

/// Tags of the dictionary's literal entries.
fn dictionary_tag() -> impl Strategy<Value = Tag> {
    let entries = crate::dictionary::entries();
    (0..entries.len()).prop_map(move |index| entries[index].tag)
}

fn step() -> impl Strategy<Value = PathStep> {
    (dictionary_tag(), proptest::option::of(0usize..4))
        .prop_map(|(tag, item)| PathStep { tag, item })
}

/// A data set holding a data element at `path`, which names one: each inner step's sequence
/// has empty items before the one the path goes on in.
fn holding(inner: &[PathStep], tag: Tag) -> Dataset<'static> {
    let mut set = Dataset::new();
    match inner.split_first() {
        None => {
            set.insert(DataElement::bytes(tag, Vr::Un, vec![1, 2]));
        }
        Some((first, rest)) => {
            let index = first.item.unwrap_or_default();
            let mut items = vec![Dataset::new(); index];
            items.push(holding(rest, tag));
            set.insert(DataElement::sequence(first.tag, items));
        }
    }
    set
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// The text form follows the documented grammar, and reads back by it to the same steps.
    #[test]
    fn the_text_form_follows_the_grammar(steps in proptest::collection::vec(step(), 0..6)) {
        let path = TagPath::new(steps.clone());
        prop_assert_eq!(read_grammar(&path.to_string()), Some(steps));
    }

    /// `get_path` finds the data element a path names in a data set that holds one there, and
    /// nothing for a path that names no data element.
    #[test]
    fn get_path_agrees_with_element_path(steps in proptest::collection::vec(step(), 1..5)) {
        let path = TagPath::new(steps.clone());
        let (last, inner) = steps.split_last().expect("one step at least");
        let set = holding(inner, last.tag);
        let found = set.get_path(&path);
        match path.element_path() {
            Some(_) => {
                prop_assert_eq!(found.map(|element| element.tag), Some(last.tag));
            }
            None => prop_assert!(found.is_none()),
        }
    }
}
