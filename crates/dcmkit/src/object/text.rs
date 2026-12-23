//! Character-string value fields: splitting a field into its values and stripping padding
//! (PS3.5 §6.2, §6.4), and the error type shared by the typed parsers of those values.

use crate::core::Vr;

/// Why the text of a value does not parse as its VR's typed value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum TextError {
    /// The value is empty (or only spaces).
    #[error("value is empty")]
    Empty,

    /// The value is longer than the VR allows.
    #[error("value is {len} characters long, more than the maximum of {max}")]
    TooLong {
        /// The value's length.
        len: usize,
        /// The VR's maximum.
        max: usize,
    },

    /// The value's length does not match any form of the VR (e.g. a 7-digit DA).
    #[error("value length {len} does not fit the format")]
    InvalidLength {
        /// The value's length.
        len: usize,
    },

    /// A character the VR's repertoire does not allow, or a delimiter where none may appear.
    #[error("invalid character at offset {offset}")]
    InvalidCharacter {
        /// The character's byte offset in the value.
        offset: usize,
    },

    /// The characters are allowed but do not form a value of the VR (e.g. DS `1.2.3`).
    #[error("value is not well-formed")]
    InvalidFormat,

    /// A number outside the VR's range (e.g. an IS beyond 32 bits, a DS beyond `f64`).
    #[error("value is out of range")]
    OutOfRange,

    /// A date or time component outside its range, or a component present without the ones
    /// before it.
    #[error("{component} is out of range")]
    ComponentOutOfRange {
        /// Which component, e.g. `"month"`.
        component: &'static str,
    },

    /// More delimited components than the VR defines.
    #[error("more than {max} components")]
    TooManyComponents {
        /// The VR's maximum.
        max: usize,
    },
}

/// Splits the value field `bytes` of a character-string VR into its individual values, each with
/// its trailing padding stripped (PS3.5 §6.2, §6.4). Returns `None` if `vr` has no character
/// repertoire.
///
/// Fields of a [backslash-delimited](Vr::is_backslash_delimited) VR are split on `\`; LT, ST, UR
/// and UT are single-valued and yield their whole field as the one value. A field of delimiters
/// alone, or an empty field, "is treated like an empty Data Element Value" (§6.4) and yields no
/// values; an empty value between others is kept.
///
/// Padding: trailing SPACEs for the space-padded VRs, and the trailing NULL that pads the last
/// value of a UI field. Trailing spaces on a UI value are not conformant but common, and are
/// stripped too.
///
/// Splitting works on bytes so that each value can be decoded separately under Specific
/// Character Set, whose code extensions reset at the delimiter (PS3.5 §6.1.2.5.3).
///
/// It does not know the character set: every byte 05/12 is a delimiter. Under ISO 2022 code
/// extensions (a [`CodeExtensions`](crate::object::CodeExtensions) Specific Character Set) a
/// multi-byte set in G0, such as JIS X 0208, can have that byte inside a character, which is no
/// delimiter (PS3.5 §6.1.2.3); [`DataElement::strings_in`](crate::object::DataElement::strings_in)
/// and the other accessors that take the character set split such a field right.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::object::split_values;
///
/// assert_eq!(
///     split_values(Vr::Cs, b"ORIGINAL\\PRIMARY "),
///     Some(vec![&b"ORIGINAL"[..], b"PRIMARY"])
/// );
/// assert_eq!(split_values(Vr::Ui, b"1.2\\1.2.3\0"), Some(vec![&b"1.2"[..], b"1.2.3"]));
/// assert_eq!(split_values(Vr::Lt, b"a\\b "), Some(vec![&b"a\\b"[..]]), "LT is single-valued");
/// assert_eq!(split_values(Vr::Cs, b"\\"), Some(vec![]), "delimiters alone: no values");
/// assert_eq!(split_values(Vr::Us, b"\x01\x00"), None);
/// ```
#[must_use]
pub fn split_values(vr: Vr, bytes: &[u8]) -> Option<Vec<&[u8]>> {
    split_values_with(vr, bytes, |field| field.split(|&b| b == b'\\').collect())
}

/// [`split_values`] with `split` to split a backslash-delimited field, padding stripped, into
/// its values.
pub(in crate::object) fn split_values_with<'b>(
    vr: Vr,
    bytes: &'b [u8],
    split: impl FnOnce(&'b [u8]) -> Vec<&'b [u8]>,
) -> Option<Vec<&'b [u8]>> {
    let field = trim_padding(vr, bytes)?;
    let values: Vec<&[u8]> = if vr.is_backslash_delimited() {
        split(field)
            .into_iter()
            .map(|v| trim_value_spaces(vr, v))
            .collect()
    } else {
        vec![field]
    };
    if values.iter().all(|v| v.is_empty()) {
        return Some(Vec::new());
    }
    Some(values)
}

/// Strips the trailing padding of a character-string value field of VR `vr` (PS3.5 §6.2): trailing
/// SPACEs, or for UI the trailing NULL (and, leniently, spaces). Returns `None` if `vr` has no
/// character repertoire.
#[must_use]
pub fn trim_padding(vr: Vr, bytes: &[u8]) -> Option<&[u8]> {
    match vr.padding()? {
        b' ' => Some(trim_value_spaces(vr, bytes)),
        0x00 if vr == Vr::Ui => Some(trim_trailing(bytes, |b| b == 0x00 || b == b' ')),
        // OB and UN pad with NULL but hold no character string.
        _ => None,
    }
}

