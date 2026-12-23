//! ISO 2022 code extensions (PS3.5 §6.1.2.4, §6.1.2.5; PS3.3 §C.12.1.1.2 Tables C.12-3 and
//! C.12-4): the character sets a multi-valued Specific Character Set declares, switched between
//! by escape sequences within a value.

use std::borrow::Cow;
use std::sync::OnceLock;

use super::{CharsetError, EncodeError, SpecificCharacterSet, table_byte};
use crate::object::generated::charset_tables::UNMAPPED;
use crate::object::generated::multibyte_tables;

/// The ESCAPE that starts an escape sequence.
const ESC: u8 = 0x1B;
/// The Locking Shifts, which DICOM forbids (PS3.5 §6.1.2.5.2).
const SO: u8 = 0x0E;
const SI: u8 = 0x0F;
/// The value delimiter (PS3.5 §6.4), as a byte of a single-byte set in G0.
const DELIMITER: u8 = 0x5C;

/// The ISO 2022 code extensions that a Specific Character Set (0008,0005) with the Defined Terms
/// of PS3.3 Tables C.12-3 and C.12-4 declares: value 1, the character set in effect at the start
/// of each value, line and (in PN) component; and the further sets the value's escape sequences
/// may switch to (PS3.5 §6.1.2.5).
///
/// Value 1 empty or `ISO 2022 IR 6` puts the default repertoire (ISO-IR 6, ASCII) in G0 and leaves
/// G1 undefined; a single-byte term puts its set in G0 and G1 (`ISO 2022 IR 13`: JIS X 0201
/// romaji and katakana). Values 2 to n are each one of the terms this library knows:
/// `ISO 2022 IR 6`, `100`, `101`, `109`, `110`, `144`, `127`, `126`, `138`, `148`, `203`, `13`,
/// `166`, and the multi-byte `87` (JIS X 0208), `159` (JIS X 0212), `149` (KS X 1001) and `58`
/// (GB 2312). A term repeated is kept once.
///
/// # Decoding
/// Decoding follows PS3.5 §6.1.2.5: G0 is invoked in GL (bytes 0x21–0x7E) and G1 in GR
/// (0xA0–0xFF), each set designated by the escape sequence PS3.3 gives for it, and value 1's
/// sets are in effect at the start of the bytes and again after each CR, LF and FF. SPACE (0x20)
/// is a space whichever set G0 holds, as in ISO-2022-JP (PS3.5 Annex H). Leniently:
///
/// - The escape sequence of any of the sets above is accepted, whether or not (0008,0005)
///   declares its term: it says unambiguously what follows. The text may then hold characters
///   that encoding, which uses the declared sets only, cannot write; the DICOM JSON encoding
///   ([`Json`](crate::object::json::Json)) does not write such text as a `Value`, and fails on any
///   undeclared escape sequence in strict mode.
/// - The decoder does not go back to value 1's sets at `^` and `=`: it does not know the VR,
///   and PS3.5 requires an encoder to designate a set again before its first use in a component
///   anyway, so conformant data decodes the same.
/// - Value 1 a multi-byte term, which the standard does not provide for (a common case is a
///   lone `ISO 2022 IR 149`): ASCII is in G0, and `149` or `58` in G1 from the start.
///
/// Any other escape sequence, the Locking Shifts SI and SO, a byte the set it falls in does not
/// define (or a GR byte with G1 undefined), and a two-byte character cut short are
/// [`CharsetError::InvalidByte`] at the offset of the ESC, or of the character's first byte.
///
/// # Encoding
/// Each character is encoded in the first set that has it, in this order: value 1's G0 and G1,
/// then the sets of each term as (0008,0005) lists them. Under a single value (a lone
/// `ISO 2022 IR 87`, say) only value 1's G0 and G1 as the decoder has them at the start, since
/// there "Code Extension shall not be used" (PS3.5 §6.1.2.5.4): no escape sequence is written,
/// and a character those sets do not have cannot be encoded (decoding stays lenient and reads
/// escape sequences all the same). SPACE stays in whatever G0 holds. A set
/// is designated by its escape sequence where it is first used in a value, line (after CR, LF or
/// FF) or, in PN, component and component group; value 1's sets are restored before CR, LF, FF,
/// TAB and every other control, before the end of the value, and in PN before `^` and `=`
/// (PS3.5 §6.1.2.5.3). With value 1 empty, G1 is not restored, since it has nothing to restore
/// to (PS3.5 Annexes I and K). This reproduces the encoded examples of PS3.5 Annexes H, I and K
/// byte for byte; Example I.3-1, which shows no bytes, has the escape sequence at the head of the
/// line instead of before the first Hangul, which decodes the same. ESC, SI and SO in the text
/// cannot be encoded.
///
/// # Examples
/// ```
/// use dcmkit::object::{CodeExtensions, SpecificCharacterSet};
///
/// let set = SpecificCharacterSet::from_value(b"\\ISO 2022 IR 87 ");
/// let SpecificCharacterSet::CodeExtensions(extensions) = set else {
///     panic!("ISO 2022 terms");
/// };
/// assert_eq!(extensions.terms().collect::<Vec<_>>(), ["", "ISO 2022 IR 87"]);
/// assert_eq!(set.decode(b"\x1B$B;3ED\x1B(B")?, "山田");
/// assert_eq!(set.encode("山田")?.as_ref(), b"\x1B$B;3ED\x1B(B");
/// assert_eq!(CodeExtensions::from_terms(["", "ISO 2022 IR 87"]), Some(extensions));
/// # Ok::<(), dcmkit::object::CharsetError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodeExtensions {
    /// Value 1; `None` if empty.
    initial: Option<Term>,
    /// Values 2 to n, in order, without repeats or empty values; `None` past the last.
    extensions: [Option<Term>; TERMS.len()],
}

