//! DICOM JSON Model parity with DCMTK (#124): the JSON `dcmkit dump --format json` prints, the
//! default encoding of REQ-OBJ-0013 (`Json::dataset`), against `dcm2json -fc`'s, compared as
//! JSON values element by element. The rules are documented in `corpus/README.md`; each is here
//! because the two tools write the same fact differently, or because DCMTK repairs a bad file
//! as it loads it, never to hide a disagreement about the file.
//!
//! dcm2json writes no inline form of encapsulated Pixel Data (7FE0,0010) (PS3.5 Annex A.4), and
//! its bulk-data mode, which would, does not finish on every corpus file. So a file whose
//! top-level Pixel Data is encapsulated is given to it as a temporary copy cut at the offset
//! where that element starts, as the token reader finds it, and compared without Pixel Data and
//! the top-level elements after it, which the cut removes: Pixel Data itself is not compared.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use dcmkit_core::{CharacterRepertoire, Tag, Vr};
use dcmkit_dictionary::tags;
use dcmkit_object::json::Json;
use dcmkit_object::{DataElement, Dataset, DicomFile, Origin, Value};
use serde_json::{Map, Number, Value as JsonValue};

use crate::parity::Corrections;
use crate::{interop, recover};

/// DCMTK's `dcm2json`: `$DCMTK_DCM2JSON`, else the one beside `$DCMTK_DCMDUMP` where there is
/// one, else `dcm2json` on the PATH.
pub fn program() -> String {
    if let Ok(dcm2json) = std::env::var("DCMTK_DCM2JSON") {
        return interop::absolute_program(&dcm2json);
    }
    std::env::var("DCMTK_DCMDUMP")
        .ok()
        .map(|dcmdump| interop::beside_dcmdump(&dcmdump, "dcm2json"))
        .filter(|beside| Path::new(beside).is_file())
        .map_or_else(
            || "dcm2json".to_owned(),
            |beside| interop::absolute_program(&beside),
        )
}

/// The rules a comparison applies beyond the ones for every file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// What of DCMTK's input correction to allow for: by the file's class.
    pub corrections: Corrections,
    /// Whether the data set was read in Implicit VR, where an element the dictionary gives
    /// several VRs may resolve to any of them. So are the items of a UN sequence at any depth.
    pub implicit_vr: bool,
}

/// Which tool's JSON a value is from: the rules on empty values differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// Ours, which writes an empty element without `Value` (PS3.18 §F.2.5, REQ-OBJ-0013).
    Ours,
    /// dcm2json's.
    Dcmtk,
}

/// What `dcm2json` made of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Converted {
    /// Its JSON.
    Json(String),
    /// It wrote none, for the reason given.
    Refused(String),
}

