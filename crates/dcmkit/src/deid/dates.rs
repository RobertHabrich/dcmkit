//! Shifting DA and DT values by whole days, for the Retain Longitudinal Temporal Information With
//! Modified Dates Option (PS3.15 §E.3.6).

use crate::object::{Date, DateTime};

/// The DA value `text` (`YYYYMMDD`, PS3.5 Table 6.2-1) moved by `days`; `None` if it is no date,
/// or the result falls outside the years a DA can hold.
pub(in crate::deid) fn shift_date(text: &str, days: i32) -> Option<String> {
    let date: Date = text.parse().ok()?;
    shifted(date, days).map(|date| date.to_string())
}

/// The DT value `text` (`YYYYMMDDHHMMSS.FFFFFF&ZZXX`, PS3.5 Table 6.2-1) with its date moved by
/// `days`, the time, fraction and offset as they are; `None` if it is no date time, or gives no
/// day (a year, or a year and month, cannot move by days).
pub(in crate::deid) fn shift_date_time(text: &str, days: i32) -> Option<String> {
    let value: DateTime = text.parse().ok()?;
    let date = value.date()?;
    let rest = text.get(8..)?;
    shifted(date, days).map(|date| format!("{date}{rest}"))
}

/// `date` moved by `days`, if the result is a valid date.
fn shifted(date: Date, days: i32) -> Option<Date> {
    let day = days_from_civil(
        i64::from(date.year()),
        i64::from(date.month()),
        i64::from(date.day()),
    )
    .checked_add(i64::from(days))?;
    let (year, month, day) = civil_from_days(day);
    Date::new(
        u16::try_from(year).ok()?,
        u8::try_from(month).ok()?,
        u8::try_from(day).ok()?,
    )
    .ok()
}

/// The number of days from 1970-01-01 to the proleptic Gregorian date `year-month-day`, counted
/// in 400-year eras of 146097 days, with March as the first month of a year so that the leap day
/// ends it.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{civil_from_days, days_from_civil, shift_date, shift_date_time};

    #[test]
    fn shifts_dates_across_months_years_and_leap_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(
            days_from_civil(2000, 3, 1) - days_from_civil(2000, 2, 28),
            2
        );
        assert_eq!(
            days_from_civil(1900, 3, 1) - days_from_civil(1900, 2, 28),
            1
        );
        assert_eq!(shift_date("20240301", -1).as_deref(), Some("20240229"));
        assert_eq!(shift_date("20230301", -1).as_deref(), Some("20230228"));
        assert_eq!(shift_date("20240101", -365).as_deref(), Some("20230101"));
        assert_eq!(shift_date("20241231", 1).as_deref(), Some("20250101"));
        assert_eq!(shift_date("2024-01-01", 1), None);
        assert_eq!(shift_date("20240230", 1), None, "no such date");
    }

    #[test]
    fn shifts_the_date_of_a_date_time() {
        assert_eq!(
            shift_date_time("20240301123000.5+0100", -1).as_deref(),
            Some("20240229123000.5+0100")
        );
        assert_eq!(shift_date_time("20240301", -1).as_deref(), Some("20240229"));
        assert_eq!(shift_date_time("202403", -1), None, "no day");
        assert_eq!(shift_date_time("2024", -1), None, "no day");
        assert_eq!(shift_date_time("garbage!", -1), None);
    }

    proptest! {
        #[test]
        fn days_round_trip(days in -1_000_000i64..3_000_000) {
            let (y, m, d) = civil_from_days(days);
            prop_assert_eq!(days_from_civil(y, m, d), days);
        }

        #[test]
        fn a_shift_moves_by_that_many_days(
            y in 1000i64..9000, m in 1i64..=12, d in 1i64..=28, shift in -4000i32..4000,
        ) {
            let text = format!("{y:04}{m:02}{d:02}");
            let shifted = shift_date(&text, shift).expect("in range");
            let (sy, sm, sd) = (
                shifted[..4].parse::<i64>().unwrap(),
                shifted[4..6].parse::<i64>().unwrap(),
                shifted[6..].parse::<i64>().unwrap(),
            );
            prop_assert_eq!(
                days_from_civil(sy, sm, sd) - days_from_civil(y, m, d),
                i64::from(shift)
            );
        }
    }
}
