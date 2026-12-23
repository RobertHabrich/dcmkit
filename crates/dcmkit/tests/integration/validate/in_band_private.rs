//! VR and VM of private data elements through the description a data set gives of them, its
//! Private Data Element Characteristics Sequence (0008,0300) (REQ-VAL-0004; PS3.3 §C.12.1.1.7),
//! alone and beside a given private dictionary; definitions the standard does not allow (V0206).

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{PrivateDictionary, PrivateEntry, Vm, tags};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::validate::{
    Finding, PathStep, Rule, Severity, TagPath, ValidateOptions, validate_with,
};

/// A definition of offset `element`, of VR `vr` and the VM values `vm`.
fn definition(element: u16, vr: &str, vm: &[u32]) -> Dataset<'static> {
    let mut item = Dataset::new();
    item.set_u16s(tags::PRIVATE_DATA_ELEMENT, &[element])
        .unwrap();
    item.set_u32s(tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY, vm)
        .unwrap();
    item.insert(DataElement::bytes(
        tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION,
        Vr::Cs,
        vr.as_bytes().to_vec(),
    ));
    item.set_str(tags::PRIVATE_DATA_ELEMENT_KEYWORD, "AcmeThing")
        .unwrap();
    item.set_str(tags::PRIVATE_DATA_ELEMENT_NAME, "Acme In-Band Thing")
        .unwrap();
    item
}

/// A data set whose (0008,0300) describes, for `"ACME 1.0"` in group 0009, `definitions`, and
/// whose block 0x10 of group 0009 is reserved by it and holds `elements`.
fn dataset(definitions: Vec<Dataset<'static>>, elements: &[(u16, Vr, &[u8])]) -> Dataset<'static> {
    let mut block = Dataset::new();
    block
        .set_u16s(tags::PRIVATE_GROUP_REFERENCE, &[0x0009])
        .unwrap();
    block
        .set_str(tags::PRIVATE_CREATOR_REFERENCE, "ACME 1.0")
        .unwrap();
    block
        .set_sequence(tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, definitions)
        .unwrap();
    let mut dataset = Dataset::new();
    dataset
        .set_sequence(
            tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
            vec![block],
        )
        .unwrap();
    dataset.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        &b"ACME 1.0"[..],
    ));
    for &(element, vr, value) in elements {
        dataset.insert(DataElement::bytes(
            Tag::new(0x0009, element),
            vr,
            value.to_vec(),
        ));
    }
    dataset
}

/// The private elements of a test case: offset in group 0009, VR and value.
type Elements = &'static [(u16, Vr, &'static [u8])];

/// The findings of the V02xx rules.
fn vr_vm(dataset: &Dataset<'_>, options: &ValidateOptions<'_>) -> Vec<Finding> {
    validate_with(dataset, options)
        .findings
        .into_iter()
        .filter(|finding| (200..300).contains(&finding.rule.number()))
        .collect()
}

/// A given dictionary that says offset 0x01 of `"ACME 1.0"` in 0009 is SS, VM 1.
struct Given;

impl PrivateDictionary for Given {
    fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
        (creator == "ACME 1.0" && group == 0x0009 && offset == 0x01).then_some(PrivateEntry {
            keyword: "",
            name: "Acme Given Thing",
            vrs: &[Vr::Ss],
            vm: Some(Vm::fixed(1)),
        })
    }
}

#[test]
fn the_data_sets_own_definitions_check_its_private_elements() {
    // Covers: REQ-VAL-0004
    let data = dataset(
        vec![
            definition(0x01, "US", &[1]),
            definition(0x02, "DS", &[1, 2]),
        ],
        &[(0x1001, Vr::Ss, &[0, 0]), (0x1002, Vr::Ds, b"1\\2\\3 ")],
    );
    let found = vr_vm(&data, &ValidateOptions::new());
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(found[0].rule, Rule::VrMismatch);
    assert_eq!(found[0].path, TagPath::element(Tag::new(0x0009, 0x1001)));
    assert_eq!(
        found[0].message,
        "Acme In-Band Thing (0009,1001) is encoded with VR SS; the Private Data Element \
         Characteristics Sequence (0008,0300) gives US"
    );
    assert_eq!(found[1].rule, Rule::VmMismatch);
    assert!(
        found[1].message.contains("gives VM 1-2"),
        "{}",
        found[1].message
    );

    let good = dataset(
        vec![
            definition(0x01, "US", &[1]),
            definition(0x02, "DS", &[1, 2]),
        ],
        &[(0x1001, Vr::Us, &[0, 0]), (0x1002, Vr::Ds, b"1\\2 ")],
    );
    assert!(vr_vm(&good, &ValidateOptions::new()).is_empty());
}

