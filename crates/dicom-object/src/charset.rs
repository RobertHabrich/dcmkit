//! Specific Character Set (0008,0005): which character repertoire the charset-sensitive string
//! VRs of a data set are encoded in, and decoding under it (PS3.5 §6.1.2; PS3.3 §C.12.1.1.2).

use std::borrow::Cow;

use dicom_core::Vr;

use crate::generated::charset_tables as tables;
use crate::text::split_values;

/// The value of Specific Character Set (0008,0005) as this library understands it: the
/// repertoire that replaces the default one for LO, LT, PN, SH, ST, UC and UT
/// (PS3.5 §6.1.2.3), when it is a single-byte repertoire without code extensions or UTF-8
/// (PS3.3 §C.12.1.1.2 Tables C.12-2 and C.12-5).
///
/// Every other value — the ISO 2022 code-extension sets (`ISO 2022 IR …`, multi-valued), GB18030,
/// GBK, or a term the standard does not define — is [`Unsupported`](Self::Unsupported): its
/// charset-sensitive values cannot be decoded, everything else in the data set can.
///
/// # Examples
/// ```
/// use dicom_object::SpecificCharacterSet;
///
/// let latin1 = SpecificCharacterSet::from_value(b"ISO_IR 100");
/// assert_eq!(latin1, SpecificCharacterSet::IsoIr100);
/// assert_eq!(latin1.decode(b"M\xFCller")?, "Müller");
///
/// assert_eq!(SpecificCharacterSet::from_value(b""), SpecificCharacterSet::Default);
/// assert!(SpecificCharacterSet::Default.decode(b"M\xFCller").is_err(), "not ASCII");
/// assert_eq!(
///     SpecificCharacterSet::from_value(b"ISO 2022 IR 100\\ISO 2022 IR 87"),
///     SpecificCharacterSet::Unsupported
/// );
/// # Ok::<(), dicom_object::CharsetError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SpecificCharacterSet {
    /// The Default Character Repertoire, ISO-IR 6 (ASCII): (0008,0005) absent or empty
    /// (PS3.5 §6.1.2.1). Also accepted as the term `ISO_IR 6`, which some implementations write.
    #[default]
    Default,
    /// `ISO_IR 100` — ISO 8859-1, Latin alphabet No. 1.
    IsoIr100,
    /// `ISO_IR 101` — ISO 8859-2, Latin alphabet No. 2.
    IsoIr101,
    /// `ISO_IR 109` — ISO 8859-3, Latin alphabet No. 3.
    IsoIr109,
    /// `ISO_IR 110` — ISO 8859-4, Latin alphabet No. 4.
    IsoIr110,
    /// `ISO_IR 144` — ISO 8859-5, Cyrillic.
    IsoIr144,
    /// `ISO_IR 127` — ISO 8859-6, Arabic.
    IsoIr127,
    /// `ISO_IR 126` — ISO 8859-7, Greek.
    IsoIr126,
    /// `ISO_IR 138` — ISO 8859-8, Hebrew.
    IsoIr138,
    /// `ISO_IR 148` — ISO 8859-9, Latin alphabet No. 5.
    IsoIr148,
    /// `ISO_IR 203` — ISO 8859-15, Latin alphabet No. 9.
    IsoIr203,
    /// `ISO_IR 166` — TIS 620-2533, Thai.
    IsoIr166,
    /// `ISO_IR 13` — JIS X 0201: katakana in G1 and romaji (ISO-IR 14) in G0, where `05/12` is
    /// YEN SIGN and `07/14` OVERLINE (PS3.5 §6.1.2.3).
    IsoIr13,
    /// `ISO_IR 192` — Unicode in UTF-8.
    IsoIr192,
    /// A value this library cannot decode: ISO 2022 code extensions (deferred to #41), GB18030,
    /// GBK, or an undefined term.
    Unsupported,
}

