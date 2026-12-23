//! Specific Character Set (0008,0005): which character repertoire the charset-sensitive string
//! VRs of a data set are encoded in, and decoding under it (PS3.5 §6.1.2; PS3.3 §C.12.1.1.2).

use std::borrow::Cow;

use crate::core::Vr;

use crate::object::generated::charset_tables as tables;
use crate::object::text::split_values;

mod code_extensions;
mod gb18030;

pub use code_extensions::CodeExtensions;

/// The value of Specific Character Set (0008,0005) as this library understands it: the
/// repertoire that replaces or extends the default one for LO, LT, PN, SH, ST, UC and UT
/// (PS3.5 §6.1.2.3, §6.1.2.4): a single-byte repertoire without code extensions, UTF-8, GB18030
/// or GBK (PS3.3 §C.12.1.1.2 Tables C.12-2 and C.12-5), or ISO 2022 code extensions
/// ([`CodeExtensions`]; Tables C.12-3 and C.12-4).
///
/// Every other value — a term the standard does not define, or several values that are not all
/// ISO 2022 terms (`GB18030` or `GBK` among others, which allow no code extensions, PS3.5
/// §6.1.2.5.4) — is [`Unsupported`](Self::Unsupported): its charset-sensitive values cannot be
/// decoded, everything else in the data set can.
///
/// # Examples
/// ```
/// use dcmkit::object::SpecificCharacterSet;
///
/// let latin1 = SpecificCharacterSet::from_value(b"ISO_IR 100");
/// assert_eq!(latin1, SpecificCharacterSet::IsoIr100);
/// assert_eq!(latin1.decode(b"M\xFCller")?, "Müller");
///
/// assert_eq!(SpecificCharacterSet::from_value(b""), SpecificCharacterSet::Default);
/// assert!(SpecificCharacterSet::Default.decode(b"M\xFCller").is_err(), "not ASCII");
/// assert!(matches!(
///     SpecificCharacterSet::from_value(b"ISO 2022 IR 100\\ISO 2022 IR 87"),
///     SpecificCharacterSet::CodeExtensions(_)
/// ));
/// let chinese = SpecificCharacterSet::from_value(b"GB18030");
/// assert_eq!(chinese, SpecificCharacterSet::Gb18030);
/// assert_eq!(chinese.decode(b"\xCD\xF5^\xD0\xA1\xB6\xAB")?, "王^小东");
/// assert_eq!(
///     SpecificCharacterSet::from_value(b"ISO_IR 999"),
///     SpecificCharacterSet::Unsupported
/// );
/// # Ok::<(), dcmkit::object::CharsetError>(())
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
    /// YEN SIGN and `07/14` OVERLINE (PS3.5 §6.1.2.3). The C0 controls mean what they do in the
    /// other repertoires.
    IsoIr13,
    /// `ISO_IR 192` — Unicode in UTF-8.
    IsoIr192,
    /// `GB18030` — GB 18030, Chinese, all of Unicode: one byte for ASCII, two for the
    /// characters GBK has, four for the rest (PS3.5 §6.1.2.5.4). The mapping is GB 18030-2022's,
    /// one code per character, derived from the WHATWG Encoding Standard's indexes with 0xA3A0
    /// as U+E5E5 and the four-byte codes of the 18 characters GB 18030-2022 gave two-byte codes
    /// as their former Private Use code points. A trail byte may be 05/12, which is no value
    /// delimiter there (PS3.5 §6.1.2.3).
    Gb18030,
    /// `GBK` — the one- and two-byte codes of GB 18030, which GBK defines (PS3.5 §6.1.2.5.4,
    /// Annex J). A four-byte code is no character of it.
    Gbk,
    /// ISO 2022 code extensions: Defined Terms of Tables C.12-3 and C.12-4 (`ISO 2022 IR …`),
    /// one or several, value 1 possibly empty (PS3.5 §6.1.2.5).
    CodeExtensions(CodeExtensions),
    /// A value this library cannot decode: an undefined term, or several values that are not
    /// all ISO 2022 terms.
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
    ("GB18030", SpecificCharacterSet::Gb18030),
    ("GBK", SpecificCharacterSet::Gbk),
];

