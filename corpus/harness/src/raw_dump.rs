//! `dcmkit dump --raw` on the corpus files (#195): the binary itself, run on every file that
//! parses, must print the listing with text as stored, `Listing::undecoded()`, byte for byte.
//!
//! The library's listing is checked against DCMTK's `dcmdump` elsewhere (`parity`); this checks
//! that the command prints it, whatever the file's Specific Character Set: bytes that are no
//! UTF-8, as Latin-1 text has, become U+FFFD, and ISO 2022 escape sequences pass through as they
//! are stored (PS3.5 §6.1.2.5). A run over the whole corpus fails unless it ran on a file in
//! `ISO_IR 100` with text beyond ASCII, and on one in ISO 2022 code extensions with an escape
//! sequence in its text, so that the check cannot pass on ASCII alone.
//!
//! The binary is `$DCMKIT`, else `dcmkit` beside the harness's own executable, where
//! `cargo xtask corpus` builds it, in the harness's profile, before running the harness.

use std::path::{Path, PathBuf};
use std::process::Command;

use dcmkit::object::listing::Listing;
use dcmkit::object::{DicomFile, SpecificCharacterSet};

/// Where the `dcmkit` binary is: `$DCMKIT`, else beside the harness's own executable.
pub fn program() -> PathBuf {
    std::env::var_os("DCMKIT").map_or_else(
        || {
            let name = format!("dcmkit{}", std::env::consts::EXE_SUFFIX);
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join(&name)))
                .unwrap_or_else(|| PathBuf::from(name))
        },
        PathBuf::from,
    )
}

/// What one file's check came to.
pub struct Finding {
    /// The file's Specific Character Set, as far as this check tells them apart.
    pub kind: Kind,
    /// Whether the output holds text that shows that kind at work: for Latin-1, U+FFFD for a
    /// byte beyond ASCII; for ISO 2022, an escape sequence.
    pub telling: bool,
    /// What went wrong, if anything.
    pub problem: Option<String>,
}

/// The kinds of Specific Character Set the check must have run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `ISO_IR 100` (PS3.3 Table C.12-2).
    Latin1,
    /// ISO 2022 code extensions (PS3.3 Tables C.12-3, C.12-4).
    Iso2022,
    /// Any other, or none.
    Other,
}

impl Kind {
    fn of(file: &DicomFile<'_>) -> Self {
        match file.dataset.character_set() {
            SpecificCharacterSet::IsoIr100 => Kind::Latin1,
            SpecificCharacterSet::CodeExtensions(_) => Kind::Iso2022,
            _ => Kind::Other,
        }
    }
}

