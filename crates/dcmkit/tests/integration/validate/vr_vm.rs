//! Value Representation and Value Multiplicity against the data dictionary (REQ-VAL-0004;
//! PS3.5 §6.2, §6.4; PS3.6 §6), on data sets built in memory.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{Vm, VmMax, entries, tags, uids};
use dcmkit::encoding::ByteOrder;
use dcmkit::iod::iod_for_sop_class;
use dcmkit::object::{
    ByteRange, DataElement, Dataset, DeferredValue, EncapsulatedPixelData, Value,
};
use dcmkit::validate::{
    Finding, Report, Rule, Severity, ValidateOptions, validate, validate_against, validate_with,
};
use proptest::prelude::*;

/// `dataset` with `element` in it.
fn with(mut dataset: Dataset<'static>, element: DataElement<'static>) -> Dataset<'static> {
    dataset.insert(element);
    dataset
}

/// A data set of the elements `(tag, vr, value)`.
fn dataset(elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
    elements
        .iter()
        .fold(Dataset::new(), |dataset, &(tag, vr, value)| {
            with(dataset, DataElement::bytes(tag, vr, value.to_vec()))
        })
}

/// The V02xx findings of validating `dataset`, which has no SOP Class.
fn vr_vm(dataset: &Dataset<'_>) -> Vec<Finding> {
    let report = validate(dataset);
    assert_eq!(report.findings[0].rule, Rule::NoSopClass);
    report
        .findings
        .into_iter()
        .filter(|finding| (200..300).contains(&finding.rule.number()))
        .collect()
}

/// The one V02xx finding of validating `dataset`.
fn one(dataset: &Dataset<'_>) -> Finding {
    let found = vr_vm(dataset);
    assert_eq!(found.len(), 1, "{found:#?}");
    found.into_iter().next().expect("one")
}

/// The rules of `found`, in order.
fn rules(found: &[Finding]) -> Vec<Rule> {
    found.iter().map(|finding| finding.rule).collect()
}

/// Asserts that validating `dataset` finds nothing about VRs and VMs but a known tag as UN.
fn none_but_un(dataset: &Dataset<'_>) {
    let found = vr_vm(dataset);
    assert_eq!(rules(&found), [Rule::KnownTagAsUn], "{found:#?}");
}

