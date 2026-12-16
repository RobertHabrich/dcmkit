//! Value formats per VR (REQ-VAL-0005; PS3.5 §6.2 Table 6.2-1, §6.1.2, §9.1).
//!
//! Every data element of the data set is checked, nested sequence items included, whatever the
//! IOD lists and whether there is one, by the VR it is encoded with, even where that is not the
//! dictionary's ([`Rule::VrMismatch`]): its value is what that VR says it is. Private data
//! elements are checked as well, by their encoded VR. Not checked: UN, the binary VRs and SQ,
//! whose values have no character format, and a value left unread by the parser (deferred). A
//! Private Creator Data Element (gggg,0010–00FF) encoded as UN is the exception: PS3.5 §6.2.2
//! says UN "shall not be used for Private Creator Data Elements (i.e., the VR is equal to LO)",
//! so its VR is known, and its value is checked as LO.
//!
//! The elements of a file's File Meta Information (PS3.10 §7.1) are checked alike by
//! [`check_meta`], for [`validate_file`](crate::validate_file), their findings in
//! [`Part::FileMeta`], under the Default Character Repertoire: the File Meta Information has no
//! Specific Character Set (0008,0005), an attribute of the data set's SOP Common Module (PS3.3
//! §C.12.1).
//!
//! Each value of a multi-valued element is checked on its own; an element gets at most one
//! finding per rule, about the first value that breaches it, with the number of others that do.
//!
//! - [`Rule::ValueTooLong`]: longer than Table 6.2-1 allows. AE, AS, CS, DA, DS, DT, IS, TM and
//!   UI in bytes; SH, LO, ST, LT and PN (per component group, the `=` that ends it included,
//!   §6.2.1.2) in characters, decoded under the Specific Character Set in effect (inherited
//!   into items, PS3.3 §C.12.1.1.2). A value's trailing spaces are padding and do not count,
//!   its leading spaces do. UC, UR and UT: no check, their length field bounds them.
//! - [`Rule::InvalidCharacter`]: a character outside the VR's repertoire. The VRs of the Default
//!   Character Repertoire (AE, AS, CS, DA, DS, DT, IS, TM, UI, UR) are checked on their bytes:
//!   a byte above 7FH or an ESC is outside all of them. Those that use the Specific Character
//!   Set (SH, LO, PN, UC, LT, ST, UT) are decoded under it first: a byte it does not define, or
//!   an ISO 2022 escape sequence to a set (0008,0005) does not declare (PS3.5 §6.1.2.4,
//!   §6.1.2.5.4), is one too; then a control character, of which LT, ST and UT allow TAB, LF,
//!   FF and CR.
//! - [`Rule::MalformedValue`]: not of the VR's grammar, checked once the length and characters
//!   are right. DA a date of the calendar (`YYYYMMDD`, [`Date`]); TM `HH[MM[SS[.F{1,6}]]]` in
//!   range ([`Time`]); DT `YYYY[MM[DD[HH[MM[SS[.F{1,6}]]]]]][&ZZXX]`, the offset within
//!   −1200..+1400 ([`DateTime`]); DS a fixed-point or floating-point number of ANSI X3.9; IS an
//!   integer of −2³¹..2³¹−1; AS `nnnD`, `nnnW`, `nnnM` or `nnnY`; UI numeric components of
//!   PS3.5 §9.1, each `0` or without a leading zero; PN at most three component groups and five
//!   components in each; AE not spaces alone; UR without a leading or embedded space, and each `%`
//!   followed by two hexadecimal digits (RFC 3986 §2.1). A DS or IS may have spaces before and
//!   after it.
//! - [`Rule::LegacyForm`], a warning by this validator's policy: a DA written `YYYY.MM.DD` or a TM
//!   `HH:MM[:SS[.F]]`, the forms of ACR-NEMA that Table 6.2-1 says are not compliant, and NULL
//!   padding at the end of a value field of a VR other than UI. The value is checked as if it
//!   were in the standard's form.
//! - [`Rule::ValueNotChecked`], information: a value of a VR that uses the Specific Character
//!   Set, which the library cannot decode; nothing else is checked of it. So is one with a byte
//!   outside the Default Character Repertoire, or an ESC, where Specific Character Set (0008,0005)
//!   is absent but may be unread: from a data set or item read in part ([`Dataset::unread_from`],
//!   and at the top level [`ValidateOptions::stopped_before`](crate::ValidateOptions)), or from
//!   the one an item would inherit it from. The set that would decode it is not known.
//!
//! The DA, TM and DT grammars are those of [`Date`], [`Time`] and [`DateTime`] of
//! `dcmkit-object`, the IS range that of [`parse_integer_string`]. The DS grammar is checked here:
//! [`parse_decimal_string`](dcmkit_object::parse_decimal_string) measures its length without the
//! spaces around the number, and Table 6.2-1 counts the bytes of the value. The UI grammar is
//! checked here too: [`Uid`](dcmkit_core::Uid) also requires the first component to be 0, 1 or 2,
//! which §9.1 does not state.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use dcmkit_core::{CharacterRepertoire, Tag, ValueLength, Vr};
use dcmkit_dictionary::tags;
use dcmkit_object::{
    DataElement, Dataset, Date, DateTime, SpecificCharacterSet, Time, Value, ValueError,
    parse_integer_string, split_values,
};