/// Runs DCMTK's `dcm2json` on `file`. `program` is the executable, `dcm2json` unless overridden.
///
/// `-ll error` errors only, so that a refusal says why; `-fc` compact. Its defaults are what the
/// comparison expects: binary values inline (`-b`), and IS and DS as numbers where they are valid
/// (`-ia`).
pub fn dcm2json(program: &str, file: &Path) -> Result<Converted, String> {
    let output = Command::new(program)
        .args(["-ll", "error", "-fc"])
        .arg(file)
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if output.status.success() {
        Ok(Converted::Json(
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Ok(Converted::Refused(refusal(
            &stderr,
            &file.display().to_string(),
            output.status.code(),
        )))
    }
}

/// The reason in `dcm2json`'s error log: its first `E:` or `F:` line, without the tool's name and
/// the file's, which the reason ends with.
fn refusal(stderr: &str, file: &str, status: Option<i32>) -> String {
    let line = stderr.lines().find_map(|line| {
        line.strip_prefix("E: ")
            .or_else(|| line.strip_prefix("F: "))
    });
    match line {
        Some(message) => {
            let message = message.strip_prefix("dcm2json: ").unwrap_or(message);
            let message = message.strip_suffix(file).unwrap_or(message);
            message.trim_end_matches([':', ' ']).to_owned()
        }
        None => format!(
            "exit status {}: {}",
            status.map_or_else(|| "?".to_owned(), |s| s.to_string()),
            stderr.trim()
        ),
    }
}

/// A file `dcm2json` refuses to write as JSON, which is therefore not compared: matched on DCMTK's
/// reason, never on a file, and only where a condition of the file shows that the refusal is
/// DCMTK's choice and not a disagreement about the file. Every run lists what it excused, and a
/// run over the whole corpus fails when one no longer excuses anything.
#[derive(Debug, PartialEq, Eq)]
pub struct Exemption {
    /// Short, for the summary.
    pub name: &'static str,
    /// How DCMTK's reason starts.
    dcmtk: &'static str,
    /// Why the file is not compared.
    pub reason: &'static str,
    condition: Condition,
}

#[derive(Debug, PartialEq, Eq)]
enum Condition {
    /// Every value of a VR whose values are text is ASCII, at every depth: the same in any
    /// character set, so that there is nothing to decode.
    AsciiText,
    /// Our JSON writes at least one value of a VR whose values are text as `UN` with its value
    /// field as `InlineBinary` (PS3.18 §F.2.2): text we do not decode either.
    UndecodedText,
}

/// A Specific Character Set DCMTK 3.7.0 does not convert from (the decoded dump parity's
/// exemption of the same name, `parity::UNSUPPORTED_CHARACTER_SET`, says which): dcm2json then
/// writes nothing. Only for a file whose text is all ASCII, the same in any of these sets.
pub const UNSUPPORTED_CHARACTER_SET: Exemption = Exemption {
    name: "unsupported character set",
    dcmtk: "Cannot select source character set",
    reason: "dcm2json does not convert from the file's Specific Character Set; the file's text \
             is ASCII",
    condition: Condition::AsciiText,
};

/// A value holds bytes beyond the default repertoire, ISO-IR 6 (PS3.5 §6.1.2.2), in a data set
/// without Specific Character Set: dcm2json then writes nothing, and we write such a value as
/// `UN` with its bytes as `InlineBinary`. Only for a file where we do.
pub const UNDECLARED_CHARACTER_SET: Exemption = Exemption {
    name: "text beyond the default repertoire",
    dcmtk: "SpecificCharacterSet (0008,0005) element absent",
    reason: "a value holds bytes beyond the default repertoire and no Specific Character Set is \
             declared: dcm2json writes no JSON, and ours writes that value as UN",
    condition: Condition::UndecodedText,
};

/// The exemptions of the JSON comparison.
pub const EXEMPTIONS: [&Exemption; 2] = [&UNSUPPORTED_CHARACTER_SET, &UNDECLARED_CHARACTER_SET];

/// How a file's JSON compared with `dcm2json`'s.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// At parity.
    Parity,
    /// dcm2json refused the file, as the exemption allows; its reason.
    Exempt(&'static Exemption, String),
    /// The first difference, or a refusal no exemption covers.
    Differs(String),
}

impl Outcome {
    /// As the report prints it.
    pub fn describe(&self) -> String {
        match self {
            Self::Parity => "parity".to_owned(),
            Self::Exempt(exemption, reason) => format!("exempt ({}): {reason}", exemption.name),
            Self::Differs(diff) => format!("differs: {diff}"),
        }
    }
}

/// Compares the JSON of `file`, read from `bytes` (at `path`), with `dcm2json`'s (`program`).
pub fn check(
    program: &str,
    file: &DicomFile<'_>,
    bytes: &[u8],
    path: &Path,
    corrections: Corrections,
) -> Outcome {
    let ours = match Json::dataset(&file.dataset).to_json() {
        Ok(text) => text,
        Err(e) => return Outcome::Differs(format!("our encoding fails: {e}")),
    };
    let mut ours: Map<String, JsonValue> = match serde_json::from_str(&ours) {
        Ok(ours) => ours,
        Err(e) => return Outcome::Differs(format!("our JSON is no JSON object: {e}")),
    };
    let converted = if encapsulated_pixel_data(&file.dataset) {
        let (cut, removed) = match cut(bytes, file) {
            Ok(cut) => cut,
            Err(e) => return Outcome::Differs(e),
        };
        // Rule: Pixel Data and what follows it are not compared; the copy given to dcm2json
        // ends where Pixel Data starts.
        for tag in removed {
            ours.remove(&key(tag));
        }
        let copy = match TempFile::write(path, &bytes[..cut]) {
            Ok(copy) => copy,
            Err(e) => return Outcome::Differs(e),
        };
        dcm2json(program, &copy.0)
    } else {
        dcm2json(program, path)
    };
    let converted = match converted {
        Ok(converted) => converted,
        Err(e) => return Outcome::Differs(e),
    };
    let rules = Rules {
        corrections,
        implicit_vr: read_in_implicit_vr(file),
    };
    compare_converted(&ours, &converted, &file.dataset, rules)
}

/// Whether the data set of `file` was read in Implicit VR. Its File Meta Information names the
/// transfer syntax it was read in, also for a bare data set read raw, whose encoding was inferred
/// where the input declares none (`Origin::Raw`).
fn read_in_implicit_vr(file: &DicomFile<'_>) -> bool {
    file.meta
        .transfer_syntax()
        .is_some_and(|syntax| !syntax.is_explicit_vr())
}

/// Compares `ours`, the JSON of `set`, with what dcm2json made of the file.
fn compare_converted(
    ours: &Map<String, JsonValue>,
    converted: &Converted,
    set: &Dataset<'_>,
    rules: Rules,
) -> Outcome {
    match converted {
        Converted::Json(text) => {
            let theirs: Map<String, JsonValue> = match serde_json::from_str(text) {
                Ok(theirs) => theirs,
                Err(e) => return Outcome::Differs(format!("dcm2json's JSON does not parse: {e}")),
            };
            match compare_set(ours, &theirs, rules, Some(set), &mut Vec::new()) {
                Ok(()) => Outcome::Parity,
                Err(diff) => Outcome::Differs(diff),
            }
        }
        Converted::Refused(reason) => {
            let exemption = EXEMPTIONS
                .into_iter()
                .find(|exemption| reason.starts_with(exemption.dcmtk));
            match exemption {
                Some(exemption) => {
                    let holds = match exemption.condition {
                        Condition::AsciiText => text_is_ascii(set),
                        Condition::UndecodedText => writes_text_as_un(set, ours),
                    };
                    if holds {
                        Outcome::Exempt(exemption, reason.clone())
                    } else {
                        Outcome::Differs(format!(
                            "dcm2json refuses the file ({reason}), and its condition does not \
                             hold: not excused as {}",
                            exemption.name
                        ))
                    }
                }
                None => Outcome::Differs(format!(
                    "dcm2json refuses the file, for a reason no exemption covers: {reason}"
                )),
            }
        }
    }
}

/// Whether the data set's own Pixel Data (7FE0,0010) is encapsulated.
fn encapsulated_pixel_data(set: &Dataset<'_>) -> bool {
    set.get(tags::PIXEL_DATA)
        .is_some_and(|element| matches!(element.value, Value::Encapsulated(_)))
}

/// Where the top-level Pixel Data of the file `bytes` starts, as the token reader finds it, and
/// the tags of it and every top-level element after it.
///
/// A Part-10 file is walked from its data set, after the File Meta Information. A bare data set
/// read raw is walked from its start, File Meta group and all, in the data set's transfer
/// syntax: only where the group is encoded alike, as Explicit VR Little Endian, which every
/// encapsulated transfer syntax is (PS3.5 §A.4).
fn cut(bytes: &[u8], file: &DicomFile<'_>) -> Result<(usize, Vec<Tag>), String> {
    let syntax = file
        .meta
        .transfer_syntax()
        .ok_or("encapsulated Pixel Data without a transfer syntax to walk the file in")?;
    let start = match file.origin {
        Origin::Raw { inferred, .. }
            if inferred.is_explicit_vr() == syntax.is_explicit_vr()
                && inferred.byte_order() == syntax.byte_order() =>
        {
            0
        }
        Origin::Raw { .. } => {
            return Err(
                "a bare data set whose File Meta group is encoded otherwise than its data set: \
                 no walk to cut it before Pixel Data"
                    .to_owned(),
            );
        }
        _ => recover::dataset_start(bytes)
            .ok_or("encapsulated Pixel Data, but no telling where the data set starts")?,
    };
    let extents = recover::extents(bytes, start, syntax)
        .map_err(|e| format!("walking the file to cut it before Pixel Data: {e}"))?;
    let at = extents
        .iter()
        .position(|extent| extent.tag == tags::PIXEL_DATA)
        .ok_or("the walk finds no top-level Pixel Data to cut the file at")?;
    let offset = usize::try_from(extents[at].start)
        .ok()
        .filter(|&offset| offset <= bytes.len())
        .ok_or("Pixel Data starts beyond the file")?;
    Ok((offset, extents[at..].iter().map(|e| e.tag).collect()))
}

/// A copy of a file in the temporary directory, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn write(original: &Path, bytes: &[u8]) -> Result<Self, String> {
        let name = original
            .file_name()
            .map_or_else(|| "file".into(), |name| name.to_string_lossy().into_owned());
        let path = std::env::temp_dir().join(format!(
            "dcmkit-corpus-{}-{name}.cut.dcm",
            std::process::id()
        ));
        std::fs::write(&path, bytes)
            .map_err(|e| format!("cannot write the cut copy {}: {e}", path.display()))?;
        Ok(Self(path))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The DICOM JSON Model's key of `tag`: eight uppercase hexadecimal digits (PS3.18 §F.2.2).
fn key(tag: Tag) -> String {
    format!("{:04X}{:04X}", tag.group, tag.element)
}

fn parse_key(key: &str) -> Option<Tag> {
    if key.len() != 8 {
        return None;
    }
    Some(Tag::new(
        u16::from_str_radix(key.get(..4)?, 16).ok()?,
        u16::from_str_radix(key.get(4..)?, 16).ok()?,
    ))
}

fn parse_vr(code: &str) -> Option<Vr> {
    Vr::from_code(code.as_bytes().try_into().ok()?)
}

/// Whether every value of a VR whose values are text is ASCII, at every depth of `set`.
fn text_is_ascii(set: &Dataset<'_>) -> bool {
    set.iter().all(|element| match &element.value {
        Value::Sequence(items) => items.iter().all(text_is_ascii),
        _ => {
            element.vr.repertoire() == CharacterRepertoire::NotApplicable
                || element.value_bytes().is_none_or(<[u8]>::is_ascii)
        }
    })
}

/// Whether `json`, the JSON of `set`, writes an element of a VR whose values are text as `UN`, at
/// any depth.
fn writes_text_as_un(set: &Dataset<'_>, json: &Map<String, JsonValue>) -> bool {
    json.iter().any(|(key, attribute)| {
        let Some(element) = parse_key(key).and_then(|tag| set.get(tag)) else {
            return false;
        };
        match (&element.value, attribute.get("Value")) {
            (Value::Sequence(items), Some(JsonValue::Array(json_items))) => {
                items.iter().zip(json_items).any(|(item, json)| {
                    json.as_object()
                        .is_some_and(|json| writes_text_as_un(item, json))
                })
            }
            _ => {
                element.vr.repertoire() != CharacterRepertoire::NotApplicable
                    && attribute.get("vr").and_then(JsonValue::as_str) == Some("UN")
            }
        }
    })
}

/// The path to an item: `(gggg,eeee)[i] > ` per enclosing sequence item.
fn steps(path: &[(Tag, usize)]) -> String {
    path.iter()
        .map(|(tag, i)| format!("{tag}[{i}] > "))
        .collect()
}

/// Compares the two JSON objects of a data set. `Ok` on parity; otherwise the first difference,
/// with its path and both sides. `set` is the data set ours is the JSON of, where it is known:
/// the items of a sequence it holds as UN are in Implicit VR whatever the transfer syntax
/// (PS3.5 §6.2.2).
fn compare_set(
    ours: &Map<String, JsonValue>,
    theirs: &Map<String, JsonValue>,
    rules: Rules,
    set: Option<&Dataset<'_>>,
    path: &mut Vec<(Tag, usize)>,
) -> Result<(), String> {
    let keys: BTreeSet<&String> = ours.keys().chain(theirs.keys()).collect();
    for key in keys {
        let shown = parse_key(key).map_or_else(|| key.clone(), |tag| tag.to_string());
        let (a, b) = match (ours.get(key), theirs.get(key)) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) => {
                return Err(format!(
                    "{}{shown}: only ours has it: {}",
                    steps(path),
                    show(a)
                ));
            }
            (None, Some(b)) => {
                return Err(format!(
                    "{}{shown}: only dcm2json has it: {}",
                    steps(path),
                    show(b)
                ));
            }
            (None, None) => continue,
        };
        let Some(tag) = parse_key(key) else {
            return Err(format!("{}{key}: not a tag", steps(path)));
        };
        let element = set.and_then(|set| set.get(tag));
        if !same_attribute(tag, a, b, rules, element, path)? {
            return Err(format!(
                "{}{shown}:\n      ours:     {}\n      dcm2json: {}",
                steps(path),
                show(a),
                show(b)
            ));
        }
    }
    Ok(())
}