/// Runs `dcmkit dump --raw` on the file at `path`, which reads as `file`, and compares its
/// output with `file`'s undecoded listing.
pub fn check(program: &Path, path: &Path, file: &DicomFile<'_>) -> Finding {
    let expected = Listing::file(file).undecoded().to_string();
    let kind = Kind::of(file);
    let telling = match kind {
        Kind::Latin1 => expected.contains(char::REPLACEMENT_CHARACTER),
        Kind::Iso2022 => expected.contains('\u{1B}'),
        Kind::Other => false,
    };
    let problem = match Command::new(program)
        .args(["dump", "--raw"])
        .arg(path)
        .output()
    {
        Err(e) => Some(format!(
            "cannot run {}: {e} (`cargo xtask corpus` builds it; else set DCMKIT)",
            program.display()
        )),
        Ok(output) if !output.status.success() => Some(format!(
            "{} failed ({}): {}",
            program.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Ok(output) => difference(&output.stdout, expected.as_bytes()),
    };
    Finding {
        kind,
        telling,
        problem,
    }
}

/// The first line where `printed` departs from `expected`, or `None` where they are the same
/// bytes.
fn difference(printed: &[u8], expected: &[u8]) -> Option<String> {
    if printed == expected {
        return None;
    }
    let mut printed_lines = printed.split(|&b| b == b'\n');
    let mut expected_lines = expected.split(|&b| b == b'\n');
    for line in 1.. {
        match (printed_lines.next(), expected_lines.next()) {
            (Some(ours), Some(theirs)) if ours == theirs => {}
            (ours, theirs) => {
                let show = |side: Option<&[u8]>| {
                    side.map_or_else(
                        || "(nothing)".to_owned(),
                        |bytes| format!("{:?}", String::from_utf8_lossy(bytes)),
                    )
                };
                return Some(format!(
                    "line {line}:\n      printed:  {}\n      expected: {}",
                    show(ours),
                    show(theirs)
                ));
            }
        }
    }
    None
}

/// What the checks came to, over all files.
#[derive(Default)]
pub struct Tally {
    files: usize,
    differ: usize,
    /// The Latin-1 files checked, and whether each had text beyond ASCII.
    latin1: Vec<(String, bool)>,
    /// The ISO 2022 files checked, and whether each had an escape sequence in its text.
    iso_2022: Vec<(String, bool)>,
}

impl Tally {
    /// Counts `finding`, for the file `id`.
    pub fn count(&mut self, id: &str, finding: &Finding) {
        self.files += 1;
        self.differ += usize::from(finding.problem.is_some());
        let entry = (id.to_owned(), finding.telling);
        match finding.kind {
            Kind::Latin1 => self.latin1.push(entry),
            Kind::Iso2022 => self.iso_2022.push(entry),
            Kind::Other => {}
        }
    }

    /// Prints the summary.
    pub fn print(&self) {
        println!(
            "dcmkit dump --raw against the undecoded listing: {} file(s), {} match, {} differ",
            self.files,
            self.files - self.differ,
            self.differ
        );
        for (name, files, telling) in [
            ("ISO_IR 100", &self.latin1, "text beyond ASCII"),
            ("ISO 2022", &self.iso_2022, "escape sequences"),
        ] {
            let with: Vec<&str> = files
                .iter()
                .filter(|(_, t)| *t)
                .map(|(id, _)| id.as_str())
                .collect();
            let list = if with.is_empty() {
                String::new()
            } else {
                format!(": {}", with.join(", "))
            };
            println!(
                "  {} in {name}, {} with {telling}{list}",
                files.len(),
                with.len()
            );
        }
    }

    /// The failures for a run over the whole corpus that ran on no file of a kind it must cover.
    pub fn vacuous(&self) -> Vec<String> {
        [
            ("ISO_IR 100 with text beyond ASCII", &self.latin1),
            (
                "ISO 2022 with an escape sequence in its text",
                &self.iso_2022,
            ),
        ]
        .into_iter()
        .filter(|(_, files)| !files.iter().any(|(_, telling)| *telling))
        .map(|(what, _)| format!("ran on no file in {what}"))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Finding, Kind, Tally, difference};

    #[test]
    fn the_first_differing_line_is_reported() {
        assert_eq!(difference(b"a\nb\n", b"a\nb\n"), None);
        let diff = difference(b"a\nb\xFF\n", b"a\nc\n").unwrap();
        assert!(diff.starts_with("line 2:"), "{diff}");
        assert!(diff.contains("\"b\u{FFFD}\""), "{diff}");
        assert!(diff.contains("\"c\""), "{diff}");
        let diff = difference(b"a\n", b"a\nb\n").unwrap();
        assert!(diff.starts_with("line 2:"), "{diff}");
        let diff = difference(b"a\nb", b"a").unwrap();
        assert!(diff.contains("(nothing)"), "{diff}");
    }

    #[test]
    fn a_run_without_telling_latin1_and_iso_2022_files_is_vacuous() {
        let finding = |kind, telling| Finding {
            kind,
            telling,
            problem: None,
        };
        let mut tally = Tally::default();
        tally.count("ascii", &finding(Kind::Other, false));
        tally.count("latin1 ascii only", &finding(Kind::Latin1, false));
        tally.count("iso 2022", &finding(Kind::Iso2022, true));
        let vacuous = tally.vacuous();
        assert_eq!(vacuous.len(), 1, "{vacuous:?}");
        assert!(vacuous[0].contains("ISO_IR 100"), "{vacuous:?}");
        tally.count("latin1", &finding(Kind::Latin1, true));
        assert_eq!(tally.vacuous(), Vec::<String>::new());
        assert_eq!((tally.files, tally.differ), (4, 0));
    }
}
