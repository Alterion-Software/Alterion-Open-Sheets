//! Edits to the shape of the workbook: rows, columns, sizes, merges, panes,
//! sheets, and moving cells. Each rewrites the formulas (and defined names)
//! that refer to what moved, the way Excel does.

use std::collections::BTreeMap;

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, Change, SheetMeta, valid_sheet_name};
use crate::formula::rewrite::{Edit, rewrite};
use crate::sheet::{Cell, Sheet, shift_index};

/// A range after rows (or columns) are inserted or deleted, None when it is
/// deleted entirely.
fn shift_range(r: Range, rows: bool, at: u32, count: u32, insert: bool) -> Option<Range> {
    let (lo, hi) = if rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
    let max = if rows { MAX_ROWS } else { MAX_COLS };
    let (nlo, nhi) = if insert {
        let mv = |v: u32| if v >= at { (v as u64 + count as u64).min(max as u64 - 1) as u32 } else { v };
        (mv(lo), mv(hi))
    } else {
        let end = at + count;
        if lo >= at && hi < end {
            return None;
        }
        let nlo = if lo < at { lo } else if lo < end { at } else { lo - count };
        let nhi = if hi < at { hi } else if hi < end { at - 1 } else { hi - count };
        (nlo, nhi)
    };
    Some(if rows {
        Range::new(CellRef::new(nlo, r.start.col), CellRef::new(nhi, r.end.col))
    } else {
        Range::new(CellRef::new(r.start.row, nlo), CellRef::new(r.end.row, nhi))
    })
}

/// Sizes, whole-row styles, merges, panes and the filter after an insertion
/// or deletion.
fn shift_meta(m: &mut SheetMeta, rows: bool, at: u32, count: u32, insert: bool) {
    let max = if rows { MAX_ROWS } else { MAX_COLS };
    let remap = |styles: &BTreeMap<u32, crate::style::StyleId>| {
        styles.iter().filter_map(|(&i, &s)| shift_index(i, at, count, insert, max).map(|j| (j, s))).collect()
    };
    if rows {
        m.rows.shift(at, count, insert);
        m.row_styles = remap(&m.row_styles);
    } else {
        m.cols.shift(at, count, insert);
        m.col_styles = remap(&m.col_styles);
    }
    m.merges = m.merges.iter().filter_map(|r| shift_range(*r, rows, at, count, insert)).filter(|r| r.area() > 1).collect();
    if let Some(f) = m.freeze.as_mut() {
        let v = if rows { &mut f.row } else { &mut f.col };
        if *v > at {
            *v = if insert { (*v + count).min(max - 1) } else { v.saturating_sub(count.min(*v - at)) };
        }
    }
    if let Some(filter) = m.filter.take() {
        m.filter = shift_range(filter.range, rows, at, count, insert).map(|range| {
            let (keep, criteria) = if rows {
                (filter.keep, filter.criteria)
            } else {
                let move_col = |c: u32| shift_index(c, at, count, insert, MAX_COLS);
                (
                    filter.keep.into_iter().filter_map(|(c, k)| move_col(c).map(|n| (n, k))).collect(),
                    filter.criteria.into_iter().filter_map(|(c, k)| move_col(c).map(|n| (n, k))).collect(),
                )
            };
            crate::sheet::AutoFilter { range, keep, criteria, sort: filter.sort }
        });
    }
    // What the work packages keep on the sheet (rules, tables, notes,
    // drawings, pivots, print titles and breaks) moves with it.
    for part in m.parts_mut() {
        part.shift(rows, at, count, insert);
    }
}

