//! Conversions between [`Date`], [`Time`], [`DateTime`] and the `jiff` crate's types (feature
//! `jiff`).
//!
//! Into jiff, through `From` / `TryFrom`: a value converts as far as jiff's type can hold it, the
//! parts it lacks zero-filled. Back from jiff, through `TryFrom<jiff::civil::Date>` and the
//! `from_jiff*` constructors: the caller picks the precision, and the parts below it are
//! truncated, never rounded.
//!
//! Both sides use the proleptic Gregorian calendar with year 0 (PS3.5 Table 6.2-1; jiff's
//! `civil::Date`), so dates map one to one where both ranges overlap: years `0..=9999`.

use super::{Date, DateTime, DateTimeConversionError, DateTimePrecision, Fraction, Time};
use super::{TimePrecision, UtcOffset};

/// A component outside the range of the other side.
const fn out_of_range(component: &'static str) -> DateTimeConversionError {
    DateTimeConversionError::OutOfRange { component }
}

/// A component of ours (`0..=60`) as jiff's `i8`. Saturates, which our ranges never reach.
fn to_i8(value: u8) -> i8 {
    i8::try_from(value).unwrap_or(i8::MAX)
}

/// A year of ours (`0..=9999`) as jiff's `i16`. Saturates, which our range never reaches.
fn to_i16(value: u16) -> i16 {
    i16::try_from(value).unwrap_or(i16::MAX)
}

/// A component of jiff's (`0..=59`, never negative) as ours.
fn from_i8(value: i8, component: &'static str) -> Result<u8, DateTimeConversionError> {
    u8::try_from(value).map_err(|_| out_of_range(component))
}

/// The time of day in jiff's terms: missing minute, second and fraction zero-filled; second 60
/// refused.
fn jiff_time(
    hour: u8,
    minute: Option<u8>,
    second: Option<u8>,
    fraction: Option<Fraction>,
) -> Result<jiff::civil::Time, DateTimeConversionError> {
    let second = second.unwrap_or(0);
    if second == 60 {
        return Err(DateTimeConversionError::LeapSecond);
    }
    let microseconds = fraction.map_or(0, Fraction::microseconds);
    // Below 10^6, so ×1000 stays below 10^9 and fits an i32.
    let nanoseconds = i32::try_from(microseconds * 1000).map_err(|_| out_of_range("fraction"))?;
    jiff::civil::Time::new(
        to_i8(hour),
        to_i8(minute.unwrap_or(0)),
        to_i8(second),
        nanoseconds,
    )
    .map_err(|_| out_of_range("time"))
}

/// The time of day of jiff's parts at `precision`, lower parts truncated.
fn time_at(
    time: jiff::civil::Time,
    precision: TimePrecision,
) -> Result<Time, DateTimeConversionError> {
    let (keep_minute, keep_second, digits) = match precision {
        TimePrecision::Hour => (false, false, None),
        TimePrecision::Minute => (true, false, None),
        TimePrecision::Second => (true, true, None),
        TimePrecision::Fraction(digits) => (true, true, Some(digits)),
    };
    let fraction = match digits {
        None => None,
        Some(digits) => {
            if !(1..=6).contains(&digits) {
                return Err(out_of_range("fractional-second digits"));
            }
            // Sub-microsecond nanoseconds are truncated, then the digits past `digits`.
            let microseconds = u32::try_from(time.subsec_nanosecond() / 1000)
                .map_err(|_| out_of_range("fractional second"))?;
            let value = microseconds / 10_u32.pow(6 - u32::from(digits));
            Some(Fraction::new(digits, value).map_err(|_| out_of_range("fractional second"))?)
        }
    };
    let minute = keep_minute
        .then(|| from_i8(time.minute(), "minute"))
        .transpose()?;
    let second = keep_second
        .then(|| from_i8(time.second(), "second"))
        .transpose()?;
    Time::new(from_i8(time.hour(), "hour")?, minute, second, fraction)
        .map_err(|_| out_of_range("time"))
}

/// Converts the date, which jiff's range holds entirely (years `0..=9999` of `-9999..=9999`).
impl From<Date> for jiff::civil::Date {
    fn from(date: Date) -> Self {
        jiff::civil::Date::new(to_i16(date.year), to_i8(date.month), to_i8(date.day))
            .expect("a Date names a day of years 0..=9999, all within jiff's range")
    }
}

