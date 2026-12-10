use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{PrivateDictionary, Vm, tags};

use super::{InBandPrivateDictionary, PrivateDefinitionError, multiplicity};
use crate::{DataElement, Dataset};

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
        block(0x0019, b"OTHER", vec![definition(0x01, "SQ", &[1])]),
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
        (
            vec![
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
        (
            vec![(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, 1)],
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
         defined with another VR, VM or keyword in (0008,0300)[0]/(0008,0310)[2]"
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
}