use crate::collect::Collector;
use crate::finding::{Finding, Part, Rule};
use crate::unread;
use dcmkit_object::{PathStep, TagPath};

/// How deep in sequence items the walk goes; as the presence checks do
/// ([`presence`](crate::presence)): items nested deeper are not checked.
const MAX_DEPTH: usize = 256;

/// How much of a value a message shows, in bytes or characters.
const SHOWN: usize = 64;

/// Collects the findings about value formats in `dataset`, nested items included, until `found`
/// is full.
pub(crate) fn check(dataset: &Dataset<'_>, found: &mut Collector<'_>) {
    let mut walk = Walk {
        found,
        path: Vec::new(),
        part: Part::Dataset,
    };
    walk.dataset(dataset, Some(SpecificCharacterSet::Default));
}

/// Collects the findings about value formats in `meta`, the elements of a file's File Meta
/// Information, until `found` is full: in [`Part::FileMeta`], under the Default Character
/// Repertoire.
pub(crate) fn check_meta(meta: &Dataset<'_>, found: &mut Collector<'_>) {
    let mut walk = Walk {
        found,
        path: Vec::new(),
        part: Part::FileMeta,
    };
    walk.dataset(meta, Some(SpecificCharacterSet::Default));
}

/// The walk over a data set's tree of items.
struct Walk<'f, 'c> {
    found: &'f mut Collector<'c>,
    /// The items the walk is in, outermost first.
    path: Vec<PathStep>,
    /// The part of the file the walk is in.
    part: Part,
}

impl Walk<'_, '_> {
    /// Checks every element of `dataset`, the item `self.path` leads to, and its items. `outer` is
    /// the character set of the data set or item around it, as [`character_set`](Self::character_set)
    /// gives it.
    fn dataset(&mut self, dataset: &Dataset<'_>, outer: Option<SpecificCharacterSet>) {
        let charset = self.character_set(dataset, outer);
        for element in dataset {
            if self.found.is_truncated() {
                return;
            }
            self.element(element, charset);
            let Some(items) = element.items() else {
                continue;
            };
            if self.path.len() >= MAX_DEPTH {
                continue;
            }
            for (index, item) in items.iter().enumerate() {
                if self.found.is_truncated() {
                    return;
                }
                self.path.push(PathStep::item(element.tag, index));
                self.dataset(item, charset);
                self.path.pop();
            }
        }
    }

    /// The character set of the text in `dataset`, the item `self.path` leads to, in a data set or
    /// item whose own is `outer`; `None` where it is not known, since (0008,0005) may be unread.
    fn character_set(
        &self,
        dataset: &Dataset<'_>,
        outer: Option<SpecificCharacterSet>,
    ) -> Option<SpecificCharacterSet> {
        const DECLARED: Tag = tags::SPECIFIC_CHARACTER_SET;
        if self.part == Part::FileMeta {
            // No (0008,0005) applies to the File Meta Information.
            return Some(SpecificCharacterSet::Default);
        }
        if dataset.get(DECLARED).is_some() {
            return Some(dataset.character_set());
        }
        let unread_from = if self.path.is_empty() {
            self.found.unread_from(dataset)
        } else {
            dataset.unread_from()
        };
        if unread::reaches(unread_from, DECLARED) {
            return None;
        }
        outer.map(|_| dataset.character_set())
    }