/// Asserts that validating `dataset` finds nothing about VRs and VMs.
fn none(dataset: &Dataset<'_>) {
    let found = vr_vm(dataset);
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_vr_the_dictionary_does_not_give_is_an_error() {
    // Covers: REQ-VAL-0004, REQ-VAL-0007
    let finding = one(&dataset(&[(tags::ROWS, Vr::Ss, &[0, 2])]));
    assert_eq!(finding.rule, Rule::VrMismatch);
    assert_eq!(finding.rule.to_string(), "V0201");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.5 §6.2");
    assert_eq!(finding.path.to_string(), "(0028,0010)");
    assert_eq!(finding.module, None);
    assert_eq!(
        finding.message,
        "Rows (0028,0010) is encoded with VR SS; the dictionary gives US"
    );
}

#[test]
fn any_vr_of_a_multi_vr_entry_is_accepted() {
    // Covers: REQ-VAL-0004
    for vr in [Vr::Us, Vr::Ss] {
        none(&dataset(&[(tags::SMALLEST_IMAGE_PIXEL_VALUE, vr, &[0, 0])]));
    }
    for vr in [Vr::Ob, Vr::Ow] {
        none(&dataset(&[(tags::PIXEL_DATA, vr, &[0; 8])]));
    }
    for vr in [Vr::Us, Vr::Ow] {
        none(&dataset(&[(tags::LUT_DATA, vr, &[0; 8])]));
    }
    let finding = one(&dataset(&[(
        tags::SMALLEST_IMAGE_PIXEL_VALUE,
        Vr::Ul,
        &[0; 4],
    )]));
    assert_eq!(finding.rule, Rule::VrMismatch);
    assert!(
        finding.message.ends_with("the dictionary gives US or SS"),
        "{}",
        finding.message
    );
}

#[test]
fn values_under_a_vr_that_counts_alike_are_counted_by_the_dictionary_vr() {
    // Covers: REQ-VAL-0004
    // Image Type (0008,0008) is CS, VM 2-n: as LO, one value is still one value.
    let found = vr_vm(&dataset(&[(tags::IMAGE_TYPE, Vr::Lo, b"ORIGINAL")]));
    assert_eq!(rules(&found), [Rule::VrMismatch, Rule::VmMismatch]);
    assert_eq!(
        found[1].message,
        "Image Type (0008,0008) has 1 value, counted as CS; the dictionary gives VM 2-n"
    );
    // Performed Procedure Step ID (0040,0253) is SH, VM 1.
    let found = vr_vm(&dataset(&[(
        tags::PERFORMED_PROCEDURE_STEP_ID,
        Vr::Cs,
        b"A\\B ",
    )]));
    assert_eq!(rules(&found), [Rule::VrMismatch, Rule::VmMismatch]);
    assert!(found[1].message.contains("has 2 values, counted as SH"));
    // Binary VRs of one value size: Rows (0028,0010) is US, VM 1.
    let found = vr_vm(&dataset(&[(tags::ROWS, Vr::Ss, &[0; 4])]));
    assert_eq!(rules(&found), [Rule::VrMismatch, Rule::VmMismatch]);
    assert!(found[1].message.contains("counted as US"));
    let found = vr_vm(&dataset(&[(tags::SIMPLE_FRAME_LIST, Vr::Sl, &[0; 4])]));
    assert_eq!(rules(&found), [Rule::VrMismatch], "UL 1-n: in range");
    // Within the VM, only the VR.
    let found = vr_vm(&dataset(&[(
        tags::IMAGE_TYPE,
        Vr::Lo,
        b"ORIGINAL\\PRIMARY",
    )]));
    assert_eq!(rules(&found), [Rule::VrMismatch]);
}

#[test]
fn values_under_a_vr_that_counts_otherwise_are_not_counted() {
    // Covers: REQ-VAL-0004
    // LO splits at backslashes, LT does not: Image Comments (0020,4000) is LT, VM 1.
    let found = vr_vm(&dataset(&[(tags::IMAGE_COMMENTS, Vr::Lo, b"a\\b ")]));
    assert_eq!(rules(&found), [Rule::VrMismatch]);
    // ST holds one value; Institution Name (0008,0080) is LO, VM 1.
    let found = vr_vm(&dataset(&[(tags::INSTITUTION_NAME, Vr::St, b"a\\b ")]));
    assert_eq!(rules(&found), [Rule::VrMismatch]);
    // US counts values, OW is one stream.
    let found = vr_vm(&dataset(&[(
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        Vr::Us,
        &[0; 8],
    )]));
    assert_eq!(rules(&found), [Rule::VrMismatch]);
    // Binary VRs of another value size: UL for US.
    let found = vr_vm(&dataset(&[(tags::ROWS, Vr::Ul, &[0; 8])]));
    assert_eq!(rules(&found), [Rule::VrMismatch]);
}

#[test]
fn values_counted_differently_under_either_vr_are_not_reported() {
    // Covers: REQ-VAL-0004
    // In JIS X 0208, 0x215C is one character of LO, whose character set CS does not use: one
    // value as LO, two as CS. Institution Name (0008,0080) is LO, VM 1.
    let name: &[u8] = b"\x1B$B!\\\x1B(B";
    let mut data = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"\\ISO 2022 IR 87 ")]);
    data.insert(DataElement::bytes(tags::INSTITUTION_NAME, Vr::Cs, name));
    assert_eq!(rules(&vr_vm(&data)), [Rule::VrMismatch]);
    // Without the character set both count two.
    let found = vr_vm(&dataset(&[(tags::INSTITUTION_NAME, Vr::Cs, name)]));
    assert_eq!(rules(&found), [Rule::VrMismatch, Rule::VmMismatch]);
}

#[test]
fn a_retired_elements_values_under_a_vr_that_counts_alike_are_a_warning() {
    // Covers: REQ-VAL-0004
    // Recognition Code (0008,0010): retired, SH, VM 1.
    let found = vr_vm(&dataset(&[(tags::RECOGNITION_CODE, Vr::Lo, b"A\\B ")]));
    assert_eq!(
        rules(&found),
        [Rule::RetiredMismatch, Rule::RetiredMismatch]
    );
    assert_eq!(
        found[1].message,
        "Recognition Code (0008,0010), retired, has 2 values, counted as SH; the dictionary \
         gives VM 1"
    );
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    /// Whatever backslash-delimited text VR Image Type (0008,0008), CS of VM 2-n, is encoded
    /// with, its values are counted as CS: a V0202 exactly where there are fewer than two, beside
    /// the V0201 of any VR other than CS.
    #[test]
    fn image_type_is_counted_as_cs_under_any_text_vr(
        vr in proptest::sample::select(vec![
            Vr::Ae, Vr::As, Vr::Cs, Vr::Da, Vr::Ds, Vr::Dt, Vr::Is, Vr::Lo, Vr::Pn, Vr::Sh,
            Vr::Tm, Vr::Uc, Vr::Ui,
        ]),
        count in 1usize..5,
    ) {
        let value = vec!["A"; count].join("\\");
        let found = vr_vm(&dataset(&[(tags::IMAGE_TYPE, vr, value.as_bytes())]));
        let mut expected = Vec::new();
        if vr != Vr::Cs {
            expected.push(Rule::VrMismatch);
        }
        if count < 2 {
            expected.push(Rule::VmMismatch);
        }
        prop_assert_eq!(rules(&found), expected);
    }
}

