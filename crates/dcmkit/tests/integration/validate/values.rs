//! Value formats per VR (REQ-VAL-0005; PS3.5 §6.2 Table 6.2-1, §6.1.2, §9.1), on data sets built
//! in memory.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::encoding::ByteOrder;
use dcmkit::object::{ByteRange, DataElement, Dataset, DeferredValue, Value};
use dcmkit::validate::{Finding, Rule, Severity, validate};
use proptest::prelude::*;

/// A data set of the elements `(tag, vr, value)`.
fn dataset(elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    for &(tag, vr, value) in elements {
        dataset.insert(DataElement::bytes(tag, vr, value.to_vec()));
    }
    dataset
}

/// The V03xx findings of validating `dataset`, which has no SOP Class.
fn values(dataset: &Dataset<'_>) -> Vec<Finding> {
    validate(dataset)
        .findings
        .into_iter()
        .filter(|finding| (300..400).contains(&finding.rule.number()))
        .collect()
}

/// The V03xx findings of the one element `(tag, vr, value)`.
fn of(tag: Tag, vr: Vr, value: &[u8]) -> Vec<Finding> {
    values(&dataset(&[(tag, vr, value)]))
}

/// The rules of the V03xx findings of the one element `(tag, vr, value)`.
fn rules(tag: Tag, vr: Vr, value: &[u8]) -> Vec<Rule> {
    of(tag, vr, value)
        .into_iter()
        .map(|finding| finding.rule)
        .collect()
}

/// The one V03xx finding of the one element `(tag, vr, value)`.
fn one(tag: Tag, vr: Vr, value: &[u8]) -> Finding {
    let found = of(tag, vr, value);
    assert_eq!(found.len(), 1, "{value:?}: {found:#?}");
    found.into_iter().next().expect("one")
}

/// Asserts that the element `(tag, vr, value)` has no V03xx finding.
fn fine(tag: Tag, vr: Vr, value: &[u8]) {
    let found = of(tag, vr, value);
    assert!(
        found.is_empty(),
        "{}: {found:#?}",
        String::from_utf8_lossy(value)
    );
}

#[test]
fn the_rules_are_numbered_with_their_severities_and_clauses() {
    // Covers: REQ-VAL-0005, REQ-VAL-0007
    let expected = [
        (Rule::ValueTooLong, 301, Severity::Error, "PS3.5 §6.2"),
        (
            Rule::InvalidCharacter,
            302,
            Severity::Error,
            "PS3.5 §6.2, §6.1.2",
        ),
        (
            Rule::MalformedValue,
            303,
            Severity::Error,
            "PS3.5 §6.2, §9.1",
        ),
        (Rule::LegacyForm, 304, Severity::Warning, "PS3.5 §6.2"),
        (Rule::ValueNotChecked, 305, Severity::Info, "PS3.5 §6.1.2"),
    ];
    for (rule, number, severity, clause) in expected {
        assert_eq!(rule.number(), number);
        assert_eq!(Rule::from_number(number), Some(rule));
        assert_eq!(rule.severity(), severity, "{rule}");
        assert_eq!(rule.clause(), clause, "{rule}");
    }
}

#[test]
fn values_longer_than_table_6_2_1_allows_in_bytes() {
    // Covers: REQ-VAL-0005
    let cases: [(Tag, Vr, usize, u8); 9] = [
        (tags::RETRIEVE_AE_TITLE, Vr::Ae, 16, b'A'),
        (tags::PATIENT_AGE, Vr::As, 4, b'0'),
        (tags::MODALITY, Vr::Cs, 16, b'A'),
        (tags::STUDY_DATE, Vr::Da, 8, b'1'),
        (tags::SLICE_THICKNESS, Vr::Ds, 16, b'1'),
        (tags::ACQUISITION_DATE_TIME, Vr::Dt, 26, b'1'),
        (tags::INSTANCE_NUMBER, Vr::Is, 12, b'1'),
        (tags::STUDY_TIME, Vr::Tm, 14, b'1'),
        (tags::SOP_INSTANCE_UID, Vr::Ui, 64, b'1'),
    ];
    for (tag, vr, max, fill) in cases {
        let too_long = vec![fill; max + 1];
        let found = rules(tag, vr, &too_long);
        assert!(found.contains(&Rule::ValueTooLong), "{vr}: {found:?}");
        let finding = of(tag, vr, &too_long)
            .into_iter()
            .find(|finding| finding.rule == Rule::ValueTooLong)
            .expect("found");
        assert!(
            finding.message.contains(&format!("the {vr} value"))
                && finding.message.contains(&format!("allows {max}")),
            "{}",
            finding.message
        );
        // Trailing spaces are padding (UI pads with NULL).
        let mut padded = vec![fill; max];
        padded.push(if vr == Vr::Ui { 0 } else { b' ' });
        assert!(
            !rules(tag, vr, &padded).contains(&Rule::ValueTooLong),
            "{vr}: trailing padding"
        );
    }
    assert_eq!(
        rules(tags::SLICE_THICKNESS, Vr::Ds, b" 1.00000000000000"),
        [Rule::ValueTooLong],
        "17 bytes with the leading space"
    );
    fine(tags::SLICE_THICKNESS, Vr::Ds, b"1.00000000000000 ");
}

