//! Data > Outline: grouping rows and columns into levels that can be hidden
//! and shown together, and Subtotal, which inserts a total row under each
//! run of equal values and groups the runs.
//!
//! Levels are kept where a file's outline is (`SheetKept::row_levels` and
//! `col_levels`), so they are read from and written to .xlsx, move with
//! inserted rows and columns, and are under undo with the rest of the sheet.

use std::collections::BTreeMap;

use crate::addr::{CellRef, Range, col_name};
use crate::book::Book;

/// The most levels Excel allows.
pub const MAX_LEVEL: u8 = 7;

/// SUBTOTAL's function numbers, by the name Subtotal offers.
pub const SUBTOTAL_FUNCTIONS: [(&str, u8); 6] =
    [("Sum", 9), ("Count", 3), ("Average", 1), ("Max", 4), ("Min", 5), ("Product", 6)];

fn levels_map(v: &[(u32, u8)]) -> BTreeMap<u32, u8> {
    v.iter().copied().filter(|&(_, l)| l > 0).collect()
}

fn levels_vec(m: BTreeMap<u32, u8>) -> Vec<(u32, u8)> {
    m.into_iter().filter(|&(_, l)| l > 0).collect()
}

impl Book {
    /// The outline level of a row (or column); 0 when it is not grouped.
    pub fn outline_level(&self, sheet: usize, rows: bool, i: u32) -> u8 {
        let k = &self.sheet(sheet).kept;
        let v = if rows { &k.row_levels } else { &k.col_levels };
        v.iter().find(|&&(j, _)| j == i).map_or(0, |&(_, l)| l)
    }

    /// The deepest level on a sheet, rows or columns.
    pub fn outline_depth(&self, sheet: usize, rows: bool) -> u8 {
        let k = &self.sheet(sheet).kept;
        let v = if rows { &k.row_levels } else { &k.col_levels };
        v.iter().map(|&(_, l)| l).max().unwrap_or(0)
    }

    fn change_levels(&mut self, sheet: usize, rows: bool, first: u32, last: u32, by: i8) {
        self.edit_meta(sheet, |m| {
            let v = if rows { &mut m.kept.row_levels } else { &mut m.kept.col_levels };
            let mut map = levels_map(v);
            for i in first..=last {
                let l = map.get(&i).copied().unwrap_or(0) as i8;
                map.insert(i, (l + by).clamp(0, MAX_LEVEL as i8) as u8);
            }
            *v = levels_vec(map);
        });
    }

    /// Group rows (or columns) `first..=last` one level deeper.
    pub fn group(&mut self, sheet: usize, rows: bool, first: u32, last: u32) {
        self.change_levels(sheet, rows, first, last, 1);
    }

    /// Take rows (or columns) `first..=last` one level out, showing any of
    /// them that leave the outline.
    pub fn ungroup(&mut self, sheet: usize, rows: bool, first: u32, last: u32) {
        self.transaction(|b| {
            b.change_levels(sheet, rows, first, last, -1);
            let freed: Vec<u32> = (first..=last).filter(|&i| b.outline_level(sheet, rows, i) == 0).collect();
            for i in freed {
                b.set_hidden(sheet, rows, i, i, false);
            }
        });
    }

    /// Remove the whole outline, showing everything it hid.
    pub fn clear_outline(&mut self, sheet: usize) {
        self.transaction(|b| {
            for rows in [true, false] {
                let k = &b.sheet(sheet).kept;
                let grouped: Vec<u32> = if rows { &k.row_levels } else { &k.col_levels }.iter().map(|&(i, _)| i).collect();
                for i in grouped {
                    b.set_hidden(sheet, rows, i, i, false);
                }
            }
            b.edit_meta(sheet, |m| {
                m.kept.row_levels.clear();
                m.kept.col_levels.clear();
            });
        });
    }

    /// The group `i` belongs to at its own level: the run of rows (or
    /// columns) around it at that level or deeper.
    pub fn outline_group(&self, sheet: usize, rows: bool, i: u32) -> Option<(u32, u32)> {
        let level = self.outline_level(sheet, rows, i);
        if level == 0 {
            return None;
        }
        let (mut a, mut b) = (i, i);
        while a > 0 && self.outline_level(sheet, rows, a - 1) >= level {
            a -= 1;
        }
        while self.outline_level(sheet, rows, b + 1) >= level {
            b += 1;
        }
        Some((a, b))
    }

    /// Hide Detail (`hide`) or Show Detail: the group around `i`.
    pub fn show_detail(&mut self, sheet: usize, rows: bool, i: u32, show: bool) -> bool {
        let Some((a, b)) = self.outline_group(sheet, rows, i) else { return false };
        self.set_hidden(sheet, rows, a, b, !show);
        true
    }

    /// Show only levels up to `level` (the 1, 2, 3 buttons): rows deeper
    /// are hidden, the rest shown.
    pub fn show_levels(&mut self, sheet: usize, rows: bool, level: u8) {
        let k = &self.sheet(sheet).kept;
        let all: Vec<(u32, u8)> = if rows { k.row_levels.clone() } else { k.col_levels.clone() };
        self.transaction(|b| {
            for (i, l) in all {
                b.set_hidden(sheet, rows, i, i, l >= level);
            }
        });
    }

