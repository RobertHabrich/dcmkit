//! `cargo xtask lint-uids` — standard UIDs are named once, in the generated registry.
//!
//! Fails on a `"…"`, `b"…"` or raw (`r#"…"#`) literal containing a UID under the DICOM root
//! (`1.2.840.10008.`) that has a constant in `crates/dcmkit-dictionary/src/generated/uids.rs`, naming the constant
//! to use instead. Unregistered values (made-up UIDs, prefixes) and mentions in comments are
//! fine, and so are the standard's own words, quoted in a generated table ([`EXEMPT_FILES`]).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

const UIDS_TABLE: &str = "crates/dcmkit-dictionary/src/generated/uids.rs";

/// Files the lint does not apply to, each with its reason.
const EXEMPT_FILES: &[(&str, &str)] = &[(
    "crates/dcmkit-iod/src/generated/iod_tables.rs",
    "quotes the conditions of PS3.3 as the standard words them, and some name SOP Classes by \
     UID; the generator names every UID of its code by the dictionary's constant",
)];

/// The root of every UID the standard registers (PS3.5 §9.1, PS3.6 Annex A).
const DICOM_ROOT: &str = "1.2.840.10008.";

pub fn run(root: &Path) -> ExitCode {
    super::run_lint(
        root,
        "UID",
        UIDS_TABLE,
        EXEMPT_FILES,
        parse_constants,
        BTreeMap::len,
        check,
    )
}

/// The messages for one source line: one per UID literal that has a constant in `constants`.
fn check(constants: &BTreeMap<String, String>, line: &str) -> Vec<String> {
    uid_literals(line)
        .into_iter()
        .filter_map(|uid| {
            constants
                .get(uid)
                .map(|name| format!("{uid:?} — use dcmkit_dictionary::uids::{name}"))
        })
        .collect()
}

/// Maps UID value to constant name for every `pub const NAME: &str = "…";` line of the generated
/// table.
fn parse_constants(table: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in table.lines() {
        let Some(rest) = line.trim_start().strip_prefix("pub const ") else {
            continue;
        };
        let Some((name, rest)) = rest.split_once(':') else {
            continue;
        };
        let Some((_, rest)) = rest.split_once('"') else {
            continue;
        };
        let Some((value, _)) = rest.split_once('"') else {
            continue;
        };
        out.entry(value.to_owned())
            .or_insert_with(|| name.trim().to_owned());
    }
    out
}

/// Every UID under [`DICOM_ROOT`] that sits inside a string literal on `line`; the UID ends at
/// the first character that is neither a digit nor a dot, so padding such as `\0` and text after
/// it are not part of it. Comments (`//` outside a string) are ignored.
fn uid_literals(line: &str) -> Vec<&str> {
    let (code_end, strings) = scan(line);
    let code = &line[..code_end];
    let mut out = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = code[search_from..].find(DICOM_ROOT) {
        let start = search_from + offset;
        let len = code[start..]
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(code.len() - start);
        let uid = code[start..start + len].trim_end_matches('.');
        if strings.iter().any(|s| s.contains(&start)) {
            out.push(uid);
        }
        search_from = start + DICOM_ROOT.len();
    }
    out
}

/// Reads `line` as Rust source: the byte offset where a `//` comment starts outside any string
/// (the line's length if none), and the byte ranges of the string literals' contents before it.
///
/// Understands `"…"` and `b"…"` with `\` escapes, raw strings (`r"…"`, `r#"…"#`, `br##"…"##`, …)
/// whose body may hold `"` and `\` unescaped, and the character literals `'"'` and `'\"'`. A
/// literal that continues past the end of the line runs to the end of it: the lint reads one line
/// at a time.
fn scan(line: &str) -> (usize, Vec<std::ops::Range<usize>>) {
    let bytes = line.as_bytes();
    let mut strings = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => return (i, strings),
            b'\'' if line[i..].starts_with("'\"'") => i += 3,
            b'\'' if line[i..].starts_with("'\\\"'") => i += 4,
            b'"' => {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j] != b'"' {
                    j += if bytes[j] == b'\\' { 2 } else { 1 };
                }
                let end = j.min(bytes.len());
                strings.push(start..end);
                i = end + 1;
            }
            b'r' if starts_raw_string(line, i) => {
                let hashes = bytes[i + 1..].iter().take_while(|&&b| b == b'#').count();
                let start = i + 1 + hashes + 1;
                let closing = format!("\"{}", "#".repeat(hashes));
                let end = line[start..]
                    .find(&closing)
                    .map_or(bytes.len(), |at| start + at);
                strings.push(start..end);
                i = end + closing.len();
            }
            _ => i += 1,
        }
    }
    (bytes.len(), strings)
}