#[test]
fn values_longer_than_table_6_2_1_allows_in_characters() {
    // Covers: REQ-VAL-0005
    let cases: [(Tag, Vr, usize); 4] = [
        (tags::STATION_NAME, Vr::Sh, 16),
        (tags::INSTITUTION_NAME, Vr::Lo, 64),
        (tags::DERIVATION_DESCRIPTION, Vr::St, 1024),
        (tags::ADDITIONAL_PATIENT_HISTORY, Vr::Lt, 10240),
    ];
    for (tag, vr, max) in cases {
        fine(tag, vr, &vec![b'a'; max]);
        let finding = one(tag, vr, &vec![b'a'; max + 1]);
        assert_eq!(finding.rule, Rule::ValueTooLong);
        assert_eq!(finding.severity, Severity::Error);
        assert!(
            finding
                .message
                .contains(&format!("is {} characters long", max + 1)),
            "{}",
            finding.message
        );
    }
    // UC and UT have no maximum but their length field's.
    let long = if cfg!(miri) { 20_000 } else { 100_000 };
    fine(
        tags::STRAIN_ADDITIONAL_INFORMATION,
        Vr::Uc,
        &vec![b'a'; long],
    );
    fine(tags::TEXT_VALUE, Vr::Ut, &vec![b'a'; long]);

    // Characters, not bytes: 16 two-byte UTF-8 characters are a valid SH.
    let mut utf8 = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 192")]);
    utf8.insert(DataElement::bytes(
        tags::STATION_NAME,
        Vr::Sh,
        "ü".repeat(16).into_bytes(),
    ));
    assert!(values(&utf8).is_empty(), "{:#?}", values(&utf8));
    utf8.insert(DataElement::bytes(
        tags::STATION_NAME,
        Vr::Sh,
        "ü".repeat(17).into_bytes(),
    ));
    assert_eq!(
        values(&utf8).iter().map(|f| f.rule).collect::<Vec<_>>(),
        [Rule::ValueTooLong]
    );
}

#[test]
fn a_person_name_has_64_characters_per_component_group() {
    // Covers: REQ-VAL-0005
    // PS3.5 §6.2.1.2: "including the delimiter for the component group", the `=` that ends
    // each group but the last.
    let (with_delimiter, last) = ("a".repeat(63), "a".repeat(64));
    fine(
        tags::PATIENT_NAME,
        Vr::Pn,
        format!("{with_delimiter}={with_delimiter}={last}").as_bytes(),
    );
    let finding = one(tags::PATIENT_NAME, Vr::Pn, format!("{last}=x").as_bytes());
    assert_eq!(finding.rule, Rule::ValueTooLong);
    assert!(
        finding
            .message
            .contains("component group 1 of 65 characters, its delimiter included")
            && finding.message.contains("PS3.5 §6.2.1.2"),
        "{}",
        finding.message
    );
    let finding = one(
        tags::PATIENT_NAME,
        Vr::Pn,
        format!("Doe={last}a").as_bytes(),
    );
    assert_eq!(finding.rule, Rule::ValueTooLong);
    assert!(
        finding
            .message
            .contains("component group 2 of 65 characters; PS3.5")
            && !finding.message.contains("delimiter"),
        "{}",
        finding.message
    );
}

#[test]
fn a_person_name_has_at_most_three_groups_of_five_components() {
    // Covers: REQ-VAL-0005
    fine(tags::PATIENT_NAME, Vr::Pn, b"Doe^Jane^M^Dr^Jr=a^b^c^d^e=x");
    fine(tags::PATIENT_NAME, Vr::Pn, b"=Yamada");
    let finding = one(tags::PATIENT_NAME, Vr::Pn, b"a=b=c=d");
    assert_eq!(finding.rule, Rule::MalformedValue);
    assert!(
        finding.message.contains("4 component groups") && finding.message.contains("PN"),
        "{}",
        finding.message
    );
    let finding = one(tags::PATIENT_NAME, Vr::Pn, b"a^b^c^d^e^f");
    assert_eq!(finding.rule, Rule::MalformedValue);
    assert!(
        finding.message.contains("6 components"),
        "{}",
        finding.message
    );
}

