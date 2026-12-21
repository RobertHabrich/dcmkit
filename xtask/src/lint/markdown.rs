//! The Rust code of a Markdown file: the lines of its fenced code blocks that rustdoc may compile
//! as Rust, for the tag and UID lints ([`rust_lines`]), and those it does compile, for
//! `cargo xtask trace` ([`compiled_lines`]).
//!
//! The user guide's chapters are the documentation of `docs/book/lib.rs`'s modules, so rustdoc
//! decides what in them is Rust. The lints' rule is a deliberate superset of rustdoc's, as linting a
//! block that is not compiled does no harm: a fenced block is Rust when its info string is empty,
//! or when any of its tokens (split at commas and whitespace, with `{`, `}` and a leading `.`
//! dropped, so that `{.rust}` counts) is `rust` or one of rustdoc's attributes (`ignore`,
//! `no_run`, …). So `no_run,text` is Rust, as rustdoc has it, and so is `text,no_run`, which
//! rustdoc does not compile. A block tagged with nothing but other languages (`text`, `toml`,
//! `sh`, …) is not Rust, and neither is the prose around the blocks: a UID or tag mentioned there
//! is documentation, as a comment is in a Rust file.
//!
//! A superset would count coverage that no test stands behind, so `trace`'s rule is stricter: a
//! block is compiled when it is not `ignore` (or `ignore-*`) and either names `rust` or names no
//! language at all.
//!
//! A hidden line (`# ` and the code, or a lone `#`; rustdoc compiles but does not render it) is
//! code as well, and is returned without its marker. Fences follow CommonMark (§4.5): at least
//! three backticks or tildes, closed by a run of the same character at least as long, or by the end
//! of the file. Indentation is not limited to the three spaces CommonMark allows outside a list, so
//! that a block nested in a list item is not missed; the price is that a fence-like line inside an
//! indented code block or a block quote opens a block too, which at worst lints text as code.
//!
//! Indented code blocks (CommonMark §4.4, four spaces of indentation), which rustdoc compiles as
//! Rust as well, are not scanned: telling one from the continuation of a list item needs the list
//! structure, and the guide writes its examples as fenced blocks.

/// Every line of `text` that rustdoc compiles as Rust, with its 1-based line number in `text`.
pub(super) fn rust_lines(text: &str) -> Vec<(usize, &str)> {
    lines_of_blocks(text, is_rust)
}

/// The lines of the blocks of `text` that a doc test compiles, numbered as in [`rust_lines`].
pub(crate) fn compiled_lines(text: &str) -> Vec<(usize, &str)> {
    lines_of_blocks(text, is_compiled)
}

/// The code lines of the fenced blocks of `text` whose info string `wanted` accepts.
fn lines_of_blocks(text: &str, wanted: fn(&str) -> bool) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    // The open fence's character, its length, and whether the block is wanted.
    let mut open: Option<(char, usize, bool)> = None;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        match open {
            None => {
                if let Some((fence, len, info)) = fence(trimmed) {
                    open = Some((fence, len, wanted(info)));
                }
            }
            Some((fence_char, fence_len, keep)) => {
                if closes(trimmed, fence_char, fence_len) {
                    open = None;
                } else if keep {
                    out.push((index + 1, code(line)));
                }
            }
        }
    }
    out
}

/// The fence that opens a code block on `line` (indentation removed): its character, its length,
/// and its info string. A backtick fence's info string holds no backtick (CommonMark §4.5).
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let fence_char = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = line.len() - line.trim_start_matches(fence_char).len();
    if len < 3 {
        return None;
    }
    let info = line[len..].trim();
    if fence_char == '`' && info.contains('`') {
        return None;
    }
    Some((fence_char, len, info))
}

/// Whether `line` (indentation removed) closes a block opened by `len` times `fence_char`.
fn closes(line: &str, fence_char: char, len: usize) -> bool {
    let rest = line.trim_start_matches(fence_char);
    line.len() - rest.len() >= len && rest.trim().is_empty()
}

/// Whether a block with this info string is linted as Rust: it is empty, or any of its tokens is
/// `rust` or a rustdoc attribute (a superset of what rustdoc compiles; see the module docs).
fn is_rust(info: &str) -> bool {
    let tokens = tokens(info);
    tokens.is_empty()
        || tokens
            .iter()
            .any(|t| *t == "rust" || is_rustdoc_attribute(t))
}

/// Whether a doc test compiles a block with this info string: it is not ignored, and it names
/// `rust` or nothing but rustdoc attributes.
fn is_compiled(info: &str) -> bool {
    let tokens = tokens(info);
    let ignored = tokens
        .iter()
        .any(|t| *t == "ignore" || t.starts_with("ignore-"));
    !ignored && (tokens.contains(&"rust") || tokens.iter().all(|t| is_rustdoc_attribute(t)))
}

/// The tokens of an info string: split at commas and whitespace, `{`, `}` and a leading `.`
/// dropped.
fn tokens(info: &str) -> Vec<&str> {
    info.split(|c: char| c == ',' || c.is_whitespace())
        .map(|t| t.trim_matches(|c| c == '{' || c == '}'))
        .map(|t| t.strip_prefix('.').unwrap_or(t))
        .filter(|t| !t.is_empty())
        .collect()
}

/// The attributes rustdoc reads from a code block's info string (the rustdoc book, "Attributes" in
/// "Documentation tests"), which leave the block Rust.
fn is_rustdoc_attribute(token: &str) -> bool {
    matches!(
        token,
        "ignore"
            | "should_panic"
            | "no_run"
            | "compile_fail"
            | "test_harness"
            | "standalone_crate"
            | "allow_fail"
    ) || token.starts_with("ignore-")
        || token.starts_with("edition")
        || (token.len() == 5
            && token.starts_with('E')
            && token[1..].bytes().all(|b| b.is_ascii_digit()))
}

