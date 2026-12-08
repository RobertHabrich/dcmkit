//! The place of an error of the model in the text, and the result it is in: the line and column
//! of the JSON value at fault, the same from the text held whole as read from an `io::Read`.

use dcmkit_core::{Tag, Vr};
use dcmkit_dictionary::tags;
use proptest::prelude::*;

use super::stream_tests::agree;
use super::{DecodeError, JsonDecoder, JsonKind, Malformed};

/// The line and column, from 1, the column in characters, of the `nth` (from 0) occurrence of
/// `needle` in `text`.
fn place_of(text: &str, needle: &str, nth: usize) -> (usize, usize) {
    let (offset, _) = text
        .match_indices(needle)
        .nth(nth)
        .unwrap_or_else(|| panic!("{needle:?} {nth} not in {text:?}"));
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |last| last.chars().count())
        + 1;
    (line, column)
}

/// What an error of the model says: the result, the path, the tag, the reason, the line and the
/// column.
type Placed = (
    Option<usize>,
    Vec<(Tag, usize)>,
    Option<Tag>,
    Malformed,
    usize,
    usize,
);

fn placed<T: std::fmt::Debug>(result: Result<T, DecodeError>) -> Placed {
    match result {
        Err(DecodeError::Invalid {
            result,
            path,
            tag,
            reason,
            line,
            column,
        }) => (result, path, tag, reason, line, column),
        other => panic!("expected a model error, got {other:?}"),
    }
}

/// The error of the model of `text` decoded as one data set, checked to be the same read from
/// an `io::Read` in pieces.
fn one(text: &str) -> Placed {
    agree(text, &[1, 3]).unwrap_or_else(|error| panic!("{error}"));
    placed(JsonDecoder::new().dataset(text))
}

/// The error of the model of `text` decoded as an array of data sets, checked as [`one`] is.
fn many(text: &str) -> Placed {
    agree(text, &[1, 3]).unwrap_or_else(|error| panic!("{error}"));
    placed(JsonDecoder::new().datasets(text))
}

/// Checks that the error of `text` is `reason`, of `tag` at the top level, at the `nth`
/// occurrence of `needle`.
#[track_caller]
fn assert_at(text: &str, tag: Option<Tag>, reason: &Malformed, needle: &str, nth: usize) {
    let (result, path, at, found, line, column) = one(text);
    assert_eq!(result, None, "{text}");
    assert!(path.is_empty(), "{text}");
    assert_eq!(at, tag, "{text}");
    assert_eq!(&found, reason, "{text}");
    assert_eq!((line, column), place_of(text, needle, nth), "{text}");
}

#[test]
fn a_value_of_the_wrong_type_is_at_its_start() {
    // Covers: REQ-OBJ-0015
    let wrong = |at, index, expected, found| Malformed::WrongType {
        at,
        index,
        expected,
        found,
    };
    let text = r#"{"00100020":{"vr":"LO","Value":["A",2]}}"#;
    assert_at(
        text,
        Some(tags::PATIENT_ID),
        &wrong("Value", Some(1), "a string or null", JsonKind::Number),
        "2]",
        0,
    );
    let (.., line, column) = one(text);
    assert_eq!((line, column), (1, 37));

    // Each kind of value: the attribute object, the vr, the Value array, a PN group.
    assert_at(
        r#"{"00100020": [] }"#,
        Some(tags::PATIENT_ID),
        &wrong("attribute", None, "an attribute object", JsonKind::Array),
        "[",
        0,
    );
    assert_at(
        r#"{"00100020":{"vr": 1}}"#,
        Some(tags::PATIENT_ID),
        &wrong("vr", None, "a string", JsonKind::Number),
        "1}",
        0,
    );
    assert_at(
        r#"{"00100020":{"vr":"LO","Value": "A"}}"#,
        Some(tags::PATIENT_ID),
        &wrong("Value", None, "an array", JsonKind::String),
        r#""A""#,
        0,
    );
    assert_at(
        r#"{"00100010":{"vr":"PN","Value":[null,{"Alphabetic":"A","Phonetic": 1}]}}"#,
        Some(tags::PATIENT_NAME),
        &wrong("Phonetic", Some(1), "a string", JsonKind::Number),
        "1}",
        0,
    );
    assert_at(
        "[]",
        None,
        &wrong("$", None, "an object", JsonKind::Array),
        "[",
        0,
    );
}

