//! ISO 2022 code extensions against the examples of PS3.5 Annexes H, I, J and K, and the rules
//! of PS3.5 §6.1.2.5.
//!
//! The example bytes are copied from `standard/2026e/part05.xml`, the "Encoded representation"
//! of each example (column/row notation in Annexes H and I, hexadecimal in J and K).

use std::borrow::Cow;

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use proptest::prelude::*;

use super::{CodeExtensions, Graphic, TERMS};
use crate::object::charset::{CharsetError, EncodeError, SpecificCharacterSet as Cs};
use crate::object::generated::charset_tables::UNMAPPED;
use crate::object::generated::multibyte_tables;
use crate::object::{DataElement, Dataset, PersonName, SetError, TextError};

/// The set (0008,0005) `value` names, which must be code extensions.
fn extensions(value: &[u8]) -> CodeExtensions {
    match Cs::from_value(value) {
        Cs::CodeExtensions(extensions) => extensions,
        other => panic!("{value:?} is {other:?}"),
    }
}

/// `text`, one value of `vr`, as the setters encode it under `charset`: delimited, padded.
fn field(vr: Vr, charset: Cs, text: &str) -> Vec<u8> {
    let element = DataElement::from_strs(Tag::new(0x0009, 0x1001), vr, charset, &[text])
        .unwrap_or_else(|e| panic!("{text}: {e}"));
    element.value_bytes().unwrap_or_default().to_vec()
}

