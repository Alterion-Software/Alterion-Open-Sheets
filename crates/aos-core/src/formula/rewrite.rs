//! Rewriting the references in formula text when the sheet changes shape:
//! copying a formula, inserting or deleting rows and columns, renaming or
//! deleting a sheet, and moving cells.
//!
//! Only reference tokens are replaced. Everything else in the source is
//! copied byte for byte, so spacing and the case of function names survive.

use super::lexer::{Area, AreaKind, Pt, Tok, sheet_prefix, tokenize};
use crate::addr::{MAX_COLS, MAX_ROWS, Range};

/// One change to the workbook's geometry.
#[derive(Clone, Debug)]
pub(crate) enum Edit<'a> {
    /// A copy or fill by an offset: relative parts move, `$` parts stay.
    Shift { dr: i64, dc: i64 },
    /// Rows inserted (or deleted) on the named sheet.
    Rows { sheet: &'a str, at: u32, count: u32, insert: bool },
    /// Columns inserted (or deleted) on the named sheet.
    Cols { sheet: &'a str, at: u32, count: u32, insert: bool },
    RenameSheet { old: &'a str, new: &'a str },
    DeleteSheet { name: &'a str },
    /// Cells of `from` on the named sheet moved by an offset; references to
    /// them follow, references to the cells they land on break.
    Move { sheet: &'a str, from: Range, dr: i64, dc: i64 },
}

enum Outcome {
    Same,
    Area(Area),
    Invalid,
}

/// Apply an edit to formula source as seen from the sheet `home`. Returns
/// None when nothing changed.
pub(crate) fn rewrite(src: &str, home: &str, edit: &Edit) -> Option<String> {
    let tokens = tokenize(src).ok()?;
    let mut out = String::with_capacity(src.len() + 8);
    let mut last = 0;
    let mut changed = false;
    for t in &tokens {
        let Tok::Ref(sheet, area) = &t.tok else { continue };
        let target = sheet.as_deref().unwrap_or(home);
        let (outcome, new_sheet) = apply(edit, target, sheet.is_some(), area);
        let text = match outcome {
            Outcome::Same if new_sheet.is_none() => continue,
            Outcome::Same => format!("{}{}", sheet_prefix(new_sheet.as_deref().unwrap_or(target)), area.text()),
            Outcome::Area(a) => {
                let prefix = match (&new_sheet, sheet) {
                    (Some(n), _) => sheet_prefix(n),
                    (None, Some(s)) => sheet_prefix(s),
                    (None, None) => String::new(),
                };
                format!("{prefix}{}", a.text())
            }
            Outcome::Invalid => "#REF!".to_string(),
        };
        out.push_str(&src[last..t.span.start]);
        out.push_str(&text);
        last = t.span.end;
        changed = true;
    }
    if !changed {
        return None;
    }
    out.push_str(&src[last..]);
    Some(out)
}

/// The outcome for one reference, and a new sheet name to write when the
/// reference names a sheet that was renamed.
fn apply(edit: &Edit, target: &str, qualified: bool, area: &Area) -> (Outcome, Option<String>) {
    let on = |name: &str| target.eq_ignore_ascii_case(name);
    match *edit {
        Edit::Shift { dr, dc } => (shift(area, dr, dc), None),
        Edit::Rows { sheet, at, count, insert } if on(sheet) => (axis(area, at, count, insert, true), None),
        Edit::Cols { sheet, at, count, insert } if on(sheet) => (axis(area, at, count, insert, false), None),
        Edit::RenameSheet { old, new } if qualified && on(old) => (Outcome::Same, Some(new.to_string())),
        Edit::DeleteSheet { name } if on(name) => (Outcome::Invalid, None),
        Edit::Move { sheet, from, dr, dc } if on(sheet) => (moved(area, from, dr, dc), None),
        _ => (Outcome::Same, None),
    }
}

fn shift_pt(p: Pt, dr: i64, dc: i64, kind: AreaKind) -> Option<Pt> {
    let mut q = p;
    if !p.row_abs && kind != AreaKind::Cols {
        let r = p.row as i64 + dr;
        if !(0..MAX_ROWS as i64).contains(&r) {
            return None;
        }
        q.row = r as u32;
    }
    if !p.col_abs && kind != AreaKind::Rows {
        let c = p.col as i64 + dc;
        if !(0..MAX_COLS as i64).contains(&c) {
            return None;
        }
        q.col = c as u32;
    }
    Some(q)
}

/// A copy by an offset, as `adjust_for_copy` does for whole formulas.
fn shift(area: &Area, dr: i64, dc: i64) -> Outcome {
    if dr == 0 && dc == 0 {
        return Outcome::Same;
    }
    match (shift_pt(area.a, dr, dc, area.kind), shift_pt(area.b, dr, dc, area.kind)) {
        (Some(a), Some(b)) => {
            let n = Area { kind: area.kind, a, b }.normalised();
            if n == *area { Outcome::Same } else { Outcome::Area(n) }
        }
        _ => Outcome::Invalid,
    }
}

/// Rows (or columns) inserted or deleted: positions after the change move,
/// ranges spanning it grow or shrink, references wholly inside a deleted
/// block break.
fn axis(area: &Area, at: u32, count: u32, insert: bool, rows: bool) -> Outcome {
    // Whole columns do not care about rows, and whole rows about columns.
    if (rows && area.kind == AreaKind::Cols) || (!rows && area.kind == AreaKind::Rows) {
        return Outcome::Same;
    }
    let get = |p: &Pt| if rows { p.row } else { p.col };
    let set = |p: &mut Pt, v: u32| if rows { p.row = v } else { p.col = v };
    let max = if rows { MAX_ROWS } else { MAX_COLS };
    let (lo, hi) = (get(&area.a), get(&area.b));
    let (nlo, nhi) = if insert {
        let mv = |v: u32| if v >= at { (v as u64 + count as u64).min(max as u64 - 1) as u32 } else { v };
        if lo >= at && lo as u64 + count as u64 >= max as u64 {
            return Outcome::Invalid;
        }
        (mv(lo), mv(hi))
    } else {
        let end = at + count;
        if lo >= at && hi < end {
            return Outcome::Invalid;
        }
        let nlo = if lo < at {
            lo
        } else if lo < end {
            at
        } else {
            lo - count
        };
        let nhi = if hi < at {
            hi
        } else if hi < end {
            at - 1
        } else {
            hi - count
        };
        (nlo, nhi)
    };
    if (nlo, nhi) == (lo, hi) {
        return Outcome::Same;
    }
    let mut n = *area;
    set(&mut n.a, nlo);
    set(&mut n.b, nhi);
    Outcome::Area(n)
}

fn moved(area: &Area, from: Range, dr: i64, dc: i64) -> Outcome {
    let r = area.range();
    if from.contains_range(&r) {
        return shift_any(area, dr, dc);
    }
    // A reference to a single cell the move lands on is broken, as in Excel.
    if area.kind == AreaKind::Cell
        && let (Some(s), Some(e)) = (from.start.offset(dr, dc), from.end.offset(dr, dc))
        && Range::new(s, e).contains(r.start)
    {
        return Outcome::Invalid;
    }
    Outcome::Same
}

/// Move every part, absolute or not.
fn shift_any(area: &Area, dr: i64, dc: i64) -> Outcome {
    let mv = |p: Pt| -> Option<Pt> {
        let mut q = p;
        if area.kind != AreaKind::Cols {
            let r = p.row as i64 + dr;
            if !(0..MAX_ROWS as i64).contains(&r) {
                return None;
            }
            q.row = r as u32;
        }
        if area.kind != AreaKind::Rows {
            let c = p.col as i64 + dc;
            if !(0..MAX_COLS as i64).contains(&c) {
                return None;
            }
            q.col = c as u32;
        }
        Some(q)
    };
    match (mv(area.a), mv(area.b)) {
        (Some(a), Some(b)) => Outcome::Area(Area { kind: area.kind, a, b }),
        _ => Outcome::Invalid,
    }
}

/// Formula source in Excel's canonical case: function names, references and
/// TRUE/FALSE upper-cased, the way Excel shows `=sum(a1)` once entered.
pub(crate) fn normalize(src: &str) -> String {
    let Ok(tokens) = tokenize(src) else {
        return src.to_string();
    };
    let mut out = String::with_capacity(src.len());
    let mut last = 0;
    for t in &tokens {
        let text = match &t.tok {
            Tok::Func(name) => name.to_ascii_uppercase(),
            Tok::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
            Tok::Ref(sheet, area) => format!("{}{}", sheet.as_deref().map(sheet_prefix).unwrap_or_default(), area.text()),
            _ => continue,
        };
        out.push_str(&src[last..t.span.start]);
        out.push_str(&text);
        last = t.span.end;
    }
    out.push_str(&src[last..]);
    out
}

/// Formula source re-pointed for a copy from one cell to another `dr` rows
/// and `dc` columns away.
pub(crate) fn adjust_for_copy(src: &str, dr: i64, dc: i64) -> String {
    rewrite(src, "", &Edit::Shift { dr, dc }).unwrap_or_else(|| src.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rw(src: &str, edit: Edit) -> String {
        rewrite(src, "Sheet1", &edit).unwrap_or_else(|| src.to_string())
    }

    #[test]
    fn normalising_case() {
        assert_eq!(normalize("sum(a1:b$2, 'my sheet'!c3) + true"), "SUM(A1:B$2, 'my sheet'!C3) + TRUE");
        assert_eq!(normalize("\"abc\"&x"), "\"abc\"&x");
    }

    #[test]
    fn copying_moves_relative_parts_only() {
        assert_eq!(adjust_for_copy("A1+$B$1+C$1+$D1", 2, 1), "B3+$B$1+D$1+$D3");
        assert_eq!(adjust_for_copy("SUM(A1:A3)", 1, 0), "SUM(A2:A4)");
        assert_eq!(adjust_for_copy("SUM(A:A)", 5, 1), "SUM(B:B)");
        assert_eq!(adjust_for_copy("A1", -1, 0), "#REF!");
        assert_eq!(adjust_for_copy("  a1 * 2 ", 1, 0), "  A2 * 2 ");
        assert_eq!(adjust_for_copy("\"A1\"&A1", 1, 0), "\"A1\"&A2");
    }

    #[test]
    fn rows_inserted_and_deleted() {
        let ins = |at, count| Edit::Rows { sheet: "Sheet1", at, count, insert: true };
        let del = |at, count| Edit::Rows { sheet: "Sheet1", at, count, insert: false };
        assert_eq!(rw("A5+A2", ins(2, 3)), "A5+A2".replace("A5", "A8"));
        assert_eq!(rw("SUM(A5:A10)", ins(4, 1)), "SUM(A6:A11)");
        assert_eq!(rw("SUM(A5:A10)", ins(9, 1)), "SUM(A5:A11)");
        assert_eq!(rw("SUM(A5:A10)", ins(10, 1)), "SUM(A5:A10)");
        assert_eq!(rw("$A$5", ins(0, 1)), "$A$6");
        assert_eq!(rw("A5", del(4, 1)), "#REF!");
        assert_eq!(rw("A6", del(4, 1)), "A5");
        assert_eq!(rw("SUM(A5:A10)", del(4, 2)), "SUM(A5:A8)");
        assert_eq!(rw("SUM(A5:A10)", del(6, 10)), "SUM(A5:A6)");
        assert_eq!(rw("SUM(A5:A10)", del(0, 20)), "SUM(#REF!)");
        assert_eq!(rw("SUM(A:A)", del(0, 20)), "SUM(A:A)");
        assert_eq!(rw("Other!A5", ins(0, 1)), "Other!A5");
        assert_eq!(rw("Sheet1!A5", ins(0, 1)), "Sheet1!A6");
        assert_eq!(rw("SUM(3:5)", del(0, 1)), "SUM(2:4)");
    }

    #[test]
    fn columns_sheets_and_moves() {
        assert_eq!(rw("B1+A1", Edit::Cols { sheet: "Sheet1", at: 1, count: 2, insert: true }), "D1+A1");
        assert_eq!(rw("SUM(A1:C1)", Edit::Cols { sheet: "Sheet1", at: 1, count: 1, insert: false }), "SUM(A1:B1)");
        assert_eq!(rw("Data!A1+A1", Edit::RenameSheet { old: "data", new: "My Data" }), "'My Data'!A1+A1");
        assert_eq!(rw("Data!A1+A1", Edit::DeleteSheet { name: "Data" }), "#REF!+A1");
        let mv = Edit::Move { sheet: "Sheet1", from: Range::parse("A1:A2").unwrap(), dr: 0, dc: 2 };
        assert_eq!(rw("A1+$A$2+B1+C1+SUM(A1:A2)", mv), "C1+$C$2+B1+#REF!+SUM(C1:C2)");
    }
}