impl Book {
    /// Rewrite every formula and defined name for an edit, as recorded changes.
    fn rewrite_all(&mut self, edit: &Edit) {
        let mut per_sheet: BTreeMap<usize, Vec<(CellRef, Option<Cell>)>> = BTreeMap::new();
        for (s, c, src) in self.all_formulas() {
            if let Some(new) = rewrite(&src, &self.sheets[s].name, edit) {
                let mut cell = self.sheets[s].get(c).cloned().unwrap_or_default();
                cell.formula = Some(new);
                per_sheet.entry(s).or_default().push((c, Some(cell)));
            }
        }
        for (s, cells) in per_sheet {
            self.exec_cells(s, cells);
        }
        let mut names = self.names.clone();
        for n in &mut names {
            let home = n.scope.and_then(|i| self.sheets.get(i)).map(|s| s.name.clone()).unwrap_or_default();
            if let Some(new) = rewrite(&n.refers_to, &home, edit) {
                n.refers_to = new;
            }
        }
        self.exec_names(names);
        // The formulas the sheets' parts keep (rule conditions, validation
        // lists, chart series) follow the same edit. Each is recorded only if
        // something in it changed.
        for s in 0..self.sheets.len() {
            let home = self.sheets[s].name.clone();
            self.exec_meta(s, |m| {
                for part in m.parts_mut() {
                    part.rewrite(&home, edit);
                }
            });
        }
    }

    fn shift_axis(&mut self, sheet: usize, rows: bool, at: u32, count: u32, insert: bool) {
        let max = if rows { MAX_ROWS } else { MAX_COLS };
        if count == 0 || at >= max {
            return;
        }
        let count = count.min(max - at);
        let name = self.sheets[sheet].name.clone();
        let edit = if rows {
            Edit::Rows { sheet: &name, at, count, insert }
        } else {
            Edit::Cols { sheet: &name, at, count, insert }
        };
        self.rewrite_all(&edit);
        // Cells deleted, or pushed off the end of the sheet by an insertion,
        // are recorded so undo brings them back.
        let (lo, hi) = if insert { (max - count, max - 1) } else { (at, at + count - 1) };
        let gone = if rows { Range::rows_span(lo, hi) } else { Range::cols_span(lo, hi) };
        let cells: Vec<(CellRef, Option<Cell>)> = self.sheets[sheet].cells_in_columns(gone).map(|(c, _)| (c, None)).collect();
        self.exec_cells(sheet, cells);
        self.exec(Change::Shift { sheet, rows, at, count, insert });
        self.exec_meta(sheet, |m| shift_meta(m, rows, at, count, insert));
        self.commit(true);
    }

    /// Insert empty rows before row `at`, moving everything below down.
    pub fn insert_rows(&mut self, sheet: usize, at: u32, count: u32) {
        self.shift_axis(sheet, true, at, count, true);
    }

    /// Delete rows; references into them become #REF!.
    pub fn delete_rows(&mut self, sheet: usize, at: u32, count: u32) {
        self.shift_axis(sheet, true, at, count, false);
    }

    pub fn insert_cols(&mut self, sheet: usize, at: u32, count: u32) {
        self.shift_axis(sheet, false, at, count, true);
    }

    pub fn delete_cols(&mut self, sheet: usize, at: u32, count: u32) {
        self.shift_axis(sheet, false, at, count, false);
    }

    pub fn set_col_width(&mut self, sheet: usize, first: u32, last: u32, px: f32) {
        self.exec_meta(sheet, |m| m.cols.set_size(first, last, px.max(0.0)));
        self.commit(false);
    }

    pub fn set_row_height(&mut self, sheet: usize, first: u32, last: u32, px: f32) {
        self.exec_meta(sheet, |m| m.rows.set_size(first, last, px.max(0.0)));
        self.commit(false);
    }

    pub fn set_hidden(&mut self, sheet: usize, rows: bool, first: u32, last: u32, hidden: bool) {
        self.exec_meta(sheet, |m| if rows { m.rows.set_hidden(first, last, hidden) } else { m.cols.set_hidden(first, last, hidden) });
        self.commit(false);
    }