/// `text`, one value of `vr`, encoded under `charset`, without padding.
fn value(vr: Vr, charset: Cs, text: &str) -> Vec<u8> {
    charset
        .encode_value(vr, text)
        .unwrap_or_else(|e| panic!("{text}: {e:?}"))
        .into_owned()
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

/// Checks that `bytes`, one value of `vr`, decode to `text` under the Specific Character Set
/// `value`, and `text` encodes to exactly `bytes`, padded to even length as a value field is.
fn round_trip(value: &[u8], vr: Vr, text: &str, bytes: &[u8]) {
    let charset = Cs::from_value(value);
    assert_eq!(strings(vr, charset, bytes), [text], "decoding {text}");
    let mut padded = bytes.to_vec();
    if padded.len() % 2 == 1 {
        padded.push(b' ');
    }
    assert_eq!(field(vr, charset, text), padded, "encoding {text}");
}

#[test]
fn annex_h_japanese_person_names_without_value_1() {
    // Covers: REQ-OBJ-0008
    // PS3.5 Example H.3-1: value 1 not present, ISO-IR 6 by default.
    round_trip(
        b"\\ISO 2022 IR 87",
        Vr::Pn,
        "Yamada^Tarou=山田^太郎=やまだ^たろう",
        b"Yamada^Tarou=\x1B$B;3ED\x1B(B^\x1B$BB@O:\x1B(B=\x1B$B$d$^$@\x1B(B^\x1B$B$?$m$&\x1B(B",
    );
}

#[test]
fn annex_h_japanese_person_names_with_value_1_iso_2022_ir_13() {
    // Covers: REQ-OBJ-0008
    // PS3.5 Example H.3-2: value 1 ISO 2022 IR 13, whose G0 (romaji) ESC ( J returns to.
    round_trip(
        b"ISO 2022 IR 13\\ISO 2022 IR 87",
        Vr::Pn,
        "ﾔﾏﾀﾞ^ﾀﾛｳ=山田^太郎=やまだ^たろう",
        b"\xD4\xCF\xC0\xDE^\xC0\xDB\xB3=\x1B$B;3ED\x1B(J^\x1B$BB@O:\x1B(J=\x1B$B$d$^$@\x1B(J^\x1B$B$?$m$&\x1B(J",
    );
}

#[test]
fn annex_i_korean_person_name() {
    // Covers: REQ-OBJ-0008
    // PS3.5 Example I.2-1: KS X 1001 in G1, designated again in each component; G1 is never
    // switched back, value 1 having none.
    round_trip(
        b"\\ISO 2022 IR 149",
        Vr::Pn,
        "Hong^Gildong=洪^吉洞=홍^길동",
        b"Hong^Gildong=\x1B$)C\xFB\xF3^\x1B$)C\xD1\xCE\xD4\xD7=\x1B$)C\xC8\xAB^\x1B$)C\xB1\xE6\xB5\xBF",
    );
}

#[test]
fn annex_i_korean_long_text_decodes_with_the_escape_at_the_head_of_each_line() {
    // Covers: REQ-OBJ-0008
    // PS3.5 Example I.3-1 gives no bytes: its escape sequence opens each line, before the ASCII
    // text, and the lines are taken to end with CR LF.
    let charset = Cs::from_value(b"\\ISO 2022 IR 149");
    let text =
        "The first line includes 한글.\r\nThe second line includes 한글, too.\r\nThe third line";
    let bytes = b"\x1B$)CThe first line includes \xC7\xD1\xB1\xDB.\r\n\x1B$)CThe second line includes \xC7\xD1\xB1\xDB, too.\r\nThe third line";
    assert_eq!(strings(Vr::Lt, charset, bytes), [text]);
    // The encoder designates where the set is first used, as Example K.3-1 has it; the text is
    // the same.
    let encoded = field(Vr::Lt, charset, text);
    assert_eq!(
        encoded,
        b"The first line includes \x1B$)C\xC7\xD1\xB1\xDB.\r\nThe second line includes \x1B$)C\xC7\xD1\xB1\xDB, too.\r\nThe third line"
    );
    assert_eq!(strings(Vr::Lt, charset, &encoded), [text]);
}

#[test]
fn annex_j_utf_8_examples() {
    // Covers: REQ-OBJ-0008
    // PS3.5 Examples J.1-1 and J.2-1 (ISO_IR 192, no code extensions): the same accessors.
    round_trip(
        b"ISO_IR 192",
        Vr::Pn,
        "Wang^XiaoDong=王^小東=",
        b"Wang^XiaoDong=\xE7\x8E\x8B^\xE5\xB0\x8F\xE6\x9D\xB1=",
    );
    round_trip(
        b"ISO_IR 192",
        Vr::Lt,
        "The first line includes中文.\r\nThe second line includes中文, too.\r\nThe third line.\r\n",
        b"The first line includes\xE4\xB8\xAD\xE6\x96\x87.\r\nThe second line includes\xE4\xB8\xAD\xE6\x96\x87, too.\r\nThe third line.\r\n",
    );
}

#[test]
fn annex_k_chinese_examples() {
    // Covers: REQ-OBJ-0008
    // PS3.5 Example K.2-1: GB 2312 in G1, designated in each component, the trailing `=` and
    // the padding SPACE as the annex shows them.
    round_trip(
        b"\\ISO 2022 IR 58",
        Vr::Pn,
        "Zhang^XiaoDong=张^小东=",
        b"Zhang^XiaoDong=\x1B$)A\xD5\xC5^\x1B$)A\xD0\xA1\xB6\xAB= ",
    );
    // PS3.5 Example K.3-1: each line starts in ASCII and designates GB 2312 again.
    round_trip(
        b"\\ISO 2022 IR 58",
        Vr::Lt,
        "1.第一行文字。\r\n2.第二行文字。\r\n3.第三行文字。\r\n",
        b"1.\x1B$)A\xB5\xDA\xD2\xBB\xD0\xD0\xCE\xC4\xD7\xD6\xA1\xA3\r\n2.\x1B$)A\xB5\xDA\xB6\xFE\xD0\xD0\xCE\xC4\xD7\xD6\xA1\xA3\r\n3.\x1B$)A\xB5\xDA\xC8\xFD\xD0\xD0\xCE\xC4\xD7\xD6\xA1\xA3\r\n",
    );
}

#[test]
fn the_examples_escape_sequences_are_the_ones_of_the_tables() {
    // Covers: REQ-OBJ-0008
    // PS3.5 Tables H.1-1, H.1-2, I.1-1, K.1-1 (column/row): ISO-IR 14 G0 ESC 02/08 04/10,
    // ISO-IR 13 G1 ESC 02/09 04/09, ISO-IR 87 G0 ESC 02/04 04/02, ISO-IR 159 G0
    // ESC 02/04 02/08 04/04, ISO-IR 149 G1 ESC 02/04 02/09 04/03, ISO-IR 58 G1
    // ESC 02/04 02/09 04/01, ISO-IR 6 G0 ESC 02/08 04/02.
    let expected: [(Graphic, &[u8]); 7] = [
        (Graphic::Romaji, &[0x28, 0x4A]),
        (Graphic::Upper(Cs::IsoIr13), &[0x29, 0x49]),
        (Graphic::Jis0208, &[0x24, 0x42]),
        (Graphic::Jis0212, &[0x24, 0x28, 0x44]),
        (Graphic::Ksx1001, &[0x24, 0x29, 0x43]),
        (Graphic::Gb2312, &[0x24, 0x29, 0x41]),
        (Graphic::Ascii, &[0x28, 0x42]),
    ];
    for (graphic, escape) in expected {
        assert_eq!(graphic.escape(), escape, "{graphic:?}");
        assert_eq!(Graphic::from_escape(escape), Some((graphic, escape.len())));
    }
    // The G1 96-sets of Table C.12-3: ESC 02/13 F.
    for (set, final_byte) in [
        (Cs::IsoIr100, b'A'),
        (Cs::IsoIr101, b'B'),
        (Cs::IsoIr109, b'C'),
        (Cs::IsoIr110, b'D'),
        (Cs::IsoIr144, b'L'),
        (Cs::IsoIr127, b'G'),
        (Cs::IsoIr126, b'F'),
        (Cs::IsoIr138, b'H'),
        (Cs::IsoIr148, b'M'),
        (Cs::IsoIr203, b'b'),
        (Cs::IsoIr166, b'T'),
    ] {
        assert_eq!(Graphic::Upper(set).escape(), [b'-', final_byte]);
    }
}

#[test]
fn the_multi_byte_tables_have_their_sets_characters() {
    // Covers: REQ-OBJ-0008
    let defined = |table: &[u16; 8836]| table.iter().filter(|&&c| c != UNMAPPED).count();
    assert_eq!(defined(&multibyte_tables::JIS_X_0208), 6879);
    assert_eq!(defined(&multibyte_tables::JIS_X_0212), 6067);
    assert_eq!(defined(&multibyte_tables::KS_X_1001), 8224);
    assert_eq!(
        defined(&multibyte_tables::GB_2312),
        7445,
        "GB 2312's 682 symbols and 6763 hanzi"
    );
    // JIS X 0208 0x2140 is FULLWIDTH REVERSE SOLIDUS here, never the delimiter.
    let set = Cs::from_value(b"\\ISO 2022 IR 87");
    assert_eq!(set.decode(b"\x1B$B!@\x1B(B").unwrap(), "\u{FF3C}");
    assert_eq!(set.encode("\u{FF3C}").unwrap().as_ref(), b"\x1B$B!@\x1B(B");
    // 0x2141 is WAVE DASH, as the Unicode file has it.
    assert_eq!(set.decode(b"\x1B$B!A\x1B(B").unwrap(), "\u{301C}");
}

#[test]
fn parses_the_terms_of_0008_0005() {
    // Covers: REQ-OBJ-0008
    let set = extensions(b"ISO 2022 IR 13\\ISO 2022 IR 87 ");
    assert_eq!(
        set.terms().collect::<Vec<_>>(),
        ["ISO 2022 IR 13", "ISO 2022 IR 87"]
    );
    assert_eq!(
        extensions(b"\\ISO 2022 IR 149").terms().collect::<Vec<_>>(),
        ["", "ISO 2022 IR 149"]
    );
    assert_eq!(
        extensions(b"ISO 2022 IR 6\\ISO 2022 IR 87\\ISO 2022 IR 87\\ISO 2022 IR 6")
            .terms()
            .collect::<Vec<_>>(),
        ["ISO 2022 IR 6", "ISO 2022 IR 87"],
        "repeats kept once"
    );
    assert_eq!(
        extensions(b"\\ISO 2022 IR 87\\\\ISO 2022 IR 159")
            .terms()
            .collect::<Vec<_>>(),
        ["", "ISO 2022 IR 87", "ISO 2022 IR 159"],
        "an empty extension declares nothing"
    );
    // A single ISO 2022 term is code extensions too.
    assert_eq!(
        extensions(b"ISO 2022 IR 100").terms().collect::<Vec<_>>(),
        ["ISO 2022 IR 100"]
    );
    assert!(matches!(
        Cs::from_term("ISO 2022 IR 149"),
        Some(Cs::CodeExtensions(_))
    ));
    assert_eq!(Cs::from_value(b"ISO 2022 IR 100").term(), None);
    assert!(Cs::from_value(b"\\ISO 2022 IR 58").is_supported());
    assert_eq!(CodeExtensions::from_terms([]), None);
    assert_eq!(CodeExtensions::from_terms(["ISO 2022 IR 192"]), None);
    // Every term of Tables C.12-3 and C.12-4.
    for number in [
        "6", "100", "101", "109", "110", "144", "127", "126", "138", "148", "203", "13", "166",
        "87", "159", "149", "58",
    ] {
        let term = format!("ISO 2022 IR {number}");
        let set = CodeExtensions::from_terms(["", term.as_str()]).expect("a known term");
        assert_eq!(set.terms().nth(1), Some(term.as_str()));
    }
}

#[test]
fn invalid_bytes_are_errors_at_their_offset() {
    // Covers: REQ-OBJ-0008
    let set = Cs::from_value(b"\\ISO 2022 IR 87\\ISO 2022 IR 149");
    let invalid = |bytes: &[u8]| set.decode(bytes).unwrap_err();
    let at = |offset| CharsetError::InvalidByte { offset };
    assert_eq!(
        invalid(b"ab\x1B(Z"),
        at(2),
        "an escape sequence of no table"
    );
    assert_eq!(
        invalid(b"ab\x1B$@;3"),
        at(2),
        "JIS C 6226-1978 is not DICOM's"
    );
    assert_eq!(invalid(b"ab\x1B"), at(2), "an escape sequence cut short");
    assert_eq!(
        invalid(b"a\x1B$B;"),
        at(4),
        "a two-byte character cut short"
    );
    assert_eq!(invalid(b"\x1B$B;3;\n"), at(5), "cut short by a line end");
    assert_eq!(
        invalid(b"\x1B$B\"/"),
        at(3),
        "JIS X 0208 leaves 0x222F undefined"
    );
    assert_eq!(invalid(b"a\xC7\xD1"), at(1), "G1 not designated yet");
    assert_eq!(invalid(b"\x1B$)C\xC7"), at(4), "a GR character cut short");
    assert_eq!(invalid(b"\x1B$)C\xC7a"), at(4), "the second byte not in GR");
    assert_eq!(invalid(b"\x1B$)C\x8E\xA1"), at(4), "C1 (SS2) is not used");
    assert_eq!(invalid(b"a\x0Eb"), at(1), "no Locking Shifts");
    assert_eq!(invalid(b"a\x0Fb"), at(1), "no Locking Shifts");
    let katakana = Cs::from_value(b"ISO 2022 IR 13\\ISO 2022 IR 87");
    assert_eq!(
        katakana.decode(b"\xE0"),
        Err(at(0)),
        "JIS X 0201 defines nothing above the katakana"
    );
    assert_eq!(katakana.decode(b"\x7F"), Err(at(0)), "nor 07/15 in romaji");
}

#[test]
fn decoding_is_lenient_where_the_type_says() {
    // Covers: REQ-OBJ-0008
    let set = Cs::from_value(b"\\ISO 2022 IR 87");
    // A recognized escape sequence for a set (0008,0005) does not declare.
    assert_eq!(set.decode(b"\x1B$)C\xC7\xD1").unwrap(), "한");
    // No reset at `^`: G1 stays designated across a component.
    let korean = Cs::from_value(b"\\ISO 2022 IR 149");
    assert_eq!(korean.decode(b"\x1B$)C\xC7\xD1^\xC7\xD1").unwrap(), "한^한");
    // But at a line end, as PS3.5 §6.1.2.5.3 says.
    assert_eq!(
        korean.decode(b"\x1B$)C\xC7\xD1\r\n\xC7\xD1"),
        Err(CharsetError::InvalidByte { offset: 8 })
    );
    assert_eq!(
        set.decode(b"\x1B$B;3\nED").unwrap(),
        "山\nED",
        "G0 back to ASCII after LF"
    );
    // SPACE is a space in a two-byte G0.
    assert_eq!(set.decode(b"\x1B$B;3 ED\x1B(B").unwrap(), "山 田");
    // Value 1 a multi-byte G1 term: designated from the start.
    assert_eq!(
        Cs::from_value(b"ISO 2022 IR 149")
            .decode(b"a\xC7\xD1")
            .unwrap(),
        "a한"
    );
    // A Japanese multi-byte term as value 1: ASCII in G0.
    assert_eq!(
        Cs::from_value(b"ISO 2022 IR 87")
            .decode(b"ab\x1B$B;3")
            .unwrap(),
        "ab山"
    );
}

#[test]
fn undeclared_escape_sequences_are_found_at_their_esc() {
    // Covers: REQ-OBJ-0008
    // PS3.5 §6.1.2.4: the sets escape sequences switch to are Values 2 to n; under a single
    // value (§6.1.2.5.4) only value 1's initial G0 and G1 are declared.
    let latin = extensions(b"\\ISO 2022 IR 100");
    assert_eq!(latin.undeclared_escape(b"\x1B$B;3"), Some(0));
    assert_eq!(latin.undeclared_escape(b"ab \x1B-A\xE9\x1B(J"), Some(7));
    assert_eq!(latin.undeclared_escape(b"\x1B-A\xE9\x1B(Bx"), None);
    assert_eq!(latin.undeclared_escape(b"no escape"), None);
    // An escape sequence this type does not know is decoding's to refuse.
    assert_eq!(latin.undeclared_escape(b"\x1B(Z"), None);
    // A truncated ESC at the end.
    assert_eq!(latin.undeclared_escape(b"a\x1B"), None);

    let japanese = extensions(b"ISO 2022 IR 13\\ISO 2022 IR 87");
    assert_eq!(
        japanese.undeclared_escape(b"\xD4\x1B$B;3\x1B(J"),
        None,
        "JIS X 0201 and JIS X 0208"
    );
    assert_eq!(
        japanese.undeclared_escape(b"\x1B$B;3\x1B(B"),
        Some(5),
        "ASCII is ISO 2022 IR 6, not declared"
    );
    assert_eq!(japanese.undeclared_escape(b"\x1B$)C\xC7\xD1"), Some(0));

    // A single value: only what value 1 designates at the start.
    let single = extensions(b"ISO 2022 IR 87");
    assert_eq!(single.undeclared_escape(b"ab\x1B$B;3"), Some(2));
    assert_eq!(single.undeclared_escape(b"ab\x1B(B"), None);
    let korean = extensions(b"ISO 2022 IR 149");
    assert_eq!(korean.undeclared_escape(b"\x1B$)C\xC7\xD1"), None);
    assert_eq!(korean.undeclared_escape(b"\x1B$)A\xC7\xD1"), Some(0));
    let latin = extensions(b"ISO 2022 IR 100");
    assert_eq!(latin.undeclared_escape(b"\x1B-A\xE9"), None);
    assert_eq!(latin.undeclared_escape(b"\x1B-B\xE9"), Some(0));
}

#[test]
fn borrows_when_the_bytes_are_the_text() {
    // Covers: REQ-OBJ-0008
    let set = Cs::from_value(b"\\ISO 2022 IR 87");
    assert!(matches!(set.decode(b"Yamada"), Ok(Cow::Borrowed(_))));
    assert!(matches!(set.encode("Yamada"), Ok(Cow::Borrowed(_))));
    let romaji = Cs::from_value(b"ISO 2022 IR 13\\ISO 2022 IR 87");
    assert!(
        matches!(romaji.decode(b"abc"), Ok(Cow::Owned(_))),
        "JIS X 0201 romaji differs from ASCII"
    );
}

#[test]
fn a_backslash_byte_inside_a_two_byte_character_is_no_delimiter() {
    // Covers: REQ-OBJ-0008
    let set = Cs::from_value(b"\\ISO 2022 IR 87");
    // 0x215C is FULLWIDTH PLUS SIGN, 0x5C21 a kanji.
    let bytes = b"A\x1B$B!\\\x1B(B\\\x1B$B\\!\x1B(B";
    assert_eq!(strings(Vr::Pn, set, bytes), ["A\u{FF0B}", "\u{68D4}"]);
    assert_eq!(strings(Vr::Lo, set, b"a\\b "), ["a", "b"]);
    assert_eq!(
        crate::object::split_values(Vr::Pn, bytes).map(|values| values.len()),
        Some(4),
        "the charset-agnostic split cannot tell"
    );
    let element = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, bytes.to_vec());
    assert_eq!(element.text_in(set).unwrap(), "A\u{FF0B}\\\u{68D4}");
    let names = element.person_names_in(set).unwrap();
    assert_eq!(names.len(), 2);
    // And encoding it again gives the same bytes.
    let encoded = DataElement::from_strs(tags::PATIENT_NAME, Vr::Pn, set, &["A＋", "棔"]).unwrap();
    assert_eq!(encoded.value_bytes(), Some(&bytes[..]));
    // The whole field decodes, each value from value 1's set: after the delimiter G0 is ASCII
    // even if the value before did not switch back.
    let element = DataElement::bytes(tags::PATIENT_NAME, Vr::Pn, b"\x1B(Ja\\b".to_vec());
    let romaji = Cs::from_value(b"ISO 2022 IR 13\\ISO 2022 IR 87");
    assert_eq!(element.text_in(romaji).unwrap(), "a\u{A5}b");
}

