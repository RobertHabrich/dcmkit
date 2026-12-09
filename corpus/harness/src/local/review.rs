//! `review --select GLOB --note TEXT [--class good|bad] [--force]`: finishes the review of the
//! drafts a glob selects, once reviewed together (#392). On every entry not yet reviewed whose
//! id or path the glob matches, it writes the note, and the class where given, and removes
//! `reviewed = false`; nothing else of the entry, and no reviewed entry, is touched.
//!
//! The manifest is edited as text, value by value at the places the TOML parser reports, so that
//! its layout and comments stay as they are, but for a comment on the `reviewed = false` line,
//! which goes with the line; the result is parsed again and compared with the manifest before
//! it, entry by entry, and only then replaces it in one step, as a scan does. An entry whose
//! `reviewed = false` shares its line with other keys (an inline table) is left to a person.
//! Each entry is located by the parser itself, so the text and the parsed manifest always agree
//! on which entry is which.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;
use std::process::ExitCode;

use serde::Deserialize;

use super::{MANIFEST, quoted, replace_manifest};
use crate::Cli;
use crate::manifest::{Class, Entry, Manifest};

/// How many entries a refusal, or the end of a review, names.
const NAMED: usize = 10;

/// `review` on a local collection.
pub fn review(dir: &Path, cli: &Cli) -> ExitCode {
    let (Some(select), Some(note)) = (cli.select.as_deref(), cli.note.as_deref()) else {
        eprintln!("review needs --select GLOB and --note TEXT");
        return ExitCode::FAILURE;
    };
    let asked = Asked {
        select,
        note,
        class: cli.class,
        force: cli.flag("--force"),
    };
    match review_dir(dir, &asked) {
        Ok(reviewed) => {
            println!(
                "review: {} entr{} finished in {MANIFEST}: note written{}, reviewed = false \
                 removed{}",
                reviewed.finished.len(),
                if reviewed.finished.len() == 1 {
                    "y"
                } else {
                    "ies"
                },
                match asked.class {
                    Some(Class::Good) => ", class good",
                    Some(Class::Bad) => ", class bad",
                    None => "",
                },
                if reviewed.reviewed_matched == 0 {
                    String::new()
                } else {
                    format!(
                        "; {} reviewed entr{} the glob matches left as they are",
                        reviewed.reviewed_matched,
                        if reviewed.reviewed_matched == 1 {
                            "y"
                        } else {
                            "ies"
                        }
                    )
                }
            );
            for id in reviewed.finished.iter().take(NAMED) {
                println!("  {id}");
            }
            if reviewed.finished.len() > NAMED {
                println!("  ... {} more", reviewed.finished.len() - NAMED);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("review: {e}\nnothing written");
            ExitCode::FAILURE
        }
    }
}

/// What `review` is asked to do.
pub(super) struct Asked<'a> {
    pub(super) select: &'a str,
    pub(super) note: &'a str,
    pub(super) class: Option<Class>,
    /// Replace a note an entry has already.
    pub(super) force: bool,
}

/// What a review did.
#[derive(Debug)]
pub(super) struct Reviewed {
    /// The ids of the entries finished, in the manifest's order.
    pub(super) finished: Vec<String>,
    /// How many reviewed entries the glob matches too, untouched.
    pub(super) reviewed_matched: usize,
}

/// Where in the manifest's text the keys a review writes have their values.
#[derive(Deserialize)]
struct Spans {
    #[serde(rename = "file", default)]
    files: Vec<EntrySpans>,
}

#[derive(Deserialize)]
struct EntrySpans {
    id: String,
    class: toml::Spanned<String>,
    note: Option<toml::Spanned<String>>,
    reviewed: Option<toml::Spanned<bool>>,
}