/// Converts the date; years before 0 have no DA form and fail with
/// [`DateTimeConversionError::OutOfRange`].
impl TryFrom<jiff::civil::Date> for Date {
    type Error = DateTimeConversionError;

    fn try_from(date: jiff::civil::Date) -> Result<Self, Self::Error> {
        let year = u16::try_from(date.year()).map_err(|_| out_of_range("year"))?;
        Date::new(
            year,
            from_i8(date.month(), "month")?,
            from_i8(date.day(), "day")?,
        )
        .map_err(|_| out_of_range("date"))
    }
}

/// Converts the time of day. Lossy where the value is coarse: a missing minute, second or
/// fraction is zero-filled, so `1010` becomes `10:10:00`, which converts back to `101000`, not
/// to `1010`, unless at [`TimePrecision::Minute`]. Second 60, a leap second, fails with
/// [`DateTimeConversionError::LeapSecond`]: jiff has no leap seconds.
impl TryFrom<Time> for jiff::civil::Time {
    type Error = DateTimeConversionError;

    fn try_from(time: Time) -> Result<Self, Self::Error> {
        jiff_time(time.hour, time.minute, time.second, time.fraction)
    }
}

/// Converts the date and time of day, ignoring the offset from UTC: the result is the value's
/// wall-clock time, wherever that was. Fails with [`DateTimeConversionError::NotPreciseToDay`]
/// for a value without a day; a missing time of day or part of it is zero-filled (`20240315`
/// becomes midnight); second 60 fails with [`DateTimeConversionError::LeapSecond`].
impl TryFrom<DateTime> for jiff::civil::DateTime {
    type Error = DateTimeConversionError;

    fn try_from(value: DateTime) -> Result<Self, Self::Error> {
        let date = value
            .date()
            .ok_or(DateTimeConversionError::NotPreciseToDay)?;
        let time = match value.hour {
            Some(hour) => jiff_time(hour, value.minute, value.second, value.fraction)?,
            None => jiff::civil::Time::midnight(),
        };
        Ok(jiff::civil::Date::from(date).to_datetime(time))
    }
}

/// Converts the value to the instant it names, in a fixed-offset time zone of its offset
/// from UTC. Fails with [`DateTimeConversionError::NotPreciseToDay`] for a value without a day
/// and with [`DateTimeConversionError::NoOffset`] for one without an offset (see
/// [`DateTime::with_default_offset`]); zero-fills and refuses leap seconds as the conversion to
/// `jiff::civil::DateTime` does. jiff's instants end at 9999-12-30T22:00:00Z, before its civil
/// range does: a value naming a later instant (e.g. `99991231000000+0000`) fails with
/// [`DateTimeConversionError::OutOfRange`].
impl TryFrom<DateTime> for jiff::ZonedDateTime {
    type Error = DateTimeConversionError;

    fn try_from(value: DateTime) -> Result<Self, Self::Error> {
        let civil = jiff::civil::DateTime::try_from(value)?;
        let offset = value.offset.ok_or(DateTimeConversionError::NoOffset)?;
        let offset = jiff::tz::Offset::from_seconds(i32::from(offset.minutes()) * 60)
            .map_err(|_| out_of_range("UTC offset"))?;
        civil
            .to_zoned_datetime(jiff::tz::TimeZone::fixed(offset))
            .map_err(|_| out_of_range("date time"))
    }
}

impl Time {
    /// Converts a jiff time of day at `precision`, truncating the parts below it (never
    /// rounding: `23:59:59.9999999` at [`TimePrecision::Fraction`]`(6)` is `235959.999999`).
    ///
    /// Fails with [`DateTimeConversionError::OutOfRange`] only for a
    /// [`TimePrecision::Fraction`] digit count outside `1..=6`.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{Time, TimePrecision};
    ///
    /// let time = jiff::civil::time(9, 30, 15, 123_456_789);
    /// assert_eq!(Time::from_jiff(time, TimePrecision::Minute)?.to_string(), "0930");
    /// assert_eq!(Time::from_jiff(time, TimePrecision::Fraction(3))?.to_string(), "093015.123");
    /// # Ok::<(), dcmkit::object::DateTimeConversionError>(())
    /// ```
    pub fn from_jiff(
        time: jiff::civil::Time,
        precision: TimePrecision,
    ) -> Result<Self, DateTimeConversionError> {
        time_at(time, precision)
    }
}