    /// Checks the value of one element, in a data set or item whose character set is `charset`,
    /// `None` if not known.
    fn element(&mut self, element: &DataElement<'_>, charset: Option<SpecificCharacterSet>) {
        let Value::Bytes(bytes) = &element.value else {
            return;
        };
        // A Private Creator's VR is LO whatever it is encoded as (PS3.5 §6.2.2, §7.8.1).
        let creator_as_un = element.vr == Vr::Un && is_private_creator(element.tag);
        let vr = if creator_as_un { Vr::Lo } else { element.vr };
        let mut breaches = Breaches::default();
        match vr.repertoire() {
            CharacterRepertoire::NotApplicable => return,
            CharacterRepertoire::Default => default_repertoire(vr, bytes, &mut breaches),
            CharacterRepertoire::SpecificCharacterSet => {
                text(element.tag, vr, bytes, charset, &mut breaches);
            }
        }
        if breaches.list.is_empty() {
            return;
        }
        let path: TagPath = self
            .path
            .iter()
            .copied()
            .chain(std::iter::once(PathStep::element(element.tag)))
            .collect();
        let what = describe(element.tag);
        breaches.list.sort_by_key(|breach| breach.rule);
        for breach in breaches.list {
            let mut message = match breach.more() {
                0 => format!("{what}: {}", breach.message),
                1 => format!("{what}: {}; and 1 more value", breach.message),
                more => format!("{what}: {}; and {more} more values", breach.message),
            };
            if creator_as_un {
                message.push_str(
                    " (encoded as UN, checked as LO: PS3.5 §6.2.2 gives a Private Creator the \
                     VR LO)",
                );
            }
            self.found
                .push(Finding::new(breach.rule, path.clone(), message).in_part(self.part));
        }
    }
}

/// Whether `tag` is a Private Creator Data Element (gggg,0010–00FF) of a private group: an odd
/// group other than 0001, 0003, 0005, 0007 and FFFF, which PS3.5 §7.1 says are not private
/// (§7.8.1).
fn is_private_creator(tag: Tag) -> bool {
    tag.is_private_creator() && !matches!(tag.group, 0x0001 | 0x0003 | 0x0005 | 0x0007 | 0xFFFF)
}

/// The breaches of the rules found in one element's values: the first of each rule, and which
/// values breach it.
#[derive(Default)]
struct Breaches {
    list: Vec<Breach>,
}

/// The first breach of a rule in an element, and the values that breach it.
struct Breach {
    rule: Rule,
    message: String,
    /// The indices of the values that breach the rule; a breach of the value field as a whole
    /// (NULL padding, an escape sequence) names none.
    values: BTreeSet<usize>,
    /// Whether the rule's first breach was one of the value field as a whole: its message is
    /// about no value, so the values in `values` all count, but for a lone one, which is the
    /// field itself.
    first_is_whole: bool,
}

impl Breach {
    /// How many values other than the one the message is about breach the rule.
    fn more(&self) -> usize {
        if self.first_is_whole {
            if self.values.len() > 1 {
                self.values.len()
            } else {
                0
            }
        } else {
            self.values.len().saturating_sub(1)
        }
    }
}

impl Breaches {
    /// Records a breach of `rule` by the value numbered `value` (`None` for the value field as
    /// a whole), whose message `message` makes if it is the rule's first. A value that breaches
    /// a rule twice counts once.
    fn add(&mut self, rule: Rule, value: Option<usize>, message: impl FnOnce() -> String) {
        if let Some(breach) = self.list.iter_mut().find(|breach| breach.rule == rule) {
            breach.values.extend(value);
            return;
        }
        self.list.push(Breach {
            rule,
            message: message(),
            values: value.into_iter().collect(),
            first_is_whole: value.is_none(),
        });
    }
}

/// Which value of an element a message is about.
#[derive(Clone, Copy)]
struct Which {
    vr: Vr,
    /// The value's index, from zero.
    index: usize,
    /// Whether the element has more than one value.
    many: bool,
}

impl Which {
    /// The value for a message: `the DA value "…"`, or `DA value 2 "…"` of several.
    fn label(self, shown: &str) -> String {
        if self.many {
            format!("{} value {} \"{shown}\"", self.vr, self.index + 1)
        } else {
            format!("the {} value \"{shown}\"", self.vr)
        }
    }
}

/// The element's name and tag, e.g. `"Study Date (0008,0020)"`, or the tag alone.
fn describe(tag: Tag) -> String {
    match dcmkit_dictionary::get(tag).filter(|entry| !entry.name.is_empty() && !tag.is_private()) {
        Some(entry) => format!("{} {tag}", entry.name),
        None if tag.is_private_creator() => format!("Private Creator {tag}"),
        None => tag.to_string(),
    }
}

