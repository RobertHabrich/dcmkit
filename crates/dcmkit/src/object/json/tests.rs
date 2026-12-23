use std::cell::RefCell;
use std::io;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use proptest::prelude::*;
use serde_json::{Value as JsonValue, json};

use super::{Base64, Json, JsonDecoder, JsonError, Reason, encapsulated_value_field};
use crate::encoding::ByteOrder;
use crate::object::{
    ByteRange, DataElement, Dataset, DeferredPixelData, DeferredValue, EncapsulatedPixelData,
    TextError, Value,
};

fn element(tag: Tag, vr: Vr, value: impl Into<Vec<u8>>) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.into())
}

fn dataset(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

/// The lenient encoding of `set`, parsed.
fn parsed(set: &Dataset<'_>) -> JsonValue {
    let text = Json::dataset(set).to_json().expect("lenient never fails");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// The lenient encoding of one element, parsed: its attribute object.
fn attribute(element: DataElement<'static>) -> JsonValue {
    let key = key(element.tag);
    let mut object = parsed(&dataset([element]));
    object[key.as_str()].take()
}

/// The lossless encoding of one element, parsed: its attribute object.
fn lossless_attribute(element: DataElement<'static>) -> JsonValue {
    let key = key(element.tag);
    let set = dataset([element]);
    let text = Json::dataset(&set)
        .lossless()
        .to_json()
        .expect("lenient never fails");
    let mut object: JsonValue =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    object[key.as_str()].take()
}

/// The strict encoding's error for one element.
fn strict_error(element: DataElement<'static>) -> (Tag, Vr, Reason) {
    value_error(Json::dataset(&dataset([element])).strict().to_json())
}

/// The strict and lossless encoding's error for one element.
fn strict_lossless_error(element: DataElement<'static>) -> (Tag, Vr, Reason) {
    value_error(
        Json::dataset(&dataset([element]))
            .strict()
            .lossless()
            .to_json(),
    )
}

/// The tag, VR and reason of a top-level [`JsonError::Value`].
fn value_error(result: Result<String, JsonError>) -> (Tag, Vr, Reason) {
    match result {
        Err(JsonError::Value {
            path,
            tag,
            vr,
            reason,
        }) => {
            assert!(path.is_empty(), "a top-level element");
            (tag, vr, reason)
        }
        other => panic!("expected a value error, got {other:?}"),
    }
}

fn key(tag: Tag) -> String {
    format!("{:04X}{:04X}", tag.group, tag.element)
}

/// Decodes padded base64 (RFC 4648 §4), as the test's reference.
fn base64_decode(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => u32::from(c - b'A'),
        b'a'..=b'z' => u32::from(c - b'a') + 26,
        b'0'..=b'9' => u32::from(c - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("not base64: {c}"),
    };
    assert_eq!(text.len() % 4, 0, "padded to whole quanta");
    let mut bytes = Vec::new();
    for quantum in text.as_bytes().chunks(4) {
        let pad = quantum.iter().rev().take_while(|&&c| c == b'=').count();
        let bits = quantum[..4 - pad]
            .iter()
            .enumerate()
            .fold(0, |bits, (i, &c)| bits | value(c) << (18 - 6 * i));
        bytes.extend_from_slice(&bits.to_be_bytes()[1..4 - pad]);
    }
    bytes
}

fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut encoder = Base64::default();
    encoder.feed(bytes, &mut text).expect("writes");
    encoder.finish(&mut text).expect("writes");
    text
}

#[test]
fn attribute_objects_are_keyed_by_tag_in_ascending_order_without_group_lengths() {
    // Covers: REQ-OBJ-0013
    // §F.2.2: eight uppercase hex digits, ascending, no Group Length; private elements kept.
    let item = dataset([
        element(Tag::new(0x0008, 0x0000), Vr::Ul, 4_u32.to_le_bytes()),
        element(tags::REFERENCED_SOP_INSTANCE_UID, Vr::Ui, *b"1.2\0"),
    ]);
    let set = dataset([
        element(Tag::new(0x0009, 0x1001), Vr::Sh, *b"SECRET"),
        element(Tag::new(0x0009, 0x0010), Vr::Lo, *b"ACME 1.0"),
        element(Tag::new(0x0009, 0x0000), Vr::Ul, 0_u32.to_le_bytes()),
        element(tags::PIXEL_DATA, Vr::Ob, *b"\x01\x02"),
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]),
        element(Tag::new(0x0010, 0x0000), Vr::Ul, 0_u32.to_le_bytes()),
        element(tags::PATIENT_ID, Vr::Lo, *b"ID42"),
    ]);
    let text = Json::dataset(&set).to_json().expect("encodes");
    assert_eq!(
        text,
        concat!(
            r#"{"00081140":{"vr":"SQ","Value":[{"00081155":{"vr":"UI","Value":["1.2"]}}]},"#,
            r#""00090010":{"vr":"LO","Value":["ACME 1.0"]},"#,
            r#""00091001":{"vr":"SH","Value":["SECRET"]},"#,
            r#""00100020":{"vr":"LO","Value":["ID42"]},"#,
            r#""7FE00010":{"vr":"OB","InlineBinary":"AQI="}}"#
        )
    );
    assert_eq!(
        Json::dataset(&Dataset::new()).to_json().expect("encodes"),
        "{}"
    );
}

#[test]
fn strings_are_split_into_values_with_padding_removed_and_empty_values_null() {
    // Covers: REQ-OBJ-0013
    assert_eq!(
        attribute(element(tags::IMAGE_TYPE, Vr::Cs, *b"ORIGINAL\\\\PRIMARY ")),
        json!({"vr": "CS", "Value": ["ORIGINAL", null, "PRIMARY"]})
    );
    assert_eq!(
        attribute(element(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3\0")),
        json!({"vr": "UI", "Value": ["1.2.3"]})
    );
    // LT, ST, UR and UT are single-valued: the backslash is data (PS3.5 §6.4).
    assert_eq!(
        attribute(element(tags::IMAGE_COMMENTS, Vr::Lt, *b"C:\\dir ")),
        json!({"vr": "LT", "Value": ["C:\\dir"]})
    );
    assert_eq!(
        attribute(element(tags::RETRIEVE_URL, Vr::Ur, *b"https://x/y ")),
        json!({"vr": "UR", "Value": ["https://x/y"]})
    );
    // Leading spaces of text are kept: significant in LT, ST and UT.
    assert_eq!(
        attribute(element(tags::TEXT_VALUE, Vr::Ut, *b"  indented")),
        json!({"vr": "UT", "Value": ["  indented"]})
    );
    for (vr, value) in [
        (Vr::Ae, "STORESCP"),
        (Vr::As, "042Y"),
        (Vr::Da, "20240229"),
        (Vr::Dt, "20240229120000.5+0100"),
        (Vr::Tm, "120000.5"),
        (Vr::Sh, "ABC"),
        (Vr::St, "short text"),
        (Vr::Uc, "unlimited"),
    ] {
        assert_eq!(
            attribute(element(Tag::new(0x0011, 0x1010), vr, value)),
            json!({"vr": vr.code(), "Value": [value]}),
            "{vr:?}"
        );
    }
}

#[test]
fn an_empty_element_has_no_value() {
    // Covers: REQ-OBJ-0013
    // §F.2.5: present but empty, it has no "Value", "BulkDataURI" or "InlineBinary".
    for vr in [Vr::Pn, Vr::Ds, Vr::Us, Vr::Ob, Vr::At, Vr::Fd, Vr::Un] {
        assert_eq!(
            attribute(element(tags::PATIENT_NAME, vr, [])),
            json!({"vr": vr.code()}),
            "{vr:?}"
        );
    }
    // A field of padding or delimiters alone is an empty value (PS3.5 §6.4).
    assert_eq!(
        attribute(element(tags::IMAGE_TYPE, Vr::Cs, *b"\\ ")),
        json!({"vr": "CS"})
    );
    assert_eq!(
        attribute(DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![]
        )),
        json!({"vr": "SQ"})
    );
    // A bulk-data callback is not asked about an empty element.
    let set = dataset([element(tags::PIXEL_DATA, Vr::Ow, [])]);
    let text = Json::dataset(&set)
        .bulk_data(&|_, _| Some("never".to_owned()))
        .to_json()
        .expect("encodes");
    assert_eq!(text, r#"{"7FE00010":{"vr":"OW"}}"#);
}

#[test]
fn sequences_nest_their_items_with_empty_items_as_empty_objects() {
    // Covers: REQ-OBJ-0013
    let inner = dataset([element(tags::CODE_VALUE, Vr::Sh, *b"T-A0100")]);
    let outer = dataset([DataElement::sequence(
        tags::CONCEPT_CODE_SEQUENCE,
        vec![inner],
    )]);
    let set = dataset([DataElement::sequence(
        tags::CONTENT_SEQUENCE,
        vec![Dataset::new(), outer, Dataset::new()],
    )]);
    assert_eq!(
        parsed(&set),
        json!({"0040A730": {"vr": "SQ", "Value": [
            {},
            {"0040A168": {"vr": "SQ", "Value": [
                {"00080100": {"vr": "SH", "Value": ["T-A0100"]}}
            ]}},
            {}
        ]}})
    );

    // UN of undefined length is read as the sequence it is (PS3.5 §6.2.2), and encoded as one,
    // strictly too.
    let un = DataElement::new(
        Tag::new(0x0011, 0x1001),
        Vr::Un,
        Value::Sequence(vec![Dataset::new()]),
    );
    assert_eq!(attribute(un.clone()), json!({"vr": "SQ", "Value": [{}]}));
    assert!(Json::dataset(&dataset([un])).strict().to_json().is_ok());
}

#[test]
fn person_names_are_objects_of_their_non_empty_component_groups() {
    // Covers: REQ-OBJ-0013
    let utf8 = || element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"ISO_IR 192");
    let name = |value: &str| {
        let set = dataset([utf8(), element(tags::PATIENT_NAME, Vr::Pn, value)]);
        parsed(&set)["00100010"].take()
    };
    assert_eq!(
        name("Yamada^Tarou=山田^太郎=やまだ^たろう"),
        json!({"vr": "PN", "Value": [{
            "Alphabetic": "Yamada^Tarou",
            "Ideographic": "山田^太郎",
            "Phonetic": "やまだ^たろう"
        }]})
    );
    // Each group as written (§F.4: "^Bob^^Dr."); empty groups left out.
    assert_eq!(
        name("^Bob^^Dr.\\=王^小東\\\\=="),
        json!({"vr": "PN", "Value": [
            {"Alphabetic": "^Bob^^Dr."},
            {"Ideographic": "王^小東"},
            null,
            null
        ]})
    );

    // Without the leading and trailing spaces of each component, insignificant there (PS3.5
    // Table 6.2-1, PN) as at the end of the value; the spaces inside a component as written,
    // and the delimiters too.
    for (field, expected) in [
        ("A =", json!([{"Alphabetic": "A"}])),
        ("A= =", json!([{"Alphabetic": "A"}])),
        ("A =B ", json!([{"Alphabetic": "A", "Ideographic": "B"}])),
        (
            "A ^B =C",
            json!([{"Alphabetic": "A^B", "Ideographic": "C"}]),
        ),
        (" A = B", json!([{"Alphabetic": "A", "Ideographic": "B"}])),
        (
            " DOE ^ JOHN = YAMADA ^TARO",
            json!([{"Alphabetic": "DOE^JOHN", "Ideographic": "YAMADA^TARO"}]),
        ),
        (
            "DE LA CRUZ ^ MARIA  JOSE",
            json!([{"Alphabetic": "DE LA CRUZ^MARIA  JOSE"}]),
        ),
        ("A ^ ", json!([{"Alphabetic": "A^"}])),
        (" ^ A", json!([{"Alphabetic": "^A"}])),
        ("A ^ ^ B ^", json!([{"Alphabetic": "A^^B^"}])),
        ("  =  =C", json!([{"Phonetic": "C"}])),
        (" = \\DOE", json!([null, {"Alphabetic": "DOE"}])),
        ("DOE\\ =", json!([{"Alphabetic": "DOE"}, null])),
        (" ^ = ^ \\ X", json!([null, {"Alphabetic": "X"}])),
    ] {
        let pn = element(tags::PATIENT_NAME, Vr::Pn, field);
        assert_eq!(
            attribute(pn.clone()),
            json!({"vr": "PN", "Value": expected}),
            "{field:?}"
        );
        // Strictly the same: the spaces are conformant.
        let strict = Json::dataset(&dataset([pn.clone()])).strict().to_json();
        assert_eq!(
            strict.ok(),
            Json::dataset(&dataset([pn])).to_json().ok(),
            "{field:?}"
        );
    }

    // More than three groups: the third carries the rest; strictly, an error.
    let four = element(tags::PATIENT_NAME, Vr::Pn, *b"A=B=C=D");
    assert_eq!(
        attribute(four.clone()),
        json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "C=D"}]})
    );
    assert_eq!(
        strict_error(four),
        (
            tags::PATIENT_NAME,
            Vr::Pn,
            Reason::TooManyGroups { index: 0 }
        )
    );
    // Beyond the second `=`, `=` is text of a phonetic component: the spaces beside it are
    // inside that component, and stay; those around the `^` go.
    assert_eq!(
        attribute(element(tags::PATIENT_NAME, Vr::Pn, *b"A=B= C = D ^ E ")),
        json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "C = D^E"}]})
    );
}