#[test]
fn encapsulated_pixel_data_is_one_value_of_vr_ob() {
    // Covers: REQ-VAL-0004
    let pixels = EncapsulatedPixelData::new(vec![0], vec![vec![0; 3], vec![0; 4]]);
    none(&with(
        Dataset::new(),
        DataElement::encapsulated_pixel_data(pixels),
    ));
}

#[test]
fn a_number_of_text_values_outside_the_vm_is_an_error() {
    // Covers: REQ-VAL-0004, REQ-VAL-0007
    let finding = one(&dataset(&[(tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL")]));
    assert_eq!(finding.rule, Rule::VmMismatch);
    assert_eq!(finding.rule.to_string(), "V0202");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.5 §6.4");
    assert_eq!(
        finding.message,
        "Image Type (0008,0008) has 1 value; the dictionary gives VM 2-n"
    );

    let finding = one(&dataset(&[(tags::PIXEL_SPACING, Vr::Ds, b"1\\2\\3 ")]));
    assert_eq!(finding.rule, Rule::VmMismatch);
    assert!(
        finding.message.contains("has 3 values"),
        "{}",
        finding.message
    );

    none(&dataset(&[
        (tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY\\AXIAL "),
        (tags::PIXEL_SPACING, Vr::Ds, b"0.5\\0.5 "),
        (
            tags::IMAGE_ORIENTATION_PATIENT,
            Vr::Ds,
            b"1\\0\\0\\0\\1\\0 ",
        ),
        // LT holds one value, backslashes and all.
        (tags::ADDITIONAL_PATIENT_HISTORY, Vr::Lt, b"a\\b\\c "),
        // UI pads with NULL, which is no value.
        (tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3\0"),
    ]));
}

#[test]
fn a_number_of_binary_values_outside_the_vm_is_an_error() {
    // Covers: REQ-VAL-0004
    let finding = one(&dataset(&[(tags::ROWS, Vr::Us, &[0, 2, 0, 2])]));
    assert_eq!(finding.rule, Rule::VmMismatch);
    assert_eq!(
        finding.message,
        "Rows (0028,0010) has 2 values; the dictionary gives VM 1"
    );
    // AT is four bytes a value: Frame Increment Pointer is 1-n.
    none(&dataset(&[(
        tags::FRAME_INCREMENT_POINTER,
        Vr::At,
        &[0; 8],
    )]));
    // OW is one value however long.
    none(&dataset(&[(
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        Vr::Ow,
        &[0; 16],
    )]));
}

#[test]
fn a_binary_value_that_is_no_whole_number_of_values_is_an_error() {
    // Covers: REQ-VAL-0004
    let finding = one(&dataset(&[(tags::ROWS, Vr::Us, &[0, 2, 0])]));
    assert_eq!(finding.rule, Rule::LengthNotMultiple);
    assert_eq!(finding.rule.to_string(), "V0203");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.clause, "PS3.5 §6.2");
    assert_eq!(
        finding.message,
        "Rows (0028,0010) has a value length of 3, not a multiple of 2, the size of one US value"
    );
    let finding = one(&dataset(&[(
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
        Vr::Ow,
        &[0; 3],
    )]));
    assert_eq!(finding.rule, Rule::LengthNotMultiple);
}

#[test]
fn a_known_tag_encoded_as_un_is_information() {
    // Covers: REQ-VAL-0004
    let finding = one(&dataset(&[(tags::PATIENT_NAME, Vr::Un, b"A^B ")]));
    assert_eq!(finding.rule, Rule::KnownTagAsUn);
    assert_eq!(finding.rule.to_string(), "V0204");
    assert_eq!(finding.severity, Severity::Info);
    assert_eq!(finding.clause, "PS3.5 §6.2.2");
    assert_eq!(
        finding.message,
        "Patient's Name (0010,0010) is encoded with VR UN; the dictionary gives PN: its values \
         are counted as PN"
    );
    // An entry whose VRs count values differently: nothing to count by.
    let finding = one(&dataset(&[(tags::LUT_DATA, Vr::Un, &[0; 3])]));
    assert_eq!(
        finding.message,
        "LUT Data (0028,3006) is encoded with VR UN; the dictionary gives US or OW: its value is \
         not checked"
    );
    // UN where the dictionary gives UN.
    none(&dataset(&[(tags::SELECTOR_UN_VALUE, Vr::Un, &[1, 2, 3])]));
    // UN is never allowed for the File Meta Information (PS3.5 §6.2.2).
    let finding = one(&dataset(&[(tags::TRANSFER_SYNTAX_UID, Vr::Un, b"1.2\0")]));
    assert_eq!(finding.rule, Rule::VrMismatch);
}

#[test]
fn the_values_of_a_known_tag_encoded_as_un_are_counted_by_the_dictionary_vr() {
    // Covers: REQ-VAL-0004
    // PS3.5 §6.2.2: the value of UN is in Implicit VR Little Endian, so that the dictionary VR
    // tells how to read it: here two PN values where the VM is 1.
    let found = vr_vm(&dataset(&[(tags::PATIENT_NAME, Vr::Un, b"A\\B ")]));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::VmMismatch]);
    assert_eq!(
        found[1].message,
        "Patient's Name (0010,0010) has 2 values, counted as PN; the dictionary gives VM 1"
    );
    assert_eq!(found[1].path.to_string(), "(0010,0010)");
    // Two DS values where the VM is 3.
    let found = vr_vm(&dataset(&[(
        tags::IMAGE_POSITION_PATIENT,
        Vr::Un,
        b"0\\0 ",
    )]));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::VmMismatch]);
    // Binary: the length over the size of one value of the dictionary VR, two US values here.
    let found = vr_vm(&dataset(&[(tags::ROWS, Vr::Un, &[0, 1, 0, 1])]));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::VmMismatch]);
    none_but_un(&dataset(&[(tags::ROWS, Vr::Un, &[0, 1])]));
    // A length that is no whole number of values of the dictionary VR.
    let found = vr_vm(&dataset(&[(tags::ROWS, Vr::Un, &[0, 1, 0])]));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::LengthNotMultiple]);
    assert_eq!(
        found[1].message,
        "Rows (0028,0010), encoded with VR UN, has a value length of 3, not a multiple of 2, the \
         size of one US value, the VR the dictionary gives"
    );
    // "US or SS" count alike, by the first.
    let found = vr_vm(&dataset(&[(tags::PIXEL_PADDING_VALUE, Vr::Un, &[0; 4])]));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::VmMismatch]);
    assert!(
        found[1].message.contains("counted as US"),
        "{}",
        found[1].message
    );
    // Within the VM, empty, a sequence of items, a single-valued VR: only the UN is noted.
    none_but_un(&dataset(&[(
        tags::IMAGE_TYPE,
        Vr::Un,
        b"ORIGINAL\\PRIMARY ",
    )]));
    none_but_un(&dataset(&[(tags::IMAGE_TYPE, Vr::Un, b"")]));
    none_but_un(&dataset(&[(tags::PATIENT_COMMENTS, Vr::Un, b"a\\b\\c ")]));
    let mut un_sequence = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![]);
    un_sequence.vr = Vr::Un;
    none_but_un(&with(Dataset::new(), un_sequence));
    // A text value left unread is not counted; a binary one is, from its length.
    let deferred = |tag, length| {
        let range = ByteRange { offset: 0, length };
        let byte_order = ByteOrder::LittleEndian;
        DataElement::new(
            tag,
            Vr::Un,
            Value::Deferred(DeferredValue { range, byte_order }),
        )
    };
    none_but_un(&with(Dataset::new(), deferred(tags::IMAGE_TYPE, 1 << 20)));
    let found = vr_vm(&with(Dataset::new(), deferred(tags::ROWS, 1 << 20)));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::VmMismatch]);
}