impl SpecificCharacterSet {
    /// Interprets the value field of a Specific Character Set (0008,0005) element (a CS, padding
    /// and all). Empty means the default repertoire; more than one value means code extensions:
    /// [`CodeExtensions`](Self::CodeExtensions) if value 1 is empty or a term of Table C.12-3
    /// or C.12-4 and every other value one of those, else [`Unsupported`](Self::Unsupported).
    #[must_use]
    pub fn from_value(bytes: &[u8]) -> Self {
        let values = split_values(Vr::Cs, bytes).unwrap_or_default();
        match values.as_slice() {
            [] => Self::Default,
            [one] => std::str::from_utf8(one)
                .ok()
                .and_then(Self::from_term)
                .unwrap_or(Self::Unsupported),
            several => several
                .iter()
                .map(|value| std::str::from_utf8(value).ok())
                .collect::<Option<Vec<&str>>>()
                .and_then(CodeExtensions::from_terms)
                .map_or(Self::Unsupported, Self::CodeExtensions),
        }
    }

    /// The repertoire for one defined term of Table C.12-2 or C.12-5, or code extensions for one
    /// of Table C.12-3 or C.12-4 (`ISO 2022 IR 100`: no further set declared; escape sequences
    /// are decoded, but none is encoded, since a single value allows no Code Extension, PS3.5
    /// §6.1.2.5.4), leading and trailing spaces ignored, as in any CS value. `None` if
    /// the term is not one this library decodes.
    #[must_use]
    pub fn from_term(term: &str) -> Option<Self> {
        let term = term.trim_matches(' ');
        if term.is_empty() || term == "ISO_IR 6" {
            return Some(Self::Default);
        }
        TERMS
            .iter()
            .find(|(t, _)| *t == term)
            .map(|(_, set)| *set)
            .or_else(|| CodeExtensions::from_terms([term]).map(Self::CodeExtensions))
    }