#[test]
fn a_person_name_field_of_only_empty_names_has_no_value() {
    // Covers: REQ-OBJ-0013
    // All groups empty is the empty name: trailing null component groups and their delimiters
    // may be omitted (PS3.5 §6.2). A field of only such names holds no value, so it has no
    // "Value" (§F.2.5), as the empty field has; `[null]` would say one empty value.
    // Groups of spaces only are empty too: trailing spaces in a component are insignificant
    // (PS3.5 Table 6.2-1, PN).
    for field in [
        "=", "= ", "==", "=\\=", "==\\= ", "\\=", "=\\", " = ", " =\\= ", "  ==  ",
    ] {
        assert_eq!(
            attribute(element(tags::PATIENT_NAME, Vr::Pn, field)),
            json!({"vr": "PN"}),
            "{field:?}"
        );
    }
    // Beside a name, an empty one is still `null`.
    assert_eq!(
        attribute(element(tags::PATIENT_NAME, Vr::Pn, *b"=\\DOE ")),
        json!({"vr": "PN", "Value": [null, {"Alphabetic": "DOE"}]})
    );
    assert_eq!(
        attribute(element(tags::PATIENT_NAME, Vr::Pn, *b"DOE\\==")),
        json!({"vr": "PN", "Value": [{"Alphabetic": "DOE"}, null]})
    );
    // A third group holding `=` is a group, not an empty name.
    assert_eq!(
        attribute(element(tags::PATIENT_NAME, Vr::Pn, *b"===")),
        json!({"vr": "PN", "Value": [{"Phonetic": "="}]})
    );
    // Strictly, a value that cannot be decoded still fails, at its index.
    assert_eq!(
        strict_error(element(tags::PATIENT_NAME, Vr::Pn, *b"=\\\xFF")),
        (
            tags::PATIENT_NAME,
            Vr::Pn,
            Reason::InvalidText {
                index: 1,
                offset: 0
            }
        )
    );
}

#[test]
fn a_person_name_group_of_component_delimiters_only_is_empty() {
    // Covers: REQ-OBJ-0013
    // "The presence of component ("^") or component group ("=") delimiters alone is not
    // sufficient to satisfy non-empty requirements" (PS3.5 §7.4.1): such a group has no name
    // component, and the model encodes "the non-empty name components" (§F.2.2). It is left
    // out like an empty group, by default and strictly.
    let tag = tags::PATIENT_NAME;
    let cases = [
        ("^=B", json!({"vr": "PN", "Value": [{"Ideographic": "B"}]})),
        ("^^=B", json!({"vr": "PN", "Value": [{"Ideographic": "B"}]})),
        ("A=^", json!({"vr": "PN", "Value": [{"Alphabetic": "A"}]})),
        (
            "A=^ ^=C",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Phonetic": "C"}]}),
        ),
        (
            "A=B=^",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Ideographic": "B"}]}),
        ),
        // A value of such groups only is the empty value (PS3.5 §6.2), so a field of those only
        // has no `Value` (§F.2.5), and beside a name it is `null`.
        ("^", json!({"vr": "PN"})),
        ("^^^^", json!({"vr": "PN"})),
        ("^=", json!({"vr": "PN"})),
        ("=^", json!({"vr": "PN"})),
        ("^=^", json!({"vr": "PN"})),
        ("^=^=^", json!({"vr": "PN"})),
        ("^ ", json!({"vr": "PN"})),
        (" ^ ^", json!({"vr": "PN"})),
        ("^\\^", json!({"vr": "PN"})),
        ("^\\=", json!({"vr": "PN"})),
        (
            "^\\DOE",
            json!({"vr": "PN", "Value": [null, {"Alphabetic": "DOE"}]}),
        ),
        (
            "DOE\\^=^",
            json!({"vr": "PN", "Value": [{"Alphabetic": "DOE"}, null]}),
        ),
        // A group with text keeps its delimiters as written: no trailing component is dropped.
        ("A^", json!({"vr": "PN", "Value": [{"Alphabetic": "A^"}]})),
        ("^A", json!({"vr": "PN", "Value": [{"Alphabetic": "^A"}]})),
        (
            "DOE^JOHN^^^",
            json!({"vr": "PN", "Value": [{"Alphabetic": "DOE^JOHN^^^"}]}),
        ),
        (
            "^=^B",
            json!({"vr": "PN", "Value": [{"Ideographic": "^B"}]}),
        ),
    ];
    for (field, expected) in cases {
        let pn = element(tag, Vr::Pn, field);
        assert_eq!(attribute(pn.clone()), expected, "{field:?}");
        // Strictly the same: delimiters alone are conformant.
        let strict = Json::dataset(&dataset([pn.clone()])).strict().to_json();
        assert_eq!(
            strict.ok(),
            Json::dataset(&dataset([pn])).to_json().ok(),
            "{field:?}"
        );
    }
    // Beyond the second `=`, `=` is text of the phonetic group, so not delimiters alone; and
    // strictly, more than three groups still fail, whatever the others hold.
    for (field, phonetic) in [
        (
            "A=B=^=",
            json!({"Alphabetic": "A", "Ideographic": "B", "Phonetic": "^="}),
        ),
        ("^=^=^=", json!({"Phonetic": "^="})),
    ] {
        assert_eq!(
            attribute(element(tag, Vr::Pn, field)),
            json!({"vr": "PN", "Value": [phonetic]}),
            "{field:?}"
        );
        assert_eq!(
            strict_error(element(tag, Vr::Pn, field)),
            (tag, Vr::Pn, Reason::TooManyGroups { index: 0 }),
            "{field:?}"
        );
    }
    // The decoder takes a group as written: what another encoder writes for `^` comes back as
    // `^`, and encodes as the empty value.
    let back = JsonDecoder::new()
        .dataset(r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"^"}]}}"#)
        .expect("decodes");
    let name = back.get(tag).expect("the name");
    assert_eq!(
        name.value_bytes().map(<[u8]>::trim_ascii_end),
        Some(&b"^"[..])
    );
    assert_eq!(
        Json::dataset(&back).to_json().expect("lenient"),
        r#"{"00100010":{"vr":"PN"}}"#
    );
}

#[test]
fn a_string_field_without_values_has_no_value_in_every_string_vr() {
    // Covers: REQ-OBJ-0013
    // Padding and backslashes alone are an empty value (PS3.5 §6.4): no "Value" (§F.2.5).
    // For the single-valued LT, ST, UR and UT the backslash is text.
    let single = [Vr::Lt, Vr::St, Vr::Ur, Vr::Ut];
    for (vr, sample, sample_json) in string_vr_samples() {
        let padding = if vr == Vr::Ui { "\0" } else { " " };
        // UI pads the field's end only (PS3.5 §6.2): a NULL before a backslash is a value.
        let inner = if vr == Vr::Ui { "" } else { padding };
        let encoded = |field: &str| attribute(element(Tag::new(0x0011, 0x1010), vr, field));
        for field in [
            padding.to_owned(),
            "\\".to_owned(),
            format!("\\{padding}"),
            format!("{inner}\\{padding}"),
        ] {
            let expected = if single.contains(&vr) && field.contains('\\') {
                json!({"vr": vr.code(), "Value": [field.trim_end_matches(padding)]})
            } else {
                json!({"vr": vr.code()})
            };
            assert_eq!(encoded(&field), expected, "{vr:?} {field:?}");
        }
        let field = format!("{sample}\\{padding}");
        let expected = if single.contains(&vr) {
            json!({"vr": vr.code(), "Value": [format!("{sample}\\")]})
        } else {
            json!({"vr": vr.code(), "Value": [sample_json, null]})
        };
        assert_eq!(encoded(&field), expected, "{vr:?} {field:?}");
    }
}

/// Every character-string VR with a valid value and the JSON value it encodes to.
pub(super) fn string_vr_samples() -> Vec<(Vr, &'static str, JsonValue)> {
    vec![
        (Vr::Ae, "STORESCP", json!("STORESCP")),
        (Vr::As, "042Y", json!("042Y")),
        (Vr::Cs, "ORIGINAL", json!("ORIGINAL")),
        (Vr::Da, "20240101", json!("20240101")),
        (Vr::Dt, "20240101120000", json!("20240101120000")),
        (Vr::Lo, "long", json!("long")),
        (Vr::Lt, "long text", json!("long text")),
        (Vr::Sh, "short", json!("short")),
        (Vr::St, "short text", json!("short text")),
        (Vr::Tm, "120000", json!("120000")),
        (Vr::Uc, "unlimited", json!("unlimited")),
        (Vr::Ui, "1.2", json!("1.2")),
        (Vr::Ur, "https://x/y", json!("https://x/y")),
        (Vr::Ut, "unlimited text", json!("unlimited text")),
        (Vr::Ds, "1", json!(1)),
        (Vr::Is, "1", json!(1)),
        (Vr::Pn, "DOE", json!({"Alphabetic": "DOE"})),
    ]
}

