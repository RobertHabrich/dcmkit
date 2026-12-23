//! The DICOM JSON Model both ways (REQ-OBJ-0013, REQ-OBJ-0015): a file's data set is encoded
//! leniently and [lossless](Json::lossless), decoded back, and compared element by element, and
//! the decoded data set must encode to the same text again. Each text is decoded from the text
//! and read from an `io::Read`, which must come to the same.
//!
//! The lossless trip is the one `expect.json` states. Lossless, text that does not decode in its
//! character set (`InvalidText`, `UnsupportedCharacterSet`) and a binary value of partial length
//! (`LengthNotMultiple`) are `InlineBinary` under their own VR, and come back byte for byte. What
//! it still cannot carry is exempt: an element whose value the strict encoding refuses as of a
//! kind its VR cannot hold (`VrMismatch`). Such an element must come back under its tag, with
//! whatever value; and if the decoding fails on one, the trip is checked again without the
//! exempt elements. Which of these a file comes to is its [`Outcome`], which the manifest's
//! `expect.json` must state for every file with an exempt element.
//!
//! The default encoding is checked too, whatever `expect.json` says: it writes the elements of
//! those three reasons as `UN` with their value field as `InlineBinary` (PS3.18 §F.2.2), so the
//! decoding must succeed, each of them must come back under its tag as UN (or its own VR) with
//! the same value field, the other elements as in the lossless trip (`VrMismatch` exempt
//! alike), and the decoded data set must encode to the same text again. Where the decoding fails
//! on a `VrMismatch` element, the lossless trip has failed on it too, and reports it.
//!
//! Elements are the same when their tags and VRs are (a UN read as a sequence comes back as SQ)
//! and their values are as the model carries them: string values split, without padding, AE,
//! CS, LO and SH without leading spaces, DS and IS numbers by their digits; FL and FD bit for bit
//! but for which NaN; everything else byte for byte. Trailing NULs and PN depend on the trip.
//! The lossless one promises a text value with a trailing NUL, and PN, byte for byte, so their
//! values are compared so, their padding aside. By default, a NUL that ends a value of a VR other
//! than UI goes with the spaces around it, and the `Value` form (PS3.18 §F.2.2) carries the
//! non-empty component groups of a value, so each component is compared without its leading and
//! trailing spaces, which PS3.5 Table 6.2-1 (PN) considers insignificant (`A =B` is `A=B`,
//! `A ^ B` is `A^B`), a group of component delimiters `^` alone is empty (PS3.5 §7.4.1), the
//! empty groups at the end go with their delimiters (PS3.5 §6.2), and a value of empty groups
//! alone is an empty value.

use dcmkit::core::{CharacterRepertoire, Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::object::json::{DecodeError, Json, JsonDecoder, JsonError, Reason};
use dcmkit::object::{
    DataElement, Dataset, TagPath, Value, parse_decimal_string, parse_integer_string, split_values,
};

/// What the trip of one data set came to.
#[derive(Default)]
pub struct Findings {
    /// What is wrong, whatever the outcome.
    pub problems: Vec<String>,
    /// The exempt elements, each as `path tag: reason`.
    pub exempt: Vec<String>,
    /// The decoding failed on an exempt element: the error.
    pub failed_on_exempt: Option<String>,
}

/// How a trip went, as `expect.json` states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Every element came back (no `json` key).
    Exact,
    /// Every element came back, the values of the exempt ones aside (`json = { lossy = … }`).
    Lossy,
    /// The decoding failed on an exempt element; without them the trip holds
    /// (`json = { skip = … }`).
    Skip,
}

impl Findings {
    pub fn outcome(&self) -> Outcome {
        if self.failed_on_exempt.is_some() {
            Outcome::Skip
        } else if self.exempt.is_empty() {
            Outcome::Exact
        } else {
            Outcome::Lossy
        }
    }

