use crate::core::{Tag, Vr};
use crate::dictionary::{PrivateDictionary, Vm, tags};

use super::{InBandPrivateDictionary, ItemCount, PrivateDefinitionError, item_count, multiplicity};
use crate::object::{DataElement, Dataset, TagPath};

/// A definition of offset `element`, of VR `vr` and the VM values `vm`, keyword `Kw{element}`.
fn definition(element: u16, vr: &str, vm: &[u32]) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.insert(DataElement::from_numbers(tags::PRIVATE_DATA_ELEMENT, Vr::Us, &[element]).unwrap());
    item.insert(
        DataElement::from_numbers(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, Vr::Ul, vm)
            .unwrap(),
    );
    item.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION,
        Vr::Cs,
        vr.as_bytes().to_vec(),
    ));
    item.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_KEYWORD,
        Vr::Uc,
        format!("Kw{element:02X}").into_bytes(),
    ));
    item.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_NAME,
        Vr::Uc,
        format!("Name {element:02X} ").into_bytes(),
    ));
    item
}

/// A definition of offset `element` of VR SQ, VM 1, with the Private Data Element Number of Items
/// (0008,030B) `items`, if any.
fn sequence(element: u16, items: Option<&[u32]>) -> Dataset<'static> {
    let mut item = definition(element, "SQ", &[1]);
    if let Some(items) = items {
        item.insert(
            DataElement::from_numbers(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, Vr::Ul, items)
                .unwrap(),
        );
    }
    item
}

/// An item of (0008,0300) for `creator` in `group` with `definitions`.
fn block(group: u16, creator: &[u8], definitions: Vec<Dataset<'static>>) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.insert(
        DataElement::from_numbers(tags::PRIVATE_GROUP_REFERENCE, Vr::Us, &[group]).unwrap(),
    );
    item.insert(DataElement::bytes(
        tags::PRIVATE_CREATOR_REFERENCE,
        Vr::Lo,
        creator.to_vec(),
    ));
    item.insert(DataElement::sequence(
        tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE,
        definitions,
    ));
    item
}

/// The dictionary of a data set whose (0008,0300) has `blocks`.
fn read(blocks: Vec<Dataset<'static>>) -> InBandPrivateDictionary {
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::sequence(
        tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
        blocks,
    ));
    InBandPrivateDictionary::from_dataset(&dataset)
}

#[test]
fn reads_the_definitions_of_each_block() {
    // Covers: REQ-VAL-0004
    let dictionary = read(vec![
        block(
            0x0009,
            b"ACME 1.0 ",
            vec![
                definition(0x01, "US", &[1]),
                definition(0x02, "DS ", &[1, 3]),
            ],
        ),
        block(0x0019, b"OTHER", vec![sequence(0x01, Some(&[1, 0]))]),
    ]);
    assert!(
        dictionary.problems().is_empty(),
        "{:?}",
        dictionary.problems()
    );
    assert_eq!(dictionary.len(), 3);
    assert!(!dictionary.is_empty());

    let count = dictionary.get("ACME 1.0", 0x0009, 0x01).expect("defined");
    assert_eq!(count.keyword, "Kw01");
    assert_eq!(count.name, "Name 01", "padding removed");
    assert_eq!(count.vrs, [Vr::Us]);
    assert_eq!(count.vm, Some(Vm::fixed(1)));
    let range = dictionary
        .get_tag("ACME 1.0", Tag::new(0x0009, 0x2002))
        .expect("any block");
    assert_eq!(range.vrs, [Vr::Ds]);
    assert_eq!(range.vm, Some(Vm::range(1, 3)));
    let sequence = dictionary.get("OTHER", 0x0019, 0x01).expect("defined");
    assert_eq!(sequence.vrs, [Vr::Sq]);
    assert_eq!(
        dictionary.item_count("OTHER", Tag::new(0x0019, 0x1001)),
        Some(ItemCount { min: 1, max: None })
    );
    assert_eq!(
        dictionary.item_count("ACME 1.0", Tag::new(0x0009, 0x1001)),
        None,
        "no sequence"
    );

    assert!(
        dictionary.get("ACME 1.0", 0x0019, 0x01).is_none(),
        "other group"
    );
    assert!(
        dictionary.get("ACME 1.0", 0x0009, 0x03).is_none(),
        "undefined offset"
    );
    assert!(
        dictionary.get("ACME 1.0 ", 0x0009, 0x01).is_none(),
        "lookups are trimmed"
    );
    assert!(
        dictionary.get("acme 1.0", 0x0009, 0x01).is_none(),
        "case counts"
    );
}