/// Every supported repertoire with its defined term.
const TERMS: &[(&str, SpecificCharacterSet)] = &[
    ("ISO_IR 100", SpecificCharacterSet::IsoIr100),
    ("ISO_IR 101", SpecificCharacterSet::IsoIr101),
    ("ISO_IR 109", SpecificCharacterSet::IsoIr109),
    ("ISO_IR 110", SpecificCharacterSet::IsoIr110),
    ("ISO_IR 144", SpecificCharacterSet::IsoIr144),
    ("ISO_IR 127", SpecificCharacterSet::IsoIr127),
    ("ISO_IR 126", SpecificCharacterSet::IsoIr126),
    ("ISO_IR 138", SpecificCharacterSet::IsoIr138),
    ("ISO_IR 148", SpecificCharacterSet::IsoIr148),
    ("ISO_IR 203", SpecificCharacterSet::IsoIr203),
    ("ISO_IR 166", SpecificCharacterSet::IsoIr166),
    ("ISO_IR 13", SpecificCharacterSet::IsoIr13),
    ("ISO_IR 192", SpecificCharacterSet::IsoIr192),
];

impl SpecificCharacterSet {
    /// Interprets the value field of a Specific Character Set (0008,0005) element (a CS, padding
    /// and all). Empty means the default repertoire; more than one value means code extensions,
    /// which are [`Unsupported`](Self::Unsupported).
    #[must_use]
    pub fn from_value(bytes: &[u8]) -> Self {
        let values = split_values(Vr::Cs, bytes).unwrap_or_default();
        match values.as_slice() {
            [] => Self::Default,
            [one] => std::str::from_utf8(one)
                .ok()
                .and_then(Self::from_term)
                .unwrap_or(Self::Unsupported),
            _ => Self::Unsupported,
        }
    }

    /// The repertoire for one defined term of Table C.12-2 or C.12-5 (leading and trailing
    /// spaces ignored, as in any CS value), or `None` if the term is not one this library
    /// decodes.
    #[must_use]
    pub fn from_term(term: &str) -> Option<Self> {
        let term = term.trim_matches(' ');
        if term.is_empty() || term == "ISO_IR 6" {
            return Some(Self::Default);
        }
        TERMS.iter().find(|(t, _)| *t == term).map(|(_, set)| *set)
    }

    /// The defined term, or `None` for [`Default`](Self::Default) (encoded as an empty or absent
    /// element) and [`Unsupported`](Self::Unsupported).
    #[must_use]
    pub fn term(self) -> Option<&'static str> {
        TERMS
            .iter()
            .find(|(_, set)| *set == self)
            .map(|(term, _)| *term)
    }

    /// Returns `true` if values in this repertoire can be decoded.
    #[must_use]
    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }

    /// Decodes one value of a charset-sensitive VR. Borrows when the bytes already are the text
    /// (ASCII, or UTF-8 under `ISO_IR 192`), copies when they must be mapped.
    ///
    /// Byte values the repertoire does not define, non-ASCII bytes under the default repertoire,
    /// and malformed UTF-8 are [`CharsetError::InvalidByte`] at the offending offset.
    pub fn decode(self, bytes: &[u8]) -> Result<Cow<'_, str>, CharsetError> {
        let table: &[u16; 256] = match self {
            Self::Default => return ascii(bytes),
            Self::IsoIr192 => {
                return std::str::from_utf8(bytes).map(Cow::Borrowed).map_err(|e| {
                    CharsetError::InvalidByte {
                        offset: e.valid_up_to(),
                    }
                });
            }
            Self::Unsupported => return Err(CharsetError::Unsupported),
            Self::IsoIr100 => &tables::ISO_IR_100,
            Self::IsoIr101 => &tables::ISO_IR_101,
            Self::IsoIr109 => &tables::ISO_IR_109,
            Self::IsoIr110 => &tables::ISO_IR_110,
            Self::IsoIr144 => &tables::ISO_IR_144,
            Self::IsoIr127 => &tables::ISO_IR_127,
            Self::IsoIr126 => &tables::ISO_IR_126,
            Self::IsoIr138 => &tables::ISO_IR_138,
            Self::IsoIr148 => &tables::ISO_IR_148,
            Self::IsoIr203 => &tables::ISO_IR_203,
            Self::IsoIr166 => &tables::ISO_IR_166,
            Self::IsoIr13 => &tables::ISO_IR_13,
        };
        // Every table but JIS X 0201 (yen sign, overline) keeps the ASCII half as is.
        if self != Self::IsoIr13 && bytes.is_ascii() {
            return ascii(bytes);
        }
        let mut text = String::with_capacity(bytes.len());
        for (offset, &byte) in bytes.iter().enumerate() {
            let code_point = table[usize::from(byte)];
            let c = char::from_u32(u32::from(code_point))
                .filter(|_| code_point != tables::UNMAPPED)
                .ok_or(CharsetError::InvalidByte { offset })?;
            text.push(c);
        }
        Ok(Cow::Owned(text))
    }
}