    /// The outcome as the report prints it, with what it is about.
    pub fn describe(&self) -> String {
        match self.outcome() {
            Outcome::Exact => "exact".to_owned(),
            Outcome::Lossy => format!("lossy: {}", self.exempt.join("; ")),
            Outcome::Skip => format!(
                "skip: {} (lossy: {})",
                self.failed_on_exempt.as_deref().unwrap_or_default(),
                self.exempt.join("; ")
            ),
        }
    }
}

/// An element by the path to its item and its tag.
type At = (Vec<(Tag, usize)>, Tag);

/// Takes `set` through the DICOM JSON Model and back, lossless and by default.
pub fn run(set: &Dataset<'_>) -> Findings {
    // Covers: REQ-OBJ-0013, REQ-OBJ-0015
    let mut findings = Findings::default();
    let mut lost = Vec::new();
    collect_exempt(set, &mut Vec::new(), None, &mut lost);
    let (mismatched, inline): (Vec<Lost>, Vec<Lost>) = lost
        .into_iter()
        .partition(|(_, _, reason)| *reason == Reason::VrMismatch);
    findings.exempt = mismatched
        .iter()
        .map(|(path, tag, reason)| {
            let steps: String = path.iter().map(|(t, i)| format!("{t}[{i}] > ")).collect();
            format!("{steps}{tag}: {reason:?}")
        })
        .collect();
    let exempt: Vec<At> = mismatched
        .into_iter()
        .map(|(path, tag, _)| (path, tag))
        .collect();
    let inline: Vec<At> = inline
        .into_iter()
        .map(|(path, tag, _)| (path, tag))
        .collect();

    findings
        .problems
        .extend(default_mode(set, &inline, &exempt));

    let text = match encode(set, Mode::Lossless) {
        Ok(text) => text,
        Err(problem) => {
            findings.problems.push(problem);
            return findings;
        }
    };
    match decode(&text, &mut findings.problems) {
        Ok(decoded) => {
            findings
                .problems
                .extend(compare(Mode::Lossless, set, &decoded, &exempt, &mut Vec::new()).err());
            findings
                .problems
                .extend(fixpoint(&decoded, &text, Mode::Lossless));
        }
        Err(error) => {
            if !on_exempt(&error, &exempt) {
                findings
                    .problems
                    .push(format!("DICOM JSON decoding: {error}"));
                return findings;
            }
            findings.failed_on_exempt = Some(error.to_string());
            // The rest must make the trip.
            let mut clean = set.clone();
            for (path, tag) in &exempt {
                if let Some(item) = clean.path_mut(path) {
                    item.remove(*tag);
                }
            }
            let text = match encode(&clean, Mode::Lossless) {
                Ok(text) => text,
                Err(problem) => {
                    findings.problems.push(problem);
                    return findings;
                }
            };
            match decode(&text, &mut findings.problems) {
                Ok(decoded) => {
                    findings.problems.extend(
                        compare(Mode::Lossless, &clean, &decoded, &[], &mut Vec::new()).err(),
                    );
                    findings
                        .problems
                        .extend(fixpoint(&decoded, &text, Mode::Lossless));
                }
                Err(error) => findings.problems.push(format!(
                    "DICOM JSON decoding without the exempt elements: {error}"
                )),
            }
        }
    }
    findings
}