/// A JSON value for a message, cut short.
fn show(value: &JsonValue) -> String {
    let text = value.to_string();
    if text.chars().count() > 300 {
        format!("{}…", text.chars().take(300).collect::<String>())
    } else {
        text
    }
}

/// What an attribute object holds besides its VR.
#[derive(Debug, PartialEq)]
enum Content {
    /// No value. Ours: no `Value`, or values all left empty by the rules on text. dcm2json's
    /// also: an empty `Value`, values all empty (`null`, `""`, a PN without groups), an empty
    /// `InlineBinary`.
    Empty,
    /// The `Value` array, its text values normalized.
    Values(Vec<JsonValue>),
    /// The `InlineBinary` value field, decoded.
    Inline(Vec<u8>),
    /// Something else (`BulkDataURI`), compared as it is.
    Other(JsonValue),
}

/// Whether two attribute objects of `tag` agree, as far as the rules go. `Err` for a difference
/// deeper down, which is reported where it is.
fn same_attribute(
    tag: Tag,
    ours: &JsonValue,
    theirs: &JsonValue,
    rules: Rules,
    element: Option<&DataElement<'_>>,
    path: &mut Vec<(Tag, usize)>,
) -> Result<bool, String> {
    let vr = |attribute: &JsonValue| {
        attribute
            .get("vr")
            .and_then(JsonValue::as_str)
            .and_then(parse_vr)
    };
    let (Some(our_vr), Some(their_vr)) = (vr(ours), vr(theirs)) else {
        return Ok(false);
    };
    if our_vr == their_vr && tag == tags::SPECIFIC_CHARACTER_SET {
        // Rule: dcm2json converts the text to UTF-8 and rewrites Specific Character Set as
        // `ISO_IR 192`, the set it converted to, at every level. Its presence is compared, not
        // its value.
        return Ok(true);
    }
    if our_vr == Vr::Sq && their_vr == Vr::Sq {
        let (Some(a), Some(b)) = (items(ours, Side::Ours), items(theirs, Side::Dcmtk)) else {
            return Ok(false);
        };
        if a.len() != b.len() {
            return Ok(false);
        }
        // A UN of undefined length holding items: they are in Implicit VR Little Endian
        // (PS3.5 §6.2.2), whatever the transfer syntax.
        let inner = Rules {
            implicit_vr: rules.implicit_vr || element.is_some_and(|e| e.vr == Vr::Un),
            ..rules
        };
        let sets = match element.map(|e| &e.value) {
            Some(Value::Sequence(sets)) => Some(sets),
            _ => None,
        };
        for (index, (a, b)) in a.into_iter().zip(b).enumerate() {
            path.push((tag, index));
            let set = sets.and_then(|sets| sets.get(index));
            compare_set(a, b, inner, set, path)?;
            path.pop();
        }
        return Ok(true);
    }
    let (Some(a), Some(b)) = (
        content(our_vr, ours, Side::Ours),
        content(their_vr, theirs, Side::Dcmtk),
    ) else {
        return Ok(false);
    };
    if our_vr == their_vr {
        return Ok(same_content(our_vr, &a, &b, rules.corrections));
    }
    // Rule: an element the dictionary gives several VRs ("US or SS", "US or OW", "OB or OW") may
    // resolve to either under Implicit VR, and each tool decides otherwise. Only in a data set
    // read in Implicit VR, and compared by the bytes of the value field: numbers encoded little
    // endian, as InlineBinary is (PS3.18 §F.2.7).
    let listed = dcmkit_dictionary::get(tag)
        .is_some_and(|entry| entry.vrs.contains(&our_vr) && entry.vrs.contains(&their_vr));
    if !rules.implicit_vr || !listed {
        return Ok(false);
    }
    Ok(match (value_field(our_vr, &a), value_field(their_vr, &b)) {
        (Some(a), Some(b)) => same_bytes(&a, &b, rules.corrections),
        _ => false,
    })
}

/// The items of a sequence's attribute; `None` if they are malformed. An empty `Value` is no
/// items in dcm2json's JSON; ours writes no `Value` then (PS3.18 §F.2.5).
fn items(attribute: &JsonValue, side: Side) -> Option<Vec<&Map<String, JsonValue>>> {
    match attribute.get("Value") {
        None => Some(Vec::new()),
        Some(JsonValue::Array(items)) if items.is_empty() && side == Side::Ours => None,
        Some(JsonValue::Array(items)) => items.iter().map(JsonValue::as_object).collect(),
        Some(_) => None,
    }
}