#[test]
fn without_the_sequence_the_dictionary_is_empty() {
    // Covers: REQ-VAL-0004
    let dictionary = InBandPrivateDictionary::from_dataset(&Dataset::new());
    assert!(dictionary.is_empty());
    assert_eq!(dictionary.len(), 0);
    assert!(dictionary.problems().is_empty());
    // Nested in an item, (0008,0300) is not read.
    let mut item = Dataset::new();
    item.insert(DataElement::sequence(
        tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
        vec![block(0x0009, b"ACME", vec![definition(1, "US", &[1])])],
    ));
    let mut dataset = Dataset::new();
    dataset.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    assert!(InBandPrivateDictionary::from_dataset(&dataset).is_empty());
}

#[test]
fn the_value_multiplicity_forms_of_the_standard() {
    // Covers: REQ-VAL-0004
    // PS3.3 §C.12.1.1.7.1 and its examples.
    for (values, stated, vm) in [
        (&[3][..], (3, 3, 1), Vm::fixed(3)),
        (&[1, 3], (1, 3, 1), Vm::range(1, 3)),
        (&[1, 3, 1], (1, 3, 1), Vm::range(1, 3)),
        (&[1, 0], (1, 0, 1), Vm::unbounded(1, 1)),
        (&[1, 0, 1], (1, 0, 1), Vm::unbounded(1, 1)),
        (&[0, 0], (0, 0, 1), Vm::unbounded(0, 1)),
        (&[0, 0, 1], (0, 0, 1), Vm::unbounded(0, 1)),
        (&[3, 0, 3], (3, 0, 3), Vm::unbounded(3, 3)),
        (&[2, 2], (2, 2, 1), Vm::fixed(2)),
        (&[2, 2, 5], (2, 2, 1), Vm::fixed(2)),
        // A stride a `Vm` cannot hold: a looser VM.
        (&[1, 0, 2], (1, 0, 2), Vm::unbounded(1, 1)),
        (&[3, 9, 3], (3, 9, 3), Vm::range(3, 9)),
    ] {
        assert_eq!(multiplicity(values), Ok((stated, vm)), "{values:?}");
    }
    for (values, error) in [
        (&[0][..], PrivateDefinitionError::ZeroVm),
        (&[1, 3, 0], PrivateDefinitionError::ZeroStride),
        (&[1, 0, 0], PrivateDefinitionError::ZeroStride),
        (
            &[3, 1],
            PrivateDefinitionError::MaxBelowMin { min: 3, max: 1 },
        ),
        (
            &[1, 2, 3, 4],
            PrivateDefinitionError::VmValueCount { count: 4 },
        ),
    ] {
        assert_eq!(multiplicity(values), Err(error), "{values:?}");
    }
}

/// The data set of [`malformed_definitions_are_problems_and_skipped`]: in its first block, one
/// usable definition, of offset 09, after seven the standard does not allow and one with several
/// VRs, which is skipped silently; then three blocks
/// of groups that are not private.
fn malformed() -> InBandPrivateDictionary {
    read(vec![
        block(
            0x0009,
            b"ACME",
            vec![
                definition(0x0101, "US", &[1]),
                definition(0x02, "QQ", &[1]),
                definition(0x03, "US", &[0]),
                definition(0x04, "US", &[1, 2, 0]),
                definition(0x05, "US", &[4, 2]),
                definition(0x06, "US", &[1, 2, 3, 4]),
                definition(0x07, "SQ", &[1, 0]),
                definition(0x08, "US\\SS", &[1]),
                definition(0x09, "US", &[1]),
            ],
        ),
        block(0x0008, b"EVEN", vec![definition(0x01, "US", &[1])]),
        block(0x0007, b"RESERVED", vec![definition(0x01, "US", &[1])]),
        block(0xFFFF, b"RESERVED", vec![]),
    ])
}