#[test]
fn decimal_and_integer_strings_are_numbers_with_their_digits() {
    // Covers: REQ-OBJ-0013
    // Table F.2.3-1: DS and IS are numbers; written from the text, so no digit is lost, and
    // as valid JSON (RFC 8259 §6) where DS allows more spellings.
    let set = dataset([
        element(
            tags::PIXEL_SPACING,
            Vr::Ds,
            *b" +1.50E+02\\.5\\007\\-0.0\\1.\\-.25e-3\\0.1000000000001",
        ),
        element(tags::INSTANCE_NUMBER, Vr::Is, *b"+0042\\-7\\\\0 "),
    ]);
    let text = Json::dataset(&set).strict().to_json().expect("conformant");
    assert_eq!(
        text,
        concat!(
            r#"{"00200013":{"vr":"IS","Value":[42,-7,null,0]},"#,
            r#""00280030":{"vr":"DS","Value":[1.50E+02,0.5,7,-0.0,1,-0.25e-3,0.1000000000001]}}"#
        )
    );
    let parsed: JsonValue = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(parsed["00280030"]["Value"][0], json!(150.0));
}

#[test]
fn a_ds_or_is_that_is_no_number_is_a_string_or_strictly_an_error() {
    // Covers: REQ-OBJ-0013
    // §F.2.3: a string preserves the original where a number cannot.
    assert_eq!(
        attribute(element(
            tags::SLICE_THICKNESS,
            Vr::Ds,
            *b"1.5\\ n/a \\1e999"
        )),
        json!({"vr": "DS", "Value": [1.5, "n/a", "1e999"]})
    );
    assert_eq!(
        strict_error(element(tags::SLICE_THICKNESS, Vr::Ds, *b"1.5\\n/a")),
        (
            tags::SLICE_THICKNESS,
            Vr::Ds,
            Reason::NotANumber {
                index: 1,
                source: TextError::InvalidCharacter { offset: 0 }
            }
        )
    );
    assert_eq!(
        attribute(element(tags::INSTANCE_NUMBER, Vr::Is, *b"2147483648\\1.0")),
        json!({"vr": "IS", "Value": ["2147483648", "1.0"]})
    );
    assert!(matches!(
        strict_error(element(tags::INSTANCE_NUMBER, Vr::Is, *b"2147483648")),
        (_, Vr::Is, Reason::NotANumber { index: 0, .. })
    ));
}

#[test]
fn binary_numbers_are_json_numbers() {
    // Covers: REQ-OBJ-0013
    let bytes = |values: &[&[u8]]| values.concat();
    let cases: [(Vr, Vec<u8>, JsonValue); 8] = [
        (
            Vr::Us,
            bytes(&[&512_u16.to_le_bytes(), &u16::MAX.to_le_bytes()]),
            json!([512, 65535]),
        ),
        (Vr::Ss, (-2_i16).to_le_bytes().to_vec(), json!([-2])),
        (
            Vr::Ul,
            u32::MAX.to_le_bytes().to_vec(),
            json!([4_294_967_295_u32]),
        ),
        (Vr::Sl, i32::MIN.to_le_bytes().to_vec(), json!([i32::MIN])),
        // §F.2.3: "Number or String"; strings, so that no digit is lost beyond 2^53.
        (
            Vr::Uv,
            u64::MAX.to_le_bytes().to_vec(),
            json!(["18446744073709551615"]),
        ),
        (
            Vr::Sv,
            i64::MIN.to_le_bytes().to_vec(),
            json!(["-9223372036854775808"]),
        ),
        (
            Vr::Fl,
            bytes(&[&0.1_f32.to_le_bytes(), &(-2.5_f32).to_le_bytes()]),
            json!([0.1, -2.5]),
        ),
        (
            Vr::Fd,
            bytes(&[&1e300_f64.to_le_bytes(), &5e-324_f64.to_le_bytes()]),
            json!([1e300, 5e-324]),
        ),
    ];
    for (vr, value, expected) in cases {
        let set = dataset([element(
            tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
            vr,
            value,
        )]);
        let text = Json::dataset(&set).strict().to_json().expect("conformant");
        let parsed: JsonValue = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(parsed["00281101"]["Value"], expected, "{vr:?}: {text}");
    }
    // A float is written at its own precision, in the shortest form that reads back.
    let set = dataset([element(
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
        Vr::Fl,
        0.1_f32.to_le_bytes(),
    )]);
    assert_eq!(
        Json::dataset(&set).to_json().expect("encodes"),
        r#"{"00281101":{"vr":"FL","Value":[0.1]}}"#
    );
    let set = dataset([element(
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
        Vr::Fd,
        1e300_f64.to_le_bytes(),
    )]);
    assert_eq!(
        Json::dataset(&set).to_json().expect("encodes"),
        r#"{"00281101":{"vr":"FD","Value":[1e300]}}"#
    );
}

#[test]
fn nan_and_infinities_are_strings_or_strictly_an_error() {
    // Covers: REQ-OBJ-0013
    let floats = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<u8>>();
    assert_eq!(
        attribute(element(
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Fd,
            floats.clone()
        )),
        json!({"vr": "FD", "Value": ["NaN", "Infinity", "-Infinity", 1]})
    );
    assert_eq!(
        strict_error(element(
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Fd,
            floats
        )),
        (
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Fd,
            Reason::NotFinite { index: 0 }
        )
    );
    let single = [1.0_f32, f32::NEG_INFINITY]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<u8>>();
    assert_eq!(
        attribute(element(
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Fl,
            single.clone()
        )),
        json!({"vr": "FL", "Value": [1, "-Infinity"]})
    );
    assert!(matches!(
        strict_error(element(
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Fl,
            single
        )),
        (_, Vr::Fl, Reason::NotFinite { index: 1 })
    ));
}

#[test]
fn attribute_tags_are_eight_uppercase_hex_digits() {
    // Covers: REQ-OBJ-0013
    // §F.2.3: AT as the tag's eight uppercase hex digits, group then element.
    let value = [0x7FE0_u16, 0x0010, 0x0009, 0x10AB]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<u8>>();
    assert_eq!(
        attribute(element(tags::FRAME_INCREMENT_POINTER, Vr::At, value)),
        json!({"vr": "AT", "Value": ["7FE00010", "000910AB"]})
    );
}

#[test]
fn a_binary_value_of_partial_length_is_inline_binary_or_strictly_fails() {
    // Covers: REQ-OBJ-0013
    // No `Value` holds the partial value: by default UN with the whole value field as
    // InlineBinary (§F.2.2, §F.2.7), lossless under its own VR, strictly an error.
    let cases = [
        (Vr::Us, vec![1, 0, 2], 2),
        (Vr::Ss, vec![1], 2),
        (Vr::Ul, vec![1, 0], 4),
        (Vr::Sl, vec![1, 0, 0, 0, 2, 0], 4),
        (Vr::Fl, vec![0, 0, 0x80, 0x3F, 9], 4),
        (Vr::Fd, [&1.0_f64.to_le_bytes()[..], &[0]].concat(), 8),
        (Vr::Sv, vec![1; 7], 8),
        (Vr::Uv, vec![1; 9], 8),
        (Vr::At, vec![0x10, 0, 0x10, 0, 0x20, 0], 4),
    ];
    let tag = tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR;
    for (vr, value, size) in cases {
        let length = value.len();
        let encoded = base64(&value);
        assert_eq!(
            attribute(element(tag, vr, value.clone())),
            json!({"vr": "UN", "InlineBinary": encoded}),
            "{vr:?}"
        );
        assert_eq!(
            lossless_attribute(element(tag, vr, value.clone())),
            json!({"vr": vr.code(), "InlineBinary": encoded}),
            "{vr:?}"
        );
        let expected = (tag, vr, Reason::LengthNotMultiple { length, size });
        assert_eq!(strict_error(element(tag, vr, value.clone())), expected);
        assert_eq!(strict_lossless_error(element(tag, vr, value)), expected);
    }
}

#[test]
fn binary_vrs_are_inline_base64_of_their_value_field() {
    // Covers: REQ-OBJ-0013
    // §F.2.7: InlineBinary for OB, OD, OF, OL, OV, OW and UN; odd lengths need no padding (§F.2).
    for vr in [Vr::Ob, Vr::Od, Vr::Of, Vr::Ol, Vr::Ov, Vr::Ow, Vr::Un] {
        assert_eq!(
            attribute(element(
                Tag::new(0x0011, 0x1010),
                vr,
                *b"\xCF\x4C\x7D\x73\xCB\xFB"
            )),
            json!({"vr": vr.code(), "InlineBinary": "z0x9c8v7"}),
            "{vr:?}"
        );
    }
    assert_eq!(
        attribute(element(Tag::new(0x0011, 0x1010), Vr::Ob, *b"abc\xFF\x00")),
        json!({"vr": "OB", "InlineBinary": "YWJj/wA="})
    );
}

#[test]
fn base64_matches_the_rfc_4648_test_vectors() {
    // Covers: REQ-OBJ-0013
    // RFC 4648 §10.
    for (bytes, text) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        assert_eq!(base64(bytes.as_bytes()), text);
    }
}

#[test]
fn encapsulated_pixel_data_is_its_value_field_as_encoded() {
    // Covers: REQ-OBJ-0013
    // §F.2.2 "Value Field": the offset table item, the fragment items and the sequence delimiter
    // (PS3.5 Annex A.4, Table A.4-1).
    let data = EncapsulatedPixelData::new(vec![0], vec![vec![1, 2, 3, 4], vec![5, 6]]);
    let attribute = attribute(DataElement::encapsulated_pixel_data(data.clone()));
    assert_eq!(attribute["vr"], "OB");
    let field = base64_decode(attribute["InlineBinary"].as_str().expect("a string"));
    let expected = [
        &[0xFE, 0xFF, 0x00, 0xE0, 4, 0, 0, 0][..],
        &[0, 0, 0, 0],
        &[0xFE, 0xFF, 0x00, 0xE0, 4, 0, 0, 0],
        &[1, 2, 3, 4],
        &[0xFE, 0xFF, 0x00, 0xE0, 2, 0, 0, 0],
        &[5, 6],
        &[0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0],
    ]
    .concat();
    assert_eq!(field, expected);

    let mut text = String::new();
    encapsulated_value_field(&EncapsulatedPixelData::default(), &mut text).expect("writes");
    assert_eq!(
        base64_decode(&text),
        [
            0xFE, 0xFF, 0x00, 0xE0, 0, 0, 0, 0, 0xFE, 0xFF, 0xDD, 0xE0, 0, 0, 0, 0
        ]
    );
}