pub(super) fn review_dir(dir: &Path, asked: &Asked<'_>) -> Result<Reviewed, String> {
    if asked.note.trim().is_empty() {
        return Err("--note is empty: say what the review found".to_owned());
    }
    let glob = Glob::new(asked.select)?;
    let path = dir.join(MANIFEST);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let manifest = Manifest::parse(&text, true).map_err(|e| format!("{}: {e}", path.display()))?;
    let matched: Vec<usize> = manifest
        .files
        .iter()
        .enumerate()
        .filter(|(_, entry)| glob.matches(&entry.id) || glob.matches(&entry.path))
        .map(|(index, _)| index)
        .collect();
    let (selected, reviewed): (Vec<usize>, Vec<usize>) = matched
        .into_iter()
        .partition(|&index| !manifest.files[index].reviewed);
    if selected.is_empty() {
        return Err(format!(
            "--select {} matches no entry not yet reviewed (reviewed = false){}",
            asked.select,
            if reviewed.is_empty() {
                String::new()
            } else {
                format!(
                    "; it matches {} reviewed one(s), which a review never touches",
                    reviewed.len()
                )
            }
        ));
    }
    let noted: Vec<&str> = selected
        .iter()
        .map(|&index| &manifest.files[index])
        .filter(|entry| entry.note.is_some())
        .map(|entry| entry.id.as_str())
        .collect();
    if !noted.is_empty() && !asked.force {
        let mut message = format!(
            "{} selected entr{} a note already; --force replaces it:",
            noted.len(),
            if noted.len() == 1 {
                "y has"
            } else {
                "ies have"
            }
        );
        for id in noted.iter().take(NAMED) {
            message.push_str(&format!("\n  {id}"));
        }
        if noted.len() > NAMED {
            message.push_str(&format!("\n  ... {} more", noted.len() - NAMED));
        }
        return Err(message);
    }

    let spans: Spans = toml::from_str(&text).map_err(|e| e.to_string())?;
    // The same parse of the same text as the manifest's, so this holds of every manifest that
    // parses; it guards the indices below, not a known layout.
    if spans.files.len() != manifest.files.len()
        || spans
            .files
            .iter()
            .zip(&manifest.files)
            .any(|(spans, entry)| spans.id != entry.id)
    {
        return Err("the manifest's entries could not be located in its text".to_owned());
    }
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for &index in &selected {
        edits.extend(entry_edits(&text, &spans.files[index], asked)?);
    }
    let edited = apply(&text, edits)?;
    let after = Manifest::parse(&edited, true)
        .map_err(|e| format!("the review would make an invalid manifest: {e}"))?;
    verify(&manifest, &after, &selected, asked)?;
    replace_manifest(dir, &edited)?;
    Ok(Reviewed {
        finished: selected
            .iter()
            .map(|&index| manifest.files[index].id.clone())
            .collect(),
        reviewed_matched: reviewed.len(),
    })
}

/// `text` with each range of `edits` replaced, in one pass from the start. The ranges must not
/// overlap.
fn apply(text: &str, mut edits: Vec<(Range<usize>, String)>) -> Result<String, String> {
    edits.sort_by_key(|(range, _)| range.start);
    let mut edited = String::with_capacity(text.len());
    let mut done = 0;
    for (range, replacement) in edits {
        let kept = text
            .get(done..range.start)
            .ok_or("the edits of the review overlap")?;
        edited.push_str(kept);
        edited.push_str(&replacement);
        done = range.end;
    }
    edited.push_str(text.get(done..).unwrap_or_default());
    Ok(edited)
}

/// The edits that finish one draft: its `reviewed = false` line removed, or replaced by the note
/// where the entry has none; its note replaced where it has one; its class replaced where asked.
fn entry_edits(
    text: &str,
    spans: &EntrySpans,
    asked: &Asked<'_>,
) -> Result<Vec<(Range<usize>, String)>, String> {
    let by_hand = || {
        format!(
            "{}: its `reviewed = false` is not a line of its own; finish it by hand",
            spans.id
        )
    };
    let reviewed = spans.reviewed.as_ref().ok_or_else(by_hand)?;
    let value = reviewed.span();
    let start = text[..value.start].rfind('\n').map_or(0, |at| at + 1);
    let end = text[value.end..]
        .find('\n')
        .map_or(text.len(), |at| value.end + at + 1);
    let line = &text[start..end];
    let code = line.split('#').next().unwrap_or_default();
    if code.split_whitespace().collect::<String>() != "reviewed=false" {
        return Err(by_hand());
    }
    let note = quoted(asked.note);
    let mut edits = Vec::new();
    match &spans.note {
        Some(existing) => {
            edits.push((existing.span(), note));
            edits.push((start..end, String::new()));
        }
        None => {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            let newline = if line.ends_with("\r\n") {
                "\r\n"
            } else if line.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            edits.push((start..end, format!("{indent}note = {note}{newline}")));
        }
    }
    if let Some(class) = asked.class {
        let class = match class {
            Class::Good => "\"good\"",
            Class::Bad => "\"bad\"",
        };
        edits.push((spans.class.span(), class.to_owned()));
    }
    Ok(edits)
}