#[test]
fn the_definitions_apply_in_nested_items() {
    // Covers: REQ-VAL-0004
    let mut data = dataset(vec![definition(0x01, "US", &[1])], &[]);
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0042),
        Vr::Lo,
        &b"ACME 1.0 "[..],
    ));
    item.insert(DataElement::bytes(
        Tag::new(0x0009, 0x4201),
        Vr::Us,
        &[0, 0, 1, 0][..],
    ));
    data.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    let found = vr_vm(&data, &ValidateOptions::new());
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::VmMismatch);
    assert_eq!(
        found[0].path,
        TagPath::new(vec![
            PathStep::item(tags::REFERENCED_IMAGE_SEQUENCE, 0),
            PathStep::element(Tag::new(0x0009, 0x4201)),
        ])
    );
}

#[test]
fn a_given_dictionary_wins_and_the_data_set_fills_in() {
    // Covers: REQ-VAL-0004
    // The given dictionary says 0x01 is SS, the data set US; 0x02 only the data set knows. The
    // given entry's mismatch is a warning (V0209), the data set's own an error (V0201).

    let data = dataset(
        vec![definition(0x01, "US", &[1]), definition(0x02, "US", &[1])],
        &[(0x1001, Vr::Us, &[0, 0]), (0x1002, Vr::Ss, &[0, 0])],
    );
    let found = vr_vm(
        &data,
        &ValidateOptions::new().with_private_dictionary(&Given),
    );
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(found[0].path, TagPath::element(Tag::new(0x0009, 0x1001)));
    assert_eq!(found[0].rule, Rule::PrivateDictionaryMismatch);
    assert_eq!(found[0].severity, Severity::Warning);
    assert_eq!(
        found[0].message,
        "Acme Given Thing (0009,1001) is encoded with VR US; the given private dictionary gives SS"
    );
    assert_eq!(found[1].path, TagPath::element(Tag::new(0x0009, 0x1002)));
    assert_eq!(found[1].rule, Rule::VrMismatch);
    assert_eq!(found[1].severity, Severity::Error);
    assert!(
        found[1]
            .message
            .contains("Private Data Element Characteristics Sequence"),
        "{}",
        found[1].message
    );
}

#[test]
fn a_whole_entry_comes_from_one_dictionary() {
    // Covers: REQ-VAL-0004
    // The given entry for 0x01 has VM 1; the data set's says 1-n. Two values: the given VM holds.
    let data = dataset(
        vec![definition(0x01, "SS", &[1, 0])],
        &[(0x1001, Vr::Ss, &[0, 0, 1, 0])],
    );
    let found = vr_vm(
        &data,
        &ValidateOptions::new().with_private_dictionary(&Given),
    );
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::PrivateDictionaryMismatch);
    assert!(
        found[0]
            .message
            .contains("the given private dictionary gives VM 1")
    );
    assert!(
        vr_vm(&data, &ValidateOptions::new()).is_empty(),
        "1-n alone"
    );
}

#[test]
fn a_mismatch_against_the_data_sets_own_definitions_is_an_error() {
    // Covers: REQ-VAL-0004
    // ADR 0005: the data set's (0008,0300) is its implementer's own statement (PS3.3
    // §C.12.1.1.7), so its mismatches stay V0201 to V0203, errors; the same against a given
    // dictionary are V0209 warnings (tests/private_vr_vm.rs).
    let definitions = || {
        vec![
            definition(0x01, "US", &[1]),
            definition(0x02, "DS", &[1, 2]),
        ]
    };
    let cases: [(Elements, Rule); 4] = [
        (&[(0x1001, Vr::Ss, &[0, 0])], Rule::VrMismatch),
        (&[(0x1001, Vr::Us, &[0, 0, 1, 0])], Rule::VmMismatch),
        (&[(0x1002, Vr::Ds, b"1\\2\\3 ")], Rule::VmMismatch),
        // Read as UN under Implicit VR, counted by the definition's US: 3 bytes.
        (&[(0x1001, Vr::Un, &[0, 0, 1])], Rule::LengthNotMultiple),
    ];
    for (elements, rule) in cases {
        let found = vr_vm(&dataset(definitions(), elements), &ValidateOptions::new());
        assert_eq!(rules(&found), [rule], "{elements:?}: {found:#?}");
        assert_eq!(found[0].severity, Severity::Error, "{elements:?}");
        assert!(
            found[0].message.contains("(0008,0300)"),
            "{}",
            found[0].message
        );
    }
}

