//! A worksheet: sparse cells, row and column geometry, merges and the rest of
//! what belongs to one tab.
//!
//! Cells are stored column by column, each column a `BTreeMap` from row to
//! cell. Formulas overwhelmingly read tall slices of a column (`SUM(A1:A100000)`,
//! lookups down a key column), and a column map walks exactly the cells such a
//! slice holds, in order, without touching the rest of the row. Inserting or
//! deleting rows is a `split_off` per column. A sheet of a million rows by a
//! hundred columns with one value in a hundred cells is a million map entries
//! and nothing more.

use std::collections::{BTreeMap, BTreeSet};

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::formula::rewrite::Edit;
use crate::style::{Rgb, StyleId};
use crate::value::Value;

/// One cell: what it shows, the formula behind it if any, and its look.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Cell {
    pub value: Value,
    /// Formula source without the leading '='.
    pub formula: Option<String>,
    pub style: StyleId,
    /// Runs of differently formatted text inside a text value (WP11). Boxed,
    /// so a cell without any costs one pointer.
    pub rich: Option<Box<crate::rich::RichText>>,
}

impl Cell {
    /// Neither a value nor a formula; it may still carry a style.
    pub fn is_blank(&self) -> bool {
        self.formula.is_none() && self.value.is_empty()
    }
}

/// Sizes along one axis (row heights or column widths) in pixels at 100%
/// zoom: a default, sparse overrides, and hidden entries.
///
/// The prefix sums of every non-default entry are kept alongside, so the
/// position of row 900,000 is a binary search rather than a walk, which is
/// what scrolling a million-row sheet needs.
#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    default: f32,
    len: u32,
    sizes: BTreeMap<u32, f32>,
    hidden: BTreeSet<u32>,
    /// Indices whose effective size differs from the default, ascending.
    idx: Vec<u32>,
    /// cum[k] is the summed difference from the default of idx[..k].
    cum: Vec<f64>,
}

impl Axis {
    pub fn new(default: f32, len: u32) -> Self {
        Axis { default, len, sizes: BTreeMap::new(), hidden: BTreeSet::new(), idx: Vec::new(), cum: vec![0.0] }
    }

    /// The size of entry `i`, 0.0 when hidden.
    pub fn size(&self, i: u32) -> f32 {
        if self.hidden.contains(&i) {
            return 0.0;
        }
        self.sizes.get(&i).copied().unwrap_or(self.default)
    }

    /// Sum of the sizes before `i`.
    pub fn offset(&self, i: u32) -> f64 {
        let k = self.idx.partition_point(|&j| j < i);
        i as f64 * self.default as f64 + self.cum[k]
    }

    /// The entry whose span contains `offset`; hidden entries have no span and
    /// are never returned unless everything after is hidden too.
    pub fn index_at(&self, offset: f64) -> u32 {
        if offset <= 0.0 {
            return self.first_visible_from(0);
        }
        let (mut lo, mut hi) = (0u32, self.len - 1);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.offset(mid + 1) > offset {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    }

    fn first_visible_from(&self, mut i: u32) -> u32 {
        while i + 1 < self.len && self.size(i) == 0.0 {
            i += 1;
        }
        i
    }

    pub fn is_hidden(&self, i: u32) -> bool {
        self.hidden.contains(&i)
    }

    pub fn default_size(&self) -> f32 {
        self.default
    }

    pub fn len(&self) -> u32 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The explicitly set size of `i`, if any (hidden or not).
    pub fn custom_size(&self, i: u32) -> Option<f32> {
        self.sizes.get(&i).copied()
    }

    /// Every explicitly sized entry, ascending.
    pub fn custom_sizes(&self) -> impl Iterator<Item = (u32, f32)> + '_ {
        self.sizes.iter().map(|(&i, &s)| (i, s))
    }