/// `bytes` shown in a message: graphic ASCII as it is, any other byte as `\xNN`, at most
/// [`SHOWN`] bytes of it.
fn show_bytes(bytes: &[u8]) -> String {
    let mut shown = String::new();
    for &byte in bytes.iter().take(SHOWN) {
        if byte == b' ' || byte.is_ascii_graphic() {
            shown.push(char::from(byte));
        } else {
            // Writing to a `String` cannot fail.
            let _ = write!(shown, "\\x{byte:02X}");
        }
    }
    if bytes.len() > SHOWN {
        shown.push('…');
    }
    shown
}

/// `text` shown in a message: control characters as `\u{…}`, at most [`SHOWN`] characters.
fn show_text(text: &str) -> String {
    let mut shown: String = text
        .chars()
        .take(SHOWN)
        .map(|c| {
            if c.is_control() {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect();
    if text.chars().nth(SHOWN).is_some() {
        shown.push('…');
    }
    shown
}

/// A byte named in a message: `'a' (61H)`, or `1BH` if it is not graphic ASCII.
fn byte_name(byte: u8) -> String {
    if byte.is_ascii_graphic() {
        format!("'{}' ({byte:02X}H)", char::from(byte))
    } else if byte == b' ' {
        "SPACE (20H)".to_owned()
    } else {
        format!("{byte:02X}H")
    }
}

/// The value field `bytes` of the VR `vr`, a VR other than UI, without NULL padding at its end
/// (and the spaces among it), which is reported as [`Rule::LegacyForm`].
fn without_null_padding<'b>(vr: Vr, bytes: &'b [u8], breaches: &mut Breaches) -> &'b [u8] {
    let end = bytes
        .iter()
        .rposition(|&byte| byte != 0 && byte != b' ')
        .map_or(0, |at| at + 1);
    let (field, tail) = bytes.split_at(end);
    if !tail.contains(&0) {
        return bytes;
    }
    breaches.add(Rule::LegacyForm, None, || {
        format!(
            "the value field is padded with NULL (00H), as ACR-NEMA did; PS3.5 §6.2 pads {vr} \
             with SPACE"
        )
    });
    field
}

/// The maximum length of a value of `vr` that is checked: bytes or characters, as Table 6.2-1
/// gives it (a fixed length as a maximum: a value shorter is malformed); `None` for UC, UR and
/// UT, which their length field alone bounds.
fn max_length(vr: Vr) -> Option<ValueLength> {
    if matches!(vr, Vr::Uc | Vr::Ur | Vr::Ut) {
        return None;
    }
    match vr.value_length() {
        ValueLength::Fixed(max) | ValueLength::MaxBytes(max) => Some(ValueLength::MaxBytes(max)),
        ValueLength::MaxChars(max) => Some(ValueLength::MaxChars(max)),
        ValueLength::Any => None,
    }
}

/// Checks a value field of a VR of the Default Character Repertoire.
fn default_repertoire(vr: Vr, bytes: &[u8], breaches: &mut Breaches) {
    if vr == Vr::Ui {
        // One trailing NULL pads a UI (PS3.5 §9.1); anything else at the end is a character.
        let field = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        let values: Vec<&[u8]> = field.split(|&byte| byte == b'\\').collect();
        let many = values.len() > 1;
        for (index, value) in values.into_iter().enumerate() {
            if !value.is_empty() {
                default_value(value, Which { vr, index, many }, breaches);
            }
        }
        return;
    }
    let field = without_null_padding(vr, bytes, breaches);
    if vr == Vr::Ae {
        spaces_alone(field, breaches);
    }
    let values = split_values(vr, field).unwrap_or_default();
    let many = values.len() > 1;
    for (index, value) in values.into_iter().enumerate() {
        if !value.is_empty() {
            default_value(value, Which { vr, index, many }, breaches);
        }
    }
}

/// Reports each AE value of `field` that is spaces alone, which Table 6.2-1 forbids; not the
/// single SPACE that pads an empty last value to even length.
fn spaces_alone(field: &[u8], breaches: &mut Breaches) {
    let values: Vec<&[u8]> = field.split(|&byte| byte == b'\\').collect();
    let count = values.len();
    for (index, value) in values.into_iter().enumerate() {
        let padding = index + 1 == count && value == b" " && count > 1;
        if !value.is_empty() && !padding && value.iter().all(|&byte| byte == b' ') {
            let which = Which {
                vr: Vr::Ae,
                index,
                many: count > 1,
            };
            breaches.add(Rule::MalformedValue, Some(which.index), || {
                format!(
                    "{} is spaces alone, which PS3.5 Table 6.2-1 forbids",
                    which.label(&show_bytes(value))
                )
            });
        }
    }
}

/// Checks one non-empty value of a VR of the Default Character Repertoire, its trailing
/// spaces stripped (but for UI, which has none to strip).
fn default_value(value: &[u8], which: Which, breaches: &mut Breaches) {
    let vr = which.vr;
    let legacy = match vr {
        Vr::Da => dotted_date(value),
        Vr::Tm => colon_time(value),
        _ => None,
    };
    if let Some(standard) = &legacy {
        breaches.add(Rule::LegacyForm, Some(which.index), || {
            let form = if vr == Vr::Da {
                "YYYY.MM.DD"
            } else {
                "HH:MM:SS.F"
            };
            format!(
                "{} is in the ACR-NEMA form {form}, which PS3.5 Table 6.2-1 says is not \
                 compliant; checked as \"{}\"",
                which.label(&show_bytes(value)),
                show_bytes(standard)
            )
        });
    }
    let value = legacy.as_deref().unwrap_or(value);
    let mut well_formed = true;
    if let Some(ValueLength::MaxBytes(max)) = max_length(vr)
        && usize::try_from(max).is_ok_and(|max| value.len() > max)
    {
        well_formed = false;
        breaches.add(Rule::ValueTooLong, Some(which.index), || {
            format!(
                "{} is {} bytes long; PS3.5 Table 6.2-1 allows {max}",
                which.label(&show_bytes(value)),
                value.len()
            )
        });
    }
    if let Some(at) = value.iter().position(|&byte| !in_repertoire(vr, byte)) {
        well_formed = false;
        let byte = value.get(at).copied().unwrap_or_default();
        breaches.add(Rule::InvalidCharacter, Some(which.index), || {
            format!(
                "{} has {} at offset {at}, outside the {vr} repertoire: {}",
                which.label(&show_bytes(value)),
                byte_name(byte),
                repertoire(vr)
            )
        });
    }
    if !well_formed {
        return;
    }
    if let Err(why) = grammar(vr, value) {
        breaches.add(Rule::MalformedValue, Some(which.index), || {
            format!(
                "{} is no valid {vr}: {why}",
                which.label(&show_bytes(value))
            )
        });
    }
}

/// The value as `YYYYMMDD` if it is a date in the ACR-NEMA form `YYYY.MM.DD`.
fn dotted_date(value: &[u8]) -> Option<Vec<u8>> {
    let [y1, y2, y3, y4, b'.', m1, m2, b'.', d1, d2] = *value else {
        return None;
    };
    let digits = [y1, y2, y3, y4, m1, m2, d1, d2];
    digits
        .iter()
        .all(u8::is_ascii_digit)
        .then(|| digits.to_vec())
}

/// The value as `HHMM[SS[.F]]` if it is a time in the ACR-NEMA form `HH:MM[:SS[.F]]`: two
/// digits, a colon and two digits, then the end, or a colon, two digits and the rest (a
/// fraction, checked as the standard's).
fn colon_time(value: &[u8]) -> Option<Vec<u8>> {
    let digits = |pair: &[u8]| pair.len() == 2 && pair.iter().all(u8::is_ascii_digit);
    let (hour, rest) = value.split_at_checked(2)?;
    let rest = rest.strip_prefix(b":")?;
    let (minute, rest) = rest.split_at_checked(2)?;
    if !digits(hour) || !digits(minute) {
        return None;
    }
    let mut standard = [hour, minute].concat();
    if rest.is_empty() {
        return Some(standard);
    }
    let rest = rest.strip_prefix(b":")?;
    let (second, rest) = rest.split_at_checked(2)?;
    if !digits(second) || !(rest.is_empty() || rest.starts_with(b".")) {
        return None;
    }
    standard.extend_from_slice(second);
    standard.extend_from_slice(rest);
    Some(standard)
}

/// Whether `byte` is in the repertoire of `vr`, a VR of the Default Character Repertoire
/// (PS3.5 Table 6.2-1).
fn in_repertoire(vr: Vr, byte: u8) -> bool {
    match vr {
        // "Default Character Repertoire excluding character code 5CH … and all control
        // characters."
        Vr::Ae => matches!(byte, 0x20..=0x7E) && byte != b'\\',
        Vr::As => byte.is_ascii_digit() || matches!(byte, b'D' | b'W' | b'M' | b'Y'),
        Vr::Cs => byte.is_ascii_uppercase() || byte.is_ascii_digit() || matches!(byte, b' ' | b'_'),
        Vr::Da => byte.is_ascii_digit(),
        Vr::Ds => byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'E' | b'e' | b'.' | b' '),
        Vr::Dt => byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.' | b' '),
        Vr::Is => byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b' '),
        Vr::Tm => byte.is_ascii_digit() || matches!(byte, b'.' | b' '),
        Vr::Ui => byte.is_ascii_digit() || byte == b'.',
        // RFC 3986 §2: unreserved, reserved and the `%` of percent-encoding; SPACE as trailing
        // padding, a leading or embedded one being a grammar matter.
        Vr::Ur => {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'-' | b'.'
                        | b'_'
                        | b'~'
                        | b':'
                        | b'/'
                        | b'?'
                        | b'#'
                        | b'['
                        | b']'
                        | b'@'
                        | b'!'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'('
                        | b')'
                        | b'*'
                        | b'+'
                        | b','
                        | b';'
                        | b'='
                        | b'%'
                        | b' '
                )
        }
        _ => true,
    }
}