/// A code line as rustdoc compiles it: a hidden line without its `# ` marker, `##` unescaped to
/// `#`, any other line as it is.
fn code(line: &str) -> &str {
    let trimmed = line.trim();
    if trimmed.starts_with("##") {
        &trimmed[1..]
    } else if let Some(hidden) = trimmed.strip_prefix("# ") {
        hidden
    } else if trimmed == "#" {
        ""
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::{compiled_lines, is_compiled, is_rust, rust_lines};

    #[test]
    fn returns_the_lines_of_rust_blocks_with_their_line_numbers() {
        let text = "# Title\n\
                    \n\
                    Prose with \"1.2.840.10008.1.2\".\n\
                    ```rust\n\
                    let a = 1;\n\
                    ```\n\
                    more prose\n\
                    ```rust,no_run\n\
                    let b = 2;\n\
                    \n\
                    let c = 3;\n\
                    ```\n";
        assert_eq!(
            rust_lines(text),
            [
                (5, "let a = 1;"),
                (9, "let b = 2;"),
                (10, ""),
                (11, "let c = 3;")
            ]
        );
    }

    #[test]
    fn ignores_blocks_of_other_languages() {
        let text = "```text\n\
                    Tag::new(0x0010, 0x0010)\n\
                    ```\n\
                    ```toml\n\
                    uid = \"1.2.840.10008.1.2\"\n\
                    ```\n\
                    ```sh\n\
                    echo\n\
                    ```\n\
                    ```rust\n\
                    x\n\
                    ```\n";
        assert_eq!(rust_lines(text), [(11, "x")]);
    }

    #[test]
    fn takes_a_superset_of_what_rustdoc_compiles_as_rust() {
        assert_eq!(rust_lines("```\nlet a = 1;\n```\n"), [(2, "let a = 1;")]);
        assert!(is_rust(""));
        assert!(is_rust("rust"));
        assert!(is_rust("ignore"));
        assert!(is_rust("should_panic, edition2024"));
        assert!(is_rust("compile_fail,E0308"));
        assert!(is_rust("ignore-windows"));
        assert!(is_rust("rust,text"), "naming rust wins");
        assert!(is_rust("no_run,text"), "rustdoc compiles it");
        assert!(
            is_rust("text,no_run"),
            "rustdoc does not compile it; linting it does no harm"
        );
        assert!(is_rust("{.rust}"));
        assert!(is_rust("{ .rust .no_run }"));
        assert!(is_rust("{}"));
        assert!(!is_rust("text"));
        assert!(!is_rust("toml"));
        assert!(!is_rust("sh"));
        assert!(!is_rust("{.text}"));
        assert!(!is_rust("console"));
        assert!(!is_rust("rustc"));
    }

    #[test]
    fn a_doc_test_compiles_less_than_the_lints_read() {
        for info in [
            "",
            "rust",
            "no_run",
            "compile_fail,E0308",
            "should_panic, edition2024",
            "rust,text",
            "{ .rust .no_run }",
        ] {
            assert!(is_compiled(info), "{info}");
        }
        for info in [
            "ignore",
            "rust,ignore",
            "ignore-windows",
            "text",
            "text,no_run",
            "no_run,text",
            "sh",
        ] {
            assert!(!is_compiled(info), "{info}");
        }
        let text = "```ignore\na\n```\n```text,no_run\nb\n```\n```no_run\n# c\n```\n";
        assert_eq!(compiled_lines(text), [(8, "c")]);
        assert_eq!(rust_lines(text), [(2, "a"), (5, "b"), (8, "c")]);
    }

    #[test]
    fn returns_hidden_lines_without_their_marker() {
        let text = "```rust\n\
                    # use dcmkit::core::Tag;\n\
                    #\n\
                    \x20   # let x = 1;\n\
                    ## not hidden\n\
                    #[derive(Debug)]\n\
                    ```\n";
        assert_eq!(
            rust_lines(text),
            [
                (2, "use dcmkit::core::Tag;"),
                (3, ""),
                (4, "let x = 1;"),
                (5, "# not hidden"),
                (6, "#[derive(Debug)]"),
            ]
        );
    }

    #[test]
    fn follows_commonmark_fences() {
        // A longer fence holds a shorter one, and closes only on a run at least as long.
        let text = "````rust\n\
                    ```\n\
                    a\n\
                    ````\n\
                    b\n";
        assert_eq!(rust_lines(text), [(2, "```"), (3, "a")]);
        // Tildes close only on tildes; an indented fence (in a list item) counts.
        let text = "- item\n\
                    \x20 ~~~rust\n\
                    \x20 ```\n\
                    \x20 c\n\
                    \x20 ~~~\n";
        assert_eq!(rust_lines(text), [(3, "  ```"), (4, "  c")]);
        // Two backticks open nothing; a backtick in a backtick fence's info string makes it no
        // fence; a closing fence takes no info string.
        assert_eq!(rust_lines("``rust\nd\n``\n"), [(usize::MAX, ""); 0]);
        assert_eq!(rust_lines("``` a`b\ne\n```\n"), [(usize::MAX, ""); 0]);
        assert_eq!(
            rust_lines("```rust\nf\n```rust\ng\n```\n"),
            [(2, "f"), (3, "```rust"), (4, "g")]
        );
    }

    #[test]
    fn an_unclosed_block_runs_to_the_end_of_the_file() {
        assert_eq!(
            rust_lines("```rust\nlet a = 1;\nlet b = 2;"),
            [(2, "let a = 1;"), (3, "let b = 2;")]
        );
    }
}
