//! GB18030 and GBK against the examples of PS3.5 Annex J and the rules of PS3.5 §6.1.2.3 and
//! §6.1.2.5.4.
//!
//! The example bytes are copied from `standard/2026e/part05.xml`, the "Character encoded
//! representation" of Examples J.3-1 and J.4-1. The other expected codes are GB 18030-2022's.
//! GNU libiconv 1.18 (GB18030, probed) gives the same codes, except for the 18 characters
//! GB 18030-2022 gave two-byte codes: libiconv decodes their four-byte codes to the same
//! characters as the two-byte ones, where GB 18030-2022 (as ICU 73 and later map it) has their
//! former Private Use code points, which this library follows. Python's `gb18030` codec is
//! GB 18030-2000/2005: 0xA6D9 is U+E78D there, and U+E7C7 0xA8BC.

use std::borrow::Cow;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use proptest::prelude::*;

use super::{TWO_BYTE, decode_char, split};
use crate::object::charset::{CharsetError, EncodeError, SpecificCharacterSet as Cs};
use crate::object::{DataElement, Dataset, PersonName, SetError, TextError};

/// `text`, the values of `vr`, as the setters encode them under `charset`: delimited, padded.
fn field(vr: Vr, charset: Cs, values: &[&str]) -> Vec<u8> {
    let element = DataElement::from_strs(Tag::new(0x0009, 0x1001), vr, charset, values)
        .unwrap_or_else(|e| panic!("{values:?}: {e}"));
    element.value_bytes().unwrap_or_default().to_vec()
}

/// The values of `bytes`, a field of `vr`, decoded under `charset`.
fn strings(vr: Vr, charset: Cs, bytes: &[u8]) -> Vec<String> {
    DataElement::bytes(Tag::new(0x0009, 0x1001), vr, bytes.to_vec())
        .strings_in(charset)
        .unwrap_or_else(|e| panic!("{bytes:?}: {e}"))
        .into_iter()
        .map(Cow::into_owned)
        .collect()
}

/// Checks that `bytes`, one value of `vr`, decode to `text` under `charset`, and `text` encodes
/// to exactly `bytes`, padded to even length as a value field is.
fn round_trip(charset: Cs, vr: Vr, text: &str, bytes: &[u8]) {
    assert_eq!(strings(vr, charset, bytes), [text], "decoding {text}");
    let mut padded = bytes.to_vec();
    if padded.len() % 2 == 1 {
        padded.push(b' ');
    }
    assert_eq!(field(vr, charset, &[text]), padded, "encoding {text}");
}

/// The bytes of `text` under GB18030.
fn gb18030(text: &str) -> Vec<u8> {
    Cs::Gb18030
        .encode(text)
        .unwrap_or_else(|e| panic!("{text}: {e}"))
        .into_owned()
}

#[test]
fn annex_j_gb18030_examples() {
    // Covers: REQ-OBJ-0016
    // PS3.5 Annex J: the examples are of the code points GBK and GB18030 share, so they show
    // both.
    for charset in [Cs::Gb18030, Cs::Gbk] {
        // Example J.3-1.
        round_trip(
            charset,
            Vr::Pn,
            "Wang^XiaoDong=王^小东=",
            b"\x57\x61\x6e\x67\x5e\x58\x69\x61\x6f\x44\x6f\x6e\x67\x3d\xcd\xf5\x5e\xd0\xa1\xb6\xab\x3d",
        );
        // Example J.4-1.
        round_trip(
            charset,
            Vr::Lt,
            "The first line includes中文.\r\nThe second line includes中文, too.\r\nThe third line.\r\n",
            b"\x54\x68\x65\x20\x66\x69\x72\x73\x74\x20\x6c\x69\x6e\x65\x20\x69\x6e\x63\x6c\x75\x64\x65\x73\
              \xd6\xd0\xce\xc4\
              \x2e\x0d\x0a\x54\x68\x65\x20\x73\x65\x63\x6f\x6e\x64\x20\x6c\x69\x6e\x65\x20\x69\x6e\x63\x6c\x75\x64\x65\x73\
              \xd6\xd0\xce\xc4\
              \x2c\x20\x74\x6f\x6f\x2e\x0d\x0a\x54\x68\x65\x20\x74\x68\x69\x72\x64\x20\x6c\x69\x6e\x65\x2e\x0d\x0a",
        );
    }
    let name = DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        &b"Wang^XiaoDong=\xcd\xf5^\xd0\xa1\xb6\xab="[..],
    );
    let names = name.person_names_in(Cs::Gb18030).unwrap();
    assert_eq!(names[0].to_string(), "Wang^XiaoDong=王^小东");
}