#[test]
fn the_encoder_restores_value_1_where_the_standard_says() {
    // Covers: REQ-OBJ-0008
    // PS3.5 §6.1.2.5.3. In PN, value 1's sets before `^` and `=`, and every set designated
    // again in the next component; elsewhere neither.
    let korean = Cs::from_value(b"\\ISO 2022 IR 149");
    assert_eq!(
        value(Vr::Pn, korean, "한^한"),
        b"\x1B$)C\xC7\xD1^\x1B$)C\xC7\xD1"
    );
    assert_eq!(value(Vr::Lo, korean, "한^한"), b"\x1B$)C\xC7\xD1^\xC7\xD1");
    assert_eq!(
        korean.encode("한^한").unwrap().as_ref(),
        b"\x1B$)C\xC7\xD1^\xC7\xD1",
        "the public encode knows no VR: not PN"
    );
    let greek = Cs::from_value(b"ISO 2022 IR 100\\ISO 2022 IR 126");
    assert_eq!(value(Vr::Pn, greek, "α^é"), b"\x1B-F\xE1\x1B-A^\xE9");
    assert_eq!(value(Vr::Lo, greek, "α^é"), b"\x1B-F\xE1^\x1B-A\xE9");
    // Before a TAB (and every other control) and the end of the value, but G1 only if value 1
    // has one: with value 1 empty there is nothing to restore, and no need to designate again
    // within the line.
    let japanese = Cs::from_value(b"\\ISO 2022 IR 87");
    assert_eq!(
        value(Vr::Lt, japanese, "山\t田"),
        b"\x1B$B;3\x1B(B\t\x1B$BED\x1B(B"
    );
    assert_eq!(
        value(Vr::Lt, korean, "한\t한"),
        b"\x1B$)C\xC7\xD1\t\xC7\xD1"
    );
    assert_eq!(
        value(Vr::Lt, korean, "한\n한"),
        b"\x1B$)C\xC7\xD1\n\x1B$)C\xC7\xD1",
        "a new line designates again"
    );
    // SPACE needs no switch.
    assert_eq!(value(Vr::Lo, japanese, "山 田"), b"\x1B$B;3 ED\x1B(B");
    // The first set that has a character wins: value 1's, then the others in order.
    let both = Cs::from_value(b"\\ISO 2022 IR 87\\ISO 2022 IR 159\\ISO 2022 IR 100");
    assert_eq!(
        value(Vr::Lo, both, "±"),
        b"\x1B$B!^\x1B(B",
        "JIS X 0208 before Latin-1"
    );
    assert_eq!(
        value(Vr::Lo, both, "é"),
        b"\x1B$(D+1\x1B(B",
        "JIS X 0212 has it, and is declared before Latin-1"
    );
    let latin_first = Cs::from_value(b"\\ISO 2022 IR 100\\ISO 2022 IR 159");
    assert_eq!(value(Vr::Lo, latin_first, "é"), b"\x1B-A\xE9");
    assert_eq!(value(Vr::Lo, both, "~"), b"~", "ASCII before JIS X 0212");
}