#[test]
fn malformed_definitions_are_problems_and_skipped() {
    // Covers: REQ-VAL-0004
    use PrivateDefinitionError as E;
    let dictionary = malformed();
    let found: Vec<_> = dictionary
        .problems()
        .iter()
        .map(|problem| (problem.definition_item, problem.error.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (Some(0), E::ElementNumberTooLarge { element: 0x0101 }),
            (
                Some(1),
                E::UnknownVr {
                    code: "QQ".to_owned()
                }
            ),
            (Some(2), E::ZeroVm),
            (Some(3), E::ZeroStride),
            (Some(4), E::MaxBelowMin { min: 4, max: 2 }),
            (Some(5), E::VmValueCount { count: 4 }),
            (Some(6), E::SequenceVmNotOne),
            (None, E::NotPrivateGroup { group: 0x0008 }),
            (None, E::NotPrivateGroup { group: 0x0007 }),
            (None, E::NotPrivateGroup { group: 0xFFFF }),
        ]
    );
    let blocks: Vec<usize> = dictionary
        .problems()
        .iter()
        .map(|problem| problem.characteristics_item)
        .collect();
    assert_eq!(blocks, [0, 0, 0, 0, 0, 0, 0, 1, 2, 3]);
    assert_eq!(dictionary.len(), 1, "only (0009,xx09)");
    assert!(dictionary.get("ACME", 0x0009, 0x09).is_some());
    assert!(dictionary.get("EVEN", 0x0008, 0x01).is_none());
}

#[test]
fn a_problem_names_its_attribute() {
    // Covers: REQ-VAL-0004
    let dictionary = malformed();
    let problem = &dictionary.problems()[1];
    assert_eq!(
        problem.tag(),
        tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION
    );
    assert_eq!(
        problem.path(),
        TagPath::from_element_path(
            &[
                (tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, 0),
                (tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, 1),
            ],
            tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION
        )
    );
    assert_eq!(
        problem.error.to_string(),
        "Private Data Element Value Representation (0008,030A) \"QQ\" is no VR"
    );
    let group = &dictionary.problems()[7];
    assert_eq!(group.tag(), tags::PRIVATE_GROUP_REFERENCE);
    assert_eq!(
        group.path(),
        TagPath::from_element_path(
            &[(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, 1)],
            tags::PRIVATE_GROUP_REFERENCE
        )
    );
    let multiplicity = &dictionary.problems()[3];
    assert_eq!(
        multiplicity.tag(),
        tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY
    );
    assert_eq!(dictionary.problems()[0].tag(), tags::PRIVATE_DATA_ELEMENT);
}

#[test]
fn incomplete_definitions_are_skipped_silently() {
    // Covers: REQ-VAL-0004
    let without = |tag: Tag| {
        let mut item = definition(0x01, "US", &[1]);
        item.remove(tag);
        item
    };
    let empty = |tag: Tag, vr: Vr| {
        let mut item = definition(0x01, "US", &[1]);
        item.insert(DataElement::bytes(tag, vr, &b"  "[..]));
        item
    };
    let mut wrong_vr = definition(0x01, "US", &[1]);
    wrong_vr
        .insert(DataElement::from_numbers(tags::PRIVATE_DATA_ELEMENT, Vr::Ul, &[1_u32]).unwrap());
    let mut two_numbers = definition(0x01, "US", &[1]);
    two_numbers.insert(
        DataElement::from_numbers(tags::PRIVATE_DATA_ELEMENT, Vr::Us, &[1_u16, 2]).unwrap(),
    );
    let mut empty_vm = definition(0x01, "US", &[1]);
    empty_vm.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY,
        Vr::Ul,
        Vec::new(),
    ));
    for item in [
        without(tags::PRIVATE_DATA_ELEMENT),
        without(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY),
        without(tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION),
        without(tags::PRIVATE_DATA_ELEMENT_KEYWORD),
        without(tags::PRIVATE_DATA_ELEMENT_NAME),
        empty(tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION, Vr::Cs),
        empty(tags::PRIVATE_DATA_ELEMENT_KEYWORD, Vr::Uc),
        empty(tags::PRIVATE_DATA_ELEMENT_NAME, Vr::Uc),
        wrong_vr,
        two_numbers,
        empty_vm,
    ] {
        let dictionary = read(vec![block(0x0009, b"ACME", vec![item.clone()])]);
        assert!(dictionary.is_empty(), "{item:?}");
        assert!(dictionary.problems().is_empty(), "{item:?}");
    }
    // A block without its group, its creator, or with an empty or several-valued creator.
    let mut no_group = block(0x0009, b"ACME", vec![definition(1, "US", &[1])]);
    no_group.remove(tags::PRIVATE_GROUP_REFERENCE);
    let mut no_creator = block(0x0009, b"ACME", vec![definition(1, "US", &[1])]);
    no_creator.remove(tags::PRIVATE_CREATOR_REFERENCE);
    for item in [
        no_group,
        no_creator,
        block(0x0009, b"   ", vec![definition(1, "US", &[1])]),
        block(0x0009, b"A\\B", vec![definition(1, "US", &[1])]),
        block(0x0009, b"\xFF", vec![definition(1, "US", &[1])]),
    ] {
        let dictionary = read(vec![item]);
        assert!(dictionary.is_empty());
        assert!(dictionary.problems().is_empty());
    }
}

