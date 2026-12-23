//! Decoding from an `io::Read`: the same data sets and the same errors as from the text held
//! whole, however the reader splits the bytes.

use std::io::{self, Read};

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use proptest::prelude::*;

use super::super::Json;
use super::{Base64, DecodeError, JsonDecoder, Malformed, SyntaxError};
use crate::object::{DataElement, Dataset, TagPath};

/// A reader of `bytes` that returns at most the next of `sizes` bytes per read, cycling through
/// them, and is interrupted once before every `interrupt`th read if that is not zero.
struct Chunked<'a> {
    bytes: &'a [u8],
    sizes: &'a [usize],
    reads: usize,
    interrupt: usize,
    interrupted: bool,
}

impl<'a> Chunked<'a> {
    const fn new(bytes: &'a [u8], sizes: &'a [usize]) -> Self {
        Self {
            bytes,
            sizes,
            reads: 0,
            interrupt: 0,
            interrupted: false,
        }
    }
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.interrupt > 0 && self.reads.is_multiple_of(self.interrupt) && !self.interrupted {
            self.interrupted = true;
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.interrupted = false;
        let size = self
            .sizes
            .get(self.reads % self.sizes.len().max(1))
            .copied()
            .unwrap_or(usize::MAX)
            .max(1);
        self.reads += 1;
        let n = size.min(buf.len()).min(self.bytes.len());
        let (head, rest) = self.bytes.split_at(n);
        buf[..n].copy_from_slice(head);
        self.bytes = rest;
        Ok(n)
    }
}

/// A reader of `bytes` that fails with `kind` once they are read.
struct Failing<'a> {
    bytes: &'a [u8],
    kind: io::ErrorKind,
}

impl Read for Failing<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.bytes.is_empty() {
            return Err(self.kind.into());
        }
        self.bytes.read(buf)
    }
}

/// What decoding gave, as text: the data sets, or the error. `DecodeError` is not `PartialEq`.
fn outcome<T: std::fmt::Debug>(result: &Result<T, DecodeError>) -> String {
    format!("{result:?}")
}

/// Decodes `bytes` from a reader that splits them as `sizes` say, as one data set and as an
/// array of them.
fn read_both(
    bytes: &[u8],
    sizes: &[usize],
) -> (
    Result<Dataset<'static>, DecodeError>,
    Result<Vec<Dataset<'static>>, DecodeError>,
) {
    (
        JsonDecoder::new().read_dataset(Chunked::new(bytes, sizes)),
        JsonDecoder::new().read_datasets(Chunked::new(bytes, sizes)),
    )
}

/// Checks that `text` decodes from a reader as it does from the text, with the same data sets or
/// the same error, read whole, a byte at a time, in pieces of `sizes`, and interrupted; and that
/// the results of an array read one at a time, collected, are those of the array read whole.
pub(super) fn agree(text: &str, sizes: &[usize]) -> Result<(), TestCaseError> {
    let decoder = JsonDecoder::new();
    let one = outcome(&decoder.dataset(text));
    let many = outcome(&decoder.datasets(text));
    for sizes in [&[usize::MAX][..], &[1], sizes] {
        let (read_one, read_many) = read_both(text.as_bytes(), sizes);
        prop_assert_eq!(&outcome(&read_one), &one, "{:?} read as {:?}", text, sizes);
        prop_assert_eq!(
            &outcome(&read_many),
            &many,
            "{:?} read as {:?}",
            text,
            sizes
        );
        let results = decoder
            .read_results(Chunked::new(text.as_bytes(), sizes))
            .collect::<Result<Vec<_>, _>>();
        prop_assert_eq!(
            &outcome(&results),
            &many,
            "{:?} read one at a time as {:?}",
            text,
            sizes
        );
    }
    let mut interrupted = Chunked::new(text.as_bytes(), sizes);
    interrupted.interrupt = 2;
    prop_assert_eq!(
        &outcome(&decoder.read_dataset(interrupted)),
        &one,
        "{:?} interrupted",
        text
    );
    Ok(())
}

fn assert_agree(text: &str, sizes: &[usize]) {
    agree(text, sizes).unwrap_or_else(|error| panic!("{error}"));
}

