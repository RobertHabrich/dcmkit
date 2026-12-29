//! Reading the results of a search one at a time (`JsonDecoder::read_results`): the data sets
//! and errors of the array read whole, in order, the error last, and the text read as far as the
//! results taken need.

use std::cell::Cell;
use std::io::{self, Read};

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use proptest::prelude::*;

use super::super::reader::BUFFER_SIZE;
use super::{DecodeError, JsonDecoder, JsonKind, Malformed, SyntaxError};
use crate::object::{DataElement, Dataset};

/// The items `read_results` yields for `text`, read whole, each as text: the data sets, or the
/// error. `DecodeError` is not `PartialEq`.
fn items(decoder: &JsonDecoder<'_>, text: &str) -> Vec<Result<Dataset<'static>, String>> {
    decoder
        .read_results(text.as_bytes())
        .map(|item| item.map_err(|error| format!("{error:?}")))
        .collect()
}

/// A result whose Study Instance UID (0020,000D) is `uid`.
fn study(uid: &str) -> String {
    format!(r#"{{"0020000D":{{"vr":"UI","Value":["{uid}"]}}}}"#)
}

/// The Study Instance UID of `set`, as its value field.
fn uid_of<'a>(set: &'a Dataset<'static>) -> Option<&'a [u8]> {
    set.get(tags::STUDY_INSTANCE_UID)
        .and_then(DataElement::value_bytes)
}

#[test]
fn results_are_those_of_the_array_read_whole() {
    // Covers: REQ-OBJ-0015
    let decoder = JsonDecoder::new();
    let text = format!(
        "[{},{}, {} ,\n{{}}]",
        study("1.2.3"),
        study("1.2.4"),
        study("1.2.5")
    );
    let read: Vec<_> = decoder
        .read_results(text.as_bytes())
        .collect::<Result<_, _>>()
        .expect("decodes");
    assert_eq!(read, decoder.datasets(&text).expect("decodes"));
    assert_eq!(
        read,
        decoder.read_datasets(text.as_bytes()).expect("decodes")
    );
    let uids: Vec<_> = read.iter().map(uid_of).collect();
    assert_eq!(
        uids,
        [
            Some(&b"1.2.3\0"[..]),
            Some(&b"1.2.4\0"[..]),
            Some(&b"1.2.5\0"[..]),
            None
        ]
    );
}

#[test]
fn an_empty_array_has_no_results() {
    // Covers: REQ-OBJ-0015
    let decoder = JsonDecoder::new();
    for text in ["[]", " [ ]\n", "\u{FEFF}[\t]"] {
        let mut results = decoder.read_results(text.as_bytes());
        assert!(results.next().is_none(), "{text:?}");
        assert!(results.next().is_none(), "{text:?}");
    }
}

#[test]
fn an_error_of_a_result_names_it_and_ends_the_results() {
    // Covers: REQ-OBJ-0015
    let decoder = JsonDecoder::new();
    let text = format!(
        r#"[{},{},{{"00280010":{{"vr":"US","Value":[70000]}}}},{}]"#,
        study("1.2.3"),
        study("1.2.4"),
        study("1.2.6")
    );
    let mut results = decoder.read_results(text.as_bytes());
    for uid in [&b"1.2.3\0"[..], b"1.2.4\0"] {
        let set = results.next().expect("a result").expect("decodes");
        assert_eq!(uid_of(&set), Some(uid));
    }
    match results.next() {
        Some(Err(DecodeError::Invalid {
            result: Some(2),
            tag: Some(tags::ROWS),
            reason: Malformed::OutOfRange { index: 0 },
            ..
        })) => {}
        other => panic!("{other:?}"),
    }
    // Fused: the result after the bad one is not read.
    assert!(results.next().is_none());
    assert!(results.next().is_none());

    // A result that is no object, and a BulkDataURI without a resolver or that it fails on.
    let mut results = decoder.read_results(&b"[{},[]]"[..]);
    assert!(results.next().expect("a result").is_ok());
    match results.next() {
        Some(Err(DecodeError::Invalid {
            result: Some(1),
            tag: None,
            reason:
                Malformed::WrongType {
                    at: "$",
                    index: Some(1),
                    expected: "an object",
                    found: JsonKind::Array,
                },
            ..
        })) => {}
        other => panic!("{other:?}"),
    }
    assert!(results.next().is_none());
    let text = br#"[{"7FE00010":{"vr":"OB","BulkDataURI":"x"}},{}]"#;
    let mut results = decoder.read_results(&text[..]);
    assert!(matches!(
        results.next(),
        Some(Err(DecodeError::UnresolvedBulkData {
            result: Some(0),
            ..
        }))
    ));
    assert!(results.next().is_none());
    let failing = |_: &[(Tag, usize)], _: Tag, _: Vr, _: &str| Err("gone".into());
    let decoder = JsonDecoder::new().bulk_data(&failing);
    let mut results = decoder.read_results(&text[..]);
    assert!(matches!(
        results.next(),
        Some(Err(DecodeError::BulkData {
            result: Some(0),
            ..
        }))
    ));
    assert!(results.next().is_none());
}

#[test]
fn text_that_is_no_array_is_one_error() {
    // Covers: REQ-OBJ-0015
    let decoder = JsonDecoder::new();
    for (text, found) in [
        ("{}", JsonKind::Object),
        (" null", JsonKind::Null),
        ("\"[]\"", JsonKind::String),
    ] {
        let mut results = decoder.read_results(text.as_bytes());
        match results.next() {
            Some(Err(DecodeError::Invalid {
                result: None,
                tag: None,
                reason:
                    Malformed::WrongType {
                        at: "$",
                        index: None,
                        expected: "an array",
                        found: kind,
                    },
                ..
            })) => assert_eq!(kind, found, "{text:?}"),
            other => panic!("{text:?}: {other:?}"),
        }
        assert!(results.next().is_none(), "{text:?}");
    }
    for text in ["", " ", "x"] {
        let mut results = decoder.read_results(text.as_bytes());
        assert!(
            matches!(results.next(), Some(Err(DecodeError::Syntax { .. }))),
            "{text:?}"
        );
        assert!(results.next().is_none(), "{text:?}");
    }
}

#[test]
fn text_after_the_array_is_an_error_after_its_results() {
    // Covers: REQ-OBJ-0015
    let decoder = JsonDecoder::new();
    let text = format!("[{},{}] ]", study("1.2.3"), study("1.2.4"));
    let items = items(&decoder, &text);
    assert_eq!(items.len(), 3, "{items:?}");
    assert!(items[..2].iter().all(Result::is_ok), "{items:?}");
    let error = decoder.datasets(&text).unwrap_err();
    assert!(matches!(
        error,
        DecodeError::Syntax {
            line: 1,
            column,
            reason: SyntaxError::Unexpected { found: ']' },
        } if column == text.len()
    ));
    assert_eq!(items[2], Err(format!("{error:?}")));

    // A syntax error within the array is in no result.
    let mut results = decoder.read_results(&b"[{},{]"[..]);
    assert!(results.next().expect("a result").is_ok());
    assert!(matches!(
        results.next(),
        Some(Err(DecodeError::Syntax {
            line: 1,
            column: 6,
            ..
        }))
    ));
    assert!(results.next().is_none());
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

#[test]
fn an_error_of_the_reader_ends_the_results() {
    // Covers: REQ-OBJ-0015
    // Before anything is read, and in the middle of a byte order mark.
    for bytes in [&b""[..], b"\xEF\xBB"] {
        let mut results = JsonDecoder::new().read_results(Failing {
            bytes,
            kind: io::ErrorKind::ConnectionReset,
        });
        assert!(
            matches!(
                results.next(),
                Some(Err(DecodeError::Io(error))) if error.kind() == io::ErrorKind::ConnectionReset
            ),
            "{bytes:?}"
        );
        assert!(results.next().is_none(), "{bytes:?}");
        assert!(results.next().is_none(), "{bytes:?}");
    }
    let mut results = JsonDecoder::new().read_results(Failing {
        bytes: br#"[{},{"00100020":{"vr":"LO","#,
        kind: io::ErrorKind::ConnectionReset,
    });
    assert!(results.next().expect("a result").is_ok());
    assert!(matches!(
        results.next(),
        Some(Err(DecodeError::Io(error))) if error.kind() == io::ErrorKind::ConnectionReset
    ));
    assert!(results.next().is_none());
}

/// A reader of `bytes` that counts the bytes it has returned.
struct Counting<'a> {
    bytes: &'a [u8],
    read: &'a Cell<usize>,
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.bytes.read(buf)?;
        self.read.set(self.read.get() + n);
        Ok(n)
    }
}

#[test]
fn results_are_read_as_they_are_taken() {
    // Covers: REQ-OBJ-0015
    let one = study("1.2.840.99999.1.2.3.4.5.6.7.8.9");
    // Under Miri three buffers' worth: a buffer's worth read is still a third of it.
    let buffers = if cfg!(miri) { 3 } else { 8 };
    let count = buffers * BUFFER_SIZE / one.len();
    let text = format!("[{}]", vec![one; count].join(","));
    let read = Cell::new(0);
    let mut results = JsonDecoder::new().read_results(Counting {
        bytes: text.as_bytes(),
        read: &read,
    });
    assert_eq!(
        read.get(),
        0,
        "nothing is read before the first result is asked for"
    );
    let first = results.next().expect("a result").expect("decodes");
    assert_eq!(
        uid_of(&first),
        Some(&b"1.2.840.99999.1.2.3.4.5.6.7.8.9\0"[..])
    );
    // A buffer's worth at most, of eight (of three under Miri).
    assert!(
        read.get() <= BUFFER_SIZE,
        "{} of {}",
        read.get(),
        text.len()
    );
    assert_eq!(results.by_ref().count(), count - 1);
    assert_eq!(read.get(), text.len());
}

#[test]
fn debug_shows_whether_there_is_a_resolver() {
    let resolver = |_: &[(Tag, usize)], _: Tag, _: Vr, _: &str| Ok(Vec::new());
    assert_eq!(
        format!("{:?}", JsonDecoder::new().read_results(&b"[]"[..])),
        "ReadResults { bulk_data: false, .. }"
    );
    assert_eq!(
        format!(
            "{:?}",
            JsonDecoder::new()
                .bulk_data(&resolver)
                .read_results(&b"[]"[..])
        ),
        "ReadResults { bulk_data: true, .. }"
    );
}

/// A value of an array of results: a data set, a data set that is not the model, a value that is
/// no object, or text that is not JSON.
fn result_text() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => "1\\.[0-9]{1,3}".prop_map(|uid| study(&uid)),
        2 => Just("{}".to_owned()),
        1 => Just(r#"{"00280010":{"vr":"US","Value":[70000]}}"#.to_owned()),
        1 => Just(r#"{"00100010":{"vr":"PN"},"00080005":{"vr":"CS"}}"#.to_owned()),
        1 => Just(r#"{"7FE00010":{"vr":"OB","BulkDataURI":"x"}}"#.to_owned()),
        1 => Just("[]".to_owned()),
        1 => Just("{".to_owned()),
    ]
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    /// Collected, the results read one at a time are the data sets of the array read whole, or
    /// its error; and before an error, the results are those the array has before it.
    #[test]
    fn results_collected_are_the_datasets_of_the_array(
        results in proptest::collection::vec(result_text(), 0..6),
        open in prop_oneof![Just("["), Just(" [\n"), Just("{")],
        close in prop_oneof![Just("]"), Just("] "), Just("] x"), Just("")],
    ) {
        // Covers: REQ-OBJ-0015
        let text = format!("{open}{}{close}", results.join(","));
        let decoder = JsonDecoder::new();
        let collected = decoder
            .read_results(text.as_bytes())
            .collect::<Result<Vec<_>, _>>();
        let whole = decoder.datasets(&text);
        prop_assert_eq!(format!("{collected:?}"), format!("{whole:?}"));
        let items = items(&decoder, &text);
        let (last, before) = items.split_last().map_or((None, &[][..]), |(l, b)| (Some(l), b));
        prop_assert!(before.iter().all(Result::is_ok), "{:?}", items);
        match (whole, last) {
            (Ok(sets), _) => {
                let read: Vec<_> = items.into_iter().flatten().collect();
                prop_assert_eq!(read, sets);
            }
            (Err(error), Some(Err(last))) => {
                prop_assert_eq!(last, &format!("{error:?}"));
                for (i, set) in before.iter().enumerate() {
                    let expected = decoder.dataset(&results[i]).ok();
                    prop_assert_eq!(set.as_ref().ok(), expected.as_ref());
                }
            }
            (Err(error), last) => prop_assert!(false, "{:?}, then {:?}", error, last),
        }
    }
}