/// Fails unless `after` is `before` with the review done: the selected entries finished, with
/// the note and class asked for and nothing else changed, every other entry as it was.
fn verify(
    before: &Manifest,
    after: &Manifest,
    selected: &[usize],
    asked: &Asked<'_>,
) -> Result<(), String> {
    let kept = |entry: &Entry| {
        format!(
            "{:?}",
            (
                &entry.id,
                &entry.source,
                &entry.path,
                &entry.sha256,
                entry.read,
                &entry.transfer_syntax,
                &entry.features,
                &entry.expect,
            )
        )
    };
    let fault = |id: &str| Err(format!("{id}: the edit changes more than a review does"));
    if before.files.len() != after.files.len() || before.schema != after.schema {
        return fault("the manifest");
    }
    let selected: BTreeSet<usize> = selected.iter().copied().collect();
    for (index, (old, new)) in before.files.iter().zip(&after.files).enumerate() {
        if selected.contains(&index) {
            let finished = new.reviewed
                && new.note.as_deref() == Some(asked.note)
                && new.class == asked.class.unwrap_or(old.class)
                && kept(old) == kept(new);
            if !finished {
                return fault(&old.id);
            }
        } else if format!("{old:?}") != format!("{new:?}") {
            return fault(&old.id);
        }
    }
    Ok(())
}

/// A glob over `/`-separated paths: `*` matches any characters but `/`, `?` one character but
/// `/`; a `**` that is a whole segment matches any characters, `/` included, at the end, and
/// `**/` any number of whole folders, none included; any other `**` is a `*`, as in gitignore.
/// Everything else stands for itself; `\` is read as `/`. It matches the whole text.
#[derive(Debug)]
pub(super) struct Glob(Vec<Token>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Char(char),
    /// `?`.
    One,
    /// `*`.
    Star,
    /// `**` as the last segment.
    Any,
    /// `**/` as a segment.
    Folders,
}

impl Glob {
    /// The glob `pattern`.
    pub(super) fn new(pattern: &str) -> Result<Self, String> {
        if pattern.is_empty() {
            return Err("--select is empty".to_owned());
        }
        let chars: Vec<char> = pattern.replace('\\', "/").chars().collect();
        let mut tokens = Vec::new();
        let mut at = 0;
        while let Some(&c) = chars.get(at) {
            // A `**` is one only as a whole segment, as in gitignore: else it is a `*`.
            let segment = at == 0 || chars.get(at - 1) == Some(&'/');
            at += 1;
            tokens.push(match c {
                '?' => Token::One,
                '*' if chars.get(at) == Some(&'*') => {
                    at += 1;
                    match chars.get(at) {
                        Some('/') if segment => {
                            at += 1;
                            Token::Folders
                        }
                        None if segment => Token::Any,
                        _ => Token::Star,
                    }
                }
                '*' => Token::Star,
                c => Token::Char(c),
            });
        }
        Ok(Glob(tokens))
    }

    /// Whether the glob matches the whole of `text`, read with `/` for `\`.
    pub(super) fn matches(&self, text: &str) -> bool {
        let text: Vec<char> = text.replace('\\', "/").chars().collect();
        // Whether the tokens from `t` on match the text from `s` on, each pair worked out once.
        let width = text.len() + 1;
        let mut memo: Vec<Option<bool>> = vec![None; (self.0.len() + 1) * width];
        self.matches_from(0, 0, &text, &mut memo, width)
    }