#[test]
fn four_byte_codes_cover_the_bmp_and_the_supplementary_planes() {
    // Covers: REQ-OBJ-0016
    let codes: &[(&[u8], char)] = &[
        (b"\x81\x30\x81\x30", '\u{80}'),
        (b"\x81\x30\x81\x31", '\u{81}'),
        (b"\x81\x30\x84\x36", '\u{A5}'),
        // Pointer 7457, outside its run.
        (b"\x81\x35\xF4\x37", '\u{E7C7}'),
        (b"\x84\x31\xA4\x39", '\u{FFFF}'),
        (b"\x90\x30\x81\x30", '\u{10000}'),
        (b"\x94\x39\xFC\x36", '\u{1F600}'),
        (b"\xE3\x32\x9A\x35", '\u{10FFFF}'),
    ];
    for &(bytes, c) in codes {
        let text = c.to_string();
        assert_eq!(Cs::Gb18030.decode(bytes).unwrap(), text, "{bytes:02X?}");
        assert_eq!(gb18030(&text), bytes, "U+{:04X}", u32::from(c));
        assert_eq!(
            Cs::Gbk.decode(bytes),
            Err(CharsetError::InvalidByte { offset: 0 }),
            "{bytes:02X?}"
        );
        assert_eq!(
            Cs::Gbk.encode(&text),
            Err(CharsetError::Unencodable { offset: 0 })
        );
    }
    // The pointers between the BMP and the supplementary planes, and past U+10FFFF, are none.
    for bytes in [
        &b"\x84\x31\xA5\x30"[..],
        b"\x8F\x39\xFE\x39",
        b"\xE3\x32\x9A\x36",
        b"\xFE\x39\xFE\x39",
    ] {
        assert_eq!(
            Cs::Gb18030.decode(bytes),
            Err(CharsetError::InvalidByte { offset: 0 }),
            "{bytes:02X?}"
        );
    }
}

#[test]
fn the_codes_that_differ_from_the_web_index() {
    // Covers: REQ-OBJ-0016
    // U+20AC is 0xA2E3; the lone 0x80 of the WHATWG decoder and of code page 936 is no code.
    assert_eq!(gb18030("€"), b"\xA2\xE3");
    assert_eq!(Cs::Gbk.encode("€").as_deref(), Ok(&b"\xA2\xE3"[..]));
    assert_eq!(Cs::Gb18030.decode(b"\xA2\xE3").unwrap(), "€");
    // 0xA3A0 is the Private Use U+E5E5, not a second IDEOGRAPHIC SPACE.
    assert_eq!(Cs::Gb18030.decode(b"\xA3\xA0").unwrap(), "\u{E5E5}");
    assert_eq!(gb18030("\u{E5E5}"), b"\xA3\xA0");
    assert_eq!(gb18030("\u{3000}"), b"\xA1\xA1");
    // ḿ is 0xA8BC (GB 18030-2005), and its old four-byte code is U+E7C7's.
    assert_eq!(gb18030("\u{1E3F}"), b"\xA8\xBC");
    assert_eq!(gb18030("\u{E7C7}"), b"\x81\x35\xF4\x37");
    assert_eq!(
        Cs::Gbk.encode("\u{E7C7}"),
        Err(CharsetError::Unencodable { offset: 0 })
    );
}

