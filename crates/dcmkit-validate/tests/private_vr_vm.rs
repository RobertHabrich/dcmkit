//! VR and VM of private data elements through a private dictionary (REQ-VAL-0004; PS3.5
//! §7.8.1), on data sets and files built in memory; private elements encoded as UN by the
//! transfer syntax (PS3.5 §6.2.2, §7.1.2, §7.1.3).

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::{PrivateDictionary, PrivateEntry, Vm, tags, uids};
use dcmkit_encoding::TransferSyntax;
use dcmkit_object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit_validate::{Finding, Rule, ValidateOptions, validate_file_with, validate_with};

/// A dictionary of one creator, `"ACME 1.0"`, in group 0009: offset 0x01 is US with VM 1, 0x02 is
/// DS with VM 1-2, 0x03 has neither VRs nor VM, 0x04 is OB or OW, 0x05 is US or UN with VM 1.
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
            0x05 => (&[Vr::Us, Vr::Un], Some(Vm::fixed(1))),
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
    assert!(format!("{options:?}").contains("transfer_syntax: None"));
    let explicit = options.with_transfer_syntax(TransferSyntax::ExplicitVrLittleEndian);
    assert!(format!("{explicit:?}").contains("transfer_syntax: Some(ExplicitVrLittleEndian)"));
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
    // offset; a block no creator can reserve.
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

/// The options with the private dictionary and, if any, `transfer_syntax`.
fn options(transfer_syntax: Option<TransferSyntax>) -> ValidateOptions<'static> {
    let options = ValidateOptions::new().with_private_dictionary(&Acme);
    match transfer_syntax {
        Some(transfer_syntax) => options.with_transfer_syntax(transfer_syntax),
        None => options,
    }
}

/// The findings of rules V0200 to V0299 about `file`.
fn file_vr_vm(file: &DicomFile<'_>, options: &ValidateOptions<'_>) -> Vec<Finding> {
    validate_file_with(file, options)
        .findings
        .into_iter()
        .filter(|finding| (200..300).contains(&finding.rule.number()))
        .collect()
}

/// A file of `dataset` whose File Meta Information names the transfer syntax `uid`.
fn file(dataset: Dataset<'static>, uid: &str) -> DicomFile<'static> {
    let mut meta = Dataset::new();
    meta.set_str(tags::TRANSFER_SYNTAX_UID, uid)
        .expect("a UID is a valid UI value");
    DicomFile::new(FileMeta::new(meta), dataset)
}

/// A data set whose element (0009,1001), US by the dictionary, is encoded as UN.
fn private_un() -> Dataset<'static> {
    dataset(b"ACME 1.0", &[(0x1001, Vr::Un, &[0, 0])])
}

#[test]
fn private_un_is_known_tag_as_un_under_explicit_vr() {
    // Covers: REQ-VAL-0004
    for syntax in [
        TransferSyntax::ExplicitVrLittleEndian,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ] {
        let found = vr_vm(&private_un(), &options(Some(syntax)));
        assert_eq!(found.len(), 1, "{syntax:?}: {found:#?}");
        assert_eq!(found[0].rule, Rule::KnownTagAsUn);
        assert_eq!(
            found[0].message,
            "Acme thing (0009,1001) is encoded with VR UN; the private dictionary gives US: its \
             values are counted as US"
        );
    }
}

#[test]
fn private_un_is_not_reported_under_implicit_or_unknown_vr() {
    // Covers: REQ-VAL-0004
    for syntax in [
        None,
        Some(TransferSyntax::ImplicitVrLittleEndian),
        Some(TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData),
    ] {
        let found = vr_vm(&private_un(), &options(syntax));
        assert!(found.is_empty(), "{syntax:?}: {found:#?}");
    }
}

#[test]
fn private_un_is_counted_by_the_entrys_vr_under_any_transfer_syntax() {
    // Covers: REQ-VAL-0004
    // PS3.5 §6.2.2: a UN value is in Implicit VR Little Endian, whatever the transfer syntax, so
    // that an entry's VR tells how to count it; only explicit VR reports UN itself (V0204).
    let two = dataset(b"ACME 1.0", &[(0x1001, Vr::Un, &[0, 0, 1, 0])]);
    let odd = dataset(b"ACME 1.0", &[(0x1001, Vr::Un, &[0, 0, 1])]);
    let text = dataset(b"ACME 1.0", &[(0x1002, Vr::Un, b"1\\2\\3 ")]);
    for syntax in [None, Some(TransferSyntax::ImplicitVrLittleEndian)] {
        let rules = |data: &Dataset<'_>| {
            vr_vm(data, &options(syntax))
                .iter()
                .map(|f| f.rule)
                .collect::<Vec<_>>()
        };
        assert_eq!(rules(&two), [Rule::VmMismatch], "{syntax:?}");
        assert_eq!(rules(&odd), [Rule::LengthNotMultiple], "{syntax:?}");
        assert_eq!(rules(&text), [Rule::VmMismatch], "{syntax:?}");
    }
    let found = vr_vm(&two, &options(Some(TransferSyntax::ExplicitVrLittleEndian)));
    assert_eq!(
        found.iter().map(|f| f.rule).collect::<Vec<_>>(),
        [Rule::KnownTagAsUn, Rule::VmMismatch]
    );
    assert_eq!(
        found[1].message,
        "Acme thing (0009,1001) has 2 values, counted as US; the private dictionary gives VM 1"
    );
    let found = vr_vm(&odd, &options(None));
    assert_eq!(
        found[0].message,
        "Acme thing (0009,1001), encoded with VR UN, has a value length of 3, not a multiple of 2, \
         the size of one US value"
    );
    // An entry of several VRs that count differently ("OB or OW" here) gives nothing to count by.
    let stream = dataset(b"ACME 1.0", &[(0x1004, Vr::Un, &[0; 3])]);
    assert!(vr_vm(&stream, &options(None)).is_empty());
}