#[test]
fn characters_outside_the_repertoire_of_a_default_repertoire_vr() {
    // Covers: REQ-VAL-0005
    let cases: [(Tag, Vr, &[u8], &[u8]); 10] = [
        (tags::MODALITY, Vr::Cs, b"CT_2 X", b"ct"),
        (tags::RETRIEVE_AE_TITLE, Vr::Ae, b"STORE-SCP 1", b"A\tB"),
        (tags::PATIENT_AGE, Vr::As, b"018M", b"018m"),
        (tags::STUDY_DATE, Vr::Da, b"19930822", b"1993-08-"),
        (tags::SLICE_THICKNESS, Vr::Ds, b" -1.5e+3", b"1,5"),
        (
            tags::ACQUISITION_DATE_TIME,
            Vr::Dt,
            b"20200101-0500",
            b"2020T",
        ),
        (tags::INSTANCE_NUMBER, Vr::Is, b" +12 ", b"1.0"),
        (tags::STUDY_TIME, Vr::Tm, b"070907.0705", b"07h"),
        (tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3", b"1.2.a"),
        (
            tags::RETRIEVE_URL,
            Vr::Ur,
            b"https://example.com/a?b=c#d%20",
            b"http://a/<b>",
        ),
    ];
    for (tag, vr, good, bad) in cases {
        fine(tag, vr, good);
        let finding = one(tag, vr, bad);
        assert_eq!(finding.rule, Rule::InvalidCharacter, "{vr} {bad:?}");
        assert_eq!(finding.severity, Severity::Error);
        assert!(
            finding
                .message
                .contains(&format!("outside the {vr} repertoire")),
            "{}",
            finding.message
        );
    }
    // No extended characters, nor escape sequences, in a default-repertoire VR, whatever the
    // Specific Character Set.
    let mut latin1 = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100")]);
    latin1.insert(DataElement::bytes(
        tags::MODALITY,
        Vr::Cs,
        b"R\xDCCKEN".to_vec(),
    ));
    let found = values(&latin1);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0].message.contains("DCH at offset 1"),
        "{}",
        found[0].message
    );
    assert_eq!(
        rules(tags::MODALITY, Vr::Cs, b"\x1B(B"),
        [Rule::InvalidCharacter]
    );
}

#[test]
fn control_characters_in_text() {
    // Covers: REQ-VAL-0005
    for (tag, vr) in [
        (tags::STATION_NAME, Vr::Sh),
        (tags::INSTITUTION_NAME, Vr::Lo),
        (tags::PATIENT_NAME, Vr::Pn),
        (tags::STRAIN_ADDITIONAL_INFORMATION, Vr::Uc),
    ] {
        let finding = one(tag, vr, b"a\rb");
        assert_eq!(finding.rule, Rule::InvalidCharacter, "{vr}");
        assert!(
            finding.message.contains("control character U+000D"),
            "{}",
            finding.message
        );
    }
    for (tag, vr) in [
        (tags::DERIVATION_DESCRIPTION, Vr::St),
        (tags::ADDITIONAL_PATIENT_HISTORY, Vr::Lt),
        (tags::TEXT_VALUE, Vr::Ut),
    ] {
        fine(tag, vr, b"line 1\r\n\tline 2\x0C\\ and a backslash");
        assert_eq!(
            rules(tag, vr, b"bell\x07"),
            [Rule::InvalidCharacter],
            "{vr}"
        );
        assert_eq!(rules(tag, vr, b"a\0b"), [Rule::InvalidCharacter], "{vr}");
    }
    // An ESC is no escape sequence outside ISO 2022 code extensions.
    assert_eq!(
        rules(tags::INSTITUTION_NAME, Vr::Lo, b"\x1B(Ba"),
        [Rule::InvalidCharacter]
    );
}

#[test]
fn bytes_the_specific_character_set_does_not_define() {
    // Covers: REQ-VAL-0005
    // The default repertoire is ASCII.
    let finding = one(tags::PATIENT_NAME, Vr::Pn, b"M\xFCller");
    assert_eq!(finding.rule, Rule::InvalidCharacter);
    assert!(
        finding
            .message
            .contains("FCH at offset 1, which the Default Character Repertoire does not define"),
        "{}",
        finding.message
    );
    let mut latin1 = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100")]);
    latin1.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"M\xFCller".to_vec(),
    ));
    assert!(values(&latin1).is_empty());

    let mut utf8 = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 192")]);
    utf8.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"M\xFCller".to_vec(),
    ));
    let found = values(&utf8);
    assert_eq!(found.len(), 1);
    assert!(
        found[0].message.contains("\"ISO_IR 192\" does not define"),
        "{}",
        found[0].message
    );
}

