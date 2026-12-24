//! Date (DA), Time (TM) and Date Time (DT) values (PS3.5 Table 6.2-1).
//!
//! Each type keeps exactly the precision its text carries: a TM of `1010` has an hour and a
//! minute and no second; a DT of `195308` has a year and a month. Formatting with [`Display`]
//! yields the canonical DICOM text, so `text.parse::<T>()?.to_string()` reproduces the value
//! without its padding.
//!
//! Dates are interpreted in the proleptic Gregorian calendar, as the standard specifies for
//! dates before 1582 too.
//!
//! With the `jiff` feature, the types convert to and from the `jiff` crate's civil and zoned
//! types; [`DateTimeConversionError`], [`TimePrecision`] and [`DateTimePrecision`] are what those
//! conversions report and take, and are there without the feature too.
//!
//! [`Display`]: core::fmt::Display

use core::fmt;
use core::str::FromStr;

use crate::object::text::TextError;

#[cfg(feature = "jiff")]
mod jiff_conv;

/// A Date (DA) value: `YYYYMMDD` (PS3.5 Table 6.2-1).
///
/// # Examples
/// ```
/// use dcmkit::object::Date;
///
/// let date: Date = "19930822".parse()?;
/// assert_eq!((date.year(), date.month(), date.day()), (1993, 8, 22));
/// assert_eq!(date.to_string(), "19930822");
/// assert!("19930230".parse::<Date>().is_err(), "February 30th");
/// assert!("1993.08.22".parse::<Date>().is_err(), "the ACR-NEMA form is not compliant");
/// # Ok::<(), dcmkit::object::TextError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

impl Date {
    /// Creates a date, checking that `year` has at most four digits and that `month`/`day` name
    /// a day of the proleptic Gregorian calendar.
    pub fn new(year: u16, month: u8, day: u8) -> Result<Self, TextError> {
        check_date(year, Some(month), Some(day))?;
        Ok(Self { year, month, day })
    }

    /// The year, `0..=9999`.
    #[must_use]
    pub const fn year(self) -> u16 {
        self.year
    }

    /// The month, `1..=12`.
    #[must_use]
    pub const fn month(self) -> u8 {
        self.month
    }

    /// The day of the month, `1..=31`.
    #[must_use]
    pub const fn day(self) -> u8 {
        self.day
    }
}

impl FromStr for Date {
    type Err = TextError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 8 {
            return Err(TextError::InvalidLength { len: text.len() });
        }
        let year = digits(text, 0, 4)?;
        let month = digits(text, 4, 2)?;
        let day = digits(text, 6, 2)?;
        Date::new(year_of(year), small(month), small(day))
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}{:02}{:02}", self.year, self.month, self.day)
    }
}

/// The fractional-second part of a TM or DT value: one to six digits after the `.`
/// (PS3.5 Table 6.2-1).
///
/// Kept as microseconds plus the number of digits that were present, so that `.5` and `.500000`
/// are distinct values that format back to their own text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fraction {
    digits: u8,
    microseconds: u32,
}

impl Fraction {
    /// Creates a fraction from the `digits` (`1..=6`) after the point, `value` being their
    /// numeric value (`0` to `10^digits - 1`).
    pub fn new(digits: u8, value: u32) -> Result<Self, TextError> {
        if !(1..=6).contains(&digits) {
            return Err(TextError::InvalidLength {
                len: usize::from(digits),
            });
        }
        let scale = 10_u32.pow(6 - u32::from(digits));
        if value >= 1_000_000 / scale {
            return Err(TextError::ComponentOutOfRange {
                component: "fractional second",
            });
        }
        Ok(Self {
            digits,
            microseconds: value * scale,
        })
    }

    /// How many digits the fraction has, `1..=6`.
    #[must_use]
    pub const fn digits(self) -> u8 {
        self.digits
    }

    /// The fraction in microseconds, `0..1_000_000`.
    #[must_use]
    pub const fn microseconds(self) -> u32 {
        self.microseconds
    }
}

impl fmt::Display for Fraction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scale = 10_u32.pow(6 - u32::from(self.digits));
        let value = self.microseconds / scale;
        write!(f, "{value:0width$}", width = usize::from(self.digits))
    }
}

