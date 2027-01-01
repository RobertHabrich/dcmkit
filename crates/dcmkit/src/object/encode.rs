//! Encoding typed values into value fields, the inverse of the typed accessors of
//! [`DataElement`]: validated against their VR, delimited and padded (PS3.5 §6.2, §6.4, relying on
//! the rows of Table 6.2-1 that [`Vr::repertoire`], [`Vr::value_length`], [`Vr::padding`] and
//! [`Vr::is_backslash_delimited`] hold).
//!
//! Every string goes through [`encode_text`], which alone knows the VR, the character set and all
//! the values of a field at once: what code extensions need for their resets at delimiters
//! (PS3.5 §6.1.2.5.3).

use std::borrow::Cow;

use crate::core::{Tag, Uid, UidError, ValueLength, Vr};

use crate::object::charset::{EncodeError, SpecificCharacterSet};
use crate::object::date_time::{Date, DateTime, Time};
use crate::object::element::{DataElement, expected_vrs};
use crate::object::number::{parse_decimal_string, parse_integer_string};
use crate::object::numeric::LeValue;
use crate::object::person_name::PersonName;
use crate::object::text::TextError;

/// The character-string VRs: those [`DataElement::from_strs`] encodes.
pub(in crate::object) const TEXT_VRS: &[Vr] = &[
    Vr::Ae,
    Vr::As,
    Vr::Cs,
    Vr::Da,
    Vr::Ds,
    Vr::Dt,
    Vr::Is,
    Vr::Lo,
    Vr::Lt,
    Vr::Pn,
    Vr::Sh,
    Vr::St,
    Vr::Tm,
    Vr::Uc,
    Vr::Ui,
    Vr::Ur,
    Vr::Ut,
];

/// The most bytes a value field can hold: a length field is 32 bits, and all ones means undefined
/// length (PS3.5 §7.1.3), so an even length ends here. Table 6.2-1 gives the VRs with a limit of
/// their own a lower one.
const MAX_FIELD_LEN: usize = 0xFFFF_FFFE;

/// Why a value could not be set: a typed setter of [`Dataset`](crate::object::Dataset) or a
/// constructor such as [`DataElement::from_strs`] refuses what is not a conformant value of the VR,
/// and repairs nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum SetError {
    /// The dictionary gives no VR for the tag: it is private or unknown, or an entry without one
    /// such as the item tags. Give the VR yourself: [`DataElement::from_strs`] and the like.
    #[error("the dictionary gives no VR for {tag}")]
    NoDictionaryVr {
        /// The tag.
        tag: Tag,
    },

    /// The setter encodes none of the VRs the element has.
    #[error(
        "{tag} has VR {}, this setter encodes {}",
        expected_vrs(vrs),
        expected_vrs(encodes)
    )]
    VrMismatch {
        /// The tag.
        tag: Tag,
        /// The VRs of the element: those of its dictionary entry, or the one given.
        vrs: &'static [Vr],
        /// The VRs the setter encodes.
        encodes: &'static [Vr],
    },

    /// Value number `index` is not a conformant value of the VR: a character outside the VR's
    /// repertoire, a delimiter inside a value, or text that does not parse.
    #[error("value {index} is not a valid {vr} value: {source}")]
    InvalidValue {
        /// The zero-based value number.
        index: usize,
        /// The VR.
        vr: Vr,
        /// What is wrong with it.
        source: TextError,
    },

    /// Value number `index` has a character the Specific Character Set cannot encode.
    #[error("value {index} has a character at offset {offset} the character set cannot encode")]
    Unencodable {
        /// The zero-based value number.
        index: usize,
        /// The character's byte offset in the value.
        offset: usize,
    },

    /// The value is charset-sensitive and the character set is one this library cannot encode
    /// (see [`SpecificCharacterSet::Unsupported`]).
    #[error("the Specific Character Set is not supported")]
    UnsupportedCharacterSet,

    /// The value is charset-sensitive and the data set's own Specific Character Set (0008,0005)
    /// was left unread, so what to encode it in is not known. Load that element first. An empty
    /// field needs no character set and is not refused. Only the data set's own element is looked
    /// at: an item under a parent whose set was left unread sees what that parent
    /// [reports](crate::object::Dataset::character_set).
    #[error("the Specific Character Set was left unread; load it first")]
    Deferred,

    /// Value number `index`, or a component group of it for PN, or the whole value field, is
    /// longer than the VR's Length of Value allows (PS3.5 Table 6.2-1).
    #[error("value {index} is {len} long, more than the {max} that {vr} allows")]
    ValueTooLong {
        /// The zero-based value number; for the whole field, the last.
        index: usize,
        /// The VR.
        vr: Vr,
        /// The length, in the unit of the VR's limit: bytes or characters.
        len: usize,
        /// The VR's limit.
        max: usize,
    },

    /// The element is there and holds no items: its value is no sequence.
    #[error("{tag} is not a sequence")]
    NotASequence {
        /// The tag.
        tag: Tag,
    },

    /// The sequence has no item at `index`, or `index` is beyond where one can be inserted.
    #[error("{tag} has {len} items, no index {index}")]
    ItemOutOfRange {
        /// The sequence's tag.
        tag: Tag,
        /// The index asked for.
        index: usize,
        /// The number of items the sequence has.
        len: usize,
    },
}