/// The content of an attribute of `vr` from `side`, normalized; `None` if it is malformed, or
/// from us and written in a form REQ-OBJ-0013 does not write (PS3.18 §F.2.5): an empty
/// `Value`, one of empty values alone, an empty `InlineBinary`.
fn content(vr: Vr, attribute: &JsonValue, side: Side) -> Option<Content> {
    let attribute = attribute.as_object()?;
    if let Some(value) = attribute.get("Value") {
        let raw = value.as_array()?;
        if raw.is_empty() {
            return (side == Side::Dcmtk).then_some(Content::Empty);
        }
        let values = raw
            .iter()
            .map(|value| normalize(vr, value, side))
            .collect::<Option<Vec<JsonValue>>>()?;
        if values.iter().all(JsonValue::is_null) {
            // Rule: an element whose values are all empty (`[null]`) is an element without a
            // value, which is how REQ-OBJ-0013 writes it. On our side only where the rules on
            // text emptied one: we write no `null` alone, but a `null` beside a value the rules
            // empty, as for `\0\`, is all empty.
            if side == Side::Ours && raw.iter().all(JsonValue::is_null) {
                return None;
            }
            return Some(Content::Empty);
        }
        return Some(Content::Values(values));
    }
    if let Some(inline) = attribute.get("InlineBinary") {
        let bytes = base64(inline.as_str()?)?;
        return if !bytes.is_empty() {
            Some(Content::Inline(bytes))
        } else {
            (side == Side::Dcmtk).then_some(Content::Empty)
        };
    }
    match attribute.get("BulkDataURI") {
        Some(uri) => Some(Content::Other(uri.clone())),
        None => Some(Content::Empty),
    }
}

/// One value of `vr` from `side`, normalized by the rules on text that apply on both sides;
/// `None` if it is malformed. A value the rules empty is `null`; so is an empty one from
/// dcm2json, which ours never writes but as `null`.
fn normalize(vr: Vr, value: &JsonValue, side: Side) -> Option<JsonValue> {
    Some(match value {
        JsonValue::String(text)
            if vr.repertoire() != CharacterRepertoire::NotApplicable
                && (side == Side::Dcmtk || !text.is_empty()) =>
        {
            let trimmed = trim_text(vr, text);
            if trimmed.is_empty() {
                JsonValue::Null
            } else if matches!(vr, Vr::Ds | Vr::Is) {
                // Its NULs are trimmed where it is compared, which needs to know of them.
                JsonValue::String(text.clone())
            } else {
                JsonValue::String(trimmed.to_owned())
            }
        }
        JsonValue::Object(name) if vr == Vr::Pn && (side == Side::Dcmtk || !name.is_empty()) => {
            // Rule: dcm2json drops the trailing component delimiters `^` of each component
            // group, which we keep (#163, #182): trimmed on both sides; a group left empty is
            // no group.
            let mut groups = Map::new();
            for (group, text) in name {
                let text = text.as_str()?;
                // An empty group we write is a difference; only one the rules empty is none.
                if side == Side::Ours && text.is_empty() {
                    return None;
                }
                // Rule: dcm2json drops the leading spaces of each component, which we keep:
                // PS3.5 Table 6.2-1 (PN) calls leading and trailing spaces of a component
                // insignificant; whether the encoder should drop them is #239. Stripped on both
                // sides, before the trailing `^` are trimmed.
                let components: Vec<&str> = text
                    .trim_end_matches('\0')
                    .split('^')
                    .map(|component| component.trim_start_matches(' '))
                    .collect();
                let text = components.join("^");
                let text = text.trim_end_matches('^');
                if !text.is_empty() {
                    groups.insert(group.clone(), JsonValue::String(text.to_owned()));
                }
            }
            if groups.is_empty() {
                JsonValue::Null
            } else {
                JsonValue::Object(groups)
            }
        }
        _ => value.clone(),
    })
}

/// Rule: trailing NULs of a text value, which the tools trim differently, are not compared (as
/// in the dump parity); nor the leading spaces of an LO or SH value, which dcm2json drops and we
/// keep (PS3.5 Table 6.2-1 allows them as padding).
fn trim_text(vr: Vr, text: &str) -> &str {
    let text = text.trim_end_matches('\0');
    match vr {
        Vr::Lo | Vr::Sh => text.trim_start_matches(' '),
        _ => text,
    }
}

/// Equal contents of the same VR, as far as the rules go.
fn same_content(vr: Vr, ours: &Content, theirs: &Content, corrections: Corrections) -> bool {
    match (ours, theirs) {
        (Content::Values(a), Content::Values(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| same_value(vr, a, b, corrections))
        }
        (Content::Inline(a), Content::Inline(b)) => same_bytes(a, b, corrections),
        _ => ours == theirs,
    }
}

/// One value each, normalized, of `vr`.
fn same_value(vr: Vr, ours: &JsonValue, theirs: &JsonValue, corrections: Corrections) -> bool {
    match (ours, theirs) {
        // Rule: numbers are compared by value, not by how they are written. FL by its 32-bit
        // value: dcm2json writes nine significant digits, we the fewest that give it back.
        (JsonValue::Number(a), JsonValue::Number(b)) => {
            if vr == Vr::Fl {
                a.as_f64().map(|a| a as f32) == b.as_f64().map(|b| b as f32)
            } else {
                same_number(a, b)
            }
        }
        // Rule: a DS or IS we write as a string only for its trailing NULs is the number dcm2json
        // writes once they are trimmed.
        (JsonValue::String(a), JsonValue::Number(b)) if matches!(vr, Vr::Ds | Vr::Is) => {
            a.ends_with('\0')
                && a.trim_end_matches('\0')
                    .trim_matches(' ')
                    .parse::<f64>()
                    .is_ok_and(|a| a.is_finite() && b.as_f64() == Some(a))
        }
        (JsonValue::String(a), JsonValue::String(b)) if matches!(vr, Vr::Ds | Vr::Is) => {
            a.trim_end_matches('\0') == b.trim_end_matches('\0')
        }
        // Rule: DCMTK's input correction removes spaces from inside a UID. Spaces are not UID
        // characters (PS3.5 §9.1), so only a bad file may need this.
        (JsonValue::String(a), JsonValue::String(b)) if vr == Vr::Ui => {
            a == b || (corrections == Corrections::Allowed && a.replace(' ', "") == *b)
        }
        _ => ours == theirs,
    }
}

fn same_number(a: &Number, b: &Number) -> bool {
    if let (Some(a), Some(b)) = (a.as_i64(), b.as_i64()) {
        return a == b;
    }
    if let (Some(a), Some(b)) = (a.as_u64(), b.as_u64()) {
        return a == b;
    }
    a.as_f64() == b.as_f64()
}

/// Rule: DCMTK pads an odd-length value by one zero byte when it loads it (its automatic input
/// correction). Odd lengths are non-conformant (PS3.5 §7.1.1), so only a bad file may need this.
fn same_bytes(ours: &[u8], theirs: &[u8], corrections: Corrections) -> bool {
    ours == theirs
        || (corrections == Corrections::Allowed
            && ours.len() % 2 == 1
            && theirs.len() == ours.len() + 1
            && theirs.starts_with(ours)
            && theirs.last() == Some(&0))
}