    /// Every hidden entry, ascending.
    pub fn hidden(&self) -> impl Iterator<Item = u32> + '_ {
        self.hidden.iter().copied()
    }

    pub fn set_default_size(&mut self, px: f32) {
        self.default = px;
        self.rebuild();
    }

    /// Size entries `first..=last`. Sizing the whole axis changes the default
    /// instead of writing a million overrides.
    pub fn set_size(&mut self, first: u32, last: u32, px: f32) {
        let (first, last) = (first.min(last), last.max(first).min(self.len - 1));
        if first == 0 && last == self.len - 1 {
            self.sizes.clear();
            self.default = px;
        } else {
            for i in first..=last {
                if px == self.default {
                    self.sizes.remove(&i);
                } else {
                    self.sizes.insert(i, px);
                }
            }
        }
        self.rebuild();
    }

    pub fn set_hidden(&mut self, first: u32, last: u32, hidden: bool) {
        let (first, last) = (first.min(last), last.max(first).min(self.len - 1));
        if hidden {
            self.hidden.extend(first..=last);
        } else {
            let gone: Vec<u32> = self.hidden.range(first..=last).copied().collect();
            for i in gone {
                self.hidden.remove(&i);
            }
        }
        self.rebuild();
    }

    /// Set many sizes and hidden entries at once, rebuilding the prefix sums
    /// once rather than per entry. File readers use this.
    pub(crate) fn bulk(&mut self, sizes: &[(u32, f32)], hidden: &[u32]) {
        for &(i, px) in sizes {
            if i < self.len && px != self.default {
                self.sizes.insert(i, px);
            }
        }
        self.hidden.extend(hidden.iter().copied().filter(|&i| i < self.len));
        self.rebuild();
    }

    /// Make room for `count` new default entries at `at`, or remove `count`
    /// entries from `at`, moving the overrides after them.
    pub(crate) fn shift(&mut self, at: u32, count: u32, insert: bool) {
        let len = self.len;
        self.sizes = self.sizes.iter().filter_map(|(&i, &s)| shift_index(i, at, count, insert, len).map(|j| (j, s))).collect();
        self.hidden = self.hidden.iter().filter_map(|&i| shift_index(i, at, count, insert, self.len)).collect();
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let keys: BTreeSet<u32> = self.sizes.keys().chain(self.hidden.iter()).copied().collect();
        self.idx.clear();
        self.cum.clear();
        self.cum.push(0.0);
        let mut total = 0.0;
        for i in keys {
            let delta = self.size(i) as f64 - self.default as f64;
            if delta != 0.0 {
                self.idx.push(i);
                total += delta;
                self.cum.push(total);
            }
        }
    }
}

/// Where index `i` goes when `count` entries are inserted (or deleted) at
/// `at`; None when it is deleted or pushed off the end.
pub(crate) fn shift_index(i: u32, at: u32, count: u32, insert: bool, len: u32) -> Option<u32> {
    if i < at {
        return Some(i);
    }
    if insert {
        let j = i as u64 + count as u64;
        (j < len as u64).then_some(j as u32)
    } else if i < at + count {
        None
    } else {
        Some(i - count)
    }
}

/// An AutoFilter: the range with the drop-down arrows (header row included)
/// and, per column, the shown texts that are kept visible.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoFilter {
    pub range: Range,
    pub keep: BTreeMap<u32, Vec<String>>,
    /// Per column, the criteria a value list cannot say: custom, top 10,
    /// colour and dynamic filters (WP2).
    pub criteria: BTreeMap<u32, crate::data::ColumnFilter>,
    /// The sort last applied through the filter's drop-downs (WP2).
    pub sort: Option<crate::data::SortState>,
}

impl AutoFilter {
    /// A filter on `range` that hides nothing yet.
    pub fn new(range: Range) -> Self {
        AutoFilter { range, keep: BTreeMap::new(), criteria: BTreeMap::new(), sort: None }
    }
}

/// Something a sheet holds besides its cells that has to follow the sheet's
/// shape: when rows or columns are inserted or deleted its ranges move, and
/// when formulas are rewritten (rows, columns, a sheet renamed or deleted)
/// the formulas it keeps are rewritten the same way.
///
/// Each work package implements this for its own part in its own file;
/// `structure.rs` calls it for every part through `SheetMeta::parts_mut`. The
/// defaults do nothing, which is right for a part with no ranges or formulas.
pub(crate) trait SheetPart {
    /// Rows (or columns) `at..at + count` were inserted, or deleted.
    fn shift(&mut self, _rows: bool, _at: u32, _count: u32, _insert: bool) {}
    /// Rewrite every formula the part keeps for `edit`, as seen from the
    /// sheet called `home`. Use `crate::formula::rewrite::rewrite`.
    fn rewrite(&mut self, _home: &str, _edit: &Edit) {}
}