/// The default encoding's trip: `inline` are the elements it writes as UN with `InlineBinary`,
/// `exempt` those of a kind their VR cannot hold.
fn default_mode(set: &Dataset<'_>, inline: &[At], exempt: &[At]) -> Vec<String> {
    let text = match encode(set, Mode::Default) {
        Ok(text) => text,
        Err(problem) => return vec![problem],
    };
    let mut problems = Vec::new();
    let decoded = match decode(&text, &mut problems) {
        Ok(decoded) => decoded,
        // The lossless trip fails on it too, and reports it.
        Err(error) if on_exempt(&error, exempt) => return problems,
        Err(error) => {
            problems.push(format!("DICOM JSON (default) decoding: {error}"));
            return problems;
        }
    };
    let both: Vec<At> = inline.iter().chain(exempt).cloned().collect();
    problems.extend(
        compare(Mode::Default, set, &decoded, &both, &mut Vec::new())
            .err()
            .map(|problem| problem.replacen("DICOM JSON:", "DICOM JSON (default):", 1)),
    );
    for (path, tag) in inline {
        let at = TagPath::from_element_path(path, *tag);
        let (Some(original), Some(back)) = (set.get_path(&at), decoded.get_path(&at)) else {
            // The comparison has reported the missing tag.
            continue;
        };
        if (back.vr != Vr::Un && back.vr != original.vr)
            || back.value_bytes() != original.value_bytes()
        {
            let steps: String = path.iter().map(|(t, i)| format!("{t}[{i}] > ")).collect();
            problems.push(format!(
                "DICOM JSON (default): {steps}{tag} {} came back as {} with {} bytes, not as UN \
                 with its value field",
                original.vr,
                back.vr,
                back.value_bytes().map_or(0, <[u8]>::len)
            ));
        }
    }
    problems.extend(
        fixpoint(&decoded, &text, Mode::Default)
            .map(|problem| problem.replacen("DICOM JSON:", "DICOM JSON (default):", 1)),
    );
    problems
}

/// Decodes `text`, and checks that [reading](JsonDecoder::read_dataset) it from an `io::Read`
/// decodes it the same, or fails the same, adding a problem to `problems` if not.
fn decode(text: &str, problems: &mut Vec<String>) -> Result<Dataset<'static>, DecodeError> {
    let decoded = JsonDecoder::new().dataset(text);
    let read = JsonDecoder::new().read_dataset(text.as_bytes());
    let same = match (&decoded, &read) {
        (Ok(decoded), Ok(read)) => decoded == read,
        (Err(decoded), Err(read)) => format!("{decoded:?}") == format!("{read:?}"),
        _ => false,
    };
    if !same {
        let describe = |result: &Result<Dataset<'static>, DecodeError>| match result {
            Ok(_) => "a data set".to_owned(),
            Err(error) => error.to_string(),
        };
        problems.push(format!(
            "DICOM JSON: read from an io::Read, the text decodes to {} instead of {}",
            describe(&read),
            describe(&decoded)
        ));
    }
    decoded
}

/// Which encoding a trip takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// [`Json::dataset`] as it is.
    Default,
    /// With [`Json::lossless`].
    Lossless,
}

impl Mode {
    fn json<'a>(self, set: &'a Dataset<'a>) -> Json<'a> {
        match self {
            Self::Default => Json::dataset(set),
            Self::Lossless => Json::dataset(set).lossless(),
        }
    }
}

/// The lenient encoding in `mode`, which must succeed and give a JSON object.
fn encode(set: &Dataset<'_>, mode: Mode) -> Result<String, String> {
    match mode.json(set).to_json() {
        Ok(text) if text.starts_with('{') && text.ends_with('}') => Ok(text),
        Ok(text) => Err(format!(
            "DICOM JSON: not a JSON object: {}",
            text.chars().take(80).collect::<String>()
        )),
        Err(e) => Err(format!("DICOM JSON: {e}")),
    }
}

/// Whether the decoded data set encodes to `text` again in `mode`.
fn fixpoint(decoded: &Dataset<'_>, text: &str, mode: Mode) -> Option<String> {
    match mode.json(decoded).to_json() {
        Ok(again) if again == text => None,
        Ok(again) => {
            let at = again
                .bytes()
                .zip(text.bytes())
                .position(|(a, b)| a != b)
                .unwrap_or(again.len().min(text.len()));
            let context = |s: &str| {
                s.get(at.saturating_sub(40)..)
                    .unwrap_or("")
                    .chars()
                    .take(100)
                    .collect::<String>()
            };
            Some(format!(
                "DICOM JSON: the decoded data set encodes differently, at byte {at}: {} instead of {}",
                context(&again),
                context(text)
            ))
        }
        Err(e) => Some(format!(
            "DICOM JSON: the decoded data set does not encode: {e}"
        )),
    }
}