    /// The defined term, or `None` for [`Default`](Self::Default) (encoded as an empty or absent
    /// element), [`CodeExtensions`](Self::CodeExtensions) (see [`CodeExtensions::terms`]) and
    /// [`Unsupported`](Self::Unsupported).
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
    /// and malformed UTF-8 are [`CharsetError::InvalidByte`] at the offending offset; so are, under
    /// code extensions, the escape sequences and bytes [`CodeExtensions`] describes; and under
    /// GB18030 and GBK, at the offset of its first byte, a byte that starts no character of the
    /// set (the lone bytes 0x80 and 0xFF, a lead byte without a trail, and under GBK a four-byte
    /// code). The bytes are one value: a 05/12 among them is no delimiter here, where
    /// [`DataElement::strings_in`](crate::object::DataElement::strings_in) splits a whole field.
    pub fn decode(self, bytes: &[u8]) -> Result<Cow<'_, str>, CharsetError> {
        let Some(table) = self.table() else {
            return match self {
                Self::Default => ascii(bytes),
                Self::IsoIr192 => std::str::from_utf8(bytes).map(Cow::Borrowed).map_err(|e| {
                    CharsetError::InvalidByte {
                        offset: e.valid_up_to(),
                    }
                }),
                Self::CodeExtensions(extensions) => extensions.decode(bytes, false, false),
                Self::Gb18030 => gb18030::decode(bytes, true, false),
                Self::Gbk => gb18030::decode(bytes, false, false),
                _ => Err(CharsetError::Unsupported),
            };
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

    /// Encodes the text of one value of a charset-sensitive VR, the inverse of
    /// [`decode`](Self::decode). Borrows when the text already is the bytes (ASCII, or anything
    /// under `ISO_IR 192`), copies when it must be mapped; `ISO_IR 13` always maps, as in
    /// `decode`, since its `05/12` and `07/14` are not ASCII's.
    ///
    /// A character the repertoire does not define is [`CharsetError::Unencodable`] at its byte
    /// offset in `text`: nothing is replaced or transliterated. GB18030 encodes all of Unicode;
    /// GBK refuses every character only a four-byte code of GB18030 has. Whether the text is a
    /// valid value of a VR is not looked at here; see
    /// [`Dataset::set_str`](crate::object::Dataset::set_str).
    ///
    /// Under [`CodeExtensions`] the text is taken as one value of a VR other than PN: the escape
    /// sequences return to value 1's sets before each control and at the end, as that type
    /// describes, but not at `^` and `=`, which only PN needs. The typed setters and
    /// [`DataElement::from_strs`](crate::object::DataElement::from_strs) know the VR and apply PN's
    /// rules too. Under a single ISO 2022 term no escape sequence is written (PS3.5 §6.1.2.5.4):
    /// only what value 1's sets have, without one, can be encoded.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{CharsetError, SpecificCharacterSet};
    ///
    /// assert_eq!(SpecificCharacterSet::IsoIr100.encode("Müller")?.as_ref(), b"M\xFCller");
    /// assert_eq!(SpecificCharacterSet::IsoIr13.encode("¥")?.as_ref(), b"\x5C");
    /// assert_eq!(SpecificCharacterSet::Gb18030.encode("€")?.as_ref(), b"\xA2\xE3");
    /// assert_eq!(
    ///     SpecificCharacterSet::Gb18030.encode("\u{1F600}")?.as_ref(),
    ///     b"\x94\x39\xFC\x36"
    /// );
    /// assert_eq!(
    ///     SpecificCharacterSet::Gbk.encode("a\u{1F600}"),
    ///     Err(CharsetError::Unencodable { offset: 1 })
    /// );
    /// assert_eq!(
    ///     SpecificCharacterSet::Default.encode("Müller"),
    ///     Err(CharsetError::Unencodable { offset: 1 })
    /// );
    /// # Ok::<(), CharsetError>(())
    /// ```
    pub fn encode(self, text: &str) -> Result<Cow<'_, [u8]>, CharsetError> {
        let Some(table) = self.table() else {
            return match self {
                Self::Default => match text.char_indices().find(|(_, c)| !c.is_ascii()) {
                    None => Ok(Cow::Borrowed(text.as_bytes())),
                    Some((offset, _)) => Err(CharsetError::Unencodable { offset }),
                },
                Self::IsoIr192 => Ok(Cow::Borrowed(text.as_bytes())),
                Self::Gb18030 => gb18030::encode(text, true),
                Self::Gbk => gb18030::encode(text, false),
                Self::CodeExtensions(extensions) => {
                    extensions
                        .encode(text, false, false)
                        .map_err(|error| match error {
                            EncodeError::Unsupported => CharsetError::Unsupported,
                            EncodeError::Unencodable { offset }
                            | EncodeError::Delimiter { offset } => {
                                CharsetError::Unencodable { offset }
                            }
                        })
                }
                _ => Err(CharsetError::Unsupported),
            };
        };
        // Every table but JIS X 0201 (yen sign, overline) keeps the ASCII half as is.
        if self != Self::IsoIr13 && text.is_ascii() {
            return Ok(Cow::Borrowed(text.as_bytes()));
        }
        let mut bytes = Vec::with_capacity(text.len());
        for (offset, c) in text.char_indices() {
            bytes.push(table_byte(table, c).ok_or(CharsetError::Unencodable { offset })?);
        }
        Ok(Cow::Owned(bytes))
    }