#[test]
fn a_value_out_of_its_vr_is_at_its_start() {
    // Covers: REQ-OBJ-0015
    let text = r#"{"00280010":{"vr":"US","Value":[1, 70000]}}"#;
    assert_at(
        text,
        Some(tags::ROWS),
        &Malformed::OutOfRange { index: 1 },
        "70000",
        0,
    );
    assert_at(
        r#"{"00280010":{"vr":"US","Value":[1.5]}}"#,
        Some(tags::ROWS),
        &Malformed::NotAnInteger { index: 0 },
        "1.5",
        0,
    );
    assert_at(
        r#"{"00209165":{"vr":"AT","Value":["00100010","x"]}}"#,
        Some(tags::DIMENSION_INDEX_POINTER),
        &Malformed::BadAttributeTag { index: 1 },
        r#""x""#,
        0,
    );
    assert_at(
        r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A=B"}]}}"#,
        Some(tags::PATIENT_NAME),
        &Malformed::GroupDelimiter { index: 0 },
        r#""A=B""#,
        0,
    );
    assert_at(
        r#"{"00100020":{"vr":"XX"}}"#,
        Some(tags::PATIENT_ID),
        &Malformed::UnknownVr { vr: "XX".into() },
        r#""XX""#,
        0,
    );
    assert_at(
        r#"{"7FE00010":{"vr":"OB","InlineBinary":"AA=A"}}"#,
        Some(tags::PIXEL_DATA),
        &Malformed::Base64 { offset: 3 },
        r#""AA=A""#,
        0,
    );
    assert_at(
        r#"{"7FE00010":{"vr":"OB","Value":[1]}}"#,
        Some(tags::PIXEL_DATA),
        &Malformed::NotAllowed {
            member: "Value",
            vr: Vr::Ob,
        },
        "[1]",
        0,
    );
    assert_at(
        r#"{"00100020":{"vr":"LO","Value":[]}}"#,
        Some(tags::PATIENT_ID),
        &Malformed::EmptyValue { member: "Value" },
        "[]",
        0,
    );
    assert_at(
        r#"{"00104000":{"vr":"LT","Value":["A","B"]}}"#,
        Some(tags::PATIENT_COMMENTS),
        &Malformed::NotSingleValued { count: 2 },
        "[",
        0,
    );
}

#[test]
fn a_problem_of_an_attribute_or_member_is_at_its_key() {
    // Covers: REQ-OBJ-0015
    assert_at(
        r#"{"00100020":{"vr":"LO"}, "x":{}}"#,
        None,
        &Malformed::BadKey { key: "x".into() },
        r#""x""#,
        0,
    );
    assert_at(
        r#"{"00100020":{"vr":"LO"},"00100010":{"vr":"PN"}}"#,
        Some(tags::PATIENT_NAME),
        &Malformed::KeyOrder {
            previous: tags::PATIENT_ID,
        },
        r#""00100010""#,
        0,
    );
    assert_at(
        r#"{"00100020":{"Value":["A"]}}"#,
        Some(tags::PATIENT_ID),
        &Malformed::MissingVr,
        r#""00100020""#,
        0,
    );
    assert_at(
        r#"{"00100020":{"vr":"LO","Other":1}}"#,
        Some(tags::PATIENT_ID),
        &Malformed::UnknownMember {
            name: "Other".into(),
        },
        r#""Other""#,
        0,
    );
    assert_at(
        r#"{"00100020":{"vr":"LO","Value":["A"],"vr":"LO"}}"#,
        Some(tags::PATIENT_ID),
        &Malformed::DuplicateMember { name: "vr".into() },
        r#""vr""#,
        1,
    );
    assert_at(
        r#"{"00100020":{"vr":"LO","Value":["A"],"InlineBinary":"QQ=="}}"#,
        Some(tags::PATIENT_ID),
        &Malformed::ConflictingValues,
        r#""InlineBinary""#,
        0,
    );
    assert_at(
        r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A","Other":"B"}]}}"#,
        Some(tags::PATIENT_NAME),
        &Malformed::UnknownPersonNameGroup {
            index: 0,
            name: "Other".into(),
        },
        r#""Other""#,
        0,
    );
}