/// The value field of content of `vr`: `InlineBinary` as it is, the numbers of a binary integer
/// VR little endian. `None` for anything else.
fn value_field(vr: Vr, content: &Content) -> Option<Vec<u8>> {
    match content {
        Content::Empty => Some(Vec::new()),
        Content::Inline(bytes) => Some(bytes.clone()),
        Content::Values(values) => {
            let mut bytes = Vec::new();
            for value in values {
                let number = value.as_i64()?;
                match vr {
                    Vr::Us => bytes.extend(u16::try_from(number).ok()?.to_le_bytes()),
                    Vr::Ss => bytes.extend(i16::try_from(number).ok()?.to_le_bytes()),
                    Vr::Ul => bytes.extend(u32::try_from(number).ok()?.to_le_bytes()),
                    Vr::Sl => bytes.extend(i32::try_from(number).ok()?.to_le_bytes()),
                    _ => return None,
                }
            }
            Some(bytes)
        }
        Content::Other(_) => None,
    }
}

/// Decodes base64 with padding (RFC 4648 §4), as `InlineBinary` is written (PS3.18 §F.2.7).
fn base64(text: &str) -> Option<Vec<u8>> {
    let digit = |c: u8| -> Option<u32> {
        Some(u32::from(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        }))
    };
    let text = text.as_bytes();
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 4 * 3);
    for (index, quad) in text.chunks(4).enumerate() {
        let last = index + 1 == text.len() / 4;
        let padding = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if padding > 2 || (padding > 0 && !last) {
            return None;
        }
        let mut word = 0_u32;
        for &c in &quad[..4 - padding] {
            word = (word << 6) | digit(c)?;
        }
        word <<= 6 * padding;
        let [_, a, b, c] = word.to_be_bytes();
        bytes.extend_from_slice(&[a, b, c][..3 - padding]);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::{
        Content, Converted, Outcome, Rules, Side, UNDECLARED_CHARACTER_SET,
        UNSUPPORTED_CHARACTER_SET, base64, compare_converted, compare_set, content, refusal,
    };
    use crate::parity::Corrections;
    use dcmkit_core::{Tag, Vr};
    use dcmkit_dictionary::tags;
    use dcmkit_object::json::Json;
    use dcmkit_object::{DataElement, Dataset};
    use serde_json::{Map, Value as JsonValue};

    /// A good file read in Explicit VR.
    const GOOD: Rules = Rules {
        corrections: Corrections::None,
        implicit_vr: false,
    };

    fn object(text: &str) -> Map<String, JsonValue> {
        serde_json::from_str(text).expect("a JSON object")
    }

    /// Compares two data sets written as JSON, read in Explicit VR.
    fn cmp(ours: &str, theirs: &str, corrections: Corrections) -> Result<(), String> {
        let rules = Rules {
            corrections,
            implicit_vr: false,
        };
        compare_set(&object(ours), &object(theirs), rules, None, &mut Vec::new())
    }

    /// Compares two data sets written as JSON, read in Implicit VR.
    fn cmp_implicit(ours: &str, theirs: &str) -> Result<(), String> {
        let rules = Rules {
            corrections: Corrections::None,
            implicit_vr: true,
        };
        compare_set(&object(ours), &object(theirs), rules, None, &mut Vec::new())
    }

    /// `ours` and `theirs` agree for a good file, and `near` (DCMTK's side) does not.
    fn rule(ours: &str, theirs: &str, near: &str) {
        cmp(ours, theirs, Corrections::None).expect("parity");
        let err = cmp(ours, near, Corrections::None).expect_err("a near miss differs");
        assert!(err.contains("ours:") || err.contains("only"), "{err}");
    }

    /// As [`rule`], for a data set read in Implicit VR; and in Explicit VR, `theirs` differs too.
    fn implicit_rule(ours: &str, theirs: &str, near: &str) {
        cmp_implicit(ours, theirs).expect("parity");
        assert!(cmp_implicit(ours, near).is_err(), "a near miss differs");
        assert!(
            cmp(ours, theirs, Corrections::None).is_err(),
            "the VR rule holds only in Implicit VR"
        );
    }

    #[test]
    fn our_json_is_compared_value_by_value() {
        // As REQ-OBJ-0013 writes it, against itself as dcm2json might write it.
        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"DOE^J".to_vec(),
        ));
        set.insert(DataElement::bytes(
            tags::ROWS,
            Vr::Us,
            512_u16.to_le_bytes().to_vec(),
        ));
        let ours = Json::dataset(&set).to_json().expect("encodes");
        let theirs = r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^J"}]},
                         "00280010":{"vr":"US","Value":[512]}}"#;
        cmp(&ours, theirs, Corrections::None).expect("parity");
        let err = cmp(&ours, &theirs.replace("512", "511"), Corrections::None).unwrap_err();
        assert!(err.contains("(0028,0010)") && err.contains("511"), "{err}");
        // An element on one side only, and a VR that differs, are differences.
        let err = cmp(
            &ours,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^J"}]}}"#,
            Corrections::None,
        )
        .unwrap_err();
        assert!(err.contains("only ours"), "{err}");
        assert!(
            cmp(
                &ours,
                &theirs.replace("\"US\"", "\"SS\""),
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn a_difference_in_an_item_names_its_path() {
        let ours =
            r#"{"00081140":{"vr":"SQ","Value":[{},{"00081155":{"vr":"UI","Value":["1.2.3"]}}]}}"#;
        cmp(ours, ours, Corrections::None).expect("parity");
        let err = cmp(ours, &ours.replace("1.2.3", "1.2.4"), Corrections::None).unwrap_err();
        assert!(err.starts_with("(0008,1140)[1] > (0008,1155)"), "{err}");
        // So does a missing item.
        let theirs = r#"{"00081140":{"vr":"SQ","Value":[{}]}}"#;
        assert!(cmp(ours, theirs, Corrections::None).is_err());
        // dcm2json's empty Value is no items; ours is not written so (PS3.18 §F.2.5).
        rule(
            r#"{"00081140":{"vr":"SQ"}}"#,
            r#"{"00081140":{"vr":"SQ","Value":[]}}"#,
            r#"{"00081140":{"vr":"SQ","Value":[{}]}}"#,
        );
        assert!(
            cmp(
                r#"{"00081140":{"vr":"SQ","Value":[]}}"#,
                r#"{"00081140":{"vr":"SQ"}}"#,
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn specific_character_set_is_compared_by_presence_at_every_level() {
        rule(
            r#"{"00080005":{"vr":"CS","Value":["ISO_IR 100"]}}"#,
            r#"{"00080005":{"vr":"CS","Value":["ISO_IR 192"]}}"#,
            r#"{}"#,
        );
        let item = |charset: &str| {
            format!(
                r#"{{"0040A730":{{"vr":"SQ","Value":[{{"00080005":{{"vr":"CS","Value":["{charset}"]}}}}]}}}}"#
            )
        };
        cmp(
            &item("ISO 2022 IR 87"),
            &item("ISO_IR 192"),
            Corrections::None,
        )
        .expect("parity");
        // Another element's value is compared.
        assert!(
            cmp(
                r#"{"00080008":{"vr":"CS","Value":["ISO_IR 100"]}}"#,
                r#"{"00080008":{"vr":"CS","Value":["ISO_IR 192"]}}"#,
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn fl_is_compared_as_32_bit_values() {
        rule(
            r#"{"00189219":{"vr":"FL","Value":[-77.20406]}}"#,
            r#"{"00189219":{"vr":"FL","Value":[-77.2040634]}}"#,
            r#"{"00189219":{"vr":"FL","Value":[-77.2040710]}}"#,
        );
        // FD is not: every digit counts.
        assert!(
            cmp(
                r#"{"00189087":{"vr":"FD","Value":[-77.20406]}}"#,
                r#"{"00189087":{"vr":"FD","Value":[-77.2040634]}}"#,
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn numbers_are_compared_by_value() {
        rule(
            r#"{"00180050":{"vr":"DS","Value":[10.00, 1e2]}}"#,
            r#"{"00180050":{"vr":"DS","Value":[10, 100.0]}}"#,
            r#"{"00180050":{"vr":"DS","Value":[10.01, 100]}}"#,
        );
        rule(
            r#"{"00200013":{"vr":"IS","Value":[7]}}"#,
            r#"{"00200013":{"vr":"IS","Value":[7.0]}}"#,
            r#"{"00200013":{"vr":"IS","Value":["7"]}}"#,
        );
    }

    #[test]
    fn person_names_lose_trailing_component_delimiters_on_both_sides() {
        rule(
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"OB^^^^","Ideographic":"X^"}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"OB","Ideographic":"X"}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"^OB","Ideographic":"X"}]}}"#,
        );
        // A group of delimiters alone is no group; a name of them alone, no value.
        rule(
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"^^"}]}}"#,
            r#"{"00100010":{"vr":"PN"}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A"}]}}"#,
        );
    }

    #[test]
    fn person_name_components_lose_leading_spaces_on_both_sides() {
        // As in gdcm/3E768EB7.dcm (0008,0090).
        rule(
            r#"{"00080090":{"vr":"PN","Value":[{"Alphabetic":"BBBBBBBBB^ SSSSSSSS"}]}}"#,
            r#"{"00080090":{"vr":"PN","Value":[{"Alphabetic":"BBBBBBBBB^SSSSSSSS"}]}}"#,
            r#"{"00080090":{"vr":"PN","Value":[{"Alphabetic":"BBBBBBBBB^SSSSSSST"}]}}"#,
        );
        // Of every component and group, on either side; not the spaces inside a component.
        rule(
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":" DOE^JOHN","Ideographic":"X^ Y"}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^ JOHN","Ideographic":"X^Y"}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^JO HN","Ideographic":"X^Y"}]}}"#,
        );
        // A component of spaces alone is empty, and trailing ones go with their delimiters.
        rule(
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^  "}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE"}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^X"}]}}"#,
        );
        // A group the rules empty is none; one we write empty is still a difference.
        rule(
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":" ^ "}]}}"#,
            r#"{"00100010":{"vr":"PN"}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A"}]}}"#,
        );
        assert!(
            cmp(
                r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A","Ideographic":""}]}}"#,
                r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A"}]}}"#,
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn leading_spaces_are_dropped_for_lo_and_sh_only() {
        rule(
            r#"{"00081030":{"vr":"LO","Value":["     1"]},"00200010":{"vr":"SH","Value":[" 2"]}}"#,
            r#"{"00081030":{"vr":"LO","Value":["1"]},"00200010":{"vr":"SH","Value":["2"]}}"#,
            r#"{"00081030":{"vr":"LO","Value":["1"]},"00200010":{"vr":"SH","Value":["2 "]}}"#,
        );
        assert!(
            cmp(
                r#"{"00204000":{"vr":"LT","Value":[" x"]}}"#,
                r#"{"00204000":{"vr":"LT","Value":["x"]}}"#,
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn trailing_nuls_are_dropped_on_both_sides() {
        rule(
            r#"{"00081030":{"vr":"LO","Value":["Rendering\u0000"]},"00080020":{"vr":"DA","Value":["20010101"]}}"#,
            r#"{"00081030":{"vr":"LO","Value":["Rendering"]},"00080020":{"vr":"DA","Value":["20010101\u0000"]}}"#,
            r#"{"00081030":{"vr":"LO","Value":["Renderin"]},"00080020":{"vr":"DA","Value":["20010101"]}}"#,
        );
        // A DS we write as a string only for its NUL is the number.
        rule(
            r#"{"00180050":{"vr":"DS","Value":["10.00\u0000"]}}"#,
            r#"{"00180050":{"vr":"DS","Value":[10.0]}}"#,
            r#"{"00180050":{"vr":"DS","Value":[10.5]}}"#,
        );
        // Not a string that is no number, nor one we write as a string for another reason.
        for ours in ["1,5\u{0}", "1.5"] {
            let ours = serde_json::json!({"00180050": {"vr": "DS", "Value": [ours]}});
            let theirs = serde_json::json!({"00180050": {"vr": "DS", "Value": [1.5]}});
            assert!(cmp(&ours.to_string(), &theirs.to_string(), Corrections::None).is_err());
        }
        // A value of NULs alone is empty, and an element of empty values has none.
        rule(
            r#"{"00081030":{"vr":"LO","Value":["\u0000"]}}"#,
            r#"{"00081030":{"vr":"LO"}}"#,
            r#"{"00081030":{"vr":"LO","Value":["x"]}}"#,
        );
    }

    #[test]
    fn dcm2jsons_empty_values_are_no_value() {
        // Each form dcm2json may give an element without a value is ours without `Value`.
        for theirs in [
            r#"{"00104000":{"vr":"LT","Value":[null]}}"#,
            r#"{"00104000":{"vr":"LT","Value":[null,null]}}"#,
            r#"{"00104000":{"vr":"LT","Value":[]}}"#,
            r#"{"00104000":{"vr":"LT","Value":[""]}}"#,
        ] {
            cmp(r#"{"00104000":{"vr":"LT"}}"#, theirs, Corrections::None).expect(theirs);
        }
        rule(
            r#"{"00100010":{"vr":"PN"}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A"}]}}"#,
        );
        rule(
            r#"{"00091001":{"vr":"OB"}}"#,
            r#"{"00091001":{"vr":"OB","InlineBinary":""}}"#,
            r#"{"00091001":{"vr":"OB","InlineBinary":"AA=="}}"#,
        );
        // But not one empty value of several.
        assert!(
            cmp(
                r#"{"00080008":{"vr":"CS","Value":["A"]}}"#,
                r#"{"00080008":{"vr":"CS","Value":["A",null]}}"#,
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn empty_values_we_write_are_differences() {
        // REQ-OBJ-0013 writes an element without a value without `Value` (PS3.18 §F.2.5): an
        // empty form of ours is a difference, even against dcm2json's own empty forms.
        for (ours, theirs) in [
            (
                r#"{"00104000":{"vr":"LT","Value":[null]}}"#,
                r#"{"00104000":{"vr":"LT"}}"#,
            ),
            (
                r#"{"00104000":{"vr":"LT","Value":[null]}}"#,
                r#"{"00104000":{"vr":"LT","Value":[null]}}"#,
            ),
            (
                r#"{"00104000":{"vr":"LT","Value":[]}}"#,
                r#"{"00104000":{"vr":"LT"}}"#,
            ),
            (
                r#"{"00104000":{"vr":"LT","Value":[""]}}"#,
                r#"{"00104000":{"vr":"LT","Value":[null]}}"#,
            ),
            (
                r#"{"00100010":{"vr":"PN","Value":[{}]}}"#,
                r#"{"00100010":{"vr":"PN"}}"#,
            ),
            (
                r#"{"00091001":{"vr":"OB","InlineBinary":""}}"#,
                r#"{"00091001":{"vr":"OB"}}"#,
            ),
            (
                r#"{"00081140":{"vr":"SQ","Value":[]}}"#,
                r#"{"00081140":{"vr":"SQ","Value":[]}}"#,
            ),
            (
                r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A","Ideographic":""}]}}"#,
                r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A"}]}}"#,
            ),
            (
                r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":""}]}}"#,
                r#"{"00100010":{"vr":"PN"}}"#,
            ),
        ] {
            assert!(
                cmp(ours, theirs, Corrections::None).is_err(),
                "{ours} against {theirs}"
            );
        }
        // Values our rules on text empty are no value: trailing NULs, LO and SH leading spaces,
        // PN trailing component delimiters.
        for ours in [
            r#"{"00081030":{"vr":"LO","Value":["\u0000"]}}"#,
            r#"{"00081030":{"vr":"LO","Value":["   "]}}"#,
        ] {
            cmp(ours, r#"{"00081030":{"vr":"LO"}}"#, Corrections::None).expect(ours);
        }
        cmp(
            r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"^^"}]}}"#,
            r#"{"00100010":{"vr":"PN","Value":[null]}}"#,
            Corrections::None,
        )
        .expect("emptied by a rule");
        // A `null` beside a value a rule empties, as we write `\0\`, is all empty.
        rule(
            r#"{"00081030":{"vr":"LO","Value":["\u0000",null]}}"#,
            r#"{"00081030":{"vr":"LO"}}"#,
            r#"{"00081030":{"vr":"LO","Value":[null,"x"]}}"#,
        );
        // Not an LT of spaces, which no rule empties.
        assert!(
            cmp(
                r#"{"00104000":{"vr":"LT","Value":["   "]}}"#,
                r#"{"00104000":{"vr":"LT"}}"#,
                Corrections::None
            )
            .is_err()
        );
    }

    #[test]
    fn a_person_name_group_that_is_no_string_is_a_difference() {
        let ours = r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A","Ideographic":1}]}}"#;
        let theirs = r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"A"}]}}"#;
        assert!(cmp(ours, theirs, Corrections::None).is_err());
        assert!(cmp(theirs, ours, Corrections::None).is_err());
        assert!(cmp(ours, ours, Corrections::None).is_err());
    }

    #[test]
    fn the_items_of_a_un_sequence_are_in_implicit_vr() {
        // In Explicit VR, a UN of undefined length holding items (PS3.5 §6.2.2): its items are
        // Implicit VR, where LUT Data (0028,3006), "US or OW", may resolve to either.
        let ours = r#"{"20019000":{"vr":"SQ","Value":[{"00283006":{"vr":"US","Value":[0]}}]}}"#;
        let theirs =
            r#"{"20019000":{"vr":"SQ","Value":[{"00283006":{"vr":"OW","InlineBinary":"AAA="}}]}}"#;
        let compare = |vr: Vr| {
            let mut item = Dataset::new();
            item.insert(DataElement::bytes(tags::LUT_DATA, Vr::Us, vec![0, 0]));
            let mut sequence = DataElement::sequence(Tag::new(0x2001, 0x9000), vec![item]);
            sequence.vr = vr;
            let mut set = Dataset::new();
            set.insert(sequence);
            compare_set(
                &object(ours),
                &object(theirs),
                GOOD,
                Some(&set),
                &mut Vec::new(),
            )
        };
        compare(Vr::Un).expect("the items are in Implicit VR");
        assert!(
            compare(Vr::Sq).is_err(),
            "the items of an SQ are in Explicit VR"
        );
    }

    #[test]
    fn an_element_of_several_dictionary_vrs_is_compared_by_its_bytes() {
        // (0028,0106) is "US or SS".
        implicit_rule(
            r#"{"00280106":{"vr":"US","Value":[65535]}}"#,
            r#"{"00280106":{"vr":"SS","Value":[-1]}}"#,
            r#"{"00280106":{"vr":"SS","Value":[-2]}}"#,
        );
        // (0028,3006) LUT Data is "US or OW": numbers against InlineBinary.
        implicit_rule(
            r#"{"00283010":{"vr":"SQ","Value":[{"00283006":{"vr":"US","Value":[1,258]}}]}}"#,
            r#"{"00283010":{"vr":"SQ","Value":[{"00283006":{"vr":"OW","InlineBinary":"AQACAQ=="}}]}}"#,
            r#"{"00283010":{"vr":"SQ","Value":[{"00283006":{"vr":"OW","InlineBinary":"AQACAg=="}}]}}"#,
        );
        // (5004,3000) Curve Data, a repeating group, is "OB or OW".
        implicit_rule(
            r#"{"50043000":{"vr":"OB","InlineBinary":"AQID"}}"#,
            r#"{"50043000":{"vr":"OW","InlineBinary":"AQID"}}"#,
            r#"{"50043000":{"vr":"OW","InlineBinary":"AQIE"}}"#,
        );
        // A VR the dictionary does not list for the element is a difference.
        assert!(
            cmp_implicit(
                r#"{"00280106":{"vr":"US","Value":[1]}}"#,
                r#"{"00280106":{"vr":"UL","Value":[1]}}"#,
            )
            .is_err()
        );
    }

    #[test]
    fn dcmtk_corrections_are_allowed_for_bad_files_only() {
        // A UID with a space, and an odd-length value DCMTK pads by a zero byte.
        let ours = r#"{"00080018":{"vr":"UI","Value":["1.2 3"]},"00091001":{"vr":"UN","InlineBinary":"AQID"}}"#;
        let theirs = r#"{"00080018":{"vr":"UI","Value":["1.23"]},"00091001":{"vr":"UN","InlineBinary":"AQIDAA=="}}"#;
        cmp(ours, theirs, Corrections::Allowed).expect("corrected");
        assert!(cmp(ours, theirs, Corrections::None).is_err());
        // The padding is one zero byte, never another.
        let theirs = theirs.replace("AQIDAA==", "AQIDAQ==");
        assert!(cmp(ours, &theirs, Corrections::Allowed).is_err());
    }

    #[test]
    fn base64_decodes_with_padding_and_rejects_the_rest() {
        assert_eq!(base64(""), Some(vec![]));
        assert_eq!(base64("AQ=="), Some(vec![1]));
        assert_eq!(base64("AQI="), Some(vec![1, 2]));
        assert_eq!(base64("AQID"), Some(vec![1, 2, 3]));
        assert_eq!(base64("+/8="), Some(vec![0xFB, 0xFF]));
        for bad in ["AQ", "AQ==AQID", "A===", "AQ*D"] {
            assert_eq!(base64(bad), None, "{bad}");
        }
        let empty = serde_json::json!({"vr": "OB", "InlineBinary": ""});
        assert_eq!(content(Vr::Ob, &empty, Side::Dcmtk), Some(Content::Empty));
        assert_eq!(content(Vr::Ob, &empty, Side::Ours), None);
    }

    /// A Part-10 file in JPEG Baseline: encapsulated Pixel Data, Data Set Trailing Padding after.
    fn jpeg_file() -> Vec<u8> {
        use dcmkit_dictionary::uids;
        use dcmkit_encoding::TransferSyntax;
        use dcmkit_object::{DicomFile, EncapsulatedPixelData, FileMeta};
        use dcmkit_parser::{WriteOptions, write_file};

        let mut set = Dataset::new();
        set.insert(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        set.insert(DataElement::bytes(
            tags::SOP_INSTANCE_UID,
            Vr::Ui,
            b"1.2.3.4\0".to_vec(),
        ));
        set.insert(DataElement::bytes(tags::ROWS, Vr::Us, vec![0x00, 0x02]));
        set.insert(DataElement::encapsulated_pixel_data(
            EncapsulatedPixelData::new(vec![], vec![vec![0xFF, 0xD8, 0xFF, 0xD9]]),
        ));
        set.insert(DataElement::bytes(
            tags::DATA_SET_TRAILING_PADDING,
            Vr::Ob,
            vec![0; 4],
        ));
        let syntax = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT).expect("known");
        let file = DicomFile::new(FileMeta::default(), set);
        write_file(&file, syntax, WriteOptions::new()).expect("writes")
    }

    /// Where the tag (7FE0,0010) is in `bytes`, little endian.
    fn pixel_data_at(bytes: &[u8]) -> Option<usize> {
        bytes.windows(4).position(|w| w == [0xE0, 0x7F, 0x10, 0x00])
    }

    #[test]
    fn a_file_is_cut_where_its_encapsulated_pixel_data_starts() {
        use dcmkit_parser::read_file;

        let bytes = jpeg_file();
        let file = read_file(&bytes).expect("reads");
        assert!(super::encapsulated_pixel_data(&file.dataset));

        let (offset, removed) = super::cut(&bytes, &file).expect("cuts");
        assert_eq!(pixel_data_at(&bytes), Some(offset));
        assert_eq!(removed, [tags::PIXEL_DATA, tags::DATA_SET_TRAILING_PADDING]);
        // What is left reads without them.
        let left = read_file(&bytes[..offset]).expect("reads");
        assert_eq!(left.dataset.get(tags::ROWS), file.dataset.get(tags::ROWS));
        assert!(left.dataset.get(tags::PIXEL_DATA).is_none());
    }

    #[test]
    fn a_bare_data_set_read_raw_is_cut_from_its_start() {
        use dcmkit_encoding::TransferSyntax;
        use dcmkit_object::Origin;
        use dcmkit_parser::{ReadOptions, read_file_with};

        // The File Meta group and the data set, without File Preamble and `DICM` magic.
        let part10 = jpeg_file();
        let bytes = &part10[132..];
        let file = read_file_with(bytes, ReadOptions::new().with_allow_raw(true)).expect("reads");
        assert!(matches!(
            file.origin,
            Origin::Raw {
                meta_group: true,
                ..
            }
        ));
        let (offset, removed) = super::cut(bytes, &file).expect("cuts");
        assert_eq!(pixel_data_at(bytes), Some(offset));
        assert_eq!(removed, [tags::PIXEL_DATA, tags::DATA_SET_TRAILING_PADDING]);

        // A File Meta group encoded otherwise than the data set is not walked.
        let mut mismatched = file.clone();
        mismatched.origin = Origin::Raw {
            inferred: TransferSyntax::ImplicitVrLittleEndian,
            meta_group: true,
            transfer_syntax_declared: true,
        };
        let err = super::cut(bytes, &mismatched).expect_err("no walk");
        assert!(err.contains("encoded otherwise"), "{err}");
    }

    #[test]
    fn a_refusal_is_read_off_dcm2jsons_error() {
        // DCMTK 3.7.0's stderr, `-ll error`, on two corpus files.
        let stderr = "E: dcm2json: SpecificCharacterSet (0008,0005) element absent (at all levels \
                      of the data set) but extended characters used in file: C:/corpus/66c9b6\n";
        assert_eq!(
            refusal(stderr, "C:/corpus/66c9b6", Some(80)),
            "SpecificCharacterSet (0008,0005) element absent (at all levels of the data set) but \
             extended characters used in file"
        );
        let stderr = "F: Illegal parameter: x.dcm\n";
        assert_eq!(refusal(stderr, "x.dcm", Some(81)), "Illegal parameter");
        assert_eq!(refusal("", "x.dcm", Some(1)), "exit status 1: ");
    }

    #[test]
    fn a_refusal_is_exempt_only_where_its_condition_holds() {
        let refused = |reason: &str| Converted::Refused(reason.to_owned());
        let charset = refused("Cannot select source character set: value 'ISO IR 100'");
        let undeclared = refused("SpecificCharacterSet (0008,0005) element absent (at all levels)");

        let mut ascii = Dataset::new();
        ascii.insert(DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"DOE".to_vec(),
        ));
        let mut latin = Dataset::new();
        latin.insert(DataElement::bytes(
            tags::PATIENT_NAME,
            Vr::Pn,
            b"D\xD6E".to_vec(),
        ));
        let json = |set: &Dataset<'_>| {
            let text = Json::dataset(set).to_json().expect("encodes");
            serde_json::from_str::<Map<String, JsonValue>>(&text).expect("an object")
        };

        // A character set DCMTK does not convert from: only for ASCII text.
        assert!(matches!(
            compare_converted(&json(&ascii), &charset, &ascii, GOOD),
            Outcome::Exempt(e, _) if *e == UNSUPPORTED_CHARACTER_SET
        ));
        let Outcome::Differs(diff) = compare_converted(&json(&latin), &charset, &latin, GOOD)
        else {
            panic!("text beyond ASCII is excused");
        };
        assert!(diff.contains("condition does not hold"), "{diff}");

        // No character set declared, bytes beyond it: only where we write the value as UN.
        assert!(matches!(
            compare_converted(&json(&latin), &undeclared, &latin, GOOD),
            Outcome::Exempt(e, _) if *e == UNDECLARED_CHARACTER_SET
        ));
        assert!(matches!(
            compare_converted(&json(&ascii), &undeclared, &ascii, GOOD),
            Outcome::Differs(_)
        ));
        // At any depth.
        let mut nested = Dataset::new();
        nested.insert(DataElement::sequence(
            tags::REFERENCED_IMAGE_SEQUENCE,
            vec![latin.clone()],
        ));
        assert!(matches!(
            compare_converted(&json(&nested), &undeclared, &nested, GOOD),
            Outcome::Exempt(..)
        ));

        // Any other reason is a difference.
        assert!(matches!(
            compare_converted(&json(&ascii), &refused("Illegal parameter"), &ascii, GOOD),
            Outcome::Differs(_)
        ));
    }
}