/// Whether the decoding failed on an exempt element.
fn on_exempt(error: &DecodeError, exempt: &[At]) -> bool {
    match error {
        DecodeError::Invalid {
            path,
            tag: Some(tag),
            ..
        } => exempt.iter().any(|(p, t)| p == path && t == tag),
        _ => false,
    }
}

/// An element the `Value` form loses data of: the path to its item, its tag, and why.
type Lost = (Vec<(Tag, usize)>, Tag, Reason);

/// Collects the `(path, tag, reason)` of each element of `set` (at `path`) the `Value` form
/// cannot carry. `charset` is the Specific Character Set (0008,0005) element in force there.
fn collect_exempt<'s>(
    set: &'s Dataset<'s>,
    path: &mut Vec<(Tag, usize)>,
    charset: Option<&'s DataElement<'s>>,
    exempt: &mut Vec<Lost>,
) {
    let own = set
        .get(tags::SPECIFIC_CHARACTER_SET)
        .filter(|element| element.value_bytes().is_some());
    let charset = own.or(charset);
    for element in set.iter().filter(|e| !e.tag.is_group_length()) {
        match &element.value {
            Value::Sequence(items) if matches!(element.vr, Vr::Sq | Vr::Un) => {
                for (index, item) in items.iter().enumerate() {
                    path.push((element.tag, index));
                    collect_exempt(item, path, charset, exempt);
                    path.pop();
                }
            }
            _ => {
                if let Some(reason) = lossy(element, charset) {
                    exempt.push((path.clone(), element.tag, reason));
                }
            }
        }
    }
}

/// Why the strict encoding refuses `element`, under the Specific Character Set `charset`, if it
/// does for a reason the `Value` form loses data over.
fn lossy(element: &DataElement<'_>, charset: Option<&DataElement<'_>>) -> Option<Reason> {
    let mut alone = Dataset::new();
    if let Some(charset) = charset {
        alone.insert(charset.clone());
    }
    alone.insert(element.clone());
    match Json::dataset(&alone).strict().to_json() {
        Err(JsonError::Value { tag, reason, .. })
            if tag == element.tag
                && matches!(
                    reason,
                    Reason::InvalidText { .. }
                        | Reason::UnsupportedCharacterSet { .. }
                        | Reason::LengthNotMultiple { .. }
                        | Reason::VrMismatch
                ) =>
        {
            Some(reason)
        }
        _ => None,
    }
}

/// Checks that `decoded` holds the elements of `original` (at `path`) as the model carries them
/// in `mode`, the values of the `exempt` ones aside.
fn compare(
    mode: Mode,
    original: &Dataset<'_>,
    decoded: &Dataset<'_>,
    exempt: &[At],
    path: &mut Vec<(Tag, usize)>,
) -> Result<(), String> {
    let expected: Vec<&DataElement<'_>> = original
        .iter()
        .filter(|element| !element.tag.is_group_length())
        .collect();
    let got: Vec<&DataElement<'_>> = decoded.iter().collect();
    let where_ = |path: &[(Tag, usize)]| {
        path.iter()
            .map(|(tag, index)| format!("{tag}[{index}] > "))
            .collect::<String>()
    };
    let tags = |elements: &[&DataElement<'_>]| elements.iter().map(|e| e.tag).collect::<Vec<_>>();
    if tags(&expected) != tags(&got) {
        return Err(format!(
            "DICOM JSON: {}the tags {:?} came back as {:?}",
            where_(path),
            tags(&expected),
            tags(&got)
        ));
    }
    for (a, b) in expected.into_iter().zip(got) {
        if exempt.iter().any(|(p, t)| p == path && *t == a.tag) {
            continue;
        }
        let same = match (&a.value, &b.value) {
            (Value::Sequence(x), Value::Sequence(y)) => {
                if b.vr != Vr::Sq || x.len() != y.len() {
                    false
                } else {
                    for (index, (x, y)) in x.iter().zip(y).enumerate() {
                        path.push((a.tag, index));
                        compare(mode, x, y, exempt, path)?;
                        path.pop();
                    }
                    true
                }
            }
            (Value::Encapsulated(x), Value::Encapsulated(y)) => a.vr == b.vr && x == y,
            (Value::Bytes(x), Value::Bytes(y)) => a.vr == b.vr && same_field(mode, a.vr, x, y),
            // `InlineBinary` is the value field either way: a defined-length Pixel Data that
            // holds an item stream (not conformant, PS3.5 §A.4) comes back encapsulated.
            (Value::Bytes(x), Value::Encapsulated(y)) => a.vr == b.vr && **x == item_stream(y),
            _ => false,
        };
        if !same {
            let show = |e: &DataElement<'_>| {
                format!("{} {:?}", e.vr, e.value)
                    .chars()
                    .take(200)
                    .collect::<String>()
            };
            return Err(format!(
                "DICOM JSON: {}{} {} came back as {}",
                where_(path),
                a.tag,
                show(a),
                show(b)
            ));
        }
    }
    Ok(())
}

