//! `cargo xtask lint-uids` — standard UIDs are named once, in the generated registry.
//!
//! Fails on a `"…"` or `b"…"` literal containing a UID under the DICOM root (`1.2.840.10008.`)
//! that has a constant in `crates/dcmkit-dictionary/src/generated/uids.rs`, naming the constant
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
    let code = code_part(line);
    let mut out = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = code[search_from..].find(DICOM_ROOT) {
        let start = search_from + offset;
        let len = code[start..]
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(code.len() - start);
        let uid = code[start..start + len].trim_end_matches('.');
        if inside_string(&code[..start]) {
            out.push(uid);
        }
        search_from = start + DICOM_ROOT.len();
    }
    out
}

/// `line` up to a `//` that is outside a string literal (so doc, line and trailing comments are
/// dropped).
fn code_part(line: &str) -> &str {
    let mut inside = false;
    let mut escaped = false;
    let mut prev_slash = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && inside {
            escaped = true;
        } else if c == '"' {
            inside = !inside;
        } else if c == '/' && !inside {
            if prev_slash {
                return &line[..i - 1];
            }
            prev_slash = true;
            continue;
        }
        prev_slash = false;
    }
    line
}

/// Whether the text following `prefix` is inside a `"…"` literal: an odd number of unescaped
/// double quotes precede it.
fn inside_string(prefix: &str) -> bool {
    let mut inside = false;
    let mut escaped = false;
    for c in prefix.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' && inside {
            escaped = true;
        } else if c == '"' {
            inside = !inside;
        }
    }
    inside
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