    fn matches_from(
        &self,
        t: usize,
        s: usize,
        text: &[char],
        memo: &mut [Option<bool>],
        width: usize,
    ) -> bool {
        let slot = t * width + s;
        if let Some(known) = memo.get(slot).copied().flatten() {
            return known;
        }
        let rest = text.get(s..).unwrap_or_default();
        let result = match self.0.get(t) {
            None => rest.is_empty(),
            Some(Token::Char(c)) => {
                rest.first() == Some(c) && self.matches_from(t + 1, s + 1, text, memo, width)
            }
            Some(Token::One) => {
                rest.first().is_some_and(|c| *c != '/')
                    && self.matches_from(t + 1, s + 1, text, memo, width)
            }
            Some(Token::Star) => {
                let run = rest.iter().take_while(|c| **c != '/').count();
                (0..=run).any(|skip| self.matches_from(t + 1, s + skip, text, memo, width))
            }
            Some(Token::Any) => {
                (0..=rest.len()).any(|skip| self.matches_from(t + 1, s + skip, text, memo, width))
            }
            Some(Token::Folders) => {
                self.matches_from(t + 1, s, text, memo, width)
                    || rest.iter().enumerate().any(|(at, c)| {
                        *c == '/' && self.matches_from(t + 1, s + at + 1, text, memo, width)
                    })
            }
        };
        if let Some(entry) = memo.get_mut(slot) {
            *entry = Some(result);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::Glob;

    fn glob(pattern: &str) -> Glob {
        Glob::new(pattern).expect("a glob")
    }

    #[test]
    fn a_glob_matches_by_path_segments() {
        let star = glob("a/*.dcm");
        assert!(star.matches("a/x.dcm") && star.matches("a/.dcm"));
        assert!(
            !star.matches("a/b/x.dcm") && !star.matches("b/x.dcm") && !star.matches("a/x.dcmx")
        );
        let any = glob("a/**");
        assert!(any.matches("a/x") && any.matches("a/b/c/x") && any.matches("a/"));
        assert!(!any.matches("b/a/x"));
        let folders = glob("a/**/x.dcm");
        for text in ["a/x.dcm", "a/b/x.dcm", "a/b/c/x.dcm"] {
            assert!(folders.matches(text), "{text}");
        }
        assert!(!folders.matches("a/bx.dcm") && !folders.matches("ab/x.dcm"));
        let one = glob("f?.dcm");
        assert!(one.matches("f1.dcm") && !one.matches("f12.dcm") && !one.matches("f/.dcm"));
        assert!(glob("**").matches("anything/at/all") && glob("**").matches(""));
        assert!(glob("*").matches("top") && !glob("*").matches("sub/file"));
        // Literal otherwise, the whole text, `\` as `/`.
        assert!(glob("sub/b.noextension").matches("sub/b.noextension"));
        assert!(!glob("sub/b").matches("sub/b.noextension"));
        assert!(glob("sub\\*").matches("sub/b") && glob("sub/*").matches("sub\\b"));
        assert!(glob("[x]").matches("[x]"));
        assert!(Glob::new("").is_err());
        // Many stars stay quick: every pair of positions is worked out once.
        let long = format!("{}b", "*".repeat(40));
        assert!(!glob(&long).matches(&"a".repeat(200)));
        assert!(glob("**/*/**/*.dcm").matches("a/b/c/d/e.dcm"));
        // A `**` that is no whole segment is a `*`, as in gitignore.
        let inner = glob("a**/x");
        assert!(inner.matches("ab/x") && inner.matches("a/x"));
        assert!(!inner.matches("ab/c/x") && !inner.matches("a/b/x"));
        let trailing = glob("a/b**");
        assert!(trailing.matches("a/bc") && !trailing.matches("a/b/c"));
        let leading = glob("**x/y");
        assert!(leading.matches("ax/y") && !leading.matches("a/x/y"));
    }
}