#[test]
fn reading_the_data_sets_definitions_can_be_turned_off() {
    // Covers: REQ-VAL-0004
    let data = dataset(
        vec![definition(0x01, "US", &[1]), definition(0x02, "QQ", &[1])],
        &[(0x1001, Vr::Ss, &[0, 0])],
    );
    let off = ValidateOptions::new().with_in_band_private_dictionary(false);
    assert!(vr_vm(&data, &off).is_empty());
    assert!(format!("{off:?}").contains("in_band_private_dictionary: false"));
    let on = vr_vm(&data, &ValidateOptions::new());
    assert_eq!(
        on.iter().map(|f| f.rule).collect::<Vec<_>>(),
        [Rule::UnusablePrivateDefinition, Rule::VrMismatch]
    );
}

#[test]
fn a_definition_the_standard_does_not_allow_is_reported_and_not_used() {
    // Covers: REQ-VAL-0004
    let data = dataset(
        vec![
            definition(0x01, "QQ", &[1]),
            definition(0x02, "US", &[1, 0, 0]),
            definition(0x03, "US", &[1]),
            definition(0x03, "SS", &[1]),
        ],
        &[
            (0x1001, Vr::Ss, &[0, 0]),
            (0x1002, Vr::Ss, &[0, 0]),
            (0x1003, Vr::Lo, b"x "),
        ],
    );
    let found = vr_vm(&data, &ValidateOptions::new());
    assert_eq!(found.len(), 3, "{found:#?}");
    for finding in &found {
        assert_eq!(finding.rule, Rule::UnusablePrivateDefinition);
        assert_eq!(finding.rule.to_string(), "V0206");
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(finding.clause, "PS3.3 §C.12.1.1.7");
    }
    let at = |item: usize, tag: Tag| {
        TagPath::new(vec![
            PathStep::item(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, 0),
            PathStep::item(tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, item),
            PathStep::element(tag),
        ])
    };
    assert_eq!(
        found[0].path,
        at(0, tags::PRIVATE_DATA_ELEMENT_VALUE_REPRESENTATION)
    );
    assert_eq!(
        found[0].message,
        "Private Data Element Value Representation (0008,030A) \"QQ\" is no VR: the definition \
         is not used"
    );
    assert_eq!(
        found[1].path,
        at(1, tags::PRIVATE_DATA_ELEMENT_VALUE_MULTIPLICITY)
    );
    assert_eq!(found[2].path, at(3, tags::PRIVATE_DATA_ELEMENT));
    assert_eq!(
        found[2].path.to_string(),
        "(0008,0300)[0].(0008,0310)[3].(0008,0308)"
    );
}

#[test]
fn a_group_that_is_not_private_is_reported_at_the_item() {
    // Covers: REQ-VAL-0004
    let mut block = Dataset::new();
    block
        .set_u16s(tags::PRIVATE_GROUP_REFERENCE, &[0x0010])
        .unwrap();
    block
        .set_str(tags::PRIVATE_CREATOR_REFERENCE, "ACME 1.0")
        .unwrap();
    let mut data = Dataset::new();
    data.set_sequence(
        tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE,
        vec![block],
    )
    .unwrap();
    let found = vr_vm(&data, &ValidateOptions::new());
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::UnusablePrivateDefinition);
    assert_eq!(found[0].path.to_string(), "(0008,0300)[0].(0008,0301)");
}

