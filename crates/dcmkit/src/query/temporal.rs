//! DA, TM and DT values by their meaning (PS3.4 §C.2.2.2.1.3, §C.2.2.2.5): each the span of
//! microseconds it stands for, with its offset from UTC if it carries one.

use crate::core::Vr;
use crate::object::{Date, DateTime, Fraction, TextError, Time, UtcOffset};

const MICROS_PER_SECOND: i64 = 1_000_000;
const MICROS_PER_MINUTE: i64 = 60 * MICROS_PER_SECOND;
const MICROS_PER_HOUR: i64 = 60 * MICROS_PER_MINUTE;
const MICROS_PER_DAY: i64 = 24 * MICROS_PER_HOUR;

/// The span a DA, TM or DT value stands for: from its first microsecond to its last, `"2230"`
/// being 22:30:00.000000 to 22:30:59.999999. A TM is within a day; a DA or DT counts in days of
/// the proleptic Gregorian calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::query) struct Span {
    first: i64,
    last: i64,
    /// The DT value's offset from UTC, in minutes east.
    offset: Option<i16>,
}

impl Span {
    /// The span of `text`, a value of `vr` (DA, TM or DT), its spaces trimmed.
    pub(in crate::query) fn parse(vr: Vr, text: &str) -> Result<Span, TextError> {
        let text = text.trim_matches(' ');
        match vr {
            Vr::Da => Ok(date_span(text.parse()?)),
            Vr::Tm => Ok(time_span(text.parse()?)),
            _ => Ok(date_time_span(text.parse()?)),
        }
    }

    /// The first and last microsecond of the two spans, made comparable: in UTC if both carry an
    /// offset, else as they are written.
    fn aligned(self, other: Span) -> ((i64, i64), (i64, i64)) {
        match (self.offset, other.offset) {
            (Some(a), Some(b)) => {
                let shift = |span: Span, minutes: i16| {
                    let by = i64::from(minutes) * MICROS_PER_MINUTE;
                    (span.first - by, span.last - by)
                };
                (shift(self, a), shift(other, b))
            }
            _ => ((self.first, self.last), (other.first, other.last)),
        }
    }

    /// Whether `self` and `other` are the same moment by meaning: their first microseconds are
    /// equal, `"2230"` being `"223000"` (PS3.4 §C.2.2.2.1.3).
    pub(in crate::query) fn same(self, other: Span) -> bool {
        let ((a, _), (b, _)) = self.aligned(other);
        a == b
    }

    /// Whether `self` begins after `other` begins.
    pub(in crate::query) fn after(self, other: Span) -> bool {
        let ((a, _), (b, _)) = self.aligned(other);
        a > b
    }

    /// Whether `self` begins no earlier than `bound` begins.
    pub(in crate::query) fn not_before(self, bound: Span) -> bool {
        let ((a, _), (b, _)) = self.aligned(bound);
        a >= b
    }

    /// Whether `self` begins no later than the last microsecond of `bound`: `"1030"` up to
    /// 10:30:59.999999.
    pub(in crate::query) fn not_after(self, bound: Span) -> bool {
        let ((a, _), (_, b)) = self.aligned(bound);
        a <= b
    }
}

fn date_span(date: Date) -> Span {
    let first = days_from_civil(date.year(), date.month(), date.day()) * MICROS_PER_DAY;
    Span {
        first,
        last: first + MICROS_PER_DAY - 1,
        offset: None,
    }
}

fn time_span(time: Time) -> Span {
    let (first, length) = clock(time.hour(), time.minute(), time.second(), time.fraction());
    Span {
        first,
        last: first + length - 1,
        offset: None,
    }
}

fn date_time_span(value: DateTime) -> Span {
    let year = value.year();
    let month = value.month().unwrap_or(1);
    let day = value.day().unwrap_or(1);
    let midnight = days_from_civil(year, month, day) * MICROS_PER_DAY;
    let (first, last) = match (value.month(), value.day(), value.hour()) {
        (None, _, _) => (
            midnight,
            days_from_civil(year + 1, 1, 1) * MICROS_PER_DAY - 1,
        ),
        (Some(_), None, _) => {
            let next = if month == 12 {
                days_from_civil(year + 1, 1, 1)
            } else {
                days_from_civil(year, month + 1, 1)
            };
            (midnight, next * MICROS_PER_DAY - 1)
        }
        (Some(_), Some(_), None) => (midnight, midnight + MICROS_PER_DAY - 1),
        (Some(_), Some(_), Some(hour)) => {
            let (time, length) = clock(hour, value.minute(), value.second(), value.fraction());
            (midnight + time, midnight + time + length - 1)
        }
    };
    Span {
        first,
        last,
        offset: value.offset().map(UtcOffset::minutes),
    }
}