impl DateTime {
    /// Converts a jiff date time at `precision`, without an offset from UTC, truncating the
    /// parts below the precision (never rounding: `2024-12-31 23:59:59.9999999` at
    /// [`DateTimePrecision::Second`] is `20241231235959`).
    ///
    /// Fails with [`DateTimeConversionError::OutOfRange`] for a year before 0 and for a
    /// [`DateTimePrecision::Fraction`] digit count outside `1..=6`.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{DateTime, DateTimePrecision};
    ///
    /// let value = jiff::civil::datetime(2024, 3, 15, 9, 30, 15, 0);
    /// assert_eq!(DateTime::from_jiff(value, DateTimePrecision::Month)?.to_string(), "202403");
    /// assert_eq!(
    ///     DateTime::from_jiff(value, DateTimePrecision::Second)?.to_string(),
    ///     "20240315093015"
    /// );
    /// # Ok::<(), dcmkit::object::DateTimeConversionError>(())
    /// ```
    pub fn from_jiff(
        value: jiff::civil::DateTime,
        precision: DateTimePrecision,
    ) -> Result<Self, DateTimeConversionError> {
        let year = u16::try_from(value.year()).map_err(|_| out_of_range("year"))?;
        let (month, day, time) = match precision {
            DateTimePrecision::Year => (false, false, None),
            DateTimePrecision::Month => (true, false, None),
            DateTimePrecision::Day => (true, true, None),
            DateTimePrecision::Hour => (true, true, Some(TimePrecision::Hour)),
            DateTimePrecision::Minute => (true, true, Some(TimePrecision::Minute)),
            DateTimePrecision::Second => (true, true, Some(TimePrecision::Second)),
            DateTimePrecision::Fraction(digits) => {
                (true, true, Some(TimePrecision::Fraction(digits)))
            }
        };
        let month = month.then(|| from_i8(value.month(), "month")).transpose()?;
        let day = day.then(|| from_i8(value.day(), "day")).transpose()?;
        let time = time
            .map(|precision| time_at(value.time(), precision))
            .transpose()?;
        let (hour, minute, second, fraction) = match time {
            Some(time) => (Some(time.hour), time.minute, time.second, time.fraction),
            None => (None, None, None, None),
        };
        DateTime::new(year, month, day, hour, minute, second, fraction, None)
            .map_err(|_| out_of_range("date time"))
    }

    /// Converts a jiff zoned date time at `precision`: its wall-clock time in its time zone, as
    /// [`DateTime::from_jiff`] converts it, with its offset from UTC at that instant.
    ///
    /// Fails with [`DateTimeConversionError::OutOfRange`] where [`DateTime::from_jiff`] does,
    /// and for an offset DT cannot carry: one with seconds (`+05:30:15`), or one outside
    /// `-12:00..=+14:00` (PS3.5 Table 6.2-1).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{DateTime, DateTimePrecision};
    ///
    /// let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(-5));
    /// let value = jiff::civil::datetime(2024, 3, 15, 9, 30, 0, 0).to_zoned_datetime(zone)?;
    /// assert_eq!(
    ///     DateTime::from_jiff_zoned(&value, DateTimePrecision::Minute)?.to_string(),
    ///     "202403150930-0500"
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn from_jiff_zoned(
        value: &jiff::ZonedDateTime,
        precision: DateTimePrecision,
    ) -> Result<Self, DateTimeConversionError> {
        let seconds = value.offset().seconds();
        if seconds % 60 != 0 {
            return Err(out_of_range("UTC offset"));
        }
        let offset = i16::try_from(seconds / 60)
            .ok()
            .and_then(|minutes| UtcOffset::from_minutes(minutes).ok())
            .ok_or(out_of_range("UTC offset"))?;
        let mut converted = DateTime::from_jiff(value.datetime(), precision)?;
        converted.offset = Some(offset);
        Ok(converted)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Date, DateTime, DateTimeConversionError, DateTimePrecision, Fraction, Time, TimePrecision,
        UtcOffset,
    };
    use jiff::civil;
    use jiff::tz::{Offset, TimeZone};
    use proptest::prelude::*;