/// A number a binary VR holds: `u16`, `i16`, `u32`, `i32`, `u64`, `i64`, `f32` or `f64`, for
/// [`DataElement::from_numbers`]. Sealed: the set is what PS3.5 Table 6.2-1 defines.
pub trait NumericValue: LeValue {}

impl NumericValue for u16 {}
impl NumericValue for i16 {}
impl NumericValue for u32 {}
impl NumericValue for i32 {}
impl NumericValue for u64 {}
impl NumericValue for i64 {}
impl NumericValue for f32 {}
impl NumericValue for f64 {}

impl DataElement<'_> {
    /// Creates an element of the character-string VR `vr` from its values, encoded under
    /// `charset` if the VR is one Specific Character Set applies to (PS3.5 §6.1.2.3), delimited
    /// and padded to even length (PS3.5 §6.2, §6.4). This is the explicit-VR path of
    /// [`Dataset::set_strs`](crate::object::Dataset::set_strs), for private tags and for a VR other
    /// than the dictionary's; it validates the same, and that method says how.
    ///
    /// # Errors
    /// Those of [`Dataset::set_strs`](crate::object::Dataset::set_strs), and
    /// [`SetError::VrMismatch`] if `vr` is no character-string VR. A tag is not looked up.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::{Tag, Vr};
    /// use dcmkit::object::{DataElement, SpecificCharacterSet};
    ///
    /// let private = Tag::new(0x0009, 0x1001);
    /// let latin1 = SpecificCharacterSet::IsoIr100;
    /// let element = DataElement::from_strs(private, Vr::Lo, latin1, &["Müller", "Li"])?;
    /// assert_eq!(element.value_bytes(), Some(&b"M\xFCller\\Li "[..]));
    /// # Ok::<(), dcmkit::object::SetError>(())
    /// ```
    pub fn from_strs<S: AsRef<str>>(
        tag: Tag,
        vr: Vr,
        charset: SpecificCharacterSet,
        values: &[S],
    ) -> Result<Self, SetError> {
        if !TEXT_VRS.contains(&vr) {
            return Err(mismatch(tag, vr, TEXT_VRS));
        }
        Ok(Self::bytes(tag, vr, encode_text(vr, charset, values)?))
    }

    /// Creates an element of the binary VR `vr` from its values, in little-endian byte order,
    /// which is what a data set holds (see [`Value::Bytes`](crate::object::Value::Bytes)). `T` goes
    /// with the same VRs as the accessor that reads it: `u16` with US and OW
    /// ([`as_u16s`](Self::as_u16s)), and so on. No values give a zero-length value.
    ///
    /// # Errors
    /// [`SetError::VrMismatch`] if `T` does not go with `vr`, and [`SetError::ValueTooLong`] if
    /// the values do not fit a length field.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{DataElement, SetError};
    ///
    /// let element = DataElement::from_numbers(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Ss, &[-2_i16])?;
    /// assert_eq!(element.as_i16s()?.as_ref(), [-2]);
    /// assert!(matches!(
    ///     DataElement::from_numbers(tags::ROWS, Vr::Us, &[1_i16]),
    ///     Err(SetError::VrMismatch { .. })
    /// ));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_numbers<T: NumericValue>(tag: Tag, vr: Vr, values: &[T]) -> Result<Self, SetError> {
        if !T::VRS.contains(&vr) {
            return Err(mismatch(tag, vr, T::VRS));
        }
        check_field_len(
            vr,
            values.len(),
            values.len().saturating_mul(size_of::<T>()),
        )?;
        let mut field = Vec::with_capacity(size_of_val(values));
        for value in values {
            value.append_le(&mut field);
        }
        Ok(Self::bytes(tag, vr, field))
    }

    /// Creates an element with VR `vr`, which must be AT, from its values: each a `(group,
    /// element)` pair of little-endian `u16`s (PS3.5 Table 6.2-1).
    ///
    /// # Errors
    /// [`SetError::VrMismatch`] for another VR, and [`SetError::ValueTooLong`] if the values do
    /// not fit a length field.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::DataElement;
    ///
    /// let pointer = DataElement::from_tags(tags::FRAME_INCREMENT_POINTER, Vr::At, &[tags::FRAME_TIME])?;
    /// assert_eq!(pointer.as_tags()?, [tags::FRAME_TIME]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_tags(tag: Tag, vr: Vr, values: &[Tag]) -> Result<Self, SetError> {
        if vr != Vr::At {
            return Err(mismatch(tag, vr, &[Vr::At]));
        }
        check_field_len(vr, values.len(), values.len().saturating_mul(4))?;
        let mut field = Vec::with_capacity(values.len().saturating_mul(4));
        for value in values {
            value.group.append_le(&mut field);
            value.element.append_le(&mut field);
        }
        Ok(Self::bytes(tag, vr, field))
    }
}