/// The syntax error of reading `bytes`, whole and a byte at a time: line, column, reason.
fn read_syntax(bytes: &[u8]) -> (usize, usize, SyntaxError) {
    let whole = JsonDecoder::new().read_dataset(bytes);
    let split = JsonDecoder::new().read_dataset(Chunked::new(bytes, &[1]));
    assert_eq!(outcome(&whole), outcome(&split), "{bytes:?}");
    match whole {
        Err(DecodeError::Syntax {
            line,
            column,
            reason,
        }) => (line, column, reason),
        other => panic!("expected a syntax error for {bytes:?}, got {other:?}"),
    }
}

/// A text of `size` bytes or more in which a 4-byte character starts at each of `starts`, in
/// one LT value under `ISO_IR 192`.
fn text_with_characters_at(starts: &[usize], size: usize) -> String {
    let mut text = String::from(
        r#"{"00080005":{"vr":"CS","Value":["ISO_IR 192"]},"00104000":{"vr":"LT","Value":[""#,
    );
    for &start in starts {
        while text.len() < start {
            text.push('a');
        }
        text.push('😀');
    }
    while text.len() < size {
        text.push('é');
    }
    text.push_str(r#""]}}"#);
    text
}

#[test]
fn characters_split_across_buffer_refills_are_read() {
    // Covers: REQ-OBJ-0015
    const BUFFER: usize = 64 * 1024;
    if cfg!(miri) {
        // A buffer's worth of text a byte at a time is too slow under Miri; the pieces below
        // split characters all the same.
        assert_agree(&text_with_characters_at(&[90, 101], 120), &[3, 5, 7]);
        return;
    }
    for shift in 0..4 {
        let text = text_with_characters_at(&[BUFFER - 4 + shift, 2 * BUFFER - 2], 2 * BUFFER + 9);
        let set = JsonDecoder::new()
            .read_dataset(text.as_bytes())
            .expect("decodes");
        assert_eq!(set, JsonDecoder::new().dataset(&text).expect("decodes"));
        assert_agree(&text, &[4093, 7, 1]);
    }
}

#[test]
fn bytes_that_are_not_utf8_are_a_syntax_error_where_they_begin() {
    // Covers: REQ-OBJ-0015
    let lt = |bytes: &[u8]| {
        let mut text = br#"{"00104000":{"vr":"LT","Value":[""#.to_vec();
        text.extend_from_slice(bytes);
        text.extend_from_slice(br#""]}}"#);
        text
    };
    let string_column = 34;
    for (bytes, at) in [
        (&b"\xFF"[..], 0),
        (b"ab\xC3(", 2),
        (b"\xC3\xA9\xC0\x80", 1),      // overlong
        (b"a\xC1\xBF", 1),             // overlong
        (b"a\xE0\x9F\xBF", 1),         // overlong
        (b"a\xF0\x8F\xBF\xBF", 1),     // overlong
        (b"a\xF5\x80\x80\x80", 1),     // no lead byte
        (b"a\xED\xA0\x80", 1),         // a surrogate
        (b"a\xF4\x90\x80\x80", 1),     // beyond U+10FFFF
        (b"\xE6\x97", 0),              // cut short by the quote
        (b"\xE6\x97\\n", 0),           // cut short by an escape
        (b"x\xF0\x9F\x98\x80\x80", 2), // a continuation byte alone
    ] {
        assert_eq!(
            read_syntax(&lt(bytes)),
            (1, string_column + at, SyntaxError::InvalidUtf8),
            "{bytes:?}"
        );
    }
    // Outside a string: a character that cannot be there, if it is one.
    assert_eq!(
        read_syntax(b"{}\n \xC3\xA9"),
        (2, 2, SyntaxError::Unexpected { found: 'é' })
    );
    assert_eq!(read_syntax(b"{}\n \xC3"), (2, 2, SyntaxError::InvalidUtf8));
    assert_eq!(read_syntax(b"\xFF{}"), (1, 1, SyntaxError::InvalidUtf8));
    // A byte order mark of UTF-16 is no UTF-8.
    assert_eq!(
        read_syntax(b"\xFF\xFE{\0}\0"),
        (1, 1, SyntaxError::InvalidUtf8)
    );
    // The text ends inside a character of a string.
    assert_eq!(
        read_syntax(b"{\"a\xE6\x97"),
        (1, 4, SyntaxError::InvalidUtf8)
    );
    assert_eq!(
        JsonDecoder::new()
            .read_dataset(&b"{\"\xFF\":1}"[..])
            .unwrap_err()
            .to_string(),
        "not JSON at line 1, column 3: bytes that are not UTF-8"
    );
}

#[test]
fn a_byte_order_mark_is_skipped_however_it_is_split() {
    // Covers: REQ-OBJ-0015
    let text = "\u{FEFF}{\"00100020\":{\"vr\":\"LO\",\"Value\":[\"ID\"]}}";
    assert_agree(text, &[1, 2]);
    assert_agree("\u{FEFF} x", &[2]);
    assert_eq!(
        read_syntax("\u{FEFF}{}x".as_bytes()),
        (1, 4, SyntaxError::Unexpected { found: 'x' })
    );
    // A byte order mark cut short is no character.
    assert_eq!(read_syntax(b"\xEF\xBB"), (1, 1, SyntaxError::InvalidUtf8));
}

#[test]
fn errors_of_the_reader_are_io_errors_and_interruptions_are_retried() {
    // Covers: REQ-OBJ-0015
    let text = br#"{"00100020":{"vr":"LO","Value":["ID"]}}"#;
    for cut in [0, 1, 20, text.len()] {
        let reader = Failing {
            bytes: &text[..cut],
            kind: io::ErrorKind::ConnectionReset,
        };
        match JsonDecoder::new().read_dataset(reader) {
            Err(DecodeError::Io(error)) => {
                assert_eq!(error.kind(), io::ErrorKind::ConnectionReset, "{cut}");
            }
            other => panic!("{cut}: expected an I/O error, got {other:?}"),
        }
    }
    let error = JsonDecoder::new()
        .read_datasets(Failing {
            bytes: b"[{},",
            kind: io::ErrorKind::TimedOut,
        })
        .unwrap_err();
    assert!(matches!(&error, DecodeError::Io(e) if e.kind() == io::ErrorKind::TimedOut));
    assert!(
        error.to_string().starts_with("cannot read the JSON text: "),
        "{error}"
    );
    assert!(std::error::Error::source(&error).is_some());

    let mut interrupted = Chunked::new(text, &[5]);
    interrupted.interrupt = 1;
    let set = JsonDecoder::new()
        .read_dataset(interrupted)
        .expect("interruptions are retried");
    assert_eq!(
        set.get(tags::PATIENT_ID).and_then(DataElement::value_bytes),
        Some(&b"ID"[..])
    );
}

#[test]
fn a_bound_on_the_reader_ends_the_text() {
    // Covers: REQ-OBJ-0015
    let text = br#"{"00100020":{"vr":"LO","Value":["ID"]}}  "#;
    assert!(JsonDecoder::new().read_dataset(text.take(39)).is_ok());
    assert!(matches!(
        JsonDecoder::new().read_dataset(text.take(38)),
        Err(DecodeError::Syntax {
            line: 1,
            column: 39,
            reason: SyntaxError::UnexpectedEnd
        })
    ));
}

#[test]
fn trailing_text_is_an_error_at_its_place() {
    // Covers: REQ-OBJ-0015
    for text in ["{}\n  x", "{} {}", "[{}] ]", "{}\u{0}", "{} é"] {
        assert_agree(text, &[1]);
    }
    assert_eq!(
        read_syntax(b"{}\n  x"),
        (2, 3, SyntaxError::Unexpected { found: 'x' })
    );
}

/// An attribute object with its value member before its `vr`.
fn value_first(member: &str, value: &str, vr: &str) -> String {
    format!(r#"{{"{member}":{value},"vr":"{vr}"}}"#)
}

#[test]
fn a_value_before_the_vr_is_kept_and_read_again() {
    // Covers: REQ-OBJ-0015
    // Nested: a sequence's value before its VR, holding items with values before theirs.
    let item = format!(
        r#"{{"00081150":{},"00081155":{}}}"#,
        value_first("Value", r#"[ "1.2.3.4" ]"#, "UI"),
        value_first("Value", "[\n\"1.2.3\"\n]", "UI"),
    );
    let text = format!(
        r#"{{"00081140":{},"00280010":{},"7FE00010":{}}}"#,
        value_first("Value", &format!("[{item},{item}]"), "SQ"),
        value_first("Value", "[2]", "US"),
        value_first("InlineBinary", r#""AAEC\/w==""#, "OB"),
    );
    let set = JsonDecoder::new()
        .read_dataset(Chunked::new(text.as_bytes(), &[1]))
        .expect("decodes");
    assert_eq!(
        set.get_path(&TagPath::from_element_path(
            &[(tags::REFERENCED_IMAGE_SEQUENCE, 1)],
            tags::REFERENCED_SOP_INSTANCE_UID
        ))
        .and_then(DataElement::value_bytes),
        Some(&b"1.2.3\0"[..])
    );
    assert_eq!(
        set.get(tags::PIXEL_DATA).and_then(DataElement::value_bytes),
        Some(&[0, 1, 2, 0xFF][..])
    );
    assert_agree(&text, &[2, 3, 5]);

    // Errors in a value read again are those of the text.
    for text in [
        format!(
            r#"{{"00280010":{}}}"#,
            value_first("Value", "[70000]", "US")
        ),
        format!(r#"{{"00280010":{}}}"#, value_first("Value", "[1]", "OB")),
        format!(
            r#"{{"00280010":{}}}"#,
            value_first("InlineBinary", r#""AA=A""#, "OB")
        ),
        format!(
            r#"{{"00081140":{}}}"#,
            value_first(
                "Value",
                r#"[{"00100010":{"Value":[{"X":"A"}],"vr":"PN"}}]"#,
                "SQ"
            )
        ),
        format!(
            "{{\"00081140\":{}}}",
            value_first(
                "Value",
                "[\n{\"00100010\":{\"Value\":[1],\"vr\":\"PN\"}}]",
                "SQ"
            )
        ),
        format!(r#"{{"00280010":{}"#, value_first("Value", "[1]", "US")),
        r#"{"00280010":{"Value":[1],"vr":"US","Value":[2]}}"#.to_owned(),
    ] {
        assert_agree(&text, &[1, 4]);
    }
}

#[test]
fn a_large_inline_binary_is_decoded_as_it_is_read() {
    // Covers: REQ-OBJ-0015
    let size = if cfg!(miri) { 3_000 } else { 300_000 };
    let bytes: Vec<u8> = (0..=250).cycle().step_by(7).take(size).collect();
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, bytes.clone()));
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x1001),
        Vr::Un,
        bytes.clone(),
    ));
    let text = Json::dataset(&set).to_json().expect("encodes");
    let decoded = JsonDecoder::new()
        .read_dataset(Chunked::new(text.as_bytes(), &[4096, 1, 777]))
        .expect("decodes");
    assert_eq!(decoded, set);

    // Before its VR, it is kept as written, across refills of the buffer, and read again.
    let base64 = text
        .split(r#""InlineBinary":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("an InlineBinary");
    let text = format!(
        r#"{{"7FE00010":{}}}"#,
        value_first("InlineBinary", &format!("\"{base64}\""), "OB")
    );
    let decoded = JsonDecoder::new()
        .read_dataset(Chunked::new(text.as_bytes(), &[4096, 1, 777]))
        .expect("decodes");
    assert_eq!(
        decoded
            .get(tags::PIXEL_DATA)
            .and_then(DataElement::value_bytes),
        Some(&bytes[..])
    );
    // An error at its end is found at the same place.
    let bad = text.replacen(r#"","vr""#, r#"A","vr""#, 1);
    let error = JsonDecoder::new().read_dataset(bad.as_bytes()).unwrap_err();
    let DecodeError::Invalid { reason, .. } = &error else {
        panic!("expected a model error, got {error:?}");
    };
    assert_eq!(
        *reason,
        Malformed::Base64 {
            offset: base64.len() + 1
        }
    );
    assert_eq!(
        outcome(&JsonDecoder::new().dataset(&bad)),
        outcome(&Err::<(), _>(error))
    );
}

#[test]
fn base64_errors_are_at_the_same_place_read_in_pieces() {
    // Covers: REQ-OBJ-0015
    for base64 in [
        "",
        "Zg",
        "Zg=",
        "Zh==",
        "Zm9=",
        "Z===",
        "Zg==Zg==",
        "Zm 9",
        "Zm-v",
        "Zm9v\\n",
        "Zg==",
        "Zm9vYmFy",
        "Zm9vYg=",
        "Zm9vYg=x",
        "Zm\\/v",
        "\\u005Am8=",
        "Zm9vYmE=Zm9v",
        "é===",
    ] {
        let text = format!(r#"{{"00020001":{{"vr":"OB","InlineBinary":"{base64}"}}}}"#);
        assert_agree(&text, &[1, 2, 3]);
    }
}

#[test]
fn sequences_read_nest_at_most_max_depth_deep() {
    // Covers: REQ-OBJ-0015
    let nested = |depth: usize| {
        let mut text = String::new();
        for _ in 0..depth {
            text.push_str(r#"{"00081140":{"vr":"SQ","Value":["#);
        }
        text.push_str(r#"{"00100020":{"vr":"LO","Value":["X"]}}"#);
        for _ in 0..depth {
            text.push_str("]}}");
        }
        text
    };
    let at = vec![(tags::REFERENCED_IMAGE_SEQUENCE, 0); JsonDecoder::MAX_DEPTH];
    let set = JsonDecoder::new()
        .read_dataset(nested(JsonDecoder::MAX_DEPTH).as_bytes())
        .expect("decodes");
    assert!(
        set.get_path(&TagPath::from_element_path(&at, tags::PATIENT_ID))
            .is_some()
    );
    match JsonDecoder::new().read_dataset(nested(JsonDecoder::MAX_DEPTH + 1).as_bytes()) {
        Err(DecodeError::Invalid {
            path,
            reason: Malformed::TooDeep,
            ..
        }) => assert_eq!(path, at),
        other => panic!("expected TooDeep, got {other:?}"),
    }
    // Deep JSON skipped before a VR is walked on the heap, and kept.
    let depth = if cfg!(miri) { 500 } else { 100_000 };
    let deep = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let text = format!(r#"{{"00100020":{}}}"#, value_first("Value", &deep, "LO"));
    assert_agree(&text, &[4096]);
}

/// Bytes for a string: any, but for the quote, the reverse solidus and the control characters,
/// text with one byte changed or cut short, or a lead byte and what may or may not continue it,
/// at the edges of the ranges of RFC 3629 §4.
fn string_bytes() -> impl Strategy<Value = Vec<u8>> {
    let clean = |mut bytes: Vec<u8>| {
        for byte in &mut bytes {
            if *byte == b'"' || *byte == b'\\' || *byte < 0x20 {
                *byte = b'a';
            }
        }
        bytes
    };
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..12).prop_map(clean),
        (
            "[a-zé山😀]{0,6}",
            any::<prop::sample::Index>(),
            any::<u8>(),
            any::<bool>()
        )
            .prop_map(move |(text, at, byte, cut)| {
                let mut bytes = text.into_bytes();
                if !bytes.is_empty() {
                    let at = at.index(bytes.len());
                    if cut {
                        bytes.truncate(at);
                    } else {
                        bytes[at] = byte;
                    }
                }
                clean(bytes)
            }),
        (
            "[a-z]{1,2}",
            proptest::sample::select(
                &[
                    0xBF_u8, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xE1, 0xEC, 0xED, 0xEE, 0xEF, 0xF0,
                    0xF1, 0xF3, 0xF4, 0xF5,
                ][..]
            ),
            proptest::collection::vec(
                proptest::sample::select(&[0x7F_u8, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0][..]),
                0..4,
            ),
        )
            .prop_map(move |(text, lead, rest)| {
                let mut bytes = text.into_bytes();
                bytes.push(lead);
                bytes.extend(rest);
                clean(bytes)
            }),
    ]
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    #[test]
    fn strings_are_utf8_or_an_error_at_the_first_byte_that_is_not(
        bytes in string_bytes(),
        sizes in proptest::collection::vec(1_usize..6, 1..4),
    ) {
        // Covers: REQ-OBJ-0015
        let prefix = concat!(
            r#"{"00080005":{"vr":"CS","Value":["ISO_IR 192"]},"#,
            r#""00104000":{"vr":"LT","Value":[""#,
        );
        let mut text = prefix.as_bytes().to_vec();
        text.extend_from_slice(&bytes);
        text.extend_from_slice(br#""]}}"#);
        let read = JsonDecoder::new().read_dataset(Chunked::new(&text, &sizes));
        match std::str::from_utf8(&bytes) {
            Ok(value) => {
                let set = read.map_err(|e| TestCaseError::fail(format!("{e}")))?;
                let mut field = value.as_bytes().to_vec();
                if field.len() % 2 == 1 {
                    field.push(b' ');
                }
                prop_assert_eq!(
                    set.get(tags::PATIENT_COMMENTS).and_then(DataElement::value_bytes),
                    Some(&field[..])
                );
            }
            Err(error) => {
                let valid = std::str::from_utf8(&bytes[..error.valid_up_to()])
                    .map_or(0, |text| text.chars().count());
                let column = prefix.len() + 1 + valid;
                let found = match &read {
                    Err(DecodeError::Syntax { line, column, reason }) => {
                        Some((*line, *column, *reason))
                    }
                    _ => None,
                };
                prop_assert_eq!(
                    found,
                    Some((1, column, SyntaxError::InvalidUtf8)),
                    "{:?}: {:?}",
                    bytes,
                    read
                );
            }
        }
    }
}

/// The text before a string the decoder does not keep, but reads and drops: a key, a member name,
/// a VR, a person name's component group, an AT value, an FD value, an SV value.
const LENT_STRINGS: [&str; 7] = [
    r#"{""#,
    r#"{"00100010":{""#,
    r#"{"00100010":{"vr":""#,
    r#"{"00100010":{"vr":"PN","Value":[{""#,
    r#"{"00209165":{"vr":"AT","Value":[""#,
    r#"{"00081163":{"vr":"FD","Value":[""#,
    r#"{"00720082":{"vr":"SV","Value":[""#,
];

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    #[test]
    fn strings_read_and_dropped_are_utf8_or_an_error_at_the_first_byte_that_is_not(
        place in 0..LENT_STRINGS.len(),
        escape in any::<bool>(),
        bytes in string_bytes(),
        sizes in proptest::collection::vec(1_usize..6, 1..4),
    ) {
        // Covers: REQ-OBJ-0015
        let prefix = LENT_STRINGS[place];
        let mut text = prefix.as_bytes().to_vec();
        // An escape first, so that the string is not lent from the text as it is.
        let escape = if escape { "\\u0041" } else { "" };
        text.extend_from_slice(escape.as_bytes());
        text.extend_from_slice(&bytes);
        text.extend_from_slice(br#""}"#);
        if let Ok(text) = std::str::from_utf8(&text) {
            return agree(text, &sizes);
        }
        let read = JsonDecoder::new().read_dataset(Chunked::new(&text, &sizes));
        let valid = std::str::from_utf8(&bytes)
            .map_or_else(|error| error.valid_up_to(), |_| bytes.len());
        let valid = std::str::from_utf8(&bytes[..valid]).map_or(0, |text| text.chars().count());
        let column = prefix.len() + escape.len() + 1 + valid;
        let found = match &read {
            Err(DecodeError::Syntax { line, column, reason }) => Some((*line, *column, *reason)),
            _ => None,
        };
        prop_assert_eq!(
            found,
            Some((1, column, SyntaxError::InvalidUtf8)),
            "{:?}: {:?}",
            text,
            read
        );
    }
}

/// What `Base64` makes of `text` given in the pieces that end at `cuts`: the length and the
/// result.
fn base64_in_pieces(text: &[u8], cuts: &[usize]) -> (usize, Result<Vec<u8>, usize>) {
    let mut base64 = Base64::default();
    let mut start = 0;
    for &cut in cuts.iter().chain([&text.len()]) {
        let end = cut.clamp(start, text.len());
        base64.push(&text[start..end]);
        start = end;
    }
    (base64.length, base64.finish())
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(512, 4))]

    #[test]
    fn base64_decodes_the_same_however_it_is_split(
        text in "[A-Za-z0-9+/=]{0,24}|[A-Za-z0-9+/=é -]{0,24}",
        mut cuts in proptest::collection::vec(0_usize..30, 0..6),
    ) {
        // Covers: REQ-OBJ-0015
        cuts.sort_unstable();
        let bytes = text.as_bytes();
        let whole = base64_in_pieces(bytes, &[]);
        let every: Vec<usize> = (0..bytes.len()).collect();
        prop_assert_eq!(&base64_in_pieces(bytes, &cuts), &whole);
        prop_assert_eq!(&base64_in_pieces(bytes, &every), &whole);
        // A character at a time, as before the quanta were decoded in bulk.
        let mut bytewise = Base64::default();
        bytewise.push_bytes(bytes);
        prop_assert_eq!((bytewise.length, bytewise.finish()), whole);
    }
}