#[test]
fn text_is_decoded_under_the_specific_character_set_inherited_or_overridden_by_items() {
    // Covers: REQ-OBJ-0013
    let latin1_item = dataset([element(tags::PATIENT_NAME, Vr::Pn, *b"M\xFCller")]);
    let cyrillic_item = dataset([
        element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"ISO_IR 144"),
        element(tags::PATIENT_NAME, Vr::Pn, *b"\xBB\xEE\xDA\xD0"),
    ]);
    let set = dataset([
        element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"ISO_IR 100"),
        element(
            tags::INSTITUTION_NAME,
            Vr::Lo,
            *b"Klinik K\xF6ln\\Z\xFCrich",
        ),
        DataElement::sequence(
            tags::OTHER_PATIENT_I_DS_SEQUENCE,
            vec![latin1_item, cyrillic_item],
        ),
    ]);
    let text = Json::dataset(&set).strict().to_json().expect("decodable");
    let parsed: JsonValue = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(
        parsed["00080005"]["Value"],
        json!(["ISO_IR 100"]),
        "kept as it was"
    );
    assert_eq!(
        parsed["00080080"]["Value"],
        json!(["Klinik Köln", "Zürich"])
    );
    let items = &parsed["00101002"]["Value"];
    assert_eq!(
        items[0]["00100010"]["Value"],
        json!([{"Alphabetic": "Müller"}])
    );
    assert_eq!(
        items[1]["00100010"]["Value"],
        json!([{"Alphabetic": "Люка"}])
    );
}

/// The charset, tag, VR, value and strict reason of an undecodable text case.
type UndecodableCase = (&'static [u8], Tag, Vr, &'static [u8], Reason);

/// One case of `undecodable_text_is_inline_binary_or_strictly_an_error`: `value` of `vr` under
/// the Specific Character Set `charset` (none if empty), which strict mode refuses for `reason`.
fn undecodable_case(charset: &[u8], tag: Tag, vr: Vr, value: &[u8], reason: Reason) {
    let with = |elements: Vec<DataElement<'static>>| {
        let mut set = dataset(elements);
        if !charset.is_empty() {
            set.insert(element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, charset));
        }
        set
    };
    let set = with(vec![element(tag, vr, value)]);
    let key = key(tag);
    let encoded = base64(value);
    assert_eq!(
        parsed(&set)[key.as_str()],
        json!({"vr": "UN", "InlineBinary": encoded}),
        "{vr:?} {value:?}"
    );
    let lossless = Json::dataset(&set).lossless().to_json().expect("lenient");
    let object: JsonValue = serde_json::from_str(&lossless).expect("JSON");
    assert_eq!(
        object[key.as_str()],
        json!({"vr": vr.code(), "InlineBinary": encoded}),
        "{vr:?} {value:?}"
    );
    for json in [
        Json::dataset(&set).strict(),
        Json::dataset(&set).strict().lossless(),
    ] {
        match json.to_json() {
            Err(JsonError::Value {
                tag: at,
                vr: of,
                reason: why,
                ..
            }) => assert_eq!((at, of, why), (tag, vr, reason)),
            other => panic!("{vr:?} {value:?}: expected a value error, got {other:?}"),
        }
    }

    // Inside a sequence item, which inherits the character set.
    let item = dataset([element(tag, vr, value)]);
    let nested = with(vec![DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![Dataset::new(), item],
    )]);
    assert_eq!(
        parsed(&nested)["00081140"]["Value"][1][key.as_str()],
        json!({"vr": "UN", "InlineBinary": encoded}),
        "{vr:?} {value:?}"
    );
    let lossless = Json::dataset(&nested)
        .lossless()
        .to_json()
        .expect("lenient");
    let object: JsonValue = serde_json::from_str(&lossless).expect("JSON");
    assert_eq!(
        object["00081140"]["Value"][1][key.as_str()],
        json!({"vr": vr.code(), "InlineBinary": encoded}),
        "{vr:?} {value:?}"
    );
    match Json::dataset(&nested).strict().lossless().to_json() {
        Err(JsonError::Value {
            path, reason: why, ..
        }) => {
            assert_eq!(path, [(tags::REFERENCED_IMAGE_SEQUENCE, 1)]);
            assert_eq!(why, reason);
        }
        other => panic!("{vr:?} {value:?}: expected a value error, got {other:?}"),
    }
}

#[test]
fn undecodable_text_is_inline_binary_or_strictly_an_error() {
    // Covers: REQ-OBJ-0013
    // Text outside its repertoire (§F.2.3) is no JSON string: by default the element is UN with
    // its whole value field, padding included, as InlineBinary (§F.2.2, §F.2.7); lossless under
    // its own VR; strictly an error, lossless or not.
    let cases: [UndecodableCase; 5] = [
        // A CS is never charset-decoded (PS3.5 §6.1.2.3): 0xFC is not in its repertoire.
        (
            b"ISO_IR 100",
            tags::BODY_PART_EXAMINED,
            Vr::Cs,
            b"HEAD\\F\xFCSS",
            Reason::InvalidText {
                index: 1,
                offset: 1,
            },
        ),
        // Malformed UTF-8 under ISO_IR 192.
        (
            b"ISO_IR 192",
            tags::PATIENT_ID,
            Vr::Lo,
            b"A\xC3 ",
            Reason::InvalidText {
                index: 0,
                offset: 1,
            },
        ),
        // Not in the default repertoire.
        (
            b"",
            tags::IMAGE_COMMENTS,
            Vr::Lt,
            b"caf\xE9",
            Reason::InvalidText {
                index: 0,
                offset: 3,
            },
        ),
        // A character set this library cannot decode: escape sequences under values not all
        // ISO 2022 terms, and bytes beyond ASCII under a term the standard does not define.
        (
            b"ISO 2022 IR 6\\GB18030",
            tags::PATIENT_NAME,
            Vr::Pn,
            b"Yamada=\x1B$B;3ED\x1B(B",
            Reason::UnsupportedCharacterSet { index: 0 },
        ),
        (
            b"ISO_IR 999",
            tags::INSTITUTION_NAME,
            Vr::Lo,
            b"ACME\\K\xF6ln ",
            Reason::UnsupportedCharacterSet { index: 1 },
        ),
    ];
    for (charset, tag, vr, value, reason) in cases {
        undecodable_case(charset, tag, vr, value, reason);
    }

    // ASCII is still ASCII under a character set this library cannot decode.
    let set = dataset([
        element(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            *b"ISO 2022 IR 6\\GB18030",
        ),
        element(tags::PATIENT_ID, Vr::Lo, *b"ID42"),
    ]);
    assert_eq!(parsed(&set)["00100020"]["Value"], json!(["ID42"]));
    assert!(Json::dataset(&set).strict().to_json().is_ok());
}

/// Checks that the PN field `field` of Patient's Name (0010,0010) is `default` by default, and
/// written whole as `InlineBinary` under PN with [`Json::lossless`], strictly too, coming back
/// byte for byte.
fn lossless_keeps_name(field: &[u8], default: &JsonValue) {
    let tag = tags::PATIENT_NAME;
    assert_eq!(
        &attribute(element(tag, Vr::Pn, field)),
        default,
        "{field:?}"
    );
    assert_eq!(
        lossless_attribute(element(tag, Vr::Pn, field)),
        json!({"vr": "PN", "InlineBinary": base64(field)}),
        "{field:?}"
    );
    // Strictly too: a trailing empty group, or spaces, are conformant.
    let text = Json::dataset(&dataset([element(tag, Vr::Pn, field)]))
        .strict()
        .lossless()
        .to_json()
        .expect("conformant");
    assert!(text.contains("\"InlineBinary\""), "{text}");
    // And back byte for byte.
    let back = JsonDecoder::new().dataset(&text).expect("decodes");
    assert_eq!(
        back.get(tag).and_then(DataElement::value_bytes),
        Some(field),
        "{text}"
    );
}

#[test]
fn lossless_keeps_the_spaces_around_person_name_components() {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    // The `Value` form drops the leading and trailing spaces of every component, insignificant
    // (PS3.5 Table 6.2-1, PN): lossless writes such a field as InlineBinary under PN, but for
    // the spaces at the end of a value, which are padding.
    for (field, default) in [
        (
            &b" DOE ^ JOHN = YAMADA ^TARO"[..],
            json!({"vr": "PN", "Value": [{"Alphabetic": "DOE^JOHN", "Ideographic": "YAMADA^TARO"}]}),
        ),
        (
            b"A ^B= C",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A^B", "Ideographic": "C"}]}),
        ),
        (b" A", json!({"vr": "PN", "Value": [{"Alphabetic": "A"}]})),
        (
            b"A^ B",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A^B"}]}),
        ),
        (
            b"DOE\\X ^Y",
            json!({"vr": "PN", "Value": [{"Alphabetic": "DOE"}, {"Alphabetic": "X^Y"}]}),
        ),
        (
            b"A=B= C",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "C"}]}),
        ),
    ] {
        lossless_keeps_name(field, &default);
    }
    // The padding at the end of a value is not kept.
    assert_eq!(
        lossless_attribute(element(tags::PATIENT_NAME, Vr::Pn, *b"DOE^J \\X^ ")),
        json!({"vr": "PN", "Value": [{"Alphabetic": "DOE^J"}, {"Alphabetic": "X^"}]})
    );
}

#[test]
fn lossless_keeps_person_names_the_value_form_loses_bytes_of() {
    // Covers: REQ-OBJ-0013
    // The `Value` form drops trailing empty component groups (PS3.5 §6.2) and the leading and
    // trailing spaces of a component (PS3.5 Table 6.2-1): lossless writes such a field as
    // InlineBinary under PN; by default it keeps the `Value` form (or none at all).
    let tag = tags::PATIENT_NAME;
    for (field, default) in [
        (&b"="[..], json!({"vr": "PN"})),
        (b"==", json!({"vr": "PN"})),
        (b"=\\=", json!({"vr": "PN"})),
        (b"= ", json!({"vr": "PN"})),
        (
            b"=\\DOE ",
            json!({"vr": "PN", "Value": [null, {"Alphabetic": "DOE"}]}),
        ),
        (
            b"DOE^J=",
            json!({"vr": "PN", "Value": [{"Alphabetic": "DOE^J"}]}),
        ),
        (
            b"DOE\\A=B=",
            json!({"vr": "PN", "Value": [{"Alphabetic": "DOE"}, {"Alphabetic": "A", "Ideographic": "B"}]}),
        ),
        // The trailing spaces of a group before a `=`, insignificant (PS3.5 Table 6.2-1, PN),
        // which the `Value` form drops too.
        (
            b"A =B",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Ideographic": "B"}]}),
        ),
        (
            b"A= =C",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Phonetic": "C"}]}),
        ),
        (b" =B", json!({"vr": "PN", "Value": [{"Ideographic": "B"}]})),
        (
            b"DOE\\A^B =C=D ",
            json!({"vr": "PN", "Value": [{"Alphabetic": "DOE"}, {"Alphabetic": "A^B", "Ideographic": "C", "Phonetic": "D"}]}),
        ),
        // A group of component delimiters `^` only, which the `Value` form leaves out as
        // empty (PS3.5 §7.4.1): not written as the empty value in lossless mode.
        (b"^", json!({"vr": "PN"})),
        (b"^^^^", json!({"vr": "PN"})),
        (b"^=", json!({"vr": "PN"})),
        (b"=^", json!({"vr": "PN"})),
        (b"^=^", json!({"vr": "PN"})),
        (b"^ ", json!({"vr": "PN"})),
        (b" ^ ^", json!({"vr": "PN"})),
        (b"^\\^", json!({"vr": "PN"})),
        (
            b"^\\DOE",
            json!({"vr": "PN", "Value": [null, {"Alphabetic": "DOE"}]}),
        ),
        (b"^=B", json!({"vr": "PN", "Value": [{"Ideographic": "B"}]})),
        (
            b"^^=B",
            json!({"vr": "PN", "Value": [{"Ideographic": "B"}]}),
        ),
        (b"A=^", json!({"vr": "PN", "Value": [{"Alphabetic": "A"}]})),
        (
            b"A=B=^ ^",
            json!({"vr": "PN", "Value": [{"Alphabetic": "A", "Ideographic": "B"}]}),
        ),
    ] {
        lossless_keeps_name(field, &default);
    }
    // Inside a sequence item.
    let item = dataset([element(tag, Vr::Pn, *b"DOE^J=")]);
    let set = dataset([DataElement::sequence(
        tags::REFERENCED_PATIENT_SEQUENCE,
        vec![item],
    )]);
    let text = Json::dataset(&set).lossless().to_json().expect("lenient");
    assert_eq!(
        text,
        r#"{"00081120":{"vr":"SQ","Value":[{"00100010":{"vr":"PN","InlineBinary":"RE9FXko9"}}]}}"#
    );
    // Strict and lossless still fails on a value strict mode refuses, whatever the other values.
    for (field, reason) in [
        (
            &b"=\\\xFF"[..],
            Reason::InvalidText {
                index: 1,
                offset: 0,
            },
        ),
        (b"A=B=C=D=", Reason::TooManyGroups { index: 0 }),
    ] {
        assert_eq!(
            strict_lossless_error(element(tag, Vr::Pn, field)),
            (tag, Vr::Pn, reason),
            "{field:?}"
        );
    }
}