#[test]
fn un_gives_neither_vr_nor_vm() {
    // Covers: REQ-VAL-0004
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![definition(1, "UN", &[2])],
    )]);
    let entry = dictionary.get("ACME", 0x0009, 0x01).expect("defined");
    assert!(entry.vrs.is_empty());
    assert_eq!(entry.vm, None);
    assert_eq!(entry.keyword, "Kw01");
}

#[test]
fn identical_definitions_are_one_and_differing_ones_none() {
    // Covers: REQ-VAL-0004
    let dictionary = read(vec![
        block(
            0x0009,
            b"ACME",
            vec![
                definition(0x01, "US", &[1]),
                definition(0x01, "US ", &[1, 1]),
                definition(0x02, "US", &[1]),
            ],
        ),
        // The same creator in another item: the same element differently, and a new one.
        block(
            0x0009,
            b"ACME",
            vec![definition(0x02, "SS", &[1]), definition(0x03, "US", &[1])],
        ),
        // The same offset, by another creator or in another group: other elements.
        block(0x0009, b"OTHER", vec![definition(0x02, "LO", &[1])]),
        block(0x0011, b"ACME", vec![definition(0x02, "LO", &[1])]),
    ]);
    assert_eq!(
        dictionary.problems().len(),
        1,
        "{:?}",
        dictionary.problems()
    );
    let problem = &dictionary.problems()[0];
    assert_eq!(
        (problem.characteristics_item, problem.definition_item),
        (1, Some(0))
    );
    assert_eq!(
        problem.error,
        PrivateDefinitionError::Conflicting {
            group: 0x0009,
            offset: 0x02,
            earlier: (0, 2),
        }
    );
    assert_eq!(problem.tag(), tags::PRIVATE_DATA_ELEMENT);
    assert_eq!(
        problem.error.to_string(),
        "element 02 in group 0009 of the block's Private Creator Reference (0008,0302) is \
         defined with another VR, VM, number of items or keyword in \
         (0008,0300)[0].(0008,0310)[2]"
    );
    assert!(dictionary.get("ACME", 0x0009, 0x01).is_some(), "identical");
    assert!(
        dictionary.get("ACME", 0x0009, 0x02).is_none(),
        "conflicting"
    );
    assert!(dictionary.get("ACME", 0x0009, 0x03).is_some());
    assert!(dictionary.get("OTHER", 0x0009, 0x02).is_some());
    assert!(dictionary.get("ACME", 0x0011, 0x02).is_some());
    assert_eq!(dictionary.len(), 4);
}

#[test]
fn a_keyword_differing_alone_conflicts() {
    // Covers: REQ-VAL-0004
    let mut renamed = definition(0x01, "US", &[1]);
    renamed.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_KEYWORD,
        Vr::Uc,
        &b"Other"[..],
    ));
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![
            definition(0x01, "US", &[1]),
            renamed,
            definition(0x01, "US", &[1]),
        ],
    )]);
    assert_eq!(dictionary.problems().len(), 1);
    assert!(dictionary.is_empty());
}