#[test]
fn the_values_of_a_known_tag_encoded_as_un_are_split_under_the_character_set() {
    // Covers: REQ-VAL-0004
    // In JIS X 0208 (ISO 2022 IR 87), 0x215C is FULLWIDTH PLUS SIGN: one PN value, whose second
    // byte is no delimiter (PS3.5 §6.1.2.3), in the data set and in an item that inherits it.
    let name: &[u8] = b"\x1B$B!\\\x1B(B";
    let mut top = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"\\ISO 2022 IR 87 ")]);
    top.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Un, name));
    let item = dataset(&[(tags::PERSON_NAME, Vr::Un, name)]);
    top.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    assert_eq!(
        rules(&vr_vm(&top)),
        [Rule::KnownTagAsUn, Rule::KnownTagAsUn]
    );
    // Without the character set every 0x5C counts: two values where the VM is 1.
    let found = vr_vm(&dataset(&[(tags::PATIENT_NAME, Vr::Un, name)]));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::VmMismatch]);
}

#[test]
fn a_private_creator_is_lo_with_one_value() {
    // Covers: REQ-VAL-0004
    let creator = Tag::new(0x0009, 0x0010);
    none(&dataset(&[(creator, Vr::Lo, b"ACME 1.0")]));

    let finding = one(&dataset(&[(creator, Vr::Cs, b"ACME")]));
    assert_eq!(finding.rule, Rule::VrMismatch);
    assert_eq!(
        finding.message,
        "Private Creator (0009,0010) is encoded with VR CS; PS3.5 §7.8.1 gives LO"
    );
    // Never UN (PS3.5 §6.2.2).
    let finding = one(&dataset(&[(creator, Vr::Un, b"ACME")]));
    assert_eq!(finding.rule, Rule::VrMismatch);
    // Its value, in Implicit VR Little Endian, is read as LO all the same (§6.2.2): two values.
    let found = vr_vm(&dataset(&[(creator, Vr::Un, b"ACME\\FOO ")]));
    assert_eq!(rules(&found), [Rule::VrMismatch, Rule::VmMismatch]);
    assert_eq!(
        found[1].message,
        "Private Creator (0009,0010) has 2 values, counted as LO; PS3.5 §7.8.1 gives VM 1"
    );

    let finding = one(&dataset(&[(creator, Vr::Lo, b"A\\B ")]));
    assert_eq!(finding.rule, Rule::VmMismatch);

    // The other private data elements are not checked for VR and VM, nor are standard tags the
    // dictionary does not know.
    let unknown = Tag::new(0x0008, 0x0003);
    assert!(dcmkit::dictionary::get(unknown).is_none());
    none(&dataset(&[
        (creator, Vr::Lo, b"ACME 1.0"),
        (Tag::new(0x0009, 0x1001), Vr::Us, &[0; 4]),
        (Tag::new(0x0009, 0x1002), Vr::Un, b"x\\y\\z "),
        (unknown, Vr::Fd, &[0; 3]),
    ]));
}