impl CodeExtensions {
    /// The code extensions of the values of a Specific Character Set (0008,0005), value 1 first:
    /// `None` unless value 1 is empty or a Defined Term of PS3.3 Table C.12-3 or C.12-4 and every
    /// other value one of those terms (an empty one is skipped), or if there are no values.
    /// Leading and trailing spaces of a term are ignored, as in any CS value.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::CodeExtensions;
    ///
    /// assert!(CodeExtensions::from_terms(["ISO 2022 IR 13", "ISO 2022 IR 87"]).is_some());
    /// assert!(CodeExtensions::from_terms(["ISO_IR 100", "ISO 2022 IR 87"]).is_none());
    /// ```
    pub fn from_terms<'t>(terms: impl IntoIterator<Item = &'t str>) -> Option<Self> {
        let mut terms = terms.into_iter();
        let first = terms.next()?.trim_matches(' ');
        let initial = if first.is_empty() {
            None
        } else {
            Some(Term::from_term(first)?)
        };
        let mut extensions = [None; TERMS.len()];
        let mut count = 0;
        for term in terms {
            let term = term.trim_matches(' ');
            if term.is_empty() {
                continue;
            }
            let term = Term::from_term(term)?;
            if initial == Some(term) || extensions[..count].contains(&Some(term)) {
                continue;
            }
            // Fewer distinct terms than slots: the slot is there.
            *extensions.get_mut(count)? = Some(term);
            count += 1;
        }
        Some(Self {
            initial,
            extensions,
        })
    }

    /// The Defined Terms, value 1 first: an empty string for an empty value 1.
    pub fn terms(self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.initial.map_or("", Term::term))
            .chain(self.extensions.into_iter().flatten().map(Term::term))
    }

    /// The single-byte repertoire value 1 names, as a [`SpecificCharacterSet`] without code
    /// extensions: what a value without escape sequences is in. `None` for a multi-byte value 1.
    pub(in crate::object) const fn initial_repertoire(self) -> Option<SpecificCharacterSet> {
        match self.initial {
            None | Some(Term::Ir6) => Some(SpecificCharacterSet::Default),
            Some(term) => term.single_byte(),
        }
    }

    /// The sets in effect at the start of a value, line and (PN) component.
    fn initial_state(self) -> State {
        let (g0, g1) = match self.initial {
            Some(term) => term.designates(),
            None => (None, None),
        };
        State {
            g0: g0
                .filter(|graphic| !graphic.is_multi_byte())
                .unwrap_or(Graphic::Ascii),
            g1,
        }
    }

    /// Whether (0008,0005) declares no term but value 1: a single value, under which "Code
    /// Extension shall not be used" (PS3.5 §6.1.2.5.4). A repeated term, kept once, counts once.
    fn is_single(self) -> bool {
        self.extensions.iter().all(Option::is_none)
    }

    /// Every set a character may be encoded in, in the order of preference: value 1's G0 and
    /// G1, then the sets of each term in order. Repeats are harmless: the first match wins.
    ///
    /// Under a single value, only value 1's G0 and G1 as they are at the start of a value:
    /// PS3.5 §6.1.2.5.4 designates them initially and forbids Code Extension, so no set may be
    /// designated by an escape sequence, not even the multi-byte set of value 1 itself (a lone
    /// `ISO 2022 IR 87`).
    fn candidates(self) -> impl Iterator<Item = Graphic> {
        let initial = self.initial_state();
        let extended = (!self.is_single()).then_some(self);
        [Some(initial.g0), initial.g1]
            .into_iter()
            .chain(
                extended
                    .into_iter()
                    .flat_map(|set| std::iter::once(set.initial).chain(set.extensions))
                    .flatten()
                    .flat_map(|term| {
                        let (g0, g1) = term.designates();
                        [g0, g1]
                    }),
            )
            .flatten()
    }

    /// Decodes one value (or, if `delimited`, a whole field of a backslash-delimited VR, value
    /// 1's sets restored at each delimiter). With `lossy`, each byte that cannot be decoded is
    /// U+FFFD instead of an error.
    pub(in crate::object) fn decode(
        self,
        bytes: &[u8],
        delimited: bool,
        lossy: bool,
    ) -> Result<Cow<'_, str>, CharsetError> {
        let initial = self.initial_state();
        let plain = !bytes.iter().any(|&b| matches!(b, ESC | SO | SI));
        if plain && initial.g0 == Graphic::Ascii && bytes.is_ascii() {
            // Every byte is ASCII in G0: the bytes are the text.
            return std::str::from_utf8(bytes).map(Cow::Borrowed).map_err(|e| {
                CharsetError::InvalidByte {
                    offset: e.valid_up_to(),
                }
            });
        }
        let mut text = String::with_capacity(bytes.len());
        let mut state = initial;
        let mut at = 0;
        while let Some(rest @ [byte, after @ ..]) = bytes.get(at..) {
            let byte = *byte;
            let step = match byte {
                ESC => match Graphic::from_escape(after) {
                    Some((graphic, len)) => {
                        state.designate(graphic);
                        Ok(1 + len)
                    }
                    None => Err(()),
                },
                SO | SI => Err(()),
                b'\r' | b'\n' | 0x0C => {
                    text.push(char::from(byte));
                    state = initial;
                    Ok(1)
                }
                0x00..=0x1F | b' ' => {
                    text.push(char::from(byte));
                    Ok(1)
                }
                DELIMITER if delimited && !state.g0.is_multi_byte() => {
                    match state.g0.decode(rest) {
                        Some((c, _)) => text.push(c),
                        None => text.push('\\'),
                    }
                    state = initial;
                    Ok(1)
                }
                0x21..=0x7F => state.g0.decode(rest).map_or(Err(()), |(c, len)| {
                    text.push(c);
                    Ok(len)
                }),
                0x80..=0xFF => {
                    state
                        .g1
                        .and_then(|g1| g1.decode(rest))
                        .map_or(Err(()), |(c, len)| {
                            text.push(c);
                            Ok(len)
                        })
                }
            };
            match step {
                Ok(len) => at += len,
                Err(()) if lossy => {
                    text.push(char::REPLACEMENT_CHARACTER);
                    at += 1;
                }
                Err(()) => return Err(CharsetError::InvalidByte { offset: at }),
            }
        }
        Ok(Cow::Owned(text))
    }

    /// The byte offset of the ESC of the first escape sequence in `bytes` that designates a set
    /// (0008,0005) does not declare, if any: decoding
    /// ([`SpecificCharacterSet::decode`](super::SpecificCharacterSet::decode)) accepts one all
    /// the same, since it says unambiguously what follows, but the data set's character repertoire
    /// is the sets (0008,0005) declares (PS3.5 §6.1.2.4, §6.1.2.5.4).
    ///
    /// Declared are the sets value 1 designates and, unless value 1 is the only value, those of
    /// values 2 to n (PS3.5 §6.1.2.4: "the related Specific Character Set or Sets shall be
    /// specified by Value 2 to Value n"); under a single value, where "Code Extension shall not
    /// be used" (PS3.5 §6.1.2.5.4), only what value 1 puts in G0 and G1 at the start, so that an
    /// escape sequence designating either is the only kind that is declared. These are the sets
    /// encoding writes in. An escape sequence this type does not know is not looked at here:
    /// decoding fails on it. An ESC is never a byte of a two-byte character, whose bytes are
    /// 0x21–0x7E or 0xA1–0xFE, so each one starts an escape sequence, and `bytes` may be a whole
    /// value field as well as one value.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::SpecificCharacterSet;
    ///
    /// let SpecificCharacterSet::CodeExtensions(japanese) =
    ///     SpecificCharacterSet::from_value(b"\\ISO 2022 IR 87")
    /// else {
    ///     panic!("ISO 2022 terms");
    /// };
    /// // JIS X 0208 is declared; KS X 1001 (ESC $ ) C), Korean, is not.
    /// assert_eq!(japanese.undeclared_escape(b"\x1B$B;3ED\x1B(B"), None);
    /// assert_eq!(japanese.undeclared_escape(b"Yamada=\x1B$)C\xB1\xE8"), Some(7));
    /// ```
    #[must_use]
    pub fn undeclared_escape(self, bytes: &[u8]) -> Option<usize> {
        bytes
            .iter()
            .enumerate()
            .filter(|&(_, &byte)| byte == ESC)
            .find_map(|(at, _)| {
                let (graphic, _) = Graphic::from_escape(bytes.get(at + 1..)?)?;
                (!self.candidates().any(|declared| declared == graphic)).then_some(at)
            })
    }

    /// Encodes one value; `pn` applies the resets of a PN at `^` and `=`, and `delimited` refuses
    /// a character that only encodes as the value delimiter of a single-byte set.
    pub(in crate::object) fn encode(
        self,
        text: &str,
        pn: bool,
        delimited: bool,
    ) -> Result<Cow<'_, [u8]>, EncodeError> {
        let initial = self.initial_state();
        let forbidden = |c: char| matches!(c, '\x1B' | '\x0E' | '\x0F');
        if initial.g0 == Graphic::Ascii
            && text.is_ascii()
            && !text.contains(forbidden)
            && !(delimited && text.contains('\\'))
        {
            // Every character is ASCII, the first set tried: the text is the bytes.
            return Ok(Cow::Borrowed(text.as_bytes()));
        }
        let mut out = Vec::with_capacity(text.len());
        // What a decoder skipping to the current line or component knows to be designated, and
        // what is.
        let mut known = initial;
        let mut actual = initial;
        let restore = |out: &mut Vec<u8>, actual: &mut State| {
            if actual.g0 != initial.g0 {
                out.extend_from_slice(&[ESC]);
                out.extend_from_slice(initial.g0.escape());
                actual.g0 = initial.g0;
            }
            if let Some(g1) = initial.g1
                && actual.g1 != Some(g1)
            {
                out.extend_from_slice(&[ESC]);
                out.extend_from_slice(g1.escape());
                actual.g1 = Some(g1);
            }
        };
        for (offset, c) in text.char_indices() {
            if forbidden(c) {
                return Err(EncodeError::Unencodable { offset });
            }
            if c < ' ' {
                restore(&mut out, &mut actual);
                // Just checked: below 0x20.
                out.push(u8::try_from(c).map_err(|_| EncodeError::Unencodable { offset })?);
                known = if matches!(c, '\r' | '\n' | '\x0C') {
                    initial
                } else {
                    actual
                };
                continue;
            }
            if c == ' ' {
                out.push(b' ');
                continue;
            }
            if pn && matches!(c, '^' | '=') {
                restore(&mut out, &mut actual);
                out.push(if c == '^' { b'^' } else { b'=' });
                known = initial;
                continue;
            }
            let mut only_delimiter = false;
            let found = self.candidates().find_map(|graphic| {
                let bytes = graphic.encode(c)?;
                if delimited && bytes == Bytes::One(DELIMITER) && !graphic.is_multi_byte() {
                    only_delimiter = true;
                    return None;
                }
                Some((graphic, bytes))
            });
            let Some((graphic, bytes)) = found else {
                return Err(if only_delimiter {
                    EncodeError::Delimiter { offset }
                } else {
                    EncodeError::Unencodable { offset }
                });
            };
            if !known.holds(graphic) {
                out.push(ESC);
                out.extend_from_slice(graphic.escape());
                known.designate(graphic);
                actual.designate(graphic);
            }
            match bytes {
                Bytes::One(byte) => out.push(byte),
                Bytes::Two(first, second) => out.extend_from_slice(&[first, second]),
            }
        }
        restore(&mut out, &mut actual);
        Ok(Cow::Owned(out))
    }

    /// The values of the field `field` (padding stripped) of a backslash-delimited VR: split at
    /// each 0x5C that is a character of a single-byte set in G0, not at one inside a two-byte
    /// character of a multi-byte set in G0 (PS3.5 §6.1.2.3).
    pub(in crate::object) fn split(self, field: &[u8]) -> Vec<&[u8]> {
        let mut values = Vec::new();
        let mut multi_byte = self.initial_state().g0.is_multi_byte();
        let mut rest = field;
        let mut at = 0;
        while let Some([byte, after @ ..]) = rest.get(at..) {
            match *byte {
                ESC => {
                    if let Some((graphic, len)) = Graphic::from_escape(after) {
                        if graphic.element() == Element::G0 {
                            multi_byte = graphic.is_multi_byte();
                        }
                        at += len;
                    }
                }
                b'\r' | b'\n' | 0x0C => multi_byte = false,
                DELIMITER if !multi_byte => {
                    let (value, next) = rest.split_at(at);
                    values.push(value);
                    rest = next.get(1..).unwrap_or_default();
                    at = 0;
                    continue;
                }
                _ => {}
            }
            at += 1;
        }
        values.push(rest);
        values
    }
}