#[test]
fn a_name_differing_alone_is_no_conflict_and_the_first_is_kept() {
    // Covers: REQ-VAL-0004
    // PS3.3 §C.12.1.1.7: the element number and the keyword are the pair that identifies it.
    let mut renamed = definition(0x01, "US", &[1]);
    renamed.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_NAME,
        Vr::Uc,
        &b"Another Name"[..],
    ));
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![definition(0x01, "US", &[1]), renamed],
    )]);
    assert!(
        dictionary.problems().is_empty(),
        "{:?}",
        dictionary.problems()
    );
    let entry = dictionary.get("ACME", 0x0009, 0x01).expect("defined");
    assert_eq!(entry.name, "Name 01");
}

#[test]
fn several_values_are_skipped_silently() {
    // Covers: REQ-VAL-0004
    let with = |tag: Tag, vr: Vr, value: &'static [u8]| {
        let mut item = definition(0x01, "US", &[1]);
        item.insert(DataElement::bytes(tag, vr, value));
        item
    };
    for item in [
        with(
            tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION,
            Vr::Cs,
            b"US\\SS ",
        ),
        with(
            tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION,
            Vr::Cs,
            b"QQ\\RR ",
        ),
        with(tags::PRIVATE_DATA_ELEMENT_KEYWORD, Vr::Uc, b"A\\B "),
        with(tags::PRIVATE_DATA_ELEMENT_NAME, Vr::Uc, b"A\\B "),
    ] {
        let dictionary = read(vec![block(0x0009, b"ACME", vec![item.clone()])]);
        assert!(dictionary.is_empty(), "{item:?}");
        assert!(dictionary.problems().is_empty(), "{item:?}");
    }
}

#[test]
fn a_long_creator_is_held_once_per_block_not_per_definition() {
    // Covers: REQ-VAL-0004
    // A creator of 64 KiB, with many definitions that all conflict with the first: neither the
    // entries nor the problems hold a copy of the creator per definition.
    let creator = vec![b'C'; 64 * 1024];
    let mut definitions = vec![definition(0x01, "US", &[1])];
    let many = if cfg!(miri) { 20 } else { 2000 };
    definitions.extend((0..many).map(|_| definition(0x01, "SS", &[1])));
    let dictionary = read(vec![block(0x0009, &creator, definitions)]);
    assert_eq!(dictionary.problems().len(), many);
    for problem in dictionary.problems() {
        // The variant holds numbers alone: nothing of the creator.
        assert!(matches!(
            problem.error,
            PrivateDefinitionError::Conflicting {
                group: 0x0009,
                offset: 0x01,
                earlier: (0, 0),
            }
        ));
        assert!(problem.error.to_string().len() < 200);
    }
    assert!(dictionary.is_empty(), "the conflicting element is dropped");
    // The creator's map is copied once for the block (and dropped when it is left empty).
    assert!(dictionary.creators.len() <= 1);
}

#[test]
fn names_are_decoded_under_the_items_character_set() {
    // Covers: REQ-VAL-0004
    let mut item = definition(0x01, "US", &[1]);
    item.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_NAME,
        Vr::Uc,
        &b"Gr\xF6\xDFe"[..],
    ));
    let mut latin1 = item.clone();
    latin1.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        &b"ISO_IR 100"[..],
    ));
    let dictionary = read(vec![block(0x0009, b"ACME", vec![latin1])]);
    assert_eq!(
        dictionary.get("ACME", 0x0009, 0x01).map(|e| e.name),
        Some("Größe")
    );
    // Undecodable under the default repertoire: replacement characters.
    let dictionary = read(vec![block(0x0009, b"ACME", vec![item])]);
    assert_eq!(
        dictionary.get("ACME", 0x0009, 0x01).map(|e| e.name),
        Some("Gr\u{FFFD}\u{FFFD}e")
    );
}