#[test]
fn gb18030_2022_swaps_the_four_byte_codes_of_its_18_changed_characters() {
    // Covers: REQ-OBJ-0016
    // The two-byte codes have the 2022 characters (the WHATWG index's), and the four-byte codes
    // those characters had under 2005 the Private Use code points the two-byte codes had,
    // as ICU 73 and later map them: one code per character, both ways.
    let swapped: &[(&[u8], char, &[u8], char)] = &[
        (b"\xA6\xD9", '\u{FE10}', b"\x84\x31\x82\x36", '\u{E78D}'),
        (b"\xA6\xDA", '\u{FE12}', b"\x84\x31\x82\x38", '\u{E78E}'),
        (b"\xA6\xDB", '\u{FE11}', b"\x84\x31\x82\x37", '\u{E78F}'),
        (b"\xA6\xF3", '\u{FE19}', b"\x84\x31\x83\x35", '\u{E796}'),
        (b"\xFE\x59", '\u{9FB4}', b"\x82\x35\x90\x37", '\u{E81E}'),
        (b"\xFE\xA0", '\u{9FBB}', b"\x82\x35\x91\x34", '\u{E864}'),
    ];
    for &(two, character, four, private) in swapped {
        assert_eq!(Cs::Gb18030.decode(two).unwrap(), character.to_string());
        assert_eq!(gb18030(&character.to_string()), two);
        assert_eq!(Cs::Gb18030.decode(four).unwrap(), private.to_string());
        assert_eq!(gb18030(&private.to_string()), four);
        // GBK has the two-byte code, and no four-byte one.
        assert_eq!(Cs::Gbk.decode(two).unwrap(), character.to_string());
        assert_eq!(
            Cs::Gbk.encode(&private.to_string()),
            Err(CharsetError::Unencodable { offset: 0 })
        );
    }
}

#[test]
fn bytes_that_start_no_character_are_errors_at_their_offset() {
    // Covers: REQ-OBJ-0016
    for charset in [Cs::Gb18030, Cs::Gbk] {
        for (bytes, offset) in [
            (&b"a\x80"[..], 1),
            (b"\xFF", 0),
            (b"\xCD\xF5\xFF\xA1", 2),
            (b"ab\x81", 2),
            (b"\x81\x20", 0),
            (b"\x81\x7F", 0),
            (b"\x81\xFF", 0),
            (b"\xCD\xF5\x81\x30", 2),
            (b"\x81\x30\x81", 0),
            (b"\x81\x30\x81\x2F", 0),
        ] {
            assert_eq!(
                charset.decode(bytes),
                Err(CharsetError::InvalidByte { offset }),
                "{charset:?} {bytes:02X?}"
            );
        }
    }
    // Leniently, each such byte is U+FFFD and decoding goes on at the next one.
    assert_eq!(
        Cs::Gb18030.decode_lossy(b"\x80a\xCD\xF5\x81"),
        "\u{FFFD}a王\u{FFFD}"
    );
    assert_eq!(
        Cs::Gbk.decode_lossy(b"\x81\x30\x81\x30"),
        "\u{FFFD}0\u{FFFD}0",
        "no four-byte codes in GBK"
    );
    assert_eq!(Cs::Gb18030.decode_lossy(b"\x81\x30\x81\x30"), "\u{80}");
}

#[test]
fn borrows_when_the_bytes_are_the_text() {
    // Covers: REQ-OBJ-0016
    assert!(matches!(Cs::Gb18030.decode(b"Wang"), Ok(Cow::Borrowed(_))));
    assert!(matches!(Cs::Gbk.encode("Wang"), Ok(Cow::Borrowed(_))));
    assert!(matches!(Cs::Gb18030.decode(b"\xCD\xF5"), Ok(Cow::Owned(_))));
    assert!(matches!(Cs::Gbk.encode("王"), Ok(Cow::Owned(_))));
}