#[test]
fn a_problem_of_the_key_or_an_empty_value_is_at_it() {
    // Covers: REQ-OBJ-0015
    let group_length = Tag::new(0x0010, 0x0000);
    assert_at(
        r#"{"00100000":{"vr":"UL"}}"#,
        Some(group_length),
        &Malformed::GroupLength,
        r#""00100000""#,
        0,
    );
    assert_at(
        r#"{"FFFEE000":{"vr":"UN"}}"#,
        Some(tags::ITEM),
        &Malformed::ItemTag,
        r#""FFFEE000""#,
        0,
    );
    assert_at(
        "{\"00100020\":{\"vr\":\"LO\"},\n \"00100020\":{\"vr\":\"LO\"}}",
        Some(tags::PATIENT_ID),
        &Malformed::DuplicateKey,
        r#""00100020""#,
        1,
    );
    assert_at(
        r#"{"00081140":{"vr":"SQ","Value": []}}"#,
        Some(tags::REFERENCED_IMAGE_SEQUENCE),
        &Malformed::EmptyValue { member: "Value" },
        "[]",
        0,
    );
    assert_at(
        r#"{"7FE00010":{"vr":"OB","InlineBinary": ""}}"#,
        Some(tags::PIXEL_DATA),
        &Malformed::EmptyValue {
            member: "InlineBinary",
        },
        r#""""#,
        0,
    );
}

#[test]
fn lines_and_columns_count_line_feeds_and_characters() {
    // Covers: REQ-OBJ-0015
    let text = "{\n  \"00100020\": {\n    \"vr\": \"LO\",\n    \"Value\": [\"A\", 2]\n  }\n}\n";
    let (.., line, column) = one(text);
    assert_eq!((line, column), (4, 20));
    assert_eq!(
        JsonDecoder::new().dataset(text).unwrap_err().to_string(),
        "(0010,0020): Value[1]: expected a string or null, found a number at line 4, column 20"
    );

    // Characters before it, not bytes: two of three bytes, one of four, one of two.
    let text = r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"山田😀é"}]},"00100020":{"vr":"LO","Value":[1]}}"#;
    let (.., line, column) = one(text);
    assert_eq!((line, column), place_of(text, "1]", 0));
    let byte = text.find("1]").unwrap();
    assert_eq!(column, text[..byte].chars().count() + 1);
    assert_eq!(column, byte + 1 - 2 * 2 - 3 - 1, "counted in characters");
}

