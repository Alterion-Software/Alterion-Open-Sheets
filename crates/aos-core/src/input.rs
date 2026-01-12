//! What typing into a cell means: Excel's rules for telling a number, a date,
//! a time, a percentage or a formula from plain text, and the number format a
//! typed value implies (typing "$1,234.50" leaves the cell in currency).

use chrono::{Datelike, Local};

use crate::date;
use crate::value::{CellError, Value};

/// A typed entry, classified.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Entry {
    /// Nothing: clear the contents.
    Clear,
    /// Formula source without the '='.
    Formula(String),
    /// A constant, and the number format typing it implies.
    Value(Value, Option<&'static str>),
}

/// Classify typed text the way Excel does.
pub(crate) fn parse_entry(text: &str, date1904: bool) -> Entry {
    if text.is_empty() {
        return Entry::Clear;
    }
    if let Some(rest) = text.strip_prefix('\'') {
        return Entry::Value(Value::Text(rest.to_string()), None);
    }
    if let Some(rest) = text.strip_prefix('=')
        && !rest.trim().is_empty()
    {
        return Entry::Formula(rest.to_string());
    }
    let t = text.trim();
    if t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false") {
        return Entry::Value(Value::Bool(t.eq_ignore_ascii_case("true")), None);
    }
    if let Some(e) = CellError::parse(t) {
        return Entry::Value(Value::Error(e), None);
    }
    if let Some((n, fmt)) = parse_number(t) {
        return Entry::Value(Value::Number(n), fmt);
    }
    if let Some((serial, fmt)) = parse_date_time(t) {
        let serial = if date1904 && serial >= date::EPOCH_1904_OFFSET { serial - date::EPOCH_1904_OFFSET } else { serial };
        return Entry::Value(Value::Number(serial), Some(fmt));
    }
    Entry::Value(Value::Text(text.to_string()), None)
}

/// Text that reads as a number, the way arithmetic coerces it: plain
/// numbers, thousands separators, currency, percentages, dates and times.
pub(crate) fn text_to_number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    parse_number(t).map(|(n, _)| n).or_else(|| parse_date_time(t).map(|(n, _)| n))
}

/// Text that reads as a date or time, as DATEVALUE and TIMEVALUE need.
pub(crate) fn text_to_date(text: &str) -> Option<f64> {
    parse_date_time(text.trim()).map(|(n, _)| n)
}

/// A number with optional sign, currency, thousands separators, decimals,
/// exponent, percent sign or accounting parentheses, and the format it
/// implies.
fn parse_number(t: &str) -> Option<(f64, Option<&'static str>)> {
    let mut s = t;
    let mut neg = false;
    if let Some(inner) = s.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        s = inner.trim();
        neg = true;
    }
    let mut currency = false;
    let take_sign = |s: &mut &str, neg: &mut bool| {
        if let Some(r) = s.strip_prefix('-') {
            *s = r.trim_start();
            *neg = !*neg;
        } else if let Some(r) = s.strip_prefix('+') {
            *s = r.trim_start();
        }
    };
    take_sign(&mut s, &mut neg);
    if let Some(r) = s.strip_prefix('$') {
        s = r.trim_start();
        currency = true;
        take_sign(&mut s, &mut neg);
    }
    let percent = if let Some(r) = s.strip_suffix('%') {
        s = r.trim_end();
        true
    } else {
        false
    };
    if s.is_empty() {
        return None;
    }
    // Fraction "1 1/2" (a bare "3/4" is a date, as in Excel).
    if let Some((whole, frac)) = s.split_once(' ')
        && let Some((n, d)) = frac.trim().split_once('/')
        && !currency
        && !percent
    {
        let (w, n, d): (u64, u64, u64) = (whole.parse().ok()?, n.parse().ok()?, d.parse().ok()?);
        if d == 0 {
            return None;
        }
        let v = w as f64 + n as f64 / d as f64;
        return Some((if neg { -v } else { v }, Some(if d >= 10 { "# ??/??" } else { "# ?/?" })));
    }
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let (int, dec) = match mantissa.split_once('.') {
        Some((i, d)) => (i, Some(d)),
        None => (mantissa, None),
    };
    if int.is_empty() && dec.is_none_or(str::is_empty) {
        return None;
    }
    if dec.is_some_and(|d| !d.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let grouped = int.contains(',');
    if grouped {
        let groups: Vec<&str> = int.split(',').collect();
        let ok = !groups[0].is_empty()
            && groups[0].len() <= 3
            && groups.iter().all(|g| g.bytes().all(|b| b.is_ascii_digit()))
            && groups[1..].iter().all(|g| g.len() == 3);
        if !ok {
            return None;
        }
    } else if !int.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut num_text = int.replace(',', "");
    if let Some(d) = dec {
        num_text.push('.');
        num_text.push_str(d);
    }
    if let Some(e) = exp {
        let digits = e.strip_prefix(['+', '-']).unwrap_or(e);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        num_text.push('e');
        num_text.push_str(e);
    }
    let mut n: f64 = num_text.parse().ok()?;
    if !n.is_finite() {
        return None;
    }
    if percent {
        n /= 100.0;
    }
    if neg {
        n = -n;
    }
    let has_dec = dec.is_some_and(|d| !d.is_empty());
    let fmt = if percent {
        Some(if has_dec { "0.00%" } else { "0%" })
    } else if currency {
        Some(if has_dec { "$#,##0.00" } else { "$#,##0" })
    } else if exp.is_some() {
        Some("0.00E+00")
    } else if grouped {
        Some(if has_dec { "#,##0.00" } else { "#,##0" })
    } else {
        None
    };
    Some((n, fmt))
}