/// Whether two value fields of `vr` hold the same values as the model carries them in `mode`.
fn same_field(mode: Mode, vr: Vr, original: &[u8], decoded: &[u8]) -> bool {
    if vr.repertoire() != CharacterRepertoire::NotApplicable {
        return text_values(mode, vr, original) == text_values(mode, vr, decoded);
    }
    let size = match vr {
        Vr::Fl => 4,
        Vr::Fd => 8,
        _ => return original == decoded,
    };
    let is_nan = |chunk: &[u8]| match chunk {
        [a, b, c, d] => f32::from_le_bytes([*a, *b, *c, *d]).is_nan(),
        _ => <[u8; 8]>::try_from(chunk).is_ok_and(|bytes| f64::from_le_bytes(bytes).is_nan()),
    };
    original.len() == decoded.len()
        && original
            .chunks(size)
            .zip(decoded.chunks(size))
            .all(|(a, b)| a == b || (is_nan(a) && is_nan(b)))
}

/// The values of a string VR's field as the model carries them in `mode`; none if all are empty.
fn text_values(mode: Mode, vr: Vr, bytes: &[u8]) -> Vec<Vec<u8>> {
    let values: Vec<Vec<u8>> = split_values(vr, bytes)
        .unwrap_or_default()
        .into_iter()
        .map(|mut value| {
            // By default, trailing NULs and the spaces around them go too, but in UI; lossless
            // keeps them, writing their field whole. Trimmed on the bytes, not the decoded text:
            // a NUL before a trailing ISO 2022 escape sequence, which the encoder drops, stays
            // here, so such a value fails the trip falsely, never passes it falsely.
            while mode == Mode::Default
                && vr != Vr::Ui
                && let [rest @ .., b' ' | 0] = value
            {
                value = rest;
            }
            let name: Vec<u8>;
            let value = match vr {
                Vr::Ae | Vr::Cs | Vr::Lo | Vr::Sh => {
                    let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
                    &value[start..]
                }
                Vr::Ds | Vr::Is => trim_spaces(value),
                // Lossless, PN comes back byte for byte, its padding aside.
                Vr::Pn => match mode {
                    Mode::Lossless => value,
                    Mode::Default => {
                        name = name_groups(value);
                        name.as_slice()
                    }
                },
                _ => value,
            };
            let text = std::str::from_utf8(value).ok();
            match (vr, text) {
                (Vr::Ds, Some(text)) if parse_decimal_string(text).is_ok() => {
                    canonical_decimal(text).into_bytes()
                }
                (Vr::Is, Some(text)) => match parse_integer_string(text) {
                    Ok(number) => number.to_string().into_bytes(),
                    Err(_) => value.to_vec(),
                },
                _ => value.to_vec(),
            }
        })
        .collect();
    if values.iter().all(Vec::is_empty) {
        Vec::new()
    } else {
        values
    }
}