#[test]
fn lossless_keeps_the_value_form_of_names_it_gives_back() {
    // Covers: REQ-OBJ-0013
    // Names without a trailing empty group, spaces around a component, or a group of component
    // delimiters only keep the `Value` form, lossless too: inner spaces are written as they
    // are, and beyond the second delimiter `=` is text of the phonetic group.
    let tag = tags::PATIENT_NAME;
    for (field, expected) in [
        (&b"DOE^JOHN"[..], json!([{"Alphabetic": "DOE^JOHN"}])),
        (
            b"DE LA CRUZ^MARIA=B",
            json!([{"Alphabetic": "DE LA CRUZ^MARIA", "Ideographic": "B"}]),
        ),
        (
            b"A=B=C =D",
            json!([{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "C =D"}]),
        ),
        (b"DOE\\", json!([{"Alphabetic": "DOE"}, null])),
        (b"=X", json!([{"Ideographic": "X"}])),
        (
            b"A=B=C",
            json!([{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "C"}]),
        ),
        (b"===", json!([{"Phonetic": "="}])),
        (
            b"A=B==",
            json!([{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "="}]),
        ),
        (
            b"A=B=C=",
            json!([{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "C="}]),
        ),
        // Groups with text keep their component delimiters `^`, a group of `^` only being
        // the one the `Value` form leaves out; `^=` beyond the second `=` is phonetic text.
        (b"A^", json!([{"Alphabetic": "A^"}])),
        (b"^A", json!([{"Alphabetic": "^A"}])),
        (b"DOE^JOHN^^^", json!([{"Alphabetic": "DOE^JOHN^^^"}])),
        (
            b"A=B=^=",
            json!([{"Alphabetic": "A", "Ideographic": "B", "Phonetic": "^="}]),
        ),
    ] {
        assert_eq!(
            lossless_attribute(element(tag, Vr::Pn, field)),
            json!({"vr": "PN", "Value": expected}),
            "{field:?}"
        );
        // The `Value` form gives these back byte for byte as well.
        let text = Json::dataset(&dataset([element(tag, Vr::Pn, field)]))
            .lossless()
            .to_json()
            .expect("lenient");
        let back = JsonDecoder::new().dataset(&text).expect("decodes");
        let back = back.get(tag).and_then(DataElement::value_bytes);
        assert_eq!(back.map(<[u8]>::trim_ascii_end), Some(field), "{text}");
    }
}