#[test]
fn the_number_of_items_forms_of_the_standard() {
    // Covers: REQ-VAL-0004
    // PS3.3 §C.12.1.1.7.2: one value, exactly that many; two, the minimum and the maximum, 0 for
    // no bound.
    for (values, count) in [
        (&[3][..], ItemCount::exact(3)),
        (&[0], ItemCount::exact(0)),
        (
            &[1, 3],
            ItemCount {
                min: 1,
                max: Some(3),
            },
        ),
        (&[2, 2], ItemCount::exact(2)),
        (&[1, 0], ItemCount { min: 1, max: None }),
        (&[0, 0], ItemCount { min: 0, max: None }),
    ] {
        assert_eq!(item_count(values), Ok(count), "{values:?}");
    }
    for (values, error) in [
        (
            &[3, 1][..],
            PrivateDefinitionError::ItemCountMaxBelowMin { min: 3, max: 1 },
        ),
        (
            &[1, 2, 1],
            PrivateDefinitionError::ItemCountValueCount { count: 3 },
        ),
    ] {
        assert_eq!(item_count(values), Err(error), "{values:?}");
    }
}

#[test]
fn an_item_count_contains_the_counts_it_allows() {
    // Covers: REQ-VAL-0004
    let exact = ItemCount::exact(2);
    assert!(!exact.contains(1) && exact.contains(2) && !exact.contains(3));
    let empty = ItemCount::exact(0);
    assert!(empty.contains(0) && !empty.contains(1));
    let range = ItemCount {
        min: 1,
        max: Some(3),
    };
    assert!(!range.contains(0) && range.contains(1) && range.contains(3) && !range.contains(4));
    let open = ItemCount { min: 2, max: None };
    assert!(!open.contains(1) && open.contains(2) && open.contains(usize::MAX));
    assert_eq!(exact.to_string(), "2");
    assert_eq!(range.to_string(), "1-3");
    assert_eq!(open.to_string(), "2-n");
}

#[test]
fn the_number_of_items_of_each_sequence_is_read() {
    // Covers: REQ-VAL-0004
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![
            sequence(0x01, Some(&[2])),
            sequence(0x02, Some(&[1, 3])),
            sequence(0x03, Some(&[0, 0])),
            sequence(0x04, Some(&[0])),
        ],
    )]);
    assert!(
        dictionary.problems().is_empty(),
        "{:?}",
        dictionary.problems()
    );
    let count = |offset: u16| dictionary.item_count("ACME", Tag::new(0x0009, 0x1000 | offset));
    assert_eq!(count(0x01), Some(ItemCount::exact(2)));
    assert_eq!(
        count(0x02),
        Some(ItemCount {
            min: 1,
            max: Some(3)
        })
    );
    assert_eq!(count(0x03), Some(ItemCount { min: 0, max: None }));
    assert_eq!(count(0x04), Some(ItemCount::exact(0)));
    assert_eq!(count(0x05), None, "undefined");
    assert_eq!(
        dictionary.item_count("ACME", Tag::new(0x0009, 0x0010)),
        None,
        "a Private Creator"
    );
    assert_eq!(
        dictionary.item_count("ACME", Tag::new(0x0011, 0x1001)),
        None,
        "another group"
    );
}

#[test]
fn a_bad_number_of_items_is_a_problem_that_keeps_the_definition() {
    // Covers: REQ-VAL-0004
    use PrivateDefinitionError as E;
    let mut empty = sequence(0x02, None);
    empty.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS,
        Vr::Ul,
        Vec::new(),
    ));
    let mut counted = definition(0x05, "US", &[1]);
    counted.insert(
        DataElement::from_numbers(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, Vr::Ul, &[1_u32])
            .unwrap(),
    );
    // Not readable as UL: no number of items, and no problem here.
    let mut other_vr = sequence(0x06, None);
    other_vr.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS,
        Vr::Us,
        &[1, 0][..],
    ));
    let mut short = sequence(0x07, None);
    short.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS,
        Vr::Ul,
        &[1, 0][..],
    ));
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![
            sequence(0x01, None),
            empty,
            sequence(0x03, Some(&[3, 1])),
            sequence(0x04, Some(&[1, 2, 1])),
            counted,
            other_vr,
            short,
        ],
    )]);
    let found: Vec<_> = dictionary
        .problems()
        .iter()
        .map(|problem| (problem.definition_item, problem.error.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (Some(0), E::MissingItemCount),
            (Some(1), E::MissingItemCount),
            (Some(2), E::ItemCountMaxBelowMin { min: 3, max: 1 }),
            (Some(3), E::ItemCountValueCount { count: 3 }),
            (Some(4), E::ItemCountNotSequence { vr: Vr::Us }),
        ]
    );
    for problem in dictionary.problems() {
        assert!(!problem.error.drops_definition(), "{problem:?}");
        assert_eq!(problem.tag(), tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS);
    }
    assert_eq!(
        dictionary.problems()[0].path(),
        TagPath::from_element_path(
            &[
                (tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, 0),
                (tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, 0),
            ],
            tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS
        )
    );
    assert_eq!(
        dictionary.problems()[0].error.to_string(),
        "Private Data Element Number of Items (0008,030B) is absent or empty, which PS3.3 Table \
         C.12-1 requires of a sequence"
    );
    // Every definition is in use, with its VR and VM, and none with a number of items.
    assert_eq!(dictionary.len(), 7);
    for offset in 1..=7_u16 {
        let tag = Tag::new(0x0009, 0x1000 | offset);
        assert!(dictionary.get_tag("ACME", tag).is_some(), "{tag}");
        assert_eq!(dictionary.item_count("ACME", tag), None, "{tag}");
    }
    assert!(E::ZeroVm.drops_definition());
}