/// A Time (TM) value: `HHMMSS.FFFFFF`, where everything after the hour is optional and a
/// component may only be present if those before it are (PS3.5 Table 6.2-1).
///
/// # Examples
/// ```
/// use dcmkit::object::Time;
///
/// let time: Time = "070907.0705".parse()?;
/// assert_eq!((time.hour(), time.minute(), time.second()), (7, Some(9), Some(7)));
/// assert_eq!(time.fraction().map(|f| f.microseconds()), Some(70_500));
/// assert_eq!(time.to_string(), "070907.0705");
///
/// let coarse: Time = "1010".parse()?;
/// assert_eq!(coarse.second(), None, "precision is what the text carried");
/// assert!("2400".parse::<Time>().is_err(), "midnight is 0000");
/// # Ok::<(), dcmkit::object::TextError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Time {
    hour: u8,
    minute: Option<u8>,
    second: Option<u8>,
    fraction: Option<Fraction>,
}

impl Time {
    /// Creates a time, checking ranges (`hour` `0..=23`, `minute` `0..=59`, `second` `0..=60`
    /// for a leap second) and that no component is given without the ones before it.
    pub fn new(
        hour: u8,
        minute: Option<u8>,
        second: Option<u8>,
        fraction: Option<Fraction>,
    ) -> Result<Self, TextError> {
        check_time(Some(hour), minute, second, fraction)?;
        Ok(Self {
            hour,
            minute,
            second,
            fraction,
        })
    }

    /// The hour, `0..=23`.
    #[must_use]
    pub const fn hour(self) -> u8 {
        self.hour
    }

    /// The minute, `0..=59`, if present.
    #[must_use]
    pub const fn minute(self) -> Option<u8> {
        self.minute
    }

    /// The second, `0..=60`, if present.
    #[must_use]
    pub const fn second(self) -> Option<u8> {
        self.second
    }

    /// The fractional second, if present.
    #[must_use]
    pub const fn fraction(self) -> Option<Fraction> {
        self.fraction
    }
}

impl FromStr for Time {
    type Err = TextError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (clock, fraction) = split_fraction(text, 6)?;
        if !matches!(clock.len(), 2 | 4 | 6) {
            return Err(TextError::InvalidLength { len: text.len() });
        }
        let hour = digits(clock, 0, 2)?;
        let minute = optional(clock, 2)?;
        let second = optional(clock, 4)?;
        Time::new(small(hour), minute, second, fraction)
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}", self.hour)?;
        write_time_tail(f, self.minute, self.second, self.fraction)
    }
}

/// The offset from UTC of a DT value: `&ZZXX`, sign and hours and minutes, `-1200..=+1400`
/// (PS3.5 Table 6.2-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UtcOffset {
    minutes: i16,
}

impl UtcOffset {
    /// Creates an offset of `minutes` east of UTC (negative west), `-720..=840`.
    pub fn from_minutes(minutes: i16) -> Result<Self, TextError> {
        if (-720..=840).contains(&minutes) {
            Ok(Self { minutes })
        } else {
            Err(TextError::ComponentOutOfRange {
                component: "UTC offset",
            })
        }
    }

    /// The offset in minutes east of UTC; negative west.
    #[must_use]
    pub const fn minutes(self) -> i16 {
        self.minutes
    }
}

impl FromStr for UtcOffset {
    type Err = TextError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 5 {
            return Err(TextError::InvalidLength { len: text.len() });
        }
        let sign = match text.as_bytes()[0] {
            b'+' => 1,
            b'-' => -1,
            _ => return Err(TextError::InvalidCharacter { offset: 0 }),
        };
        let hours = digits(text, 1, 2)?;
        let minutes = digits(text, 3, 2)?;
        if minutes > 59 {
            return Err(TextError::ComponentOutOfRange {
                component: "UTC offset",
            });
        }
        // "-0000" (RFC 2822 for local time) is not allowed.
        if sign < 0 && hours == 0 && minutes == 0 {
            return Err(TextError::InvalidFormat);
        }
        let total =
            i16::try_from(hours * 60 + minutes).map_err(|_| TextError::ComponentOutOfRange {
                component: "UTC offset",
            })?;
        UtcOffset::from_minutes(sign * total)
    }
}

impl fmt::Display for UtcOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.minutes < 0 { '-' } else { '+' };
        let magnitude = self.minutes.unsigned_abs();
        write!(f, "{sign}{:02}{:02}", magnitude / 60, magnitude % 60)
    }
}