#[test]
fn lossless_changes_nothing_else() {
    // Covers: REQ-OBJ-0013
    // Values the model carries, and a value of a kind its VR cannot hold, are written as by
    // default.
    let set = dataset([
        element(tags::PATIENT_NAME, Vr::Pn, *b"DOE^JOHN=\\"),
        element(tags::PATIENT_ID, Vr::Lo, *b"  ID42 "),
        element(tags::SLICE_THICKNESS, Vr::Ds, *b"n/a "),
        element(tags::ROWS, Vr::Us, 512_u16.to_le_bytes()),
        element(tags::TIME_RANGE, Vr::Fd, f64::NAN.to_le_bytes()),
        element(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, *b"\x01\x02"),
        element(tags::PIXEL_DATA, Vr::Ow, vec![0; 6]),
    ]);
    let default = Json::dataset(&set).to_json().expect("lenient");
    assert_eq!(
        Json::dataset(&set).lossless().to_json().expect("lenient"),
        {
            // Only the name with its empty group differs.
            default.replace(
                r#"{"vr":"PN","Value":[{"Alphabetic":"DOE^JOHN"},null]}"#,
                &format!(
                    r#"{{"vr":"PN","InlineBinary":"{}"}}"#,
                    base64(b"DOE^JOHN=\\")
                ),
            )
        }
    );
    assert!(default.contains(r#""00081140":{"vr":"UN","InlineBinary":"AQI="}"#));
}

#[test]
fn the_bulk_data_callback_comes_before_inline_binary_for_the_vr_written() {
    // Covers: REQ-OBJ-0013
    // Asked once per element. A VR whose bulk data is the value field (§F.2.2: DS, UL, …) keeps
    // the VR with a URI; LO has no BulkDataURI and LT's bulk data is UTF-8 (§F.2.2 Note), so by
    // default they are asked as for UN, and lossless not at all.
    let set = dataset([
        element(tags::PATIENT_ID, Vr::Lo, *b"ID\xFC "),
        element(tags::SLICE_THICKNESS, Vr::Ds, *b"1.5\xFF"),
        element(tags::IMAGE_COMMENTS, Vr::Lt, *b"caf\xE9"),
        element(
            tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
            Vr::Ul,
            *b"\x01\x00",
        ),
    ]);
    let asked = RefCell::new(Vec::new());
    let answer = RefCell::new(true);
    let callback = |_: &[(Tag, usize)], element: &DataElement<'_>| {
        asked.borrow_mut().push((element.tag, element.vr));
        answer
            .borrow()
            .then(|| format!("bulk/{}", key(element.tag)))
    };
    let all = [
        (tags::PATIENT_ID, Vr::Lo),
        (tags::SLICE_THICKNESS, Vr::Ds),
        (tags::IMAGE_COMMENTS, Vr::Lt),
        (tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR, Vr::Ul),
    ];
    let text = Json::dataset(&set)
        .bulk_data(&callback)
        .to_json()
        .expect("lenient");
    assert_eq!(
        text,
        concat!(
            r#"{"00100020":{"vr":"UN","BulkDataURI":"bulk/00100020"},"#,
            r#""00180050":{"vr":"DS","BulkDataURI":"bulk/00180050"},"#,
            r#""00204000":{"vr":"UN","BulkDataURI":"bulk/00204000"},"#,
            r#""00281101":{"vr":"UL","BulkDataURI":"bulk/00281101"}}"#
        )
    );
    assert_eq!(asked.take(), all, "once each, the element as it is");

    // No URI: InlineBinary under UN, still asked once.
    *answer.borrow_mut() = false;
    let text = Json::dataset(&set)
        .bulk_data(&callback)
        .to_json()
        .expect("lenient");
    assert_eq!(
        text,
        concat!(
            r#"{"00100020":{"vr":"UN","InlineBinary":"SUT8IA=="},"#,
            r#""00180050":{"vr":"UN","InlineBinary":"MS41/w=="},"#,
            r#""00204000":{"vr":"UN","InlineBinary":"Y2Fm6Q=="},"#,
            r#""00281101":{"vr":"UN","InlineBinary":"AQA="}}"#
        )
    );
    assert_eq!(asked.take(), all);

    // Lossless: each under its own VR; LO and LT are not asked.
    *answer.borrow_mut() = true;
    let text = Json::dataset(&set)
        .lossless()
        .bulk_data(&callback)
        .to_json()
        .expect("lenient");
    assert_eq!(
        text,
        concat!(
            r#"{"00100020":{"vr":"LO","InlineBinary":"SUT8IA=="},"#,
            r#""00180050":{"vr":"DS","BulkDataURI":"bulk/00180050"},"#,
            r#""00204000":{"vr":"LT","InlineBinary":"Y2Fm6Q=="},"#,
            r#""00281101":{"vr":"UL","BulkDataURI":"bulk/00281101"}}"#
        )
    );
    assert_eq!(
        asked.take(),
        [
            (tags::SLICE_THICKNESS, Vr::Ds),
            (tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR, Vr::Ul)
        ]
    );
}

#[test]
fn the_vr_lists_of_carries_match_the_values_written() {
    // Covers: REQ-OBJ-0013
    // `is_text` and `value_size` must name the VRs `values` writes as text and as fixed-size
    // binary values: a non-empty field of each is written as `Value`, a field of any other VR
    // as InlineBinary, and a fixed-size one of partial length falls back to UN.
    for &vr in Vr::ALL {
        if vr == Vr::Sq {
            continue;
        }
        let attribute = attribute_of(vr, b"12345678".to_vec());
        let valued = attribute.get("Value").is_some();
        assert_eq!(
            valued,
            super::is_text(vr) || super::value_size(vr).is_some(),
            "{vr:?}: {attribute}"
        );
        assert!(
            !(super::is_text(vr) && super::value_size(vr).is_some()),
            "{vr:?}"
        );
        if let Some(size) = super::value_size(vr) {
            let partial = vec![0; size + 1];
            assert_eq!(
                attribute_of(vr, partial)["vr"],
                "UN",
                "{vr:?} of {size} bytes per value"
            );
            assert_eq!(
                attribute_of(vr, vec![0; size * 2])["vr"],
                vr.code(),
                "{vr:?} of {size} bytes per value"
            );
        }
    }
}

/// The lenient attribute object of a private element of `vr` and `value`.
fn attribute_of(vr: Vr, value: Vec<u8>) -> JsonValue {
    attribute(element(Tag::new(0x0011, 0x1010), vr, value))
}

#[test]
fn strings_are_escaped_per_rfc_8259() {
    // Covers: REQ-OBJ-0013
    let set = dataset([
        element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"ISO_IR 192"),
        element(
            tags::IMAGE_COMMENTS,
            Vr::Lt,
            "say \"hi\"\\\r\n\t\u{8}\u{c}\u{1}\u{1F}é😀",
        ),
    ]);
    let text = Json::dataset(&set).to_json().expect("encodes");
    assert!(
        text.contains(r#""Value":["say \"hi\"\\\r\n\t\b\f\u0001\u001fé😀"]"#),
        "{text}"
    );
    let parsed: JsonValue = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(
        parsed["00204000"]["Value"][0],
        "say \"hi\"\\\r\n\t\u{8}\u{c}\u{1}\u{1F}é😀"
    );
}

#[test]
fn a_value_of_a_kind_its_vr_cannot_hold_is_encoded_for_what_it_is_or_strictly_fails() {
    // Covers: REQ-OBJ-0013
    let items = DataElement::new(
        tags::PATIENT_ID,
        Vr::Lo,
        Value::Sequence(vec![Dataset::new()]),
    );
    assert_eq!(attribute(items.clone()), json!({"vr": "SQ", "Value": [{}]}));
    assert_eq!(
        strict_error(items),
        (tags::PATIENT_ID, Vr::Lo, Reason::VrMismatch)
    );

    let bytes = element(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, *b"\x01\x02");
    assert_eq!(
        attribute(bytes.clone()),
        json!({"vr": "UN", "InlineBinary": "AQI="})
    );
    assert_eq!(
        strict_error(bytes),
        (tags::REFERENCED_IMAGE_SEQUENCE, Vr::Sq, Reason::VrMismatch)
    );

    let fragments = DataElement::new(
        tags::PIXEL_DATA,
        Vr::Us,
        Value::Encapsulated(EncapsulatedPixelData::default()),
    );
    assert_eq!(attribute(fragments.clone())["vr"], "OB");
    assert_eq!(
        strict_error(fragments),
        (tags::PIXEL_DATA, Vr::Us, Reason::VrMismatch)
    );
}

#[test]
fn the_bulk_data_callback_decides_per_element_with_its_path() {
    // Covers: REQ-OBJ-0013
    // §F.2.6: a BulkDataURI in place of the value, for the VRs §F.2.2 lists.
    let inner = dataset([
        element(tags::LUT_DATA, Vr::Ow, vec![0; 8]),
        element(tags::LUT_EXPLANATION, Vr::Lo, *b"not asked"),
    ]);
    let middle = dataset([DataElement::sequence(
        tags::VOILUT_SEQUENCE,
        vec![Dataset::new(), inner],
    )]);
    let set = dataset([
        DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![middle]),
        element(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2\0"),
        element(tags::SLICE_THICKNESS, Vr::Ds, *b"1.5"),
        element(tags::PIXEL_DATA, Vr::Ow, vec![0; 4]),
    ]);
    let asked = RefCell::new(Vec::new());
    let text = Json::dataset(&set)
        .bulk_data(&|path, element| {
            asked.borrow_mut().push((path.to_vec(), element.tag));
            (element.vr == Vr::Ow).then(|| format!("bulk/{}", key(element.tag)))
        })
        .to_json()
        .expect("encodes");
    let asked = asked.into_inner();
    assert_eq!(
        asked,
        [
            (
                vec![
                    (tags::REFERENCED_IMAGE_SEQUENCE, 0),
                    (tags::VOILUT_SEQUENCE, 1)
                ],
                tags::LUT_DATA
            ),
            (vec![], tags::SLICE_THICKNESS),
            (vec![], tags::PIXEL_DATA),
        ],
        "LO, UI and SQ are not asked about"
    );
    let parsed: JsonValue = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(
        parsed["00081140"]["Value"][0]["00283010"]["Value"][1]["00283006"],
        json!({"vr": "OW", "BulkDataURI": "bulk/00283006"})
    );
    assert_eq!(
        parsed["00180050"],
        json!({"vr": "DS", "Value": [1.5]}),
        "None: inline"
    );
    assert_eq!(
        parsed["7FE00010"],
        json!({"vr": "OW", "BulkDataURI": "bulk/7FE00010"})
    );

    // Encapsulated Pixel Data is asked about too.
    let set = dataset([DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(vec![], vec![vec![1, 2]]),
    )]);
    let text = Json::dataset(&set)
        .bulk_data(&|path, element| {
            assert!(path.is_empty());
            (element.tag == tags::PIXEL_DATA).then(|| "frames".to_owned())
        })
        .to_json()
        .expect("encodes");
    assert_eq!(text, r#"{"7FE00010":{"vr":"OB","BulkDataURI":"frames"}}"#);

    // A URI is a JSON string like any other.
    let text = Json::dataset(&set)
        .bulk_data(&|_, _| Some("a\"b".to_owned()))
        .to_json()
        .expect("encodes");
    assert_eq!(text, r#"{"7FE00010":{"vr":"OB","BulkDataURI":"a\"b"}}"#);
}

/// A writer whose every write fails.
struct Broken;

impl io::Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn write_to_streams_the_same_text_and_reports_io_errors() {
    // Covers: REQ-OBJ-0013
    let set = dataset([
        element(tags::PATIENT_NAME, Vr::Pn, *b"DOE^JOHN"),
        element(tags::PIXEL_DATA, Vr::Ob, vec![7; 5000]),
    ]);
    let mut out = Vec::new();
    Json::dataset(&set).write_to(&mut out).expect("writes");
    assert_eq!(
        String::from_utf8(out).expect("UTF-8"),
        Json::dataset(&set).to_json().expect("encodes")
    );

    match Json::dataset(&set).write_to(Broken) {
        Err(JsonError::Io(error)) => assert_eq!(error.kind(), io::ErrorKind::BrokenPipe),
        other => panic!("expected an I/O error, got {other:?}"),
    }

    // The error names the element.
    let set = dataset([element(tags::SLICE_THICKNESS, Vr::Ds, *b"abc")]);
    let error = Json::dataset(&set).strict().to_json().unwrap_err();
    assert_eq!(
        error.to_string(),
        "(0018,0050) DS: value 0 is not a number: invalid character at offset 0"
    );
}

#[test]
fn ae_cs_lo_and_sh_lose_their_leading_spaces_and_other_text_keeps_them() {
    // Covers: REQ-OBJ-0013
    // PS3.5 Table 6.2-1: leading spaces are not significant in AE and CS, and LO and SH "may be
    // padded with leading and/or trailing spaces". Padding is not kept, so lossless drops them
    // too.
    assert_eq!(
        attribute(element(
            tags::IMAGE_TYPE,
            Vr::Cs,
            *b" ORIGINAL\\  PRIMARY\\ "
        )),
        json!({"vr": "CS", "Value": ["ORIGINAL", "PRIMARY", null]})
    );
    assert_eq!(
        attribute(element(tags::RETRIEVE_AE_TITLE, Vr::Ae, *b"  STORESCP")),
        json!({"vr": "AE", "Value": ["STORESCP"]})
    );
    for (vr, tag) in [(Vr::Lo, tags::STUDY_DESCRIPTION), (Vr::Sh, tags::STUDY_ID)] {
        for field in [&b"           CISTERN3"[..], b" CISTERN3 "] {
            let expected = json!({"vr": vr.code(), "Value": ["CISTERN3"]});
            assert_eq!(attribute(element(tag, vr, field)), expected, "{vr:?}");
            assert_eq!(
                lossless_attribute(element(tag, vr, field)),
                expected,
                "{vr:?}"
            );
            let strict = Json::dataset(&dataset([element(tag, vr, field)]))
                .strict()
                .to_json()
                .expect("conformant");
            assert_eq!(
                serde_json::from_str::<JsonValue>(&strict).ok(),
                Some(json!({key(tag): expected}))
            );
        }
        // Per value; a value of spaces only is empty, and a field of those has no value.
        assert_eq!(
            attribute(element(tag, vr, *b" A\\  \\ B")),
            json!({"vr": vr.code(), "Value": ["A", null, "B"]})
        );
        assert_eq!(
            attribute(element(tag, vr, *b"  \\ ")),
            json!({"vr": vr.code()})
        );
        // Inner spaces stay.
        assert_eq!(
            attribute(element(tag, vr, *b"  A  B ")),
            json!({"vr": vr.code(), "Value": ["A  B"]})
        );
    }
    // Under ISO 2022 code extensions, spaces after a leading escape sequence lead the value too.
    let set = dataset([
        element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"\\ISO 2022 IR 100"),
        element(tags::STUDY_DESCRIPTION, Vr::Lo, *b" \x1B-A  M\xFCller"),
    ]);
    assert_eq!(parsed(&set)["00081030"]["Value"], json!(["Müller"]));
    for vr in [Vr::Lt, Vr::St, Vr::Ut, Vr::Uc] {
        assert_eq!(
            attribute(element(Tag::new(0x0011, 0x1010), vr, *b"  x")),
            json!({"vr": vr.code(), "Value": ["  x"]}),
            "{vr:?}"
        );
    }
}

#[test]
fn trailing_nuls_of_text_other_than_ui_are_dropped_and_lossless_keeps_them() {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    // PS3.5 §6.2 pads only UI with NUL; leniently, a NUL that ends a value of another VR, and
    // the spaces around it, are padding too, per value: by default and strictly. Lossless
    // writes such a field as InlineBinary under its own VR, and it comes back byte for byte.
    let cases: [(Tag, Vr, &[u8], JsonValue); 11] = [
        (tags::SLICE_THICKNESS, Vr::Ds, b"10.00\0", json!([10.00])),
        (tags::SLICE_THICKNESS, Vr::Ds, b" 1\0\\2 \0", json!([1, 2])),
        (tags::INSTANCE_NUMBER, Vr::Is, b"7\0", json!([7])),
        (tags::INSTITUTION_NAME, Vr::Lo, b"ACME\0", json!(["ACME"])),
        (tags::INSTITUTION_NAME, Vr::Lo, b"ACME \0", json!(["ACME"])),
        (
            tags::INSTITUTION_NAME,
            Vr::Lo,
            b"ACME\0 \0 ",
            json!(["ACME"]),
        ),
        (
            tags::STUDY_DESCRIPTION,
            Vr::Lo,
            b"A\0\\B\0",
            json!(["A", "B"]),
        ),
        (
            tags::STUDY_DESCRIPTION,
            Vr::Lo,
            b"A\0\\\0\\B",
            json!(["A", null, "B"]),
        ),
        (tags::IMAGE_COMMENTS, Vr::Lt, b"TEXT\0", json!(["TEXT"])),
        (
            tags::STUDY_DATE,
            Vr::Da,
            b"20010101\0 ",
            json!(["20010101"]),
        ),
        (
            tags::PATIENT_NAME,
            Vr::Pn,
            b"DOE^JOHN\0",
            json!([{"Alphabetic": "DOE^JOHN"}]),
        ),
    ];
    for (tag, vr, field, values) in cases {
        let expected = json!({"vr": vr.code(), "Value": values});
        assert_eq!(attribute(element(tag, vr, field)), expected, "{field:?}");
        let set = dataset([element(tag, vr, field)]);
        let strict = Json::dataset(&set).strict().to_json().expect("strict too");
        assert_eq!(
            serde_json::from_str::<JsonValue>(&strict).ok(),
            Some(json!({key(tag): expected})),
            "{field:?}"
        );
        let inline = json!({"vr": vr.code(), "InlineBinary": base64(field)});
        assert_eq!(
            lossless_attribute(element(tag, vr, field)),
            inline,
            "{field:?}"
        );
        for json in [
            Json::dataset(&set).lossless(),
            Json::dataset(&set).strict().lossless(),
        ] {
            let text = json.to_json().expect("lossless");
            assert!(text.contains("\"InlineBinary\""), "{text}");
            let back = JsonDecoder::new().dataset(&text).expect("decodes");
            assert_eq!(back, set, "{text}");
        }
    }
    // A value of NULs only is empty, and a field of those has no value; lossless keeps it.
    let nuls = element(tags::INSTITUTION_NAME, Vr::Lo, *b"\0\0");
    assert_eq!(attribute(nuls.clone()), json!({"vr": "LO"}));
    assert_eq!(
        lossless_attribute(nuls),
        json!({"vr": "LO", "InlineBinary": base64(b"\0\0")})
    );
    // A NUL that does not end a value is text, in every mode.
    let inner = || element(tags::PATIENT_ID, Vr::Lo, *b"X\0Y ");
    let expected = json!({"vr": "LO", "Value": ["X\u{0}Y"]});
    assert_eq!(attribute(inner()), expected);
    assert_eq!(lossless_attribute(inner()), expected);
    // UI pads with NUL at the end of its field only (PS3.5 §6.2): elsewhere a NUL is a
    // character, as before.
    assert_eq!(
        attribute(element(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2\0\\1.3\0")),
        json!({"vr": "UI", "Value": ["1.2\u{0}", "1.3"]})
    );
    assert_eq!(
        lossless_attribute(element(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3\0")),
        json!({"vr": "UI", "Value": ["1.2.3"]})
    );
    // Under ISO 2022 code extensions, a NUL before a trailing escape sequence ends the value.
    let set = dataset([
        element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"\\ISO 2022 IR 100"),
        element(tags::STUDY_DESCRIPTION, Vr::Lo, *b"\x1B-AM\xFCller\0\x1B(B"),
    ]);
    assert_eq!(parsed(&set)["00081030"]["Value"], json!(["Müller"]));
    let text = Json::dataset(&set).lossless().to_json().expect("lenient");
    let object: JsonValue = serde_json::from_str(&text).expect("JSON");
    assert_eq!(object["00081030"]["vr"], json!("LO"));
    assert!(object["00081030"].get("InlineBinary").is_some(), "{text}");
    assert_eq!(JsonDecoder::new().dataset(&text).expect("decodes"), set);
}

#[test]
fn strict_and_lossless_still_fail_on_a_field_with_a_trailing_nul() {
    // Covers: REQ-OBJ-0013
    // Strict mode takes precedence: a field lossless writes whole for its NUL still fails on
    // what strict mode refuses in it, for the same reason as without lossless.
    for (tag, vr, field) in [
        (tags::INSTITUTION_NAME, Vr::Lo, &b"\xFF\0"[..]),
        (tags::SLICE_THICKNESS, Vr::Ds, b"abc\0"),
        (tags::INSTANCE_NUMBER, Vr::Is, b"1.5\0"),
        (tags::PATIENT_NAME, Vr::Pn, b"A=B=C=D\0"),
        (tags::INSTITUTION_NAME, Vr::Lo, b"A\0\\\xFF\0"),
    ] {
        let strict = strict_error(element(tag, vr, field));
        assert_eq!(
            strict_lossless_error(element(tag, vr, field)),
            strict,
            "{field:?}"
        );
    }
    let set = dataset([
        element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"\\ISO 2022 IR 87"),
        element(
            tags::STUDY_DESCRIPTION,
            Vr::Lo,
            *b"\x1B-AM\xFCller \0\x1B(B",
        ),
    ]);
    for json in [
        Json::dataset(&set).strict(),
        Json::dataset(&set).strict().lossless(),
    ] {
        assert!(
            matches!(
                json.to_json(),
                Err(JsonError::Value {
                    reason: Reason::UndeclaredCharacterSet {
                        index: 0,
                        offset: 0
                    },
                    ..
                })
            ),
            "{json:?}"
        );
    }
}

#[test]
fn iso_2022_values_without_escapes_are_in_the_repertoire_value_1_names() {
    // Covers: REQ-OBJ-0013
    // PS3.5 §6.1.2.5.3: value 1 is in effect at the start of every value. For ISO 2022 IR 13
    // that is JIS X 0201, whose G0 has OVERLINE at 07/14 and YEN SIGN at 05/12.
    for charset in [&b"ISO 2022 IR 13"[..], b"ISO 2022 IR 13\\ISO 2022 IR 87"] {
        let set = dataset([
            element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, charset),
            element(tags::IMAGE_COMMENTS, Vr::Lt, *b"A~B"),
            element(tags::DERIVATION_DESCRIPTION, Vr::St, *b"C:\\dir \xB1"),
        ]);
        let lenient = parsed(&set);
        assert_eq!(lenient["00204000"]["Value"], json!(["A\u{203E}B"]));
        assert_eq!(
            lenient["00082111"]["Value"],
            json!(["C:\u{A5}dir \u{FF71}"])
        );
        let strict = Json::dataset(&set).strict().to_json().expect("decodable");
        assert_eq!(
            serde_json::from_str::<JsonValue>(&strict).expect("JSON"),
            lenient
        );
    }

    // Value 1 of ISO 2022 IR 100: Latin-1, G1 included.
    let set = dataset([
        element(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            *b"ISO 2022 IR 100\\ISO 2022 IR 126",
        ),
        element(tags::PATIENT_ID, Vr::Lo, *b"M\xFCller~"),
    ]);
    assert_eq!(parsed(&set)["00100020"]["Value"], json!(["Müller~"]));
    assert!(Json::dataset(&set).strict().to_json().is_ok());

    // An escape sequence switches away from it, and back.
    let set = dataset([
        element(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            *b"ISO 2022 IR 13\\ISO 2022 IR 87",
        ),
        element(tags::IMAGE_COMMENTS, Vr::Lt, *b"~\x1B$B;3ED\x1B(J~"),
    ]);
    assert_eq!(
        parsed(&set)["00204000"]["Value"],
        json!(["\u{203E}山田\u{203E}"])
    );
    assert!(Json::dataset(&set).strict().to_json().is_ok());

    // Under values not all ISO 2022 terms, an escape sequence is beyond this library: the value
    // field goes as it is.
    let set = dataset([
        element(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            *b"ISO 2022 IR 13\\GB18030",
        ),
        element(tags::IMAGE_COMMENTS, Vr::Lt, *b"~\x1B$B;3ED\x1B(J~"),
    ]);
    assert_eq!(
        parsed(&set)["00204000"],
        json!({"vr": "UN", "InlineBinary": base64(b"~\x1B$B;3ED\x1B(J~")})
    );
    assert!(matches!(
        Json::dataset(&set).strict().to_json(),
        Err(JsonError::Value {
            reason: Reason::UnsupportedCharacterSet { index: 0 },
            ..
        })
    ));
}

#[test]
fn text_of_an_undeclared_character_set_is_inline_binary_unless_it_encodes_back() {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    // Decoding reads the escape sequence of a set (0008,0005) does not declare, but the sets
    // escape sequences switch to "shall be specified by Value 2 to Value n" (PS3.5 §6.1.2.4),
    // under a single value not at all (§6.1.2.5.4), and the JSON conforms to the repertoire
    // (PS3.18 §F.2.3): JsonDecoder encodes in the declared sets only. Text they cannot encode
    // is UN, or lossless under its own VR; strictly, any undeclared escape sequence fails.
    let cases: [UndecodableCase; 4] = [
        // JIS X 0208 "山" under Latin-1 code extensions.
        (
            b"\\ISO 2022 IR 100",
            tags::PATIENT_ID,
            Vr::Lo,
            b"\x1B$B;3 ",
            Reason::UndeclaredCharacterSet {
                index: 0,
                offset: 0,
            },
        ),
        (
            b"\\ISO 2022 IR 100",
            tags::OTHER_PATIENT_NAMES,
            Vr::Pn,
            b"DOE\\Yamada=\x1B$B;3ED\x1B(B ",
            Reason::UndeclaredCharacterSet {
                index: 1,
                offset: 7,
            },
        ),
        // KS X 1001 under the Japanese sets.
        (
            b"ISO 2022 IR 13\\ISO 2022 IR 87",
            tags::IMAGE_COMMENTS,
            Vr::Lt,
            b"ab\x1B$)C\xC7\xD1",
            Reason::UndeclaredCharacterSet {
                index: 0,
                offset: 2,
            },
        ),
        // A single value: no code extension at all, not even to value 1's own multi-byte set
        // (PS3.5 §6.1.2.5.4).
        (
            b"ISO 2022 IR 87",
            tags::PATIENT_ID,
            Vr::Lo,
            b"ab\x1B$B;3 ",
            Reason::UndeclaredCharacterSet {
                index: 0,
                offset: 2,
            },
        ),
    ];
    for (charset, tag, vr, value, reason) in cases {
        undecodable_case(charset, tag, vr, value, reason);
        // What either lenient mode writes decodes: as UN, or byte for byte.
        let set = dataset([
            element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, charset),
            element(tag, vr, value),
        ]);
        let text = Json::dataset(&set).to_json().expect("lenient");
        let decoded = JsonDecoder::new()
            .dataset(&text)
            .unwrap_or_else(|e| panic!("{e}: {text}"));
        let back = decoded.get(tag).expect("decoded");
        assert_eq!((back.vr, back.value_bytes()), (Vr::Un, Some(value)));
        let text = Json::dataset(&set).lossless().to_json().expect("lenient");
        let decoded = JsonDecoder::new()
            .dataset(&text)
            .unwrap_or_else(|e| panic!("{e}: {text}"));
        assert_eq!(decoded.get(tag), set.get(tag), "{text}");
    }
}

#[test]
fn an_undeclared_escape_sequence_fails_strictly_even_where_its_text_encodes_back() {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    // Text the declared sets do encode is written as decoded, and an escape sequence followed
    // by no character is an empty value; strictly, either fails (PS3.5 §6.1.2.4).
    for (value, attribute, index) in [
        // JIS X 0201 romaji, whose "abc" ASCII has too.
        (&b"\x1B(Jabc "[..], json!({"vr": "LO", "Value": ["abc"]}), 0),
        (b"\x1B$B ", json!({"vr": "LO"}), 0),
        (b"x\\\x1B$B", json!({"vr": "LO", "Value": ["x", null]}), 1),
    ] {
        let set = dataset([
            element(tags::SPECIFIC_CHARACTER_SET, Vr::Cs, *b"\\ISO 2022 IR 100"),
            element(tags::PATIENT_ID, Vr::Lo, value),
        ]);
        for json in [Json::dataset(&set), Json::dataset(&set).lossless()] {
            let text = json.to_json().expect("lenient");
            let object: JsonValue = serde_json::from_str(&text).expect("JSON");
            assert_eq!(object["00100020"], attribute, "{value:?}");
            JsonDecoder::new()
                .dataset(&text)
                .unwrap_or_else(|e| panic!("{e}: {text}"));
        }
        for json in [
            Json::dataset(&set).strict(),
            Json::dataset(&set).strict().lossless(),
        ] {
            assert_eq!(
                value_error(json.to_json()),
                (
                    tags::PATIENT_ID,
                    Vr::Lo,
                    Reason::UndeclaredCharacterSet { index, offset: 0 }
                ),
                "{value:?}"
            );
        }
    }

    // Declared escape sequences pass strict mode.
    let set = dataset([
        element(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            *b"\\ISO 2022 IR 100\\ISO 2022 IR 87",
        ),
        element(tags::PATIENT_ID, Vr::Lo, *b"\x1B$B;3 \x1B-A\xE9\x1B(B "),
    ]);
    let text = Json::dataset(&set).strict().to_json().expect("declared");
    assert_eq!(
        JsonDecoder::new()
            .dataset(&text)
            .expect("decodes")
            .get(tags::PATIENT_ID),
        set.get(tags::PATIENT_ID),
        "{text}"
    );
}

#[test]
fn a_nested_strict_failure_names_the_item_it_is_in() {
    // Covers: REQ-OBJ-0013
    let inner = dataset([element(tags::SLICE_THICKNESS, Vr::Ds, *b"abc")]);
    let middle = dataset([DataElement::sequence(
        tags::VOILUT_SEQUENCE,
        vec![Dataset::new(), inner],
    )]);
    let set = dataset([DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![middle],
    )]);
    let error = Json::dataset(&set).strict().to_json().unwrap_err();
    let JsonError::Value {
        path,
        tag,
        vr,
        reason,
    } = &error
    else {
        panic!("expected a value error, got {error:?}");
    };
    assert_eq!(
        path,
        &[
            (tags::REFERENCED_IMAGE_SEQUENCE, 0),
            (tags::VOILUT_SEQUENCE, 1)
        ]
    );
    assert_eq!((*tag, *vr), (tags::SLICE_THICKNESS, Vr::Ds));
    assert!(matches!(reason, Reason::NotANumber { index: 0, .. }));
    assert_eq!(
        error.to_string(),
        "(0008,1140)[0] > (0028,3010)[1] > (0018,0050) DS: value 0 is not a number: invalid \
         character at offset 0"
    );
}