/// The PN value `value` as the `Value` form carries it (PS3.18 §F.2.2): its non-empty component
/// groups, split at the first two delimiters `=` (beyond them `=` is text of the phonetic
/// group), joined by `=` up to the last non-empty one. Each component goes without its leading
/// and trailing spaces, which PS3.5 Table 6.2-1 (PN) considers insignificant; the spaces inside
/// it stay (`A B^C`). A group of component delimiters `^` (and spaces) alone is empty
/// (PS3.5 §7.4.1), and the empty groups at the end go with their delimiters (PS3.5 §6.2), so a
/// value of empty groups alone is empty.
fn name_groups(value: &[u8]) -> Vec<u8> {
    let mut groups: Vec<Vec<u8>> = value
        .splitn(3, |&b| b == b'=')
        .map(|group| {
            let group = group
                .split(|&b| b == b'^')
                .map(trim_spaces)
                .collect::<Vec<_>>()
                .join(&b'^');
            if group.iter().all(|&b| b == b'^') {
                Vec::new()
            } else {
                group
            }
        })
        .collect();
    while groups.last().is_some_and(|group| group.is_empty()) {
        groups.pop();
    }
    groups.join(&b'=')
}

/// `value` without leading and trailing spaces (not the other whitespace).
fn trim_spaces(value: &[u8]) -> &[u8] {
    let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|&b| b != b' ')
        .map_or(start, |i| i + 1);
    &value[start..end]
}

/// A valid Decimal String with the digits it has, as a JSON number writes them: no `+`, no
/// leading zeros, a `0` before a bare fraction, no `.` without digits after it.
fn canonical_decimal(text: &str) -> String {
    let (sign, unsigned) = match text.as_bytes().first() {
        Some(b'-') => ("-", &text[1..]),
        Some(b'+') => ("", &text[1..]),
        _ => ("", text),
    };
    let (mantissa, exponent) = unsigned
        .find(['e', 'E'])
        .map_or((unsigned, ""), |at| unsigned.split_at(at));
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let integer = integer.trim_start_matches('0');
    let integer = if integer.is_empty() { "0" } else { integer };
    let point = if fraction.is_empty() { "" } else { "." };
    format!("{sign}{integer}{point}{fraction}{exponent}")
}

/// The value field of encapsulated Pixel Data (PS3.5 Annex A.4): the Basic Offset Table item,
/// an item per fragment, and the Sequence Delimitation Item.
fn item_stream(data: &dcmkit::object::EncapsulatedPixelData<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut item = |tag: Tag, content: &[u8]| {
        bytes.extend_from_slice(&tag.group.to_le_bytes());
        bytes.extend_from_slice(&tag.element.to_le_bytes());
        let length = u32::try_from(content.len()).unwrap_or(u32::MAX);
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.extend_from_slice(content);
    };
    let table: Vec<u8> = data
        .offset_table
        .iter()
        .flat_map(|offset| offset.to_le_bytes())
        .collect();
    item(tags::ITEM, &table);
    for fragment in &data.fragments {
        item(tags::ITEM, fragment);
    }
    item(tags::SEQUENCE_DELIMITATION_ITEM, &[]);
    bytes
}

#[cfg(test)]
mod tests {
    use super::{Mode, same_field};
    use dcmkit::core::Vr;