/// The VR a setter that encodes `encodes` uses for `tag`: the first of its dictionary entry's VRs,
/// in the standard's order, that is one of those.
pub(in crate::object) fn dictionary_vr(tag: Tag, encodes: &'static [Vr]) -> Result<Vr, SetError> {
    let vrs = crate::dictionary::get(tag)
        .map(|entry| entry.vrs)
        .filter(|vrs| !vrs.is_empty())
        .ok_or(SetError::NoDictionaryVr { tag })?;
    vrs.iter()
        .copied()
        .find(|vr| encodes.contains(vr))
        .ok_or(SetError::VrMismatch { tag, vrs, encodes })
}

/// The refusal of `vr`, given for `tag`, by what encodes only `encodes`.
fn mismatch(tag: Tag, vr: Vr, encodes: &'static [Vr]) -> SetError {
    // Each VR as a slice of its own, without keeping a table of them: `ALL` has them all.
    let at = Vr::ALL.iter().position(|&other| other == vr);
    let vrs = at.map_or(Vr::ALL, |at| &Vr::ALL[at..=at]);
    SetError::VrMismatch { tag, vrs, encodes }
}

/// Encodes the values of a field of the character-string VR `vr` under `charset`, which applies if
/// the VR is charset-sensitive, delimited and padded: the one way a string gets into a value field.
///
/// A field whose values are all empty, or that has none, is zero-length, since that is what it
/// reads as (PS3.5 §6.4, [`split_values`](crate::object::split_values)); it needs no character set.
/// An empty value among others stays, as `split_values` keeps it, whatever the VR.
pub(in crate::object) fn encode_text<S: AsRef<str>>(
    vr: Vr,
    charset: SpecificCharacterSet,
    values: &[S],
) -> Result<Vec<u8>, SetError> {
    if !vr.is_backslash_delimited() && values.len() > 1 {
        return Err(SetError::InvalidValue {
            index: 1,
            vr,
            source: TextError::TooManyComponents { max: 1 },
        });
    }
    if values.iter().all(|value| value.as_ref().is_empty()) {
        return Ok(Vec::new());
    }
    let charset = if vr.uses_specific_character_set() {
        charset
    } else {
        SpecificCharacterSet::Default
    };
    let mut field = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            field.push(b'\\');
        }
        field.extend_from_slice(&encode_value(vr, charset, index, value.as_ref())?);
    }
    if !field.len().is_multiple_of(2) {
        field.extend(vr.padding());
    }
    check_field_len(vr, values.len(), field.len())?;
    Ok(field)
}

/// Validates value number `index` of VR `vr` and encodes it under `charset`.
fn encode_value(
    vr: Vr,
    charset: SpecificCharacterSet,
    index: usize,
    value: &str,
) -> Result<Cow<'_, [u8]>, SetError> {
    // An empty value is no value of the VR to validate: a field may hold one among others.
    if value.is_empty() {
        return Ok(Cow::Borrowed(&[]));
    }
    let invalid = |source| SetError::InvalidValue { index, vr, source };
    if let Some((offset, _)) = value.char_indices().find(|&(_, c)| !permitted(vr, c)) {
        return Err(invalid(TextError::InvalidCharacter { offset }));
    }
    // The delimiter is a byte: ISO_IR 13 has its yen sign there, which is no backslash in the
    // text, and under code extensions a two-byte character may hold it, which is no delimiter.
    let encoded = charset
        .encode_value(vr, value)
        .map_err(|error| match error {
            EncodeError::Unencodable { offset } => SetError::Unencodable { index, offset },
            EncodeError::Delimiter { offset } => invalid(TextError::InvalidCharacter { offset }),
            EncodeError::Unsupported => SetError::UnsupportedCharacterSet,
        })?;
    check_value_len(vr, index, value, encoded.len())?;
    check_syntax(vr, value).map_err(invalid)?;
    Ok(encoded)
}

/// Whether the character `c` may be in a value of `vr` at all (PS3.5 Table 6.2-1, as [`Vr`]
/// records it; §6.4 for the delimiter). NUL would read as padding, and ESC is of no use to a
/// repertoire without code extensions, so they are controls like the others.
fn permitted(vr: Vr, c: char) -> bool {
    if c.is_control() {
        return matches!(vr, Vr::Lt | Vr::St | Vr::Ut) && matches!(c, '\t' | '\n' | '\x0C' | '\r');
    }
    if c == '\\' && vr.is_backslash_delimited() {
        return false;
    }
    match vr {
        Vr::Cs => c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, ' ' | '_'),
        _ if vr.uses_specific_character_set() => true,
        _ => c.is_ascii(),
    }
}

/// Checks a value against the VR's Length of Value (PS3.5 Table 6.2-1): a too short one of a fixed
/// length is left to its syntax. PN's limit is per component group.
fn check_value_len(vr: Vr, index: usize, value: &str, encoded: usize) -> Result<(), SetError> {
    let too_long = |len, max| SetError::ValueTooLong {
        index,
        vr,
        len,
        max: usize::try_from(max).unwrap_or(usize::MAX),
    };
    match vr.value_length() {
        ValueLength::Fixed(max) | ValueLength::MaxBytes(max) => {
            if u64::try_from(encoded).unwrap_or(u64::MAX) > u64::from(max) {
                return Err(too_long(encoded, max));
            }
        }
        ValueLength::MaxChars(max) => {
            let parts: &mut dyn Iterator<Item = &str> = if vr == Vr::Pn {
                &mut value.split('=')
            } else {
                &mut std::iter::once(value)
            };
            for part in parts {
                let len = part.chars().count();
                if u64::try_from(len).unwrap_or(u64::MAX) > u64::from(max) {
                    return Err(too_long(len, max));
                }
            }
        }
        ValueLength::Any => {}
    }
    Ok(())
}