    /// Encodes one value of the VR `vr`, which uses Specific Character Set: as
    /// [`encode`](Self::encode), with PN's resets under code extensions. A character only
    /// encodable as the byte 05/12 of a single-byte set, the value delimiter of a
    /// [backslash-delimited](Vr::is_backslash_delimited) VR (PS3.5 §6.1.2.3), is
    /// [`EncodeError::Delimiter`]; under GB18030 and GBK that is the backslash alone, since a
    /// 05/12 that is the trail byte of a two-byte character is none.
    pub(in crate::object) fn encode_value(
        self,
        vr: Vr,
        text: &str,
    ) -> Result<Cow<'_, [u8]>, EncodeError> {
        let delimited = vr.is_backslash_delimited();
        if let Self::CodeExtensions(extensions) = self {
            return extensions.encode(text, vr == Vr::Pn, delimited);
        }
        if delimited
            && matches!(self, Self::Gb18030 | Self::Gbk)
            && let Some(offset) = text.find('\\')
        {
            return Err(EncodeError::Delimiter { offset });
        }
        let encoded = self.encode(text).map_err(|error| match error {
            CharsetError::Unsupported => EncodeError::Unsupported,
            CharsetError::InvalidByte { offset } | CharsetError::Unencodable { offset } => {
                EncodeError::Unencodable { offset }
            }
        })?;
        if delimited
            && !matches!(self, Self::Gb18030 | Self::Gbk)
            && let Some(at) = encoded.iter().position(|&byte| byte == DELIMITER)
        {
            // A single-byte set has one byte per character; ASCII and UTF-8 have the byte for
            // the backslash alone, at the same offset as in the text.
            let offset = if self.table().is_some() {
                text.char_indices().nth(at).map_or(at, |(offset, _)| offset)
            } else {
                at
            };
            return Err(EncodeError::Delimiter { offset });
        }
        Ok(encoded)
    }

    /// The whole value field (padding stripped) of the charset-sensitive VR `vr` as text: as
    /// [`decode`](Self::decode), but under code extensions a delimited field goes back to value
    /// 1's sets at each delimiter, as at the start of each value (PS3.5 §6.1.2.5.3).
    pub(in crate::object) fn decode_field(
        self,
        vr: Vr,
        bytes: &[u8],
    ) -> Result<Cow<'_, str>, CharsetError> {
        match self {
            Self::CodeExtensions(extensions) => {
                extensions.decode(bytes, vr.is_backslash_delimited(), false)
            }
            _ => self.decode(bytes),
        }
    }

    /// The values of the field `bytes` of the character-string VR `vr` under this set, as
    /// [`split_values`] gives them, but under code extensions only a 05/12 of a single-byte set
    /// in G0 is a delimiter (PS3.5 §6.1.2.3): a two-byte character in G0 may hold that byte; and
    /// under GB18030 and GBK only a 05/12 that is a character of its own, not the trail byte of
    /// a two-byte one (PS3.5 §6.1.2.3). `None` if `vr` has no character repertoire.
    pub(in crate::object) fn split_values(self, vr: Vr, bytes: &[u8]) -> Option<Vec<&[u8]>> {
        if !(vr.uses_specific_character_set() && vr.is_backslash_delimited()) {
            return split_values(vr, bytes);
        }
        match self {
            Self::CodeExtensions(extensions) => {
                crate::object::text::split_values_with(vr, bytes, |field| extensions.split(field))
            }
            Self::Gb18030 | Self::Gbk => {
                let four_byte = self == Self::Gb18030;
                crate::object::text::split_values_with(vr, bytes, |field| {
                    gb18030::split(field, four_byte)
                })
            }
            _ => split_values(vr, bytes),
        }
    }

    /// `bytes` decoded leniently, each byte that cannot be as U+FFFD; under an unsupported set,
    /// as ASCII.
    pub(in crate::object) fn decode_lossy(self, bytes: &[u8]) -> Cow<'_, str> {
        match self {
            Self::IsoIr192 => String::from_utf8_lossy(bytes),
            Self::CodeExtensions(extensions) => extensions
                .decode(bytes, false, true)
                .unwrap_or_else(|_| Cow::Owned(char::REPLACEMENT_CHARACTER.to_string())),
            Self::Gb18030 | Self::Gbk => gb18030::decode(bytes, self == Self::Gb18030, true)
                .unwrap_or_else(|_| Cow::Owned(char::REPLACEMENT_CHARACTER.to_string())),
            Self::Unsupported => Self::Default.decode_lossy(bytes),
            // One byte per character.
            _ => self.decode(bytes).unwrap_or_else(|_| {
                Cow::Owned(
                    bytes
                        .iter()
                        .map(|byte| {
                            self.decode(std::slice::from_ref(byte))
                                .ok()
                                .and_then(|text| text.chars().next())
                                .unwrap_or(char::REPLACEMENT_CHARACTER)
                        })
                        .collect(),
                )
            }),
        }
    }

    /// The table of a single-byte repertoire, or `None` for the others.
    const fn table(self) -> Option<&'static [u16; 256]> {
        Some(match self {
            Self::Default
            | Self::IsoIr192
            | Self::Gb18030
            | Self::Gbk
            | Self::CodeExtensions(_)
            | Self::Unsupported => {
                return None;
            }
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
        })
    }
}