/// The repertoire in effect at the start of every value under the Specific Character Set
/// (0008,0005) value field `bytes` with code extensions: the one its value 1 names
/// (PS3.5 §6.1.2.5.3; Table C.12-3), the default repertoire when value 1 is empty or
/// `ISO 2022 IR 6`. `None` if value 1 is not an ISO 2022 single-byte term this library decodes.
///
/// A value without escape sequences is all in that repertoire, G0 and G1.
pub(crate) fn initial_repertoire(bytes: &[u8]) -> Option<SpecificCharacterSet> {
    let field = crate::text::trim_padding(Vr::Cs, bytes)?;
    let first = field.split(|&b| b == b'\\').next().unwrap_or_default();
    let term = std::str::from_utf8(first).ok()?.trim_matches(' ');
    if term.is_empty() {
        return Some(SpecificCharacterSet::Default);
    }
    let number = term.strip_prefix("ISO 2022 IR ")?;
    if number == "6" {
        return Some(SpecificCharacterSet::Default);
    }
    SpecificCharacterSet::from_term(&format!("ISO_IR {number}"))
        .filter(|set| *set != SpecificCharacterSet::IsoIr192)
}

/// The bytes as text if they are all ASCII.
fn ascii(bytes: &[u8]) -> Result<Cow<'_, str>, CharsetError> {
    match bytes.iter().position(|b| !b.is_ascii()) {
        None => Ok(Cow::Borrowed(
            // Just checked: all ASCII, hence valid UTF-8.
            std::str::from_utf8(bytes).map_err(|e| CharsetError::InvalidByte {
                offset: e.valid_up_to(),
            })?,
        )),
        Some(offset) => Err(CharsetError::InvalidByte { offset }),
    }
}