#[test]
fn what_no_declared_set_has_is_refused() {
    // Covers: REQ-OBJ-0008
    let japanese = Cs::from_value(b"\\ISO 2022 IR 87");
    assert_eq!(
        japanese.encode("山한"),
        Err(CharsetError::Unencodable { offset: 3 })
    );
    assert_eq!(
        japanese.encode("a\x1Bb"),
        Err(CharsetError::Unencodable { offset: 1 }),
        "an ESC in the text would be read as an escape sequence"
    );
    assert_eq!(
        japanese.encode("\x0E"),
        Err(CharsetError::Unencodable { offset: 0 })
    );
    assert_eq!(
        japanese.encode("é"),
        Err(CharsetError::Unencodable { offset: 0 }),
        "no G1 declared"
    );
    // A value delimiter is no character of a multi-valued VR: the yen sign of JIS X 0201 is
    // 05/12 too.
    let romaji = Cs::from_value(b"ISO 2022 IR 13\\ISO 2022 IR 87");
    let error = DataElement::from_strs(tags::PATIENT_NAME, Vr::Pn, romaji, &["山¥"]);
    assert_eq!(
        error,
        Err(SetError::InvalidValue {
            index: 0,
            vr: Vr::Pn,
            source: TextError::InvalidCharacter { offset: 3 }
        })
    );
    assert_eq!(field(Vr::Lt, romaji, "¥"), b"\x5C ", "LT has no delimiter");
    // Another declared set that has it is used instead.
    let latin = Cs::from_value(b"ISO 2022 IR 13\\ISO 2022 IR 100");
    assert_eq!(field(Vr::Pn, latin, "¥"), b"\x1B-A\xA5\x1B)I ");
}

