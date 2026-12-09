//! VR and VM of private data elements through a private dictionary (REQ-VAL-0004; PS3.5
//! §7.8.1), on data sets built in memory.

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{PrivateDictionary, PrivateEntry, Vm, tags};
use dcmkit_object::{DataElement, Dataset};
use dcmkit_validate::{Finding, Rule, ValidateOptions, validate_with};

/// A dictionary of one creator, `"ACME 1.0"`, in group 0009: offset 0x01 is US with VM 1, 0x02 is
/// DS with VM 1-2, 0x03 has neither VRs nor VM, 0x04 is OB or OW.
struct Acme;

impl PrivateDictionary for Acme {
    fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
        if creator != "ACME 1.0" || group != 0x0009 {
            return None;
        }
        let (vrs, vm): (&[Vr], _) = match offset {
            0x01 => (&[Vr::Us], Some(Vm::fixed(1))),
            0x02 => (&[Vr::Ds], Some(Vm::range(1, 2))),
            0x03 => (&[], None),
            0x04 => (&[Vr::Ob, Vr::Ow], None),
            _ => return None,
        };
        Some(PrivateEntry {
            keyword: "",
            name: "Acme thing",
            vrs,
            vm,
        })
    }
}

fn bytes(tag: Tag, vr: Vr, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.to_vec())
}

/// A data set whose block 0x10 of group 0009 is reserved by `creator`, with `elements`.
fn dataset(creator: &[u8], elements: &[(u16, Vr, &[u8])]) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset.insert(bytes(Tag::new(0x0009, 0x0010), Vr::Lo, creator));
    for &(element, vr, value) in elements {
        dataset.insert(bytes(Tag::new(0x0009, element), vr, value));
    }
    dataset
}

fn vr_vm(dataset: &Dataset<'_>, options: &ValidateOptions<'_>) -> Vec<Finding> {
    validate_with(dataset, options)
        .findings
        .into_iter()
        .filter(|finding| (200..300).contains(&finding.rule.number()))
        .collect()
}

fn with_dictionary(dataset: &Dataset<'_>) -> Vec<Finding> {
    vr_vm(
        dataset,
        &ValidateOptions::new().with_private_dictionary(&Acme),
    )
}

#[test]
fn private_elements_are_unchecked_without_a_dictionary() {
    // Covers: REQ-VAL-0004
    let data = dataset(b"ACME 1.0 ", &[(0x1001, Vr::Ss, &[0, 0])]);
    assert!(vr_vm(&data, &ValidateOptions::new()).is_empty());
}

#[test]
fn options_stay_copy_and_debug_hides_the_dictionary() {
    // Covers: REQ-VAL-0004
    let options = ValidateOptions::new().with_private_dictionary(&Acme);
    let copy = options;
    assert!(format!("{options:?}").contains("private_dictionary: true"));
    assert!(format!("{copy:?}").contains("max_findings"));
    assert!(format!("{:?}", ValidateOptions::new()).contains("private_dictionary: false"));
}

#[test]
fn a_private_vr_the_dictionary_does_not_give_is_an_error() {
    // Covers: REQ-VAL-0004
    let found = with_dictionary(&dataset(b"ACME 1.0 ", &[(0x1001, Vr::Ss, &[0, 0])]));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::VrMismatch);
    assert!(found[0].message.contains("the private dictionary"));
}

#[test]
fn a_private_vm_outside_the_range_is_an_error() {
    // Covers: REQ-VAL-0004
    let found = with_dictionary(&dataset(b"ACME 1.0", &[(0x1001, Vr::Us, &[0, 0, 1, 0])]));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::VmMismatch);
    let ok = dataset(
        b"ACME 1.0",
        &[(0x1002, Vr::Ds, b"1\\2"), (0x1001, Vr::Us, &[1, 0])],
    );
    assert!(with_dictionary(&ok).is_empty());
    let many = dataset(b"ACME 1.0", &[(0x1002, Vr::Ds, b"1\\2\\3 ")]);
    assert_eq!(with_dictionary(&many)[0].rule, Rule::VmMismatch);
}