/// A Date Time (DT) value: `YYYYMMDDHHMMSS.FFFFFF&ZZXX`, where only the year is required, a
/// component may only be present if those before it are, and the UTC offset suffix is
/// independent of them (PS3.5 Table 6.2-1).
///
/// # Examples
/// ```
/// use dcmkit::object::DateTime;
///
/// let precise: DateTime = "19530827111300.0".parse()?;
/// assert_eq!(precise.date().map(|d| d.day()), Some(27));
/// assert_eq!(precise.time().and_then(|t| t.fraction()).map(|f| f.digits()), Some(1));
///
/// let month: DateTime = "195308".parse()?;
/// assert_eq!((month.year(), month.month(), month.day()), (1953, Some(8), None));
///
/// let offset_only: DateTime = "2007-0500".parse()?;
/// assert_eq!(offset_only.offset().map(|o| o.minutes()), Some(-300));
/// assert_eq!(offset_only.to_string(), "2007-0500");
/// # Ok::<(), dcmkit::object::TextError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DateTime {
    year: u16,
    month: Option<u8>,
    day: Option<u8>,
    hour: Option<u8>,
    minute: Option<u8>,
    second: Option<u8>,
    fraction: Option<Fraction>,
    offset: Option<UtcOffset>,
}

impl DateTime {
    /// Creates a date time from its components, checking the same ranges as [`Date::new`] and
    /// [`Time::new`] and that no component is given without the ones before it.
    #[allow(clippy::too_many_arguments, reason = "one argument per DT component")]
    pub fn new(
        year: u16,
        month: Option<u8>,
        day: Option<u8>,
        hour: Option<u8>,
        minute: Option<u8>,
        second: Option<u8>,
        fraction: Option<Fraction>,
        offset: Option<UtcOffset>,
    ) -> Result<Self, TextError> {
        check_date(year, month, day)?;
        if hour.is_some() && day.is_none() {
            return Err(TextError::InvalidFormat);
        }
        check_time(hour, minute, second, fraction)?;
        Ok(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            fraction,
            offset,
        })
    }

    /// The year, `0..=9999`.
    #[must_use]
    pub const fn year(self) -> u16 {
        self.year
    }

    /// The month, `1..=12`, if present.
    #[must_use]
    pub const fn month(self) -> Option<u8> {
        self.month
    }

    /// The day of the month, `1..=31`, if present.
    #[must_use]
    pub const fn day(self) -> Option<u8> {
        self.day
    }

    /// The hour, `0..=23`, if present.
    #[must_use]
    pub const fn hour(self) -> Option<u8> {
        self.hour
    }

    /// The minute, `0..=59`, if present.
    #[must_use]
    pub const fn minute(self) -> Option<u8> {
        self.minute
    }

    /// The second, `0..=60`, if present.
    #[must_use]
    pub const fn second(self) -> Option<u8> {
        self.second
    }

    /// The fractional second, if present.
    #[must_use]
    pub const fn fraction(self) -> Option<Fraction> {
        self.fraction
    }

    /// The offset from UTC, if present. A value without one is in the local time zone of the
    /// application that created it, unless Timezone Offset From UTC (0008,0201) says otherwise.
    #[must_use]
    pub const fn offset(self) -> Option<UtcOffset> {
        self.offset
    }

    /// The date part, if the value is precise to the day.
    #[must_use]
    pub fn date(self) -> Option<Date> {
        Some(Date {
            year: self.year,
            month: self.month?,
            day: self.day?,
        })
    }

    /// The time part, if the value is precise to the hour.
    #[must_use]
    pub fn time(self) -> Option<Time> {
        Some(Time {
            hour: self.hour?,
            minute: self.minute,
            second: self.second,
            fraction: self.fraction,
        })
    }

    /// The value with `offset` as its offset from UTC if it has none; a value that has one is
    /// returned unchanged.
    ///
    /// A DT value without an offset is in the local time zone of the application that created
    /// it, unless Timezone Offset From UTC (0008,0201) specifies it (PS3.5 Table 6.2-1, DT).
    /// That attribute's value parses as a [`UtcOffset`]; passing
    /// it here makes the value an absolute point in time. Nothing falls back to the time zone of
    /// the system this runs on: a value with neither keeps no offset.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{DateTime, UtcOffset};
    ///
    /// // Timezone Offset From UTC (0008,0201) of the data set, e.g. "-0500".
    /// let zone: UtcOffset = "-0500".parse()?;
    ///
    /// let local: DateTime = "20240315093000".parse()?;
    /// assert_eq!(local.with_default_offset(zone).to_string(), "20240315093000-0500");
    ///
    /// let explicit: DateTime = "20240315093000+0100".parse()?;
    /// assert_eq!(explicit.with_default_offset(zone), explicit, "its own offset wins");
    /// # Ok::<(), dcmkit::object::TextError>(())
    /// ```
    #[must_use]
    pub const fn with_default_offset(mut self, offset: UtcOffset) -> DateTime {
        if self.offset.is_none() {
            self.offset = Some(offset);
        }
        self
    }
}