#[test]
fn an_error_in_an_item_is_at_its_place_in_the_item() {
    // Covers: REQ-OBJ-0015
    let text = "{\"00081140\":{\"vr\":\"SQ\",\"Value\":[{},\n{\"00081155\":{\"vr\":\"UI\",\"Value\":[1]}}]}}";
    let (result, path, tag, _, line, column) = one(text);
    assert_eq!(result, None);
    assert_eq!(path, [(tags::REFERENCED_IMAGE_SEQUENCE, 1)]);
    assert_eq!(tag, Some(tags::REFERENCED_SOP_INSTANCE_UID));
    assert_eq!((line, column), (2, 33));
    assert_eq!((line, column), place_of(text, "1]", 0));

    // An item that is no object, and one too deep, are at the item.
    let (.., reason, line, column) = one(r#"{"00081140":{"vr":"SQ","Value":[{}, 1]}}"#);
    assert!(matches!(
        reason,
        Malformed::WrongType { index: Some(1), .. }
    ));
    assert_eq!((line, column), (1, 37));
    let depth = JsonDecoder::MAX_DEPTH + 1;
    let mut text = r#"{"00081140":{"vr":"SQ","Value":["#.repeat(depth);
    text.push_str("\n{}");
    text.push_str(&"]}}".repeat(depth));
    let (_, path, tag, reason, line, column) = one(&text);
    assert_eq!(path.len(), JsonDecoder::MAX_DEPTH);
    assert_eq!(tag, Some(tags::REFERENCED_IMAGE_SEQUENCE));
    assert_eq!(reason, Malformed::TooDeep);
    assert_eq!((line, column), (2, 1));
}

#[test]
fn a_value_read_again_after_its_vr_is_at_its_own_place() {
    // Covers: REQ-OBJ-0015
    // Before the vr: kept, and read again once the vr is known.
    let text = r#"{"00280010":{"Value":[1, 70000],"vr":"US"}}"#;
    assert_at(
        text,
        Some(tags::ROWS),
        &Malformed::OutOfRange { index: 1 },
        "70000",
        0,
    );
    // Nested: a sequence's value before its vr, and an item's value before its own.
    let text = concat!(
        "{\"00081140\":{\"Value\":[{},\n",
        "  {\"00081150\":{\"vr\":\"UI\"},\"00081155\":{\"Value\":[\"1\",\n",
        "     2],\"vr\":\"UI\"}}],\n",
        "\"vr\":\"SQ\"}}",
    );
    let (_, path, tag, reason, line, column) = one(text);
    assert_eq!(path, [(tags::REFERENCED_IMAGE_SEQUENCE, 1)]);
    assert_eq!(tag, Some(tags::REFERENCED_SOP_INSTANCE_UID));
    assert!(matches!(
        reason,
        Malformed::WrongType { index: Some(1), .. }
    ));
    assert_eq!((line, column), (3, 6));
    // An error after the value read again is where it is, not where the value ended.
    let text = r#"{"00280010":{"Value":[1],"vr":"US","Other":1}}"#;
    assert_at(
        text,
        Some(tags::ROWS),
        &Malformed::UnknownMember {
            name: "Other".into(),
        },
        r#""Other""#,
        0,
    );
    let text = r#"{"00280010":{"Value":[1],"vr":"US"},"00280010":{"vr":"US"}}"#;
    assert_at(
        text,
        Some(tags::ROWS),
        &Malformed::DuplicateKey,
        r#""00280010""#,
        1,
    );
}

#[test]
fn text_found_unencodable_at_the_end_is_at_its_value() {
    // Covers: REQ-OBJ-0015
    // The Specific Character Set comes after the item that inherits it: the text is encoded once
    // the data set is complete, and the error is at the value, value 1 of the PN.
    let text = concat!(
        r#"{"00041220":{"vr":"SQ","Value":[{"00100010":{"vr":"PN","Value":["#,
        r#"{"Alphabetic":"é"},{"Alphabetic":"山"}]}}]},"#,
        r#""00080005":{"vr":"CS","Value":["ISO_IR 100"]}}"#,
    );
    let (result, path, tag, reason, line, column) = one(text);
    assert_eq!(result, None);
    assert_eq!(path, [(tags::DIRECTORY_RECORD_SEQUENCE, 0)]);
    assert_eq!(tag, Some(tags::PATIENT_NAME));
    assert_eq!(
        reason,
        Malformed::Unencodable {
            index: 1,
            offset: 0
        }
    );
    assert_eq!((line, column), place_of(text, r#"{"Alphabetic":"山"}"#, 0));

    // Of the Specific Character Set itself, which is in the default repertoire.
    let text = r#"{"00080005":{"vr":"CS","Value":["ISO_IR 100", "é"]}}"#;
    assert_at(
        text,
        Some(tags::SPECIFIC_CHARACTER_SET),
        &Malformed::Unencodable {
            index: 1,
            offset: 0,
        },
        r#""é""#,
        0,
    );
    // A value holding the delimiter, before the vr.
    let text = r#"{"00100020":{"Value":["A",null,"B\\C"],"vr":"LO"}}"#;
    assert_at(
        text,
        Some(tags::PATIENT_ID),
        &Malformed::Backslash { index: 2 },
        r#""B"#,
        0,
    );
}

#[test]
fn bulk_data_errors_are_at_the_uri() {
    // Covers: REQ-OBJ-0015
    let text = "{\"00283010\":{\"vr\":\"SQ\",\"Value\":[\n{\"00283006\":{\"vr\":\"OW\",\"BulkDataURI\": \"lut\"}}]}}";
    match JsonDecoder::new().dataset(text) {
        Err(DecodeError::UnresolvedBulkData {
            result: None,
            line,
            column,
            ..
        }) => assert_eq!((line, column), (2, 39)),
        other => panic!("{other:?}"),
    }
    let failing = |_: &[(Tag, usize)], _: Tag, _: Vr, _: &str| Err("gone".into());
    let error = JsonDecoder::new()
        .bulk_data(&failing)
        .dataset(text)
        .unwrap_err();
    assert!(
        matches!(
            error,
            DecodeError::BulkData {
                result: None,
                line: 2,
                column: 39,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        r#"(0028,3010)[0] > (0028,3006): cannot resolve the BulkDataURI "lut" at line 2, column 39: gone"#
    );
    // Bulk data that is not UTF-8, or not encodable once the data set is complete.
    let resolve = |text: &str, bytes: &'static [u8]| {
        let resolver = move |_: &[(Tag, usize)], _: Tag, _: Vr, _: &str| Ok(bytes.to_vec());
        placed(JsonDecoder::new().bulk_data(&resolver).dataset(text))
    };
    let text = concat!(
        r#"{"00080005":{"vr":"CS","Value":["ISO_IR 100"]},"#,
        "\n",
        r#""00104000":{"vr":"LT","BulkDataURI":"x"}}"#,
    );
    let (.., reason, line, column) = resolve(text, b"\xFF");
    assert_eq!(reason, Malformed::BulkDataNotUtf8 { offset: 0 });
    assert_eq!((line, column), (2, 37));
    let (.., reason, line, column) = resolve(text, "山".as_bytes());
    assert!(matches!(reason, Malformed::Unencodable { index: 0, .. }));
    assert_eq!((line, column), (2, 37));
}

#[test]
fn errors_of_multiple_results_name_the_result() {
    // Covers: REQ-OBJ-0015
    let text = r#"[{},{},{"00081140":{"vr":"SQ","Value":[{"00081155":{"vr":"UI","Value":[1]}}]}}]"#;
    let (result, path, tag, _, line, column) = many(text);
    assert_eq!(result, Some(2));
    assert_eq!(path, [(tags::REFERENCED_IMAGE_SEQUENCE, 0)]);
    assert_eq!(tag, Some(tags::REFERENCED_SOP_INSTANCE_UID));
    assert_eq!((line, column), place_of(text, "1]", 0));
    assert_eq!(
        JsonDecoder::new().datasets(text).unwrap_err().to_string(),
        "$[2] > (0008,1140)[0] > (0008,1155): Value[0]: expected a string or null, found a number at line 1, column 72"
    );
    // The same data set alone: no result.
    let alone = &text[7..text.len() - 1];
    let (result, ..) = one(alone);
    assert_eq!(result, None);

    // A result that is no object is in the result; an array that is none is in none.
    let (result, _, _, reason, line, column) = many("[{},\n 1]");
    assert_eq!(result, Some(1));
    assert!(matches!(
        reason,
        Malformed::WrongType {
            at: "$",
            index: Some(1),
            ..
        }
    ));
    assert_eq!((line, column), (2, 2));
    let (result, .., line, column) = many(" {}");
    assert_eq!((result, line, column), (None, 1, 2));

    // Found once the data set is complete, and a BulkDataURI.
    let text = r#"[{"00100020":{"vr":"LO","Value":["A\\B"]}}]"#;
    let (result, ..) = many(text);
    assert_eq!(result, Some(0));
    let text = r#"[{},{"7FE00010":{"vr":"OB","BulkDataURI":"x"}}]"#;
    let error = JsonDecoder::new().datasets(text).unwrap_err();
    assert!(
        matches!(
            error,
            DecodeError::UnresolvedBulkData {
                result: Some(1),
                line: 1,
                column: 42,
                ..
            }
        ),
        "{error:?}"
    );
    assert!(error.to_string().starts_with("$[1] > (7FE0,0010): "));
    let failing = |_: &[(Tag, usize)], _: Tag, _: Vr, _: &str| Err("gone".into());
    assert!(matches!(
        JsonDecoder::new().bulk_data(&failing).datasets(text),
        Err(DecodeError::BulkData {
            result: Some(1),
            ..
        })
    ));
    // Syntax errors are at their place as before, in no result.
    assert!(matches!(
        JsonDecoder::new().datasets("[{},{]"),
        Err(DecodeError::Syntax {
            line: 1,
            column: 6,
            ..
        })
    ));
}

/// The tokens of a text with an error of the model, the index of the token the error is at, and
/// whether the text is an array of results.
const TEMPLATES: &[(&[&str], usize, bool)] = &[
    // A value of the wrong type, at index 1.
    (
        &[
            "{",
            r#""00100020""#,
            ":",
            "{",
            r#""vr""#,
            ":",
            r#""LO""#,
            ",",
            r#""Value""#,
            ":",
            "[",
            r#""é""#,
            ",",
            "2",
            "]",
            "}",
            "}",
        ],
        13,
        false,
    ),
    // Read again after its vr.
    (
        &[
            "{",
            r#""00280010""#,
            ":",
            "{",
            r#""Value""#,
            ":",
            "[",
            "1",
            ",",
            "70000",
            "]",
            ",",
            r#""vr""#,
            ":",
            r#""US""#,
            "}",
            "}",
        ],
        9,
        false,
    ),
    // Text found unencodable once the data set, whose character set comes after, is complete.
    (
        &[
            "{",
            r#""00041220""#,
            ":",
            "{",
            r#""vr""#,
            ":",
            r#""SQ""#,
            ",",
            r#""Value""#,
            ":",
            "[",
            "{",
            r#""00100010""#,
            ":",
            "{",
            r#""vr""#,
            ":",
            r#""PN""#,
            ",",
            r#""Value""#,
            ":",
            "[",
            r#"{"Alphabetic":"é"}"#,
            ",",
            r#"{"Alphabetic":"山"}"#,
            "]",
            "}",
            "}",
            "]",
            "}",
            ",",
            r#""00080005""#,
            ":",
            "{",
            r#""vr""#,
            ":",
            r#""CS""#,
            ",",
            r#""Value""#,
            ":",
            "[",
            r#""ISO_IR 100""#,
            "]",
            "}",
            "}",
        ],
        24,
        false,
    ),
    // A key out of order, in the second result.
    (
        &[
            "[",
            "{",
            "}",
            ",",
            "{",
            r#""00100020""#,
            ":",
            "{",
            r#""vr""#,
            ":",
            r#""LO""#,
            "}",
            ",",
            r#""00100010""#,
            ":",
            "{",
            r#""vr""#,
            ":",
            r#""PN""#,
            "}",
            "}",
            "]",
        ],
        13,
        true,
    ),
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(if cfg!(miri) { 4 } else { 128 }))]

    #[test]
    fn the_place_is_that_of_the_value_however_the_text_is_spaced(
        template in 0..TEMPLATES.len(),
        gaps in proptest::collection::vec("[ \t\r\n]{0,3}", 64),
        sizes in proptest::collection::vec(1_usize..6, 1..4),
    ) {
        // Covers: REQ-OBJ-0015
        let (tokens, target, results) = TEMPLATES[template];
        let mut text = String::new();
        let mut expected = (0, 0);
        for (i, token) in tokens.iter().enumerate() {
            text.push_str(&gaps[i % gaps.len()]);
            if i == target {
                let line = text.matches('\n').count() + 1;
                let column = text.rsplit('\n').next().map_or(0, |last| last.chars().count()) + 1;
                expected = (line, column);
            }
            text.push_str(token);
        }
        agree(&text, &sizes)?;
        let error = if results {
            JsonDecoder::new().datasets(&text).map(|_| ())
        } else {
            JsonDecoder::new().dataset(&text).map(|_| ())
        };
        let (result, .., line, column) = placed(error);
        prop_assert_eq!((line, column), expected, "{:?}", text);
        prop_assert_eq!(result, results.then_some(1));
    }
}