/// The Defined Terms of PS3.3 Tables C.12-3 (single-byte, with code extensions) and C.12-4
/// (multi-byte, with code extensions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Term {
    Ir6,
    Ir100,
    Ir101,
    Ir109,
    Ir110,
    Ir144,
    Ir127,
    Ir126,
    Ir138,
    Ir148,
    Ir203,
    Ir13,
    Ir166,
    Ir87,
    Ir159,
    Ir149,
    Ir58,
}

/// Every term with its text.
const TERMS: [(Term, &str); 17] = [
    (Term::Ir6, "ISO 2022 IR 6"),
    (Term::Ir100, "ISO 2022 IR 100"),
    (Term::Ir101, "ISO 2022 IR 101"),
    (Term::Ir109, "ISO 2022 IR 109"),
    (Term::Ir110, "ISO 2022 IR 110"),
    (Term::Ir144, "ISO 2022 IR 144"),
    (Term::Ir127, "ISO 2022 IR 127"),
    (Term::Ir126, "ISO 2022 IR 126"),
    (Term::Ir138, "ISO 2022 IR 138"),
    (Term::Ir148, "ISO 2022 IR 148"),
    (Term::Ir203, "ISO 2022 IR 203"),
    (Term::Ir13, "ISO 2022 IR 13"),
    (Term::Ir166, "ISO 2022 IR 166"),
    (Term::Ir87, "ISO 2022 IR 87"),
    (Term::Ir159, "ISO 2022 IR 159"),
    (Term::Ir149, "ISO 2022 IR 149"),
    (Term::Ir58, "ISO 2022 IR 58"),
];