    fn out_of_range(component: &'static str) -> DateTimeConversionError {
        DateTimeConversionError::OutOfRange { component }
    }

    fn dt(text: &str) -> DateTime {
        text.parse().unwrap()
    }

    fn zoned(value: civil::DateTime, offset_seconds: i32) -> jiff::ZonedDateTime {
        let zone = TimeZone::fixed(Offset::from_seconds(offset_seconds).unwrap());
        value.to_zoned_datetime(zone).unwrap()
    }

    #[test]
    fn dates_convert_both_ways() {
        let date: Date = "19930822".parse().unwrap();
        assert_eq!(civil::Date::from(date), civil::date(1993, 8, 22));
        assert_eq!(Date::try_from(civil::date(1993, 8, 22)), Ok(date));
        let first: Date = "00000101".parse().unwrap();
        assert_eq!(civil::Date::from(first), civil::date(0, 1, 1));
        assert_eq!(
            civil::Date::from("99991231".parse::<Date>().unwrap()),
            civil::Date::MAX
        );
    }

    #[test]
    fn a_negative_year_does_not_convert_back() {
        assert_eq!(
            Date::try_from(civil::date(-1, 12, 31)),
            Err(out_of_range("year"))
        );
        assert_eq!(
            DateTime::from_jiff(
                civil::date(-44, 3, 15).at(12, 0, 0, 0),
                DateTimePrecision::Year
            ),
            Err(out_of_range("year"))
        );
    }

    #[test]
    fn a_coarse_time_is_zero_filled() {
        let cases = [
            ("07", civil::time(7, 0, 0, 0)),
            ("1010", civil::time(10, 10, 0, 0)),
            ("101005", civil::time(10, 10, 5, 0)),
            ("101005.5", civil::time(10, 10, 5, 500_000_000)),
            ("101005.000001", civil::time(10, 10, 5, 1_000)),
        ];
        for (text, expected) in cases {
            let time: Time = text.parse().unwrap();
            assert_eq!(civil::Time::try_from(time), Ok(expected), "{text}");
        }
        // Back at the precision the text had, the zero-fill is gone again.
        let coarse: Time = "1010".parse().unwrap();
        let converted = civil::Time::try_from(coarse).unwrap();
        assert_eq!(
            Time::from_jiff(converted, TimePrecision::Minute),
            Ok(coarse)
        );
        assert_eq!(
            Time::from_jiff(converted, TimePrecision::Second).map(|t| t.to_string()),
            Ok("101000".to_owned()),
            "lossy: the precision is not kept"
        );
    }

    #[test]
    fn a_leap_second_does_not_convert() {
        let time: Time = "235960".parse().unwrap();
        assert_eq!(
            civil::Time::try_from(time),
            Err(DateTimeConversionError::LeapSecond)
        );
        let value = dt("20161231235960.5+0000");
        assert_eq!(
            civil::DateTime::try_from(value),
            Err(DateTimeConversionError::LeapSecond)
        );
        assert_eq!(
            jiff::ZonedDateTime::try_from(value),
            Err(DateTimeConversionError::LeapSecond)
        );
    }

    #[test]
    fn a_date_time_needs_a_day() {
        for text in ["2024", "202403", "2024+0100", "202403-0500"] {
            assert_eq!(
                civil::DateTime::try_from(dt(text)),
                Err(DateTimeConversionError::NotPreciseToDay),
                "{text}"
            );
            assert_eq!(
                jiff::ZonedDateTime::try_from(dt(text)),
                Err(DateTimeConversionError::NotPreciseToDay),
                "{text}"
            );
        }
    }