#[test]
fn an_escape_sequence_to_an_undeclared_character_set() {
    // Covers: REQ-VAL-0005
    // PS3.5 §6.1.2.4, §6.1.2.5.4: the sets of the escape sequences are those (0008,0005)
    // declares. Japanese JIS X 0208 is declared here, Korean KS X 1001 is not.
    let mut set = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"\\ISO 2022 IR 87")]);
    set.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"Yamada^Tarou=\x1B$B;3ED\x1B(B^\x1B$BB@O:\x1B(B".to_vec(),
    ));
    assert!(values(&set).is_empty(), "{:#?}", values(&set));
    set.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"Hong^Gildong=\x1B$)C\xC8\xAB^\xB1\xE6\xB5\xBF".to_vec(),
    ));
    let found = values(&set);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::InvalidCharacter);
    assert!(
        found[0].message.contains("does not declare"),
        "{}",
        found[0].message
    );
}

#[test]
fn the_character_set_is_inherited_into_items() {
    // Covers: REQ-VAL-0005
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::PERSON_NAME,
        Vr::Pn,
        b"M\xFCller".to_vec(),
    ));
    let mut latin1 = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO_IR 100")]);
    latin1.insert(DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![item.clone()],
    ));
    assert!(values(&latin1).is_empty(), "{:#?}", values(&latin1));

    let mut ascii = Dataset::new();
    ascii.insert(DataElement::sequence(tags::CONTENT_SEQUENCE, vec![item]));
    let found = values(&ascii);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path.to_string(), "(0040,A730)[0].(0040,A123)");
}

#[test]
fn text_under_an_unsupported_character_set_is_not_checked() {
    // Covers: REQ-VAL-0005
    let mut set = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"ISO IR 100")]);
    set.insert(DataElement::bytes(
        tags::STATION_NAME,
        Vr::Sh,
        vec![b'a'; 40],
    ));
    // A default-repertoire VR is checked all the same.
    set.insert(DataElement::bytes(
        tags::STUDY_DATE,
        Vr::Da,
        b"2020".to_vec(),
    ));
    let found = values(&set);
    let found: Vec<(Rule, String)> = found
        .into_iter()
        .map(|finding| (finding.rule, finding.path.to_string()))
        .collect();
    assert_eq!(
        found,
        [
            (Rule::MalformedValue, "(0008,0020)".to_owned()),
            (Rule::ValueNotChecked, "(0008,1010)".to_owned()),
        ]
    );
    let finding = values(&set)
        .into_iter()
        .find(|finding| finding.rule == Rule::ValueNotChecked)
        .expect("found");
    assert_eq!(finding.severity, Severity::Info);
}