/// One worksheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub name: String,
    /// Column widths in pixels at 100% zoom, default 64.
    pub cols: Axis,
    /// Row heights in pixels at 100% zoom, default 20.
    pub rows: Axis,
    pub merges: Vec<Range>,
    /// The first cell that is not frozen; None means no frozen panes.
    pub freeze: Option<CellRef>,
    pub filter: Option<AutoFilter>,
    pub tab_color: Option<Rgb>,
    pub show_gridlines: bool,
    /// Styles of whole columns and rows, for cells that do not exist yet.
    pub col_styles: BTreeMap<u32, StyleId>,
    pub row_styles: BTreeMap<u32, StyleId>,
    /// Conditional formats and data validation (WP1).
    pub rules: crate::rules::SheetRules,
    /// Excel tables (list objects) on this sheet (WP6).
    pub tables: crate::table::SheetTables,
    /// Notes, threaded comments and hyperlinks (WP7).
    pub notes: crate::notes::SheetNotes,
    /// Charts, pictures and shapes, with where they are anchored (WP3).
    pub drawings: crate::chart::Drawings,
    /// Pivot tables placed on this sheet (WP4).
    pub pivots: crate::pivot::SheetPivots,
    /// Sheet protection, when the sheet is protected (WP9).
    pub protection: Option<crate::protect::SheetProtection>,
    /// Print titles, page breaks, header and footer (WP8).
    pub print: crate::print::SheetPrint,
    /// What the file had on this sheet that nothing here understands, kept
    /// to be written back (WP11). Not part of undo: nothing edits it.
    pub kept: crate::io::keep::SheetKept,
    data: BTreeMap<u32, BTreeMap<u32, Cell>>,
    count: usize,
}

impl Sheet {
    pub fn new(name: &str) -> Self {
        Sheet {
            name: name.to_string(),
            cols: Axis::new(64.0, MAX_COLS),
            rows: Axis::new(20.0, MAX_ROWS),
            merges: Vec::new(),
            freeze: None,
            filter: None,
            tab_color: None,
            show_gridlines: true,
            col_styles: BTreeMap::new(),
            row_styles: BTreeMap::new(),
            rules: Default::default(),
            tables: Default::default(),
            notes: Default::default(),
            drawings: Default::default(),
            pivots: Default::default(),
            protection: None,
            print: Default::default(),
            kept: Default::default(),
            data: BTreeMap::new(),
            count: 0,
        }
    }

    pub fn get(&self, c: CellRef) -> Option<&Cell> {
        self.data.get(&c.col)?.get(&c.row)
    }

    pub(crate) fn get_mut(&mut self, c: CellRef) -> Option<&mut Cell> {
        self.data.get_mut(&c.col)?.get_mut(&c.row)
    }

    /// The value at a cell, Empty when there is no cell.
    pub fn value(&self, c: CellRef) -> &Value {
        const EMPTY: Value = Value::Empty;
        self.get(c).map_or(&EMPTY, |cell| &cell.value)
    }

    /// Put a cell, or remove it when `cell` is None or holds nothing at all.
    /// Returns what was there.
    pub(crate) fn put(&mut self, c: CellRef, cell: Option<Cell>) -> Option<Cell> {
        match cell {
            Some(cell) if !(cell.is_blank() && cell.style == StyleId(0)) => {
                let old = self.data.entry(c.col).or_default().insert(c.row, cell);
                if old.is_none() {
                    self.count += 1;
                }
                old
            }
            _ => {
                let col = self.data.get_mut(&c.col)?;
                let old = col.remove(&c.row);
                if col.is_empty() {
                    self.data.remove(&c.col);
                }
                if old.is_some() {
                    self.count -= 1;
                }
                old
            }
        }
    }

    /// The style a cell shows: its own if it exists, else its row's, else its
    /// column's.
    pub fn style_id_at(&self, c: CellRef) -> StyleId {
        if let Some(cell) = self.get(c) {
            return cell.style;
        }
        self.row_styles.get(&c.row).or_else(|| self.col_styles.get(&c.col)).copied().unwrap_or_default()
    }

    /// The smallest range holding every cell (values, formulas and styled
    /// blanks), or None for an empty sheet.
    pub fn used_range(&self) -> Option<Range> {
        let (&c0, _) = self.data.first_key_value()?;
        let (&c1, _) = self.data.last_key_value()?;
        let mut r0 = u32::MAX;
        let mut r1 = 0;
        for col in self.data.values() {
            if let (Some((&a, _)), Some((&b, _))) = (col.first_key_value(), col.last_key_value()) {
                r0 = r0.min(a);
                r1 = r1.max(b);
            }
        }
        Some(Range::new(CellRef::new(r0, c0), CellRef::new(r1, c1)))
    }