/// Strips trailing spaces from one value of a space-padded VR; a UI value never carries them
/// except as non-conformant padding, which [`trim_padding`] removes from the field's end.
fn trim_value_spaces(vr: Vr, value: &[u8]) -> &[u8] {
    if vr == Vr::Ui {
        value
    } else {
        trim_trailing(value, |b| b == b' ')
    }
}

fn trim_trailing(bytes: &[u8], is_padding: impl Fn(u8) -> bool) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|&b| !is_padding(b))
        .map_or(0, |i| i + 1);
    &bytes[..end]
}

/// Strips the leading and trailing SPACEs that the VRs allowing them (DS, IS, AE, CS, LO, SH, …)
/// treat as insignificant, returning the rest and its byte offset in `text` so that errors can
/// still be reported against the original.
pub(in crate::object) fn trim_spaces(text: &str) -> (&str, usize) {
    let trimmed = text.trim_matches(' ');
    let offset = text.len() - text.trim_start_matches(' ').len();
    (trimmed, offset)
}

#[cfg(test)]
mod tests {
    use super::{split_values, trim_padding};
    use crate::core::Vr;

    #[test]
    fn splits_multi_valued_fields_on_backslash() {
        // Covers: REQ-OBJ-0003
        assert_eq!(
            split_values(Vr::Cs, b"ORIGINAL\\PRIMARY\\AXIAL "),
            Some(vec![&b"ORIGINAL"[..], b"PRIMARY", b"AXIAL"])
        );
        assert_eq!(
            split_values(Vr::Ds, b"1.5\\-2 "),
            Some(vec![&b"1.5"[..], b"-2"])
        );
        assert_eq!(
            split_values(Vr::Pn, b"DOE^JOHN\\ROE^JANE"),
            Some(vec![&b"DOE^JOHN"[..], b"ROE^JANE"])
        );
    }

    #[test]
    fn keeps_empty_values_between_others_and_the_leading_one() {
        // Covers: REQ-OBJ-0003
        assert_eq!(
            split_values(Vr::Cs, b"A\\\\B"),
            Some(vec![&b"A"[..], b"", b"B"])
        );
        assert_eq!(split_values(Vr::Cs, b"\\B"), Some(vec![&b""[..], b"B"]));
        assert_eq!(split_values(Vr::Cs, b"A\\"), Some(vec![&b"A"[..], b""]));
    }

    #[test]
    fn delimiters_alone_or_nothing_is_no_values() {
        // Covers: REQ-OBJ-0003 — PS3.5 §6.4
        assert_eq!(split_values(Vr::Cs, b""), Some(vec![]));
        assert_eq!(split_values(Vr::Cs, b"  "), Some(vec![]));
        assert_eq!(split_values(Vr::Cs, b"\\"), Some(vec![]));
        assert_eq!(split_values(Vr::Cs, b"\\\\ "), Some(vec![]));
        assert_eq!(split_values(Vr::Lt, b""), Some(vec![]));
        assert_eq!(split_values(Vr::Ui, b"\0"), Some(vec![]));
    }

    #[test]
    fn single_valued_text_vrs_keep_the_backslash() {
        // Covers: REQ-OBJ-0003
        for vr in [Vr::Lt, Vr::St, Vr::Ut, Vr::Ur] {
            assert_eq!(
                split_values(vr, b"C:\\path\\file "),
                Some(vec![&b"C:\\path\\file"[..]]),
                "{vr}"
            );
        }
    }

    #[test]
    fn strips_space_padding_but_not_leading_spaces() {
        // Covers: REQ-OBJ-0003
        assert_eq!(split_values(Vr::Lo, b" text "), Some(vec![&b" text"[..]]));
        assert_eq!(
            split_values(Vr::St, b"  para  "),
            Some(vec![&b"  para"[..]])
        );
        assert_eq!(
            split_values(Vr::Cs, b"A \\B  "),
            Some(vec![&b"A"[..], b"B"]),
            "each value loses its trailing spaces"
        );
    }

    #[test]
    fn ui_strips_the_null_pad_of_the_last_value_and_lenient_spaces() {
        // Covers: REQ-OBJ-0003
        assert_eq!(split_values(Vr::Ui, b"1.2.3\0"), Some(vec![&b"1.2.3"[..]]));
        assert_eq!(
            split_values(Vr::Ui, b"1.2\\1.2.3\0"),
            Some(vec![&b"1.2"[..], b"1.2.3"])
        );
        assert_eq!(split_values(Vr::Ui, b"1.2.3 "), Some(vec![&b"1.2.3"[..]]));
        assert_eq!(trim_padding(Vr::Ui, b"1.2.3\0"), Some(&b"1.2.3"[..]));
    }

    #[test]
    fn trim_spaces_reports_the_offset_of_what_is_left() {
        assert_eq!(super::trim_spaces("  1.5  "), ("1.5", 2));
        assert_eq!(super::trim_spaces("1.5"), ("1.5", 0));
        assert_eq!(super::trim_spaces("   "), ("", 3));
        assert_eq!(super::trim_spaces(" a b "), ("a b", 1), "only the ends");
        assert_eq!(
            super::trim_spaces("\t1"),
            ("\t1", 0),
            "SPACE only, not other whitespace"
        );
    }

    #[test]
    fn binary_vrs_and_sequences_are_not_text() {
        // Covers: REQ-OBJ-0003
        for vr in [Vr::Us, Vr::Ob, Vr::Ow, Vr::Un, Vr::Sq, Vr::At, Vr::Fd] {
            assert_eq!(split_values(vr, b"  "), None, "{vr}");
            assert_eq!(trim_padding(vr, b"  "), None, "{vr}");
        }
    }
}