#[test]
fn malformed_values_per_vr() {
    // Covers: REQ-VAL-0005
    let cases: [(Tag, Vr, &[u8], &str); 26] = [
        (tags::STUDY_DATE, Vr::Da, b"19930230", "day"),
        (tags::STUDY_DATE, Vr::Da, b"1993082", "length"),
        (tags::STUDY_DATE, Vr::Da, b"00000000", "month"),
        (tags::STUDY_TIME, Vr::Tm, b"2400", "hour"),
        (tags::STUDY_TIME, Vr::Tm, b"021", "length"),
        (tags::STUDY_TIME, Vr::Tm, b"120000.1234567", ""),
        (tags::STUDY_TIME, Vr::Tm, b"1200.5", ""),
        (tags::STUDY_TIME, Vr::Tm, b" 1200", "leading space"),
        (tags::ACQUISITION_DATE_TIME, Vr::Dt, b"2020010", ""),
        (
            tags::ACQUISITION_DATE_TIME,
            Vr::Dt,
            b"20200101+1500",
            "offset",
        ),
        (
            tags::ACQUISITION_DATE_TIME,
            Vr::Dt,
            b"2020 0101",
            "embedded space",
        ),
        (tags::ACQUISITION_DATE_TIME, Vr::Dt, b"20200101-0000", ""),
        (tags::SLICE_THICKNESS, Vr::Ds, b"1.2.3", ""),
        (tags::SLICE_THICKNESS, Vr::Ds, b"1 2", "embedded space"),
        (tags::SLICE_THICKNESS, Vr::Ds, b"1e", "exponent"),
        (tags::SLICE_THICKNESS, Vr::Ds, b"+-1", ""),
        (tags::INSTANCE_NUMBER, Vr::Is, b"2147483648", "range"),
        (tags::INSTANCE_NUMBER, Vr::Is, b"1-", "sign"),
        (tags::PATIENT_AGE, Vr::As, b"18M", "three digits"),
        (tags::SOP_INSTANCE_UID, Vr::Ui, b"1.02.3", "leading zero"),
        (tags::SOP_INSTANCE_UID, Vr::Ui, b"1..3", "empty"),
        (tags::RETRIEVE_URL, Vr::Ur, b"http://a b", "embedded space"),
        (
            tags::RETRIEVE_URL,
            Vr::Ur,
            b"http://x/%zz",
            "'%' at offset 9",
        ),
        (
            tags::RETRIEVE_URL,
            Vr::Ur,
            b"http://x/%4",
            "'%' at offset 9",
        ),
        (tags::RETRIEVE_URL, Vr::Ur, b"http://x/%", "'%' at offset 9"),
        (
            tags::RETRIEVE_URL,
            Vr::Ur,
            b"http://x/%  ",
            "'%' at offset 9",
        ),
    ];
    for (tag, vr, value, why) in cases {
        let finding = one(tag, vr, value);
        assert_eq!(
            finding.rule,
            Rule::MalformedValue,
            "{vr} {}: {finding:#?}",
            String::from_utf8_lossy(value)
        );
        assert!(
            finding.message.contains(&format!("is no valid {vr}")) && finding.message.contains(why),
            "{}",
            finding.message
        );
    }
    assert_eq!(
        rules(tags::RETRIEVE_URL, Vr::Ur, b" http://a"),
        [Rule::MalformedValue],
        "a leading space"
    );
    for (tag, vr, value) in [
        (tags::STUDY_DATE, Vr::Da, &b"20000229"[..]),
        (tags::STUDY_TIME, Vr::Tm, b"235960.999999"),
        (tags::STUDY_TIME, Vr::Tm, b"07"),
        (tags::ACQUISITION_DATE_TIME, Vr::Dt, b"2007-0500"),
        (
            tags::ACQUISITION_DATE_TIME,
            Vr::Dt,
            b"19530827111300.0+1400",
        ),
        (tags::SLICE_THICKNESS, Vr::Ds, b"  .5 "),
        (tags::SLICE_THICKNESS, Vr::Ds, b"5."),
        (tags::SLICE_THICKNESS, Vr::Ds, b"-1.25E+02"),
        (tags::INSTANCE_NUMBER, Vr::Is, b" -2147483648"),
        (tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.0.3\0"),
        (tags::RETRIEVE_URL, Vr::Ur, b"http://a/b  "),
        (tags::RETRIEVE_URL, Vr::Ur, b"http://a/%2f%4A%ff"),
    ] {
        fine(tag, vr, value);
    }
}

#[test]
fn an_application_entity_of_spaces_alone() {
    // Covers: REQ-VAL-0005
    let finding = one(tags::RETRIEVE_AE_TITLE, Vr::Ae, b"    ");
    assert_eq!(finding.rule, Rule::MalformedValue);
    assert!(
        finding.message.contains("spaces alone"),
        "{}",
        finding.message
    );
    // The space that pads an empty last value is no value of spaces.
    fine(tags::RETRIEVE_AE_TITLE, Vr::Ae, b"AE\\ ");
    fine(tags::RETRIEVE_AE_TITLE, Vr::Ae, b" STORE  ");
}

#[test]
fn uid_padding_is_one_null() {
    // Covers: REQ-VAL-0005
    fine(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3\0");
    fine(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2\\1.23\0");
    assert_eq!(
        rules(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.2.3 "),
        [Rule::InvalidCharacter],
        "SPACE pads no UI"
    );
    assert_eq!(
        rules(tags::SOP_INSTANCE_UID, Vr::Ui, b"1.23\0\0"),
        [Rule::InvalidCharacter],
        "one NULL"
    );
}

#[test]
fn legacy_forms_are_warnings_and_checked_as_the_standard_form() {
    // Covers: REQ-VAL-0005
    let finding = one(tags::STUDY_DATE, Vr::Da, b"1993.08.22");
    assert_eq!(finding.rule, Rule::LegacyForm);
    assert_eq!(finding.severity, Severity::Warning);
    assert!(
        finding.message.contains("YYYY.MM.DD") && finding.message.contains("\"19930822\""),
        "{}",
        finding.message
    );
    for time in [&b"17:46"[..], b"17:46:41", b"17:46:41.229"] {
        assert_eq!(rules(tags::STUDY_TIME, Vr::Tm, time), [Rule::LegacyForm]);
    }
    // Otherwise checked as the standard's: February 30th is no date.
    assert_eq!(
        rules(tags::STUDY_DATE, Vr::Da, b"1993.02.30"),
        [Rule::MalformedValue, Rule::LegacyForm]
    );
    assert_eq!(
        rules(tags::STUDY_TIME, Vr::Tm, b"25:00"),
        [Rule::MalformedValue, Rule::LegacyForm]
    );
    // Not the legacy form: a colon elsewhere is a character outside TM's repertoire.
    assert_eq!(
        rules(tags::STUDY_TIME, Vr::Tm, b"1:00"),
        [Rule::InvalidCharacter]
    );

    // NULL padding, of any VR but UI.
    for (tag, vr, value) in [
        (tags::MODALITY, Vr::Cs, &b"CT\0\0"[..]),
        (tags::INSTITUTION_NAME, Vr::Lo, b"Hospital\0"),
        (tags::SLICE_THICKNESS, Vr::Ds, b"1.5\0"),
    ] {
        let finding = one(tag, vr, value);
        assert_eq!(finding.rule, Rule::LegacyForm);
        assert!(finding.message.contains("NULL"), "{}", finding.message);
    }
    // Not padding: a NULL inside the value.
    assert_eq!(
        rules(tags::INSTITUTION_NAME, Vr::Lo, b"a\0b "),
        [Rule::InvalidCharacter]
    );
}

#[test]
fn each_value_of_a_multi_valued_element_is_checked_once_per_rule() {
    // Covers: REQ-VAL-0005
    let found = of(tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\primary\\axial\\X");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::InvalidCharacter);
    assert_eq!(found[0].path.to_string(), "(0008,0008)");
    assert!(
        found[0]
            .message
            .starts_with("Image Type (0008,0008): CS value 2 \"primary\"")
            && found[0].message.ends_with("; and 1 more value"),
        "{}",
        found[0].message
    );
    fine(tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\\\AXIAL ");
}

#[test]
fn a_value_that_breaches_a_rule_twice_counts_once() {
    // Covers: REQ-VAL-0005
    // A dotted date padded with NULL: two legacy forms, of one value.
    let found = of(tags::STUDY_DATE, Vr::Da, b"1993.08.22\0\0");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::LegacyForm);
    assert!(
        !found[0].message.contains("more value"),
        "{}",
        found[0].message
    );
    // A PN of too many groups and too many components.
    let found = of(tags::PATIENT_NAME, Vr::Pn, b"a^b^c^d^e^f=b=c=d");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::MalformedValue);
    assert!(
        !found[0].message.contains("more value"),
        "{}",
        found[0].message
    );
    // An undeclared escape sequence and a byte its set does not define, in one value.
    let mut set = dataset(&[(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, b"\\ISO 2022 IR 87")]);
    set.insert(DataElement::bytes(
        tags::INSTITUTION_NAME,
        Vr::Lo,
        b"\x1B$)C\xC8\xAB\x1B(B\x80".to_vec(),
    ));
    let found = values(&set);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::InvalidCharacter);
    assert!(
        !found[0].message.contains("more value"),
        "{}",
        found[0].message
    );
    // A NULL-padded field (a breach of the field as a whole, recorded first) with two dotted
    // dates: both per-value breaches are counted.
    let found = of(tags::STUDY_DATE, Vr::Da, b"1993.08.22\\1993.08.23\0");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].rule, Rule::LegacyForm);
    assert!(
        found[0].message.ends_with("; and 2 more values"),
        "{}",
        found[0].message
    );
    // Two values that breach it are two.
    let found = of(tags::PATIENT_NAME, Vr::Pn, b"a=b=c=d\\a^b^c^d^e^f");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0].message.ends_with("; and 1 more value"),
        "{}",
        found[0].message
    );
}

