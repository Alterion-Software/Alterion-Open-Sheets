//! Excel's date serial numbers.
//!
//! In the 1900 system serial 1 is 1900-01-01 and serial 60 is 1900-02-29, a
//! day that never existed: Lotus 1-2-3 treated 1900 as a leap year and Excel
//! kept the mistake so its files would agree. Every serial from 61 on is
//! therefore one more than a plain day count from 1899-12-31. The 1904 system
//! (old Mac workbooks) counts from 1904-01-01 as serial 0 and has no such day.

use chrono::{Datelike, Duration, NaiveDate};

/// Days between the 1900 and 1904 epochs as Excel counts them.
pub const EPOCH_1904_OFFSET: f64 = 1462.0;

/// The largest serial Excel accepts, 9999-12-31 in the 1900 system.
pub const MAX_SERIAL: f64 = 2_958_465.0;

fn base_1900_early() -> NaiveDate {
    NaiveDate::from_ymd_opt(1899, 12, 31).unwrap_or_default()
}

fn base_1900_late() -> NaiveDate {
    NaiveDate::from_ymd_opt(1899, 12, 30).unwrap_or_default()
}

fn base_1904() -> NaiveDate {
    NaiveDate::from_ymd_opt(1904, 1, 1).unwrap_or_default()
}

/// The serial of the first day of a month, with the month already normalised
/// to 1..=12.
fn first_of_month(year: i32, month: u32, date1904: bool) -> Option<i64> {
    let d = NaiveDate::from_ymd_opt(year, month, 1)?;
    Some(if date1904 {
        (d - base_1904()).num_days()
    } else if (year, month) < (1900, 3) {
        (d - base_1900_early()).num_days()
    } else {
        (d - base_1900_late()).num_days()
    })
}

/// DATE(year, month, day) with Excel's rules: a year below 1900 has 1900
/// added, and months and days run over into the next (or back into the
/// previous) month or year. The day arithmetic is done on serials so that
/// DATE(1900,2,29) lands on Excel's phantom 60 rather than on March 1st.
pub fn serial_from_ymd(year: i64, month: i64, day: i64, date1904: bool) -> Option<f64> {
    let mut year = year;
    if (0..1900).contains(&year) {
        year += 1900;
    }
    if !(0..=9999).contains(&year) {
        return None;
    }
    let months = year * 12 + (month - 1);
    let (y, m) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    let first = first_of_month(y as i32, m as u32, date1904)?;
    let serial = first + day - 1;
    let max = if date1904 { MAX_SERIAL - EPOCH_1904_OFFSET } else { MAX_SERIAL };
    (serial >= 0 && (serial as f64) <= max).then_some(serial as f64)
}

/// (year, month, day) for a serial. Serial 0 in the 1900 system is shown by
/// Excel as January 0, 1900, so it is returned as (1900, 1, 0).
pub fn ymd_from_serial(serial: f64, date1904: bool) -> Option<(i32, u32, u32)> {
    if !serial.is_finite() || serial < 0.0 {
        return None;
    }
    let n = serial.floor() as i64;
    if date1904 {
        if n as f64 > MAX_SERIAL - EPOCH_1904_OFFSET {
            return None;
        }
        let d = base_1904() + Duration::days(n);
        return Some((d.year(), d.month(), d.day()));
    }
    if n as f64 > MAX_SERIAL {
        return None;
    }
    match n {
        0 => Some((1900, 1, 0)),
        60 => Some((1900, 2, 29)),
        _ => {
            let d = if n < 60 { base_1900_early() } else { base_1900_late() } + Duration::days(n);
            Some((d.year(), d.month(), d.day()))
        }
    }
}

/// A real calendar date for a serial, for day arithmetic that must not see
/// the phantom day (EDATE, EOMONTH, NETWORKDAYS). Serial 60 maps to 1900-02-28
/// and 0 to 1899-12-31, the nearest days that exist.
pub fn naive_from_serial(serial: f64, date1904: bool) -> Option<NaiveDate> {
    let (y, m, d) = ymd_from_serial(serial, date1904)?;
    if d == 0 {
        return NaiveDate::from_ymd_opt(1899, 12, 31);
    }
    NaiveDate::from_ymd_opt(y, m, d).or_else(|| NaiveDate::from_ymd_opt(y, m, d - 1))
}

