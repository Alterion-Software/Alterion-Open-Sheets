//! .xls and .ods reading through calamine: values and formulas. calamine
//! does not report styles for these formats, so dates are given a plain date
//! format and everything else keeps General.

use std::path::Path;

use calamine::{Data, Reader, open_workbook_auto};

use super::ods::from_openformula;
use super::xlsx_read::clean_formula;
use crate::addr::{CellRef, MAX_COLS, MAX_ROWS};
use crate::book::{Book, DefinedName};
use crate::date::serial_from_ymd;
use crate::sheet::{Cell, Sheet};
use crate::style::{Style, StyleId};
use crate::value::{CellError, Value};

/// "2024-03-05" or "2024-03-05T10:30:00" as a serial and whether it has a time.
fn iso_datetime(s: &str) -> Option<(f64, bool)> {
    let (date, time) = match s.split_once('T') {
        Some((d, t)) => (d, Some(t)),
        None => (s, None),
    };
    let mut it = date.split('-');
    let (y, m, d) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    let day = serial_from_ymd(y, m, d, false)?;
    let frac = match time {
        Some(t) => {
            let mut p = t.trim_end_matches('Z').split(':');
            let h: f64 = p.next()?.parse().ok()?;
            let mi: f64 = p.next().unwrap_or("0").parse().ok()?;
            let se: f64 = p.next().unwrap_or("0").parse().ok()?;
            (h * 3600.0 + mi * 60.0 + se) / 86400.0
        }
        None => 0.0,
    };
    Some((day + frac, frac != 0.0))
}

/// "PT10H30M00S" (or with days, "P1DT2H") as a fraction of days.
fn iso_duration(s: &str) -> Option<f64> {
    let s = s.strip_prefix('-').unwrap_or(s);
    let body = s.strip_prefix('P')?;
    let mut total = 0.0;
    let mut num = String::new();
    for c in body.chars() {
        match c {
            'T' => {}
            '0'..='9' | '.' => num.push(c),
            unit => {
                let n: f64 = num.parse().ok()?;
                num.clear();
                total += match unit {
                    'D' => n,
                    'H' => n / 24.0,
                    'M' => n / 1440.0,
                    'S' => n / 86400.0,
                    _ => return None,
                };
            }
        }
    }
    Some(total)
}

pub(crate) fn read(path: &Path) -> Result<Book, String> {
    let mut wb = open_workbook_auto(path).map_err(|e| format!("Could not read the file: {e}"))?;
    let mut book = Book::empty();
    let date = book.styles.intern(Style { num_fmt: "m/d/yyyy".into(), ..Style::default() });
    let date_time = book.styles.intern(Style { num_fmt: "m/d/yyyy h:mm".into(), ..Style::default() });
    let time = book.styles.intern(Style { num_fmt: "[h]:mm:ss".into(), ..Style::default() });
    let names: Vec<String> = wb.sheet_names().to_vec();
    for name in &names {
        let mut sheet = Sheet::new(name);
        let range = wb.worksheet_range(name).map_err(|e| format!("Could not read sheet \"{name}\": {e}"))?;
        let (r0, c0) = range.start().unwrap_or((0, 0));
        for (r, c, d) in range.used_cells() {
            let at = CellRef::new(r0 + r as u32, c0 + c as u32);
            if at.row >= MAX_ROWS || at.col >= MAX_COLS {
                continue;
            }
            let (value, style) = match d {
                Data::Int(i) => (Value::Number(*i as f64), StyleId(0)),
                Data::Float(f) => (Value::Number(*f), StyleId(0)),
                Data::String(s) => (Value::Text(s.clone()), StyleId(0)),
                Data::Bool(b) => (Value::Bool(*b), StyleId(0)),
                Data::DateTime(dt) => {
                    let v = dt.as_f64();
                    let st = if dt.is_duration() {
                        time
                    } else if v.fract() == 0.0 {
                        date
                    } else {
                        date_time
                    };
                    (Value::Number(v), st)
                }
                Data::DateTimeIso(s) => match iso_datetime(s) {
                    Some((v, has_time)) => (Value::Number(v), if has_time { date_time } else { date }),
                    None => (Value::Text(s.clone()), StyleId(0)),
                },
                Data::DurationIso(s) => match iso_duration(s) {
                    Some(v) => (Value::Number(v), time),
                    None => (Value::Text(s.clone()), StyleId(0)),
                },
                Data::Error(e) => (Value::Error(CellError::parse(&e.to_string()).unwrap_or(CellError::Value)), StyleId(0)),
                Data::Empty => continue,
            };
            sheet.put(at, Some(Cell { value, formula: None, style, rich: None }));
        }
        if let Ok(formulas) = wb.worksheet_formula(name) {
            let (r0, c0) = formulas.start().unwrap_or((0, 0));
            for (r, c, f) in formulas.used_cells() {
                if f.trim().is_empty() {
                    continue;
                }
                let at = CellRef::new(r0 + r as u32, c0 + c as u32);
                if at.row >= MAX_ROWS || at.col >= MAX_COLS {
                    continue;
                }
                let src = if f.starts_with("of:") || f.starts_with("oooc:") { from_openformula(f) } else { clean_formula(f.trim_start_matches('=')) };
                let mut cell = sheet.get(at).cloned().unwrap_or_default();
                cell.formula = Some(src);
                sheet.put(at, Some(cell));
            }
        }
        book.sheets.push(sheet);
    }
    if book.sheets.is_empty() {
        return Err("This file has no worksheets.".into());
    }
    for (name, refers) in wb.defined_names() {
        if name.starts_with("_xlnm") || name.starts_with("_xl") {
            continue;
        }
        // OpenDocument names are bare cell addresses ("$Sheet1.$A$1:.$B$2"),
        // the inside of a bracketed reference.
        let refers = if refers.starts_with("of:") || refers.starts_with('[') {
            from_openformula(refers)
        } else if refers.starts_with('$') && refers.contains('.') {
            from_openformula(&format!("[{refers}]"))
        } else {
            refers.trim_start_matches('=').to_string()
        };
        book.names.push(DefinedName { name: name.clone(), scope: None, refers_to: refers });
    }
    book.recalc_all();
    book.clear_history();
    Ok(book)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_values() {
        assert_eq!(iso_datetime("2024-03-05"), Some((45356.0, false)));
        let (v, t) = iso_datetime("2024-03-05T12:00:00").unwrap();
        assert!(t && (v - 45356.5).abs() < 1e-9);
        assert!((iso_duration("PT10H30M00S").unwrap() - 0.4375).abs() < 1e-12);
        assert_eq!(iso_duration("P1D"), Some(1.0));
    }
}