    /// The merged range covering a cell.
    pub fn merge_at(&self, c: CellRef) -> Option<Range> {
        self.merges.iter().find(|m| m.contains(c)).copied()
    }

    /// No value and no formula (a styled blank counts as empty, as in Excel).
    pub fn is_empty_at(&self, c: CellRef) -> bool {
        self.get(c).is_none_or(Cell::is_blank)
    }

    /// Where Ctrl+arrow lands from `from`: to the end of the run of filled
    /// cells when standing in one, else to the next filled cell, else to the
    /// edge of the sheet.
    pub fn edge(&self, from: CellRef, dr: i32, dc: i32) -> CellRef {
        let (dr, dc) = (dr.signum() as i64, dc.signum() as i64);
        let Some(next) = from.offset(dr, dc) else {
            return from;
        };
        if !self.is_empty_at(from) && !self.is_empty_at(next) {
            let mut cur = next;
            while let Some(n) = cur.offset(dr, dc) {
                if self.is_empty_at(n) {
                    break;
                }
                cur = n;
            }
            return cur;
        }
        if let Some(found) = self.next_filled(next, dr, dc) {
            return found;
        }
        CellRef::new(
            if dr > 0 { MAX_ROWS - 1 } else if dr < 0 { 0 } else { from.row },
            if dc > 0 { MAX_COLS - 1 } else if dc < 0 { 0 } else { from.col },
        )
    }

    /// The first filled cell from `start` (inclusive) going in a direction.
    fn next_filled(&self, start: CellRef, dr: i64, dc: i64) -> Option<CellRef> {
        if dr != 0 {
            let col = self.data.get(&start.col)?;
            let found = if dr > 0 {
                col.range(start.row..).find(|(_, c)| !c.is_blank()).map(|(&r, _)| r)
            } else {
                col.range(..=start.row).rev().find(|(_, c)| !c.is_blank()).map(|(&r, _)| r)
            };
            return found.map(|r| CellRef::new(r, start.col));
        }
        let filled = |(&c, col): (&u32, &BTreeMap<u32, Cell>)| col.get(&start.row).filter(|x| !x.is_blank()).map(|_| c);
        let found = if dc > 0 {
            self.data.range(start.col..).find_map(filled)
        } else {
            self.data.range(..=start.col).rev().find_map(filled)
        };
        found.map(|c| CellRef::new(start.row, c))
    }

    /// Cells inside a range, row by row, skipping positions with no cell.
    pub fn cells_in(&self, r: Range) -> impl Iterator<Item = (CellRef, &Cell)> {
        let mut v: Vec<(CellRef, &Cell)> = self.cells_in_columns(r).collect();
        if r.cols() > 1 {
            v.sort_unstable_by_key(|(c, _)| (c.row, c.col));
        }
        v.into_iter()
    }

    /// Cells inside a range, column by column: the cheap order, for anything
    /// that does not care about order (sums, counts, searches).
    pub fn cells_in_columns(&self, r: Range) -> impl Iterator<Item = (CellRef, &Cell)> {
        self.data.range(r.start.col..=r.end.col).flat_map(move |(&c, col)| {
            col.range(r.start.row..=r.end.row).map(move |(&row, cell)| (CellRef::new(row, c), cell))
        })
    }

    /// Every cell, column by column.
    pub fn all_cells(&self) -> impl Iterator<Item = (CellRef, &Cell)> {
        self.data.iter().flat_map(|(&c, col)| col.iter().map(move |(&row, cell)| (CellRef::new(row, c), cell)))
    }

    pub fn cell_count(&self) -> usize {
        self.count
    }

    /// Move cells for an insertion or deletion of rows. Deleted rows must
    /// already be empty; the caller records them for undo first. Sizes,
    /// styles of whole rows and merges are the caller's to move, because undo
    /// restores those as a whole.
    pub(crate) fn shift_rows(&mut self, at: u32, count: u32, insert: bool) {
        let mut lost = 0;
        for col in self.data.values_mut() {
            let tail = col.split_off(&at);
            for (r, cell) in tail {
                match shift_index(r, at, count, insert, MAX_ROWS) {
                    Some(nr) => {
                        col.insert(nr, cell);
                    }
                    None => lost += 1,
                }
            }
        }
        self.count -= lost;
        self.data.retain(|_, col| !col.is_empty());
    }