/// The serial of a real calendar date.
pub fn serial_from_naive(d: NaiveDate, date1904: bool) -> Option<f64> {
    serial_from_ymd(d.year() as i64, d.month() as i64, d.day() as i64, date1904)
}

/// Day of the week for a serial, 0 = Sunday. In the 1900 system serial 1 is a
/// Sunday, which is wrong for the real 1900-01-01 but is what Excel answers.
pub fn weekday_sun0(serial: f64, date1904: bool) -> u32 {
    let n = serial.floor() as i64 + if date1904 { EPOCH_1904_OFFSET as i64 } else { 0 };
    ((n + 6).rem_euclid(7)) as u32
}

/// Hours, minutes, seconds and milliseconds of a serial's time of day, rounded
/// to the millisecond the way Excel rounds before showing a time.
pub fn hms_from_serial(serial: f64) -> (u32, u32, u32, u32) {
    let frac = serial - serial.floor();
    let ms = (frac * 86_400_000.0).round() as u64 % 86_400_000;
    let (h, rest) = (ms / 3_600_000, ms % 3_600_000);
    let (m, rest) = (rest / 60_000, rest % 60_000);
    (h as u32, m as u32, (rest / 1000) as u32, (rest % 1000) as u32)
}

/// Days in a month of the given year, with Excel's February 1900 of 29 days.
pub fn days_in_month(year: i32, month: u32) -> u32 {
    if year == 1900 && month == 2 {
        return 29;
    }
    let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    match (NaiveDate::from_ymd_opt(ny, nm, 1), NaiveDate::from_ymd_opt(year, month, 1)) {
        (Some(a), Some(b)) => (a - b).num_days() as u32,
        _ => 30,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_1900_system_and_its_phantom_day() {
        assert_eq!(serial_from_ymd(1900, 1, 1, false), Some(1.0));
        assert_eq!(serial_from_ymd(1900, 2, 28, false), Some(59.0));
        assert_eq!(serial_from_ymd(1900, 2, 29, false), Some(60.0));
        assert_eq!(serial_from_ymd(1900, 3, 1, false), Some(61.0));
        assert_eq!(serial_from_ymd(2024, 3, 5, false), Some(45356.0));
        assert_eq!(serial_from_ymd(2024, 13, 1, false), serial_from_ymd(2025, 1, 1, false));
        assert_eq!(serial_from_ymd(2024, 1, 0, false), serial_from_ymd(2023, 12, 31, false));
        assert_eq!(serial_from_ymd(108, 1, 1, false), serial_from_ymd(2008, 1, 1, false));
        assert_eq!(ymd_from_serial(60.0, false), Some((1900, 2, 29)));
        assert_eq!(ymd_from_serial(61.0, false), Some((1900, 3, 1)));
        assert_eq!(ymd_from_serial(45356.75, false), Some((2024, 3, 5)));
        assert_eq!(ymd_from_serial(0.0, false), Some((1900, 1, 0)));
        assert_eq!(weekday_sun0(1.0, false), 0);
        assert_eq!(weekday_sun0(45356.0, false), 2);
    }

    #[test]
    fn the_1904_system() {
        assert_eq!(serial_from_ymd(1904, 1, 1, true), Some(0.0));
        assert_eq!(serial_from_ymd(2024, 3, 5, true), Some(45356.0 - EPOCH_1904_OFFSET));
        assert_eq!(ymd_from_serial(0.0, true), Some((1904, 1, 1)));
        assert_eq!(weekday_sun0(0.0, true), 5);
    }

    #[test]
    fn time_of_day() {
        assert_eq!(hms_from_serial(0.5), (12, 0, 0, 0));
        assert_eq!(hms_from_serial(45356.0 + 13.0 / 24.0 + 45.0 / 1440.0), (13, 45, 0, 0));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(1900, 2), 29);
        assert_eq!(days_in_month(2023, 2), 28);
    }
}