#[test]
fn definitions_differing_in_their_number_of_items_conflict() {
    // Covers: REQ-VAL-0004
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![
            sequence(0x01, Some(&[1])),
            sequence(0x01, Some(&[1, 2])),
            // The same count in another form: one definition.
            sequence(0x02, Some(&[2])),
            sequence(0x02, Some(&[2, 2])),
            // One that states none takes the other's count, in either order.
            sequence(0x03, None),
            sequence(0x03, Some(&[1, 0])),
            sequence(0x04, Some(&[3])),
            sequence(0x04, None),
        ],
    )]);
    let found: Vec<_> = dictionary
        .problems()
        .iter()
        .map(|problem| (problem.definition_item, problem.error.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (
                Some(1),
                PrivateDefinitionError::Conflicting {
                    group: 0x0009,
                    offset: 0x01,
                    earlier: (0, 0),
                }
            ),
            (Some(4), PrivateDefinitionError::MissingItemCount),
            (Some(7), PrivateDefinitionError::MissingItemCount),
        ]
    );
    let count = |offset: u16| dictionary.item_count("ACME", Tag::new(0x0009, 0x1000 | offset));
    assert!(
        dictionary.get("ACME", 0x0009, 0x01).is_none(),
        "conflicting"
    );
    assert_eq!(count(0x01), None);
    assert_eq!(count(0x02), Some(ItemCount::exact(2)));
    assert_eq!(count(0x03), Some(ItemCount { min: 1, max: None }));
    assert_eq!(count(0x04), Some(ItemCount::exact(3)));
}

#[test]
fn a_conflict_of_the_number_of_items_names_the_definition_it_came_from() {
    // Covers: REQ-VAL-0004
    // The first states none, the second gives 2, the third 3: the third conflicts with the second.
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![
            sequence(0x01, None),
            sequence(0x01, Some(&[2])),
            sequence(0x01, Some(&[3])),
            // Differing in more than the count: the first is named.
            sequence(0x02, None),
            sequence(0x02, Some(&[2])),
            definition(0x02, "LO", &[1]),
        ],
    )]);
    let conflicts: Vec<_> = dictionary
        .problems()
        .iter()
        .filter_map(|problem| match problem.error {
            PrivateDefinitionError::Conflicting {
                offset, earlier, ..
            } => Some((problem.definition_item, offset, earlier)),
            _ => None,
        })
        .collect();
    assert_eq!(
        conflicts,
        [(Some(2), 0x01, (0, 1)), (Some(5), 0x02, (0, 3))],
        "{:?}",
        dictionary.problems()
    );
    assert!(dictionary.is_empty());
}