/// Why a [`Date`], [`Time`] or [`DateTime`] does not convert to or from another crate's
/// date-time type (with the `jiff` feature, the `jiff` crate's types).
///
/// Shared by the conversions of every supported crate, so it exists whichever features are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum DateTimeConversionError {
    /// The target needs a calendar date, and the DT value stops before the day (e.g. `195308`).
    #[error("the date time is not precise to the day")]
    NotPreciseToDay,

    /// The target is an absolute point in time, and the DT value has no offset from UTC; see
    /// [`DateTime::with_default_offset`].
    #[error("the date time has no offset from UTC")]
    NoOffset,

    /// The value has second `60`, a leap second, which the target cannot represent.
    #[error("second 60 (a leap second) cannot be represented")]
    LeapSecond,

    /// A component outside the range of the target type, or of ours when converting back: a
    /// negative year, an offset from UTC with seconds or outside `-12:00..=+14:00`, a date time
    /// whose instant the target cannot hold, or a [`TimePrecision::Fraction`] /
    /// [`DateTimePrecision::Fraction`] digit count outside `1..=6`.
    #[error("{component} is out of range for the conversion")]
    OutOfRange {
        /// Which component, e.g. `"year"`.
        component: &'static str,
    },
}

/// How much of a time of day a conversion into [`Time`] keeps.
///
/// The parts below the precision are dropped, truncated and never rounded: `23:59:59.9999999`
/// at [`Second`](TimePrecision::Second) is `235959`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the components of a TM value (PS3.5 Table 6.2-1)"
)]
pub enum TimePrecision {
    /// `HH`.
    Hour,
    /// `HHMM`.
    Minute,
    /// `HHMMSS`.
    Second,
    /// `HHMMSS.F` to `HHMMSS.FFFFFF`: the number of fractional digits, `1..=6`. Any other count
    /// is refused with [`DateTimeConversionError::OutOfRange`].
    Fraction(u8),
}

/// How much of a date time a conversion into [`DateTime`] keeps.
///
/// The parts below the precision are dropped, truncated and never rounded: `2024-12-31
/// 23:59:59.9999999` at [`Day`](DateTimePrecision::Day) is `20241231`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the components of a DT value (PS3.5 Table 6.2-1)"
)]
pub enum DateTimePrecision {
    /// `YYYY`.
    Year,
    /// `YYYYMM`.
    Month,
    /// `YYYYMMDD`.
    Day,
    /// `YYYYMMDDHH`.
    Hour,
    /// `YYYYMMDDHHMM`.
    Minute,
    /// `YYYYMMDDHHMMSS`.
    Second,
    /// `YYYYMMDDHHMMSS.F` to `YYYYMMDDHHMMSS.FFFFFF`: the number of fractional digits, `1..=6`.
    /// Any other count is refused with [`DateTimeConversionError::OutOfRange`].
    Fraction(u8),
}

impl FromStr for DateTime {
    type Err = TextError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (stamp, offset) = match text.find(['+', '-']) {
            Some(at) => (&text[..at], Some(text[at..].parse::<UtcOffset>()?)),
            None => (text, None),
        };
        let (clock, fraction) = split_fraction(stamp, 14)?;
        if !matches!(clock.len(), 4 | 6 | 8 | 10 | 12 | 14) {
            return Err(TextError::InvalidLength { len: text.len() });
        }
        let year = digits(clock, 0, 4)?;
        DateTime::new(
            year_of(year),
            optional(clock, 4)?,
            optional(clock, 6)?,
            optional(clock, 8)?,
            optional(clock, 10)?,
            optional(clock, 12)?,
            fraction,
            offset,
        )
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}", self.year)?;
        if let Some(month) = self.month {
            write!(f, "{month:02}")?;
        }
        if let Some(day) = self.day {
            write!(f, "{day:02}")?;
        }
        if let Some(hour) = self.hour {
            write!(f, "{hour:02}")?;
            write_time_tail(f, self.minute, self.second, self.fraction)?;
        }
        if let Some(offset) = self.offset {
            write!(f, "{offset}")?;
        }
        Ok(())
    }
}