/// The repertoire of `vr`, a VR of the Default Character Repertoire, for a message.
fn repertoire(vr: Vr) -> &'static str {
    match vr {
        Vr::Ae => "the Default Character Repertoire without '\\' and the control characters",
        Vr::As => "'0'-'9', 'D', 'W', 'M', 'Y'",
        Vr::Cs => "'A'-'Z', '0'-'9', SPACE, '_'",
        Vr::Da => "'0'-'9'",
        Vr::Ds => "'0'-'9', '+', '-', 'E', 'e', '.', SPACE",
        Vr::Dt => "'0'-'9', '+', '-', '.', SPACE",
        Vr::Is => "'0'-'9', '+', '-', SPACE",
        Vr::Tm => "'0'-'9', '.', SPACE",
        Vr::Ui => "'0'-'9', '.'",
        Vr::Ur => "the characters of RFC 3986 §2",
        _ => "the Default Character Repertoire",
    }
}

/// Checks the grammar of `value`, of the VR `vr`, whose characters are in the VR's repertoire;
/// `Err` says what is wrong.
fn grammar(vr: Vr, value: &[u8]) -> Result<(), String> {
    // The repertoire was checked: ASCII.
    let text = std::str::from_utf8(value).map_err(|_| "not ASCII".to_owned())?;
    match vr {
        Vr::As => age(value),
        Vr::Da => text
            .parse::<Date>()
            .map(drop)
            .map_err(|error| error.to_string()),
        Vr::Tm => {
            no_spaces(value)?;
            text.parse::<Time>()
                .map(drop)
                .map_err(|error| error.to_string())
        }
        Vr::Dt => {
            no_spaces(value)?;
            text.parse::<DateTime>()
                .map(drop)
                .map_err(|error| error.to_string())
        }
        Vr::Ds => decimal(text.trim_start_matches(' ')),
        Vr::Is => {
            let number = text.trim_start_matches(' ');
            if number.contains(' ') {
                return Err("an embedded space".to_owned());
            }
            match parse_integer_string(number) {
                Ok(_) => Ok(()),
                Err(dcmkit_object::TextError::OutOfRange) => {
                    Err("outside the range -2^31 to 2^31-1".to_owned())
                }
                Err(_) => Err("a sign anywhere but first, or no digits".to_owned()),
            }
        }
        Vr::Ui => uid(value),
        Vr::Ur => {
            no_spaces(value)?;
            percent_encoding(value)
        }
        _ => Ok(()),
    }
}