#[test]
fn a_group_length_is_ul_with_one_value() {
    // Covers: REQ-VAL-0004
    let length = Tag::new(0x0008, 0x0000);
    none(&dataset(&[(length, Vr::Ul, &[0; 4])]));
    let finding = one(&dataset(&[(length, Vr::Us, &[0; 2])]));
    assert_eq!(finding.rule, Rule::VrMismatch);
    assert_eq!(
        finding.message,
        "Group Length (0008,0000) is encoded with VR US; PS3.5 §7.2 gives UL"
    );
    let finding = one(&dataset(&[(length, Vr::Ul, &[0; 8])]));
    assert_eq!(finding.rule, Rule::VmMismatch);
    // A private group's too, and the one a repeating-group entry matches as well: (1000,0000)
    // is the lowest tag of Escape Triplet (1000,xxx0), US VM 3, and the Group Length of group
    // 1000, which wins.
    assert_eq!(
        tags::ESCAPE_TRIPLET,
        Tag::new(tags::ESCAPE_TRIPLET.group, 0x0000)
    );
    none(&dataset(&[
        (Tag::new(0x0009, 0x0000), Vr::Ul, &[0; 4]),
        (tags::ESCAPE_TRIPLET, Vr::Ul, &[0; 4]),
    ]));
}

#[test]
fn retired_and_repeating_group_entries_are_checked() {
    // Covers: REQ-VAL-0004
    // Data Set Type (0008,0040) is retired: US, VM 1, as a recommendation (PS3.6 §6).
    let entry = dcmkit::dictionary::get(tags::DATA_SET_TYPE).expect("in the dictionary");
    assert!(entry.retired);
    let finding = one(&dataset(&[(tags::DATA_SET_TYPE, Vr::Ss, &[0, 0])]));
    assert_eq!(finding.rule, Rule::RetiredMismatch);
    assert_eq!(
        finding.message,
        "Data Set Type (0008,0040), retired, is encoded with VR SS; the dictionary gives US"
    );
    // A length that is no whole number of values is an error, retired or not.
    let finding = one(&dataset(&[(tags::DATA_SET_TYPE, Vr::Us, &[0, 0, 0])]));
    assert_eq!(finding.rule, Rule::LengthNotMultiple);

    // Overlay Rows (60xx,0010) is a repeating group, and not retired.
    let rows = Tag::new(tags::OVERLAY_ROWS.group + 2, tags::OVERLAY_ROWS.element);
    none(&dataset(&[(rows, Vr::Us, &[0, 2])]));
    let finding = one(&dataset(&[(rows, Vr::Ss, &[0, 2])]));
    assert_eq!(finding.rule, Rule::VrMismatch);
    assert_eq!(finding.path.to_string(), "(6002,0010)");
    assert!(
        finding.message.starts_with("Overlay Rows (6002,0010)"),
        "{}",
        finding.message
    );
}

#[test]
fn a_retired_elements_vr_or_vm_other_than_the_dictionarys_is_a_warning() {
    // Covers: REQ-VAL-0004, REQ-VAL-0007
    // Recognition Code (0008,0010): retired, SH, VM 1.
    let finding = one(&dataset(&[(
        tags::RECOGNITION_CODE,
        Vr::Lo,
        b"ACR-NEMA 2.0",
    )]));
    assert_eq!(finding.rule, Rule::RetiredMismatch);
    assert_eq!(finding.rule.to_string(), "V0205");
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.clause, "PS3.6 §6");
    assert_eq!(
        finding.message,
        "Recognition Code (0008,0010), retired, is encoded with VR LO; the dictionary gives SH"
    );
    let finding = one(&dataset(&[(tags::RECOGNITION_CODE, Vr::Sh, b"A\\B ")]));
    assert_eq!(finding.rule, Rule::RetiredMismatch);
    assert_eq!(
        finding.message,
        "Recognition Code (0008,0010), retired, has 2 values; the dictionary gives VM 1"
    );
    // A retired element encoded as UN is information, as any other; its values, counted by the
    // dictionary VR, are a warning.
    let found = vr_vm(&dataset(&[(tags::RECOGNITION_CODE, Vr::Un, b"A\\B ")]));
    assert_eq!(rules(&found), [Rule::KnownTagAsUn, Rule::RetiredMismatch]);
    assert_eq!(
        found[1].message,
        "Recognition Code (0008,0010), retired, has 2 values, counted as SH; the dictionary \
         gives VM 1"
    );
    none(&dataset(&[(
        tags::RECOGNITION_CODE,
        Vr::Sh,
        b"ACR-NEMA 2.0",
    )]));
}