fn write_time_tail(
    f: &mut fmt::Formatter<'_>,
    minute: Option<u8>,
    second: Option<u8>,
    fraction: Option<Fraction>,
) -> fmt::Result {
    if let Some(minute) = minute {
        write!(f, "{minute:02}")?;
    }
    if let Some(second) = second {
        write!(f, "{second:02}")?;
    }
    if let Some(fraction) = fraction {
        write!(f, ".{fraction}")?;
    }
    Ok(())
}

/// Checks a year and the optional month and day after it, including the day's existence in
/// that month.
fn check_date(year: u16, month: Option<u8>, day: Option<u8>) -> Result<(), TextError> {
    if year > 9999 {
        return Err(TextError::ComponentOutOfRange { component: "year" });
    }
    let Some(month) = month else {
        return if day.is_some() {
            Err(TextError::InvalidFormat)
        } else {
            Ok(())
        };
    };
    if !(1..=12).contains(&month) {
        return Err(TextError::ComponentOutOfRange { component: "month" });
    }
    if let Some(day) = day
        && !(1..=days_in_month(year, month)).contains(&day)
    {
        return Err(TextError::ComponentOutOfRange { component: "day" });
    }
    Ok(())
}

/// Checks an optional hour and the components after it, each present only if the previous is.
fn check_time(
    hour: Option<u8>,
    minute: Option<u8>,
    second: Option<u8>,
    fraction: Option<Fraction>,
) -> Result<(), TextError> {
    let chain = [
        hour.is_some(),
        minute.is_some(),
        second.is_some(),
        fraction.is_some(),
    ];
    if chain.windows(2).any(|pair| pair[1] && !pair[0]) {
        return Err(TextError::InvalidFormat);
    }
    if hour.is_some_and(|h| h > 23) {
        return Err(TextError::ComponentOutOfRange { component: "hour" });
    }
    if minute.is_some_and(|m| m > 59) {
        return Err(TextError::ComponentOutOfRange {
            component: "minute",
        });
    }
    if second.is_some_and(|s| s > 60) {
        return Err(TextError::ComponentOutOfRange {
            component: "second",
        });
    }
    Ok(())
}

/// Days in `month` of `year` in the proleptic Gregorian calendar.
fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        _ => 28,
    }
}

/// Splits `text` at the `.` expected at `at` into the clock digits and the fraction after it.
/// Text shorter than `at` has no fraction; text longer must have the `.` there.
fn split_fraction(text: &str, at: usize) -> Result<(&str, Option<Fraction>), TextError> {
    // Report a stray character in the clock part before complaining about the point after it,
    // so `07:09:07` is rejected at the colon.
    if let Some(bad) = text.bytes().take(at).position(|b| !b.is_ascii_digit()) {
        return Err(TextError::InvalidCharacter { offset: bad });
    }
    if text.len() <= at {
        return Ok((text, None));
    }
    if text.as_bytes()[at] != b'.' {
        return Err(TextError::InvalidCharacter { offset: at });
    }
    let fraction = &text[at + 1..];
    if !(1..=6).contains(&fraction.len()) {
        return Err(TextError::InvalidLength { len: text.len() });
    }
    let fraction_len = u32::try_from(fraction.len()).unwrap_or(u32::MAX);
    let value = digits(text, at + 1, fraction.len())?;
    Ok((
        &text[..at],
        Some(Fraction::new(small(fraction_len), value)?),
    ))
}

/// The two-digit component at `at`, if `text` reaches it.
fn optional(text: &str, at: usize) -> Result<Option<u8>, TextError> {
    if text.len() > at {
        Ok(Some(small(digits(text, at, 2)?)))
    } else {
        Ok(None)
    }
}