#[test]
fn the_problems_count_against_the_bound() {
    // Covers: REQ-VAL-0004
    let definitions = (0..10).map(|n| definition(n, "QQ", &[1])).collect();
    let data = dataset(definitions, &[(0x1001, Vr::Ss, &[0, 0])]);
    let report = validate_with(&data, &ValidateOptions::new().with_max_findings(4));
    let rules: Vec<Rule> = report.findings.iter().map(|f| f.rule).collect();
    assert_eq!(rules.len(), 5, "{rules:?}");
    assert_eq!(rules.last(), Some(&Rule::Truncated));
}

#[test]
fn a_private_un_described_in_band_is_skipped_unless_explicit_vr() {
    // Covers: REQ-VAL-0004
    // Under Implicit VR, or a transfer syntax not known, the parser can give a private element no
    // VR but UN: that says nothing of what the encoder wrote (PS3.5 §7.1.3).
    let data = dataset(
        vec![definition(0x01, "US", &[1])],
        &[(0x1001, Vr::Un, &[0, 0])],
    );
    let implicit =
        ValidateOptions::new().with_transfer_syntax(TransferSyntax::ImplicitVrLittleEndian);
    assert!(vr_vm(&data, &implicit).is_empty());
    assert!(vr_vm(&data, &ValidateOptions::new()).is_empty(), "unknown");
    // Under Explicit VR, UN was written: a known tag encoded as UN, for information.
    let explicit =
        ValidateOptions::new().with_transfer_syntax(TransferSyntax::ExplicitVrLittleEndian);
    let found = vr_vm(&data, &explicit);
    assert_eq!(
        found.iter().map(|f| f.rule).collect::<Vec<_>>(),
        [Rule::KnownTagAsUn]
    );
}

/// A definition of offset `element` of VR SQ, VM 1, with the Private Data Element Number of Items
/// (0008,030B) `items`, if any.
fn sequence_definition(element: u16, items: Option<&[u32]>) -> Dataset<'static> {
    let mut item = definition(element, "SQ", &[1]);
    if let Some(items) = items {
        item.set_u32s(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, items)
            .unwrap();
    }
    item
}

/// A private sequence `(0009,10xx)` of `count` empty items.
fn private_sequence(element: u16, count: usize) -> DataElement<'static> {
    DataElement::sequence(
        Tag::new(0x0009, 0x1000 | element),
        vec![Dataset::new(); count],
    )
}

/// The rules of `found`.
fn rules(found: &[Finding]) -> Vec<Rule> {
    found.iter().map(|finding| finding.rule).collect()
}

#[test]
fn a_private_sequence_has_the_number_of_items_its_definition_gives() {
    // Covers: REQ-VAL-0004
    let definitions = || {
        vec![
            sequence_definition(0x01, Some(&[2])),
            sequence_definition(0x02, Some(&[1, 3])),
            sequence_definition(0x03, Some(&[1, 0])),
        ]
    };
    let with = |counts: [usize; 3]| {
        let mut data = dataset(definitions(), &[]);
        for (element, count) in (1..).zip(counts) {
            data.insert(private_sequence(element, count));
        }
        vr_vm(&data, &ValidateOptions::new())
    };
    // Within: exactly 2; 1 to 3; 1 or more.
    for counts in [[2, 1, 1], [2, 3, 1], [2, 2, 40]] {
        let found = with(counts);
        assert!(found.is_empty(), "{counts:?}: {found:#?}");
    }
    // Too few, too many.
    let found = with([1, 4, 0]);
    assert_eq!(rules(&found), [Rule::ItemCountMismatch; 3], "{found:#?}");
    for finding in &found {
        assert_eq!(finding.rule.to_string(), "V0207");
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(finding.clause, "PS3.3 §C.12.1.1.7.2");
    }
    assert_eq!(found[0].path, TagPath::element(Tag::new(0x0009, 0x1001)));
    assert_eq!(
        found[0].message,
        "Acme In-Band Thing (0009,1001) has 1 item; the Private Data Element Characteristics \
         Sequence (0008,0300) gives a Private Data Element Number of Items (0008,030B) of 2"
    );
    assert!(
        found[1].message.contains("has 4 items") && found[1].message.ends_with("of 1-3"),
        "{}",
        found[1].message
    );
    assert!(
        found[2].message.contains("has 0 items") && found[2].message.ends_with("of 1-n"),
        "{}",
        found[2].message
    );
    assert_eq!(found[2].path, TagPath::element(Tag::new(0x0009, 0x1003)));
    let found = with([3, 0, 0]);
    assert_eq!(rules(&found), [Rule::ItemCountMismatch; 3], "{found:#?}");
}