fn month_from_name(s: &str) -> Option<u32> {
    let l = s.to_ascii_lowercase();
    if l.len() < 3 {
        return None;
    }
    crate::numfmt::MONTHS.iter().position(|m| m.to_ascii_lowercase().starts_with(&l)).map(|i| i as u32 + 1)
}

fn two_digit_year(y: i64, digits: usize) -> i64 {
    if digits <= 2 {
        if y < 30 { 2000 + y } else { 1900 + y }
    } else {
        y
    }
}

/// A date, a time, or both, in the forms an en-US Excel accepts, as a 1900
/// system serial and the format Excel would give the cell.
pub(crate) fn parse_date_time(t: &str) -> Option<(f64, &'static str)> {
    if let Some(r) = parse_time(t) {
        return Some(r);
    }
    if let Some(r) = parse_date(t) {
        return Some(r);
    }
    // "date time": split at the last space before something with a colon.
    let colon = t.find(':')?;
    let split = t[..colon].rfind(' ')?;
    let (d, _) = parse_date(t[..split].trim())?;
    let (tm, _) = parse_time(t[split..].trim())?;
    Some((d + tm, "m/d/yyyy h:mm"))
}

fn parse_time(t: &str) -> Option<(f64, &'static str)> {
    let lower = t.to_ascii_lowercase();
    let (body, pm) = if let Some(b) = lower.strip_suffix("am").or_else(|| lower.strip_suffix('a')) {
        (b.trim_end().to_string(), Some(false))
    } else if let Some(b) = lower.strip_suffix("pm").or_else(|| lower.strip_suffix('p')) {
        (b.trim_end().to_string(), Some(true))
    } else {
        (lower.clone(), None)
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let num = |s: &str| -> Option<f64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') || s.matches('.').count() > 1 {
            return None;
        }
        s.parse().ok()
    };
    let h = num(parts[0])?;
    let m = num(parts[1])?;
    let s = if parts.len() == 3 { num(parts[2])? } else { 0.0 };
    if h.fract() != 0.0 || m.fract() != 0.0 || m >= 60.0 || s >= 60.0 {
        return None;
    }
    let h = match pm {
        Some(pm) => {
            if !(1.0..=12.0).contains(&h) && h != 0.0 {
                return None;
            }
            (h % 12.0) + if pm { 12.0 } else { 0.0 }
        }
        None => h,
    };
    if h >= 10_000.0 {
        return None;
    }
    let serial = (h * 3600.0 + m * 60.0 + s) / 86_400.0;
    let fmt = match (pm.is_some(), parts.len() == 3, h >= 24.0) {
        (_, _, true) => "[h]:mm:ss",
        (true, false, _) => "h:mm AM/PM",
        (true, true, _) => "h:mm:ss AM/PM",
        (false, false, _) => "h:mm",
        (false, true, _) => "h:mm:ss",
    };
    Some((serial, fmt))
}