#[test]
fn a_binary_length_that_is_not_whole_is_found() {
    // Covers: REQ-VAL-0004
    let found = with_dictionary(&dataset(b"ACME 1.0", &[(0x1001, Vr::Us, &[0, 0, 1])]));
    assert_eq!(found[0].rule, Rule::LengthNotMultiple);
}

#[test]
fn an_empty_part_of_the_entry_is_skipped() {
    // Covers: REQ-VAL-0004
    // No VRs, no VM: anything goes.
    let data = dataset(b"ACME 1.0", &[(0x1003, Vr::Lo, b"a\\b\\c ")]);
    assert!(with_dictionary(&data).is_empty());
    // VRs but no VM: the VR is checked, the VM is not.
    let data = dataset(b"ACME 1.0", &[(0x1004, Vr::Ow, &[0; 8])]);
    assert!(with_dictionary(&data).is_empty());
    let data = dataset(b"ACME 1.0", &[(0x1004, Vr::Ob, &[0; 8])]);
    assert!(with_dictionary(&data).is_empty(), "OB or OW");
    let data = dataset(b"ACME 1.0", &[(0x1004, Vr::Lo, b"ab")]);
    assert_eq!(with_dictionary(&data)[0].rule, Rule::VrMismatch);
}

#[test]
fn unresolvable_elements_are_skipped() {
    // Covers: REQ-VAL-0004
    // Another creator; an empty one; one of several values; no creator element; an unknown
    // offset; a block no creator can reserve; UN, as implicit VR has it.
    for creator in [&b"OTHER"[..], b"", b"   ", b"ACME 1.0\\ACME 2.0"] {
        let data = dataset(creator, &[(0x1001, Vr::Ss, &[0, 0])]);
        // Several values breach the creator's own VM 1, nothing else.
        let found = with_dictionary(&data);
        assert!(
            found
                .iter()
                .all(|f| f.rule == Rule::VmMismatch && f.message.contains("Private Creator")),
            "{creator:?}: {found:#?}"
        );
    }
    let mut no_creator = Dataset::new();
    no_creator.insert(bytes(Tag::new(0x0009, 0x1001), Vr::Ss, &[0, 0]));
    assert!(with_dictionary(&no_creator).is_empty());
    let data = dataset(
        b"ACME 1.0",
        &[(0x1010, Vr::Ss, &[0, 0]), (0x0001, Vr::Ss, &[0, 0])],
    );
    assert!(with_dictionary(&data).is_empty());
    let data = dataset(b"ACME 1.0", &[(0x1001, Vr::Un, &[0, 0, 0])]);
    assert!(with_dictionary(&data).is_empty());
    // The creator of block 0x11 is not the creator of block 0x10.
    let mut data = dataset(b"ACME 1.0", &[]);
    data.insert(bytes(Tag::new(0x0009, 0x0011), Vr::Lo, b"OTHER"));
    data.insert(bytes(Tag::new(0x0009, 0x1101), Vr::Ss, &[0, 0]));
    assert!(with_dictionary(&data).is_empty());
    // The creator in the block's last slot resolves its elements.
    let mut data = Dataset::new();
    data.insert(bytes(Tag::new(0x0009, 0x00FF), Vr::Lo, b"ACME 1.0"));
    data.insert(bytes(Tag::new(0x0009, 0xFF01), Vr::Ss, &[0, 0]));
    assert_eq!(with_dictionary(&data)[0].rule, Rule::VrMismatch);
}

#[test]
fn creators_are_per_item() {
    // Covers: REQ-VAL-0004
    let good = dataset(b"ACME 1.0", &[(0x1001, Vr::Us, &[1, 0])]);
    let bad = dataset(b"ACME 1.0", &[(0x1001, Vr::Ss, &[1, 0])]);
    // An item with the element but no creator of its own: the parent's does not apply.
    let mut orphan = Dataset::new();
    orphan.insert(bytes(Tag::new(0x0009, 0x1001), Vr::Ss, &[1, 0]));
    let mut top = dataset(b"ACME 1.0", &[]);
    top.insert(DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![good, bad, orphan],
    ));
    let found = with_dictionary(&top);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::VrMismatch);
}