    /// Move cells for an insertion or deletion of columns, as `shift_rows`.
    pub(crate) fn shift_cols(&mut self, at: u32, count: u32, insert: bool) {
        let tail = self.data.split_off(&at);
        for (c, col) in tail {
            match shift_index(c, at, count, insert, MAX_COLS) {
                Some(nc) => {
                    self.data.insert(nc, col);
                }
                None => self.count -= col.len(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(n: f64) -> Option<Cell> {
        Some(Cell { value: Value::Number(n), ..Cell::default() })
    }

    #[test]
    fn axis_offsets_over_sparse_overrides() {
        let mut a = Axis::new(20.0, MAX_ROWS);
        assert_eq!(a.offset(10), 200.0);
        a.set_size(3, 3, 50.0);
        a.set_hidden(5, 6, true);
        assert_eq!(a.size(3), 50.0);
        assert_eq!(a.size(5), 0.0);
        assert_eq!(a.offset(4), 3.0 * 20.0 + 50.0);
        assert_eq!(a.offset(8), 8.0 * 20.0 + 30.0 - 40.0);
        assert_eq!(a.index_at(0.0), 0);
        assert_eq!(a.index_at(65.0), 3);
        assert_eq!(a.index_at(a.offset(7) + 1.0), 7);
        assert_eq!(a.index_at(a.offset(5)), 7);
        assert_eq!(a.index_at(1e12), MAX_ROWS - 1);
        assert_eq!(a.index_at(a.offset(900_000) + 0.5), 900_000);
        a.shift(0, 2, true);
        assert_eq!(a.size(5), 50.0);
        assert!(a.is_hidden(7));
        a.shift(0, 2, false);
        assert_eq!(a.size(3), 50.0);
        a.set_size(0, MAX_ROWS - 1, 30.0);
        assert_eq!(a.default_size(), 30.0);
        assert_eq!(a.custom_size(3), None);
    }

    #[test]
    fn cells_edges_and_shifts() {
        let mut s = Sheet::new("S");
        for r in 0..5 {
            s.put(CellRef::new(r, 0), num(r as f64));
        }
        s.put(CellRef::new(10, 0), num(10.0));
        s.put(CellRef::new(2, 3), num(1.0));
        assert_eq!(s.cell_count(), 7);
        assert_eq!(s.used_range(), Some(Range::new(CellRef::new(0, 0), CellRef::new(10, 3))));
        assert_eq!(s.edge(CellRef::new(0, 0), 1, 0), CellRef::new(4, 0));
        assert_eq!(s.edge(CellRef::new(4, 0), 1, 0), CellRef::new(10, 0));
        assert_eq!(s.edge(CellRef::new(10, 0), 1, 0), CellRef::new(MAX_ROWS - 1, 0));
        assert_eq!(s.edge(CellRef::new(2, 0), 0, 1), CellRef::new(2, 3));
        assert_eq!(s.edge(CellRef::new(2, 3), 0, -1), CellRef::new(2, 0));
        let order: Vec<CellRef> = s.cells_in(Range::new(CellRef::new(0, 0), CellRef::new(3, 3))).map(|(c, _)| c).collect();
        assert_eq!(order[2], CellRef::new(2, 0));
        assert_eq!(order[3], CellRef::new(2, 3));
        s.shift_rows(1, 2, true);
        assert_eq!(s.value(CellRef::new(3, 0)), &Value::Number(1.0));
        assert_eq!(s.value(CellRef::new(12, 0)), &Value::Number(10.0));
        s.put(CellRef::new(1, 0), None);
        s.shift_rows(1, 2, false);
        assert_eq!(s.value(CellRef::new(1, 0)), &Value::Number(1.0));
        s.shift_cols(0, 1, true);
        assert_eq!(s.value(CellRef::new(1, 1)), &Value::Number(1.0));
        s.put(CellRef::new(2, 4), None);
        s.shift_cols(0, 1, false);
        assert_eq!(s.value(CellRef::new(1, 0)), &Value::Number(1.0));
        assert_eq!(s.cell_count(), 6);
        assert!(s.is_empty_at(CellRef::new(50, 50)));
    }
}