/// The value of the `count` ASCII digits at `at`, or the offset of the first non-digit.
fn digits(text: &str, at: usize, count: usize) -> Result<u32, TextError> {
    let bytes = &text.as_bytes()[at..at + count];
    if let Some(bad) = bytes.iter().position(|b| !b.is_ascii_digit()) {
        return Err(TextError::InvalidCharacter { offset: at + bad });
    }
    Ok(bytes.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')))
}

/// A two-digit component (`0..=99`) as a `u8`. Saturates, which two digits never reach.
fn small(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

/// A four-digit year (`0..=9999`) as a `u16`. Saturates, which four digits never reach.
fn year_of(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::{Date, DateTime, Fraction, Time, UtcOffset};
    use crate::object::text::TextError;
    use proptest::prelude::*;

    #[test]
    fn dates_parse_and_format() {
        // Covers: REQ-OBJ-0005
        let date: Date = "19930822".parse().unwrap();
        assert_eq!(date, Date::new(1993, 8, 22).unwrap());
        assert_eq!(date.to_string(), "19930822");
        assert_eq!("00010101".parse::<Date>().unwrap().to_string(), "00010101");
        assert!("20000229".parse::<Date>().is_ok(), "leap year");
        assert!("19000229".parse::<Date>().is_err(), "century, not leap");
        assert!("20240229".parse::<Date>().is_ok());
        assert!("15000101".parse::<Date>().is_ok(), "proleptic Gregorian");
    }

    #[test]
    fn date_errors() {
        // Covers: REQ-OBJ-0005
        assert_eq!(
            "1993082".parse::<Date>(),
            Err(TextError::InvalidLength { len: 7 })
        );
        assert_eq!(
            "1993.08.22".parse::<Date>(),
            Err(TextError::InvalidLength { len: 10 })
        );
        assert_eq!(
            "1993O822".parse::<Date>(),
            Err(TextError::InvalidCharacter { offset: 4 })
        );
        assert_eq!(
            "19931322".parse::<Date>(),
            Err(TextError::ComponentOutOfRange { component: "month" })
        );
        assert_eq!(
            "19930431".parse::<Date>(),
            Err(TextError::ComponentOutOfRange { component: "day" })
        );
        assert_eq!(
            "19930800".parse::<Date>(),
            Err(TextError::ComponentOutOfRange { component: "day" })
        );
        assert_eq!(
            Date::new(10_000, 1, 1),
            Err(TextError::ComponentOutOfRange { component: "year" })
        );
    }

    #[test]
    fn times_keep_their_precision() {
        // Covers: REQ-OBJ-0005
        let cases = [
            ("07", (7, None, None, None)),
            ("1010", (10, Some(10), None, None)),
            ("070907", (7, Some(9), Some(7), None)),
            ("070907.0705", (7, Some(9), Some(7), Some((4, 70_500)))),
            (
                "235960.999999",
                (23, Some(59), Some(60), Some((6, 999_999))),
            ),
            ("000000.0", (0, Some(0), Some(0), Some((1, 0)))),
        ];
        for (text, (hour, minute, second, fraction)) in cases {
            let time: Time = text.parse().unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(time.hour(), hour, "{text}");
            assert_eq!(time.minute(), minute, "{text}");
            assert_eq!(time.second(), second, "{text}");
            assert_eq!(
                time.fraction().map(|f| (f.digits(), f.microseconds())),
                fraction,
                "{text}"
            );
            assert_eq!(time.to_string(), text);
        }
    }

    #[test]
    fn time_errors() {
        // Covers: REQ-OBJ-0005
        assert_eq!("".parse::<Time>(), Err(TextError::InvalidLength { len: 0 }));
        assert_eq!(
            "1".parse::<Time>(),
            Err(TextError::InvalidLength { len: 1 })
        );
        assert_eq!(
            "101".parse::<Time>(),
            Err(TextError::InvalidLength { len: 3 })
        );
        assert_eq!(
            "070907.".parse::<Time>(),
            Err(TextError::InvalidLength { len: 7 })
        );
        assert_eq!(
            "070907.1234567".parse::<Time>(),
            Err(TextError::InvalidLength { len: 14 })
        );
        assert_eq!(
            "07:09:07".parse::<Time>(),
            Err(TextError::InvalidCharacter { offset: 2 }),
            "ACR-NEMA form"
        );
        assert_eq!(
            "0709071".parse::<Time>(),
            Err(TextError::InvalidCharacter { offset: 6 })
        );
        assert_eq!(
            "2400".parse::<Time>(),
            Err(TextError::ComponentOutOfRange { component: "hour" })
        );
        assert_eq!(
            "0060".parse::<Time>(),
            Err(TextError::ComponentOutOfRange {
                component: "minute"
            })
        );
        assert_eq!(
            "000061".parse::<Time>(),
            Err(TextError::ComponentOutOfRange {
                component: "second"
            })
        );
        assert_eq!(
            Time::new(1, None, Some(1), None),
            Err(TextError::InvalidFormat),
            "second without minute"
        );
        assert_eq!(
            Fraction::new(0, 0),
            Err(TextError::InvalidLength { len: 0 })
        );
        assert_eq!(
            Fraction::new(2, 100),
            Err(TextError::ComponentOutOfRange {
                component: "fractional second"
            })
        );
    }

    #[test]
    fn date_times_keep_their_precision_and_offset() {
        // Covers: REQ-OBJ-0005
        let cases = [
            "1953",
            "195308",
            "19530827",
            "1953082711",
            "195308271113",
            "19530827111300",
            "19530827111300.0",
            "19530827111300.123456",
            "2007-0500",
            "19530827111300.5+0900",
            "1953+1400",
            "1953-1200",
            "1953+0000",
        ];
        for text in cases {
            let value: DateTime = text.parse().unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(value.to_string(), text);
        }

        let value: DateTime = "19530827111300.5+0900".parse().unwrap();
        assert_eq!(value.date(), Some(Date::new(1953, 8, 27).unwrap()));
        assert_eq!(
            value.time(),
            Some(Time::new(11, Some(13), Some(0), Some(Fraction::new(1, 5).unwrap())).unwrap())
        );
        assert_eq!(value.offset(), Some(UtcOffset::from_minutes(540).unwrap()));

        let month: DateTime = "195308".parse().unwrap();
        assert_eq!(month.date(), None);
        assert_eq!(month.time(), None);
        assert_eq!(month.month(), Some(8));
    }

    #[test]
    fn date_time_errors() {
        // Covers: REQ-OBJ-0005
        assert_eq!(
            "195".parse::<DateTime>(),
            Err(TextError::InvalidLength { len: 3 })
        );
        assert_eq!(
            "19530".parse::<DateTime>(),
            Err(TextError::InvalidLength { len: 5 })
        );
        assert_eq!(
            "19530827111300.".parse::<DateTime>(),
            Err(TextError::InvalidLength { len: 15 })
        );
        assert_eq!(
            "1953082711130".parse::<DateTime>(),
            Err(TextError::InvalidLength { len: 13 })
        );
        assert_eq!(
            "19531327".parse::<DateTime>(),
            Err(TextError::ComponentOutOfRange { component: "month" })
        );
        assert_eq!(
            "1953082724".parse::<DateTime>(),
            Err(TextError::ComponentOutOfRange { component: "hour" })
        );
        assert_eq!(
            "2007-0000".parse::<DateTime>(),
            Err(TextError::InvalidFormat),
            "-0000 is not allowed"
        );
        assert_eq!(
            "2007+1401".parse::<DateTime>(),
            Err(TextError::ComponentOutOfRange {
                component: "UTC offset"
            })
        );
        assert_eq!(
            "2007-1201".parse::<DateTime>(),
            Err(TextError::ComponentOutOfRange {
                component: "UTC offset"
            })
        );
        assert_eq!(
            "2007+0560".parse::<DateTime>(),
            Err(TextError::ComponentOutOfRange {
                component: "UTC offset"
            })
        );
        assert_eq!(
            "2007+050".parse::<DateTime>(),
            Err(TextError::InvalidLength { len: 4 })
        );
        assert_eq!(
            "2007+05x0".parse::<DateTime>(),
            Err(TextError::InvalidCharacter { offset: 3 })
        );
        assert_eq!(
            DateTime::new(2000, None, None, Some(1), None, None, None, None),
            Err(TextError::InvalidFormat),
            "hour without day"
        );
        assert_eq!(
            DateTime::new(2000, None, Some(1), None, None, None, None, None),
            Err(TextError::InvalidFormat),
            "day without month"
        );
    }

    #[test]
    fn with_default_offset_fills_only_a_missing_offset() {
        let dt = |text: &str| text.parse::<DateTime>().unwrap();
        let zone = UtcOffset::from_minutes(-300).unwrap();
        assert_eq!(
            dt("20240315093000").with_default_offset(zone),
            dt("20240315093000-0500")
        );
        assert_eq!(dt("2024").with_default_offset(zone), dt("2024-0500"));
        let explicit = dt("20240315093000+0100");
        assert_eq!(explicit.with_default_offset(zone), explicit, "kept");
        let utc = dt("2024+0000");
        assert_eq!(utc.with_default_offset(zone), utc, "+0000 is an offset too");
    }

    fn fraction() -> impl Strategy<Value = Fraction> {
        (1..=6_u8).prop_flat_map(|digits| {
            (0..10_u32.pow(u32::from(digits)))
                .prop_map(move |value| Fraction::new(digits, value).unwrap())
        })
    }

    fn time_tail() -> impl Strategy<Value = (Option<u8>, Option<u8>, Option<Fraction>)> {
        prop_oneof![
            Just((None, None, None)),
            (0..60_u8).prop_map(|m| (Some(m), None, None)),
            (0..60_u8, 0..=60_u8).prop_map(|(m, s)| (Some(m), Some(s), None)),
            (0..60_u8, 0..=60_u8, fraction()).prop_map(|(m, s, f)| (Some(m), Some(s), Some(f))),
        ]
    }

    fn date() -> impl Strategy<Value = Date> {
        (0..=9999_u16, 1..=12_u8, 1..=31_u8)
            .prop_filter_map("day exists", |(y, m, d)| Date::new(y, m, d).ok())
    }

    fn time() -> impl Strategy<Value = Time> {
        (0..24_u8, time_tail()).prop_map(|(h, (m, s, f))| Time::new(h, m, s, f).unwrap())
    }

    fn date_time() -> impl Strategy<Value = DateTime> {
        let offset = proptest::option::of(
            (-720..=840_i16).prop_map(|m| UtcOffset::from_minutes(m).unwrap()),
        );
        let stamp = prop_oneof![
            (0..=9999_u16).prop_map(|y| (y, None, None, None)),
            (0..=9999_u16, 1..=12_u8).prop_map(|(y, m)| (y, Some(m), None, None)),
            date().prop_map(|d| (d.year(), Some(d.month()), Some(d.day()), None)),
            (date(), time()).prop_map(|(d, t)| (d.year(), Some(d.month()), Some(d.day()), Some(t))),
        ];
        (stamp, offset).prop_map(|((year, month, day, time), offset)| {
            let (hour, minute, second, fraction) = match time {
                Some(t) => (Some(t.hour()), t.minute(), t.second(), t.fraction()),
                None => (None, None, None, None),
            };
            DateTime::new(year, month, day, hour, minute, second, fraction, offset).unwrap()
        })
    }

    proptest! {
        #[test]
        fn dates_round_trip(date in date()) {
            // Covers: REQ-OBJ-0005
            let text = date.to_string();
            prop_assert_eq!(text.len(), 8);
            prop_assert_eq!(text.parse::<Date>(), Ok(date));
        }

        #[test]
        fn times_round_trip(time in time()) {
            // Covers: REQ-OBJ-0005
            let text = time.to_string();
            prop_assert!(text.len() <= 13, "{}", text);
            prop_assert_eq!(text.parse::<Time>(), Ok(time));
        }

        #[test]
        fn date_times_round_trip(value in date_time()) {
            // Covers: REQ-OBJ-0005
            let text = value.to_string();
            prop_assert!(text.len() <= 26, "{}", text);
            prop_assert_eq!(text.parse::<DateTime>(), Ok(value));
            // The date and time parts agree with the components.
            prop_assert_eq!(value.date().map(Date::day), value.day());
            prop_assert_eq!(value.time().map(Time::hour), value.hour());
        }

        #[test]
        fn a_non_digit_anywhere_in_a_date_is_rejected_at_its_offset(
            date in date(),
            at in 0..8_usize,
            byte in any::<u8>().prop_filter("non-digit ASCII", |b| b.is_ascii() && !b.is_ascii_digit()),
        ) {
            // Covers: REQ-OBJ-0005
            let mut text = date.to_string().into_bytes();
            text[at] = byte;
            let text = String::from_utf8(text).unwrap();
            prop_assert_eq!(text.parse::<Date>(), Err(TextError::InvalidCharacter { offset: at }));
        }
    }
}