impl Term {
    /// The term for its exact text.
    fn from_term(text: &str) -> Option<Self> {
        TERMS
            .iter()
            .find(|(_, t)| *t == text)
            .map(|(term, _)| *term)
    }

    /// Its text.
    fn term(self) -> &'static str {
        TERMS
            .iter()
            .find(|(term, _)| *term == self)
            .map_or("", |(_, text)| *text)
    }

    /// The single-byte repertoire of the term, as the term without code extensions names it
    /// (PS3.3 Table C.12-2); `None` for ISO-IR 6 and the multi-byte terms.
    const fn single_byte(self) -> Option<SpecificCharacterSet> {
        use SpecificCharacterSet as Cs;
        Some(match self {
            Self::Ir100 => Cs::IsoIr100,
            Self::Ir101 => Cs::IsoIr101,
            Self::Ir109 => Cs::IsoIr109,
            Self::Ir110 => Cs::IsoIr110,
            Self::Ir144 => Cs::IsoIr144,
            Self::Ir127 => Cs::IsoIr127,
            Self::Ir126 => Cs::IsoIr126,
            Self::Ir138 => Cs::IsoIr138,
            Self::Ir148 => Cs::IsoIr148,
            Self::Ir203 => Cs::IsoIr203,
            Self::Ir13 => Cs::IsoIr13,
            Self::Ir166 => Cs::IsoIr166,
            Self::Ir6 | Self::Ir87 | Self::Ir159 | Self::Ir149 | Self::Ir58 => return None,
        })
    }

    /// The sets the term designates to G0 and G1 (PS3.3 Tables C.12-3, C.12-4): ISO-IR 6 with
    /// the upper half of each ISO 8859 part and of TIS 620; ISO-IR 14 with ISO-IR 13 for JIS X
    /// 0201; the multi-byte sets in the element the tables give them.
    const fn designates(self) -> (Option<Graphic>, Option<Graphic>) {
        match self {
            Self::Ir6 => (Some(Graphic::Ascii), None),
            Self::Ir13 => (
                Some(Graphic::Romaji),
                Some(Graphic::Upper(SpecificCharacterSet::IsoIr13)),
            ),
            Self::Ir87 => (Some(Graphic::Jis0208), None),
            Self::Ir159 => (Some(Graphic::Jis0212), None),
            Self::Ir149 => (None, Some(Graphic::Ksx1001)),
            Self::Ir58 => (None, Some(Graphic::Gb2312)),
            _ => match self.single_byte() {
                Some(set) => (Some(Graphic::Ascii), Some(Graphic::Upper(set))),
                None => (Some(Graphic::Ascii), None),
            },
        }
    }
}