#[test]
fn what_is_checked_by_its_encoded_vr_and_what_is_not() {
    // Covers: REQ-VAL-0005
    // A VR other than the dictionary's (V0201): checked by the VR encoded.
    let found = of(tags::STUDY_DATE, Vr::Cs, b"19930822x");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0].message.contains("CS repertoire"),
        "{}",
        found[0].message
    );
    // A private data element with a VR.
    let private = Tag::new(0x0009, 0x1001);
    assert_eq!(rules(private, Vr::Da, b"2020"), [Rule::MalformedValue]);
    assert!(
        of(private, Vr::Da, b"2020")[0]
            .message
            .starts_with("(0009,1001): "),
        "named by its tag"
    );
    // UN, binary VRs and sequences have no character format.
    fine(tags::STUDY_DATE, Vr::Un, b"\xFF\xFF");
    fine(tags::ROWS, Vr::Us, b"\xFF\xFF");
    // A value left unread is not checked.
    let mut unread = Dataset::new();
    unread.insert(DataElement::new(
        tags::STUDY_DATE,
        Vr::Da,
        Value::Deferred(DeferredValue {
            range: ByteRange {
                offset: 0,
                length: 10,
            },
            byte_order: ByteOrder::LittleEndian,
        }),
    ));
    assert!(values(&unread).is_empty());
    // Empty values have nothing to check.
    fine(tags::STUDY_DATE, Vr::Da, b"");
    fine(tags::PATIENT_NAME, Vr::Pn, b"  ");
}