fn parse_date(t: &str) -> Option<(f64, &'static str)> {
    let serial = |y: i64, m: i64, d: i64| -> Option<f64> {
        if !(1..=12).contains(&m) || d < 1 || d as u32 > date::days_in_month(y as i32, m as u32) || !(1900..=9999).contains(&y) {
            return None;
        }
        date::serial_from_ymd(y, m, d, false)
    };
    let num = |s: &str| -> Option<(i64, usize)> {
        let s = s.trim();
        (!s.is_empty() && s.len() <= 4 && s.bytes().all(|b| b.is_ascii_digit())).then(|| (s.parse().unwrap_or(0), s.len()))
    };
    let this_year = Local::now().year() as i64;
    // Numeric with slashes or dashes: m/d/yyyy, m/d, yyyy-mm-dd, m-d-yyyy.
    for sep in ['/', '-'] {
        let parts: Vec<&str> = t.split(sep).collect();
        if parts.len() < 2 || parts.len() > 3 || !parts.iter().all(|p| num(p).is_some()) {
            continue;
        }
        let p: Vec<(i64, usize)> = parts.iter().filter_map(|p| num(p)).collect();
        if p.len() == 3 && p[0].1 == 4 {
            return serial(p[0].0, p[1].0, p[2].0).map(|s| (s, "m/d/yyyy"));
        }
        if p.len() == 3 {
            return serial(two_digit_year(p[2].0, p[2].1), p[0].0, p[1].0).map(|s| (s, "m/d/yyyy"));
        }
        // m/d is this year; m/yyyy is the first of that month.
        if p[1].1 == 4 {
            return serial(p[1].0, p[0].0, 1).map(|s| (s, "mmm-yy"));
        }
        return serial(this_year, p[0].0, p[1].0).map(|s| (s, "d-mmm"));
    }
    // With a month name: 5-Mar-2024, 5 Mar 2024, 5-Mar, Mar-24, March 5, 2024.
    let cleaned = t.replace(',', " ");
    let words: Vec<&str> = cleaned.split(['-', ' ', '/']).filter(|w| !w.is_empty()).collect();
    match words.as_slice() {
        [d, m, y] if num(d).is_some() && month_from_name(m).is_some() => {
            let (y, yd) = num(y)?;
            serial(two_digit_year(y, yd), month_from_name(m)? as i64, num(d)?.0).map(|s| (s, "d-mmm-yy"))
        }
        [m, d, y] if month_from_name(m).is_some() && num(d).is_some() => {
            let (y, yd) = num(y)?;
            serial(two_digit_year(y, yd), month_from_name(m)? as i64, num(d)?.0).map(|s| (s, "d-mmm-yy"))
        }
        [d, m] if num(d).is_some_and(|(v, _)| v <= 31) && month_from_name(m).is_some() => {
            serial(this_year, month_from_name(m)? as i64, num(d)?.0).map(|s| (s, "d-mmm"))
        }
        [m, y] if month_from_name(m).is_some() && num(y).is_some() => {
            let (y, yd) = num(y)?;
            serial(two_digit_year(y, yd), month_from_name(m)? as i64, 1).map(|s| (s, "mmm-yy"))
        }
        _ => None,
    }
}

/// The character for a Windows-1252 code.
pub(crate) fn cp1252_char(b: u8) -> char {
    const HIGH: [u32; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D,
        0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D,
        0x017E, 0x0178,
    ];
    if (0x80..0xA0).contains(&b) { char::from_u32(HIGH[(b - 0x80) as usize]).unwrap_or('?') } else { b as char }
}