#[test]
fn the_bulk_data_callback_is_asked_by_the_vr_written() {
    // Covers: REQ-OBJ-0013
    // A byte value under SQ is written as UN, which a BulkDataURI may stand for (§F.2.2).
    let set = dataset([element(
        tags::REFERENCED_IMAGE_SEQUENCE,
        Vr::Sq,
        *b"\x01\x02",
    )]);
    let text = Json::dataset(&set)
        .bulk_data(&|_, element| {
            assert_eq!(element.vr, Vr::Sq, "the element as it is");
            Some("bulk".to_owned())
        })
        .to_json()
        .expect("lenient");
    assert_eq!(text, r#"{"00081140":{"vr":"UN","BulkDataURI":"bulk"}}"#);
}

proptest! {
    #[test]
    fn base64_round_trips_however_it_is_fed(
        bytes in proptest::collection::vec(any::<u8>(), 0..200),
        cuts in proptest::collection::vec(0_usize..200, 0..6),
    ) {
        // Covers: REQ-OBJ-0013
        let whole = base64(&bytes);
        prop_assert_eq!(whole.len(), bytes.len().div_ceil(3) * 4);
        prop_assert_eq!(base64_decode(&whole), bytes.clone());

        let mut cuts: Vec<usize> = cuts.into_iter().map(|cut| cut.min(bytes.len())).collect();
        cuts.sort_unstable();
        let mut text = String::new();
        let mut encoder = Base64::default();
        let mut start = 0;
        for cut in cuts.into_iter().chain([bytes.len()]) {
            encoder.feed(&bytes[start..cut], &mut text).expect("writes");
            start = cut;
        }
        encoder.finish(&mut text).expect("writes");
        prop_assert_eq!(text, whole);
    }

    #[test]
    fn the_output_parses_as_json_and_holds_every_element_with_its_vr(
        picks in proptest::collection::btree_map(
            0..crate::dictionary::entries().len(),
            proptest::collection::vec(any::<u8>(), 0..24),
            0..24,
        ),
        nested in proptest::collection::vec(any::<u8>(), 0..24),
        group_length in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0013
        // Arbitrary bytes under each dictionary tag's VR: lenient encoding never fails, and the
        // output is valid JSON with one attribute object per element, under its VR or, as
        // InlineBinary for a value field the model cannot carry, UN.
        let mut set = Dataset::new();
        for (&index, value) in &picks {
            let entry = &crate::dictionary::entries()[index];
            let vr = entry.vr().unwrap_or(Vr::Un);
            if vr == Vr::Sq {
                let item = dataset([element(tags::PATIENT_ID, Vr::Lo, value.clone())]);
                set.insert(DataElement::sequence(entry.tag, vec![item, Dataset::new()]));
            } else {
                set.insert(element(entry.tag, vr, value.clone()));
            }
        }
        set.insert(element(Tag::new(0x0011, 0x1001), Vr::Un, nested));
        if group_length {
            set.insert(element(Tag::new(0x0008, 0x0000), Vr::Ul, 0_u32.to_le_bytes()));
        }

        let text = Json::dataset(&set).to_json().expect("lenient never fails");
        let parsed: JsonValue = serde_json::from_str(&text).map_err(|e| {
            TestCaseError::fail(format!("{e}: {text}"))
        })?;
        let object = parsed.as_object().expect("an object");
        let expected: Vec<&DataElement<'_>> =
            set.iter().filter(|element| !element.tag.is_group_length()).collect();
        prop_assert_eq!(object.len(), expected.len());
        let mut at = 0;
        for element in expected {
            let key = key(element.tag);
            let attribute = &object[&key];
            let vr = attribute["vr"].as_str();
            prop_assert!(
                vr == Some(element.vr.code())
                    || (vr == Some("UN") && attribute.get("InlineBinary").is_some()),
                "{} {:?}: {}", key, element, text
            );
            // "vr", and at most one of "Value", "BulkDataURI" and "InlineBinary" (§F.2.2).
            prop_assert!(attribute.as_object().expect("an object").len() <= 2, "{}", text);
            // Ascending keys (§F.2.2), in the order written.
            let found = text[at..].find(&format!("\"{key}\":{{")).map(|offset| at + offset);
            prop_assert!(found.is_some(), "{} out of order in {}", key, text);
            at = found.unwrap_or_default();
        }
    }
}

/// A value left unread: `length` bytes at byte 100, in `byte_order`.
fn deferred_element(tag: Tag, vr: Vr, length: u32, byte_order: ByteOrder) -> DataElement<'static> {
    let range = ByteRange {
        offset: 100,
        length,
    };
    DataElement::new(
        tag,
        vr,
        Value::Deferred(DeferredValue { range, byte_order }),
    )
}