#[test]
fn the_number_of_items_is_checked_in_nested_items() {
    // Covers: REQ-VAL-0004
    let mut data = dataset(vec![sequence_definition(0x01, Some(&[1]))], &[]);
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0042),
        Vr::Lo,
        &b"ACME 1.0 "[..],
    ));
    item.insert(DataElement::sequence(
        Tag::new(0x0009, 0x4201),
        vec![Dataset::new(), Dataset::new()],
    ));
    data.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    let found = vr_vm(&data, &ValidateOptions::new());
    assert_eq!(rules(&found), [Rule::ItemCountMismatch], "{found:#?}");
    assert_eq!(
        found[0].path,
        TagPath::new(vec![
            PathStep::item(tags::REFERENCED_IMAGE_SEQUENCE, 0),
            PathStep::element(Tag::new(0x0009, 0x4201)),
        ])
    );
}

/// A given dictionary that says offset 0x01 of `"ACME 1.0"` in 0009 is SQ.
struct GivenSequence;

impl PrivateDictionary for GivenSequence {
    fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
        (creator == "ACME 1.0" && group == 0x0009 && offset == 0x01).then_some(PrivateEntry {
            keyword: "",
            name: "Acme Given Sequence",
            vrs: &[Vr::Sq],
            vm: Some(Vm::fixed(1)),
        })
    }
}

#[test]
fn the_number_of_items_is_not_checked_where_it_does_not_apply() {
    // Covers: REQ-VAL-0004
    // Off: neither the definitions' problems nor the count.
    let mut data = dataset(
        vec![
            sequence_definition(0x01, Some(&[2])),
            sequence_definition(0x02, None),
        ],
        &[],
    );
    data.insert(private_sequence(0x01, 1));
    let off = ValidateOptions::new().with_in_band_private_dictionary(false);
    assert!(vr_vm(&data, &off).is_empty());
    assert_eq!(
        rules(&vr_vm(&data, &ValidateOptions::new())),
        [Rule::UnusablePrivateDefinition, Rule::ItemCountMismatch]
    );

    // A given dictionary's entry wins whole, and states no number of items.
    let given = ValidateOptions::new().with_private_dictionary(&GivenSequence);
    assert_eq!(
        rules(&vr_vm(&data, &given)),
        [Rule::UnusablePrivateDefinition],
        "the count of (0009,1001) is not the given entry's"
    );

    // Encoded with another VR: a VR mismatch, the count not checked.
    let mut other = dataset(vec![sequence_definition(0x01, Some(&[2]))], &[]);
    other.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Lo,
        &b"x "[..],
    ));
    assert_eq!(
        rules(&vr_vm(&other, &ValidateOptions::new())),
        [Rule::VrMismatch]
    );

    // A definition whose count is wrong is used for its VR, without a count.
    let mut bad = dataset(vec![sequence_definition(0x01, Some(&[3, 1]))], &[]);
    bad.insert(private_sequence(0x01, 7));
    bad.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1002),
        Vr::Lo,
        &b"x "[..],
    ));
    assert_eq!(
        rules(&vr_vm(&bad, &ValidateOptions::new())),
        [Rule::UnusablePrivateDefinition]
    );
}