/// The byte `table` maps to `c`, if any. U+FFFF is a character like any other, and must not match
/// the entries `UNMAPPED` marks.
fn table_byte(table: &[u16; 256], c: char) -> Option<u8> {
    let code_point = u16::try_from(u32::from(c))
        .ok()
        .filter(|&code_point| code_point != tables::UNMAPPED)?;
    let byte = table.iter().position(|&entry| entry == code_point)?;
    u8::try_from(byte).ok()
}

/// The repertoire in effect at the start of every value under the Specific Character Set
/// (0008,0005) value field `bytes` with code extensions: the one its value 1 names
/// (PS3.5 §6.1.2.5.3; Table C.12-3), the default repertoire when value 1 is empty or
/// `ISO 2022 IR 6`. `None` if value 1 is not an ISO 2022 single-byte term this library decodes.
///
/// A value without escape sequences is all in that repertoire, G0 and G1. Of use where other
/// values make the set [`Unsupported`](SpecificCharacterSet::Unsupported); it is the same as
/// the [`CodeExtensions`] of a value field that has them.
pub(in crate::object) fn initial_repertoire(bytes: &[u8]) -> Option<SpecificCharacterSet> {
    let field = crate::object::text::trim_padding(Vr::Cs, bytes)?;
    let first = field.split(|&b| b == DELIMITER).next().unwrap_or_default();
    let term = std::str::from_utf8(first).ok()?;
    CodeExtensions::from_terms([term])?.initial_repertoire()
}

/// The value delimiter (PS3.5 §6.4).
const DELIMITER: u8 = b'\\';

/// Why one value could not be encoded by [`SpecificCharacterSet::encode_value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::object) enum EncodeError {
    /// The character set is one this library cannot encode.
    Unsupported,
    /// A character the set cannot encode (none of them, under code extensions), at this byte
    /// offset in the text.
    Unencodable { offset: usize },
    /// A character that only encodes as the value delimiter, at this byte offset in the text.
    Delimiter { offset: usize },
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

