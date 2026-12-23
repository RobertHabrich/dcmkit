use crate::core::{CharacterRepertoire, Tag, Vr};
use crate::dictionary::tags;
use proptest::prelude::*;

use super::super::{Json, JsonError, Reason, write_decimal};
use super::{DecodeError, JsonDecoder, JsonKind, Malformed, SyntaxError};
use crate::object::{
    DataElement, Dataset, EncapsulatedPixelData, SpecificCharacterSet, TagPath, Value,
    parse_decimal_string, parse_integer_string,
};

fn decode(text: &str) -> Dataset<'static> {
    JsonDecoder::new()
        .dataset(text)
        .unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// The value field of `tag` in `set`.
fn field<'s>(set: &'s Dataset<'_>, tag: Tag) -> &'s [u8] {
    set.get(tag)
        .and_then(DataElement::value_bytes)
        .unwrap_or_else(|| panic!("{tag} has no byte value"))
}

/// The value field of the one attribute `{"<key>": attribute}` decodes to.
fn one(tag: Tag, attribute: &str) -> Vec<u8> {
    let text = format!("{{\"{}\":{attribute}}}", key(tag));
    field(&decode(&text), tag).to_vec()
}

fn key(tag: Tag) -> String {
    format!("{:04X}{:04X}", tag.group, tag.element)
}

/// The model error of `text`: the path, the tag, and the reason.
fn invalid(text: &str) -> (Vec<(Tag, usize)>, Option<Tag>, Malformed) {
    match JsonDecoder::new().dataset(text) {
        Err(DecodeError::Invalid {
            result: None,
            path,
            tag,
            reason,
            ..
        }) => (path, tag, reason),
        other => panic!("expected a model error for {text}, got {other:?}"),
    }
}

/// The reason `{"<key>": attribute}` is not the model.
fn reason(tag: Tag, attribute: &str) -> Malformed {
    let text = format!("{{\"{}\":{attribute}}}", key(tag));
    let (path, at, reason) = invalid(&text);
    assert!(path.is_empty());
    assert_eq!(at, Some(tag), "{text}");
    reason
}

/// The syntax error of `text`: line, column, reason.
fn syntax(text: &str) -> (usize, usize, SyntaxError) {
    match JsonDecoder::new().dataset(text) {
        Err(DecodeError::Syntax {
            line,
            column,
            reason,
        }) => (line, column, reason),
        other => panic!("expected a syntax error for {text:?}, got {other:?}"),
    }
}

fn wrong(at: &'static str, index: Option<usize>, found: JsonKind) -> impl Fn(&Malformed) -> bool {
    move |reason| {
        matches!(reason, Malformed::WrongType { at: a, index: i, found: f, .. }
            if *a == at && *i == index && *f == found)
    }
}