/// The microsecond of the day a time begins at, and how many microseconds its precision spans.
fn clock(
    hour: u8,
    minute: Option<u8>,
    second: Option<u8>,
    fraction: Option<Fraction>,
) -> (i64, i64) {
    let first = i64::from(hour) * MICROS_PER_HOUR
        + i64::from(minute.unwrap_or(0)) * MICROS_PER_MINUTE
        + i64::from(second.unwrap_or(0)) * MICROS_PER_SECOND
        + fraction.map_or(0, |f| i64::from(f.microseconds()));
    let length = match (minute, second, fraction) {
        (None, _, _) => MICROS_PER_HOUR,
        (Some(_), None, _) => MICROS_PER_MINUTE,
        (Some(_), Some(_), None) => MICROS_PER_SECOND,
        (Some(_), Some(_), Some(f)) => 10_i64.pow(6 - u32::from(f.digits())),
    };
    (first, length)
}

/// The day number of `year`-`month`-`day` of the proleptic Gregorian calendar, counted from
/// 0000-03-01; only differences of day numbers mean anything here.
fn days_from_civil(year: u16, month: u8, day: u8) -> i64 {
    // Years start in March, so that the leap day ends one.
    let (year, month) = if month <= 2 {
        (i64::from(year) - 1, i64::from(month) + 9)
    } else {
        (i64::from(year), i64::from(month) - 3)
    };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(vr: Vr, text: &str) -> Span {
        Span::parse(vr, text).expect("a valid value")
    }

    #[test]
    fn days_count_across_leap_years() {
        let a = days_from_civil(2000, 2, 28);
        assert_eq!(days_from_civil(2000, 3, 1) - a, 2, "2000 is a leap year");
        let b = days_from_civil(1900, 2, 28);
        assert_eq!(days_from_civil(1900, 3, 1) - b, 1, "1900 is not");
        let year_zero = days_from_civil(1, 1, 1) - days_from_civil(0, 1, 1);
        assert_eq!(year_zero, 366, "year 0 is a leap year");
    }

    #[test]
    fn times_match_by_meaning() {
        // PS3.4 §C.2.2.2.1.3: the TM "2230" matches "223000".
        assert!(span(Vr::Tm, "2230").same(span(Vr::Tm, "223000")));
        assert!(!span(Vr::Tm, "2230").same(span(Vr::Tm, "223001")));
        // The DT "19980128103000.0000" matches "19980128103000".
        assert!(span(Vr::Dt, "19980128103000.0000").same(span(Vr::Dt, "19980128103000")));
    }

    #[test]
    fn offsets_count_when_both_values_have_one() {
        let utc = span(Vr::Dt, "19980128103000+0000");
        let west = span(Vr::Dt, "19980128073000-0300");
        assert!(utc.same(west));
        let local = span(Vr::Dt, "19980128073000");
        assert!(
            !utc.same(local),
            "without an offset a value is taken as written"
        );
    }

    #[test]
    fn a_bound_spans_its_precision() {
        let bound = span(Vr::Tm, "1030");
        assert!(span(Vr::Tm, "103059.999999").not_after(bound));
        assert!(!span(Vr::Tm, "1031").not_after(bound));
        let month = span(Vr::Dt, "202002");
        assert!(span(Vr::Dt, "20200229235959").not_after(month));
        assert!(!span(Vr::Dt, "20200301").not_after(month));
        let december = span(Vr::Dt, "202012");
        assert!(span(Vr::Dt, "20201231").not_after(december));
        let year = span(Vr::Dt, "2020");
        assert!(span(Vr::Dt, "20201231235959").not_after(year));
        assert!(span(Vr::Dt, "20200101").not_before(year));
        assert!(span(Vr::Da, "20200102").after(span(Vr::Da, "20200101")));
    }
}