#[test]
fn a_backslash_byte_inside_a_two_byte_character_is_no_delimiter() {
    // Covers: REQ-OBJ-0016
    // PS3.5 §6.1.2.3: "Only the character that encodes as a single byte valued 05/12 is a
    // delimiter". 0x815C is U+4E57 and 0x815E U+4E5B: trail bytes 05/12 and 05/14.
    assert_eq!(gb18030("\u{4E57}\u{4E5B}"), b"\x81\x5C\x81\x5E");
    for charset in [Cs::Gb18030, Cs::Gbk] {
        let bytes = b"\x81\x5C^\x81\x5E\\Wang^\x81\x5C";
        assert_eq!(
            strings(Vr::Pn, charset, bytes),
            ["\u{4E57}^\u{4E5B}", "Wang^\u{4E57}"]
        );
        let element = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, bytes.to_vec());
        let names = element.person_names_in(charset).unwrap();
        assert_eq!(names.len(), 2);
        assert_eq!(names[0].to_string(), "\u{4E57}^\u{4E5B}");
        assert_eq!(names[1].to_string(), "Wang^\u{4E57}");
        assert_eq!(
            element.text_in(charset).unwrap(),
            "\u{4E57}^\u{4E5B}\\Wang^\u{4E57}"
        );
        // And encoding gives the same bytes again, the field padded.
        let mut padded = bytes.to_vec();
        padded.push(b' ');
        assert_eq!(
            field(Vr::Pn, charset, &["\u{4E57}^\u{4E5B}", "Wang^\u{4E57}"]),
            padded
        );
        // A value ending in such a character is no value followed by an empty one.
        assert_eq!(strings(Vr::Lo, charset, b"\x81\x5C"), ["\u{4E57}"]);
        assert_eq!(
            strings(Vr::Lo, charset, b"a\\\x81\x5C\\"),
            ["a", "\u{4E57}", ""]
        );
    }
    assert_eq!(
        crate::object::split_values(Vr::Pn, b"\x81\x5C^\x81\x5E\\Wang^\x81\x5C")
            .map(|values| values.len()),
        Some(4),
        "the charset-agnostic split cannot tell"
    );
    // After a byte that starts no character, a 05/12 is a delimiter again.
    assert_eq!(split(b"\x80\\\x81\x5C", true), [&b"\x80"[..], b"\x81\x5C"]);
    assert_eq!(
        split(b"\x81\x30\x81\x30\\", true),
        [&b"\x81\x30\x81\x30"[..], b""]
    );
    assert_eq!(
        split(b"\x81\x30\x81\x5C", false),
        [&b"\x81\x30\x81\x5C"[..]]
    );
}

#[test]
fn the_backslash_itself_is_refused_in_a_delimited_vr() {
    // Covers: REQ-OBJ-0016
    for charset in [Cs::Gb18030, Cs::Gbk] {
        assert_eq!(
            charset.encode_value(Vr::Lo, "\u{4E57}\\"),
            Err(EncodeError::Delimiter { offset: 3 })
        );
        assert_eq!(
            charset.encode_value(Vr::Lo, "\u{4E57}").as_deref(),
            Ok(&b"\x81\x5C"[..])
        );
        assert_eq!(
            charset.encode_value(Vr::Lt, "\u{4E57}\\").as_deref(),
            Ok(&b"\x81\x5C\\"[..]),
            "LT is single-valued"
        );
    }
}

#[test]
fn setters_encode_in_gb18030_and_gbk() {
    // Covers: REQ-OBJ-0016, REQ-OBJ-0011
    let mut set = Dataset::new();
    set.set_character_set(Cs::Gb18030).unwrap();
    assert_eq!(
        set.get(tags::SPECIFIC_CHARACTER_SET).unwrap().value_bytes(),
        Some(&b"GB18030 "[..])
    );
    assert_eq!(set.character_set(), Cs::Gb18030);
    let name = PersonName::parse("Wang^XiaoDong=王^小东=").unwrap();
    set.set_pn(tags::PATIENT_NAME, &name).unwrap();
    assert_eq!(
        set.get(tags::PATIENT_NAME).unwrap().value_bytes(),
        Some(&b"Wang^XiaoDong=\xcd\xf5^\xd0\xa1\xb6\xab "[..]),
        "the trailing empty group dropped, the field padded"
    );
    set.set_str(tags::PATIENT_ID, "\u{1F600}").unwrap();
    assert_eq!(
        set.get(tags::PATIENT_ID).unwrap().value_bytes(),
        Some(&b"\x94\x39\xFC\x36"[..])
    );

    let mut set = Dataset::new();
    set.set_character_set(Cs::Gbk).unwrap();
    assert_eq!(
        set.get(tags::SPECIFIC_CHARACTER_SET).unwrap().value_bytes(),
        Some(&b"GBK "[..])
    );
    set.set_strs(tags::OTHER_PATIENT_NAMES, &["王^小东", "\u{4E57}"])
        .unwrap();
    assert_eq!(
        set.get(tags::OTHER_PATIENT_NAMES).unwrap().value_bytes(),
        Some(&b"\xcd\xf5^\xd0\xa1\xb6\xab\\\x81\x5C"[..])
    );
    assert_eq!(
        set.set_str(tags::PATIENT_ID, "a\u{1F600}"),
        Err(SetError::Unencodable {
            index: 0,
            offset: 1
        }),
        "a four-byte character is no character of GBK"
    );
    assert_eq!(
        set.set_strs(tags::OTHER_PATIENT_I_DS, &["\u{4E57}\\"]),
        Err(SetError::InvalidValue {
            index: 0,
            vr: Vr::Lo,
            source: TextError::InvalidCharacter { offset: 3 }
        })
    );
}