/// Checks that each `%` of a UR is followed by two hexadecimal digits, RFC 3986 §2.1
/// (`pct-encoded = "%" HEXDIG HEXDIG`), which PS3.5 Table 6.2-1 refers UR to. Trailing padding
/// spaces are no hexadecimal digits either: a `%` that ends the value is malformed.
fn percent_encoding(value: &[u8]) -> Result<(), String> {
    for (at, _) in value.iter().enumerate().filter(|&(_, &byte)| byte == b'%') {
        let digits = value.get(at + 1..at + 3);
        if !digits.is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit)) {
            return Err(format!(
                "a '%' at offset {at} not followed by two hexadecimal digits"
            ));
        }
    }
    Ok(())
}

/// Fails on a leading or embedded space, which TM and DT do not allow (PS3.5 Table 6.2-1).
fn no_spaces(value: &[u8]) -> Result<(), String> {
    match value.iter().position(|&byte| byte == b' ') {
        Some(0) => Err("a leading space".to_owned()),
        Some(at) => Err(format!("an embedded space at offset {at}")),
        None => Ok(()),
    }
}

/// Checks an AS: `nnnD`, `nnnW`, `nnnM` or `nnnY` (PS3.5 Table 6.2-1).
fn age(value: &[u8]) -> Result<(), String> {
    match *value {
        [a, b, c, b'D' | b'W' | b'M' | b'Y']
            if a.is_ascii_digit() && b.is_ascii_digit() && c.is_ascii_digit() =>
        {
            Ok(())
        }
        _ => Err("not three digits and one of 'D', 'W', 'M', 'Y'".to_owned()),
    }
}

