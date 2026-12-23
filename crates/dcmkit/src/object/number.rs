//! Decimal String (DS) and Integer String (IS) values (PS3.5 Table 6.2-1).

use crate::object::text::{TextError, trim_spaces};

/// The maximum length of a DS value in bytes (PS3.5 Table 6.2-1).
pub(in crate::object) const DS_MAX_LEN: usize = 16;
/// The maximum length of an IS value in bytes (PS3.5 Table 6.2-1).
pub(in crate::object) const IS_MAX_LEN: usize = 12;

/// Parses a Decimal String value: a fixed-point number (`-12.5`) or one in exponential notation
/// (`1.5E-3`, `1e3`), with optional leading sign and leading or trailing spaces, at most
/// 16 characters once the spaces are gone (PS3.5 Table 6.2-1).
///
/// The text is validated against the DS repertoire before it is converted, so `inf`, `NaN` and
/// other spellings a general-purpose float parser accepts are rejected; a value beyond `f64`'s
/// range is [`TextError::OutOfRange`].
///
/// # Examples
/// ```
/// use dcmkit::object::parse_decimal_string;
///
/// assert_eq!(parse_decimal_string("0.5"), Ok(0.5));
/// assert_eq!(parse_decimal_string(" -1.5e2 "), Ok(-150.0));
/// assert!(parse_decimal_string("1.2.3").is_err());
/// ```
pub fn parse_decimal_string(text: &str) -> Result<f64, TextError> {
    let (value, offset) = trim_spaces(text);
    if value.is_empty() {
        return Err(TextError::Empty);
    }
    if value.len() > DS_MAX_LEN {
        return Err(TextError::TooLong {
            len: value.len(),
            max: DS_MAX_LEN,
        });
    }
    if let Some(bad) = value
        .bytes()
        .position(|b| !(b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'E' | b'e' | b'.')))
    {
        return Err(TextError::InvalidCharacter {
            offset: offset + bad,
        });
    }
    let number: f64 = value.parse().map_err(|_| TextError::InvalidFormat)?;
    if number.is_finite() {
        Ok(number)
    } else {
        Err(TextError::OutOfRange)
    }
}

/// Formats `value` as a Decimal String of at most 16 characters, or `None` if it is
/// not finite.
///
/// The shortest text that reads back as exactly `value` is used when it fits; otherwise the
/// text of at most 16 characters that reads back closest to `value`, in plain or exponential
/// notation. Inverse of [`parse_decimal_string`] up to that rounding.
///
/// # Examples
/// ```
/// use dcmkit::object::format_decimal_string;
///
/// assert_eq!(format_decimal_string(0.5), Some("0.5".to_owned()));
/// assert_eq!(format_decimal_string(1e300), Some("1e300".to_owned()));
/// assert_eq!(format_decimal_string(f64::NAN), None);
/// ```
#[must_use]
pub fn format_decimal_string(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let plain = format!("{value}");
    if plain.len() <= DS_MAX_LEN {
        return Some(plain);
    }
    let exponential = format!("{value:e}");
    if exponential.len() <= DS_MAX_LEN {
        return Some(exponential);
    }
    // Neither shortest form fits: give up digits, and take whichever of the plain and exponential
    // forms that fit reads back closest. Precision 0 exponential is at most `-1e-100`, so
    // something always fits.
    let mut best: Option<(String, f64)> = None;
    for precision in (0..DS_MAX_LEN).rev() {
        for text in [
            format!("{value:.precision$}"),
            format!("{value:.precision$e}"),
        ] {
            if text.len() > DS_MAX_LEN {
                continue;
            }
            let Ok(back) = text.parse::<f64>() else {
                continue;
            };
            let error = (back - value).abs();
            if best
                .as_ref()
                .is_none_or(|(_, best_error)| error < *best_error)
            {
                best = Some((text, error));
            }
        }
    }
    best.map(|(text, _)| text)
}