/// G0 or G1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Element {
    G0,
    G1,
}

/// A graphic character set as designated to G0 or G1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Graphic {
    /// ISO-IR 6, ASCII, in G0.
    Ascii,
    /// ISO-IR 14, JIS X 0201 romaji, in G0: ASCII with YEN SIGN at 05/12 and OVERLINE at 07/14.
    Romaji,
    /// ISO-IR 87, JIS X 0208, in G0.
    Jis0208,
    /// ISO-IR 159, JIS X 0212, in G0.
    Jis0212,
    /// The upper half (0xA0–0xFF) of a single-byte repertoire, in G1: an ISO 8859 part, TIS 620,
    /// or ISO-IR 13, JIS X 0201 katakana.
    Upper(SpecificCharacterSet),
    /// ISO-IR 149, KS X 1001, in G1.
    Ksx1001,
    /// ISO-IR 58, GB 2312, in G1.
    Gb2312,
}

/// The G1 designation of each 96-character set of Table C.12-3, after ESC: `ESC 02/13 F`
/// (ISO/IEC 2022 G1-DESIGNATE 96-SET), with the final byte F of the set's ISO-IR registration.
const DESIGNATIONS_96: [(SpecificCharacterSet, &[u8]); 11] = [
    (SpecificCharacterSet::IsoIr100, b"-A"),
    (SpecificCharacterSet::IsoIr101, b"-B"),
    (SpecificCharacterSet::IsoIr109, b"-C"),
    (SpecificCharacterSet::IsoIr110, b"-D"),
    (SpecificCharacterSet::IsoIr144, b"-L"),
    (SpecificCharacterSet::IsoIr127, b"-G"),
    (SpecificCharacterSet::IsoIr126, b"-F"),
    (SpecificCharacterSet::IsoIr138, b"-H"),
    (SpecificCharacterSet::IsoIr148, b"-M"),
    (SpecificCharacterSet::IsoIr203, b"-b"),
    (SpecificCharacterSet::IsoIr166, b"-T"),
];