#[test]
fn nested_items_are_checked_with_their_path() {
    // Covers: REQ-VAL-0004, REQ-VAL-0007
    let good = dataset(&[(tags::REFERENCED_SOP_CLASS_UID, Vr::Ui, b"1.2\0")]);
    let bad = dataset(&[(tags::REFERENCED_FRAME_NUMBER, Vr::Ds, b"1\\2 ")]);
    let bad = with(
        Dataset::new(),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![bad]),
    );
    let top = with(
        Dataset::new(),
        DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![good, bad]),
    );
    let finding = one(&top);
    assert_eq!(finding.rule, Rule::VrMismatch, "(0008,1160) is IS 1-n");
    assert_eq!(
        finding.path.to_string(),
        "(0008,1115)[1].(0008,1140)[0].(0008,1160)"
    );
    assert!(top.get_path(&finding.path).is_some(), "the path resolves");
}

#[test]
fn values_are_split_under_the_character_set_in_effect() {
    // Covers: REQ-VAL-0004
    // In JIS X 0208 (ISO 2022 IR 87), 0x215C is FULLWIDTH PLUS SIGN: one value, whose second
    // byte is no delimiter (PS3.5 §6.1.2.3).
    let name: &[u8] = b"\x1B$B!\\\x1B(B";
    let mut top = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"\\ISO 2022 IR 87 ")]);
    top.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, name));
    let item = dataset(&[(tags::PERSON_NAME, Vr::Pn, name)]);
    top.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    none(&top);

    // Without the character set every 0x5C counts: two values where the VM is 1.
    let finding = one(&dataset(&[(tags::PATIENT_NAME, Vr::Pn, name)]));
    assert_eq!(finding.rule, Rule::VmMismatch);

    // In GB18030, 0x81 0x5C is one character.
    none(&dataset(&[
        (tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"GB18030 "),
        (tags::INSTITUTION_NAME, Vr::Lo, b"\x81\x5C"),
    ]));

    // A value that does not decode is split at every 0x5C.
    let finding = one(&dataset(&[(
        tags::INSTITUTION_NAME,
        Vr::Lo,
        b"M\xFCller\\X ",
    )]));
    assert_eq!(finding.rule, Rule::VmMismatch);
    assert!(
        finding.message.contains("has 2 values"),
        "{}",
        finding.message
    );
}

#[test]
fn empty_values_have_no_multiplicity_to_check() {
    // Covers: REQ-VAL-0004
    none(&dataset(&[
        (tags::IMAGE_TYPE, Vr::Cs, b""),
        // Delimiters alone are an empty value (PS3.5 §6.4).
        (tags::PIXEL_SPACING, Vr::Ds, b"\\ "),
        (tags::ROWS, Vr::Us, b""),
        (tags::PATIENT_NAME, Vr::Pn, b"  "),
    ]));
    none(&with(
        Dataset::new(),
        DataElement::sequence(tags::REFERENCED_SERIES_SEQUENCE, vec![]),
    ));
}

#[test]
fn an_unread_value_is_counted_from_its_length_if_binary() {
    // Covers: REQ-VAL-0004
    let unread = |tag, vr, length| {
        let range = ByteRange { offset: 0, length };
        let byte_order = ByteOrder::LittleEndian;
        DataElement::new(
            tag,
            vr,
            Value::Deferred(DeferredValue { range, byte_order }),
        )
    };
    let finding = one(&with(Dataset::new(), unread(tags::ROWS, Vr::Us, 4)));
    assert_eq!(finding.rule, Rule::VmMismatch);
    let finding = one(&with(Dataset::new(), unread(tags::ROWS, Vr::Us, 3)));
    assert_eq!(finding.rule, Rule::LengthNotMultiple);
    // Text is not counted: the values are not there to split.
    none(&with(Dataset::new(), unread(tags::IMAGE_TYPE, Vr::Cs, 8)));
}