/// Encapsulated Pixel Data left unread, under `vr`.
fn deferred_pixels(vr: Vr) -> DataElement<'static> {
    let range = |offset, length| ByteRange { offset, length };
    DataElement::new(
        tags::PIXEL_DATA,
        vr,
        Value::DeferredEncapsulated(DeferredPixelData {
            offset_table: range(20, 0),
            fragments: vec![range(28, 6), range(42, 4)],
        }),
    )
}

/// A URI naming where the element's value is, as a callback can tell from the element.
fn uri_of(_: &[(Tag, usize)], element: &DataElement<'_>) -> Option<String> {
    match &element.value {
        Value::Deferred(value) => Some(format!("at/{}/{}", value.range.offset, value.range.length)),
        Value::DeferredEncapsulated(_) => Some(format!("pixels/{}", element.value_len())),
        _ => None,
    }
}

fn single(element: DataElement<'static>) -> Dataset<'static> {
    let mut set = Dataset::new();
    set.insert(element);
    set
}

#[test]
fn a_deferred_value_of_any_length_or_byte_order_is_offered_to_the_callback() {
    // Covers: REQ-PARSE-0013, REQ-OBJ-0013
    for (length, order) in [
        (4096, ByteOrder::LittleEndian),
        (2, ByteOrder::BigEndian),
        (0, ByteOrder::LittleEndian),
    ] {
        let set = single(deferred_element(tags::LUT_DATA, Vr::Ow, length, order));
        let text = Json::dataset(&set)
            .bulk_data(&uri_of)
            .to_json()
            .expect("a URI stands for it");
        assert_eq!(
            text,
            format!(r#"{{"00283006":{{"vr":"OW","BulkDataURI":"at/100/{length}"}}}}"#)
        );
        assert_eq!(
            Json::dataset(&set)
                .strict()
                .bulk_data(&uri_of)
                .to_json()
                .unwrap(),
            text
        );
    }
    let set = single(deferred_pixels(Vr::Ob));
    assert_eq!(
        Json::dataset(&set).bulk_data(&uri_of).to_json().unwrap(),
        r#"{"7FE00010":{"vr":"OB","BulkDataURI":"pixels/10"}}"#
    );
}

#[test]
fn a_deferred_value_no_uri_stands_for_fails_in_lenient_and_strict_mode() {
    // Covers: REQ-PARSE-0013, REQ-OBJ-0013
    let mut item = Dataset::new();
    item.insert(deferred_element(
        tags::LUT_DATA,
        Vr::Ow,
        4096,
        ByteOrder::LittleEndian,
    ));
    let set = single(DataElement::sequence(tags::VOILUT_SEQUENCE, vec![item]));
    let refuse = |_: &[(Tag, usize)], _: &DataElement<'_>| None;
    let check = |result: Result<String, JsonError>| {
        let error = result.unwrap_err();
        assert_eq!(
            error.to_string(),
            "(0028,3010)[0] > (0028,3006) OW: the value was left unread and no BulkDataURI \
             stands for it"
        );
        assert!(matches!(
            error,
            JsonError::DeferredValue { path, tag: tags::LUT_DATA, vr: Vr::Ow }
                if path == [(tags::VOILUT_SEQUENCE, 0)]
        ));
    };
    check(Json::dataset(&set).to_json());
    check(Json::dataset(&set).strict().to_json());
    check(Json::dataset(&set).bulk_data(&refuse).to_json());
    check(Json::dataset(&set).strict().bulk_data(&refuse).to_json());

    // A VR §F.2.2 allows no URI for: the callback is not asked.
    let set = single(deferred_element(
        tags::PATIENT_NAME,
        Vr::Pn,
        64,
        ByteOrder::LittleEndian,
    ));
    let asked = |_: &[(Tag, usize)], _: &DataElement<'_>| -> Option<String> {
        panic!("PN allows no BulkDataURI")
    };
    assert!(matches!(
        Json::dataset(&set).bulk_data(&asked).to_json(),
        Err(JsonError::DeferredValue {
            tag: tags::PATIENT_NAME,
            vr: Vr::Pn,
            ..
        })
    ));

    let set = single(deferred_pixels(Vr::Ow));
    assert!(matches!(
        Json::dataset(&set).to_json(),
        Err(JsonError::DeferredValue {
            tag: tags::PIXEL_DATA,
            vr: Vr::Ow,
            ..
        })
    ));
}

#[test]
fn deferred_encapsulated_pixel_data_follows_the_vr_rule_of_encapsulated() {
    // Covers: REQ-PARSE-0013, REQ-OBJ-0013
    // Not OB or OW: leniently an OB, strictly a mismatch, as for Value::Encapsulated.
    let set = single(deferred_pixels(Vr::Lo));
    assert_eq!(
        Json::dataset(&set).bulk_data(&uri_of).to_json().unwrap(),
        r#"{"7FE00010":{"vr":"OB","BulkDataURI":"pixels/10"}}"#
    );
    assert!(matches!(
        Json::dataset(&set).strict().bulk_data(&uri_of).to_json(),
        Err(JsonError::Value {
            reason: Reason::VrMismatch,
            ..
        })
    ));
    assert!(matches!(
        Json::dataset(&set).to_json(),
        Err(JsonError::DeferredValue { vr: Vr::Lo, .. })
    ));
}