#[test]
fn a_single_value_allows_no_code_extensions() {
    // Covers: REQ-OBJ-0008, REQ-OBJ-0011
    // PS3.5 §6.1.2.5.4: under a single value of (0008,0005) "Code Extension shall not be used".
    let unencodable = |offset| Err(SetError::Unencodable { index: 0, offset });
    let mut set = Dataset::new();
    set.set_character_set(Cs::from_value(b"ISO 2022 IR 87"))
        .unwrap();
    assert_eq!(
        set.get(tags::SPECIFIC_CHARACTER_SET).unwrap().value_bytes(),
        Some(&b"ISO 2022 IR 87"[..]),
        "still the single value"
    );
    assert_eq!(
        set.set_str(tags::PATIENT_ID, "Yamada 山田"),
        unencodable(7),
        "no ESC $ B under a lone ISO 2022 IR 87"
    );
    let name = PersonName::parse("Yamada^Tarou=山田^太郎").unwrap();
    assert_eq!(set.set_pn(tags::PATIENT_NAME, &name), unencodable(13));
    set.set_str(tags::PATIENT_ID, "Yamada").unwrap();
    assert_eq!(
        set.get(tags::PATIENT_ID).unwrap().value_bytes(),
        Some(&b"Yamada"[..])
    );
    let mut set = Dataset::new();
    set.set_character_set(Cs::from_value(b"ISO 2022 IR 159"))
        .unwrap();
    assert_eq!(set.set_str(tags::PATIENT_ID, "丂"), unencodable(0));
    // A lone single-byte term: its G0 and G1, no other set.
    let mut set = Dataset::new();
    set.set_character_set(Cs::from_value(b"ISO 2022 IR 100"))
        .unwrap();
    set.set_str(tags::PATIENT_NAME, "Müller^Jürgen").unwrap();
    assert_eq!(
        set.get(tags::PATIENT_NAME).unwrap().value_bytes(),
        Some(&b"M\xFCller^J\xFCrgen "[..]),
        "Latin-1 in G1, without an escape sequence"
    );
    assert_eq!(set.set_str(tags::PATIENT_ID, "Mα"), unencodable(1));
    assert_eq!(set.set_str(tags::PATIENT_ID, "山"), unencodable(0));
    let katakana = Cs::from_value(b"ISO 2022 IR 13");
    assert_eq!(field(Vr::Pn, katakana, "ﾔﾏﾀﾞ"), b"\xD4\xCF\xC0\xDE");
    assert_eq!(
        katakana.encode_value(Vr::Lo, "ﾔ山"),
        Err(EncodeError::Unencodable { offset: 3 })
    );
    // Value 1 a multi-byte G1 term, which the decoder has in G1 from the start: no escape
    // sequence needed, so none written.
    let korean = Cs::from_value(b"ISO 2022 IR 149");
    assert_eq!(
        value(Vr::Pn, korean, "홍^길동"),
        b"\xC8\xAB^\xB1\xE6\xB5\xBF"
    );
    assert_eq!(
        korean.encode("홍ｱ"),
        Err(CharsetError::Unencodable { offset: 3 })
    );
    // A term repeated is kept once: (0008,0005) then declares no other set, and the encoder
    // takes it as the single value it is written back as.
    let repeated = Cs::from_value(b"ISO 2022 IR 87\\ISO 2022 IR 87");
    assert_eq!(repeated, Cs::from_value(b"ISO 2022 IR 87"));
    assert_eq!(
        repeated.encode("山"),
        Err(CharsetError::Unencodable { offset: 0 })
    );
    // With a second value, value 1 takes part in Code Extension.
    let two = Cs::from_value(b"ISO 2022 IR 87\\ISO 2022 IR 159");
    assert_eq!(value(Vr::Lo, two, "山"), b"\x1B$B;3\x1B(B");
    let latin = Cs::from_value(b"ISO 2022 IR 100\\ISO 2022 IR 126");
    assert_eq!(value(Vr::Lo, latin, "Mα"), b"M\x1B-F\xE1\x1B-A");
}