#[test]
fn vrs_and_vms_are_checked_after_the_presence_of_attributes() {
    // Covers: REQ-VAL-0004
    let mut ct = dataset(&[(tags::ROWS, Vr::Ss, &[0, 2])]);
    ct.set_str(tags::SOP_CLASS_UID, uids::CT_IMAGE_STORAGE)
        .expect("a UID");
    let report = validate_against(&ct, iod_for_sop_class(uids::CT_IMAGE_STORAGE).expect("CT"));
    let last = report.findings.last().expect("findings");
    assert_eq!(last.rule, Rule::VrMismatch);
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.rule == Rule::TypeOneAbsent),
        "presence is checked too"
    );
    assert!(
        report
            .findings
            .iter()
            .all(|f| f.rule == Rule::VrMismatch || f.module.is_some())
    );
}

#[test]
fn vrs_and_vms_are_checked_without_an_iod_too() {
    // Covers: REQ-VAL-0004
    let mut private = dataset(&[(tags::ROWS, Vr::Ss, &[0, 2])]);
    private
        .set_str(tags::SOP_CLASS_UID, "1.2.826.0.1.3680043.9.9999.2")
        .expect("a UID");
    let report = validate(&private);
    let rules: Vec<Rule> = report.findings.iter().map(|f| f.rule).collect();
    assert_eq!(rules, [Rule::UnknownSopClass, Rule::VrMismatch]);
}

#[test]
fn vr_and_vm_findings_are_bounded() {
    // Covers: REQ-VAL-0004
    let elements: Vec<(Tag, Vr, &[u8])> = (0x10..0x40)
        .map(|element| (Tag::new(0x0009, element), Vr::Cs, &b"ACME"[..]))
        .collect();
    let report: Report = validate_with(
        &dataset(&elements),
        &ValidateOptions::new().with_max_findings(10),
    );
    assert_eq!(report.findings.len(), 11);
    assert_eq!(report.findings[10].rule, Rule::Truncated);
}

/// A value of `count` values of `vr`, as the VR encodes them.
fn value_of(vr: Vr, count: usize) -> Vec<u8> {
    let binary = match vr {
        Vr::Ss | Vr::Us => Some(2),
        Vr::At | Vr::Fl | Vr::Sl | Vr::Ul => Some(4),
        Vr::Fd | Vr::Sv | Vr::Uv => Some(8),
        _ => None,
    };
    if let Some(size) = binary {
        return vec![0; size * count];
    }
    match vr {
        Vr::Ob | Vr::Un | Vr::Ow => vec![0; 2],
        Vr::Of | Vr::Ol => vec![0; 4],
        Vr::Od | Vr::Ov => vec![0; 8],
        _ => {
            let mut text = vec!["1"; count].join("\\").into_bytes();
            if text.len() % 2 == 1 {
                text.push(if vr == Vr::Ui { 0 } else { b' ' });
            }
            text
        }
    }
}

/// A count of values within `vm`, from `pick`.
fn count_in(vm: Vm, pick: u32) -> u32 {
    match vm.max() {
        VmMax::Fixed(max) => vm.min() + pick % (max - vm.min() + 1),
        VmMax::Unbounded { step } => {
            let step = step.max(1);
            let base = vm.min().div_ceil(step).max(1) * step;
            base + (pick % 4) * step
        }
    }
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// Any dictionary element encoded with one of its VRs and a number of values its VM allows
    /// gives no finding about VRs or VMs.
    #[test]
    fn a_vr_and_vm_from_the_dictionary_give_no_finding(
        index in 0..entries().len(),
        which in 0usize..3,
        pick in 0u32..100,
    ) {
        // Covers: REQ-VAL-0004
        let entry = &entries()[index];
        prop_assume!(!entry.vrs.is_empty() && !entry.tag.is_group_length());
        prop_assume!(![tags::SPECIFIC_CHARACTER_SET, tags::SOP_CLASS_UID].contains(&entry.tag));
        let vr = entry.vrs[which % entry.vrs.len()];
        let element = if vr == Vr::Sq {
            DataElement::sequence(entry.tag, vec![Dataset::new()])
        } else {
            let count = entry.vm.map_or(1, |vm| count_in(vm, pick));
            let count = usize::try_from(count).expect("small");
            DataElement::bytes(entry.tag, vr, value_of(vr, count))
        };
        let found = vr_vm(&with(Dataset::new(), element));
        prop_assert!(found.is_empty(), "{} {vr}: {found:#?}", entry.tag);
    }

    /// One value too many for an element of a fixed VM is a VM finding (V0205 if retired).
    #[test]
    fn one_value_too_many_is_a_vm_finding(index in 0..entries().len()) {
        // Covers: REQ-VAL-0004
        let entry = &entries()[index];
        let (Some(vr), Some(vm)) = (entry.vr(), entry.vm) else {
            return Ok(());
        };
        let VmMax::Fixed(max) = vm.max() else {
            return Ok(());
        };
        let binary = [Vr::Us, Vr::Ul, Vr::Fd, Vr::Fl, Vr::Ss, Vr::Sl, Vr::At, Vr::Sv, Vr::Uv];
        prop_assume!(vr.is_backslash_delimited() || binary.contains(&vr));
        prop_assume!(!entry.tag.is_group_length());
        prop_assume!(![tags::SPECIFIC_CHARACTER_SET, tags::SOP_CLASS_UID].contains(&entry.tag));
        let count = usize::try_from(max + 1).expect("small");
        let element = DataElement::bytes(entry.tag, vr, value_of(vr, count));
        let found = vr_vm(&with(Dataset::new(), element));
        prop_assert_eq!(found.len(), 1, "{} {}: {:#?}", entry.tag, vr, found);
        let expected = if entry.retired { Rule::RetiredMismatch } else { Rule::VmMismatch };
        prop_assert_eq!(found[0].rule, expected);
    }
}