    #[test]
    fn a_civil_date_time_is_zero_filled_and_ignores_the_offset() {
        let cases = [
            ("20240315", civil::datetime(2024, 3, 15, 0, 0, 0, 0)),
            ("2024031509", civil::datetime(2024, 3, 15, 9, 0, 0, 0)),
            ("202403150930", civil::datetime(2024, 3, 15, 9, 30, 0, 0)),
            (
                "20240315093015.25",
                civil::datetime(2024, 3, 15, 9, 30, 15, 250_000_000),
            ),
            (
                "202403150930+0900",
                civil::datetime(2024, 3, 15, 9, 30, 0, 0),
            ),
            (
                "202403150930-0500",
                civil::datetime(2024, 3, 15, 9, 30, 0, 0),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(civil::DateTime::try_from(dt(text)), Ok(expected), "{text}");
        }
    }

    #[test]
    fn a_zoned_date_time_needs_an_offset() {
        assert_eq!(
            jiff::ZonedDateTime::try_from(dt("20240315093000")),
            Err(DateTimeConversionError::NoOffset)
        );
        let value = jiff::ZonedDateTime::try_from(dt("20240315093000-0500")).unwrap();
        assert_eq!(value.offset(), jiff::tz::offset(-5));
        assert_eq!(value.datetime(), civil::datetime(2024, 3, 15, 9, 30, 0, 0));
        assert_eq!(
            value.timestamp().to_string(),
            "2024-03-15T14:30:00Z",
            "the instant the value names"
        );
        // A date alone is midnight at its offset.
        let midnight = jiff::ZonedDateTime::try_from(dt("20240315+1400")).unwrap();
        assert_eq!(midnight.timestamp().to_string(), "2024-03-14T10:00:00Z");
    }

    #[test]
    fn the_end_of_year_9999_is_beyond_jiffs_instants() {
        assert_eq!(
            jiff::ZonedDateTime::try_from(dt("99991231230000+0000")),
            Err(out_of_range("date time"))
        );
        assert!(civil::DateTime::try_from(dt("99991231230000+0000")).is_ok());
        // The cut-off is the instant 9999-12-30T22:00:00Z, whatever the offset.
        assert!(jiff::ZonedDateTime::try_from(dt("99991230220000+0000")).is_ok());
        assert!(jiff::ZonedDateTime::try_from(dt("99991231120000+1400")).is_ok());
        for text in [
            "99991230220001+0000",
            "99991231000000+0000",
            "99991231120001+1400",
            "99991230100001-1200",
        ] {
            assert_eq!(
                jiff::ZonedDateTime::try_from(dt(text)),
                Err(out_of_range("date time")),
                "{text}"
            );
        }
    }

    #[test]
    fn a_default_offset_makes_a_zoned_date_time() {
        let zone = UtcOffset::from_minutes(-300).unwrap();
        let filled = dt("20240315093000").with_default_offset(zone);
        let value = jiff::ZonedDateTime::try_from(filled).unwrap();
        assert_eq!(value.timestamp().to_string(), "2024-03-15T14:30:00Z");
    }

    #[test]
    fn an_offset_dt_cannot_carry_does_not_convert_back() {
        let value = civil::datetime(2024, 3, 15, 9, 30, 0, 0);
        let precision = DateTimePrecision::Minute;
        // Seconds in the offset (e.g. a local mean time before standard time zones).
        assert_eq!(
            DateTime::from_jiff_zoned(&zoned(value, 5 * 3600 + 30 * 60 + 15), precision),
            Err(out_of_range("UTC offset"))
        );
        assert_eq!(
            DateTime::from_jiff_zoned(&zoned(value, -12 * 3600 - 60), precision),
            Err(out_of_range("UTC offset"))
        );
        assert_eq!(
            DateTime::from_jiff_zoned(&zoned(value, 14 * 3600 + 60), precision),
            Err(out_of_range("UTC offset"))
        );
        // The bounds themselves convert.
        assert_eq!(
            DateTime::from_jiff_zoned(&zoned(value, -12 * 3600), precision),
            Ok(dt("202403150930-1200"))
        );
        assert_eq!(
            DateTime::from_jiff_zoned(&zoned(value, 14 * 3600), precision),
            Ok(dt("202403150930+1400"))
        );
        assert_eq!(
            DateTime::from_jiff_zoned(&zoned(value, 0), DateTimePrecision::Year),
            Ok(dt("2024+0000"))
        );
    }

    #[test]
    fn lower_parts_are_truncated_not_rounded() {
        let late = civil::datetime(2024, 12, 31, 23, 59, 59, 999_999_999);
        let cases = [
            (DateTimePrecision::Year, "2024"),
            (DateTimePrecision::Month, "202412"),
            (DateTimePrecision::Day, "20241231"),
            (DateTimePrecision::Hour, "2024123123"),
            (DateTimePrecision::Minute, "202412312359"),
            (DateTimePrecision::Second, "20241231235959"),
            (DateTimePrecision::Fraction(1), "20241231235959.9"),
            (DateTimePrecision::Fraction(6), "20241231235959.999999"),
        ];
        for (precision, expected) in cases {
            assert_eq!(
                DateTime::from_jiff(late, precision).map(|v| v.to_string()),
                Ok(expected.to_owned()),
                "{precision:?}"
            );
        }
        // 23:59:59.9999999 stays in the same day at every precision.
        let time = civil::time(23, 59, 59, 999_999_900);
        assert_eq!(
            Time::from_jiff(time, TimePrecision::Fraction(6)).map(|t| t.to_string()),
            Ok("235959.999999".to_owned())
        );
        assert_eq!(
            Time::from_jiff(time, TimePrecision::Hour).map(|t| t.to_string()),
            Ok("23".to_owned())
        );
        // Sub-microsecond nanoseconds are dropped, not rounded up.
        assert_eq!(
            Time::from_jiff(civil::time(0, 0, 0, 1_999), TimePrecision::Fraction(6))
                .map(|t| t.to_string()),
            Ok("000000.000001".to_owned())
        );
        assert_eq!(
            Time::from_jiff(civil::time(0, 0, 0, 999), TimePrecision::Fraction(6))
                .map(|t| t.to_string()),
            Ok("000000.000000".to_owned())
        );
    }

    #[test]
    fn fraction_digits_outside_one_to_six_are_refused() {
        let time = civil::time(1, 2, 3, 0);
        let value = civil::datetime(2024, 1, 2, 3, 4, 5, 0);
        for digits in [0, 7, u8::MAX] {
            assert_eq!(
                Time::from_jiff(time, TimePrecision::Fraction(digits)),
                Err(out_of_range("fractional-second digits")),
                "{digits}"
            );
            assert_eq!(
                DateTime::from_jiff(value, DateTimePrecision::Fraction(digits)),
                Err(out_of_range("fractional-second digits")),
                "{digits}"
            );
        }
    }

    /// The precision a time of ours has.
    fn time_precision(time: Time) -> TimePrecision {
        match (time.minute, time.second, time.fraction) {
            (None, _, _) => TimePrecision::Hour,
            (Some(_), None, _) => TimePrecision::Minute,
            (Some(_), Some(_), None) => TimePrecision::Second,
            (Some(_), Some(_), Some(fraction)) => TimePrecision::Fraction(fraction.digits()),
        }
    }

    /// The precision a date time of ours, precise to the day, has.
    fn date_time_precision(value: DateTime) -> DateTimePrecision {
        match value.time().map(time_precision) {
            None => DateTimePrecision::Day,
            Some(TimePrecision::Hour) => DateTimePrecision::Hour,
            Some(TimePrecision::Minute) => DateTimePrecision::Minute,
            Some(TimePrecision::Second) => DateTimePrecision::Second,
            Some(TimePrecision::Fraction(digits)) => DateTimePrecision::Fraction(digits),
        }
    }

    fn fraction() -> impl Strategy<Value = Fraction> {
        (1..=6_u8).prop_flat_map(|digits| {
            (0..10_u32.pow(u32::from(digits)))
                .prop_map(move |value| Fraction::new(digits, value).unwrap())
        })
    }

    /// Times jiff can represent: no leap second.
    fn time() -> impl Strategy<Value = Time> {
        let tail = prop_oneof![
            Just((None, None, None)),
            (0..60_u8).prop_map(|m| (Some(m), None, None)),
            (0..60_u8, 0..60_u8).prop_map(|(m, s)| (Some(m), Some(s), None)),
            (0..60_u8, 0..60_u8, fraction()).prop_map(|(m, s, f)| (Some(m), Some(s), Some(f))),
        ];
        (0..24_u8, tail).prop_map(|(h, (m, s, f))| Time::new(h, m, s, f).unwrap())
    }

    fn date() -> impl Strategy<Value = Date> {
        (0..=9999_u16, 1..=12_u8, 1..=31_u8)
            .prop_filter_map("day exists", |(y, m, d)| Date::new(y, m, d).ok())
    }

    /// Date times precise to the day, without a leap second, with an optional offset. Years
    /// stop at 9998: jiff's instants end at 9999-12-30T22:00:00Z.
    fn date_time() -> impl Strategy<Value = DateTime> {
        let offset = proptest::option::of(
            (-720..=840_i16).prop_map(|m| UtcOffset::from_minutes(m).unwrap()),
        );
        let date = date().prop_filter("instant in jiff's range", |d| d.year() < 9999);
        (date, proptest::option::of(time()), offset).prop_map(|(date, time, offset)| {
            let (hour, minute, second, fraction) = match time {
                Some(t) => (Some(t.hour), t.minute, t.second, t.fraction),
                None => (None, None, None, None),
            };
            DateTime::new(
                date.year(),
                Some(date.month()),
                Some(date.day()),
                hour,
                minute,
                second,
                fraction,
                offset,
            )
            .unwrap()
        })
    }

    fn jiff_date() -> impl Strategy<Value = civil::Date> {
        (0..=9999_i16, 1..=12_i8, 1..=31_i8)
            .prop_filter_map("day exists", |(y, m, d)| civil::Date::new(y, m, d).ok())
    }

    fn jiff_time() -> impl Strategy<Value = civil::Time> {
        (0..24_i8, 0..60_i8, 0..60_i8, 0..1_000_000_000_i32)
            .prop_map(|(h, m, s, n)| civil::time(h, m, s, n))
    }

    /// `time` with its nanoseconds truncated to microseconds.
    fn to_microseconds(time: civil::Time) -> civil::Time {
        let nanoseconds = time.subsec_nanosecond();
        time.with()
            .subsec_nanosecond(nanoseconds - nanoseconds % 1000)
            .build()
            .unwrap()
    }

    proptest! {
        #[test]
        fn dates_round_trip_through_jiff(date in date()) {
            prop_assert_eq!(Date::try_from(civil::Date::from(date)), Ok(date));
        }

        #[test]
        fn jiff_dates_round_trip_through_ours(date in jiff_date()) {
            let ours = Date::try_from(date).unwrap();
            prop_assert_eq!(civil::Date::from(ours), date);
        }

        #[test]
        fn times_round_trip_through_jiff(time in time()) {
            let converted = civil::Time::try_from(time).unwrap();
            prop_assert_eq!(Time::from_jiff(converted, time_precision(time)), Ok(time));
        }

        #[test]
        fn jiff_times_round_trip_through_ours_to_the_microsecond(time in jiff_time()) {
            let ours = Time::from_jiff(time, TimePrecision::Fraction(6)).unwrap();
            prop_assert_eq!(civil::Time::try_from(ours), Ok(to_microseconds(time)));
        }

        #[test]
        fn date_times_round_trip_through_jiff(value in date_time()) {
            let precision = date_time_precision(value);
            let civil = civil::DateTime::try_from(value).unwrap();
            let without_offset = DateTime::from_jiff(civil, precision).unwrap();
            // The offset is not part of the civil date time.
            prop_assert_eq!(without_offset, DateTime { offset: None, ..value });
            match value.offset() {
                Some(_) => {
                    let zoned = jiff::ZonedDateTime::try_from(value).unwrap();
                    prop_assert_eq!(DateTime::from_jiff_zoned(&zoned, precision), Ok(value));
                }
                None => {
                    prop_assert_eq!(
                        jiff::ZonedDateTime::try_from(value),
                        Err(DateTimeConversionError::NoOffset)
                    );
                }
            }
        }

        #[test]
        fn jiff_date_times_round_trip_through_ours_to_the_microsecond(
            date in jiff_date().prop_filter("instant in jiff's range", |d| d.year() < 9999),
            time in jiff_time(),
            offset in -720..=840_i32,
        ) {
            let value = date.to_datetime(time);
            let ours = DateTime::from_jiff(value, DateTimePrecision::Fraction(6)).unwrap();
            let expected = date.to_datetime(to_microseconds(time));
            prop_assert_eq!(civil::DateTime::try_from(ours), Ok(expected));

            let zoned = zoned(value, offset * 60);
            let ours = DateTime::from_jiff_zoned(&zoned, DateTimePrecision::Fraction(6)).unwrap();
            prop_assert_eq!(ours.offset().map(UtcOffset::minutes).map(i32::from), Some(offset));
            let back = jiff::ZonedDateTime::try_from(ours).unwrap();
            prop_assert_eq!(back.datetime(), expected);
            prop_assert_eq!(back.offset(), zoned.offset());
        }
    }
}