/// Why bytes could not be decoded under a [`SpecificCharacterSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum CharsetError {
    /// The character set is one this library does not decode.
    #[error("unsupported Specific Character Set")]
    Unsupported,

    /// A byte (or, under UTF-8, a byte sequence) the repertoire does not define.
    #[error("byte at offset {offset} is not valid in the character set")]
    InvalidByte {
        /// Where in the value.
        offset: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::{CharsetError, SpecificCharacterSet as Cs, initial_repertoire};

    #[test]
    fn the_initial_repertoire_is_the_one_value_1_names() {
        // Covers: REQ-OBJ-0013
        assert_eq!(initial_repertoire(b"ISO 2022 IR 13"), Some(Cs::IsoIr13));
        assert_eq!(
            initial_repertoire(b"ISO 2022 IR 13\\ISO 2022 IR 87 "),
            Some(Cs::IsoIr13)
        );
        assert_eq!(
            initial_repertoire(b"ISO 2022 IR 100\\ISO 2022 IR 126"),
            Some(Cs::IsoIr100)
        );
        assert_eq!(
            initial_repertoire(b"\\ISO 2022 IR 87"),
            Some(Cs::Default),
            "value 1 empty: the default repertoire"
        );
        assert_eq!(
            initial_repertoire(b"ISO 2022 IR 6\\ISO 2022 IR 149"),
            Some(Cs::Default)
        );
        assert_eq!(initial_repertoire(b"GB18030"), None);
        assert_eq!(
            initial_repertoire(b"ISO 2022 IR 87"),
            None,
            "not single-byte"
        );
        assert_eq!(initial_repertoire(b"ISO 2022 IR 192"), None, "no such term");
    }
    use std::borrow::Cow;

    #[test]
    fn parses_the_value_of_0008_0005() {
        // Covers: REQ-OBJ-0007
        assert_eq!(Cs::from_value(b""), Cs::Default);
        assert_eq!(Cs::from_value(b"  "), Cs::Default);
        assert_eq!(Cs::from_value(b"ISO_IR 6"), Cs::Default);
        assert_eq!(Cs::from_value(b"ISO_IR 100"), Cs::IsoIr100);
        assert_eq!(Cs::from_value(b"ISO_IR 100 "), Cs::IsoIr100, "padded");
        assert_eq!(
            Cs::from_value(b" ISO_IR 192"),
            Cs::IsoIr192,
            "leading space"
        );
        assert_eq!(Cs::from_value(b"ISO_IR 13"), Cs::IsoIr13);
        assert_eq!(Cs::from_value(b"ISO_IR 999"), Cs::Unsupported);
        assert_eq!(
            Cs::from_value(b"iso_ir 100"),
            Cs::Unsupported,
            "terms are exact"
        );
        assert_eq!(Cs::from_value(b"GB18030"), Cs::Unsupported);
        assert_eq!(Cs::from_value(b"ISO 2022 IR 100"), Cs::Unsupported);
        assert_eq!(
            Cs::from_value(b"\\ISO 2022 IR 87"),
            Cs::Unsupported,
            "multi-valued"
        );
        assert_eq!(Cs::from_value(b"ISO_IR 100\\ISO_IR 144"), Cs::Unsupported);
    }

    #[test]
    fn terms_round_trip() {
        // Covers: REQ-OBJ-0007
        for set in [
            Cs::IsoIr100,
            Cs::IsoIr101,
            Cs::IsoIr109,
            Cs::IsoIr110,
            Cs::IsoIr144,
            Cs::IsoIr127,
            Cs::IsoIr126,
            Cs::IsoIr138,
            Cs::IsoIr148,
            Cs::IsoIr203,
            Cs::IsoIr166,
            Cs::IsoIr13,
            Cs::IsoIr192,
        ] {
            let term = set.term().expect("supported sets have a term");
            assert_eq!(Cs::from_term(term), Some(set), "{term}");
            assert_eq!(Cs::from_value(term.as_bytes()), set, "{term}");
            assert!(set.is_supported());
        }
        assert_eq!(Cs::Default.term(), None);
        assert_eq!(Cs::Unsupported.term(), None);
        assert!(!Cs::Unsupported.is_supported());
    }

    #[test]
    fn each_repertoire_decodes_its_fixture() {
        // Covers: REQ-OBJ-0007
        let fixtures: &[(Cs, &[u8], &str)] = &[
            (Cs::Default, b"Doe^John", "Doe^John"),
            (Cs::IsoIr100, b"M\xFCller", "Müller"),
            (Cs::IsoIr100, b"Andr\xE9", "André"),
            (Cs::IsoIr101, b"\xA3\xF3d\xBC", "Łódź"),
            (Cs::IsoIr109, b"\xB1", "ħ"),
            (Cs::IsoIr110, b"\xE0", "ā"),
            (Cs::IsoIr144, b"\xB8\xD2\xD0\xDD", "Иван"),
            (Cs::IsoIr127, b"\xC8", "ب"),
            (Cs::IsoIr126, b"\xE1\xEB\xE6\xE1", "αλζα"),
            (Cs::IsoIr138, b"\xE0", "א"),
            (Cs::IsoIr148, b"\xF0\xFE", "ğş"),
            (Cs::IsoIr203, b"\xA4\xBD", "€œ"),
            (Cs::IsoIr166, b"\xA1", "ก"),
            (Cs::IsoIr13, b"\xB1", "ｱ"),
            (Cs::IsoIr13, b"\x5C\x7E", "¥‾"),
            (Cs::IsoIr192, "山田^太郎".as_bytes(), "山田^太郎"),
            (Cs::IsoIr192, b"Doe", "Doe"),
        ];
        for (set, bytes, expected) in fixtures {
            let decoded = set.decode(bytes).unwrap_or_else(|e| panic!("{set:?}: {e}"));
            assert_eq!(decoded, *expected, "{set:?}");
        }
    }

    #[test]
    fn borrows_when_the_bytes_are_the_text() {
        // Covers: REQ-OBJ-0007
        assert!(matches!(Cs::Default.decode(b"abc"), Ok(Cow::Borrowed(_))));
        assert!(matches!(Cs::IsoIr100.decode(b"abc"), Ok(Cow::Borrowed(_))));
        assert!(matches!(
            Cs::IsoIr192.decode("山".as_bytes()),
            Ok(Cow::Borrowed(_))
        ));
        assert!(matches!(Cs::IsoIr100.decode(b"\xE9"), Ok(Cow::Owned(_))));
        assert!(
            matches!(Cs::IsoIr13.decode(b"abc"), Ok(Cow::Owned(_))),
            "JIS X 0201 romaji differs from ASCII, so even ASCII bytes are mapped"
        );
    }

    #[test]
    fn rejects_undefined_bytes_at_their_offset() {
        // Covers: REQ-OBJ-0007
        assert_eq!(
            Cs::Default.decode(b"M\xFCller"),
            Err(CharsetError::InvalidByte { offset: 1 })
        );
        assert_eq!(
            Cs::Default.decode("é".as_bytes()),
            Err(CharsetError::InvalidByte { offset: 0 }),
            "UTF-8 is not the default repertoire"
        );
        assert_eq!(
            Cs::IsoIr192.decode(b"M\xFCller"),
            Err(CharsetError::InvalidByte { offset: 1 })
        );
        assert_eq!(
            Cs::IsoIr109.decode(b"a\xA5"),
            Err(CharsetError::InvalidByte { offset: 1 }),
            "ISO 8859-3 leaves 0xA5 undefined"
        );
        assert_eq!(
            Cs::IsoIr166.decode(b"\xDB"),
            Err(CharsetError::InvalidByte { offset: 0 }),
            "TIS 620 leaves 0xDB-0xDE undefined"
        );
        assert_eq!(
            Cs::IsoIr13.decode(b"\xE0"),
            Err(CharsetError::InvalidByte { offset: 0 }),
            "JIS X 0201 defines nothing above the katakana"
        );
        assert_eq!(
            Cs::Unsupported.decode(b"abc"),
            Err(CharsetError::Unsupported)
        );
    }

    #[test]
    fn iso_8859_tables_agree_with_ascii_below_0x80() {
        // Covers: REQ-OBJ-0007
        let ascii: Vec<u8> = (0..0x80).collect();
        let expected: String = ascii.iter().map(|&b| char::from(b)).collect();
        for set in [
            Cs::IsoIr100,
            Cs::IsoIr101,
            Cs::IsoIr109,
            Cs::IsoIr110,
            Cs::IsoIr144,
            Cs::IsoIr127,
            Cs::IsoIr126,
            Cs::IsoIr138,
            Cs::IsoIr148,
            Cs::IsoIr203,
            Cs::IsoIr166,
        ] {
            assert_eq!(set.decode(&ascii).unwrap(), expected, "{set:?}");
        }
        // Latin-1 is the identity on every byte.
        let all: Vec<u8> = (0..=0xFF).collect();
        let latin1: String = all.iter().map(|&b| char::from(b)).collect();
        assert_eq!(Cs::IsoIr100.decode(&all).unwrap(), latin1);
    }
}