#[test]
fn a_private_binary_values_length_is_checked_without_a_dictionary() {
    // Covers: REQ-VAL-0004
    let creator = (Tag::new(0x0009, 0x0010), Vr::Lo, &b"ACME 1.0"[..]);
    for (vr, size) in [
        (Vr::At, 4),
        (Vr::Fd, 8),
        (Vr::Fl, 4),
        (Vr::Sl, 4),
        (Vr::Ss, 2),
        (Vr::Sv, 8),
        (Vr::Ul, 4),
        (Vr::Us, 2),
        (Vr::Uv, 8),
    ] {
        let tag = Tag::new(0x0009, 0x1001);
        let whole = vec![0; size * 2];
        none(&dataset(&[creator, (tag, vr, &whole)]));
        none(&dataset(&[creator, (tag, vr, &[])]));
        let odd = vec![0; size * 2 + 1];
        let finding = one(&dataset(&[creator, (tag, vr, &odd)]));
        assert_eq!(finding.rule, Rule::LengthNotMultiple);
        assert_eq!(finding.path.to_string(), "(0009,1001)");
        assert_eq!(
            finding.message,
            format!(
                "(0009,1001) has a value length of {}, not a multiple of {size}, the size of one \
                 {vr} value",
                odd.len()
            )
        );
    }
    // No VR check: other VRs, UN (Implicit VR), and encodings with no unit are left alone.
    none(&dataset(&[
        creator,
        (Tag::new(0x0009, 0x1001), Vr::Un, &[0; 3]),
        (Tag::new(0x0009, 0x1002), Vr::Ob, &[0; 3]),
        (Tag::new(0x0009, 0x1003), Vr::Ow, &[0; 3]),
        (Tag::new(0x0009, 0x1004), Vr::Lo, b"abc"),
    ]));
    // A standard tag the dictionary does not know stays unchecked.
    let unknown = Tag::new(0x0008, 0x0003);
    assert!(dcmkit::dictionary::get(unknown).is_none());
    none(&dataset(&[(unknown, Vr::Us, &[0; 3])]));
    // A Private Creator is checked as before, once.
    let finding = one(&dataset(&[(Tag::new(0x0009, 0x0010), Vr::Us, &[0; 4])]));
    assert_eq!(finding.rule, Rule::VrMismatch);
}

#[test]
fn a_private_binary_values_length_is_checked_in_nested_items() {
    // Covers: REQ-VAL-0004
    let item = dataset(&[
        (Tag::new(0x0009, 0x0010), Vr::Lo, b"ACME 1.0"),
        (Tag::new(0x0009, 0x1001), Vr::Fl, &[0; 6]),
    ]);
    let top = with(
        Dataset::new(),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]),
    );
    let finding = one(&top);
    assert_eq!(finding.rule, Rule::LengthNotMultiple);
    assert_eq!(finding.path.to_string(), "(0008,1140)[0].(0009,1001)");
}

#[test]
fn a_private_element_with_a_dictionary_entry_is_not_reported_twice() {
    // Covers: REQ-VAL-0004
    use dcmkit::dictionary::{PrivateDictionary, PrivateEntry};
    struct Acme;
    impl PrivateDictionary for Acme {
        fn get(&self, creator: &str, group: u16, offset: u8) -> Option<PrivateEntry<'_>> {
            (creator == "ACME 1.0" && group == 0x0009 && offset == 0x01).then_some(PrivateEntry {
                keyword: "",
                name: "Acme thing",
                vrs: &[Vr::Us],
                vm: None,
            })
        }
    }
    let data = dataset(&[
        (Tag::new(0x0009, 0x0010), Vr::Lo, b"ACME 1.0"),
        (Tag::new(0x0009, 0x1001), Vr::Us, &[0; 3]),
    ]);
    let options = ValidateOptions::new().with_private_dictionary(&Acme);
    let found: Vec<_> = validate_with(&data, &options)
        .findings
        .into_iter()
        .filter(|finding| (200..300).contains(&finding.rule.number()))
        .collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].message.starts_with("Acme thing (0009,1001)"));
}
