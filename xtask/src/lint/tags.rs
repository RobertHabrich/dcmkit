//! `cargo xtask lint-tags` — standard tags are named once, in the generated dictionary.
//!
//! Fails on a `Tag::new(0xGGGG, 0xEEEE)` literal whose tag has a constant in
//! `crates/dcmkit-dictionary/src/generated/tags.rs`, naming the constant to use instead. Tags
//! without a constant (private tags, deliberately unknown tags) are fine.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

const TAGS_TABLE: &str = "crates/dcmkit-dictionary/src/generated/tags.rs";

pub fn run(root: &Path) -> ExitCode {
    super::run_lint(
        root,
        "tag",
        TAGS_TABLE,
        &[],
        parse_constants,
        BTreeMap::len,
        check,
    )
}

/// The messages for one source line: one per tag literal that has a constant in `constants`.
fn check(constants: &BTreeMap<(u16, u16), String>, line: &str) -> Vec<String> {
    tag_literals(line)
        .into_iter()
        .filter_map(|tag| {
            constants.get(&tag).map(|name| {
                format!(
                    "Tag::new({:#06X}, {:#06X}) — use dcmkit_dictionary::tags::{name}",
                    tag.0, tag.1
                )
            })
        })
        .collect()
}

/// Maps `(group, element)` to the constant name for every
/// `pub const NAME: Tag = Tag::new(0x…, 0x…);` line of the generated table.
fn parse_constants(table: &str) -> BTreeMap<(u16, u16), String> {
    let mut out = BTreeMap::new();
    for line in table.lines() {
        let Some(rest) = line.trim_start().strip_prefix("pub const ") else {
            continue;
        };
        let Some((name, _)) = rest.split_once(':') else {
            continue;
        };
        if let Some(tag) = tag_literals(line).into_iter().next() {
            out.entry(tag).or_insert_with(|| name.trim().to_string());
        }
    }
    out
}

/// Every `Tag::new(0xGGGG, 0xEEEE)` with two hex literals on `line`.
fn tag_literals(line: &str) -> Vec<(u16, u16)> {
    const CALL: &str = "Tag::new(";
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(idx) = rest.find(CALL) {
        rest = &rest[idx + CALL.len()..];
        let Some((group, after_group)) = parse_hex(rest) else {
            continue;
        };
        let Some(after_comma) = after_group.trim_start().strip_prefix(',') else {
            continue;
        };
        let Some((element, after_element)) = parse_hex(after_comma.trim_start()) else {
            continue;
        };
        if after_element.trim_start().starts_with(')') {
            out.push((group, element));
        }
    }
    out
}

/// Parses a leading `0x` hex literal (underscores allowed), returning the value and the rest.
fn parse_hex(s: &str) -> Option<(u16, &str)> {
    let digits = s.strip_prefix("0x")?;
    let end = digits
        .find(|c: char| !c.is_ascii_hexdigit() && c != '_')
        .unwrap_or(digits.len());
    let literal: String = digits[..end].chars().filter(|c| *c != '_').collect();
    let value = u16::from_str_radix(&literal, 16).ok()?;
    Some((value, &digits[end..]))
}

#[cfg(test)]
mod tests {
    use super::super::markdown::rust_lines;
    use super::{check, parse_constants, tag_literals};

    #[test]
    fn finds_hex_tag_literals_only() {
        assert_eq!(
            tag_literals("let t = Tag::new(0x0010, 0x0010); Tag::new(0x7FE0,0x0010)"),
            [(0x0010, 0x0010), (0x7FE0, 0x0010)]
        );
        assert_eq!(tag_literals("Tag::new(group, element)"), []);
        assert_eq!(tag_literals("Tag::new(0x0028_u16, 0x0010)"), []);
        assert_eq!(
            tag_literals("Tag::new(0xFF_FE, 0xE0_00)"),
            [(0xFFFE, 0xE000)]
        );
    }

    #[test]
    fn finds_literals_written_through_any_path() {
        // The facade crate re-exports `dcmkit_core` as `dcmkit::core`: a literal or a local
        // constant written through it is the same literal, and the constant it should use is
        // reached as `dcmkit::dictionary::tags::…`, which holds no literal.
        assert_eq!(
            tag_literals("const NAME: dcmkit::core::Tag = dcmkit::core::Tag::new(0x0010, 0x0010);"),
            [(0x0010, 0x0010)]
        );
        assert_eq!(
            tag_literals("core::Tag::new(0x0008, 0x0018)"),
            [(0x0008, 0x0018)]
        );
        assert_eq!(
            tag_literals("let t = dcmkit::dictionary::tags::PATIENT_NAME;"),
            []
        );
    }

    #[test]
    fn reads_constants_from_the_generated_table() {
        let table = "pub const PATIENT_NAME: Tag = Tag::new(0x0010, 0x0010);\n\
                     pub const ITEM: Tag = Tag::new(0xFFFE, 0xE000);\n\
                     pub const ALL: [(&str, Tag); 2] = [\n";
        let constants = parse_constants(table);
        assert_eq!(constants.len(), 2);
        assert_eq!(constants[&(0x0010, 0x0010)], "PATIENT_NAME");
        assert_eq!(constants[&(0xFFFE, 0xE000)], "ITEM");
    }

    #[test]
    fn flags_a_tag_literal_in_a_guide_chapter_rust_block() {
        // A chapter of the user guide: the literal in its prose and in its `toml` and `text`
        // blocks is documentation; in its `rust` block, a shown or a hidden line, it is code.
        let chapter = include_str!("testdata/chapter.md");
        let constants =
            parse_constants("pub const PATIENT_NAME: Tag = Tag::new(0x0010, 0x0010);\n");
        let flagged: Vec<(usize, Vec<String>)> = rust_lines(chapter)
            .into_iter()
            .map(|(number, line)| (number, check(&constants, line)))
            .filter(|(_, messages)| !messages.is_empty())
            .collect();
        let message =
            "Tag::new(0x0010, 0x0010) — use dcmkit_dictionary::tags::PATIENT_NAME".to_string();
        assert_eq!(
            flagged,
            [(18, vec![message.clone()]), (20, vec![message])],
            "the hidden line 18 and the shown line 20; not the private tag on line 21"
        );
    }
}