#[test]
fn a_single_value_decodes_escape_sequences_as_before() {
    // Covers: REQ-OBJ-0008
    // Decoding stays lenient: an escape sequence under a single value, which PS3.5
    // §6.1.2.5.4 does not allow, still says what follows.
    let japanese = Cs::from_value(b"ISO 2022 IR 87");
    assert_eq!(japanese.decode(b"\x1B$B;3ED\x1B(B").unwrap(), "山田");
    assert_eq!(
        strings(
            Vr::Pn,
            japanese,
            b"Yamada^Tarou=\x1B$B;3ED\x1B(B^\x1B$BB@O:\x1B(B"
        ),
        ["Yamada^Tarou=山田^太郎"]
    );
    assert_eq!(
        strings(
            Vr::Lo,
            Cs::from_value(b"ISO 2022 IR 159"),
            b"\x1B$(D0!\x1B(B"
        ),
        ["丂"]
    );
    let latin = Cs::from_value(b"ISO 2022 IR 100");
    assert_eq!(latin.decode(b"M\xFCller").unwrap(), "Müller");
    assert_eq!(latin.decode(b"M\x1B-F\xE1\x1B-A\xFC").unwrap(), "Mαü");
    let mut set = Dataset::new();
    set.set_character_set(japanese).unwrap();
    set.insert(DataElement::bytes(
        tags::PATIENT_NAME,
        Vr::Pn,
        b"\x1B$B;3ED\x1B(B".to_vec(),
    ));
    assert_eq!(
        set.get(tags::PATIENT_NAME)
            .unwrap()
            .strings_in(set.character_set())
            .unwrap(),
        ["山田"]
    );
}