#[test]
fn a_private_creator_encoded_as_un_is_checked_as_lo() {
    // Covers: REQ-VAL-0005
    // PS3.5 §6.2.2: UN "shall not be used for Private Creator Data Elements (i.e., the VR is
    // equal to LO)", so its value has a known format.
    let creator = Tag::new(0x0009, 0x0010);
    let found = one(creator, Vr::Un, b"GEIIS\0");
    assert_eq!(found.rule, Rule::LegacyForm, "{found:#?}");
    assert_eq!(
        found.message,
        "Private Creator (0009,0010): the value field is padded with NULL (00H), as ACR-NEMA \
         did; PS3.5 §6.2 pads LO with SPACE (encoded as UN, checked as LO: PS3.5 §6.2.2 gives a \
         Private Creator the VR LO)"
    );
    assert_eq!(
        rules(Tag::new(0x7FD1, 0x00FF), Vr::Un, b"A\x01B "),
        [Rule::InvalidCharacter]
    );
    assert_eq!(rules(creator, Vr::Un, &[b'A'; 66]), [Rule::ValueTooLong]);
    fine(creator, Vr::Un, b"GEIIS ");
    // Nor is (gggg,0010-00FF) of a group PS3.5 §7.1 says is not private.
    for group in [0x0001, 0x0003, 0x0005, 0x0007, 0xFFFF] {
        fine(Tag::new(group, 0x0010), Vr::Un, b"GEIIS\0");
    }
    // Any other private element encoded as UN is not: its VR is unknown.
    fine(Tag::new(0x0009, 0x1010), Vr::Un, b"GEIIS\0");
    fine(Tag::new(0x0009, 0x0001), Vr::Un, b"\x01\0");
}

#[test]
fn the_json_report_carries_the_value_findings() {
    // Covers: REQ-VAL-0005, REQ-VAL-0007
    let report = validate(&dataset(&[(tags::STUDY_DATE, Vr::Da, b"1993.08.22")]));
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).expect("JSON");
    let finding = json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|finding| finding["rule"] == "V0304")
        .expect("V0304");
    assert_eq!(finding["severity"], "warning");
    assert_eq!(finding["path"], "(0008,0020)");
    assert_eq!(finding["clause"], "PS3.5 §6.2");
}

/// A valid DA, its calendar respected.
fn date() -> impl Strategy<Value = String> {
    (0_u16..=9999, 1_u8..=12, 1_u8..=28).prop_map(|(y, m, d)| format!("{y:04}{m:02}{d:02}"))
}

/// A valid TM at each precision.
fn time() -> impl Strategy<Value = String> {
    (0_u8..24, 0_u8..60, 0_u8..=60, 0_usize..=4, 1_usize..=6).prop_map(
        |(h, m, s, precision, digits)| match precision {
            0 => format!("{h:02}"),
            1 => format!("{h:02}{m:02}"),
            2 => format!("{h:02}{m:02}{s:02}"),
            _ => format!("{h:02}{m:02}{s:02}.{}", "7".repeat(digits)),
        },
    )
}

/// A valid DT, with or without an offset.
fn date_time() -> impl Strategy<Value = String> {
    (
        date(),
        time(),
        0_usize..=3,
        prop::option::of(-720_i32..=840),
    )
        .prop_map(|(date, time, precision, offset)| {
            let stamp = match precision {
                0 => date[..4].to_owned(),
                1 => date[..6].to_owned(),
                2 => date,
                _ => format!("{date}{time}"),
            };
            let suffix = offset.map_or_else(String::new, |minutes| {
                let sign = if minutes < 0 { '-' } else { '+' };
                format!("{sign}{:02}{:02}", minutes.abs() / 60, minutes.abs() % 60)
            });
            if suffix == "-0000" {
                stamp
            } else {
                format!("{stamp}{suffix}")
            }
        })
}

/// A valid DS: fixed or floating point, at most 16 bytes with its leading space.
fn decimal() -> impl Strategy<Value = String> {
    prop_oneof![
        "[+-]?[0-9]{1,6}(\\.[0-9]{0,5})?",
        "[+-]?\\.[0-9]{1,6}",
        "[+-]?[0-9]{1,4}(\\.[0-9]{0,3})?[eE][+-]?[0-9]{1,3}",
    ]
    .prop_map(|number| format!(" {number}"))
}