#[test]
fn strings_are_joined_with_backslashes_and_padded() {
    // Covers: REQ-OBJ-0015
    assert_eq!(
        one(
            tags::IMAGE_TYPE,
            r#"{"vr":"CS","Value":["ORIGINAL","PRIMARY"]}"#
        ),
        b"ORIGINAL\\PRIMARY"
    );
    assert_eq!(
        one(
            tags::IMAGE_TYPE,
            r#"{"vr":"CS","Value":["A",null,"",  "B"]}"#
        ),
        b"A\\\\\\B ",
        "null and the empty string are empty values"
    );
    assert_eq!(
        one(tags::SOP_INSTANCE_UID, r#"{"vr":"UI","Value":["1.2.3"]}"#),
        b"1.2.3\0",
        "UI pads with NUL"
    );
    assert_eq!(
        one(tags::INSTITUTION_NAME, r#"{"vr":"LO","Value":[" a b "]}"#),
        b" a b  ",
        "spaces are kept as written"
    );
    assert_eq!(
        one(
            tags::PATIENT_COMMENTS,
            r#"{"vr":"LT","Value":["C:\\dir\\file"]}"#
        ),
        b"C:\\dir\\file ",
        "LT is single-valued and may hold a backslash"
    );
    assert_eq!(
        one(tags::RETRIEVE_URL, r#"{"vr":"UR","Value":["http://a/b"]}"#),
        b"http://a/b"
    );
    assert_eq!(
        one(tags::IMAGE_TYPE, r#"{"vr":"CS","Value":[null]}"#),
        b"",
        "one empty value"
    );
}

#[test]
fn a_value_holding_the_delimiter_or_too_many_single_values_is_malformed() {
    // Covers: REQ-OBJ-0015
    assert_eq!(
        reason(
            tags::INSTITUTION_NAME,
            r#"{"vr":"LO","Value":["a","b\\c"]}"#
        ),
        Malformed::Backslash { index: 1 }
    );
    assert_eq!(
        reason(tags::PATIENT_COMMENTS, r#"{"vr":"LT","Value":["a","b"]}"#),
        Malformed::NotSingleValued { count: 2 }
    );
    assert_eq!(
        reason(tags::RETRIEVE_URL, r#"{"vr":"UR","Value":["a",null]}"#),
        Malformed::NotSingleValued { count: 2 }
    );
    // Under JIS X 0201 the yen sign is 05/12.
    let text =
        r#"{"00080005":{"vr":"CS","Value":["ISO_IR 13"]},"00080080":{"vr":"LO","Value":["A¥B"]}}"#;
    assert_eq!(
        invalid(text),
        (
            vec![],
            Some(tags::INSTITUTION_NAME),
            Malformed::Backslash { index: 0 }
        )
    );
    let text =
        r#"{"00080005":{"vr":"CS","Value":["ISO_IR 13"]},"00104000":{"vr":"LT","Value":["A¥B"]}}"#;
    assert_eq!(field(&decode(text), tags::PATIENT_COMMENTS), b"A\\B ");
}

#[test]
fn string_values_must_be_strings_or_null() {
    // Covers: REQ-OBJ-0015
    let r = reason(tags::INSTITUTION_NAME, r#"{"vr":"LO","Value":["a",1]}"#);
    assert!(wrong("Value", Some(1), JsonKind::Number)(&r), "{r:?}");
    let r = reason(tags::INSTITUTION_NAME, r#"{"vr":"LO","Value":[["a"]]}"#);
    assert!(wrong("Value", Some(0), JsonKind::Array)(&r), "{r:?}");
    let r = reason(tags::INSTITUTION_NAME, r#"{"vr":"LO","Value":"a"}"#);
    assert!(wrong("Value", None, JsonKind::String)(&r), "{r:?}");
    let r = reason(tags::INSTITUTION_NAME, r#"{"vr":"LO","Value":[true]}"#);
    assert!(wrong("Value", Some(0), JsonKind::Boolean)(&r), "{r:?}");
}

#[test]
fn decimal_and_integer_strings_keep_the_text_of_their_numbers() {
    // Covers: REQ-OBJ-0015
    assert_eq!(
        one(
            tags::PIXEL_SPACING,
            r#"{"vr":"DS","Value":[1.50E+02,0.5,-0]}"#
        ),
        b"1.50E+02\\0.5\\-0 ",
        "the lexeme, not a float's rendering"
    );
    assert_eq!(
        one(
            tags::PIXEL_SPACING,
            r#"{"vr":"DS","Value":[0.1000000000000000055511151231257827]}"#
        ),
        b"0.1000000000000000055511151231257827",
        "no digit lost"
    );
    assert_eq!(
        one(
            tags::PIXEL_SPACING,
            r#"{"vr":"DS","Value":["n/a",null," 1.5"]}"#
        ),
        b"n/a\\\\ 1.5 ",
        "strings as written"
    );
    assert_eq!(
        one(
            tags::REFERENCED_FRAME_NUMBER,
            r#"{"vr":"IS","Value":[4,"+005",942]}"#
        ),
        b"4\\+005\\942"
    );
    let r = reason(tags::PIXEL_SPACING, r#"{"vr":"DS","Value":[{}]}"#);
    assert!(wrong("Value", Some(0), JsonKind::Object)(&r), "{r:?}");
}

#[test]
fn binary_integers_are_in_range_and_little_endian() {
    // Covers: REQ-OBJ-0015
    assert_eq!(
        one(tags::ROWS, r#"{"vr":"US","Value":[512,0,65535]}"#),
        [0x00, 0x02, 0, 0, 0xFF, 0xFF]
    );
    assert_eq!(
        one(tags::TAG_ANGLE_SECOND_AXIS, r#"{"vr":"SS","Value":[-2]}"#),
        (-2_i16).to_le_bytes()
    );
    assert_eq!(
        one(
            tags::INTEGER_NUMERIC_VALUE,
            r#"{"vr":"SL","Value":[-2147483648]}"#
        ),
        i32::MIN.to_le_bytes()
    );
    assert_eq!(
        one(
            tags::RTV_FLOW_RTP_SAMPLING_RATE,
            r#"{"vr":"UL","Value":[4294967295]}"#
        ),
        u32::MAX.to_le_bytes()
    );
    assert_eq!(
        reason(tags::ROWS, r#"{"vr":"US","Value":[65536]}"#),
        Malformed::OutOfRange { index: 0 }
    );
    assert_eq!(
        reason(tags::ROWS, r#"{"vr":"US","Value":[1,-1]}"#),
        Malformed::OutOfRange { index: 1 }
    );
    assert_eq!(
        reason(
            tags::ROWS,
            r#"{"vr":"US","Value":[99999999999999999999999999999999999999999]}"#
        ),
        Malformed::OutOfRange { index: 0 }
    );
    assert_eq!(
        reason(tags::ROWS, r#"{"vr":"US","Value":[1.5]}"#),
        Malformed::NotAnInteger { index: 0 }
    );
    assert_eq!(
        reason(tags::ROWS, r#"{"vr":"US","Value":[1e2]}"#),
        Malformed::NotAnInteger { index: 0 }
    );
    let r = reason(tags::ROWS, r#"{"vr":"US","Value":["512"]}"#);
    assert!(wrong("Value", Some(0), JsonKind::String)(&r), "{r:?}");
    let r = reason(tags::ROWS, r#"{"vr":"US","Value":[null]}"#);
    assert!(wrong("Value", Some(0), JsonKind::Null)(&r), "{r:?}");
}

#[test]
fn very_long_integers_are_exact_as_strings_or_numbers() {
    // Covers: REQ-OBJ-0015
    assert_eq!(
        one(
            tags::SELECTOR_SV_VALUE,
            r#"{"vr":"SV","Value":["-9223372036854775808",9223372036854775807]}"#
        ),
        [i64::MIN.to_le_bytes(), i64::MAX.to_le_bytes()].concat()
    );
    assert_eq!(
        one(
            tags::FILE_OFFSET_IN_CONTAINER,
            r#"{"vr":"UV","Value":["18446744073709551615",9007199254740993]}"#
        ),
        [
            u64::MAX.to_le_bytes(),
            9_007_199_254_740_993_u64.to_le_bytes()
        ]
        .concat(),
        "beyond 2^53, no f64 in between"
    );
    assert_eq!(
        reason(
            tags::FILE_OFFSET_IN_CONTAINER,
            r#"{"vr":"UV","Value":["-1"]}"#
        ),
        Malformed::OutOfRange { index: 0 }
    );
    assert_eq!(
        reason(
            tags::SELECTOR_SV_VALUE,
            r#"{"vr":"SV","Value":["9223372036854775808"]}"#
        ),
        Malformed::OutOfRange { index: 0 }
    );
    assert_eq!(
        reason(tags::SELECTOR_SV_VALUE, r#"{"vr":"SV","Value":["+1"]}"#),
        Malformed::NotAnInteger { index: 0 }
    );
    assert_eq!(
        reason(tags::SELECTOR_SV_VALUE, r#"{"vr":"SV","Value":[" 1"]}"#),
        Malformed::NotAnInteger { index: 0 }
    );
}

#[test]
fn floats_are_the_nearest_value_and_the_strings_of_nan_and_the_infinities() {
    // Covers: REQ-OBJ-0015
    let bytes = one(
        tags::EXAMINED_BODY_THICKNESS,
        r#"{"vr":"FL","Value":[0.1,"NaN","Infinity","-Infinity",-0,1e-50]}"#,
    );
    let values: Vec<f32> = bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes(chunk.try_into().unwrap()))
        .collect();
    assert_eq!(
        values[0].to_bits(),
        0.1_f32.to_bits(),
        "rounded once, to f32"
    );
    assert!(values[1].is_nan());
    assert_eq!(values[2].to_bits(), f32::INFINITY.to_bits());
    assert_eq!(values[3].to_bits(), f32::NEG_INFINITY.to_bits());
    assert_eq!(values[4].to_bits(), (-0.0_f32).to_bits());
    assert_eq!(values[5].to_bits(), 0, "underflow rounds to zero");
    assert_eq!(
        one(
            tags::TIME_RANGE,
            r#"{"vr":"FD","Value":[1.7976931348623157e308]}"#
        ),
        f64::MAX.to_le_bytes()
    );
    assert_eq!(
        reason(
            tags::EXAMINED_BODY_THICKNESS,
            r#"{"vr":"FL","Value":[1e39]}"#
        ),
        Malformed::OutOfRange { index: 0 }
    );
    assert_eq!(
        reason(tags::TIME_RANGE, r#"{"vr":"FD","Value":[1,-1e309]}"#),
        Malformed::OutOfRange { index: 1 }
    );
    let r = reason(tags::TIME_RANGE, r#"{"vr":"FD","Value":["nan"]}"#);
    assert!(wrong("Value", Some(0), JsonKind::String)(&r), "{r:?}");
    let r = reason(tags::TIME_RANGE, r#"{"vr":"FD","Value":["1.5"]}"#);
    assert!(wrong("Value", Some(0), JsonKind::String)(&r), "{r:?}");
}

#[test]
fn attribute_tags_are_eight_uppercase_hex_digits() {
    // Covers: REQ-OBJ-0015
    assert_eq!(
        one(
            tags::DIMENSION_INDEX_POINTER,
            r#"{"vr":"AT","Value":["0020000D","7FE00010"]}"#
        ),
        [0x20, 0x00, 0x0D, 0x00, 0xE0, 0x7F, 0x10, 0x00]
    );
    for bad in ["0020000d", "0020000", "(0020,000D)", "0020000DD", ""] {
        let attribute = format!(r#"{{"vr":"AT","Value":["7FE00010","{bad}"]}}"#);
        assert_eq!(
            reason(tags::DIMENSION_INDEX_POINTER, &attribute),
            Malformed::BadAttributeTag { index: 1 },
            "{bad}"
        );
    }
}

#[test]
fn person_names_join_their_groups_dropping_empty_ones_at_the_end() {
    // Covers: REQ-OBJ-0015
    let utf8 = |attribute: &str| {
        let text = format!(
            r#"{{"00080005":{{"vr":"CS","Value":["ISO_IR 192"]}},"00100010":{attribute}}}"#
        );
        field(&decode(&text), tags::PATIENT_NAME).to_vec()
    };
    assert_eq!(
        utf8(
            r#"{"vr":"PN","Value":[{"Alphabetic":"Yamada^Tarou","Ideographic":"山田^太郎","Phonetic":"やまだ^たろう"}]}"#
        ),
        "Yamada^Tarou=山田^太郎=やまだ^たろう".as_bytes()
    );
    assert_eq!(
        utf8(r#"{"vr":"PN","Value":[{"Ideographic":"山田"}]}"#),
        "=山田 ".as_bytes(),
        "an empty group before one that is not stays"
    );
    assert_eq!(
        utf8(r#"{"vr":"PN","Value":[{"Alphabetic":"A","Ideographic":"","Phonetic":""}]}"#),
        b"A ",
        "empty groups at the end are left out"
    );
    assert_eq!(
        utf8(r#"{"vr":"PN","Value":[null,{},{"Alphabetic":"B"}]}"#),
        b"\\\\B ",
        "null and an object without groups are empty values"
    );
    assert_eq!(
        utf8(r#"{"vr":"PN","Value":[{"Alphabetic":"A","Phonetic":"C=D=E"}]}"#),
        b"A==C=D=E",
        "Phonetic may carry the groups beyond the third, as the encoder writes them"
    );
    assert_eq!(
        reason(
            tags::PATIENT_NAME,
            r#"{"vr":"PN","Value":[{"Alphabetic":"A=B"}]}"#
        ),
        Malformed::GroupDelimiter { index: 0 }
    );
    assert_eq!(
        reason(
            tags::PATIENT_NAME,
            r#"{"vr":"PN","Value":[null,{"Ideographic":"=B"}]}"#
        ),
        Malformed::GroupDelimiter { index: 1 }
    );
    assert_eq!(
        reason(
            tags::PATIENT_NAME,
            r#"{"vr":"PN","Value":[{"alphabetic":"A"}]}"#
        ),
        Malformed::UnknownPersonNameGroup {
            index: 0,
            name: "alphabetic".into()
        }
    );
    assert_eq!(
        reason(
            tags::PATIENT_NAME,
            r#"{"vr":"PN","Value":[{"Alphabetic":"A","Alphabetic":"B"}]}"#
        ),
        Malformed::DuplicateMember {
            name: "Alphabetic".into()
        }
    );
    let r = reason(
        tags::PATIENT_NAME,
        r#"{"vr":"PN","Value":[{"Ideographic":["A"]}]}"#,
    );
    assert!(wrong("Ideographic", Some(0), JsonKind::Array)(&r), "{r:?}");
    let r = reason(tags::PATIENT_NAME, r#"{"vr":"PN","Value":["DOE^JOHN"]}"#);
    assert!(wrong("Value", Some(0), JsonKind::String)(&r), "{r:?}");
}

#[test]
fn sequences_hold_their_items_in_order_with_empty_ones() {
    // Covers: REQ-OBJ-0015
    let set = decode(
        r#"{"00081140":{"vr":"SQ","Value":[{"00081155":{"vr":"UI","Value":["1.2"]}},{}]},"00101002":{"vr":"SQ"}}"#,
    );
    let items = set
        .get(tags::REFERENCED_IMAGE_SEQUENCE)
        .and_then(DataElement::items)
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        field(&items[0], tags::REFERENCED_SOP_INSTANCE_UID),
        b"1.2\0"
    );
    assert!(items[1].is_empty());
    let empty = set.get(tags::OTHER_PATIENT_I_DS_SEQUENCE).unwrap();
    assert_eq!(empty.vr, Vr::Sq);
    assert_eq!(
        empty.items(),
        Some(&[][..]),
        "an empty sequence, not a byte value"
    );

    let r = reason(
        tags::REFERENCED_IMAGE_SEQUENCE,
        r#"{"vr":"SQ","Value":[{},null]}"#,
    );
    assert!(wrong("Value", Some(1), JsonKind::Null)(&r), "{r:?}");
}

#[test]
fn an_attribute_without_a_value_member_is_empty() {
    // Covers: REQ-OBJ-0015
    let set = decode(r#"{"00100010":{"vr":"PN"},"00280010":{"vr":"US"},"7FE00010":{"vr":"OB"}}"#);
    for tag in [tags::PATIENT_NAME, tags::ROWS, tags::PIXEL_DATA] {
        assert_eq!(field(&set, tag), b"", "{tag}");
    }
    assert_eq!(set.get(tags::ROWS).unwrap().vr, Vr::Us);
}

#[test]
fn an_empty_value_member_is_malformed() {
    // Covers: REQ-OBJ-0015
    for (vr, member) in [
        ("LO", "\"Value\":[]"),
        ("SQ", "\"Value\":[]"),
        ("US", "\"Value\":[]"),
    ] {
        assert_eq!(
            reason(tags::PATIENT_ID, &format!(r#"{{"vr":"{vr}",{member}}}"#)),
            Malformed::EmptyValue { member: "Value" },
            "{vr}"
        );
    }
    assert_eq!(
        reason(tags::PIXEL_DATA, r#"{"vr":"OB","InlineBinary":""}"#),
        Malformed::EmptyValue {
            member: "InlineBinary"
        }
    );
}

#[test]
fn inline_binary_is_padded_base64() {
    // Covers: REQ-OBJ-0015
    // RFC 4648 §10.
    for (text, bytes) in [
        ("Zg==", &b"f"[..]),
        ("Zm8=", b"fo"),
        ("Zm9v", b"foo"),
        ("Zm9vYg==", b"foob"),
        ("Zm9vYmE=", b"fooba"),
        ("Zm9vYmFy", b"foobar"),
        ("+/+/", b"\xFB\xFF\xBF"),
    ] {
        assert_eq!(
            one(
                tags::SELECTOR_UN_VALUE,
                &format!(r#"{{"vr":"UN","InlineBinary":"{text}"}}"#)
            ),
            bytes,
            "{text}"
        );
    }
    for (text, offset) in [
        ("Zg", 2),
        ("Zg=", 3),
        ("Zh==", 1),
        ("Zm9=", 2),
        ("Z===", 1),
        ("Zg==Zg==", 2),
        ("Zm 9", 2),
        ("Zm-v", 2),
        ("Zm9v\n", 5),
    ] {
        let attribute = format!(
            r#"{{"vr":"OB","InlineBinary":"{}"}}"#,
            text.replace('\n', "\\n")
        );
        assert_eq!(
            reason(tags::FILE_META_INFORMATION_VERSION, &attribute),
            Malformed::Base64 { offset },
            "{text:?}"
        );
    }
}

#[test]
fn inline_binary_under_any_vr_but_sq_is_the_value_field_as_is() {
    // Covers: REQ-OBJ-0015
    // Beyond §F.2.2, the inverse of `Json::lossless`: the value field as it is, with no
    // character set translation and no padding added, whatever the data set's character set.
    for charset in ["", r#""00080005":{"vr":"CS","Value":["ISO_IR 192"]},"#] {
        for (vr, tag, bytes) in [
            ("LO", tags::PATIENT_ID, &b"ID\xFC"[..]),
            ("CS", tags::BODY_PART_EXAMINED, b"F\xFCSS"),
            ("PN", tags::PATIENT_NAME, b"DOE^J="),
            ("LT", tags::IMAGE_COMMENTS, b"\x1B$B;3ED\x1B(B"),
            ("DS", tags::SLICE_THICKNESS, b"1.5\xFF"),
            (
                "UL",
                tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
                b"\x01\x00",
            ),
            (
                "AT",
                tags::FRAME_INCREMENT_POINTER,
                b"\x10\x00\x10\x00\x20\x00",
            ),
            ("FD", tags::TIME_RANGE, b"\x00"),
        ] {
            let text = format!(
                r#"{{{charset}"{}":{{"vr":"{vr}","InlineBinary":"{}"}}}}"#,
                key(tag),
                base64(bytes)
            );
            let set = decode(&text);
            let element = set.get(tag).expect("decoded");
            assert_eq!(element.vr.code(), vr, "{text}");
            assert_eq!(element.value_bytes(), Some(bytes), "{text}");
        }
    }
    // Inside an item, with the path in an error.
    let text = format!(
        r#"{{"00081140":{{"vr":"SQ","Value":[{{"00100010":{{"vr":"PN","InlineBinary":"{}"}}}}]}}}}"#,
        base64(b"=")
    );
    let set = decode(&text);
    let items = set
        .get(tags::REFERENCED_IMAGE_SEQUENCE)
        .and_then(DataElement::items)
        .expect("items");
    assert_eq!(field(&items[0], tags::PATIENT_NAME), b"=");
    assert_eq!(
        invalid(
            r#"{"00081140":{"vr":"SQ","Value":[{"00100010":{"vr":"PN","InlineBinary":"*"}}]}}"#
        ),
        (
            vec![(tags::REFERENCED_IMAGE_SEQUENCE, 0)],
            Some(tags::PATIENT_NAME),
            Malformed::Base64 { offset: 1 }
        )
    );
    // Never under SQ, whose value is items.
    assert_eq!(
        reason(
            tags::REFERENCED_IMAGE_SEQUENCE,
            r#"{"vr":"SQ","InlineBinary":"AQI="}"#
        ),
        Malformed::NotAllowed {
            member: "InlineBinary",
            vr: Vr::Sq
        }
    );
}

#[test]
fn an_item_encoded_on_its_own_loses_the_character_set_it_inherited() {
    // Covers: REQ-OBJ-0015
    // The one exception to the decoding being the inverse of the encoding: the JSON of an item
    // does not hold the Specific Character Set its enclosing data set declared, so its text is
    // encoded in the default repertoire.
    let mut item = Dataset::inheriting(SpecificCharacterSet::IsoIr100);
    item.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"M\xFCller".to_vec(),
    ));
    let text = Json::dataset(&item).to_json().expect("lenient");
    assert_eq!(
        text,
        r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"Müller"}]}}"#
    );
    match JsonDecoder::new().dataset(&text) {
        Err(DecodeError::Invalid {
            tag: Some(tags::PATIENT_NAME),
            reason: Malformed::Unencodable { index: 0, .. },
            ..
        }) => {}
        other => panic!("expected Unencodable, got {other:?}"),
    }
}

/// Encodes `set` (lossless or not), decodes it, and checks that it encodes to the same text
/// again; returns the text and the decoded data set.
fn trip(set: &Dataset<'_>, lossless: bool) -> (String, Dataset<'static>) {
    let encode = |set: &Dataset<'_>| {
        let json = Json::dataset(set);
        let json = if lossless { json.lossless() } else { json };
        json.to_json().expect("lenient never fails")
    };
    let text = encode(set);
    let decoded = JsonDecoder::new()
        .dataset(&text)
        .unwrap_or_else(|e| panic!("{e}: {text}"));
    assert_eq!(encode(&decoded), text, "the fixpoint");
    (text, decoded)
}

#[test]
fn values_the_model_cannot_carry_come_back_as_un_or_lossless_under_their_vr() {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::PATIENT_ID,
        Vr::Lo,
        b"K\xF6ln".to_vec(),
    ));
    item.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"=\\=".to_vec(),
    ));
    let mut set = Dataset::new();
    for (tag, vr, bytes) in [
        (tags::SPECIFIC_CHARACTER_SET, Vr::Cs, &b"ISO_IR 192"[..]),
        (tags::BODY_PART_EXAMINED, Vr::Cs, b"F\xFCSS "),
        (tags::INSTITUTION_NAME, Vr::Lo, b"A\xC3"),
        (tags::IMAGE_COMMENTS, Vr::Lt, b"\xFF\xFE"),
        (tags::PATIENT_NAME, Vr::Pn, b"DOE^J="),
        (tags::OTHER_PATIENT_NAMES, Vr::Pn, b"=\\DOE "),
        (
            tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
            Vr::Ul,
            b"\x01\x00",
        ),
        (Tag::new(0x0009, 0x0010), Vr::Lo, b"ACME"),
        (
            Tag::new(0x0009, 0x1001),
            Vr::Ul,
            b"\x01\x00\x00\x00\x02\x00",
        ),
    ] {
        set.insert(DataElement::bytes(tag, vr, bytes.to_vec()));
    }
    set.insert(DataElement::sequence(
        tags::REFERENCED_PATIENT_SEQUENCE,
        vec![item],
    ));
    // Item, PN `=\=` excepted: it has no value by default.
    let undecodable = [
        tags::BODY_PART_EXAMINED,
        tags::INSTITUTION_NAME,
        tags::IMAGE_COMMENTS,
        tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
        Tag::new(0x0009, 0x1001),
    ];

    // By default: UN, the value field kept.
    let (_, decoded) = trip(&set, false);
    for tag in undecodable {
        let element = decoded.get(tag).expect("came back");
        assert_eq!(element.vr, Vr::Un, "{tag}");
        assert_eq!(
            element.value_bytes(),
            set.get(tag).and_then(DataElement::value_bytes)
        );
    }
    let items = decoded
        .get(tags::REFERENCED_PATIENT_SEQUENCE)
        .and_then(DataElement::items)
        .expect("items");
    assert_eq!(items[0].get(tags::PATIENT_ID).map(|e| e.vr), Some(Vr::Un));
    assert_eq!(field(&items[0], tags::PATIENT_ID), b"K\xF6ln");
    assert_eq!(field(&items[0], tags::PATIENT_NAME), b"");
    assert_eq!(field(&decoded, tags::PATIENT_NAME), b"DOE^J ");

    // Lossless: the same data set, byte for byte.
    let (text, decoded) = trip(&set, true);
    assert_eq!(decoded, set, "{text}");
}

/// The value field of encapsulated Pixel Data: offset table, fragments, delimiter.
fn item_stream(offsets: &[u32], fragments: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut item = |tag: Tag, content: &[u8]| {
        bytes.extend_from_slice(&tag.group.to_le_bytes());
        bytes.extend_from_slice(&tag.element.to_le_bytes());
        bytes.extend_from_slice(&u32::try_from(content.len()).unwrap().to_le_bytes());
        bytes.extend_from_slice(content);
    };
    let table: Vec<u8> = offsets.iter().flat_map(|o| o.to_le_bytes()).collect();
    item(tags::ITEM, &table);
    for fragment in fragments {
        item(tags::ITEM, fragment);
    }
    item(tags::SEQUENCE_DELIMITATION_ITEM, &[]);
    bytes
}

fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut encoder = super::super::Base64::default();
    encoder.feed(bytes, &mut text).unwrap();
    encoder.finish(&mut text).unwrap();
    text
}

#[test]
fn pixel_data_that_is_an_item_stream_is_encapsulated() {
    // Covers: REQ-OBJ-0015
    let stream = item_stream(&[0, 18], &[b"abcdefghij", b"xyz"]);
    let set = decode(&format!(
        r#"{{"7FE00010":{{"vr":"OB","InlineBinary":"{}"}}}}"#,
        base64(&stream)
    ));
    assert_eq!(
        set.get(tags::PIXEL_DATA).unwrap().value,
        Value::Encapsulated(EncapsulatedPixelData::new(
            vec![0, 18],
            [&b"abcdefghij"[..], b"xyz"]
        ))
    );
    let empty = item_stream(&[], &[]);
    let set = decode(&format!(
        r#"{{"7FE00010":{{"vr":"OW","InlineBinary":"{}"}}}}"#,
        base64(&empty)
    ));
    assert_eq!(
        set.get(tags::PIXEL_DATA).unwrap().value,
        Value::Encapsulated(EncapsulatedPixelData::default()),
        "OW too, and no fragments"
    );

    // Anything else is native.
    let mut trailing = stream.clone();
    trailing.push(0);
    let mut odd_table = item_stream(&[], &[b"ab"]);
    odd_table[4] = 2; // a table of two bytes: the fragment item's tag is in it
    let mut undefined = item_stream(&[], &[b"ab"]);
    undefined[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut delimiter_length = item_stream(&[], &[]);
    let at = delimiter_length.len() - 4;
    delimiter_length[at] = 1;
    for (name, bytes, vr, key) in [
        ("bytes after the delimiter", &trailing, "OB", "7FE00010"),
        (
            "a table not of 32-bit offsets",
            &odd_table,
            "OB",
            "7FE00010",
        ),
        (
            "a fragment of undefined length",
            &undefined,
            "OB",
            "7FE00010",
        ),
        (
            "a delimiter with a length",
            &delimiter_length,
            "OB",
            "7FE00010",
        ),
        (
            "truncated",
            &stream[..stream.len() - 1].to_vec(),
            "OB",
            "7FE00010",
        ),
        ("UN", &stream, "UN", "7FE00010"),
        ("another tag", &stream, "OB", "00420011"),
    ] {
        let text = format!(
            r#"{{"{key}":{{"vr":"{vr}","InlineBinary":"{}"}}}}"#,
            base64(bytes)
        );
        let set = decode(&text);
        let element = set.iter().next().unwrap();
        assert_eq!(element.value_bytes(), Some(&bytes[..]), "{name}");
    }
}

#[test]
fn bulk_data_uris_are_resolved_with_the_item_path() {
    // Covers: REQ-OBJ-0015
    let text = r#"{"00104000":{"vr":"LT","BulkDataURI":"text"},"00283010":{"vr":"SQ","Value":[{},{"00283006":{"vr":"OW","BulkDataURI":"lut"}}]},"7FE00010":{"vr":"OB","BulkDataURI":"pixels"}}"#;
    let stream = item_stream(&[], &[b"jpeg"]);
    let calls = std::cell::RefCell::new(Vec::new());
    let resolver = |path: &[(Tag, usize)], tag: Tag, vr: Vr, uri: &str| {
        calls
            .borrow_mut()
            .push((path.to_vec(), tag, vr, uri.to_owned()));
        match uri {
            "lut" => Ok(vec![1, 0, 2, 0]),
            "text" => Ok(b"C:\\dir".to_vec()),
            "pixels" => Ok(stream.clone()),
            _ => Err("unknown".into()),
        }
    };
    let set = JsonDecoder::new()
        .bulk_data(&resolver)
        .dataset(text)
        .unwrap();
    assert_eq!(
        calls.into_inner(),
        [
            (vec![], tags::PATIENT_COMMENTS, Vr::Lt, "text".to_owned()),
            (
                vec![(tags::VOILUT_SEQUENCE, 1)],
                tags::LUT_DATA,
                Vr::Ow,
                "lut".to_owned()
            ),
            (vec![], tags::PIXEL_DATA, Vr::Ob, "pixels".to_owned()),
        ]
    );
    let lut = set
        .get_path(&TagPath::from_element_path(
            &[(tags::VOILUT_SEQUENCE, 1)],
            tags::LUT_DATA,
        ))
        .unwrap();
    assert_eq!(lut.value_bytes(), Some(&[1, 0, 2, 0][..]));
    assert_eq!(
        field(&set, tags::PATIENT_COMMENTS),
        b"C:\\dir",
        "LT keeps its backslash"
    );
    assert!(matches!(
        set.get(tags::PIXEL_DATA).unwrap().value,
        Value::Encapsulated(_)
    ));

    // Without a resolver, or when it fails.
    let text = r#"{"00283010":{"vr":"SQ","Value":[{"00283006":{"vr":"OW","BulkDataURI":"lut"}}]}}"#;
    match JsonDecoder::new().dataset(text) {
        Err(error @ DecodeError::UnresolvedBulkData { .. }) => {
            assert_eq!(
                error.to_string(),
                r#"(0028,3010)[0] > (0028,3006): no resolver for the BulkDataURI "lut" at line 1, column 70"#
            );
        }
        other => panic!("{other:?}"),
    }
    let failing = |_: &[(Tag, usize)], _: Tag, _: Vr, _: &str| Err("gone".into());
    match JsonDecoder::new().bulk_data(&failing).dataset(text) {
        Err(DecodeError::BulkData {
            result: None,
            path,
            tag,
            uri,
            source,
            line,
            column,
        }) => {
            assert_eq!((line, column), (1, 70));
            assert_eq!(path, [(tags::VOILUT_SEQUENCE, 0)]);
            assert_eq!(tag, tags::LUT_DATA);
            assert_eq!(uri, "lut");
            assert_eq!(source.to_string(), "gone");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn bulk_data_of_character_set_dependent_vrs_is_utf_8_encoded_like_values() {
    // Covers: REQ-OBJ-0015
    let resolve = |text: &str, bytes: &'static [u8]| {
        let resolver = move |_: &[(Tag, usize)], _: Tag, _: Vr, _: &str| Ok(bytes.to_vec());
        JsonDecoder::new().bulk_data(&resolver).dataset(text)
    };
    let latin1 = r#"{"00080005":{"vr":"CS","Value":["ISO_IR 100"]},"00104000":{"vr":"LT","BulkDataURI":"x"}}"#;
    let set = resolve(latin1, "Müller\\ü".as_bytes()).unwrap();
    assert_eq!(
        field(&set, tags::PATIENT_COMMENTS),
        b"M\xFCller\\\xFC",
        "UTF-8 in, ISO 8859-1 out; LT keeps the backslash"
    );
    let uc = r#"{"00080005":{"vr":"CS","Value":["ISO_IR 100"]},"00080119":{"vr":"UC","BulkDataURI":"x"}}"#;
    let set = resolve(uc, "Ä\\B".as_bytes()).unwrap();
    assert_eq!(
        field(&set, tags::LONG_CODE_VALUE),
        b"\xC4\\B ",
        "UC split into values on the backslash"
    );
    assert!(matches!(
        resolve(latin1, b"M\xFCller"),
        Err(DecodeError::Invalid {
            reason: Malformed::BulkDataNotUtf8 { offset: 1 },
            ..
        })
    ));
    assert!(matches!(
        resolve(latin1, "山".as_bytes()),
        Err(DecodeError::Invalid {
            reason: Malformed::Unencodable {
                index: 0,
                offset: 0
            },
            ..
        })
    ));
    // Other VRs: the value field as given.
    let ds = r#"{"00080005":{"vr":"CS","Value":["ISO_IR 100"]},"00280030":{"vr":"DS","BulkDataURI":"x"}}"#;
    assert_eq!(
        field(&resolve(ds, b"1.5\\2").unwrap(), tags::PIXEL_SPACING),
        b"1.5\\2"
    );
    let un = r#"{"0072006D":{"vr":"UN","BulkDataURI":"x"}}"#;
    assert_eq!(
        field(&resolve(un, b"M\xFC").unwrap(), tags::SELECTOR_UN_VALUE),
        b"M\xFC",
        "UN: the source bytes"
    );
}

#[test]
fn value_members_are_those_the_vr_allows() {
    // Covers: REQ-OBJ-0015
    for (vr, member) in [
        ("PN", "BulkDataURI"),
        ("SQ", "BulkDataURI"),
        ("UI", "BulkDataURI"),
        ("AT", "BulkDataURI"),
        ("LO", "BulkDataURI"),
        ("SQ", "InlineBinary"),
    ] {
        let attribute = format!(r#"{{"vr":"{vr}","{member}":"AAAA"}}"#);
        assert!(
            matches!(
                reason(tags::PATIENT_ID, &attribute),
                Malformed::NotAllowed { member: m, vr: v } if m == member && v.code() == vr
            ),
            "{attribute}"
        );
    }
    for vr in ["OB", "OD", "OF", "OL", "OV", "OW", "UN"] {
        let attribute = format!(r#"{{"vr":"{vr}","Value":["AAAA"]}}"#);
        assert!(
            matches!(
                reason(tags::PATIENT_ID, &attribute),
                Malformed::NotAllowed {
                    member: "Value",
                    ..
                }
            ),
            "{attribute}"
        );
    }
    assert_eq!(
        reason(
            tags::PIXEL_DATA,
            r#"{"vr":"OB","InlineBinary":"AAAA","BulkDataURI":"x"}"#
        ),
        Malformed::ConflictingValues
    );
    assert_eq!(
        reason(
            tags::PATIENT_ID,
            r#"{"vr":"LO","Value":["a"],"BulkDataURI":"x"}"#
        ),
        Malformed::ConflictingValues
    );
    assert_eq!(
        reason(
            tags::PATIENT_ID,
            r#"{"vr":"LO","Value":["a"],"InlineBinary":"AAAA"}"#
        ),
        Malformed::ConflictingValues
    );
    let r = reason(tags::PIXEL_DATA, r#"{"vr":"OB","InlineBinary":["AAAA"]}"#);
    assert!(wrong("InlineBinary", None, JsonKind::Array)(&r), "{r:?}");
    let r = reason(tags::PATIENT_ID, r#"{"vr":"LO","InlineBinary":7}"#);
    assert!(wrong("InlineBinary", None, JsonKind::Number)(&r), "{r:?}");
    let r = reason(tags::PIXEL_DATA, r#"{"vr":"OB","BulkDataURI":null}"#);
    assert!(wrong("BulkDataURI", None, JsonKind::Null)(&r), "{r:?}");
}

#[test]
fn attribute_objects_have_a_known_vr_and_known_members_once() {
    // Covers: REQ-OBJ-0015
    assert_eq!(
        reason(tags::PATIENT_ID, r#"{"Value":["a"]}"#),
        Malformed::MissingVr
    );
    assert_eq!(
        reason(tags::PATIENT_ID, r#"{"vr":"XX"}"#),
        Malformed::UnknownVr { vr: "XX".into() }
    );
    assert_eq!(
        reason(tags::PATIENT_ID, r#"{"vr":"lo"}"#),
        Malformed::UnknownVr { vr: "lo".into() }
    );
    let r = reason(tags::PATIENT_ID, r#"{"vr":7}"#);
    assert!(wrong("vr", None, JsonKind::Number)(&r), "{r:?}");
    assert_eq!(
        reason(tags::PATIENT_ID, r#"{"vr":"LO","vr":"LO"}"#),
        Malformed::DuplicateMember { name: "vr".into() }
    );
    assert_eq!(
        reason(
            tags::PATIENT_ID,
            r#"{"vr":"LO","Value":["a"],"Value":["b"]}"#
        ),
        Malformed::DuplicateMember {
            name: "Value".into()
        }
    );
    assert_eq!(
        reason(tags::PATIENT_ID, r#"{"vr":"LO","value":["a"]}"#),
        Malformed::UnknownMember {
            name: "value".into()
        }
    );
    assert_eq!(
        reason(tags::PATIENT_ID, r#"{"vr":"LO","PrivateCreator":"x"}"#),
        Malformed::UnknownMember {
            name: "PrivateCreator".into()
        }
    );
    let r = reason(tags::PATIENT_ID, r#"["LO"]"#);
    assert!(wrong("attribute", None, JsonKind::Array)(&r), "{r:?}");
}

#[test]
fn the_vr_may_come_after_the_value() {
    // Covers: REQ-OBJ-0015
    let set = decode(
        r#"{"00081140":{"Value":[{"00081155":{"Value":["1.2"],"vr":"UI"}}],"vr":"SQ"},"00280010":{"Value":[2],"vr":"US"}}"#,
    );
    assert_eq!(
        set.get_path(&TagPath::from_element_path(
            &[(tags::REFERENCED_IMAGE_SEQUENCE, 0)],
            tags::REFERENCED_SOP_INSTANCE_UID
        ))
        .and_then(DataElement::value_bytes),
        Some(&b"1.2\0"[..])
    );
    assert_eq!(field(&set, tags::ROWS), [2, 0]);
    // What follows the skipped value is still read.
    assert_eq!(
        reason(tags::ROWS, r#"{"Value":[2],"vr":"US","x":1}"#),
        Malformed::UnknownMember { name: "x".into() }
    );
    assert_eq!(
        reason(tags::ROWS, r#"{"Value":[70000],"vr":"US"}"#),
        Malformed::OutOfRange { index: 0 }
    );
}

#[test]
fn item_and_delimitation_tags_are_no_attributes() {
    // Covers: REQ-OBJ-0015
    for tag in [
        tags::ITEM,
        tags::ITEM_DELIMITATION_ITEM,
        tags::SEQUENCE_DELIMITATION_ITEM,
    ] {
        let text = format!(r#"{{"{}":{{"vr":"UN"}}}}"#, key(tag));
        assert_eq!(
            invalid(&text),
            (vec![], Some(tag), Malformed::ItemTag),
            "{tag}"
        );
        let nested = format!(
            r#"{{"00081140":{{"vr":"SQ","Value":[{{"{}":{{"vr":"UN","InlineBinary":"AAAA"}}}}]}}}}"#,
            key(tag)
        );
        assert_eq!(
            invalid(&nested),
            (
                vec![(tags::REFERENCED_IMAGE_SEQUENCE, 0)],
                Some(tag),
                Malformed::ItemTag
            )
        );
    }
}

#[test]
fn keys_are_tags_in_ascending_order_without_group_lengths() {
    // Covers: REQ-OBJ-0015
    for key in [
        "0010001",
        "00100010A",
        "0010001f",
        "0x100010",
        "",
        "(0010,0010)",
    ] {
        let (path, tag, reason) = invalid(&format!(r#"{{"{key}":{{"vr":"LO"}}}}"#));
        assert!(path.is_empty() && tag.is_none());
        assert_eq!(reason, Malformed::BadKey { key: key.into() });
    }
    assert_eq!(
        invalid(r#"{"00100020":{"vr":"LO"},"00100010":{"vr":"PN"}}"#),
        (
            vec![],
            Some(tags::PATIENT_NAME),
            Malformed::KeyOrder {
                previous: tags::PATIENT_ID
            }
        )
    );
    assert_eq!(
        invalid(r#"{"00100020":{"vr":"LO"},"00100020":{"vr":"LO"}}"#),
        (vec![], Some(tags::PATIENT_ID), Malformed::DuplicateKey)
    );
    assert_eq!(
        invalid(r#"{"00080000":{"vr":"UL","Value":[0]}}"#),
        (
            vec![],
            Some(Tag::new(0x0008, 0x0000)),
            Malformed::GroupLength
        )
    );
    // Letters sort after digits, as the tags do.
    let set = decode(r#"{"0020000D":{"vr":"UI"},"00200010":{"vr":"SH"},"7FE00010":{"vr":"OB"}}"#);
    assert_eq!(set.len(), 3);
}

#[test]
fn errors_name_the_item_they_are_in() {
    // Covers: REQ-OBJ-0015
    let text = r#"{"00081140":{"vr":"SQ","Value":[{},{"00081155":{"vr":"UI","Value":[1]}}]}}"#;
    let error = JsonDecoder::new().dataset(text).unwrap_err();
    assert_eq!(
        error.to_string(),
        "(0008,1140)[1] > (0008,1155): Value[0]: expected a string or null, found a number at line 1, column 68"
    );
    let (path, tag, _) = invalid(text);
    assert_eq!(path, [(tags::REFERENCED_IMAGE_SEQUENCE, 1)]);
    assert_eq!(tag, Some(tags::REFERENCED_SOP_INSTANCE_UID));

    let error = JsonDecoder::new()
        .dataset(r#"{"00081140":{"vr":"SQ","Value":[{"x":{}}]}}"#)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        r#"(0008,1140)[0] > the key "x" is not a tag as eight uppercase hexadecimal digits at line 1, column 34"#
    );
    let error = JsonDecoder::new()
        .dataset(r#"{"00100010":{"vr":"PN","Value":[{"Phonetic":1}]}}"#)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "(0010,0010): Value[0].Phonetic: expected a string, found a number at line 1, column 45"
    );
}

#[test]
fn the_document_is_an_object_or_an_array_of_them() {
    // Covers: REQ-OBJ-0015
    for (text, found) in [
        ("[]", JsonKind::Array),
        ("null", JsonKind::Null),
        ("\"{}\"", JsonKind::String),
    ] {
        let (_, tag, r) = invalid(text);
        assert_eq!(tag, None);
        assert!(wrong("$", None, found)(&r), "{r:?}");
    }
    match JsonDecoder::new().datasets("[{},[]]") {
        Err(DecodeError::Invalid {
            tag: None, reason, ..
        }) => {
            assert!(wrong("$", Some(1), JsonKind::Array)(&reason), "{reason:?}");
        }
        other => panic!("{other:?}"),
    }
    match JsonDecoder::new().datasets("{}") {
        Err(DecodeError::Invalid {
            tag: None, reason, ..
        }) => {
            assert!(wrong("$", None, JsonKind::Object)(&reason), "{reason:?}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(JsonDecoder::new().datasets(" [ ] ").unwrap(), []);
    assert_eq!(decode(" { } \n"), Dataset::new());
}

#[test]
fn text_that_is_not_json_is_a_syntax_error_at_its_line_and_column() {
    // Covers: REQ-OBJ-0015
    assert_eq!(syntax(""), (1, 1, SyntaxError::UnexpectedEnd));
    assert_eq!(syntax("{"), (1, 2, SyntaxError::UnexpectedEnd));
    assert_eq!(
        syntax("{}\n  x"),
        (2, 3, SyntaxError::Unexpected { found: 'x' }),
        "nothing after the value"
    );
    assert_eq!(
        syntax("{\n\"00100010\":{\"vr\":\"PN\",}}"),
        (2, 23, SyntaxError::Unexpected { found: '}' }),
        "a trailing comma"
    );
    assert_eq!(
        syntax(r#"{"00100010" {}}"#),
        (1, 13, SyntaxError::Unexpected { found: '{' })
    );
    assert_eq!(
        syntax("{'00100010':{}}"),
        (1, 2, SyntaxError::Unexpected { found: '\'' })
    );
    assert_eq!(
        syntax(r#"{"00104000":{"vr":"LT","Value":["é\q"]}}"#),
        (1, 35, SyntaxError::InvalidEscape),
        "columns count characters"
    );
    assert_eq!(
        syntax(r#"{"00280010":{"vr":"US","Value":[01]}}"#),
        (1, 34, SyntaxError::Unexpected { found: '1' })
    );
    for number in ["1.", "-", "1e", "1.e5", ".5", "+1"] {
        let text = format!(r#"{{"00280010":{{"vr":"US","Value":[{number}]}}}}"#);
        let (_, _, reason) = syntax(&text);
        assert!(
            matches!(
                reason,
                SyntaxError::InvalidNumber | SyntaxError::Unexpected { .. }
            ),
            "{number}: {reason:?}"
        );
    }
    assert_eq!(
        syntax("{\"a\tb\":1}"),
        (1, 4, SyntaxError::ControlCharacter)
    );
    assert_eq!(
        syntax(r#"{"\ud800":1}"#),
        (1, 3, SyntaxError::LoneSurrogate)
    );
    assert_eq!(
        syntax(r#"{"\udc00x":1}"#),
        (1, 3, SyntaxError::LoneSurrogate)
    );
    assert_eq!(
        syntax(r#"{"\u12G4":1}"#),
        (1, 3, SyntaxError::InvalidEscape)
    );
    assert_eq!(syntax("{\"x"), (1, 4, SyntaxError::UnexpectedEnd));
    assert_eq!(
        syntax(r#"{"00100020":{"vr":"LO","Value":[nul]}}"#),
        (1, 33, SyntaxError::Unexpected { found: 'n' })
    );
    let error = JsonDecoder::new().dataset("{]").unwrap_err();
    assert_eq!(
        error.to_string(),
        "not JSON at line 1, column 2: unexpected character ']'"
    );
}

#[test]
fn escapes_and_a_byte_order_mark_are_read() {
    // Covers: REQ-OBJ-0015
    let text = "\u{FEFF}{\"00080005\":{\"vr\":\"CS\",\"Value\":[\"ISO_IR 192\"]},\
        \"00104000\":{\"vr\":\"LT\",\"Value\":[\"\\\"\\\\\\/\\b\\f\\n\\r\\t\\u00e9\\ud83d\\ude00\"]}}";
    assert_eq!(
        field(&decode(text), tags::PATIENT_COMMENTS),
        "\"\\/\u{8}\u{c}\n\r\té😀".as_bytes()
    );
}

#[test]
fn text_is_encoded_in_the_declared_character_set_inherited_by_items() {
    // Covers: REQ-OBJ-0015
    let text = r#"{
        "00080005": {"vr":"CS","Value":["ISO_IR 100"]},
        "00081140": {"vr":"SQ","Value":[
            {"00100010":{"vr":"PN","Value":[{"Alphabetic":"Müller"}]}},
            {"00080005":{"vr":"CS","Value":["ISO_IR 192"]},"00100010":{"vr":"PN","Value":[{"Alphabetic":"Müller"}]}},
            {"00080005":{"vr":"CS"},"00100010":{"vr":"PN","Value":[{"Alphabetic":"Muller"}]}}
        ]},
        "00100010": {"vr":"PN","Value":[{"Alphabetic":"Müller"}]},
        "00200010": {"vr":"SH","Value":["Ä"]}
    }"#;
    let set = decode(text);
    assert_eq!(field(&set, tags::SPECIFIC_CHARACTER_SET), b"ISO_IR 100");
    assert_eq!(set.character_set(), SpecificCharacterSet::IsoIr100);
    assert_eq!(field(&set, tags::PATIENT_NAME), b"M\xFCller");
    assert_eq!(field(&set, tags::STUDY_ID), b"\xC4 ");
    let items = set
        .get(tags::REFERENCED_IMAGE_SEQUENCE)
        .and_then(DataElement::items)
        .unwrap();
    assert_eq!(
        field(&items[0], tags::PATIENT_NAME),
        b"M\xFCller",
        "inherited"
    );
    assert_eq!(items[0].character_set(), SpecificCharacterSet::IsoIr100);
    assert_eq!(
        field(&items[1], tags::PATIENT_NAME),
        "Müller ".as_bytes(),
        "its own"
    );
    assert_eq!(
        items[2].character_set(),
        SpecificCharacterSet::Default,
        "an empty one"
    );

    // A character the set does not have; text of the other VRs is in the default repertoire.
    assert_eq!(
        invalid(
            r#"{"00080005":{"vr":"CS","Value":["ISO_IR 100"]},"00100010":{"vr":"PN","Value":[null,{"Alphabetic":"Ab山"}]}}"#
        ),
        (
            vec![],
            Some(tags::PATIENT_NAME),
            Malformed::Unencodable {
                index: 1,
                offset: 2
            }
        )
    );
    assert_eq!(
        invalid(
            r#"{"00080005":{"vr":"CS","Value":["ISO_IR 192"]},"00080020":{"vr":"DA","Value":["2013０409"]}}"#
        ),
        (
            vec![],
            Some(tags::STUDY_DATE),
            Malformed::Unencodable {
                index: 0,
                offset: 4
            }
        )
    );
    assert_eq!(
        invalid(
            r#"{"00081140":{"vr":"SQ","Value":[{"00100010":{"vr":"PN","Value":[{"Alphabetic":"é"}]}}]}}"#
        ),
        (
            vec![(tags::REFERENCED_IMAGE_SEQUENCE, 0)],
            Some(tags::PATIENT_NAME),
            Malformed::Unencodable {
                index: 0,
                offset: 0
            }
        ),
        "no Specific Character Set: the default repertoire"
    );
}

#[test]
fn a_specific_character_set_after_a_sequence_still_applies_to_its_items() {
    // Covers: REQ-OBJ-0015
    // (0004,1220) sorts before (0008,0005).
    let text = r#"{"00041220":{"vr":"SQ","Value":[{"00100010":{"vr":"PN","Value":[{"Alphabetic":"Ø"}]}}]},"00080005":{"vr":"CS","Value":["ISO_IR 100"]}}"#;
    let set = decode(text);
    let item = set.item(tags::DIRECTORY_RECORD_SEQUENCE, 0).unwrap();
    assert_eq!(field(item, tags::PATIENT_NAME), b"\xD8 ");
    assert_eq!(item.character_set(), SpecificCharacterSet::IsoIr100);
}

#[test]
fn under_iso_2022_code_extensions_text_is_encoded_with_escape_sequences() {
    // Covers: REQ-OBJ-0008, REQ-OBJ-0015
    // PS3.5 Example H.3-2, from its JSON: PN's resets at `^` and `=` included.
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO 2022 IR 13","ISO 2022 IR 87"]},"00100010":{"vr":"PN","Value":[{"Alphabetic":"ﾔﾏﾀﾞ^ﾀﾛｳ","Ideographic":"山田^太郎","Phonetic":"やまだ^たろう"}]}}"#;
    let set = decode(text);
    assert_eq!(
        field(&set, tags::PATIENT_NAME),
        b"\xD4\xCF\xC0\xDE^\xC0\xDB\xB3=\x1B$B;3ED\x1B(J^\x1B$BB@O:\x1B(J=\x1B$B$d$^$@\x1B(J^\x1B$B$?$m$&\x1B(J"
    );
    assert_eq!(Json::dataset(&set).to_json().unwrap(), text);
    // A two-byte character holding 05/12 is no delimiter; a yen sign, 05/12 in the romaji of
    // value 1, is.
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO 2022 IR 13","ISO 2022 IR 87"]},"00100020":{"vr":"LO","Value":["棔","＋"]}}"#;
    let set = decode(text);
    assert_eq!(
        field(&set, tags::PATIENT_ID),
        b"\x1B$B\\!\x1B(J\\\x1B$B!\\\x1B(J "
    );
    assert_eq!(Json::dataset(&set).to_json().unwrap(), text);
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO 2022 IR 13","ISO 2022 IR 87"]},"00100020":{"vr":"LO","Value":["¥"]}}"#;
    assert_eq!(invalid(text).2, Malformed::Backslash { index: 0 });
}

#[test]
fn under_iso_2022_text_is_encoded_in_the_repertoire_value_1_names() {
    // Covers: REQ-OBJ-0015
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO 2022 IR 13","ISO 2022 IR 87"]},"00100010":{"vr":"PN","Value":[{"Alphabetic":"ﾔﾏﾀﾞ^ﾀﾛｳ"}]}}"#;
    let set = decode(text);
    assert_eq!(
        field(&set, tags::SPECIFIC_CHARACTER_SET),
        b"ISO 2022 IR 13\\ISO 2022 IR 87 "
    );
    assert_eq!(
        field(&set, tags::PATIENT_NAME),
        b"\xD4\xCF\xC0\xDE^\xC0\xDB\xB3"
    );
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO_IR 999"]},"00100010":{"vr":"PN","Value":[{"Alphabetic":"Wang"},{"Alphabetic":"王"}]}}"#;
    assert_eq!(
        invalid(text).2,
        Malformed::Unencodable {
            index: 1,
            offset: 0
        },
        "beyond this library: ASCII only"
    );
}

#[test]
fn under_a_single_iso_2022_term_no_escape_sequence_is_written() {
    // Covers: REQ-OBJ-0008, REQ-OBJ-0015
    // PS3.5 §6.1.2.5.4: a single value of (0008,0005) allows no Code Extension.
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO 2022 IR 87"]},"00100010":{"vr":"PN","Value":[{"Alphabetic":"Yamada^Tarou","Ideographic":"山田^太郎"}]}}"#;
    assert_eq!(
        invalid(text).2,
        Malformed::Unencodable {
            index: 0,
            offset: 13
        }
    );
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO 2022 IR 100"]},"00100010":{"vr":"PN","Value":[{"Alphabetic":"Müller"}]}}"#;
    let set = decode(text);
    assert_eq!(field(&set, tags::PATIENT_NAME), b"M\xFCller");
    assert_eq!(Json::dataset(&set).to_json().unwrap(), text);
}

#[test]
fn a_value_of_escape_sequences_alone_is_an_empty_value() {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    // Escape sequences are not characters (PS3.5 §6.2), and one goes in only before the first
    // use of its character set (§6.1.2.5.3): `ESC - A` alone uses none, so it is an empty value,
    // `null` among others and no `Value` for a field of empty values only (PS3.18 §F.2.5).
    let charset = DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        b"\\ISO 2022 IR 100".to_vec(),
    );
    let mut item = Dataset::new();
    item.insert(charset.clone());
    item.insert(DataElement::bytes(
        tags::PATIENT_ID,
        Vr::Lo,
        b"\x1B-A".to_vec(),
    ));
    let mut set = Dataset::new();
    // The item declares the code extensions; the data set around it does not.
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item],
    ));
    let item = r#""00081140":{"vr":"SQ","Value":[{"00080005":{"vr":"CS","Value":[null,"ISO 2022 IR 100"]},"00100020":{"vr":"LO"}}]}"#;
    for lossless in [false, true] {
        let (text, decoded) = trip(&set, lossless);
        assert_eq!(text, format!("{{{item}}}"));
        let back = decoded.item(tags::REFERENCED_IMAGE_SEQUENCE, 0).unwrap();
        assert_eq!(field(back, tags::PATIENT_ID), b"");
    }

    set.insert(charset);
    for (tag, vr, bytes, value) in [
        // Single-valued, and the spaces before the escape sequence pad the value.
        (tags::IMAGE_COMMENTS, Vr::Lt, &b"\x1B-A"[..], None),
        (
            tags::INSTITUTION_ADDRESS,
            Vr::St,
            b"A \x1B-A ",
            Some(r#"["A"]"#),
        ),
        // Among text and other empty values.
        (
            tags::OTHER_PATIENT_I_DS,
            Vr::Lo,
            b"\x1B-A\\\x1B-A\xC4\\\\\x1B-A",
            Some(r#"[null,"Ä",null,null]"#),
        ),
        // Only empty values, of either kind.
        (tags::INSTITUTION_NAME, Vr::Lo, b"\x1B-A\\\\\x1B-A ", None),
        (tags::PATIENT_COMMENTS, Vr::Lt, b" \x1B-A", None),
        // PN: escape sequences alone are a null name.
        (tags::PATIENT_NAME, Vr::Pn, b"\x1B-A\\\x1B-A", None),
        (
            tags::OTHER_PATIENT_NAMES,
            Vr::Pn,
            b"\x1B-A\\\x1B-A\xC4^B",
            Some(r#"[null,{"Alphabetic":"Ä^B"}]"#),
        ),
    ] {
        let mut set = set.clone();
        set.insert(DataElement::bytes(tag, vr, bytes.to_vec()));
        let attribute = match value {
            Some(value) => format!(r#""{}":{{"vr":"{}","Value":{value}}}"#, key(tag), vr.code()),
            None => format!(r#""{}":{{"vr":"{}"}}"#, key(tag), vr.code()),
        };
        for lossless in [false, true] {
            let (text, _) = trip(&set, lossless);
            assert!(text.contains(&attribute), "{attribute} in {text}");
        }
        // Conformant: strict mode writes it too.
        let strict = Json::dataset(&set).strict().to_json().unwrap();
        assert!(strict.contains(&attribute), "{attribute} in {strict}");
    }

    // In component groups too, a null name — which lossless keeps byte for byte, as it keeps
    // `=`, a value ending with an empty group.
    set.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"\x1B-A=\x1B-A\\\x1B-A\xC4^B=\x1B-A".to_vec(),
    ));
    let (text, _) = trip(&set, false);
    assert!(
        text.contains(r#""00100010":{"vr":"PN","Value":[null,{"Alphabetic":"Ä^B"}]}"#),
        "{text}"
    );
    let (text, decoded) = trip(&set, true);
    assert!(
        text.contains(r#""00100010":{"vr":"PN","InlineBinary":"#),
        "{text}"
    );
    assert_eq!(
        field(&decoded, tags::PATIENT_NAME),
        field(&set, tags::PATIENT_NAME)
    );
}

/// `depth` sequences, each in the one item of the one before, the innermost holding a PN.
fn nested(depth: usize) -> String {
    let mut text = String::new();
    for _ in 0..depth {
        text.push_str(r#"{"00081140":{"vr":"SQ","Value":["#);
    }
    text.push_str(r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"X"}]}}"#);
    for _ in 0..depth {
        text.push_str("]}}");
    }
    text
}

#[test]
fn sequences_nest_at_most_max_depth_deep() {
    // Covers: REQ-OBJ-0015
    let set = decode(&nested(JsonDecoder::MAX_DEPTH));
    let path = vec![(tags::REFERENCED_IMAGE_SEQUENCE, 0); JsonDecoder::MAX_DEPTH];
    assert!(
        set.get_path(&TagPath::from_element_path(&path, tags::PATIENT_NAME))
            .is_some()
    );

    let (path, tag, reason) = invalid(&nested(JsonDecoder::MAX_DEPTH + 1));
    assert_eq!(path.len(), JsonDecoder::MAX_DEPTH);
    assert_eq!(tag, Some(tags::REFERENCED_IMAGE_SEQUENCE));
    assert_eq!(reason, Malformed::TooDeep);
}

#[test]
fn deep_json_nesting_elsewhere_fails_without_recursion() {
    // Covers: REQ-OBJ-0015
    let depth = if cfg!(miri) { 1_000 } else { 1_000_000 };
    let deep = "[".repeat(depth);
    // Where a string is expected: the type is wrong, nothing deeper is read.
    let r = reason(tags::PATIENT_ID, &format!(r#"{{"vr":"LO","Value":[{deep}"#));
    assert!(wrong("Value", Some(0), JsonKind::Array)(&r), "{r:?}");
    // Before the VR, the value is skipped, on the heap: the text ends unclosed.
    let (_, _, error) = syntax(&format!(r#"{{"00100020":{{"Value":{deep}"#));
    assert_eq!(error, SyntaxError::UnexpectedEnd);
    let closed = format!("{deep}{}", "]".repeat(depth));
    let r = reason(
        tags::PATIENT_ID,
        &format!(r#"{{"Value":{closed},"vr":"LO"}}"#),
    );
    assert!(wrong("Value", Some(0), JsonKind::Array)(&r), "{r:?}");
}

#[test]
fn the_multiple_results_example_of_f_2_1_1_2_decodes() {
    // Covers: REQ-OBJ-0015
    // PS3.18 §F.2.1.1.2, as published.
    let text = r#"[
  {
     "0020000D": {
      "vr": "UI",
      "Value": [ "1.2.392.200036.9116.2.2.2.1762893313.1029997326.945873" ]
    }
  },
  {
    "0020000D" : {
      "vr": "UI",
      "Value": [ "1.2.392.200036.9116.2.2.2.2162893313.1029997326.945876" ]
    }
  }
]
"#;
    let sets = JsonDecoder::new().datasets(text).unwrap();
    assert_eq!(sets.len(), 2);
    assert_eq!(
        field(&sets[0], tags::STUDY_INSTANCE_UID),
        b"1.2.392.200036.9116.2.2.2.1762893313.1029997326.945873",
        "54 characters: no padding"
    );
    assert_eq!(
        field(&sets[1], tags::STUDY_INSTANCE_UID),
        b"1.2.392.200036.9116.2.2.2.2162893313.1029997326.945876"
    );
}

/// The example of PS3.18 §F.4, with two adjustments that make it JSON: the `//` comments are
/// removed, and the line break inside each Retrieve URL (0008,1190) string — a control character,
/// which RFC 8259 §7 does not allow unescaped — is joined.
const F_4_EXAMPLE: &str = r#"
[
    {
        "00080005": {
            "vr": "CS",
            "Value": [ "ISO_IR 192" ]
        },
        "00080020": {
            "vr": "DA",
            "Value": [ "20130409" ]
        },
        "00080030": {
            "vr": "TM",
            "Value": [ "131600.0000" ]
        },
        "00080050": {
            "vr": "SH",
            "Value": [ "11235813" ]
        },
        "00080056": {
            "vr": "CS",
            "Value": [ "ONLINE" ]
        },
        "00080061": {
            "vr": "CS",
            "Value": [
                "CT",
                "PET"
            ]
        },
        "00080090": {
            "vr": "PN",
            "Value": [
              {
                "Alphabetic": "^Bob^^Dr."
              }
            ]
        },
        "00081190": {
            "vr": "UR",
            "Value": [ "http://wado.nema.org/studies/1.2.392.200036.9116.2.2.2.1762893313.1029997326.945873" ]
        },
        "00090010": {
            "vr": "LO",
            "Value": [ "Vendor A" ]
        },
        "00091002": {
            "vr": "UN",
            "InlineBinary": "z0x9c8v7"
        },
        "00100010": {
            "vr": "PN",
            "Value": [
              {
                "Alphabetic": "Wang^XiaoDong",
                "Ideographic": "王^小東"
              }
            ]
        },
        "00100020": {
            "vr": "LO",
            "Value": [ "12345" ]
        },
        "00100021": {
            "vr": "LO",
            "Value": [ "Hospital A" ]
        },
        "00100030": {
            "vr": "DA",
            "Value": [ "19670701" ]
        },
        "00100040": {
            "vr": "CS",
            "Value": [ "M" ]
        },
        "00101002": {
            "vr": "SQ",
            "Value": [
                {
                    "00100020": {
                        "vr": "LO",
                        "Value": [ "54321" ]
                    },
                    "00100021": {
                        "vr": "LO",
                        "Value": [ "Hospital B" ]
                    }
                },
                {
                    "00100020": {
                        "vr": "LO",
                        "Value": [ "24680" ]
                    },
                    "00100021": {
                        "vr": "LO",
                        "Value": [ "Hospital C" ]
                    }
                }
            ]
        },
        "0020000D": {
            "vr": "UI",
            "Value": [ "1.2.392.200036.9116.2.2.2.1762893313.1029997326.945873" ]
        },
        "00200010": {
            "vr": "SH",
            "Value": [ "11235813" ]
        },
        "00201206": {
            "vr": "IS",
            "Value": [ 4 ]
        },
        "00201208": {
            "vr": "IS",
            "Value": [ 942 ]
        }
    },
    {
        "00080005": {
            "vr": "CS",
            "Value": [ "ISO_IR 192" ]
        },
        "00080020": {
            "vr": "DT",
            "Value": [ "20130309" ]
        },
        "00080030": {
            "vr": "TM",
            "Value": [ "111900.0000" ]
        },
        "00080050": {
            "vr": "SH",
            "Value": [ "11235821" ]
        },
        "00080056": {
            "vr": "CS",
            "Value": [ "ONLINE" ]
        },
        "00080061": {
            "vr": "CS",
            "Value": [
                "CT",
                "PET"
            ]
        },
        "00080090": {
            "vr": "PN",
            "Value": [
              {
                "Alphabetic": "^Bob^^Dr."
              }
            ]
        },
        "00081190": {
            "vr": "UR",
            "Value": [ "http://wado.nema.org/studies/1.2.392.200036.9116.2.2.2.2162893313.1029997326.945876" ]
        },
        "00090010": {
            "vr": "LO",
            "Value": [ "Vendor A" ]
        },
        "00091002": {
            "vr": "UN",
            "InlineBinary": "z0x9c8v7"
        },
        "00100010": {
            "vr": "PN",
            "Value": [
              {
                "Alphabetic": "Wang^XiaoDong",
                "Ideographic": "王^小東"
              }
            ]
        },
        "00100020": {
            "vr": "LO",
            "Value": [ "12345" ]
        },
        "00100021": {
            "vr": "LO",
            "Value": [ "Hospital A" ]
        },
        "00100030": {
            "vr": "DA",
            "Value": [ "19670701" ]
        },
        "00100040": {
            "vr": "CS",
            "Value": [ "M" ]
        },
        "00101002": {
            "vr": "SQ",
            "Value": [
                {
                    "00100020": {
                        "vr": "LO",
                        "Value": [ "54321" ]
                    },
                    "00100021": {
                        "vr": "LO",
                        "Value": [ "Hospital B" ]
                    }
                },
                {
                    "00100020": {
                        "vr": "LO",
                        "Value": [ "24680" ]
                    },
                    "00100021": {
                        "vr": "LO",
                        "Value": [ "Hospital C" ]
                    }
                }
            ]
        },
        "0020000D": {
            "vr": "UI",
            "Value": [ "1.2.392.200036.9116.2.2.2.2162893313.1029997326.945876" ]
        },
        "00200010": {
            "vr": "SH",
            "Value": [ "11235821" ]
        },
        "00201206": {
            "vr": "IS",
            "Value": [ 5 ]
        },
        "00201208": {
            "vr": "IS",
            "Value": [ 1123 ]
        }
    }
]
"#;

#[test]
fn the_example_of_f_4_decodes() {
    // Covers: REQ-OBJ-0015
    let sets = JsonDecoder::new().datasets(F_4_EXAMPLE).unwrap();
    assert_eq!(sets.len(), 2);
    for (set, study_date, uid, instances) in [
        (
            &sets[0],
            (Vr::Da, "20130409"),
            "1.2.392.200036.9116.2.2.2.1762893313.1029997326.945873",
            ("4 ", "942 "),
        ),
        (
            &sets[1],
            (Vr::Dt, "20130309"),
            "1.2.392.200036.9116.2.2.2.2162893313.1029997326.945876",
            ("5 ", "1123"),
        ),
    ] {
        assert_eq!(set.len(), 20);
        assert_eq!(set.character_set(), SpecificCharacterSet::IsoIr192);
        let date = set.get(tags::STUDY_DATE).unwrap();
        assert_eq!(
            date.vr, study_date.0,
            "the VR as given, even where it is not the dictionary's"
        );
        assert_eq!(date.value_bytes(), Some(study_date.1.as_bytes()));
        assert_eq!(field(set, tags::MODALITIES_IN_STUDY), b"CT\\PET");
        assert_eq!(field(set, tags::REFERRING_PHYSICIAN_NAME), b"^Bob^^Dr. ");
        assert_eq!(
            field(set, tags::PATIENT_NAME),
            "Wang^XiaoDong=王^小東".as_bytes(),
            "UTF-8, as (0008,0005) declares"
        );
        let private = set.get(Tag::new(0x0009, 0x1002)).unwrap();
        assert_eq!(private.vr, Vr::Un);
        assert_eq!(
            private.value_bytes(),
            Some(&[0xCF, 0x4C, 0x7D, 0x73, 0xCB, 0xFB][..])
        );
        assert_eq!(field(set, Tag::new(0x0009, 0x0010)), b"Vendor A");
        let others = set
            .get(tags::OTHER_PATIENT_I_DS_SEQUENCE)
            .and_then(DataElement::items)
            .unwrap();
        assert_eq!(others.len(), 2);
        assert_eq!(field(&others[0], tags::PATIENT_ID), b"54321 ");
        assert_eq!(field(&others[1], tags::ISSUER_OF_PATIENT_ID), b"Hospital C");
        assert_eq!(field(set, tags::STUDY_INSTANCE_UID), uid.as_bytes());
        assert_eq!(
            field(set, tags::RETRIEVE_URL),
            format!("http://wado.nema.org/studies/{uid} ").as_bytes(),
            "joined, as the adjustment says, and padded"
        );
        assert_eq!(
            field(set, tags::NUMBER_OF_STUDY_RELATED_SERIES),
            instances.0.as_bytes()
        );
        assert_eq!(
            field(set, tags::NUMBER_OF_STUDY_RELATED_INSTANCES),
            instances.1.as_bytes()
        );
    }
}

// --- Round trip ---------------------------------------------------------------------------

/// The values of a string VR's field in a data set of `charset` as the model carries them:
/// split, padding removed (trailing NULs and the spaces around them too, but for UI), AE, CS,
/// LO and SH without leading spaces, DS and IS numbers by their digits, PN without the spaces
/// around its components and without empty groups at the end; no values at all if all are
/// empty. The values of the VRs that use the Specific Character Set are compared as their text
/// where it decodes, without escape sequences, which are not characters (PS3.5 §6.2): a value
/// of escape sequences alone is empty, and the spaces before trailing ones are padding.
fn text_values(vr: Vr, bytes: &[u8], charset: SpecificCharacterSet) -> Vec<Vec<u8>> {
    let charset = if vr.uses_specific_character_set() {
        charset
    } else {
        SpecificCharacterSet::Default
    };
    let values: Vec<Vec<u8>> = charset
        .split_values(vr, bytes)
        .unwrap_or_default()
        .into_iter()
        .map(|value| {
            let text = match charset.decode(value) {
                Ok(text) if vr.uses_specific_character_set() => Some(text.into_owned()),
                _ => None,
            };
            let mut value = text.as_deref().map_or(value, str::as_bytes);
            // Trailing NULs, and the spaces around them, are padding but in UI, per value.
            while vr != Vr::Ui
                && let [rest @ .., b' ' | 0] = value
            {
                value = rest;
            }
            let name: Vec<u8>;
            let value = match vr {
                Vr::Ae | Vr::Cs | Vr::Lo | Vr::Sh => {
                    let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
                    &value[start..]
                }
                // Spaces only, as the encoder trims them.
                Vr::Ds | Vr::Is => {
                    let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
                    let end = value
                        .iter()
                        .rposition(|&b| b != b' ')
                        .map_or(start, |i| i + 1);
                    &value[start..end]
                }
                // Trailing null component groups and their delimiters may be omitted (PS3.5
                // §6.2): `A==` is `A`, and `=` the empty value, which the model cannot tell
                // apart, so a field of such values only is one without values (PS3.18 §F.2.5).
                // Only the two delimiters of the three groups go: beyond them, `=` is text the
                // `Phonetic` group carries (`===` is `{"Phonetic":"="}`). The trailing spaces of
                // each component are insignificant (PS3.5 Table 6.2-1, PN): `A =B` is `A=B`,
                // ` A ^ B` is `A^B`, and ` =` the empty value. A group of component delimiters
                // `^` (and spaces) only is empty (PS3.5 §7.4.1): `^=B` is `=B`, and `^` the
                // empty value.
                Vr::Pn => {
                    let groups: Vec<Vec<u8>> = value
                        .splitn(3, |&b| b == b'=')
                        .map(|group| {
                            let group = group
                                .split(|&b| b == b'^')
                                .map(|component| {
                                    let start = component
                                        .iter()
                                        .position(|&b| b != b' ')
                                        .unwrap_or(component.len());
                                    let end = component
                                        .iter()
                                        .rposition(|&b| b != b' ')
                                        .map_or(start, |i| i + 1);
                                    &component[start..end]
                                })
                                .collect::<Vec<_>>()
                                .join(&b'^');
                            if group.iter().all(|&b| b == b'^') {
                                Vec::new()
                            } else {
                                group
                            }
                        })
                        .collect();
                    let kept = groups
                        .iter()
                        .rposition(|g| !g.is_empty())
                        .map_or(0, |i| i + 1);
                    name = groups[..kept].join(&b'=');
                    &name
                }
                _ => value,
            };
            let text = std::str::from_utf8(value).ok();
            match (vr, text) {
                (Vr::Ds, Some(text)) if parse_decimal_string(text).is_ok() => {
                    let mut canonical = String::new();
                    write_decimal(&mut canonical, text).unwrap();
                    canonical.into_bytes()
                }
                (Vr::Is, Some(text)) => match parse_integer_string(text) {
                    Ok(number) => number.to_string().into_bytes(),
                    Err(_) => value.to_vec(),
                },
                _ => value.to_vec(),
            }
        })
        .collect();
    if values.iter().all(Vec::is_empty) {
        Vec::new()
    } else {
        values
    }
}

/// Whether the `Value` form loses bytes of a value of the PN field `bytes` in a data set of
/// `charset`, decoded and its padding trimmed: a trailing NUL ([`drops_nul`]), a component
/// with a leading or trailing space (PS3.5 Table 6.2-1, PN), an empty last group after one of
/// the first two `=` (PS3.5 §6.2), or a group of component delimiters `^` (and spaces) only
/// (PS3.5 §7.4.1), which lossless keeps; beyond them `=` is phonetic text. `None` if a value
/// does not decode under `charset`. Written apart from the encoder's check, to test it.
fn name_loses_bytes(bytes: &[u8], charset: SpecificCharacterSet) -> Option<bool> {
    let mut loses = drops_nul(Vr::Pn, bytes, charset)?;
    for value in charset.split_values(Vr::Pn, bytes).unwrap_or_default() {
        let text = charset.decode(value).ok()?;
        let groups: Vec<&str> = text.trim_end_matches([' ', '\0']).splitn(3, '=').collect();
        if let [before @ .., last] = &groups[..] {
            loses |= groups.iter().any(|group| {
                group
                    .split('^')
                    .any(|component| component.starts_with(' ') || component.ends_with(' '))
            }) || (!before.is_empty() && last.is_empty())
                || groups.iter().any(|group| {
                    group.contains('^') && group.chars().all(|c| c == '^' || c == ' ')
                });
        }
    }
    Some(loses)
}

/// Whether a value of the field `bytes` of the string VR `vr` in a data set of `charset` ends
/// with a NUL, its spaces aside, which the `Value` form drops but in UI and lossless keeps.
/// `None` if a value does not decode. Written apart from the encoder's check, to test it.
fn drops_nul(vr: Vr, bytes: &[u8], charset: SpecificCharacterSet) -> Option<bool> {
    if vr == Vr::Ui {
        return Some(false);
    }
    let charset = if vr.uses_specific_character_set() {
        charset
    } else {
        SpecificCharacterSet::Default
    };
    let mut drops = false;
    for value in charset.split_values(vr, bytes).unwrap_or_default() {
        let text = charset.decode(value).ok()?;
        drops |= text.trim_end_matches(' ').ends_with('\0');
    }
    Some(drops)
}

/// Whether two value fields of `vr` in a data set of `charset` hold the same values as the model
/// carries them.
fn same_field(vr: Vr, original: &[u8], decoded: &[u8], charset: SpecificCharacterSet) -> bool {
    match vr {
        _ if vr.repertoire() != CharacterRepertoire::NotApplicable => {
            text_values(vr, original, charset) == text_values(vr, decoded, charset)
        }
        Vr::Fl | Vr::Fd => {
            let size = if vr == Vr::Fl { 4 } else { 8 };
            let wide = |chunk: &[u8]| match chunk.len() {
                4 => f64::from(f32::from_le_bytes(chunk.try_into().unwrap())),
                _ => f64::from_le_bytes(chunk.try_into().unwrap()),
            };
            original.len() == decoded.len()
                && original
                    .chunks_exact(size)
                    .zip(decoded.chunks_exact(size))
                    .all(|(a, b)| a == b || (wide(a).is_nan() && wide(b).is_nan()))
        }
        _ => original == decoded,
    }
}

/// Checks that `decoded` holds the elements of `original` as the model carries them: the same
/// tags, VRs (a UN sequence as SQ) and values, item by item; group lengths aside.
fn same_dataset(original: &Dataset<'_>, decoded: &Dataset<'_>) -> Result<(), String> {
    let expected: Vec<&DataElement<'_>> = original
        .iter()
        .filter(|element| !element.tag.is_group_length())
        .collect();
    let got: Vec<&DataElement<'_>> = decoded.iter().collect();
    let tags = |elements: &[&DataElement<'_>]| elements.iter().map(|e| e.tag).collect::<Vec<_>>();
    if tags(&expected) != tags(&got) {
        return Err(format!(
            "tags {:?} came back as {:?}",
            tags(&expected),
            tags(&got)
        ));
    }
    for (a, b) in expected.into_iter().zip(got) {
        let same = match (&a.value, &b.value) {
            (Value::Sequence(x), Value::Sequence(y)) => {
                if b.vr != Vr::Sq || x.len() != y.len() {
                    false
                } else {
                    for (i, (x, y)) in x.iter().zip(y).enumerate() {
                        same_dataset(x, y).map_err(|e| format!("{}[{i}] > {e}", a.tag))?;
                    }
                    true
                }
            }
            (Value::Encapsulated(x), Value::Encapsulated(y)) => a.vr == b.vr && x == y,
            (Value::Bytes(x), Value::Bytes(y)) => {
                a.vr == b.vr && same_field(a.vr, x, y, original.character_set())
            }
            _ => false,
        };
        if !same {
            return Err(format!("{} {:?} came back as {:?}", a.tag, a, b));
        }
    }
    Ok(())
}

/// What a generated string value may hold: ASCII of every kind the VRs see, spaces, the PN
/// component delimiter, and letters beyond ASCII that some character sets have, among them
/// [`TRAIL_BACKSLASH`].
#[rustfmt::skip]
const ALPHABET: &[char] = &[
    'A', 'z', '0', '9', ' ', ' ', '^', '.', '-', '_', '/', '\n', 'é', 'Ø', 'ü', '山', 'ｱ', '"',
    TRAIL_BACKSLASH,
];

/// U+4E57, the two bytes 0x81 0x5C in GB18030 and GBK: its trail byte is 05/12, which there is
/// no value delimiter (PS3.5 §6.1.2.3).
const TRAIL_BACKSLASH: char = '\u{4E57}';

/// The character sets a generated data set or item declares: none, single-byte, UTF-8, GB18030
/// and GBK, code extensions, and values this library does not decode, with an ISO 2022 value 1
/// or not.
const CHARSETS: &[Option<&str>] = &[
    None,
    Some("ISO_IR 100"),
    Some("ISO_IR 192"),
    Some("ISO_IR 13"),
    Some("GB18030"),
    Some("GBK"),
    Some("ISO 2022 IR 100"),
    Some("\\ISO 2022 IR 100"),
    Some("ISO 2022 IR 13\\ISO 2022 IR 87"),
    Some("\\ISO 2022 IR 87\\ISO 2022 IR 149"),
    Some("ISO 2022 IR 13\\GB18030"),
    Some("ISO_IR 999"),
];

/// A generated element: a dictionary tag's VR and what its value is made of.
#[derive(Debug, Clone)]
enum Gen {
    /// String values (PN: component groups split on `=`).
    Text(Vec<String>),
    /// Bytes of a binary VR.
    Bytes(Vec<u8>),
    /// Items, each with its character set.
    Items(Vec<(usize, Vec<(usize, Gen)>)>),
    /// No value.
    Empty,
}

/// The dictionary entries with a VR other than SQ, and those of SQ.
fn entries() -> (Vec<(Tag, Vr)>, Vec<Tag>) {
    let mut plain = Vec::new();
    let mut sequences = Vec::new();
    for entry in crate::dictionary::entries() {
        let Some(vr) = entry.vr() else { continue };
        if entry.tag.is_group_length()
            || entry.tag == tags::SPECIFIC_CHARACTER_SET
            || entry.tag.group == 0xFFFE
        {
            continue;
        }
        if vr == Vr::Sq {
            sequences.push(entry.tag);
        } else {
            plain.push((entry.tag, vr));
        }
    }
    (plain, sequences)
}

fn text_value() -> impl Strategy<Value = String> {
    proptest::collection::vec(proptest::sample::select(ALPHABET), 0..8)
        .prop_map(|chars| chars.into_iter().collect())
}

fn gen_value(depth: u32) -> impl Strategy<Value = Gen> {
    let leaf = prop_oneof![
        3 => proptest::collection::vec(text_value(), 0..4).prop_map(Gen::Text),
        3 => proptest::collection::vec(any::<u8>(), 0..33).prop_map(Gen::Bytes),
        1 => Just(Gen::Empty),
    ];
    leaf.prop_recursive(depth, 24, 4, |inner| {
        proptest::collection::vec(
            (
                0..CHARSETS.len(),
                proptest::collection::vec((any::<usize>(), inner), 0..4),
            ),
            0..3,
        )
        .prop_map(Gen::Items)
    })
}

/// Numbers as Decimal and Integer Strings write them, and what they should not be.
const DECIMALS: &[&str] = &[
    "1.5",
    "+1.50E+02",
    ".5",
    "5.",
    "-0",
    "007",
    " 12 ",
    "1e5",
    "-1.25e-3",
    "n/a",
    "1.2.3",
    "",
    "0.1000000000000000055511151231257827",
];
const INTEGERS: &[&str] = &[
    "4",
    "+005",
    "-12",
    "0",
    "2147483647",
    "99999999999",
    "abc",
    " 7",
];

/// The bytes of `text` in the character set `charset` decodes values in, each character it
/// lacks as `?`, and each whose bytes hold a 05/12 that splitting the values could take for
/// their delimiter (PS3.5 §6.1.2.3) as `?` too: every 05/12, but under GB18030 and GBK only the
/// backslash itself, since there a 05/12 that is the trail byte of a two-byte character is none.
fn encode_lossy(text: &str, charset: Option<&str>, vr: Vr) -> Vec<u8> {
    let set = match charset {
        Some(term) if vr.uses_specific_character_set() => {
            match SpecificCharacterSet::from_value(term.as_bytes()) {
                SpecificCharacterSet::Unsupported => {
                    crate::object::charset::initial_repertoire(term.as_bytes())
                        .unwrap_or(SpecificCharacterSet::Default)
                }
                set => set,
            }
        }
        _ => SpecificCharacterSet::Default,
    };
    // Character by character what can be encoded, then the whole text: under code extensions
    // the escape sequences depend on the characters around.
    let multibyte_aware = matches!(
        set,
        SpecificCharacterSet::Gb18030 | SpecificCharacterSet::Gbk
    );
    let mut kept = String::new();
    for c in text.chars() {
        let mut buffer = [0; 4];
        match set.encode_value(vr, c.encode_utf8(&mut buffer)) {
            Ok(_) if multibyte_aware && c != '\\' => kept.push(c),
            Ok(encoded) if !encoded.contains(&b'\\') => kept.push(c),
            _ => kept.push('?'),
        }
    }
    set.encode_value(vr, &kept)
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default()
}

/// Builds the element for `pick` from `spec`, in a data set of character set `charset`.
fn build(
    pick: usize,
    spec: &Gen,
    charset: Option<&str>,
    entries: &(Vec<(Tag, Vr)>, Vec<Tag>),
) -> DataElement<'static> {
    let (plain, sequences) = entries;
    match spec {
        Gen::Items(items) => {
            let tag = sequences[pick % sequences.len()];
            let items = items
                .iter()
                .map(|(own, elements)| {
                    let own = CHARSETS[*own].filter(|_| pick.is_multiple_of(3));
                    item(own, charset, elements, entries)
                })
                .collect();
            // Every fifth one as a UN read as a sequence.
            let vr = if pick.is_multiple_of(5) {
                Vr::Un
            } else {
                Vr::Sq
            };
            DataElement::new(tag, vr, Value::Sequence(items))
        }
        Gen::Empty => {
            let (tag, vr) = plain[pick % plain.len()];
            DataElement::bytes(tag, vr, Vec::new())
        }
        Gen::Bytes(bytes) => {
            let (tag, vr) = plain[pick % plain.len()];
            let field = match vr.value_length() {
                _ if vr.repertoire() != CharacterRepertoire::NotApplicable => {
                    // Bytes for a string VR: make them text.
                    let text: String = bytes
                        .iter()
                        .map(|&b| ALPHABET[usize::from(b) % ALPHABET.len()])
                        .collect();
                    encode_lossy(&text, charset, vr)
                }
                crate::core::ValueLength::Fixed(size) => {
                    let size = usize::try_from(size).unwrap();
                    bytes[..bytes.len() / size * size].to_vec()
                }
                _ => bytes.clone(),
            };
            DataElement::bytes(tag, vr, pad(vr, field))
        }
        Gen::Text(values) => {
            let (tag, vr) = plain[pick % plain.len()];
            let single = !vr.is_backslash_delimited();
            let values: Vec<Vec<u8>> = values
                .iter()
                .enumerate()
                .take(if single { 1 } else { usize::MAX })
                .map(|(index, value)| match vr {
                    Vr::Ds => DECIMALS[(pick + index + value.len()) % DECIMALS.len()]
                        .as_bytes()
                        .to_vec(),
                    Vr::Is => INTEGERS[(pick + index + value.len()) % INTEGERS.len()]
                        .as_bytes()
                        .to_vec(),
                    // Up to five groups: more than the model's three too. The spaces stay, so
                    // that groups with spaces before a `=` come up.
                    Vr::Pn => encode_lossy(&value.replace(['/', '_', '-'], "="), charset, vr),
                    _ if vr.repertoire() != CharacterRepertoire::NotApplicable => {
                        encode_lossy(value, charset, vr)
                    }
                    _ => value.as_bytes().to_vec(),
                })
                .collect();
            let field = if vr.repertoire() == CharacterRepertoire::NotApplicable {
                // Binary VR: the values' bytes, whole values only.
                let bytes = values.concat();
                match vr.value_length() {
                    crate::core::ValueLength::Fixed(size) => {
                        let size = usize::try_from(size).unwrap();
                        bytes[..bytes.len() / size * size].to_vec()
                    }
                    _ => bytes,
                }
            } else {
                values.join(&b'\\')
            };
            DataElement::bytes(tag, vr, pad(vr, field))
        }
    }
}

/// `field` padded to even length as the VR pads; binary values are left as they are.
fn pad(vr: Vr, mut field: Vec<u8>) -> Vec<u8> {
    if field.len() % 2 == 1 && vr.repertoire() != CharacterRepertoire::NotApplicable {
        field.extend(vr.padding());
    }
    field
}

/// An item (or the top-level data set) with its own character set `own`, inside one of
/// `inherited`.
fn item(
    own: Option<&str>,
    inherited: Option<&str>,
    elements: &[(usize, Gen)],
    entries: &(Vec<(Tag, Vr)>, Vec<Tag>),
) -> Dataset<'static> {
    let charset = own.or(inherited);
    let mut set = Dataset::new();
    if let Some(term) = own {
        set.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            pad(Vr::Cs, term.as_bytes().to_vec()),
        ));
    }
    for (pick, spec) in elements {
        set.insert(build(*pick, spec, charset, entries));
    }
    set
}

/// Encodes leniently, decodes, and checks the elements and the fixpoint.
fn round_trip(set: &Dataset<'_>) -> Result<(), TestCaseError> {
    let text = Json::dataset(set).to_json().expect("lenient never fails");
    let decoded = JsonDecoder::new()
        .dataset(&text)
        .map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
    same_dataset(set, &decoded).map_err(|e| TestCaseError::fail(format!("{e}\n{text}")))?;
    // Read from an `io::Read`, in pieces, it decodes the same.
    super::stream_tests::agree(&text, &[3, 1, 64])?;
    let again = Json::dataset(&decoded)
        .to_json()
        .expect("lenient never fails");
    prop_assert_eq!(&again, &text);
    // Strict mode, where it does not fail, writes the same, and so is a fixpoint too.
    if let Ok(strict) = Json::dataset(set).strict().to_json() {
        prop_assert_eq!(&strict, &text);
        let again = Json::dataset(&decoded)
            .strict()
            .to_json()
            .map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
        prop_assert_eq!(again, strict);
    }
    Ok(())
}

#[test]
fn a_trail_byte_05_12_under_gb18030_and_gbk_is_kept_and_comes_back() {
    // Covers: REQ-OBJ-0015
    // Under GB18030 and GBK a 05/12 that is the trail byte of a two-byte character is no value
    // delimiter (PS3.5 §6.1.2.3): the generator keeps such a character there, and values that
    // hold it come back as they were, the values apart.
    let gb = [0x81, 0x5C];
    for term in ["GB18030", "GBK"] {
        let charset = Some(term);
        let first = encode_lossy(&format!("A{TRAIL_BACKSLASH}"), charset, Vr::Lo);
        assert_eq!(first, [&b"A"[..], &gb].concat(), "{term}");
        let second = encode_lossy(&format!("{TRAIL_BACKSLASH}B"), charset, Vr::Lo);
        // The backslash itself is still the delimiter, and replaced.
        assert_eq!(encode_lossy("x\\", charset, Vr::Lo), b"x?", "{term}");
        let name = encode_lossy(
            &format!("{TRAIL_BACKSLASH}^A={TRAIL_BACKSLASH}"),
            charset,
            Vr::Pn,
        );
        assert_eq!(name, [&gb[..], b"^A=", &gb].concat(), "{term}");

        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::SPECIFIC_CHARACTER_SET,
            Vr::Cs,
            pad(Vr::Cs, term.as_bytes().to_vec()),
        ));
        let field = [&first[..], &second].join(&b'\\');
        set.insert(DataElement::bytes(
            tags::ADMITTING_DIAGNOSES_DESCRIPTION,
            Vr::Lo,
            pad(Vr::Lo, field),
        ));
        let names = [&name[..], &name].join(&b'\\');
        set.insert(DataElement::bytes(
            tags::OTHER_PATIENT_NAMES,
            Vr::Pn,
            pad(Vr::Pn, names),
        ));
        round_trip(&set).unwrap_or_else(|e| panic!("{term}: {e}"));

        let text = Json::dataset(&set).to_json().expect("lenient never fails");
        let object: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let values = &object[key(tags::ADMITTING_DIAGNOSES_DESCRIPTION).as_str()]["Value"];
        assert_eq!(
            values,
            &serde_json::json!([format!("A{TRAIL_BACKSLASH}"), format!("{TRAIL_BACKSLASH}B")]),
            "{term}: {text}"
        );
        let names = &object[key(tags::OTHER_PATIENT_NAMES).as_str()]["Value"];
        let name = serde_json::json!({
            "Alphabetic": format!("{TRAIL_BACKSLASH}^A"),
            "Ideographic": TRAIL_BACKSLASH.to_string(),
        });
        assert_eq!(names, &serde_json::json!([name, name]), "{term}: {text}");
    }
    // Elsewhere a character whose bytes hold a 05/12 is still replaced; one whose bytes do not
    // is kept.
    assert_eq!(encode_lossy("A\u{A5}", Some("ISO_IR 13"), Vr::Lo), b"A?");
    assert_eq!(
        encode_lossy(&TRAIL_BACKSLASH.to_string(), Some("ISO_IR 192"), Vr::Lo),
        TRAIL_BACKSLASH.to_string().as_bytes()
    );
    assert_eq!(
        encode_lossy(&TRAIL_BACKSLASH.to_string(), Some("ISO_IR 100"), Vr::Lo),
        b"?"
    );
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    #[test]
    fn what_is_encoded_decodes_to_the_same_elements(
        charset in 0..CHARSETS.len(),
        elements in proptest::collection::vec((any::<usize>(), gen_value(2)), 0..12),
        private in proptest::collection::vec(any::<u8>(), 0..9),
        pixels in proptest::option::of((
            proptest::collection::vec(any::<u32>(), 0..3),
            proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..9), 0..3),
        )),
    ) {
        // Covers: REQ-OBJ-0015
        let entries = entries();
        let mut set = item(CHARSETS[charset], None, &elements, &entries);
        // A private block with its creator.
        set.insert(DataElement::bytes(Tag::new(0x0009, 0x0010), Vr::Lo, b"ACME 1.0".to_vec()));
        set.insert(DataElement::bytes(Tag::new(0x0009, 0x1001), Vr::Un, private.clone()));
        set.insert(DataElement::bytes(Tag::new(0x0009, 0x1002), Vr::Ds, b"n/a ".to_vec()));
        if let Some((offsets, fragments)) = pixels {
            set.insert(DataElement::encapsulated_pixel_data(EncapsulatedPixelData::new(
                offsets,
                fragments,
            )));
        }
        round_trip(&set)?;
    }

    #[test]
    fn person_names_with_spaces_around_their_delimiters_are_a_fixpoint(
        charset in 0..CHARSETS.len(),
        values in proptest::collection::vec(
            proptest::collection::vec(
                proptest::sample::select(
                    &["A", "z", "é", "山", "\u{4E57}", " ", " ", "^", "^", "=", "="][..],
                ),
                0..10,
            ),
            1..4,
        ),
    ) {
        // Covers: REQ-OBJ-0013, REQ-OBJ-0015
        // Component groups with leading, inner and trailing spaces, groups of spaces only or of
        // component delimiters `^` only, and more than three groups: the trailing spaces of a
        // group are insignificant (PS3.5 Table 6.2-1, PN), and a group of delimiters alone is
        // empty (PS3.5 §7.4.1), so a name decodes to the same name, and encodes the same again,
        // by default and strictly; lossless keeps them, writing such a name whole.
        let mut set = Dataset::new();
        if let Some(term) = CHARSETS[charset] {
            set.insert(DataElement::bytes(
                tags::SPECIFIC_CHARACTER_SET,
                Vr::Cs,
                pad(Vr::Cs, term.as_bytes().to_vec()),
            ));
        }
        let field = values
            .iter()
            .map(|pieces| encode_lossy(&pieces.concat(), CHARSETS[charset], Vr::Pn))
            .collect::<Vec<_>>()
            .join(&b'\\');
        let field = pad(Vr::Pn, field);
        set.insert(DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, field.clone()));
        round_trip(&set)?;

        // Lossless keeps those spaces and empty trailing groups: such a name, and only such a
        // name, is written whole and comes back byte for byte; the decoded data set encodes to
        // the same text (`trip`). (Under a character set that does not decode here, only the
        // first.)
        let (text, decoded) = trip(&set, true);
        let back = decoded.get(tags::PATIENT_NAME).and_then(DataElement::value_bytes);
        let whole = text.contains("InlineBinary");
        if whole {
            prop_assert_eq!(back, Some(&field[..]), "{}", text);
        }
        if let Some(loses) = name_loses_bytes(&field, set.character_set()) {
            prop_assert_eq!(whole, loses, "{:?}: {}", field, text);
        }
    }

    #[test]
    fn binary_values_of_any_bits_come_back(
        bytes in proptest::collection::vec(any::<u8>(), 0..64),
    ) {
        // Covers: REQ-OBJ-0015
        // NaN, the infinities, subnormals, and 64-bit integers beyond 2^53.
        let mut set = Dataset::new();
        for (tag, vr, size) in [
            (tags::EXAMINED_BODY_THICKNESS, Vr::Fl, 4),
            (tags::TIME_RANGE, Vr::Fd, 8),
            (tags::SELECTOR_SV_VALUE, Vr::Sv, 8),
            (tags::FILE_OFFSET_IN_CONTAINER, Vr::Uv, 8),
            (tags::ROWS, Vr::Us, 2),
            (tags::TAG_ANGLE_SECOND_AXIS, Vr::Ss, 2),
            (tags::RTV_FLOW_RTP_SAMPLING_RATE, Vr::Ul, 4),
            (tags::INTEGER_NUMERIC_VALUE, Vr::Sl, 4),
            (tags::DIMENSION_INDEX_POINTER, Vr::At, 4),
            (tags::SINGLE_PRECISION_FLOATING_POINT_NUMERIC_VALUE, Vr::Of, 1),
            (tags::SELECTOR_UN_VALUE, Vr::Un, 1),
        ] {
            let whole = &bytes[..bytes.len() / size * size];
            set.insert(DataElement::bytes(tag, vr, whole.to_vec()));
        }
        round_trip(&set)?;
    }
}

/// The dictionary entries of the character-string VRs and of the binary VRs written as `Value`
/// numbers or tags: those whose values the model may not carry.
fn valued_entries() -> Vec<(Tag, Vr)> {
    entries()
        .0
        .into_iter()
        .filter(|(_, vr)| {
            vr.repertoire() != CharacterRepertoire::NotApplicable
                || matches!(
                    vr,
                    Vr::At | Vr::Fl | Vr::Fd | Vr::Sl | Vr::Ss | Vr::Sv | Vr::Ul | Vr::Us | Vr::Uv
                )
        })
        .collect()
}

/// A value field: arbitrary bytes, text of the bytes the VRs delimit and pad with, or text of
/// whole ISO 2022 escape sequences (of the code extensions of [`CHARSETS`] and others) among
/// those bytes, so that values of escape sequences alone, or of spaces before them, come up.
fn raw_field() -> impl Strategy<Value = Vec<u8>> {
    const PIECES: &[&[u8]] = &[
        b"\x1B-A", b"\x1B(B", b"\x1B$B", b"\x1B(J", b"\x1B)I", b"\x1B$)C", b" ", b"\\", b"=", b"^",
        b"A", b"\xC4", b"\xB3", b";3",
    ];
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 1..24),
        proptest::collection::vec(
            proptest::sample::select(&b"AZ09 =^\\.-\0\xC3\xA9\xFC\x1B$B("[..]),
            1..24
        ),
        proptest::collection::vec(proptest::sample::select(PIECES), 1..8)
            .prop_map(|pieces| pieces.concat()),
    ]
}

/// An element per `(pick, field)`, of a dictionary tag of `entries`.
///
/// Under code extensions, a field may hold the escape sequence of a set (0008,0005) does not
/// declare, which decoding accepts (see [`CodeExtensions`](crate::object::CodeExtensions)): the
/// encoder writes its text as `Value` only if the declared sets encode it back.
fn raw_elements(entries: &[(Tag, Vr)], fields: &[(usize, Vec<u8>)]) -> Vec<DataElement<'static>> {
    fields
        .iter()
        .map(|(pick, field)| {
            let (tag, vr) = entries[pick % entries.len()];
            DataElement::bytes(tag, vr, field.clone())
        })
        .collect()
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    #[test]
    fn lossless_gives_back_every_value_field_and_its_vr(
        charset in 0..CHARSETS.len(),
        fields in proptest::collection::vec((any::<usize>(), raw_field()), 0..10),
        nested in proptest::collection::vec((any::<usize>(), raw_field()), 0..4),
    ) {
        // Covers: REQ-OBJ-0013, REQ-OBJ-0015
        // Arbitrary bytes under the string VRs and the binary VRs written as numbers, whole
        // values or not: lossless, every element comes back with its VR, and a value field
        // written as InlineBinary byte for byte, the others as the model carries their values;
        // the decoded data set encodes to the same text. By default the elements come back too,
        // under their VR or as UN with their value field.
        //
        // Not every field of decodable text is a fixpoint of the `Value` form, which this does
        // not check. A value of escape sequences alone is an empty value, in either mode.
        let entries = valued_entries();
        let mut set = Dataset::new();
        if let Some(term) = CHARSETS[charset] {
            set.insert(DataElement::bytes(
                tags::SPECIFIC_CHARACTER_SET,
                Vr::Cs,
                pad(Vr::Cs, term.as_bytes().to_vec()),
            ));
        }
        for element in raw_elements(&entries, &fields) {
            set.insert(element);
        }
        let mut item = Dataset::new();
        for element in raw_elements(&entries, &nested) {
            item.insert(element);
        }
        set.insert(DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item]));

        let (text, decoded) = trip(&set, true);
        let object: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let check = |original: &Dataset<'_>, decoded: &Dataset<'_>, object: &serde_json::Value| {
            for element in original.iter().filter(|e| e.tag != tags::REFERENCED_IMAGE_SEQUENCE) {
                let back = decoded.get(element.tag).ok_or_else(|| {
                    TestCaseError::fail(format!("{} is missing: {text}", element.tag))
                })?;
                prop_assert_eq!(back.vr, element.vr, "{}", text);
                let attribute = &object[key(element.tag).as_str()];
                let (Some(x), Some(y)) = (element.value_bytes(), back.value_bytes()) else {
                    return Err(TestCaseError::fail(format!("{}: no bytes", element.tag)));
                };
                if attribute.get("InlineBinary").is_some() {
                    prop_assert_eq!(x, y, "{}", text);
                } else {
                    prop_assert!(
                        same_field(element.vr, x, y, original.character_set()),
                        "{} {:?} {:?}: {}", element.tag, x, y, text
                    );
                    // Lossless writes whole a name the `Value` form loses bytes of, and any text
                    // with a NUL it drops.
                    prop_assert!(
                        element.vr != Vr::Pn
                            || name_loses_bytes(x, original.character_set()) != Some(true),
                        "{} {:?}: {}", element.tag, x, text
                    );
                    prop_assert!(
                        element.vr.repertoire() == CharacterRepertoire::NotApplicable
                            || drops_nul(element.vr, x, original.character_set()) != Some(true),
                        "{} {:?}: {}", element.tag, x, text
                    );
                }
            }
            Ok(())
        };
        check(&set, &decoded, &object)?;
        let items = |set: &Dataset<'static>| {
            set.get(tags::REFERENCED_IMAGE_SEQUENCE)
                .and_then(DataElement::items)
                .map(<[Dataset<'static>]>::to_vec)
                .unwrap_or_default()
        };
        let (original_items, decoded_items) = (items(&set), items(&decoded));
        prop_assert_eq!(decoded_items.len(), 1);
        check(
            &original_items[0],
            &decoded_items[0],
            &object["00081140"]["Value"][0],
        )?;

        // By default only what does not decode is InlineBinary: the values of arbitrary bytes
        // that do decode are not all a fixpoint of the `Value` form.
        let text = Json::dataset(&set).to_json().expect("lenient never fails");
        let decoded = JsonDecoder::new()
            .dataset(&text)
            .map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
        for element in set.iter().filter(|e| e.tag != tags::REFERENCED_IMAGE_SEQUENCE) {
            let back = decoded.get(element.tag).ok_or_else(|| {
                TestCaseError::fail(format!("{} is missing: {text}", element.tag))
            })?;
            if back.vr == Vr::Un {
                prop_assert_eq!(back.value_bytes(), element.value_bytes(), "{}", text);
            } else {
                prop_assert_eq!(back.vr, element.vr, "{}", text);
            }
        }

        // Strictly, a value with an escape sequence of a set (0008,0005) does not declare fails
        // the encoding, for that reason or one met before it; what strict mode writes decodes.
        let charset = set.character_set();
        let undeclared: Vec<(bool, Tag, usize, usize)> = undeclared_escapes(&set, charset, false)
            .into_iter()
            .chain(undeclared_escapes(&original_items[0], charset, true))
            .collect();
        match Json::dataset(&set).strict().to_json() {
            Ok(text) => {
                prop_assert!(undeclared.is_empty(), "{:?}: {}", undeclared, text);
                JsonDecoder::new()
                    .dataset(&text)
                    .map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
            }
            Err(JsonError::Value {
                path,
                tag,
                reason: Reason::UndeclaredCharacterSet { index, offset },
                ..
            }) => prop_assert!(
                undeclared.contains(&(!path.is_empty(), tag, index, offset)),
                "{} {} {} {:?}",
                tag,
                index,
                offset,
                undeclared
            ),
            Err(JsonError::Value { .. }) => {}
            Err(other) => return Err(TestCaseError::fail(format!("{other}"))),
        }
    }
}

/// Each value of the elements of `set` (not those of its items) of a VR that uses (0008,0005)
/// with an escape sequence of a set `charset` does not declare, as `(nested, tag, value index,
/// offset of the first such ESC)`; none unless `charset` has code extensions.
fn undeclared_escapes(
    set: &Dataset<'_>,
    charset: SpecificCharacterSet,
    nested: bool,
) -> Vec<(bool, Tag, usize, usize)> {
    let SpecificCharacterSet::CodeExtensions(extensions) = charset else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for element in set {
        let Some(bytes) = element.value_bytes() else {
            continue;
        };
        if !element.vr.uses_specific_character_set() {
            continue;
        }
        let values = charset.split_values(element.vr, bytes).unwrap_or_default();
        for (index, value) in values.into_iter().enumerate() {
            if let Some(offset) = extensions.undeclared_escape(value) {
                found.push((nested, element.tag, index, offset));
            }
        }
    }
    found
}

#[test]
fn values_the_encoder_carries_leniently_come_back() {
    // Covers: REQ-OBJ-0015
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        b"ISO_IR 100".to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"A=B=C=D=E\\==\\=X".to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::PIXEL_SPACING,
        Vr::Ds,
        b"+1.50E+02\\n/a\\\\.5 ".to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::INSTANCE_NUMBER,
        Vr::Is,
        b" +007 ".to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::IMAGE_TYPE,
        Vr::Cs,
        b"  ORIGINAL\\ PRIMARY".to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::STUDY_DATE,
        Vr::Da,
        b"not a date".to_vec(),
    ));
    let nan = f64::from_bits(0x7FF8_0000_0000_0123);
    set.insert(DataElement::bytes(
        tags::TIME_RANGE,
        Vr::Fd,
        [nan, f64::INFINITY, -0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<u8>>(),
    ));
    // A UN read as a sequence, an item with its own character set, an empty item.
    let mut own = Dataset::new();
    own.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        b"ISO_IR 192".to_vec(),
    ));
    own.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        "山田".as_bytes().to_vec(),
    ));
    let mut inherits = Dataset::new();
    inherits.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"M\xFCller".to_vec(),
    ));
    set.insert(DataElement::new(
        Tag::new(0x0011, 0x1010),
        Vr::Un,
        Value::Sequence(vec![own, inherits, Dataset::new()]),
    ));
    set.insert(DataElement::bytes(
        Tag::new(0x0011, 0x0010),
        Vr::Lo,
        b"ACME".to_vec(),
    ));
    set.insert(DataElement::bytes(
        Tag::new(0x0008, 0x0000),
        Vr::Ul,
        0_u32.to_le_bytes().to_vec(),
    ));

    let text = Json::dataset(&set).to_json().unwrap();
    let decoded = JsonDecoder::new().dataset(&text).unwrap();
    same_dataset(&set, &decoded).unwrap();
    assert_eq!(Json::dataset(&decoded).to_json().unwrap(), text);
    assert_eq!(field(&decoded, tags::PATIENT_NAME), b"A=B=C=D=E\\\\=X ");
    assert_eq!(
        field(&decoded, tags::PIXEL_SPACING),
        b"1.50E+02\\n/a\\\\0.5 "
    );
    assert!(
        decoded.get(Tag::new(0x0008, 0x0000)).is_none(),
        "no group length"
    );
    let un = decoded.get(Tag::new(0x0011, 0x1010)).unwrap();
    assert_eq!(
        un.vr,
        Vr::Sq,
        "a UN sequence comes back as the SQ the model says it is"
    );
    let items = un.items().unwrap();
    assert_eq!(field(&items[1], tags::PATIENT_NAME), b"M\xFCller");
    assert_eq!(items[1].character_set(), SpecificCharacterSet::IsoIr100);
}

#[test]
fn fields_without_values_and_empty_names_are_a_fixpoint() {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    // A field the model carries no value of (PS3.5 §6.4, and PN names of empty groups only,
    // PS3.5 §6.2) encodes without "Value" and decodes as the empty field (§F.2.5), which
    // encodes the same. The bytes are not kept: `=` and the empty field are one to the model.
    let tag = Tag::new(0x0011, 0x1010);
    let mut fields: Vec<(Vr, String, Option<&str>)> = Vec::new();
    for (vr, sample, _) in super::super::tests::string_vr_samples() {
        let padding = if vr == Vr::Ui { "\0" } else { " " };
        // UI pads the field's end only (PS3.5 §6.2): a NULL before a backslash is a value.
        let inner = if vr == Vr::Ui { "" } else { padding };
        let multi = vr.is_backslash_delimited();
        for field in [
            padding.to_owned(),
            "\\".to_owned(),
            format!("\\{padding}"),
            format!("{inner}\\{padding}"),
            format!("{sample}\\{padding}"),
        ] {
            // Single-valued, the backslash is text (PS3.5 §6.4).
            let empty = field == padding || (multi && !field.starts_with(sample));
            fields.push((vr, field, empty.then_some("")));
        }
    }
    for (field, decoded) in [
        ("=", Some("")),
        ("= ", Some("")),
        ("==", Some("")),
        ("=\\=", Some("")),
        ("=\\DOE ", Some("\\DOE")),
        ("DOE\\==", Some("DOE\\")),
        // Component delimiters alone are the empty name too (PS3.5 §7.4.1).
        ("^", Some("")),
        ("^^^^", Some("")),
        ("^=^", Some("")),
        ("^\\^", Some("")),
        ("^\\DOE ", Some("\\DOE")),
        ("^=B ", Some("=B")),
    ] {
        fields.push((Vr::Pn, field.to_owned(), decoded));
    }
    for (vr, written, decoded) in fields {
        let set = {
            let mut set = Dataset::new();
            set.insert(DataElement::bytes(tag, vr, written.as_bytes().to_vec()));
            set
        };
        let text = Json::dataset(&set).to_json().unwrap();
        let back = JsonDecoder::new().dataset(&text).unwrap();
        same_dataset(&set, &back).unwrap_or_else(|e| panic!("{vr:?} {written:?}: {e}"));
        assert_eq!(
            Json::dataset(&back).to_json().unwrap(),
            text,
            "{vr:?} {written:?}"
        );
        if let Some(decoded) = decoded {
            assert_eq!(field(&back, tag), decoded.as_bytes(), "{vr:?} {written:?}");
            if decoded.is_empty() {
                assert!(!text.contains("Value"), "{vr:?} {written:?}: {text}");
            }
        }
    }
}

/// A data set the encoder writes something of every kind for, as the seed of the mutations.
fn seed_text() -> String {
    let mut item = Dataset::new();
    item.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        b"ISO_IR 192".to_vec(),
    ));
    item.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        "A=山=C=D".as_bytes().to_vec(),
    ));
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::IMAGE_TYPE,
        Vr::Cs,
        b"A\\B ".to_vec(),
    ));
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![item, Dataset::new()],
    ));
    set.insert(DataElement::bytes(
        tags::PIXEL_SPACING,
        Vr::Ds,
        b"1.5\\n/a".to_vec(),
    ));
    set.insert(DataElement::bytes(tags::ROWS, Vr::Us, vec![1, 2, 3, 4]));
    set.insert(DataElement::bytes(
        tags::TIME_RANGE,
        Vr::Fd,
        f64::NAN.to_le_bytes().to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::SELECTOR_SV_VALUE,
        Vr::Sv,
        i64::MIN.to_le_bytes().to_vec(),
    ));
    set.insert(DataElement::bytes(
        tags::DIMENSION_INDEX_POINTER,
        Vr::At,
        vec![0x10, 0, 0x20, 0],
    ));
    set.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData::new(vec![0], [&b"jpeg"[..]]),
    ));
    Json::dataset(&set).to_json().expect("lenient never fails")
}

/// Decodes `text` both ways, from the text and read in pieces of `sizes`; whatever it is, the
/// result is a value, never a panic, and the same whichever way it is read.
fn decode_any(text: &str, sizes: &[usize]) -> Result<(), TestCaseError> {
    super::stream_tests::agree(text, sizes)?;
    super::stream_tests::agree(&format!("[{text},{text}]"), sizes)
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(512, 4))]

    #[test]
    fn arbitrary_text_never_panics(
        text in ".{0,64}",
        sizes in proptest::collection::vec(1_usize..8, 1..4),
    ) {
        // Covers: REQ-OBJ-0015
        decode_any(&text, &sizes)?;
    }

    #[test]
    fn mutated_and_truncated_encoder_output_never_panics(
        cut in any::<prop::sample::Index>(),
        edits in proptest::collection::vec(
            (any::<prop::sample::Index>(), proptest::sample::select(&[
                '{', '}', '[', ']', '"', ',', ':', '\\', '0', '-', 'e', '.', 'n', 'A', ' ', '\n', '山',
            ][..])),
            0..4,
        ),
        sizes in proptest::collection::vec(1_usize..40, 1..4),
    ) {
        // Covers: REQ-OBJ-0015
        let seed = seed_text();
        let mut chars: Vec<char> = seed.chars().collect();
        for (at, c) in edits {
            let at = at.index(chars.len());
            chars[at] = c;
        }
        let mutated: String = chars.iter().collect();
        decode_any(&mutated, &sizes)?;
        let end = cut.index(chars.len() + 1);
        decode_any(&chars[..end].iter().collect::<String>(), &sizes)?;
    }
}