#[test]
fn an_item_count_problem_and_a_conflict_are_two_problems_of_one_item() {
    // Covers: REQ-VAL-0004
    // At most two problems per item: one of its number of items, one of anything else.
    let dictionary = read(vec![block(
        0x0009,
        b"ACME",
        vec![definition(0x01, "US", &[1]), sequence(0x01, None)],
    )]);
    let found: Vec<_> = dictionary
        .problems()
        .iter()
        .map(|problem| (problem.definition_item, problem.error.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (Some(1), PrivateDefinitionError::MissingItemCount),
            (
                Some(1),
                PrivateDefinitionError::Conflicting {
                    group: 0x0009,
                    offset: 0x01,
                    earlier: (0, 0),
                }
            ),
        ]
    );
}

#[test]
fn a_number_of_items_of_un_is_present_for_a_vr_other_than_sq() {
    // Covers: REQ-VAL-0004
    // Table C.12-1: required if the VR is SQ; for UN, read as written, it shall not be included.
    let mut item = definition(0x01, "UN", &[1]);
    item.insert(
        DataElement::from_numbers(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, Vr::Ul, &[1_u32])
            .unwrap(),
    );
    let dictionary = read(vec![block(0x0009, b"ACME", vec![item])]);
    assert_eq!(
        dictionary
            .problems()
            .iter()
            .map(|problem| problem.error.clone())
            .collect::<Vec<_>>(),
        [PrivateDefinitionError::ItemCountNotSequence { vr: Vr::Un }]
    );
    assert!(dictionary.get("ACME", 0x0009, 0x01).is_some());
    assert_eq!(
        dictionary.item_count("ACME", Tag::new(0x0009, 0x1001)),
        None
    );
}

#[test]
fn an_item_count_with_its_maximum_below_its_minimum_contains_nothing() {
    // Covers: REQ-VAL-0004
    let inverted = ItemCount {
        min: 3,
        max: Some(1),
    };
    assert!((0..6).all(|count| !inverted.contains(count)));
}

proptest::proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 8))]

    #[test]
    fn a_multiplicity_accepts_every_count_the_definition_allows(
        min in 0u32..20,
        span in 0u32..20,
        stride in 1u32..6,
        bounded: bool,
    ) {
        // Covers: REQ-VAL-0004
        let max = if bounded { min + span } else { 0 };
        let values = [min, max, stride];
        // A bounded range of one count: as (min) alone, unless min is 0, which is open.
        let Ok((stated, vm)) = multiplicity(&values) else {
            proptest::prop_assert!(false, "{values:?} is a multiplicity");
            return Ok(());
        };
        proptest::prop_assert_eq!(stated.0, min);
        // Every count min + k * stride up to the bound (or a while) is accepted; none below min.
        let top = if max == 0 { min + 10 * stride } else { max };
        let mut count = min;
        while count <= top {
            if count > 0 {
                proptest::prop_assert!(vm.contains(count as usize), "{values:?} {vm} {count}");
            }
            count += stride;
        }
        if min > 0 {
            proptest::prop_assert!(!vm.contains((min - 1) as usize), "{values:?} {vm}");
        }
        if max != 0 {
            proptest::prop_assert!(!vm.contains((max + 1) as usize), "{values:?} {vm}");
        }
        // Exact where a `Vm` can be: no bound, min a multiple of the stride.
        if max == 0 && min.is_multiple_of(stride) {
            proptest::prop_assert_eq!(vm, Vm::unbounded(min, stride));
        }
    }

    #[test]
    fn any_values_read_or_fail_without_panicking(values in proptest::collection::vec(0u32..8, 0..6)) {
        // Covers: REQ-VAL-0004
        if values.is_empty() {
            return Ok(());
        }
        if let Ok((stated, vm)) = multiplicity(&values) {
            proptest::prop_assert_eq!(stated.0, vm.min());
        }
    }

    #[test]
    fn a_number_of_items_allows_exactly_the_counts_it_states(
        values in proptest::collection::vec(0u32..8, 1..4),
        count in 0usize..12,
    ) {
        // Covers: REQ-VAL-0004
        let found = item_count(&values);
        // PS3.3 §C.12.1.1.7.2: n alone; min and max, 0 for no bound.
        let expected = match *values.as_slice() {
            [n] => Some(count == n as usize),
            [min, 0] => Some(count >= min as usize),
            [min, max] if max >= min => Some((min as usize..=max as usize).contains(&count)),
            _ => None,
        };
        proptest::prop_assert_eq!(found.ok().map(|items| items.contains(count)), expected);
    }
}