#[test]
fn every_code_decodes_and_encodes_back() {
    // Covers: REQ-OBJ-0016
    // Exhaustive over the two-byte codes and the four-byte codes of the BMP; sampled under Miri.
    let step = if cfg!(miri) { 997 } else { 1 };
    let mut two_byte = 0;
    for lead in (0x81..=0xFE_u8).step_by(if cfg!(miri) { 31 } else { 1 }) {
        for trail in (0x40..=0xFE_u8).filter(|&trail| trail != 0x7F) {
            let bytes = [lead, trail];
            for charset in [Cs::Gb18030, Cs::Gbk] {
                let text = charset.decode(&bytes).unwrap();
                assert_eq!(
                    charset.encode(&text).as_deref(),
                    Ok(&bytes[..]),
                    "{bytes:02X?}"
                );
            }
            two_byte += 1;
        }
    }
    if !cfg!(miri) {
        assert_eq!(two_byte, TWO_BYTE.len());
    }
    // Every four-byte code of the BMP too: none decodes to a character with a two-byte code.
    let mut four_byte = 0;
    for pointer in (0..39_420_u32).step_by(step) {
        let bytes = [
            u8::try_from(pointer / 12_600 + 0x81).unwrap(),
            u8::try_from(pointer / 1260 % 10 + 0x30).unwrap(),
            u8::try_from(pointer / 10 % 126 + 0x81).unwrap(),
            u8::try_from(pointer % 10 + 0x30).unwrap(),
        ];
        let (c, 4) = decode_char(&bytes, true).unwrap() else {
            panic!("{bytes:02X?}");
        };
        assert_eq!(gb18030(&c.to_string()), bytes, "{bytes:02X?}");
        four_byte += 1;
    }
    if !cfg!(miri) {
        assert_eq!(four_byte, 39_420);
    }
    // And every scalar of the BMP has a code, which decodes back to it.
    for code_point in (0x80..=0xFFFF_u32).step_by(step) {
        let Some(c) = char::from_u32(code_point) else {
            continue;
        };
        let text = c.to_string();
        assert_eq!(
            Cs::Gb18030.decode(&gb18030(&text)).unwrap(),
            text,
            "U+{code_point:04X}"
        );
    }
}