#[test]
fn setters_encode_under_code_extensions() {
    // Covers: REQ-OBJ-0008, REQ-OBJ-0011
    let mut set = Dataset::new();
    let japanese = Cs::from_value(b"ISO 2022 IR 13\\ISO 2022 IR 87");
    set.set_character_set(japanese).unwrap();
    assert_eq!(
        set.get(tags::SPECIFIC_CHARACTER_SET).unwrap().value_bytes(),
        Some(&b"ISO 2022 IR 13\\ISO 2022 IR 87 "[..])
    );
    assert_eq!(set.character_set(), japanese);
    let name = PersonName::parse("ﾔﾏﾀﾞ^ﾀﾛｳ=山田^太郎=やまだ^たろう").unwrap();
    set.set_pn(tags::PATIENT_NAME, &name).unwrap();
    assert_eq!(
        set.get(tags::PATIENT_NAME).unwrap().value_bytes(),
        Some(&b"\xD4\xCF\xC0\xDE^\xC0\xDB\xB3=\x1B$B;3ED\x1B(J^\x1B$BB@O:\x1B(J=\x1B$B$d$^$@\x1B(J^\x1B$B$?$m$&\x1B(J"[..])
    );
    assert_eq!(
        set.set_str(tags::PATIENT_ID, "홍"),
        Err(SetError::Unencodable {
            index: 0,
            offset: 0
        }),
        "KS X 1001 is not declared"
    );
    // An empty value 1 is written as such.
    let mut set = Dataset::new();
    set.set_character_set(Cs::from_value(b"\\ISO 2022 IR 149"))
        .unwrap();
    assert_eq!(
        set.get(tags::SPECIFIC_CHARACTER_SET).unwrap().value_bytes(),
        Some(&b"\\ISO 2022 IR 149"[..])
    );
    set.set_strs(tags::OTHER_PATIENT_NAMES, &["홍^길동", "Hong^Gildong"])
        .unwrap();
    let element = set.get(tags::OTHER_PATIENT_NAMES).unwrap();
    assert_eq!(
        element.value_bytes(),
        Some(&b"\x1B$)C\xC8\xAB^\x1B$)C\xB1\xE6\xB5\xBF\\Hong^Gildong"[..])
    );
    assert_eq!(
        element.strings_in(set.character_set()).unwrap(),
        ["홍^길동", "Hong^Gildong"]
    );
}

#[test]
fn an_items_own_code_extensions_replace_the_enclosing_set() {
    // Covers: REQ-OBJ-0008
    // PS3.3 §C.12.1.1.2: an item's Specific Character Set applies inside it.
    let mut set = Dataset::new();
    set.set_character_set(Cs::IsoIr100).unwrap();
    let item = set
        .push_item(tags::REFERENCED_PATIENT_SEQUENCE, Dataset::new())
        .unwrap();
    assert_eq!(item.character_set(), Cs::IsoIr100);
    let korean = Cs::from_value(b"\\ISO 2022 IR 149");
    item.set_character_set(korean).unwrap();
    item.set_str(tags::PATIENT_NAME, "홍^길동").unwrap();
    item.push_item(tags::REFERENCED_STUDY_SEQUENCE, Dataset::new())
        .unwrap();
    let nested = item.item_mut(tags::REFERENCED_STUDY_SEQUENCE, 0).unwrap();
    assert_eq!(nested.character_set(), korean, "inherited");
    nested.set_str(tags::STUDY_DESCRIPTION, "한글").unwrap();
    assert_eq!(
        nested.get(tags::STUDY_DESCRIPTION).unwrap().value_bytes(),
        Some(&b"\x1B$)C\xC7\xD1\xB1\xDB"[..])
    );
    set.set_str(tags::PATIENT_NAME, "Müller").unwrap();
    assert_eq!(
        set.get(tags::PATIENT_NAME).unwrap().value_bytes(),
        Some(&b"M\xFCller"[..])
    );
    // The enclosing set changes; the item keeps its own.
    set.set_character_set(Cs::IsoIr192).unwrap();
    let item = set.item(tags::REFERENCED_PATIENT_SEQUENCE, 0).unwrap();
    assert_eq!(item.character_set(), korean);
    let nested = item.item(tags::REFERENCED_STUDY_SEQUENCE, 0).unwrap();
    assert_eq!(nested.character_set(), korean);
    assert_eq!(
        item.get(tags::PATIENT_NAME)
            .unwrap()
            .person_names_in(item.character_set())
            .unwrap()[0]
            .to_string(),
        "홍^길동"
    );
}

/// Every set a term designates, and the characters of each as text.
fn characters(graphic: Graphic) -> Vec<char> {
    match graphic {
        Graphic::Ascii => (0x21..=0x7F_u8).map(char::from).collect(),
        // The graphic characters only: the table has the C0 controls too, which the pool adds
        // apart, and SI and SO, which are no characters of a code extension.
        Graphic::Romaji | Graphic::Upper(_) => (0x21..=0xFF_u8)
            .filter_map(|byte| graphic.decode(&[byte]).map(|(c, _)| c))
            .collect(),
        _ => graphic
            .table()
            .into_iter()
            .flatten()
            .filter(|&&c| c != UNMAPPED)
            .filter_map(|&c| char::from_u32(u32::from(c)))
            .collect(),
    }
}

/// The (0008,0005) values the properties run under.
const VALUES: &[&[u8]] = &[
    b"\\ISO 2022 IR 87",
    b"ISO 2022 IR 13\\ISO 2022 IR 87\\ISO 2022 IR 159",
    b"\\ISO 2022 IR 149",
    b"\\ISO 2022 IR 58",
    b"ISO 2022 IR 100\\ISO 2022 IR 126\\ISO 2022 IR 144",
    b"ISO 2022 IR 166\\ISO 2022 IR 87\\ISO 2022 IR 149",
    b"ISO 2022 IR 6\\ISO 2022 IR 13\\ISO 2022 IR 58\\ISO 2022 IR 203",
    b"ISO 2022 IR 149",
];