/// Checks a whole value field of `count` values, padding included, against what a length field
/// holds (PS3.5 §7.1.3) and the VR's own limit if it is about the field rather than a value.
fn check_field_len(vr: Vr, count: usize, len: usize) -> Result<(), SetError> {
    let max = match vr.value_length() {
        ValueLength::MaxBytes(max) if max > 0xFFFF => usize::try_from(max).unwrap_or(usize::MAX),
        _ => MAX_FIELD_LEN,
    };
    if len > max {
        return Err(SetError::ValueTooLong {
            index: count.saturating_sub(1),
            vr,
            len,
            max,
        });
    }
    Ok(())
}

/// Checks a value of a VR with a syntax against its parser, the one reading it goes through.
fn check_syntax(vr: Vr, value: &str) -> Result<(), TextError> {
    match vr {
        // Spaces alone are the padding of nothing, which names no application entity.
        Vr::Ae if value.trim_matches(' ').is_empty() => Err(TextError::Empty),
        Vr::As => check_age(value),
        Vr::Da => value.parse::<Date>().map(drop),
        Vr::Ds => parse_decimal_string(value).map(drop),
        Vr::Dt => value.parse::<DateTime>().map(drop),
        Vr::Is => parse_integer_string(value).map(drop),
        Vr::Pn => PersonName::parse(value).map(drop),
        Vr::Tm => value.parse::<Time>().map(drop),
        Vr::Ui => Uid::new(value).map(drop).map_err(uid_error),
        Vr::Ur => check_uri(value),
        _ => Ok(()),
    }
}

/// An Age String: exactly three digits and one of `D`, `W`, `M`, `Y` (PS3.5 Table 6.2-1).
fn check_age(value: &str) -> Result<(), TextError> {
    let bytes = value.as_bytes();
    let [a, b, c, unit] = bytes else {
        return Err(if bytes.is_empty() {
            TextError::Empty
        } else {
            TextError::InvalidLength { len: bytes.len() }
        });
    };
    if let Some(offset) = [a, b, c].iter().position(|digit| !digit.is_ascii_digit()) {
        return Err(TextError::InvalidCharacter { offset });
    }
    if !matches!(unit, b'D' | b'W' | b'M' | b'Y') {
        return Err(TextError::InvalidCharacter { offset: 3 });
    }
    Ok(())
}

/// A URI or URL has no spaces, but for trailing ones, which are padding.
fn check_uri(value: &str) -> Result<(), TextError> {
    match value.trim_end_matches(' ').find(' ') {
        Some(offset) => Err(TextError::InvalidCharacter { offset }),
        None => Ok(()),
    }
}