/// Whether the `r` at byte `at` opens a raw string: `r` or `br`/`cr`, not the end of an
/// identifier, followed by any number of `#` and a `"`.
fn starts_raw_string(line: &str, at: usize) -> bool {
    let bytes = line.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let prefix_start = match at.checked_sub(1).map(|p| bytes[p]) {
        Some(b'b' | b'c') => at - 1,
        _ => at,
    };
    if prefix_start > 0 && is_ident(bytes[prefix_start - 1]) {
        return false;
    }
    let hashes = bytes[at + 1..].iter().take_while(|&&b| b == b'#').count();
    bytes.get(at + 1 + hashes) == Some(&b'"')
}

#[cfg(test)]
mod tests {
    use super::super::markdown::rust_lines;
    use super::{check, parse_constants, uid_literals};

    #[test]
    fn finds_uids_inside_string_literals() {
        assert_eq!(
            uid_literals(r#"from_uid("1.2.840.10008.1.2.1")"#),
            ["1.2.840.10008.1.2.1"]
        );
        assert_eq!(
            uid_literals(r#"b"1.2.840.10008.1.2\0".to_vec()"#),
            ["1.2.840.10008.1.2"],
            "byte string with NUL padding"
        );
        assert_eq!(
            uid_literals(r#""1.2.840.10008.1.2.1 ""#),
            ["1.2.840.10008.1.2.1"],
            "space padding"
        );
        assert_eq!(
            uid_literals(r#"let s = "ts=1.2.840.10008.1.2.4.50;x";"#),
            ["1.2.840.10008.1.2.4.50"],
            "mid-string"
        );
        assert_eq!(
            uid_literals(r#"["1.2.840.10008.1.1", "1.2.840.10008.1.2"]"#),
            ["1.2.840.10008.1.1", "1.2.840.10008.1.2"],
            "several on one line"
        );
        assert_eq!(
            uid_literals(r#""1.2.840.10008.1.2.""#),
            ["1.2.840.10008.1.2"],
            "a trailing dot is not part of the UID"
        );
    }

    #[test]
    fn ignores_comments_and_code_outside_strings() {
        assert_eq!(
            uid_literals("/// UID `1.2.840.10008.1.2` (PS3.5 A.1)"),
            [""; 0]
        );
        assert_eq!(uid_literals("    // see 1.2.840.10008.1.2.1"), [""; 0]);
        assert_eq!(
            uid_literals(r#"foo(); // was "1.2.840.10008.1.2""#),
            [""; 0],
            "quoted UID inside a trailing comment"
        );
        assert_eq!(
            uid_literals(r#"assert_eq!(x, "a\"b"); // 1.2.840.10008.1.2"#),
            [""; 0],
            "escaped quote does not open a string"
        );
        assert_eq!(
            uid_literals(r#"let url = "http://x/1.2.840.10008.1.2"; // note"#),
            ["1.2.840.10008.1.2"],
            "a // inside a string is not a comment"
        );
        assert_eq!(uid_literals("1.2.840.10008.1.2"), [""; 0]);
    }

    #[test]
    fn reads_raw_strings() {
        assert_eq!(
            uid_literals(r##"let j = r#"[ "1.2.840.10008.5.1.4.1.1.2" ]"#;"##),
            ["1.2.840.10008.5.1.4.1.1.2"],
            "inner quotes do not end a raw string"
        );
        assert_eq!(
            uid_literals(r###"r##"a "# "1.2.840.10008.1.2" "##"###),
            ["1.2.840.10008.1.2"],
            "only the matching number of hashes ends it"
        );
        assert_eq!(
            uid_literals(r##"br#"x "1.2.840.10008.1.2\0""#"##),
            ["1.2.840.10008.1.2"],
            "raw byte string, backslash is not an escape"
        );
        assert_eq!(
            uid_literals(r#"r"1.2.840.10008.1.2\" ; "1.2.840.10008.1.1""#),
            ["1.2.840.10008.1.2", "1.2.840.10008.1.1"],
            "a trailing backslash does not escape the closing quote of a raw string"
        );
        assert_eq!(
            uid_literals(r##"r#"a"# + 1.2.840.10008.1.2"##),
            [""; 0],
            "a UID after the raw string is code"
        );
        assert_eq!(
            uid_literals(r##"r#"a // b"# ; "1.2.840.10008.1.2""##),
            ["1.2.840.10008.1.2"],
            "a // inside a raw string is not a comment"
        );
        assert_eq!(
            uid_literals(r#"for_r"1.2.840.10008.1.2""#),
            ["1.2.840.10008.1.2"],
            "an r ending an identifier is not a raw prefix; the plain string is read"
        );
    }

    #[test]
    fn reads_quote_character_literals() {
        assert_eq!(
            uid_literals(r#"if c == '"' { x("1.2.840.10008.1.2") }"#),
            ["1.2.840.10008.1.2"],
            "a '\"' character is not a string"
        );
        assert_eq!(
            uid_literals(r#"c == '\"' || y == 1.2.840.10008.1.2"#),
            [""; 0]
        );
    }

    #[test]
    fn finds_literals_whatever_path_uses_them() {
        // Through the facade crate (`dcmkit::…`) a literal is the same literal, and the constant
        // it should use, `dcmkit::dictionary::uids::…`, holds none.
        assert_eq!(
            uid_literals(r#"const CT: &str = "1.2.840.10008.5.1.4.1.1.2"; // dcmkit::dictionary"#),
            ["1.2.840.10008.5.1.4.1.1.2"]
        );
        assert_eq!(
            uid_literals(r#"dcmkit::encoding::TransferSyntax::from_uid("1.2.840.10008.1.2.1")"#),
            ["1.2.840.10008.1.2.1"]
        );
        assert_eq!(
            uid_literals("let uid = dcmkit::dictionary::uids::CT_IMAGE_STORAGE;"),
            [""; 0]
        );
    }

    #[test]
    fn reads_constants_from_the_generated_table() {
        let table = "// ---- Transfer Syntax (2) ----\n\n\
                     /// `1.2.840.10008.1.2` Implicit VR Little Endian — Transfer Syntax.\n\
                     pub const IMPLICIT_VR_LITTLE_ENDIAN: &str = \"1.2.840.10008.1.2\";\n\
                     pub const EXPLICIT_VR_LITTLE_ENDIAN: &str = \"1.2.840.10008.1.2.1\";\n\
                     pub(crate) static ALL: [(&str, &str); 2] = [\n";
        let constants = parse_constants(table);
        assert_eq!(constants.len(), 2);
        assert_eq!(constants["1.2.840.10008.1.2"], "IMPLICIT_VR_LITTLE_ENDIAN");
        assert_eq!(
            constants["1.2.840.10008.1.2.1"],
            "EXPLICIT_VR_LITTLE_ENDIAN"
        );
        assert!(
            !constants.contains_key("1.2.840.10008.1"),
            "a prefix is not registered"
        );
    }

    #[test]
    fn flags_a_uid_literal_in_a_guide_chapter_rust_block() {
        // A chapter of the user guide: the literal in its prose and in its `toml` and `text`
        // blocks is documentation; in its `rust` block, a shown or a hidden line, it is code,
        // unless a comment holds it.
        let chapter = include_str!("testdata/chapter.md");
        let constants =
            parse_constants("pub const IMPLICIT_VR_LITTLE_ENDIAN: &str = \"1.2.840.10008.1.2\";\n");
        let flagged: Vec<(usize, Vec<String>)> = rust_lines(chapter)
            .into_iter()
            .map(|(number, line)| (number, check(&constants, line)))
            .filter(|(_, messages)| !messages.is_empty())
            .collect();
        let message =
            "\"1.2.840.10008.1.2\" — use dcmkit_dictionary::uids::IMPLICIT_VR_LITTLE_ENDIAN"
                .to_string();
        assert_eq!(
            flagged,
            [(22, vec![message.clone()]), (23, vec![message])],
            "the hidden line 22 and the shown line 23; not the unregistered UID on line 24 or \
             the comment on line 25"
        );
    }
}