    /// Data > Subtotal: under each run of equal values in column `by` of
    /// `range` (its first row headings), insert a row totalling `columns`
    /// with SUBTOTAL function `func`, then a grand total row, and group each
    /// run. Rows are inserted across the sheet, as Excel does. Returns how
    /// many groups were made.
    pub fn subtotal(&mut self, sheet: usize, range: Range, by: u32, func: u8, columns: &[u32]) -> Result<usize, String> {
        if range.rows() < 2 {
            return Err("Select a list with a row of headings and some data.".into());
        }
        let by_col = range.start.col + by;
        if by_col > range.end.col || columns.iter().any(|&c| range.start.col + c > range.end.col) || columns.is_empty() {
            return Err("Choose a column to group by and at least one to total.".into());
        }
        // The runs, top to bottom, as (first row, last row, label).
        let first_data = range.start.row + 1;
        let mut runs: Vec<(u32, u32, String)> = Vec::new();
        for row in first_data..=range.end.row {
            let label = self.view(sheet, CellRef::new(row, by_col)).text.to_string();
            match runs.last_mut() {
                Some((_, end, l)) if *l == label => *end = row,
                _ => runs.push((row, row, label)),
            }
        }
        // Excel labels the rows "Total" whatever the function.
        let fname = "Total";
        let total_cell = |a: u32, z: u32, col: u32| format!("=SUBTOTAL({func},{c}{}:{c}{})", a + 1, z + 1, c = col_name(col));
        self.transaction(|b| {
            // Bottom up, so the rows above keep their numbers.
            let mut added = 0u32;
            for (a, z, label) in runs.iter().rev() {
                let at = z + 1;
                b.insert_rows(sheet, at, 1);
                let _ = b.set_input(sheet, CellRef::new(at, by_col), &format!("{label} {fname}"));
                for &c in columns {
                    let col = range.start.col + c;
                    if col == by_col {
                        continue;
                    }
                    let _ = b.set_input(sheet, CellRef::new(at, col), &total_cell(*a, *z, col));
                }
                b.apply_style(sheet, &[Range::new(CellRef::new(at, range.start.col), CellRef::new(at, range.end.col))], &|s| s.bold = true);
                added += 1;
            }
            // The grand total under everything: SUBTOTAL leaves out the
            // subtotals inside its range.
            let last = range.end.row + added;
            let grand = last + 1;
            b.insert_rows(sheet, grand, 1);
            let _ = b.set_input(sheet, CellRef::new(grand, by_col), &format!("Grand {fname}"));
            for &c in columns {
                let col = range.start.col + c;
                if col != by_col {
                    let _ = b.set_input(sheet, CellRef::new(grand, col), &total_cell(first_data, last, col));
                }
            }
            b.apply_style(sheet, &[Range::new(CellRef::new(grand, range.start.col), CellRef::new(grand, range.end.col))], &|s| s.bold = true);
            // Level 1 holds the whole list, level 2 each run's details.
            b.group(sheet, true, first_data, last);
            let mut row = first_data;
            for (a, z, _) in &runs {
                let n = z - a + 1;
                b.group(sheet, true, row, row + n - 1);
                row += n + 1;
            }
        });
        Ok(runs.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Value;

    fn book() -> Book {
        let mut b = Book::new();
        let rows = [["Region", "Units"], ["East", "1"], ["East", "2"], ["West", "5"]];
        let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
        b.set_inputs(0, CellRef::new(0, 0), &rows).unwrap();
        b
    }

    fn shown(b: &Book, a1: &str) -> Value {
        b.value(0, CellRef::parse(a1).unwrap()).clone()
    }

    #[test]
    fn groups_nest_hide_and_undo() {
        let mut b = book();
        b.group(0, true, 1, 3);
        b.group(0, true, 1, 2);
        assert_eq!(b.outline_level(0, true, 1), 2);
        assert_eq!(b.outline_level(0, true, 3), 1);
        assert_eq!(b.outline_depth(0, true), 2);
        assert_eq!(b.outline_group(0, true, 2), Some((1, 2)));
        assert!(b.show_detail(0, true, 1, false));
        assert!(b.sheet(0).rows.is_hidden(2) && !b.sheet(0).rows.is_hidden(3));
        b.ungroup(0, true, 1, 3);
        assert_eq!(b.outline_level(0, true, 3), 0);
        assert!(!b.sheet(0).rows.is_hidden(3));
        b.undo();
        assert_eq!(b.outline_level(0, true, 3), 1);
        b.insert_rows(0, 0, 1);
        assert_eq!(b.outline_level(0, true, 4), 1, "levels move with inserted rows");
    }

    #[test]
    fn subtotal_inserts_totals_and_groups() {
        let mut b = book();
        let n = b.subtotal(0, Range::parse("A1:B4").unwrap(), 0, 9, &[1]).unwrap();
        assert_eq!(n, 2);
        assert_eq!(shown(&b, "A4"), Value::Text("East Total".into()));
        assert_eq!(shown(&b, "B4"), Value::Number(3.0));
        assert_eq!(shown(&b, "A6"), Value::Text("West Total".into()));
        assert_eq!(shown(&b, "B6"), Value::Number(5.0));
        assert_eq!(shown(&b, "A7"), Value::Text("Grand Total".into()));
        assert_eq!(shown(&b, "B7"), Value::Number(8.0), "subtotals inside are left out");
        assert_eq!(b.outline_level(0, true, 1), 2);
        assert_eq!(b.outline_level(0, true, 3), 1, "the total row is at level 1");
        b.show_levels(0, true, 2);
        assert!(b.sheet(0).rows.is_hidden(1) && !b.sheet(0).rows.is_hidden(3));
        b.undo();
        b.undo();
        assert_eq!(shown(&b, "A4"), Value::Text("West".into()), "one undo step");
    }
}