/// Parses an Integer String value: decimal digits with an optional leading sign and leading or
/// trailing spaces, at most 12 characters once the spaces are gone, within the range
/// of a signed 32-bit integer (PS3.5 Table 6.2-1).
///
/// # Examples
/// ```
/// use dcmkit::object::parse_integer_string;
///
/// assert_eq!(parse_integer_string("-17"), Ok(-17));
/// assert_eq!(parse_integer_string(" +2147483647 "), Ok(i32::MAX));
/// assert!(parse_integer_string("2147483648").is_err());
/// ```
pub fn parse_integer_string(text: &str) -> Result<i32, TextError> {
    let (value, offset) = trim_spaces(text);
    if value.is_empty() {
        return Err(TextError::Empty);
    }
    if value.len() > IS_MAX_LEN {
        return Err(TextError::TooLong {
            len: value.len(),
            max: IS_MAX_LEN,
        });
    }
    if let Some(bad) = value
        .bytes()
        .position(|b| !(b.is_ascii_digit() || matches!(b, b'+' | b'-')))
    {
        return Err(TextError::InvalidCharacter {
            offset: offset + bad,
        });
    }
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if digits.is_empty() || digits.bytes().any(|b| !b.is_ascii_digit()) {
        // No digits, or a sign anywhere but first.
        return Err(TextError::InvalidFormat);
    }
    value.parse().map_err(|_| TextError::OutOfRange)
}

#[cfg(test)]
mod tests {
    use super::{
        DS_MAX_LEN, IS_MAX_LEN, format_decimal_string, parse_decimal_string, parse_integer_string,
    };
    use crate::object::text::TextError;
    use proptest::prelude::*;

    #[test]
    fn decimal_strings_in_both_notations() {
        // Covers: REQ-OBJ-0004
        assert_eq!(parse_decimal_string("1"), Ok(1.0));
        assert_eq!(parse_decimal_string("+1"), Ok(1.0));
        assert_eq!(parse_decimal_string("-0.25"), Ok(-0.25));
        assert_eq!(parse_decimal_string(".5"), Ok(0.5));
        assert_eq!(parse_decimal_string("5."), Ok(5.0));
        assert_eq!(parse_decimal_string("1E3"), Ok(1000.0));
        assert_eq!(parse_decimal_string("1.5e-3"), Ok(0.0015));
        assert_eq!(parse_decimal_string("-1.25E+02"), Ok(-125.0));
        assert_eq!(
            parse_decimal_string("  12.5  "),
            Ok(12.5),
            "padded either side"
        );
        assert_eq!(parse_decimal_string("0000.5000"), Ok(0.5));
    }

    #[test]
    fn decimal_string_limits_and_repertoire() {
        // Covers: REQ-OBJ-0004
        assert_eq!(parse_decimal_string(""), Err(TextError::Empty));
        assert_eq!(parse_decimal_string("   "), Err(TextError::Empty));
        let sixteen = "1234567890.12345";
        assert_eq!(sixteen.len(), DS_MAX_LEN);
        assert!(parse_decimal_string(sixteen).is_ok());
        assert_eq!(
            parse_decimal_string("1234567890.123456"),
            Err(TextError::TooLong { len: 17, max: 16 })
        );
        assert!(
            parse_decimal_string(&format!("{sixteen}   ")).is_ok(),
            "padding does not count"
        );
        assert_eq!(
            parse_decimal_string("1,5"),
            Err(TextError::InvalidCharacter { offset: 1 })
        );
        assert_eq!(
            parse_decimal_string("  1 5"),
            Err(TextError::InvalidCharacter { offset: 3 }),
            "embedded space; offset counts the leading padding"
        );
        assert_eq!(
            parse_decimal_string("inf"),
            Err(TextError::InvalidCharacter { offset: 0 })
        );
        assert_eq!(
            parse_decimal_string("NaN"),
            Err(TextError::InvalidCharacter { offset: 0 })
        );
        for malformed in ["1.2.3", "--1", "E5", ".", "1e", "+", "1e5.5"] {
            assert_eq!(
                parse_decimal_string(malformed),
                Err(TextError::InvalidFormat),
                "{malformed}"
            );
        }
        assert_eq!(parse_decimal_string("1e999"), Err(TextError::OutOfRange));
    }

    #[test]
    fn integer_strings_within_32_bits() {
        // Covers: REQ-OBJ-0004
        assert_eq!(parse_integer_string("0"), Ok(0));
        assert_eq!(parse_integer_string("-0"), Ok(0));
        assert_eq!(parse_integer_string("+42"), Ok(42));
        assert_eq!(parse_integer_string("  -7 "), Ok(-7));
        assert_eq!(parse_integer_string("2147483647"), Ok(i32::MAX));
        assert_eq!(parse_integer_string("-2147483648"), Ok(i32::MIN));
        assert_eq!(parse_integer_string("000012"), Ok(12));
    }