/// The Windows-1252 code of a character, 63 ('?') when it has none.
pub(crate) fn cp1252_code(c: char) -> u8 {
    if (c as u32) < 0x80 || (0xA0..0x100).contains(&(c as u32)) {
        return c as u32 as u8;
    }
    (0x80..0xA0u8).find(|&b| cp1252_char(b) == c).unwrap_or(b'?')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(t: &str) -> Entry {
        parse_entry(t, false)
    }

    #[test]
    fn numbers_and_their_formats() {
        assert_eq!(v("12.5"), Entry::Value(Value::Number(12.5), None));
        assert_eq!(v("-3"), Entry::Value(Value::Number(-3.0), None));
        assert_eq!(v("1,234"), Entry::Value(Value::Number(1234.0), Some("#,##0")));
        assert_eq!(v("$1,234.50"), Entry::Value(Value::Number(1234.5), Some("$#,##0.00")));
        assert_eq!(v("-$5"), Entry::Value(Value::Number(-5.0), Some("$#,##0")));
        assert_eq!(v("12%"), Entry::Value(Value::Number(0.12), Some("0%")));
        assert_eq!(v("12.5%"), Entry::Value(Value::Number(0.125), Some("0.00%")));
        assert_eq!(v("1e3"), Entry::Value(Value::Number(1000.0), Some("0.00E+00")));
        assert_eq!(v("(100)"), Entry::Value(Value::Number(-100.0), None));
        assert_eq!(v("1 1/2"), Entry::Value(Value::Number(1.5), Some("# ?/?")));
        assert_eq!(v(".5"), Entry::Value(Value::Number(0.5), None));
        assert_eq!(v("1,23"), Entry::Value(Value::Text("1,23".into()), None));
        assert_eq!(v("12abc"), Entry::Value(Value::Text("12abc".into()), None));
    }

    #[test]
    fn other_kinds() {
        assert_eq!(v(""), Entry::Clear);
        assert_eq!(v("=SUM(A1)"), Entry::Formula("SUM(A1)".into()));
        assert_eq!(v("'123"), Entry::Value(Value::Text("123".into()), None));
        assert_eq!(v("true"), Entry::Value(Value::Bool(true), None));
        assert_eq!(v("#N/A"), Entry::Value(Value::Error(CellError::NA), None));
        assert_eq!(v("="), Entry::Value(Value::Text("=".into()), None));
        assert_eq!(v("hello"), Entry::Value(Value::Text("hello".into()), None));
    }

    #[test]
    fn dates_and_times() {
        assert_eq!(v("3/5/2024"), Entry::Value(Value::Number(45356.0), Some("m/d/yyyy")));
        assert_eq!(v("2024-03-05"), Entry::Value(Value::Number(45356.0), Some("m/d/yyyy")));
        assert_eq!(v("5-Mar-2024"), Entry::Value(Value::Number(45356.0), Some("d-mmm-yy")));
        assert_eq!(v("March 5, 2024"), Entry::Value(Value::Number(45356.0), Some("d-mmm-yy")));
        assert_eq!(v("3/5/24"), Entry::Value(Value::Number(45356.0), Some("m/d/yyyy")));
        assert_eq!(v("13:45"), Entry::Value(Value::Number((13.0 * 60.0 + 45.0) / 1440.0), Some("h:mm")));
        assert_eq!(v("1:45 PM"), Entry::Value(Value::Number((13.0 * 60.0 + 45.0) / 1440.0), Some("h:mm AM/PM")));
        assert_eq!(v("12:00 am"), Entry::Value(Value::Number(0.0), Some("h:mm AM/PM")));
        assert_eq!(v("1:02:03"), Entry::Value(Value::Number((3600.0 + 123.0) / 86400.0), Some("h:mm:ss")));
        assert_eq!(v("3/5/2024 13:45"), Entry::Value(Value::Number(45356.0 + 13.0 / 24.0 + 45.0 / 1440.0), Some("m/d/yyyy h:mm")));
        assert_eq!(v("2/30/2024"), Entry::Value(Value::Text("2/30/2024".into()), None));
        assert_eq!(parse_entry("3/5/2024", true), Entry::Value(Value::Number(45356.0 - 1462.0), Some("m/d/yyyy")));
        assert_eq!(text_to_number(" 1/2/2024 "), Some(45293.0));
        assert_eq!(text_to_number("abc"), None);
        assert!(matches!(v("5-Mar"), Entry::Value(Value::Number(_), Some("d-mmm"))));
    }

    #[test]
    fn code_page() {
        assert_eq!(cp1252_char(65), 'A');
        assert_eq!(cp1252_char(0x80), '\u{20AC}');
        assert_eq!(cp1252_code('\u{20AC}'), 0x80);
        assert_eq!(cp1252_code('\u{4E00}'), b'?');
    }
}