    /// Merge a range. As in Excel only the top-left value survives; any
    /// merge it overlaps is replaced.
    pub fn merge(&mut self, sheet: usize, r: Range) {
        if r.area() <= 1 {
            return;
        }
        let cleared: Vec<(CellRef, Option<Cell>)> = self.sheets[sheet]
            .cells_in_columns(r)
            .filter(|(c, _)| *c != r.start)
            .map(|(c, cell)| (c, Some(Cell { style: cell.style, ..Cell::default() })))
            .collect();
        self.exec_cells(sheet, cleared);
        self.exec_meta(sheet, |m| {
            m.merges.retain(|x| !x.intersects(&r));
            m.merges.push(r);
        });
        self.commit(false);
    }

    /// Undo every merge overlapping the range.
    pub fn unmerge(&mut self, sheet: usize, r: Range) {
        self.exec_meta(sheet, |m| m.merges.retain(|x| !x.intersects(&r)));
        self.commit(false);
    }

    pub fn set_freeze(&mut self, sheet: usize, at: Option<CellRef>) {
        let at = at.filter(|c| c.row > 0 || c.col > 0);
        self.exec_meta(sheet, |m| m.freeze = at);
        self.commit(false);
    }

    pub fn set_gridlines(&mut self, sheet: usize, on: bool) {
        self.exec_meta(sheet, |m| m.show_gridlines = on);
        self.commit(false);
    }

    /// Switch between the 1900 and 1904 date systems (Excel's "Use 1904 date
    /// system" option). Serial numbers stay as they are, so dates shift by
    /// four years, as in Excel. This is a workbook option rather than an edit
    /// and is not recorded for undo.
    pub fn set_date1904(&mut self, on: bool) {
        self.date1904 = on;
        self.recalc_all();
    }

    /// Name the font a cell with no font of its own is in. A workbook option
    /// like the date system, so not recorded for undo either. Cells that name
    /// a font keep it.
    pub fn set_default_font(&mut self, name: &str) {
        let name = name.trim();
        if !name.is_empty() {
            self.default_font = name.to_string();
        }
    }

    pub fn set_tab_color(&mut self, sheet: usize, color: Option<crate::style::Rgb>) {
        self.exec_meta(sheet, |m| m.tab_color = color);
        self.commit(false);
    }

    /// Add an empty sheet at `at`, named "SheetN" with the first free N.
    /// Returns where it went.
    pub fn add_sheet(&mut self, at: usize) -> usize {
        let at = at.min(self.sheets.len());
        let taken = self.sheet_names();
        let name = (self.sheets.len() + 1..).map(|n| format!("Sheet{n}")).find(|n| !taken.contains(&n.to_lowercase())).unwrap_or_default();
        self.exec(Change::AddSheet { at, sheet: Some(Box::new(Sheet::new(&name))) });
        let names = self
            .names
            .iter()
            .cloned()
            .map(|mut n| {
                n.scope = n.scope.map(|s| if s >= at { s + 1 } else { s });
                n
            })
            .collect();
        self.exec_names(names);
        self.commit(true);
        at
    }

    /// Rename a sheet, rewriting every formula that names it.
    pub fn rename_sheet(&mut self, i: usize, name: &str) -> Result<(), String> {
        let name = name.trim();
        valid_sheet_name(name)?;
        if self.sheets.iter().enumerate().any(|(k, s)| k != i && s.name.eq_ignore_ascii_case(name)) {
            return Err(format!("There is already a sheet called \"{name}\"."));
        }
        let old = self.sheets[i].name.clone();
        if old == name {
            return Ok(());
        }
        self.rewrite_all(&Edit::RenameSheet { old: &old, new: name });
        let new = name.to_string();
        self.exec_meta(i, |m| m.name = new);
        self.commit(true);
        Ok(())
    }