/// What is wrong with a UID (PS3.5 §9.1), in the terms of the other VRs.
fn uid_error(error: UidError) -> TextError {
    match error {
        UidError::Empty => TextError::Empty,
        UidError::TooLong { len } => TextError::TooLong {
            len,
            max: Uid::MAX_LEN,
        },
        UidError::InvalidCharacter { offset, .. } => TextError::InvalidCharacter { offset },
        _ => TextError::InvalidFormat,
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FIELD_LEN, SetError, TEXT_VRS, check_field_len, encode_text};
    use crate::core::{CharacterRepertoire, Tag, Vr};
    use crate::dictionary::tags;
    use crate::object::charset::SpecificCharacterSet as Cs;
    use crate::object::element::{DataElement, ValueError};
    use crate::object::text::{TextError, split_values};

    fn text(vr: Vr, values: &[&str]) -> Result<Vec<u8>, SetError> {
        encode_text(vr, Cs::Default, values)
    }

    fn invalid(index: usize, vr: Vr, source: TextError) -> Result<Vec<u8>, SetError> {
        Err(SetError::InvalidValue { index, vr, source })
    }

    fn bad_char(vr: Vr, offset: usize) -> Result<Vec<u8>, SetError> {
        invalid(0, vr, TextError::InvalidCharacter { offset })
    }

    #[test]
    fn the_text_vrs_are_those_with_a_repertoire() {
        // Covers: REQ-OBJ-0011
        let with_repertoire: Vec<Vr> = Vr::ALL
            .iter()
            .copied()
            .filter(|vr| vr.repertoire() != CharacterRepertoire::NotApplicable)
            .collect();
        assert_eq!(TEXT_VRS, with_repertoire);
    }

    #[test]
    fn values_are_delimited_and_padded_by_vr() {
        // Covers: REQ-OBJ-0011
        assert_eq!(text(Vr::Cs, &["A", "B"]).unwrap(), b"A\\B ");
        assert_eq!(text(Vr::Cs, &["AB"]).unwrap(), b"AB");
        assert_eq!(text(Vr::Ui, &["1.2.3"]).unwrap(), b"1.2.3\0");
        assert_eq!(text(Vr::Ui, &["1.2", "1.2.3"]).unwrap(), b"1.2\\1.2.3\0");
        assert_eq!(text(Vr::Lt, &["a\\b"]).unwrap(), b"a\\b ");
    }

    #[test]
    fn empty_values_follow_what_they_read_as() {
        // Covers: REQ-OBJ-0011
        let none: [&str; 0] = [];
        assert_eq!(text(Vr::Lo, &none).unwrap(), b"");
        assert_eq!(text(Vr::Lo, &[""]).unwrap(), b"");
        assert_eq!(text(Vr::Lo, &["", ""]).unwrap(), b"", "delimiters alone");
        assert_eq!(text(Vr::Lo, &["", "A"]).unwrap(), b"\\A");
        assert_eq!(text(Vr::Lo, &["A", ""]).unwrap(), b"A\\");
        assert_eq!(text(Vr::Lo, &["A", "", "B"]).unwrap(), b"A\\\\B");
        for (values, field) in [
            (&[""][..], &b""[..]),
            (&["", "A"][..], b"\\A"),
            (&["A", ""][..], b"A\\"),
        ] {
            let read = split_values(Vr::Lo, field).unwrap();
            let expected: Vec<&[u8]> = if values == [""] {
                vec![]
            } else {
                values.iter().map(|v| v.as_bytes()).collect()
            };
            assert_eq!(read, expected, "{values:?}");
        }

        // The whole field may be empty in a VR with a form too: a Type 2 element.
        assert_eq!(text(Vr::Da, &[""]).unwrap(), b"");
        assert_eq!(text(Vr::Da, &none).unwrap(), b"");
        assert_eq!(text(Vr::Ui, &["", ""]).unwrap(), b"");
        // And an empty value among others stays there.
        assert_eq!(text(Vr::Ds, &["1", "", "2"]).unwrap(), b"1\\\\2");
        assert_eq!(text(Vr::Ds, &["1", ""]).unwrap(), b"1\\");
        assert_eq!(text(Vr::Da, &["", "20200101"]).unwrap(), b"\\20200101 ");
        assert_eq!(text(Vr::Ui, &["1.2", ""]).unwrap(), b"1.2\\");
        for (vr, value) in [
            (Vr::As, "045Y"),
            (Vr::Dt, "2007"),
            (Vr::Is, "1"),
            (Vr::Tm, "10"),
        ] {
            assert!(text(vr, &["", value]).is_ok(), "{vr}");
        }
        let spacing =
            DataElement::from_strs(tags::PIXEL_SPACING, Vr::Ds, Cs::Default, &["1", "", "2"])
                .unwrap();
        assert_eq!(spacing.strings().unwrap(), ["1", "", "2"]);
        assert_eq!(
            spacing.decimals(),
            Err(ValueError::Parse {
                index: 1,
                vr: Vr::Ds,
                source: TextError::Empty
            }),
            "the typed accessor reports it"
        );
        // An empty name parses, too.
        assert_eq!(text(Vr::Pn, &["", "A^B"]).unwrap(), b"\\A^B");
        // And an empty field needs no character set.
        assert_eq!(encode_text(Vr::Lo, Cs::Unsupported, &[""]).unwrap(), b"");
    }

    #[test]
    fn a_value_of_only_spaces_is_refused_where_it_means_nothing_else() {
        // Covers: REQ-OBJ-0011
        assert_eq!(
            text(Vr::Ae, &["    "]),
            invalid(0, Vr::Ae, TextError::Empty)
        );
        assert_eq!(
            text(Vr::Ae, &["A", " "]),
            invalid(1, Vr::Ae, TextError::Empty)
        );
        assert_eq!(text(Vr::Ds, &["  "]), invalid(0, Vr::Ds, TextError::Empty));
        assert_eq!(text(Vr::Is, &["  "]), invalid(0, Vr::Is, TextError::Empty));
        for (vr, value) in [
            (Vr::Da, "        "),
            (Vr::Tm, "  "),
            (Vr::Dt, "    "),
            (Vr::Ui, "  "),
            (Vr::As, "    "),
        ] {
            assert!(text(vr, &[value]).is_err(), "{vr}");
        }
        // In the rest it is a value: a field that holds something, and reads as nothing.
        for vr in [
            Vr::Cs,
            Vr::Lo,
            Vr::Sh,
            Vr::St,
            Vr::Lt,
            Vr::Ut,
            Vr::Uc,
            Vr::Pn,
            Vr::Ur,
        ] {
            let field = text(vr, &["  "]).unwrap();
            assert_eq!(field, b"  ", "{vr}");
            assert_eq!(split_values(vr, &field), Some(vec![]), "{vr}");
        }
    }

    #[test]
    fn a_single_valued_vr_takes_one_value() {
        // Covers: REQ-OBJ-0011
        for vr in [Vr::Lt, Vr::St, Vr::Ut, Vr::Ur] {
            assert_eq!(
                text(vr, &["a", "b"]),
                invalid(1, vr, TextError::TooManyComponents { max: 1 }),
                "{vr}"
            );
        }
    }

    #[test]
    fn a_delimiter_in_a_value_is_refused_where_it_delimits() {
        // Covers: REQ-OBJ-0011
        for vr in [Vr::Lo, Vr::Sh, Vr::Pn, Vr::Uc, Vr::Ae, Vr::Cs] {
            assert_eq!(text(vr, &["A\\B"]), bad_char(vr, 1), "{vr}");
        }
        assert_eq!(
            text(Vr::Ds, &["1\\2"]),
            bad_char(Vr::Ds, 1),
            "the delimiter, whatever the parser would say"
        );
        for vr in [Vr::Lt, Vr::St, Vr::Ut, Vr::Ur] {
            assert!(text(vr, &["A\\B"]).is_ok(), "{vr}");
        }
    }

    #[test]
    fn the_yen_sign_is_the_delimiter_byte_under_iso_ir_13() {
        // Covers: REQ-OBJ-0011
        for vr in [Vr::Lo, Vr::Sh, Vr::Pn, Vr::Uc] {
            assert_eq!(
                encode_text(vr, Cs::IsoIr13, &["ｱ¥"]),
                bad_char(vr, 3),
                "{vr}: the offset is in the text"
            );
        }
        for vr in [Vr::Lt, Vr::St, Vr::Ut] {
            assert_eq!(encode_text(vr, Cs::IsoIr13, &["¥"]).unwrap(), b"\x5C ");
        }
        assert_eq!(
            encode_text(Vr::Lo, Cs::IsoIr13, &["‾"]).unwrap(),
            b"\x7E ",
            "the overline is no delimiter"
        );
        // A backslash there is no character of the repertoire.
        assert_eq!(
            encode_text(Vr::Lt, Cs::IsoIr13, &["\\"]),
            Err(SetError::Unencodable {
                index: 0,
                offset: 0
            })
        );
    }

    #[test]
    fn control_characters_are_refused_but_for_those_the_text_vrs_permit() {
        // Covers: REQ-OBJ-0011
        for vr in [Vr::Lt, Vr::St, Vr::Ut] {
            assert!(text(vr, &["a\tb\nc\x0Cd\re"]).is_ok(), "{vr}");
        }
        for vr in [
            Vr::Lo,
            Vr::Sh,
            Vr::Pn,
            Vr::Uc,
            Vr::Ae,
            Vr::Cs,
            Vr::Lt,
            Vr::St,
            Vr::Ut,
            Vr::Ur,
        ] {
            for control in ['\0', '\x01', '\x1B', '\x7F', '\u{85}'] {
                assert_eq!(text(vr, &[&format!("A{control}")]), bad_char(vr, 1), "{vr}");
            }
        }
        for vr in [Vr::Lo, Vr::Sh, Vr::Pn, Vr::Uc, Vr::Ae, Vr::Cs, Vr::Ur] {
            for control in ['\t', '\n', '\x0C', '\r'] {
                assert_eq!(text(vr, &[&format!("A{control}")]), bad_char(vr, 1), "{vr}");
            }
        }
    }

    #[test]
    fn iso_ir_13_has_the_controls_and_each_vr_still_decides() {
        // Covers: REQ-OBJ-0011
        for vr in [Vr::Lt, Vr::St, Vr::Ut] {
            assert_eq!(
                encode_text(vr, Cs::IsoIr13, &["a\tb\nc\x0Cd\re"]).unwrap(),
                b"a\tb\nc\x0Cd\re ",
                "{vr}"
            );
        }
        for vr in [Vr::Sh, Vr::Lo, Vr::Pn, Vr::Uc] {
            for control in ['\t', '\n', '\x0C', '\r', '\x1B'] {
                assert_eq!(
                    encode_text(vr, Cs::IsoIr13, &[&format!("A{control}")]),
                    bad_char(vr, 1),
                    "{vr}"
                );
            }
        }
    }

    #[test]
    fn the_default_repertoire_vrs_ignore_the_character_set() {
        // Covers: REQ-OBJ-0011
        assert_eq!(
            encode_text(Vr::Ae, Cs::IsoIr100, &["é"]),
            bad_char(Vr::Ae, 0),
            "outside the VR's repertoire"
        );
        assert_eq!(
            encode_text(Vr::Ae, Cs::Unsupported, &["STORE"]).unwrap(),
            b"STORE "
        );
        assert_eq!(
            encode_text(Vr::Ui, Cs::IsoIr13, &["1.2\\3"]),
            bad_char(Vr::Ui, 3)
        );
    }

    #[test]
    fn each_vr_keeps_its_repertoire_and_syntax() {
        // Covers: REQ-OBJ-0011
        assert_eq!(text(Vr::Cs, &["A_1 B"]).unwrap(), b"A_1 B ");
        assert_eq!(text(Vr::Cs, &["ab"]), bad_char(Vr::Cs, 0));
        assert_eq!(text(Vr::Ae, &["my ae"]).unwrap(), b"my ae ");

        assert_eq!(text(Vr::As, &["045Y"]).unwrap(), b"045Y");
        for unit in ["D", "W", "M", "Y"] {
            assert!(text(Vr::As, &[&format!("001{unit}")]).is_ok());
        }
        assert_eq!(
            text(Vr::As, &["04Y"]),
            invalid(0, Vr::As, TextError::InvalidLength { len: 3 })
        );
        assert_eq!(text(Vr::As, &["0a5Y"]), bad_char(Vr::As, 1));
        assert_eq!(text(Vr::As, &["045Z"]), bad_char(Vr::As, 3));

        assert!(text(Vr::Ui, &["1.2.840.10008"]).is_ok());
        assert_eq!(
            text(Vr::Ui, &["1.02"]),
            invalid(0, Vr::Ui, TextError::InvalidFormat)
        );
        assert_eq!(text(Vr::Ui, &["1.a"]), bad_char(Vr::Ui, 2));
        assert_eq!(
            text(Vr::Ui, &["1.2 "]),
            bad_char(Vr::Ui, 3),
            "a UI is padded with NUL, and that by this function"
        );

        assert_eq!(text(Vr::Ds, &["1,5"]), bad_char(Vr::Ds, 1));
        assert_eq!(
            text(Vr::Ds, &["1.2.3"]),
            invalid(0, Vr::Ds, TextError::InvalidFormat)
        );
        assert_eq!(text(Vr::Is, &["1.5"]), bad_char(Vr::Is, 1));
        assert_eq!(
            text(Vr::Is, &["2147483648"]),
            invalid(0, Vr::Is, TextError::OutOfRange)
        );
        assert!(text(Vr::Ds, &[" 1.5 "]).is_ok(), "spaces are permitted");
        assert_eq!(text(Vr::Da, &["2020-101"]), bad_char(Vr::Da, 4));
        assert_eq!(
            text(Vr::Da, &["20200230"]),
            invalid(
                0,
                Vr::Da,
                TextError::ComponentOutOfRange { component: "day" }
            )
        );
        assert!(text(Vr::Tm, &["101010.5"]).is_ok());
        assert_eq!(
            text(Vr::Tm, &["2500"]),
            invalid(
                0,
                Vr::Tm,
                TextError::ComponentOutOfRange { component: "hour" }
            )
        );
        assert!(text(Vr::Dt, &["2007-0500"]).is_ok());
        assert_eq!(text(Vr::Dt, &["20x7"]), bad_char(Vr::Dt, 2));

        assert_eq!(
            text(Vr::Pn, &["a^b^c^d^e^f"]),
            invalid(0, Vr::Pn, TextError::TooManyComponents { max: 5 })
        );
        assert_eq!(
            text(Vr::Pn, &["a=b=c=d"]),
            invalid(0, Vr::Pn, TextError::TooManyComponents { max: 3 })
        );

        assert_eq!(text(Vr::Ur, &["http://a/b  "]).unwrap(), b"http://a/b  ");
        assert_eq!(text(Vr::Ur, &["http://a b"]), bad_char(Vr::Ur, 8));
        assert_eq!(text(Vr::Ur, &[" http://a"]), bad_char(Vr::Ur, 0));
    }

    #[test]
    fn lengths_are_counted_in_the_unit_of_the_vr() {
        // Covers: REQ-OBJ-0011
        let too_long = |vr, len, max| {
            Err(SetError::ValueTooLong {
                index: 0,
                vr,
                len,
                max,
            })
        };
        // Characters, however many bytes they encode to.
        let umlauts = "ü".repeat(16);
        assert!(encode_text(Vr::Sh, Cs::IsoIr192, &[&umlauts]).is_ok());
        assert_eq!(
            encode_text(Vr::Sh, Cs::IsoIr192, &[&"ü".repeat(17)]),
            too_long(Vr::Sh, 17, 16)
        );
        assert_eq!(text(Vr::Lo, &[&"a".repeat(65)]), too_long(Vr::Lo, 65, 64));
        assert_eq!(
            text(Vr::St, &[&"a".repeat(1025)]),
            too_long(Vr::St, 1025, 1024)
        );
        assert_eq!(
            text(Vr::Lt, &[&"a".repeat(10241)]),
            too_long(Vr::Lt, 10241, 10240)
        );
        // Bytes.
        assert_eq!(text(Vr::Ae, &[&"A".repeat(17)]), too_long(Vr::Ae, 17, 16));
        assert_eq!(text(Vr::Cs, &[&"A".repeat(17)]), too_long(Vr::Cs, 17, 16));
        assert_eq!(text(Vr::Ds, &[&"1".repeat(17)]), too_long(Vr::Ds, 17, 16));
        assert_eq!(text(Vr::Is, &[&"1".repeat(13)]), too_long(Vr::Is, 13, 12));
        assert_eq!(text(Vr::Ui, &[&"1".repeat(65)]), too_long(Vr::Ui, 65, 64));
        assert_eq!(text(Vr::Da, &["202001011"]), too_long(Vr::Da, 9, 8));
        assert_eq!(text(Vr::As, &["0045Y"]), too_long(Vr::As, 5, 4));
        assert_eq!(text(Vr::Tm, &[&"1".repeat(15)]), too_long(Vr::Tm, 15, 14));
        assert_eq!(text(Vr::Dt, &[&"1".repeat(27)]), too_long(Vr::Dt, 27, 26));

        // PN: per component group.
        let group = "a".repeat(64);
        assert!(text(Vr::Pn, &[&format!("{group}={group}={group}")]).is_ok());
        assert_eq!(
            text(Vr::Pn, &[&format!("{group}=a{group}")]),
            too_long(Vr::Pn, 65, 64)
        );
        // The limit is on each value, not the field.
        let value = "a".repeat(64);
        assert_eq!(
            text(Vr::Lo, &[&value, &value]).unwrap().len(),
            130,
            "two values, a delimiter, a pad"
        );
    }

    #[test]
    fn the_field_must_fit_a_length_field() {
        // Covers: REQ-OBJ-0011
        // What could not be built in a test: only the check.
        // Two past the largest length field: on a 32-bit target `usize` ends at one past it, which the
        // saturation keeps from overflowing, and which is over the maximum all the same.
        let past = MAX_FIELD_LEN.saturating_add(2);
        assert_eq!(check_field_len(Vr::Ut, 1, MAX_FIELD_LEN), Ok(()));
        assert_eq!(
            check_field_len(Vr::Ut, 1, past),
            Err(SetError::ValueTooLong {
                index: 0,
                vr: Vr::Ut,
                len: past,
                max: MAX_FIELD_LEN
            })
        );
        assert_eq!(
            check_field_len(Vr::Lo, 3, MAX_FIELD_LEN),
            Ok(()),
            "values add up"
        );
        assert_eq!(
            check_field_len(Vr::Lo, 3, past),
            Err(SetError::ValueTooLong {
                index: 2,
                vr: Vr::Lo,
                len: past,
                max: MAX_FIELD_LEN
            }),
            "the last value is the one that does not fit"
        );
        assert!(check_field_len(Vr::Ow, 1, past).is_err());
        assert!(check_field_len(Vr::Of, 1, 0xFFFF_FFFC).is_ok());
        assert!(
            check_field_len(Vr::Of, 1, 0xFFFF_FFFE).is_err(),
            "its own limit"
        );
        assert!(check_field_len(Vr::Us, 1, MAX_FIELD_LEN).is_ok());
    }

    #[test]
    fn the_character_set_applies_and_refuses_what_it_lacks() {
        // Covers: REQ-OBJ-0011
        assert_eq!(
            encode_text(Vr::Lo, Cs::IsoIr100, &["Müller"]).unwrap(),
            b"M\xFCller"
        );
        assert_eq!(
            encode_text(Vr::Lo, Cs::Default, &["a", "Mü"]),
            Err(SetError::Unencodable {
                index: 1,
                offset: 1
            })
        );
        assert_eq!(
            encode_text(Vr::Lo, Cs::Unsupported, &["abc"]),
            Err(SetError::UnsupportedCharacterSet)
        );
    }

    #[test]
    fn the_explicit_vr_constructors_check_the_vr() {
        // Covers: REQ-OBJ-0011
        let private = Tag::new(0x0009, 0x1001);
        assert_eq!(
            DataElement::from_strs(private, Vr::Ob, Cs::Default, &["a"]),
            Err(SetError::VrMismatch {
                tag: private,
                vrs: &[Vr::Ob],
                encodes: TEXT_VRS
            })
        );
        assert_eq!(
            DataElement::from_numbers(private, Vr::Ss, &[1_u16]),
            Err(SetError::VrMismatch {
                tag: private,
                vrs: &[Vr::Ss],
                encodes: &[Vr::Us, Vr::Ow]
            })
        );
        assert_eq!(
            DataElement::from_tags(private, Vr::Ul, &[tags::ROWS]),
            Err(SetError::VrMismatch {
                tag: private,
                vrs: &[Vr::Ul],
                encodes: &[Vr::At]
            })
        );
        assert_eq!(
            SetError::VrMismatch {
                tag: tags::ROWS,
                vrs: &[Vr::Us],
                encodes: &[Vr::Fd, Vr::Od]
            }
            .to_string(),
            "(0028,0010) has VR US, this setter encodes FD or OD"
        );
    }

    #[test]
    fn binary_vrs_are_written_little_endian_and_read_back_by_the_same_pairs() {
        // Covers: REQ-OBJ-0011
        let tag = tags::ROWS;
        for vr in [Vr::Us, Vr::Ow] {
            let element = DataElement::from_numbers(tag, vr, &[0x1234_u16]).unwrap();
            assert_eq!(element.value_bytes(), Some(&[0x34, 0x12][..]));
            assert_eq!(element.as_u16s().unwrap().as_ref(), [0x1234]);
        }
        let element = DataElement::from_numbers(tag, Vr::Ol, &[1_u32]).unwrap();
        assert_eq!(element.as_u32s().unwrap().as_ref(), [1]);
        let element = DataElement::from_numbers(tag, Vr::Ov, &[1_u64]).unwrap();
        assert_eq!(element.as_u64s().unwrap().as_ref(), [1]);
        let element = DataElement::from_numbers(tag, Vr::Of, &[1.5_f32]).unwrap();
        assert_eq!(element.as_f32s().unwrap().as_ref(), [1.5]);
        let element = DataElement::from_numbers(tag, Vr::Od, &[f64::INFINITY]).unwrap();
        assert_eq!(element.as_f64s().unwrap().as_ref(), [f64::INFINITY]);
        let element = DataElement::from_numbers::<u16>(tag, Vr::Us, &[]).unwrap();
        assert_eq!(element.value_len(), 0);
        let element = DataElement::from_tags(tag, Vr::At, &[tags::FRAME_TIME]).unwrap();
        assert_eq!(element.value_bytes(), Some(&[0x18, 0, 0x63, 0x10][..]));
    }
}