/// Checks a DS, its leading spaces stripped: a fixed-point number, digits with an optional
/// leading sign and an optional decimal point, or a floating-point number as ANSI X3.9 writes
/// it, with `E` or `e` before the exponent (PS3.5 Table 6.2-1).
fn decimal(number: &str) -> Result<(), String> {
    if number.contains(' ') {
        return Err("an embedded space".to_owned());
    }
    let unsigned = number.strip_prefix(['+', '-']).unwrap_or(number);
    let (mantissa, exponent) = match unsigned.split_once(['E', 'e']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (unsigned, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all_digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty() && fraction.is_empty() || !all_digits(whole) || !all_digits(fraction) {
        return Err("no number before the exponent, or a sign or point out of place".to_owned());
    }
    if let Some(exponent) = exponent {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if digits.is_empty() || !all_digits(digits) {
            return Err("an exponent that is no integer".to_owned());
        }
    }
    Ok(())
}

/// Checks a UI (PS3.5 §9.1): components of one or more digits separated by `.`, none with a
/// leading zero unless it is the single digit `0`.
fn uid(value: &[u8]) -> Result<(), String> {
    for (index, component) in value.split(|&byte| byte == b'.').enumerate() {
        if component.is_empty() {
            return Err(format!("component {} is empty", index + 1));
        }
        if component.len() > 1 && component.first() == Some(&b'0') {
            return Err(format!("component {} has a leading zero", index + 1));
        }
    }
    Ok(())
}

/// Checks a value field of a VR that uses the Specific Character Set: SH, LO, PN, UC, LT, ST,
/// UT. Where `charset` is `None`, not known, only one of 7-bit bytes without an ESC: those are the
/// same characters under any set, or as many (`¥` and `‾` for `\` and `~` under `ISO_IR 13`), so that
/// no check here comes out differently.
fn text(
    tag: Tag,
    vr: Vr,
    bytes: &[u8],
    charset: Option<SpecificCharacterSet>,
    breaches: &mut Breaches,
) {
    let field = without_null_padding(vr, bytes, breaches);
    if field.iter().all(|&byte| byte == b' ') {
        return;
    }
    let Some(charset) = charset.or_else(|| {
        let same = |&byte: &u8| byte.is_ascii() && byte != 0x1B;
        field
            .iter()
            .all(same)
            .then_some(SpecificCharacterSet::Default)
    }) else {
        breaches.add(Rule::ValueNotChecked, None, || {
            format!(
                "the {vr} value is under a Specific Character Set (0008,0005) that may be \
                 unread: its characters and length are not checked"
            )
        });
        return;
    };
    if !charset.is_supported() {
        breaches.add(Rule::ValueNotChecked, None, || {
            format!(
                "the {vr} value is under a Specific Character Set (0008,0005) this library does \
                 not decode: its characters and length are not checked"
            )
        });
        return;
    }
    if let SpecificCharacterSet::CodeExtensions(extensions) = charset
        && let Some(at) = extensions.undeclared_escape(field)
    {
        breaches.add(Rule::InvalidCharacter, None, || {
            format!(
                "the {vr} value field has, at offset {at}, an escape sequence to a character set \
                 Specific Character Set (0008,0005) does not declare (PS3.5 §6.1.2.4)"
            )
        });
    }
    let element = DataElement::bytes(tag, vr, field);
    let values = match element.strings_in(charset) {
        Ok(values) => values,
        Err(ValueError::InvalidEncoding { index, offset }) => {
            let raw = split_values(vr, field).unwrap_or_default();
            let many = raw.len() > 1;
            let value = raw.get(index).copied().unwrap_or_default();
            let byte = value.get(offset).copied().unwrap_or_default();
            breaches.add(Rule::InvalidCharacter, Some(index), || {
                format!(
                    "{} has {} at offset {offset}, which {} does not define",
                    Which { vr, index, many }.label(&show_bytes(value)),
                    byte_name(byte),
                    charset_name(charset)
                )
            });
            return;
        }
        Err(_) => return,
    };
    let many = values.len() > 1;
    for (index, value) in values.iter().enumerate() {
        if !value.is_empty() {
            text_value(value, Which { vr, index, many }, breaches);
        }
    }
}

/// The Specific Character Set `charset` named in a message.
fn charset_name(charset: SpecificCharacterSet) -> String {
    match charset {
        SpecificCharacterSet::Default => "the Default Character Repertoire".to_owned(),
        SpecificCharacterSet::CodeExtensions(extensions) => format!(
            "the Specific Character Set \"{}\"",
            extensions.terms().collect::<Vec<_>>().join("\\")
        ),
        other => format!(
            "the Specific Character Set \"{}\"",
            other.term().unwrap_or("?")
        ),
    }
}

/// Checks one decoded, non-empty value of a VR that uses the Specific Character Set, its
/// trailing spaces stripped.
fn text_value(value: &str, which: Which, breaches: &mut Breaches) {
    let vr = which.vr;
    let lines = matches!(vr, Vr::Lt | Vr::St | Vr::Ut);
    let control = value
        .chars()
        .enumerate()
        .find(|&(_, c)| c.is_control() && !(lines && matches!(c, '\t' | '\n' | '\x0C' | '\r')));
    if let Some((at, c)) = control {
        breaches.add(Rule::InvalidCharacter, Some(which.index), || {
            let allowed = if lines {
                "no control character but TAB, LF, FF and CR"
            } else {
                "no control character"
            };
            format!(
                "{} has the control character U+{:04X} at character {at}; {vr} allows {allowed}",
                which.label(&show_text(value)),
                u32::from(c)
            )
        });
    }
    if vr == Vr::Pn {
        person_name(value, which, breaches);
        return;
    }
    if let Some(ValueLength::MaxChars(max)) = max_length(vr) {
        let count = value.chars().count();
        if usize::try_from(max).is_ok_and(|max| count > max) {
            breaches.add(Rule::ValueTooLong, Some(which.index), || {
                format!(
                    "{} is {count} characters long; PS3.5 Table 6.2-1 allows {max}",
                    which.label(&show_text(value))
                )
            });
        }
    }
}

/// Checks the structure of a PN, and the length of each of its component groups, the `=` that
/// ends it included (PS3.5 Table 6.2-1, §6.2.1.2).
fn person_name(value: &str, which: Which, breaches: &mut Breaches) {
    let groups: Vec<&str> = value.split('=').collect();
    if groups.len() > 3 {
        breaches.add(Rule::MalformedValue, Some(which.index), || {
            format!(
                "{} is no valid PN: {} component groups; PS3.5 Table 6.2-1 allows 3",
                which.label(&show_text(value)),
                groups.len()
            )
        });
    }
    if let Some((index, count)) = groups
        .iter()
        .map(|group| group.split('^').count())
        .enumerate()
        .find(|&(_, count)| count > 5)
    {
        breaches.add(Rule::MalformedValue, Some(which.index), || {
            format!(
                "{} is no valid PN: component group {} has {count} components; PS3.5 Table \
                 6.2-1 allows 5",
                which.label(&show_text(value)),
                index + 1
            )
        });
    }
    // PS3.5 §6.2.1.2: "64 characters maximum, including the delimiter for the component
    // group", the `=` that ends each group but the last.
    let max = 64;
    let last = groups.len().saturating_sub(1);
    if let Some((index, count)) = groups
        .iter()
        .map(|group| group.chars().count())
        .enumerate()
        .map(|(index, count)| (index, count + usize::from(index < last)))
        .find(|&(_, count)| count > max)
    {
        breaches.add(Rule::ValueTooLong, Some(which.index), || {
            format!(
                "{} has a component group {} of {count} characters{}; PS3.5 §6.2.1.2 allows \
                 {max}",
                which.label(&show_text(value)),
                index + 1,
                if index < last {
                    ", its delimiter included"
                } else {
                    ""
                }
            )
        });
    }
}