/// Text drawn from the repertoires `value` declares, with the controls and delimiters the
/// encoder treats apart; no backslash or yen sign, which some sets have as the delimiter.
fn text_in(value: &'static [u8]) -> impl Strategy<Value = String> {
    let set = extensions(value);
    let mut pool: Vec<char> = set.candidates().flat_map(characters).collect();
    pool.extend([' ', '^', '=', '\r', '\n', '\t', '\x0C']);
    pool.retain(|&c| c != '\\' && c != '¥');
    pool.sort_unstable();
    pool.dedup();
    proptest::collection::vec(proptest::sample::select(pool), 0..40)
        .prop_map(|chars| chars.into_iter().collect())
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    #[test]
    fn decoding_inverts_encoding(
        (value, text) in proptest::sample::select(VALUES).prop_flat_map(|value| (Just(value), text_in(value))),
        vr in proptest::sample::select(&[Vr::Pn, Vr::Lo, Vr::Lt][..]),
    ) {
        // Covers: REQ-OBJ-0008
        let set = Cs::from_value(value);
        let text = if vr == Vr::Lt { text } else { text.replace(['\r', '\n', '\t', '\x0C'], "") };
        let encoded = set.encode_value(vr, &text).map_err(|e| TestCaseError::fail(format!("{e:?}")))?;
        prop_assert_eq!(set.decode(&encoded).map_err(|e| TestCaseError::fail(e.to_string()))?, text.as_str());
        // A value never holds the delimiter where a single-byte set is in G0.
        if vr.is_backslash_delimited() {
            let Cs::CodeExtensions(extensions) = set else { unreachable!() };
            prop_assert_eq!(extensions.split(&encoded).len(), 1);
        }
    }

    #[test]
    fn decoding_never_panics(
        value in proptest::sample::select(VALUES),
        bytes in proptest::collection::vec(prop_oneof![
            any::<u8>(),
            Just(0x1B_u8),
            Just(b'$'),
            Just(b'('),
            Just(b')'),
            Just(b'B'),
            Just(b'\\'),
        ], 0..64),
    ) {
        // Covers: REQ-OBJ-0008
        let set = Cs::from_value(value);
        let Cs::CodeExtensions(extensions) = set else { unreachable!() };
        let _ = set.decode(&bytes);
        let lossy = set.decode_lossy(&bytes);
        prop_assert!(lossy.chars().count() <= bytes.len());
        let _ = extensions.decode(&bytes, true, false);
        let values = extensions.split(&bytes);
        prop_assert_eq!(values.iter().map(|v| v.len()).sum::<usize>() + values.len() - 1, bytes.len());
    }
}

/// Text under the single value `term`: mostly characters of its own sets, some of other sets
/// (which only an escape sequence could reach), controls, delimiters and ESC.
fn text_under_single(term: &'static str) -> impl Strategy<Value = String> {
    let set = CodeExtensions::from_terms([term]).expect("a known term");
    let mut own: Vec<char> = set.candidates().flat_map(characters).collect();
    own.retain(|&c| c != '\\' && c != '¥');
    own.sort_unstable();
    own.dedup();
    let other = [
        '山', '丂', '한', '王', 'é', 'α', 'Ж', 'ｱ', 'ก', '\x1B', '\x0E',
    ];
    let special = [' ', '^', '=', '\r', '\n', '\t'];
    proptest::collection::vec(
        prop_oneof![
            8 => proptest::sample::select(own),
            1 => proptest::sample::select(other.to_vec()),
            1 => proptest::sample::select(special.to_vec()),
        ],
        0..24,
    )
    .prop_map(|chars| chars.into_iter().collect())
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 4))]

    #[test]
    fn setters_write_no_escape_under_a_single_value(
        (term, text) in proptest::sample::select(TERMS.map(|(_, term)| term).to_vec())
            .prop_flat_map(|term| (Just(term), text_under_single(term))),
        tag in proptest::sample::select(vec![
            tags::PATIENT_NAME,
            tags::PATIENT_ID,
            tags::STATION_NAME,
            tags::ADDITIONAL_PATIENT_HISTORY,
        ]),
    ) {
        // Covers: REQ-OBJ-0008, REQ-OBJ-0011
        // PS3.5 §6.1.2.5.4: no Code Extension under a single value.
        let charset = Cs::from_value(term.as_bytes());
        let mut set = Dataset::new();
        set.set_character_set(charset).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(set.character_set(), charset);
        // Leading and trailing spaces are padding to some VRs.
        let text = text.trim_matches(' ');
        if set.set_str(tag, text).is_ok() {
            let element = set.get(tag).ok_or_else(|| TestCaseError::fail("set"))?;
            let bytes = element.value_bytes().unwrap_or_default();
            prop_assert!(!bytes.contains(&0x1B), "{term}: {text:?} as {bytes:?}");
            let values = element
                .strings_in(charset)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(values.concat(), text);
        }
        for vr in [Vr::Pn, Vr::Lo, Vr::Lt] {
            if let Ok(bytes) = charset.encode_value(vr, text) {
                prop_assert!(!bytes.contains(&0x1B), "{term}: {text:?} as {vr} {bytes:?}");
            }
        }
    }
}