    /// Delete a sheet; references to it become #REF!. The last sheet cannot
    /// be deleted.
    pub fn delete_sheet(&mut self, i: usize) -> bool {
        if self.sheets.len() <= 1 || i >= self.sheets.len() {
            return false;
        }
        let name = self.sheets[i].name.clone();
        self.rewrite_all(&Edit::DeleteSheet { name: &name });
        let names = self
            .names
            .iter()
            .filter(|n| n.scope != Some(i))
            .cloned()
            .map(|mut n| {
                n.scope = n.scope.map(|s| if s > i { s - 1 } else { s });
                n
            })
            .collect();
        self.exec_names(names);
        self.exec(Change::RemoveSheet { at: i, sheet: None });
        self.commit(true);
        true
    }

    /// Move a sheet to a new position in the tab order.
    pub fn move_sheet(&mut self, from: usize, to: usize) {
        let n = self.sheets.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let mut order: Vec<usize> = (0..n).collect();
        let s = order.remove(from);
        order.insert(to, s);
        let names = self
            .names
            .iter()
            .cloned()
            .map(|mut nm| {
                nm.scope = nm.scope.and_then(|old| order.iter().position(|&o| o == old));
                nm
            })
            .collect();
        self.exec(Change::MoveSheet { from, to });
        self.exec_names(names);
        self.commit(true);
    }

    /// Move cells (cut and paste). References to the moved cells follow them,
    /// references to the cells they land on become #REF!.
    pub fn cut_paste(&mut self, sheet: usize, from: Range, to: CellRef) {
        let (dr, dc) = (to.row as i64 - from.start.row as i64, to.col as i64 - from.start.col as i64);
        let Some(dest) = from.end.offset(dr, dc).map(|end| Range::new(to, end)) else {
            return;
        };
        if (dr, dc) == (0, 0) {
            return;
        }
        let name = self.sheets[sheet].name.clone();
        self.rewrite_all(&Edit::Move { sheet: &name, from, dr, dc });
        let moving: Vec<(CellRef, Cell)> = self.sheets[sheet].cells_in_columns(from).map(|(c, cell)| (c, cell.clone())).collect();
        self.exec_cells(sheet, moving.iter().map(|(c, _)| (*c, None)).collect());
        let mut writes: Vec<(CellRef, Option<Cell>)> = self.sheets[sheet].cells_in_columns(dest).map(|(c, _)| (c, None)).collect();
        writes.extend(moving.into_iter().filter_map(|(c, cell)| c.offset(dr, dc).map(|n| (n, Some(cell)))));
        self.exec_cells(sheet, writes);
        self.exec_meta(sheet, |m| {
            for r in m.merges.iter_mut() {
                if from.contains_range(r)
                    && let (Some(s), Some(e)) = (r.start.offset(dr, dc), r.end.offset(dr, dc))
                {
                    *r = Range::new(s, e);
                }
            }
        });
        // Notes, comments and links travel with their cells.
        self.move_attached(sheet, from, dr, dc);
        self.commit(true);
    }

    /// The last row (or column) holding anything in the columns (or rows)
    /// `r` spans.
    fn last_used(&self, sheet: usize, r: Range, down: bool) -> Option<u32> {
        let span = if down { Range::new(CellRef::new(0, r.start.col), CellRef::new(MAX_ROWS - 1, r.end.col)) } else {
            Range::new(CellRef::new(r.start.row, 0), CellRef::new(r.end.row, MAX_COLS - 1))
        };
        self.sheets[sheet].cells_in_columns(span).map(|(c, _)| if down { c.row } else { c.col }).max()
    }