#[test]
fn a_wrong_number_of_items_definition_is_reported_and_the_rest_used() {
    // Covers: REQ-VAL-0004
    let mut counted = definition(0x04, "LO", &[1]);
    counted
        .set_u32s(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, &[1])
        .unwrap();
    let data = dataset(
        vec![
            sequence_definition(0x01, None),
            sequence_definition(0x02, Some(&[1, 2, 3])),
            sequence_definition(0x03, Some(&[5, 4])),
            counted,
        ],
        // The VR of each is still checked.
        &[(0x1001, Vr::Lo, b"x "), (0x1004, Vr::Sh, b"x ")],
    );
    let found = vr_vm(&data, &ValidateOptions::new());
    assert_eq!(
        rules(&found),
        [
            Rule::UnusablePrivateDefinition,
            Rule::UnusablePrivateDefinition,
            Rule::UnusablePrivateDefinition,
            // Three values of (0008,030B), VM 1-2 in PS3.6, are also a V0202 of their own.
            Rule::VmMismatch,
            Rule::VrMismatch,
            Rule::VrMismatch,
        ],
        "{found:#?}"
    );
    assert_eq!(
        found[3].path.to_string(),
        "(0008,0300)[0].(0008,0310)[1].(0008,030B)"
    );
    for (index, finding) in found[..3].iter().enumerate() {
        assert_eq!(
            finding.path,
            TagPath::new(vec![
                PathStep::item(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, 0),
                PathStep::item(tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, index),
                PathStep::element(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS),
            ])
        );
        assert!(
            finding
                .message
                .ends_with(": the definition is used without a number of items"),
            "{}",
            finding.message
        );
    }
    assert_eq!(
        found[0].message,
        "Private Data Element Number of Items (0008,030B) is absent or empty, which PS3.3 Table \
         C.12-1 requires of a sequence: the definition is used without a number of items"
    );
    assert!(found[1].message.contains("has 3 values, not one or two"));
    assert!(found[2].message.contains("maximum 4 below its minimum 5"));
    // The number of items of the LO definition is no V0206: it is a Type 1C attribute present
    // where its condition is not met, which the presence rules report along the SOP Common
    // Module, given an IOD (see the test
    // `a_number_of_items_of_a_definition_that_is_no_sequence_is_not_allowed`).
}

#[test]
fn a_number_of_items_of_a_definition_that_is_no_sequence_is_not_allowed() {
    // Covers: REQ-VAL-0003
    // PS3.3 Table C.12-1 (SOP Common Module): Private Data Element Number of Items (0008,030B),
    // Type 1C in the items of Private Data Element Definition Sequence (0008,0310), "Required if
    // the Value of Private Data Element Value Representation (0008,030A) is SQ."; PS3.5 §7.4.2:
    // when the condition is not met, it "shall not be included".
    let mut counted = definition(0x04, "LO", &[1]);
    counted
        .set_u32s(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS, &[1])
        .unwrap();
    let mut data = dataset(
        vec![sequence_definition(0x01, Some(&[1])), counted],
        &[(0x1004, Vr::Lo, b"x ")],
    );
    data.set_str(
        tags::SOP_CLASS_UID,
        dcmkit::dictionary::uids::SECONDARY_CAPTURE_IMAGE_STORAGE,
    )
    .unwrap();
    let report = validate_with(&data, &ValidateOptions::new());
    let path = TagPath::new(vec![
        PathStep::item(tags::PRIVATE_DATA_ELEMENT_CHARACTERISTICS_SEQUENCE, 0),
        PathStep::item(tags::PRIVATE_DATA_ELEMENT_DEFINITION_SEQUENCE, 1),
        PathStep::element(tags::PRIVATE_DATA_ELEMENT_NUMBER_OF_ITEMS),
    ]);
    let at: Vec<&Finding> = report
        .findings
        .iter()
        .filter(|finding| finding.path == path)
        .collect();
    let [finding] = &at[..] else {
        panic!("one finding about (0008,030B): {:#?}", report.findings);
    };
    assert_eq!(finding.rule, Rule::PresentConditionFalse);
    assert_eq!(finding.rule.to_string(), "V0108");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.5 §7.4.2, §7.4.4");
    assert_eq!(
        finding.message,
        "Private Data Element Number of Items (0008,030B), Type 1C in the SOP Common Module, is \
         present, but its condition does not hold: Required if the Value of Private Data Element \
         Value Representation (0008,030A) is SQ.; a Type 1C attribute whose condition is not met \
         shall not be included (PS3.5 §7.4.2)"
    );
    // The definition is still used: the element it describes is checked as LO.
    assert!(
        !report
            .findings
            .iter()
            .any(|finding| finding.rule == Rule::UnusablePrivateDefinition),
        "{:#?}",
        report.findings
    );
    // The sequence's own number of items is allowed.
    assert!(
        !report
            .findings
            .iter()
            .any(|finding| finding.rule == Rule::PresentConditionFalse && finding.path != path),
        "{:#?}",
        report.findings
    );
}