    #[test]
    fn person_names_are_the_same_as_the_value_form_carries_them_by_default() {
        // Groups of component delimiters alone are empty (PS3.5 §7.4.1), the empty groups at
        // the end go with their delimiters (PS3.5 §6.2), a component's leading and trailing
        // spaces are insignificant (PS3.5 Table 6.2-1, PN), and so is a trailing NUL.
        for (original, decoded) in [
            (&b"^^^^"[..], &b""[..]),
            (b"^^", b""),
            (b"=", b""),
            (b" = ", b""),
            (b"^=^", b""),
            (b"^\\DOE", b"\\DOE"),
            (b"^=B", b"=B"),
            (b"A=^ ", b"A"),
            (b" ^ ^=B", b"=B"),
            (b"A^^", b"A^^"),
            (b"A^^=", b"A^^"),
            (b"DOE^J==", b"DOE^J"),
            (b"A=B=^=", b"A=B=^="),
            (b"A =B", b"A=B"),
            (b"A ^B =C ", b"A ^B=C"),
            (b"A  =  B", b"A=  B"),
            (b"A =^ =C", b"A==C"),
            (b"A=B=C=", b"A=B=C="),
            (b"DOE^J \\ =B", b"DOE^J\\=B"),
            (b" DOE ^ JOHN = YAMADA ^TARO", b"DOE^JOHN=YAMADA^TARO"),
            (b"A ^B", b"A^B"),
            (b" A= B", b"A=B"),
            (b"DOE^JOHN\0", b"DOE^JOHN"),
        ] {
            assert!(
                same_field(Mode::Default, Vr::Pn, original, decoded),
                "{original:?}"
            );
        }
        // A group with text keeps its delimiters, and the spaces inside its components; beyond
        // the second delimiter, `=` is text of the phonetic group.
        for (original, decoded) in [
            (&b"A^"[..], &b"A"[..]),
            (b"^A", b"A"),
            (b"^", b"A"),
            (b"A^^", b"A"),
            (b"A B^C", b"AB^C"),
            (b"A=B=C=", b"A=B=C"),
            (b"A\0B", b"AB"),
        ] {
            assert!(
                !same_field(Mode::Default, Vr::Pn, original, decoded),
                "{original:?}"
            );
        }
    }

    #[test]
    fn person_names_are_the_same_byte_for_byte_lossless() {
        // Only the padding at the end of a value goes (PS3.5 §6.2), and a field without values
        // has none.
        for (original, decoded) in [
            (&b"A=B "[..], &b"A=B"[..]),
            (b"A^^ ", b"A^^"),
            (b"", b""),
            (b"\\", b""),
            (b"A =B\\^ ", b"A =B\\^"),
        ] {
            assert!(
                same_field(Mode::Lossless, Vr::Pn, original, decoded),
                "{original:?}"
            );
        }
        // What the default trip may lose, the lossless one must keep.
        for (original, decoded) in [
            (&b"A =B"[..], &b"A=B"[..]),
            (b"A^^", b"A"),
            (b"A^^=", b"A^^"),
            (b"^^", b""),
            (b"^", b""),
            (b"=", b""),
            (b"^=B", b"=B"),
            (b"A=^", b"A"),
            (b"DOE^J==", b"DOE^J"),
            (b"^\\DOE", b"\\DOE"),
            (b" A", b"A"),
            (b"A ^B", b"A^B"),
            (b"DOE^JOHN\0", b"DOE^JOHN"),
        ] {
            assert!(
                !same_field(Mode::Lossless, Vr::Pn, original, decoded),
                "{original:?}"
            );
        }
    }

    #[test]
    fn leading_spaces_of_lo_and_sh_are_padding_and_trailing_nuls_by_default() {
        // PS3.5 Table 6.2-1 lets LO and SH be padded with leading spaces: gone in either trip.
        for vr in [Vr::Lo, Vr::Sh, Vr::Ae, Vr::Cs] {
            for mode in [Mode::Default, Mode::Lossless] {
                assert!(same_field(mode, vr, b"  A \\ B", b"A\\B"), "{vr:?}");
            }
        }
        assert!(!same_field(Mode::Default, Vr::Lt, b"  A", b"A"));
        // A trailing NUL of text other than UI, with the spaces around it, goes by default
        // only: lossless keeps it.
        for (vr, original, decoded) in [
            (Vr::Lo, &b"ACME \0"[..], &b"ACME"[..]),
            (Vr::Lo, b"A\0\\B\0", b"A\\B"),
            (Vr::Ds, b"10.00\0", b"10.00"),
            (Vr::Lt, b"TEXT\0", b"TEXT"),
        ] {
            assert!(
                same_field(Mode::Default, vr, original, decoded),
                "{original:?}"
            );
            assert!(
                !same_field(Mode::Lossless, vr, original, decoded),
                "{original:?}"
            );
        }
        assert!(!same_field(
            Mode::Default,
            Vr::Ui,
            b"1.2\0\\1.3",
            b"1.2\\1.3"
        ));
        assert!(!same_field(Mode::Default, Vr::Lo, b"A\0B", b"AB"));
    }
}