/// Why bytes could not be decoded, or text encoded, under a [`SpecificCharacterSet`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum CharsetError {
    /// The character set is one this library does not decode or encode.
    #[error("unsupported Specific Character Set")]
    Unsupported,

    /// A byte (or, under UTF-8, a byte sequence) the repertoire does not define.
    #[error("byte at offset {offset} is not valid in the character set")]
    InvalidByte {
        /// Where in the value.
        offset: usize,
    },

    /// A character the repertoire does not define.
    #[error("the character at offset {offset} has no encoding in the character set")]
    Unencodable {
        /// Its byte offset in the text.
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
        assert_eq!(Cs::from_value(b"GB18030"), Cs::Gb18030);
        assert_eq!(Cs::from_value(b"GBK "), Cs::Gbk);
        assert_eq!(
            Cs::from_value(b"GB18030\\GBK"),
            Cs::Unsupported,
            "no code extensions (PS3.5 §6.1.2.5.4)"
        );
        assert_eq!(Cs::from_value(b"ISO_IR 100\\GB18030"), Cs::Unsupported);
        assert_eq!(Cs::from_value(b"ISO_IR 100\\ISO_IR 144"), Cs::Unsupported);
        assert_eq!(
            Cs::from_value(b"ISO_IR 100\\ISO 2022 IR 87"),
            Cs::Unsupported,
            "value 1 without code extensions"
        );
        assert_eq!(
            Cs::from_value(b"\\ISO 2022 IR 87\\GB18030"),
            Cs::Unsupported,
            "a term not of Table C.12-4"
        );
        assert_eq!(Cs::from_value(b"\\ISO 2022 IR 192"), Cs::Unsupported);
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
            Cs::Gb18030,
            Cs::Gbk,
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

    /// Every repertoire with a table.
    const TABLE_SETS: [Cs; 12] = [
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
    ];

    #[test]
    fn encoding_inverts_every_defined_byte_of_every_table() {
        // Covers: REQ-OBJ-0011
        for set in TABLE_SETS {
            let mut defined = 0;
            for byte in 0..=0xFF_u8 {
                let bytes = [byte];
                let Ok(text) = set.decode(&bytes) else {
                    continue;
                };
                defined += 1;
                assert_eq!(
                    set.encode(&text).as_deref(),
                    Ok(&bytes[..]),
                    "{set:?} {byte:#04x}"
                );
            }
            assert!(defined >= 94, "{set:?} defines {defined} bytes");
        }
        for byte in 0..0x80_u8 {
            let bytes = [byte];
            let text = Cs::Default.decode(&bytes).unwrap();
            assert_eq!(Cs::Default.encode(&text).as_deref(), Ok(&bytes[..]));
            let text = Cs::IsoIr192.decode(&bytes).unwrap();
            assert_eq!(Cs::IsoIr192.encode(&text).as_deref(), Ok(&bytes[..]));
        }
    }

    #[test]
    fn iso_ir_13_encodes_yen_and_overline_where_ascii_has_backslash_and_tilde() {
        // Covers: REQ-OBJ-0011
        assert_eq!(Cs::IsoIr13.encode("¥").as_deref(), Ok(&[0x5C][..]));
        assert_eq!(Cs::IsoIr13.encode("‾").as_deref(), Ok(&[0x7E][..]));
        assert_eq!(Cs::IsoIr13.encode("ｱ").as_deref(), Ok(&[0xB1][..]));
        assert_eq!(
            Cs::IsoIr13.encode("a\\"),
            Err(CharsetError::Unencodable { offset: 1 }),
            "the ASCII fast path does not apply"
        );
        assert_eq!(
            Cs::IsoIr13.encode("~"),
            Err(CharsetError::Unencodable { offset: 0 })
        );
        assert_eq!(
            Cs::IsoIr13.encode("a\n\t\r\x0C").as_deref(),
            Ok(&b"a\n\t\r\x0C"[..]),
            "C0 controls are themselves"
        );
        assert_eq!(
            Cs::IsoIr13.encode("\x7F"),
            Err(CharsetError::Unencodable { offset: 0 }),
            "07/15 is not a character of the table"
        );
    }

    #[test]
    fn iso_ir_13_decodes_the_c0_controls_as_the_other_tables_do() {
        // Covers: REQ-OBJ-0007
        assert_eq!(Cs::IsoIr13.decode(b"a\nb").unwrap(), "a\nb");
        for byte in 0..0x20_u8 {
            let bytes = [byte];
            let text = char::from(byte).to_string();
            assert_eq!(Cs::IsoIr13.decode(&bytes).unwrap(), text, "{byte:#04x}");
            assert_eq!(Cs::IsoIr100.decode(&bytes).unwrap(), text, "{byte:#04x}");
        }
        assert_eq!(
            Cs::IsoIr13.decode(b"\x7F"),
            Err(CharsetError::InvalidByte { offset: 0 }),
            "07/15 stays undefined"
        );
    }

    #[test]
    fn encoding_borrows_when_the_text_is_the_bytes() {
        // Covers: REQ-OBJ-0011
        assert!(matches!(Cs::Default.encode("abc"), Ok(Cow::Borrowed(_))));
        assert!(matches!(Cs::IsoIr100.encode("abc"), Ok(Cow::Borrowed(_))));
        assert!(matches!(Cs::IsoIr192.encode("山"), Ok(Cow::Borrowed(_))));
        assert!(matches!(Cs::IsoIr100.encode("é"), Ok(Cow::Owned(_))));
        assert!(matches!(Cs::IsoIr13.encode("abc"), Ok(Cow::Owned(_))));
    }

    #[test]
    fn encoding_refuses_what_the_repertoire_does_not_define() {
        // Covers: REQ-OBJ-0011
        assert_eq!(
            Cs::Default.encode("Mü"),
            Err(CharsetError::Unencodable { offset: 1 })
        );
        assert_eq!(
            Cs::IsoIr100.encode("aé山"),
            Err(CharsetError::Unencodable { offset: 3 }),
            "a byte offset in the text"
        );
        assert_eq!(
            Cs::IsoIr144.encode("é"),
            Err(CharsetError::Unencodable { offset: 0 })
        );
        assert_eq!(
            Cs::IsoIr100.encode("\u{1F600}"),
            Err(CharsetError::Unencodable { offset: 0 }),
            "beyond the tables' 16 bits"
        );
        for set in TABLE_SETS {
            assert_eq!(
                set.encode("\u{FFFF}"),
                Err(CharsetError::Unencodable { offset: 0 }),
                "{set:?}: U+FFFF is not the marker of an undefined byte"
            );
        }
        assert_eq!(
            Cs::Unsupported.encode("abc"),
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