/// A valid UI of PS3.5 §9.1, at most 64 bytes.
fn uid() -> impl Strategy<Value = String> {
    prop::collection::vec(prop_oneof![Just("0".to_owned()), "[1-9][0-9]{0,8}"], 1..7)
        .prop_map(|components| components.join("."))
}

proptest! {
    #[test]
    fn valid_values_of_each_grammar_pass(
        da in date(),
        tm in time(),
        dt in date_time(),
        ds in decimal(),
        is in -2_147_483_648_i64..=2_147_483_647,
        ui in uid(),
        age in (0_u16..1000, prop::sample::select(vec!['D', 'W', 'M', 'Y'])),
    ) {
        // Covers: REQ-VAL-0005
        let is = is.to_string();
        let age = format!("{:03}{}", age.0, age.1);
        let set = dataset(&[
            (tags::STUDY_DATE, Vr::Da, da.as_bytes()),
            (tags::STUDY_TIME, Vr::Tm, tm.as_bytes()),
            (tags::ACQUISITION_DATE_TIME, Vr::Dt, dt.as_bytes()),
            (tags::SLICE_THICKNESS, Vr::Ds, ds.as_bytes()),
            (tags::INSTANCE_NUMBER, Vr::Is, is.as_bytes()),
            (tags::SOP_INSTANCE_UID, Vr::Ui, ui.as_bytes()),
            (tags::PATIENT_AGE, Vr::As, age.as_bytes()),
        ]);
        let found = values(&set);
        prop_assert!(found.is_empty(), "{:#?}", found);
    }

    #[test]
    fn a_value_with_a_foreign_character_fails(
        da in date(),
        tm in time(),
        dt in date_time(),
        ds in decimal(),
        ui in uid(),
        is in -2_147_483_648_i64..=2_147_483_647,
        age in (0_u16..1000, prop::sample::select(vec!['D', 'W', 'M', 'Y'])),
        at in any::<prop::sample::Index>(),
        foreign in prop::sample::select(vec![b'x', b'/', b':', b'_', b'\x7F', b'\xC3']),
    ) {
        // Covers: REQ-VAL-0005
        for (tag, vr, value) in [
            (tags::STUDY_DATE, Vr::Da, da),
            (tags::STUDY_TIME, Vr::Tm, tm),
            (tags::ACQUISITION_DATE_TIME, Vr::Dt, dt),
            (tags::SLICE_THICKNESS, Vr::Ds, ds),
            (tags::SOP_INSTANCE_UID, Vr::Ui, ui),
            (tags::INSTANCE_NUMBER, Vr::Is, is.to_string()),
            (tags::PATIENT_AGE, Vr::As, format!("{:03}{}", age.0, age.1)),
        ] {
            let mut bytes = value.into_bytes();
            let index = at.index(bytes.len());
            bytes[index] = foreign;
            let found = rules(tag, vr, &bytes);
            prop_assert!(
                found.contains(&Rule::InvalidCharacter),
                "{} {:?}: {:?}", vr, String::from_utf8_lossy(&bytes), found
            );
        }
    }

    #[test]
    fn a_value_out_of_its_grammar_fails(
        year in 0_u16..=9999,
        month in 13_u8..=99,
        hour in 24_u8..=99,
        offset in 841_i32..=5999,
        whole in "[1-9][0-9]{0,4}",
        big in 2_147_483_648_i64..=99_999_999_999,
        ui in uid(),
        age in 0_u16..1000,
    ) {
        // Covers: REQ-VAL-0005
        let offset = format!("+{:02}{:02}", offset / 60, offset % 60);
        let cases = [
            (tags::STUDY_DATE, Vr::Da, format!("{year:04}{month:02}01")),
            (tags::STUDY_TIME, Vr::Tm, format!("{hour:02}00")),
            (tags::ACQUISITION_DATE_TIME, Vr::Dt, format!("{year:04}{offset}")),
            (tags::SLICE_THICKNESS, Vr::Ds, format!("{whole}.1.2")),
            (tags::INSTANCE_NUMBER, Vr::Is, big.to_string()),
            (tags::SOP_INSTANCE_UID, Vr::Ui, format!("{ui}.01")),
            (tags::PATIENT_AGE, Vr::As, format!("{age:03}")),
        ];
        for (tag, vr, value) in cases {
            let found = rules(tag, vr, value.as_bytes());
            prop_assert!(found.contains(&Rule::MalformedValue), "{} {:?}: {:?}", vr, value, found);
        }
    }
}