/// Characters to draw text from: ASCII letters, PN's delimiters, two-byte characters (with the
/// trail bytes 05/12 and 05/14 among them), four-byte ones of the BMP and beyond.
fn pool() -> Vec<char> {
    let mut pool: Vec<char> = ('a'..='z').chain(['A', 'Z', ' ', '^', '=', '.']).collect();
    pool.extend(
        TWO_BYTE
            .iter()
            .step_by(97)
            .filter_map(|&c| char::from_u32(u32::from(c))),
    );
    pool.extend([
        '王', '小', '东', '中', '文', '\u{4E57}', '\u{4E5B}', '\u{8AA0}', '€',
    ]);
    pool.extend([
        '\u{80}',
        '\u{E7C7}',
        '\u{FE10}',
        '\u{E78D}',
        '\u{9FBB}',
        '\u{E864}',
        '\u{E5E5}',
        '\u{FFFD}',
        '\u{20000}',
        '\u{1F600}',
        '\u{10FFFF}',
    ]);
    pool
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    #[test]
    fn decoding_inverts_encoding(text in any::<String>()) {
        // Covers: REQ-OBJ-0016
        // GB18030 encodes all of Unicode, and decodes it back.
        let bytes = Cs::Gb18030.encode(&text).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(Cs::Gb18030.decode(&bytes).unwrap(), text.as_str());
    }

    #[test]
    fn encoding_inverts_decoding(text in proptest::collection::vec(
        proptest::sample::select(pool()), 0..20,
    ).prop_map(|chars| chars.into_iter().collect::<String>())) {
        // Covers: REQ-OBJ-0016
        // One code per character: the bytes of decoded text are the bytes it came from.
        let bytes = gb18030(&text);
        let decoded = Cs::Gb18030.decode(&bytes).unwrap();
        prop_assert_eq!(gb18030(&decoded), bytes);
    }

    #[test]
    fn gbk_refuses_exactly_the_four_byte_characters(c in prop_oneof![
        any::<char>(),
        proptest::sample::select(pool()),
    ]) {
        // Covers: REQ-OBJ-0016
        let text = c.to_string();
        let gb18030 = Cs::Gb18030.encode(&text);
        match Cs::Gbk.encode(&text) {
            Ok(bytes) => {
                prop_assert!(bytes.len() <= 2);
                prop_assert_eq!(Ok(bytes), gb18030);
            }
            Err(error) => {
                prop_assert_eq!(error, CharsetError::Unencodable { offset: 0 });
                prop_assert!(gb18030.as_ref().map_or(true, |bytes| bytes.len() == 4));
            }
        }
    }

    #[test]
    fn values_survive_the_setters(
        values in proptest::collection::vec(
            proptest::collection::vec(proptest::sample::select(setter_pool()), 0..20)
                .prop_map(|chars| chars.into_iter().collect::<String>().trim().to_owned()),
            1..4,
        ),
        gbk in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0016
        let charset = if gbk { Cs::Gbk } else { Cs::Gb18030 };
        let values: Vec<String> = if gbk {
            values.into_iter().map(|value| value.chars().filter(|&c| {
                Cs::Gbk.encode(&c.to_string()).is_ok()
            }).collect::<String>().trim().to_owned()).collect()
        } else {
            values
        };
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let bytes = field(Vr::Lo, charset, &values);
        let read = if values.iter().all(|value| value.is_empty()) {
            vec![]
        } else {
            values.iter().map(ToString::to_string).collect()
        };
        prop_assert_eq!(strings(Vr::Lo, charset, &bytes), read);
    }

    #[test]
    fn splitting_keeps_whole_characters(
        bytes in proptest::collection::vec(prop_oneof![
            any::<u8>(),
            Just(b'\\'),
            Just(0x81_u8),
            Just(0x30_u8),
        ], 0..64),
        four_byte in any::<bool>(),
    ) {
        // Covers: REQ-OBJ-0016
        let charset = if four_byte { Cs::Gb18030 } else { Cs::Gbk };
        let _ = charset.decode(&bytes);
        let lossy = charset.decode_lossy(&bytes);
        prop_assert!(lossy.chars().count() <= bytes.len());
        // The values, each decoded alone and joined again, are the field decoded whole: no
        // character is cut by a split.
        let values = split(&bytes, four_byte);
        prop_assert_eq!(values.iter().map(|v| v.len()).sum::<usize>() + values.len() - 1, bytes.len());
        let joined: Vec<Cow<'_, str>> = values.iter().map(|value| charset.decode_lossy(value)).collect();
        prop_assert_eq!(joined.join("\\"), lossy);
    }
}

/// [`pool`] without the controls, which no value of LO may hold.
fn setter_pool() -> Vec<char> {
    pool().into_iter().filter(|c| !c.is_control()).collect()
}

#[test]
fn the_json_model_carries_the_values_whole() {
    // Covers: REQ-OBJ-0016
    for charset in [Cs::Gb18030, Cs::Gbk] {
        let mut set = Dataset::new();
        set.set_character_set(charset).unwrap();
        set.set_strs(tags::OTHER_PATIENT_NAMES, &["\u{4E57}^\u{4E5B}", "Wang"])
            .unwrap();
        let bytes = set
            .get(tags::OTHER_PATIENT_NAMES)
            .unwrap()
            .value_bytes()
            .unwrap()
            .to_vec();
        assert_eq!(bytes, b"\x81\x5C^\x81\x5E\\Wang");
        let text = crate::object::json::Json::dataset(&set).to_json().unwrap();
        assert!(
            text.contains(r#""Value":[{"Alphabetic":"乗^乛"},{"Alphabetic":"Wang"}]"#),
            "{text}"
        );
        let decoded = crate::object::json::JsonDecoder::new()
            .dataset(&text)
            .unwrap();
        assert_eq!(decoded.character_set(), charset);
        assert_eq!(
            decoded
                .get(tags::OTHER_PATIENT_NAMES)
                .unwrap()
                .value_bytes(),
            Some(&bytes[..])
        );
    }
}