impl Graphic {
    /// The code element it is designated to.
    const fn element(self) -> Element {
        match self {
            Self::Ascii | Self::Romaji | Self::Jis0208 | Self::Jis0212 => Element::G0,
            Self::Upper(_) | Self::Ksx1001 | Self::Gb2312 => Element::G1,
        }
    }

    /// Whether its characters are two bytes.
    const fn is_multi_byte(self) -> bool {
        matches!(
            self,
            Self::Jis0208 | Self::Jis0212 | Self::Ksx1001 | Self::Gb2312
        )
    }

    /// The escape sequence that designates it, after ESC (PS3.3 Tables C.12-3, C.12-4; for
    /// ISO-IR 6, 13, 14, 87, 159, 149 and 58 also PS3.5 Tables H.1-1, H.1-2, I.1-1 and K.1-1).
    fn escape(self) -> &'static [u8] {
        match self {
            Self::Ascii => b"(B",
            Self::Romaji => b"(J",
            Self::Jis0208 => b"$B",
            Self::Jis0212 => b"$(D",
            Self::Upper(SpecificCharacterSet::IsoIr13) => b")I",
            Self::Upper(set) => DESIGNATIONS_96
                .iter()
                .find(|(other, _)| *other == set)
                .map_or(&[], |(_, escape)| escape),
            Self::Ksx1001 => b"$)C",
            Self::Gb2312 => b"$)A",
        }
    }

    /// The set an escape sequence designates and the sequence's length, from the bytes after
    /// its ESC; `None` for any sequence other than those of Tables C.12-3 and C.12-4.
    fn from_escape(bytes: &[u8]) -> Option<(Self, usize)> {
        let graphic = match bytes {
            [b'(', b'B', ..] => Self::Ascii,
            [b'(', b'J', ..] => Self::Romaji,
            [b'$', b'B', ..] => Self::Jis0208,
            [b'$', b'(', b'D', ..] => Self::Jis0212,
            [b')', b'I', ..] => Self::Upper(SpecificCharacterSet::IsoIr13),
            [b'$', b')', b'C', ..] => Self::Ksx1001,
            [b'$', b')', b'A', ..] => Self::Gb2312,
            [b'-', _, ..] => {
                let (set, _) = DESIGNATIONS_96
                    .iter()
                    .find(|(_, escape)| bytes.starts_with(escape))?;
                Self::Upper(*set)
            }
            _ => return None,
        };
        Some((graphic, graphic.escape().len()))
    }

    /// The character at the start of `bytes`, which are in this set's half (GL for G0, GR for
    /// G1), and how many bytes it takes; `None` if the set does not define it.
    fn decode(self, bytes: &[u8]) -> Option<(char, usize)> {
        let byte = *bytes.first()?;
        let single = |table: &[u16; 256]| {
            let code_point = table[usize::from(byte)];
            char::from_u32(u32::from(code_point))
                .filter(|_| code_point != UNMAPPED)
                .map(|c| (c, 1))
        };
        match self {
            Self::Ascii => Some((char::from(byte), 1)).filter(|_| byte.is_ascii()),
            Self::Romaji => single(&crate::object::generated::charset_tables::ISO_IR_13)
                .filter(|_| byte.is_ascii()),
            // C1 (0x80–0x9F) is not used (PS3.5 §6.1.2.5.1).
            Self::Upper(set) if byte >= 0xA0 => set.table().and_then(single),
            Self::Upper(_) => None,
            Self::Jis0208 | Self::Jis0212 | Self::Ksx1001 | Self::Gb2312 => {
                let [first, second, ..] = *bytes else {
                    return None;
                };
                let cell = Self::cell(first & 0x7F, second & 0x7F)?;
                // Both bytes in the same half as the first.
                if (first ^ second) & 0x80 != 0 {
                    return None;
                }
                let code_point = self.table()?.get(cell).copied()?;
                char::from_u32(u32::from(code_point))
                    .filter(|_| code_point != UNMAPPED)
                    .map(|c| (c, 2))
            }
        }
    }

    /// The bytes of `c` in this set, in its half (GL for G0, GR for G1); `None` if it has no
    /// such character. Controls and SPACE are not looked up here.
    fn encode(self, c: char) -> Option<Bytes> {
        match self {
            Self::Ascii => u8::try_from(c)
                .ok()
                .filter(|byte| (0x21..=0x7F).contains(byte))
                .map(Bytes::One),
            Self::Romaji => table_byte(&crate::object::generated::charset_tables::ISO_IR_13, c)
                .filter(|byte| (0x21..=0x7E).contains(byte))
                .map(Bytes::One),
            Self::Upper(set) => set
                .table()
                .and_then(|table| table_byte(table, c))
                .filter(|&byte| byte >= 0xA0)
                .map(Bytes::One),
            Self::Jis0208 | Self::Jis0212 | Self::Ksx1001 | Self::Gb2312 => {
                let code_point = u16::try_from(u32::from(c))
                    .ok()
                    .filter(|&code_point| code_point != UNMAPPED)?;
                let reverse = self.reverse()?;
                let at = reverse
                    .binary_search_by_key(&code_point, |&(code_point, _)| code_point)
                    .ok()?;
                let cell = reverse.get(at)?.1;
                let (first, second) = (cell / 94, cell % 94);
                let high = if self.element() == Element::G1 {
                    0x80
                } else {
                    0
                };
                let byte = |half: u16| u8::try_from(half + 0x21).ok().map(|b| b | high);
                Some(Bytes::Two(byte(first)?, byte(second)?))
            }
        }
    }

    /// The position in a 94 × 94 table of the character with the 7-bit bytes `first`, `second`.
    fn cell(first: u8, second: u8) -> Option<usize> {
        let row = first.checked_sub(0x21).filter(|&row| row < 94)?;
        let column = second.checked_sub(0x21).filter(|&column| column < 94)?;
        Some(usize::from(row) * 94 + usize::from(column))
    }

    /// The decoding table of a multi-byte set.
    fn table(self) -> Option<&'static [u16; 8836]> {
        Some(match self {
            Self::Jis0208 => &multibyte_tables::JIS_X_0208,
            Self::Jis0212 => &multibyte_tables::JIS_X_0212,
            Self::Ksx1001 => &multibyte_tables::KS_X_1001,
            Self::Gb2312 => &multibyte_tables::GB_2312,
            Self::Ascii | Self::Romaji | Self::Upper(_) => return None,
        })
    }

    /// The encoding table of a multi-byte set: (code point, position), sorted by code point.
    /// Built from the decoding table on first use; each code point is in a table once (the code
    /// generator checks).
    fn reverse(self) -> Option<&'static [(u16, u16)]> {
        static JIS_X_0208: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
        static JIS_X_0212: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
        static KS_X_1001: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
        static GB_2312: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
        let cache = match self {
            Self::Jis0208 => &JIS_X_0208,
            Self::Jis0212 => &JIS_X_0212,
            Self::Ksx1001 => &KS_X_1001,
            Self::Gb2312 => &GB_2312,
            Self::Ascii | Self::Romaji | Self::Upper(_) => return None,
        };
        let table = self.table()?;
        Some(cache.get_or_init(|| {
            let mut reverse: Vec<(u16, u16)> = table
                .iter()
                .zip(0_u16..)
                .filter(|&(&code_point, _)| code_point != UNMAPPED)
                .map(|(&code_point, cell)| (code_point, cell))
                .collect();
            reverse.sort_unstable();
            reverse
        }))
    }
}

/// The bytes of one character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bytes {
    One(u8),
    Two(u8, u8),
}

/// What G0 and G1 hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    g0: Graphic,
    g1: Option<Graphic>,
}

impl State {
    /// Designates `graphic` to its element.
    const fn designate(&mut self, graphic: Graphic) {
        match graphic.element() {
            Element::G0 => self.g0 = graphic,
            Element::G1 => self.g1 = Some(graphic),
        }
    }

    /// Whether `graphic` is designated.
    fn holds(self, graphic: Graphic) -> bool {
        match graphic.element() {
            Element::G0 => self.g0 == graphic,
            Element::G1 => self.g1 == Some(graphic),
        }
    }
}

#[cfg(test)]
mod tests;