    /// Insert empty cells at `r`, moving the cells below it down (`down`) or
    /// those to its right across, as one undo step. References follow the
    /// cells that move.
    pub fn insert_cells(&mut self, sheet: usize, r: Range, down: bool) {
        self.transaction(|b| {
            let Some(last) = b.last_used(sheet, r, down) else { return };
            let (first, size, max) =
                if down { (r.start.row, r.end.row - r.start.row + 1, MAX_ROWS) } else { (r.start.col, r.end.col - r.start.col + 1, MAX_COLS) };
            if last < first {
                return;
            }
            // What would be pushed past the sheet's edge is dropped.
            let last = last.min(max - 1 - size);
            if last < first {
                return;
            }
            let block = if down {
                Range::new(CellRef::new(first, r.start.col), CellRef::new(last, r.end.col))
            } else {
                Range::new(CellRef::new(r.start.row, first), CellRef::new(r.end.row, last))
            };
            let to = if down { CellRef::new(first + size, r.start.col) } else { CellRef::new(r.start.row, first + size) };
            b.cut_paste(sheet, block, to);
        });
    }

    /// Delete the cells of `r`, moving the cells below it up (`up`) or those
    /// to its right across, as one undo step. References to the deleted cells
    /// become #REF!.
    pub fn delete_cells(&mut self, sheet: usize, r: Range, up: bool) {
        self.transaction(|b| {
            b.clear(sheet, &[r], crate::book::Clear::All);
            let after = if up { r.end.row + 1 } else { r.end.col + 1 };
            let Some(last) = b.last_used(sheet, r, up).filter(|&l| l >= after) else { return };
            let block = if up {
                Range::new(CellRef::new(after, r.start.col), CellRef::new(last, r.end.col))
            } else {
                Range::new(CellRef::new(r.start.row, after), CellRef::new(r.end.row, last))
            };
            b.cut_paste(sheet, block, r.start);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_shift_like_references() {
        let r = Range::parse("B5:C10").unwrap();
        assert_eq!(shift_range(r, true, 4, 2, true).unwrap().a1(), "B7:C12");
        assert_eq!(shift_range(r, true, 6, 2, false).unwrap().a1(), "B5:C8");
        assert!(shift_range(r, true, 0, 20, false).is_none());
        assert_eq!(shift_range(r, false, 0, 1, true).unwrap().a1(), "C5:D10");
    }

    fn put(b: &mut Book, a1: &str, text: &str) {
        b.set_input(0, CellRef::parse(a1).unwrap(), text).unwrap();
    }

    fn shown(b: &Book, a1: &str) -> crate::value::Value {
        b.sheet(0).get(CellRef::parse(a1).unwrap()).map(|c| c.value.clone()).unwrap_or_default()
    }

    #[test]
    fn inserted_cells_push_down_and_references_follow() {
        let mut b = Book::new();
        put(&mut b, "B2", "1");
        put(&mut b, "B3", "2");
        put(&mut b, "C2", "9");
        put(&mut b, "D1", "=B3");
        b.insert_cells(0, Range::parse("B2:B3").unwrap(), true);
        assert_eq!(shown(&b, "B4"), crate::value::Value::Number(1.0));
        assert_eq!(shown(&b, "B2"), crate::value::Value::Empty);
        assert_eq!(shown(&b, "C2"), crate::value::Value::Number(9.0), "other columns stay");
        assert_eq!(b.sheet(0).get(CellRef::parse("D1").unwrap()).unwrap().formula.as_deref(), Some("B5"));
        b.undo();
        assert_eq!(shown(&b, "B2"), crate::value::Value::Number(1.0));
    }

    #[test]
    fn deleted_cells_pull_from_the_right() {
        let mut b = Book::new();
        put(&mut b, "A1", "a");
        put(&mut b, "B1", "b");
        put(&mut b, "C1", "c");
        put(&mut b, "A2", "keep");
        b.delete_cells(0, Range::parse("A1").unwrap(), false);
        assert_eq!(shown(&b, "A1"), crate::value::Value::Text("b".into()));
        assert_eq!(shown(&b, "B1"), crate::value::Value::Text("c".into()));
        assert_eq!(shown(&b, "C1"), crate::value::Value::Empty);
        assert_eq!(shown(&b, "A2"), crate::value::Value::Text("keep".into()));
    }
}
