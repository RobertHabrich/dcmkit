//! The parse checks: every file reads as its manifest says, declares the transfer syntax it is
//! listed under, and — under an encapsulated transfer syntax — yields its Pixel Data as fragments.

use dcmkit::dictionary::tags;
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DicomFile, Origin, Value};
use dcmkit::parser::{ParseError, ReadOptions};

use crate::manifest::{Class, Entry, ParseExpect, ReadMode};

/// What reading a file actually did.
pub enum Outcome<'a> {
    /// Boxed: a file is much larger than the error.
    Parsed(Box<DicomFile<'a>>),
    /// The error's variant path, and its message.
    Failed(String, String),
}

impl Outcome<'_> {
    /// As the manifest would spell it.
    pub fn describe(&self) -> String {
        match self {
            Outcome::Parsed(_) => "ok".to_owned(),
            Outcome::Failed(name, _) => format!("error {name}"),
        }
    }
}

/// Reads `bytes` as the entry's `read` says.
pub fn read(bytes: &[u8], mode: ReadMode) -> Outcome<'_> {
    let options = ReadOptions::new().with_allow_raw(mode == ReadMode::Raw);
    match dcmkit::parser::read_file_with(bytes, options) {
        Ok(file) => Outcome::Parsed(Box::new(file)),
        Err(error) => Outcome::Failed(error_name(&error), error.to_string()),
    }
}

/// The variant path of a parse error, e.g. `Token.UnexpectedItem` or `Decode.UnexpectedEof`:
/// stable across offsets and messages, specific enough to tell failures apart.
pub fn error_name(error: &ParseError) -> String {
    variant_path(&format!("{error:?}"))
}

/// Reads the chain of variant names off a `Debug` rendering: `Token(UnexpectedItem { offset: 1 })`
/// gives `Token.UnexpectedItem`, and `Token(Decode { offset: 3, source: UnexpectedEof })` gives
/// `Token.Decode.UnexpectedEof`. Descends through tuple variants and through a struct variant's
/// `source` field, the error it wraps; stops at `Some`/`None`, which carry data rather than name
/// a variant.
fn variant_path(debug: &str) -> String {
    let mut names = Vec::new();
    let mut rest = debug;
    loop {
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let name = &rest[..end];
        if name.is_empty() || name == "Some" || name == "None" {
            break;
        }
        names.push(name);
        let after = &rest[end..];
        let wrapped = after.strip_prefix('(').or_else(|| {
            let body = after.strip_prefix(" {")?;
            body.find("source: ")
                .map(|at| &body[at + "source: ".len()..])
        });
        match wrapped {
            Some(inner) => rest = inner,
            None => break,
        }
    }
    names.join(".")
}

/// Checks one file, whose content is `bytes`, against its entry. Returns the problems, empty when
/// it behaves as listed.
pub fn check(entry: &Entry, bytes: &[u8], outcome: &Outcome<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    if entry.read == ReadMode::Raw && dcmkit::parser::read_file(bytes).is_ok() {
        problems.push("listed as read = \"raw\", but strict read_file accepts it".to_owned());
    }
    match (&entry.expect.parse, outcome) {
        (ParseExpect::Ok(_), Outcome::Parsed(file)) => {
            problems.extend(check_transfer_syntax(entry, file));
            if entry.read == ReadMode::Raw && !matches!(file.origin, Origin::Raw { .. }) {
                problems.push("listed as read = \"raw\", but read as a Part-10 file".to_owned());
            }
            if entry.class == Class::Good {
                problems.extend(check_fragments(file));
            }
        }
        (ParseExpect::Error { error, .. }, Outcome::Failed(actual, _)) if error == actual => {}
        (expected, actual) => problems.push(format!(
            "parse: expected {}, got {}",
            match expected {
                ParseExpect::Ok(_) => "ok".to_owned(),
                ParseExpect::Error { error, .. } => format!("error {error}"),
            },
            actual.describe()
        )),
    }
    problems
}

/// The keyword of the transfer syntax the file declares, if the registry knows it; for a private
/// one the library supports, which the registry does not list (PS3.5 §10), its UID.
pub fn transfer_syntax_keyword(file: &DicomFile<'_>) -> Option<&'static str> {
    let uid = file.meta.transfer_syntax_uid()?;
    dcmkit::dictionary::uid(uid)
        .map(|entry| entry.keyword)
        .or_else(|| {
            TransferSyntax::from_uid(uid)
                .filter(|syntax| syntax.is_private())
                .map(TransferSyntax::uid)
        })
}

fn check_transfer_syntax(entry: &Entry, file: &DicomFile<'_>) -> Option<String> {
    let declared = entry.transfer_syntax.as_deref()?;
    let actual = transfer_syntax_keyword(file);
    (actual != Some(declared)).then(|| {
        format!(
            "transfer syntax: listed as {declared}, file declares {}",
            actual.unwrap_or("an unregistered UID")
        )
    })
}

/// Under an encapsulated transfer syntax, top-level Pixel Data of a conformant file must come
/// back as its offset table and fragments (PS3.5 Annex A.4), never as one opaque value.
fn check_fragments(file: &DicomFile<'_>) -> Option<String> {
    let encapsulated = file.meta.transfer_syntax()?.is_encapsulated();
    let pixel_data = file.dataset.get(tags::PIXEL_DATA)?;
    match (&pixel_data.value, encapsulated) {
        (Value::Encapsulated(data), true) if data.fragments.is_empty() => {
            Some("encapsulated Pixel Data has no fragments".to_owned())
        }
        (Value::Encapsulated(_), true) | (_, false) => None,
        (_, true) => Some(
            "Pixel Data under an encapsulated transfer syntax did not read as fragments".to_owned(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::variant_path;

    #[test]
    fn names_errors_by_variant_path() {
        assert_eq!(variant_path("MissingMagic"), "MissingMagic");
        assert_eq!(
            variant_path("Token(UnexpectedItem { offset: 10 })"),
            "Token.UnexpectedItem"
        );
        assert_eq!(
            variant_path("Decode(UnexpectedEof)"),
            "Decode.UnexpectedEof"
        );
        assert_eq!(
            variant_path("Token(Decode { offset: 3, source: UnexpectedEof })"),
            "Token.Decode.UnexpectedEof"
        );
        assert_eq!(
            variant_path("Decode { offset: 132, source: UnknownVr([0, 0]) }"),
            "Decode.UnknownVr"
        );
        assert_eq!(
            variant_path("Token(ExceedsEnclosingLength { offset: 7, end: 9 })"),
            "Token.ExceedsEnclosingLength"
        );
        assert_eq!(
            variant_path(r#"UnsupportedTransferSyntax { offset: 132, uid: Some("1.2.3") }"#),
            "UnsupportedTransferSyntax"
        );
    }
}
