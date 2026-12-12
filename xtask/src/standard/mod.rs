//! `cargo xtask standard <command>`: the vendored standard under `standard/<edition>/`
//! (ADR 0004), and what `codegen` shares with it: the check that a vendored file is the part and
//! edition its place says it is.
//!
//! Commands:
//! - `fetch <edition>` — vendor one edition (`fetch.rs`).
//! - `diff <old-dir> <new-dir>` — summarize what changed between two vendored editions, in the
//!   tables `codegen` reads (`diff.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use roxmltree::Document;

pub(crate) mod diff;
mod fetch;

const USAGE: &str = "usage: cargo xtask standard fetch <edition>  (e.g. 2026c)\n       \
                     cargo xtask standard diff <old-dir> <new-dir>  (e.g. standard/2026c)";

/// Runs `cargo xtask standard` with the arguments after `standard`.
pub(crate) fn run(root: &Path, args: &[String]) -> ExitCode {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["fetch", edition] => fetch::run(root, edition),
        ["diff", old, new] => diff::run(old, new),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// Whether `text` has the form of an edition's name: four digits and a lowercase letter.
fn is_edition(text: &str) -> bool {
    matches!(text.as_bytes(), [a, b, c, d, letter]
        if [a, b, c, d].iter().all(|b| b.is_ascii_digit()) && letter.is_ascii_lowercase())
}

/// The file name of a part of the standard, e.g. `part06.xml`.
pub(crate) fn part_file(part: u8) -> String {
    format!("part{part:02}.xml")
}

/// The part number of a file named `partNN.xml`.
pub(crate) fn part_number(file_name: &str) -> Option<u8> {
    let digits = file_name.strip_prefix("part")?.strip_suffix(".xml")?;
    if digits.len() != 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Checks that the DocBook document `xml` is part `part` of edition `edition`: the subtitle of its
/// `book` must begin `DICOM PS3.<part> <edition>`, each a whole word.
///
/// Only the document up to its first `</subtitle>` is parsed, so that the check costs `codegen`
/// next to nothing on parts it parses anyway.
pub(crate) fn check_subtitle(xml: &str, part: u8, edition: &str) -> Result<(), String> {
    let subtitle = subtitle(xml)?;
    let number = format!("PS3.{part}");
    let expected = ["DICOM", number.as_str(), edition];
    if subtitle.split_whitespace().take(3).eq(expected) {
        Ok(())
    } else {
        Err(format!(
            "expected PS3.{part} of edition {edition}, but the document subtitle is {subtitle:?}"
        ))
    }
}

fn subtitle(xml: &str) -> Result<String, String> {
    const END: &str = "</subtitle>";
    let (before, _) = xml
        .split_once(END)
        .ok_or_else(|| "document has no <subtitle>".to_owned())?;
    let head = format!("{before}{END}</book>");
    let doc =
        Document::parse(&head).map_err(|e| format!("not a DocBook book with a subtitle: {e}"))?;
    let subtitle = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("subtitle"))
        .ok_or_else(|| "the book has no <subtitle>".to_owned())?;
    Ok(subtitle
        .descendants()
        .filter(|n| n.is_text())
        .filter_map(|n| n.text())
        .collect())
}

/// Checks the subtitle of every vendored part (`partNN.xml`) in `edition_dir`.
pub(crate) fn check_subtitles(edition_dir: &Path, edition: &str) -> Result<(), String> {
    let mut parts: Vec<(u8, PathBuf)> = fs::read_dir(edition_dir)
        .map_err(|e| format!("{}: {e}", edition_dir.display()))?
        .flatten()
        .filter_map(|entry| Some((part_number(entry.file_name().to_str()?)?, entry.path())))
        .collect();
    parts.sort();
    for (part, path) in parts {
        let xml = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        check_subtitle(&xml, part, edition).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check_subtitle, check_subtitles, is_edition, part_number};

    fn book(subtitle: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\n<book xmlns=\"http://docbook.org/ns/docbook\">\n\
             <title>PS3.6</title>\n<subtitle>{subtitle}</subtitle>\n<info/>\n</book>\n"
        )
    }

    #[test]
    fn editions_are_four_digits_and_a_letter() {
        assert!(is_edition("2026c"));
        for bad in [
            "", "2026", "2026C", "26c", "2026cc", "2026c/..", "../26c", "202éc",
        ] {
            assert!(!is_edition(bad), "{bad}");
        }
    }

    #[test]
    fn part_files_are_named_part_and_two_digits() {
        assert_eq!(part_number("part06.xml"), Some(6));
        assert_eq!(part_number("part18.xml"), Some(18));
        for other in ["SHA256SUMS", "part6.xml", "part006.xml", "part+6.xml"] {
            assert_eq!(part_number(other), None, "{other}");
        }
    }

    #[test]
    fn accepts_the_part_and_edition_as_whole_words() {
        let xml = book("DICOM PS3.6 2026c - Data Dictionary");
        assert_eq!(check_subtitle(&xml, 6, "2026c"), Ok(()));
        for (part, edition) in [(3, "2026c"), (6, "2026b"), (6, "026c"), (6, "2026")] {
            assert!(
                check_subtitle(&xml, part, edition).is_err(),
                "{part} {edition}"
            );
        }
        for wrong in [
            "DICOM PS3.16 2026c - Content Mapping Resource",
            "DICOM PS3.6 2026c2 - Data Dictionary",
            "DICOM PS3.6 2026e - Data Dictionary (after 2026c)",
            "",
        ] {
            assert!(check_subtitle(&book(wrong), 6, "2026c").is_err(), "{wrong}");
        }
    }

    #[test]
    fn rejects_what_is_not_a_book_with_a_subtitle() {
        let html = "<html><body><h2>404 - File or directory not found.</h2></body></html>";
        assert!(check_subtitle(html, 6, "2026c").is_err());
        let not_a_book = "<article><subtitle>DICOM PS3.6 2026c</subtitle></article>";
        assert!(check_subtitle(not_a_book, 6, "2026c").is_err());
        let nested = "<book><chapter><subtitle>DICOM PS3.6 2026c</subtitle></chapter></book>";
        assert!(check_subtitle(nested, 6, "2026c").is_err());
        assert!(check_subtitle("", 6, "2026c").is_err());
    }

    #[test]
    fn checks_every_part_of_an_edition_directory() {
        let dir = std::env::temp_dir().join(format!("xtask-subtitles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).expect(name);
        write("part05.xml", &book("DICOM PS3.5 2026c - Data Structures"));
        write("part18.xml", &book("DICOM PS3.18 2026c - Web Services"));
        write("SHA256SUMS", "not a part");
        assert_eq!(check_subtitles(&dir, "2026c"), Ok(()));

        write("part18.xml", &book("DICOM PS3.18 2026b - Web Services"));
        let error = check_subtitles(&dir, "2026c").expect_err("an older part");
        assert!(error.contains("part18.xml"), "{error}");
        std::fs::remove_dir_all(&dir).expect("removable");
    }
}