#[test]
fn private_un_is_skipped_where_the_entry_gives_no_vr() {
    // Covers: REQ-VAL-0004
    // No VRs and no VM: nothing to compare UN with, nor to count its one value against.
    let data = dataset(b"ACME 1.0", &[(0x1003, Vr::Un, &[0, 0])]);
    let explicit = options(Some(TransferSyntax::ExplicitVrLittleEndian));
    assert!(vr_vm(&data, &explicit).is_empty());
}

#[test]
fn private_un_is_skipped_where_the_entry_allows_un() {
    // Covers: REQ-VAL-0004
    let data = dataset(b"ACME 1.0", &[(0x1005, Vr::Un, &[0, 0])]);
    let explicit = options(Some(TransferSyntax::ExplicitVrLittleEndian));
    assert!(vr_vm(&data, &explicit).is_empty());
}

/// A sequence (0009,1006), which the dictionary does not know, encoded as UN with `items`.
fn un_sequence(items: Vec<Dataset<'static>>) -> DataElement<'static> {
    let mut sequence = DataElement::sequence(Tag::new(0x0009, 0x1006), items);
    sequence.vr = Vr::Un;
    sequence
}

#[test]
fn private_un_in_the_items_of_a_un_sequence_is_skipped_under_explicit_vr() {
    // Covers: REQ-VAL-0004
    // PS3.5 §6.2.2: the items of a UN sequence remain in Implicit VR, nested sequences too.
    let mut nested = Dataset::new();
    nested.insert(DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![private_un()],
    ));
    let mut top = private_un();
    top.insert(un_sequence(vec![private_un(), nested]));
    let found = vr_vm(&top, &options(Some(TransferSyntax::ExplicitVrLittleEndian)));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::KnownTagAsUn);
    assert_eq!(found[0].path.to_string(), "(0009,1001)");
    // Explicit VR again after the UN sequence: an SQ beside it is checked.
    let mut after = Dataset::new();
    after.insert(un_sequence(vec![private_un()]));
    after.insert(DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![private_un()],
    ));
    let found = vr_vm(
        &after,
        &options(Some(TransferSyntax::ExplicitVrLittleEndian)),
    );
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].path.to_string(), "(0040,A730)[0]/(0009,1001)");
}

#[test]
fn private_un_without_a_dictionary_is_unchecked_under_explicit_vr() {
    // Covers: REQ-VAL-0004
    let explicit =
        ValidateOptions::new().with_transfer_syntax(TransferSyntax::ExplicitVrLittleEndian);
    assert!(vr_vm(&private_un(), &explicit).is_empty());
}

#[test]
fn private_un_in_an_item_is_found_under_explicit_vr() {
    // Covers: REQ-VAL-0004
    let mut top = Dataset::new();
    top.insert(DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![private_un()],
    ));
    let found = vr_vm(&top, &options(Some(TransferSyntax::ExplicitVrLittleEndian)));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::KnownTagAsUn);
    assert_eq!(found[0].path.to_string(), "(0040,A730)[0]/(0009,1001)");
    assert!(vr_vm(&top, &options(None)).is_empty());
}

#[test]
fn validate_file_takes_the_transfer_syntax_from_the_meta() {
    // Covers: REQ-VAL-0004
    let explicit = file(private_un(), uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let found = file_vr_vm(&explicit, &options(None));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::KnownTagAsUn);
    let implicit = file(private_un(), uids::IMPLICIT_VR_LITTLE_ENDIAN);
    assert!(file_vr_vm(&implicit, &options(None)).is_empty());
    // A transfer syntax the library does not know, or none, tells nothing.
    let unknown = file(private_un(), "1.2.3.4");
    assert!(file_vr_vm(&unknown, &options(None)).is_empty());
    let none = DicomFile::new(FileMeta::new(Dataset::new()), private_un());
    assert!(file_vr_vm(&none, &options(None)).is_empty());
}

#[test]
fn the_options_transfer_syntax_wins_over_the_meta() {
    // Covers: REQ-VAL-0004
    let explicit = file(private_un(), uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let implicit_option = options(Some(TransferSyntax::ImplicitVrLittleEndian));
    assert!(file_vr_vm(&explicit, &implicit_option).is_empty());
    let implicit = file(private_un(), uids::IMPLICIT_VR_LITTLE_ENDIAN);
    let explicit_option = options(Some(TransferSyntax::ExplicitVrLittleEndian));
    let found = file_vr_vm(&implicit, &explicit_option);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::KnownTagAsUn);
}