    #[test]
    fn integer_string_limits_and_repertoire() {
        // Covers: REQ-OBJ-0004
        assert_eq!(parse_integer_string(""), Err(TextError::Empty));
        assert_eq!(
            parse_integer_string("2147483648"),
            Err(TextError::OutOfRange)
        );
        assert_eq!(
            parse_integer_string("-2147483649"),
            Err(TextError::OutOfRange)
        );
        let twelve = "-00000000001";
        assert_eq!(twelve.len(), IS_MAX_LEN);
        assert_eq!(parse_integer_string(twelve), Ok(-1));
        assert_eq!(
            parse_integer_string("-000000000001"),
            Err(TextError::TooLong { len: 13, max: 12 })
        );
        assert_eq!(
            parse_integer_string("1.0"),
            Err(TextError::InvalidCharacter { offset: 1 })
        );
        assert_eq!(
            parse_integer_string("1 2"),
            Err(TextError::InvalidCharacter { offset: 1 })
        );
        for malformed in ["+", "-", "+-1", "1+"] {
            assert_eq!(
                parse_integer_string(malformed),
                Err(TextError::InvalidFormat),
                "{malformed}"
            );
        }
    }

    #[test]
    fn decimal_string_formatting_fits_and_reads_back() {
        // Covers: REQ-OBJ-0004
        assert_eq!(format_decimal_string(0.0).as_deref(), Some("0"));
        assert_eq!(format_decimal_string(-1.5).as_deref(), Some("-1.5"));
        assert_eq!(format_decimal_string(1e300).as_deref(), Some("1e300"));
        assert_eq!(
            format_decimal_string(std::f64::consts::PI).as_deref(),
            Some("3.14159265358979"),
            "17 significant digits do not fit; rounded to 15"
        );
        assert_eq!(
            format_decimal_string(1.234_567_890_1e-100).as_deref(),
            Some("1.234567890e-100"),
            "shortest form is 17 characters; one digit dropped"
        );
        assert_eq!(format_decimal_string(f64::INFINITY), None);
        assert_eq!(format_decimal_string(f64::NAN), None);
    }

    proptest! {
        #[test]
        fn any_finite_f64_formats_to_a_ds_that_parses_close(value in any::<f64>()) {
            // Covers: REQ-OBJ-0004
            prop_assume!(value.is_finite());
            let text = format_decimal_string(value).expect("finite");
            prop_assert!(text.len() <= DS_MAX_LEN, "{text}");
            let back = parse_decimal_string(&text).expect("formatted DS parses");
            if text == format!("{value}") || text == format!("{value:e}") {
                prop_assert_eq!(back.to_bits(), value.to_bits(), "{}", text);
            } else {
                // Rounded to fit 16 characters: at least 9 significant digits survive.
                let tolerance = value.abs() * 1e-8;
                prop_assert!((back - value).abs() <= tolerance, "{} -> {} -> {}", value, text, back);
            }
        }

        #[test]
        fn well_formed_ds_text_parses(text in r"[+-]?([0-9]{1,6}(\.[0-9]{0,6})?|\.[0-9]{1,6})([Ee][+-]?[0-9]{1,2})?") {
            // Covers: REQ-OBJ-0004
            prop_assume!(text.len() <= DS_MAX_LEN);
            let value = parse_decimal_string(&text).expect("well-formed DS parses");
            prop_assert!(value.is_finite());
            // Padding either side is insignificant.
            prop_assert_eq!(parse_decimal_string(&format!("  {text} ")), Ok(value));
        }

        #[test]
        fn every_i32_round_trips_through_is(value in any::<i32>()) {
            // Covers: REQ-OBJ-0004
            let text = value.to_string();
            prop_assert!(text.len() <= IS_MAX_LEN);
            prop_assert_eq!(parse_integer_string(&text), Ok(value));
            prop_assert_eq!(parse_integer_string(&format!(" {text} ")), Ok(value));
        }

        #[test]
        fn integers_beyond_i32_are_out_of_range(
            value in prop_oneof![
                (i64::from(i32::MAX) + 1)..=99_999_999_999,
                -99_999_999_999..i64::from(i32::MIN),
            ],
        ) {
            // Covers: REQ-OBJ-0004
            let text = value.to_string();
            prop_assert!(text.len() <= IS_MAX_LEN);
            prop_assert_eq!(parse_integer_string(&text), Err(TextError::OutOfRange));
        }
    }
}
