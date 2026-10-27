//! Pivot tables: a summary of a source range, grouped by the values of some
//! of its columns (rows and columns of the report) and totalled over others
//! (the values), with optional report filters.
//!
//! The report is written into ordinary cells, so formulas can read it and
//! every file format keeps it. The definition lives on the sheet the report
//! is on (`SheetPivots`), follows inserted and deleted rows and columns, and
//! its source reference is rewritten like a formula's. Refresh works the
//! report out again from the source.
//!
//! In .xlsx the report is saved as its cells. rust_xlsxwriter cannot write
//! pivot table parts, and a pivot table read from a file is kept byte for
//! byte by `io::keep` as long as no pivot table of ours is on that sheet.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use rust_xlsxwriter::{Worksheet, XlsxError};
use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, BookParts, Clear};
use crate::formula::rewrite::{Edit, rewrite};
use crate::io::parts::{BookSource, SheetSource};
use crate::sheet::{Cell, Sheet, SheetPart};
use crate::style::StyleId;
use crate::value::Value;

/// The pivot tables placed on one sheet. Changed through `Book::edit_meta`
/// (`m.pivots`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SheetPivots {
    pub tables: Vec<PivotTable>,
}

impl SheetPivots {
    /// The pivot table whose report covers `c`.
    pub fn at(&self, c: CellRef) -> Option<usize> {
        self.tables.iter().position(|t| t.location.contains(c))
    }
}

/// How a value field totals its numbers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Summary {
    #[default]
    Sum,
    Count,
    Average,
    Max,
    Min,
    Product,
    CountNumbers,
}

impl Summary {
    pub const ALL: [Summary; 7] =
        [Summary::Sum, Summary::Count, Summary::Average, Summary::Max, Summary::Min, Summary::Product, Summary::CountNumbers];

    pub fn name(self) -> &'static str {
        match self {
            Summary::Sum => "Sum",
            Summary::Count => "Count",
            Summary::Average => "Average",
            Summary::Max => "Max",
            Summary::Min => "Min",
            Summary::Product => "Product",
            Summary::CountNumbers => "Count Numbers",
        }
    }

    pub fn named(name: &str) -> Option<Summary> {
        Summary::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// A field totalled in the report: a source column and how it is summed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ValueField {
    /// Column of the source range, from 0.
    pub field: u32,
    pub summary: Summary,
}

/// A report filter: only source rows whose `field` shows `item` count;
/// None counts every row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilterField {
    pub field: u32,
    pub item: Option<String>,
}

/// One pivot table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PivotTable {
    pub name: String,
    /// The source as a reference, `Data!$A$1:$D$200`; its first row names
    /// the fields.
    pub source: String,
    /// The cells the report covers, as last written. Its top left is where
    /// the report starts.
    pub location: Range,
    pub rows: Vec<u32>,
    pub cols: Vec<u32>,
    pub values: Vec<ValueField>,
    pub filters: Vec<FilterField>,
    pub grand_totals: bool,
}

impl Default for PivotTable {
    fn default() -> Self {
        PivotTable {
            name: String::new(),
            source: String::new(),
            location: Range::cell(CellRef::new(0, 0)),
            rows: Vec::new(),
            cols: Vec::new(),
            values: Vec::new(),
            filters: Vec::new(),
            grand_totals: true,
        }
    }
}

/// The data a pivot table summarises, kept once per workbook in
/// `BookParts::pivot_caches` and changed through `Book::edit_parts`. The
/// reports here read their source directly, so nothing is cached.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PivotCache {}

/// Reports move with inserted and deleted rows and columns; one whose
/// first cell is deleted goes, as its cells did. Sources are references and
/// are rewritten like formulas.
impl SheetPart for SheetPivots {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        let max = if rows { MAX_ROWS } else { MAX_COLS };
        self.tables.retain_mut(|t| {
            let (s, e) = if rows { (t.location.start.row, t.location.end.row) } else { (t.location.start.col, t.location.end.col) };
            let Some(ns) = crate::sheet::shift_index(s, at, count, insert, max) else { return false };
            let ne = crate::sheet::shift_index(e, at, count, insert, max).unwrap_or(at.saturating_sub(1)).max(ns);
            if rows {
                t.location.start.row = ns;
                t.location.end.row = ne;
            } else {
                t.location.start.col = ns;
                t.location.end.col = ne;
            }
            true
        });
    }

    fn rewrite(&mut self, home: &str, edit: &Edit) {
        for t in &mut self.tables {
            if let Some(new) = rewrite(&t.source, home, edit) {
                t.source = new;
            }
        }
    }
}

// ------------------------------------------------------------------ items

/// A value as a row or column item: grouped and sorted the way Excel sorts
/// them, numbers first, then text ignoring case, then logicals, errors and
/// blanks.
#[derive(Clone, Debug)]
struct Item {
    rank: u8,
    num: f64,
    key: String,
    /// What the report writes for it, and the style of the first source
    /// cell it came from (dates keep their format).
    value: Value,
    style: StyleId,
}

impl PartialEq for Item {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Item {
    fn cmp(&self, o: &Self) -> Ordering {
        self.rank.cmp(&o.rank).then(self.num.total_cmp(&o.num)).then_with(|| self.key.cmp(&o.key))
    }
}

fn item(v: &Value, style: StyleId) -> Item {
    let (rank, num, key) = match v {
        Value::Number(n) => (0, *n, String::new()),
        Value::Text(t) if t.is_empty() => (4, 0.0, String::new()),
        Value::Text(t) => (1, 0.0, t.to_lowercase()),
        Value::Bool(b) => (2, f64::from(u8::from(*b)), String::new()),
        Value::Error(e) => (3, 0.0, e.as_str().to_string()),
        Value::Empty => (4, 0.0, String::new()),
    };
    let value = if rank == 4 { Value::Text("(blank)".into()) } else { v.clone() };
    Item { rank, num, key, value, style }
}

/// Running totals for one value field in one cell of the report.
#[derive(Clone, Copy, Debug, Default)]
struct Acc {
    count: u32,
    nums: u32,
    sum: f64,
    product: f64,
    max: f64,
    min: f64,
}

impl Acc {
    fn add(&mut self, v: &Value) {
        if v.is_empty() {
            return;
        }
        self.count += 1;
        if let Value::Number(n) = v {
            if self.nums == 0 {
                self.max = *n;
                self.min = *n;
                self.product = 1.0;
            }
            self.nums += 1;
            self.sum += n;
            self.product *= n;
            self.max = self.max.max(*n);
            self.min = self.min.min(*n);
        }
    }

    fn merge(&mut self, o: &Acc) {
        if o.nums > 0 {
            if self.nums == 0 {
                self.max = o.max;
                self.min = o.min;
                self.product = 1.0;
            }
            self.max = self.max.max(o.max);
            self.min = self.min.min(o.min);
            self.product *= o.product;
        }
        self.count += o.count;
        self.nums += o.nums;
        self.sum += o.sum;
    }

    fn result(&self, s: Summary) -> Value {
        match s {
            Summary::Sum => Value::Number(self.sum),
            Summary::Count => Value::Number(f64::from(self.count)),
            Summary::CountNumbers => Value::Number(f64::from(self.nums)),
            Summary::Average if self.nums == 0 => Value::Error(crate::value::CellError::Div0),
            Summary::Average => Value::Number(self.sum / f64::from(self.nums)),
            Summary::Max => Value::Number(if self.nums == 0 { 0.0 } else { self.max }),
            Summary::Min => Value::Number(if self.nums == 0 { 0.0 } else { self.min }),
            Summary::Product => Value::Number(if self.nums == 0 { 0.0 } else { self.product }),
        }
    }
}

/// A worked-out report: cells relative to its top left with the style each
/// is written in, and which rows are headings and totals (drawn bold).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub cells: Vec<Vec<(Value, StyleId)>>,
    pub bold_rows: Vec<usize>,
}

impl Report {
    /// Rows and columns.
    pub fn size(&self) -> (u32, u32) {
        let w = self.cells.iter().map(Vec::len).max().unwrap_or(0);
        (self.cells.len() as u32, w as u32)
    }
}

impl Book {
    /// The sheet and range a pivot source names, seen from sheet `home`.
    pub fn pivot_source(&self, source: &str, home: usize) -> Result<(usize, Range), String> {
        let src = source.trim().trim_start_matches('=');
        let refs = crate::formula::references(src);
        let Some((_, sheet, range)) = refs.first() else {
            return Err(format!("\"{src}\" is not a range, such as Data!A1:D100."));
        };
        let sheet = match sheet {
            Some(name) => self.sheet_index(name).ok_or_else(|| format!("There is no sheet called {name}."))?,
            None => home,
        };
        // A whole column or row stops at the data.
        let range = match self.sheet(sheet).used_range() {
            Some(used) if range.is_whole_cols() || range.is_whole_rows() => range.intersection(&used).unwrap_or(*range),
            _ => *range,
        };
        if range.rows() < 2 {
            return Err("The source needs a row of headings and at least one row of data.".into());
        }
        Ok((sheet, range))
    }

    /// The field names of a source: its first row, blanks named Column1 and
    /// so on.
    pub fn pivot_fields(&self, source: &str, home: usize) -> Result<Vec<String>, String> {
        let (sheet, r) = self.pivot_source(source, home)?;
        Ok((r.start.col..=r.end.col)
            .map(|c| {
                let text = self.view(sheet, CellRef::new(r.start.row, c)).text.to_string();
                if text.trim().is_empty() { format!("Column{}", c - r.start.col + 1) } else { text }
            })
            .collect())
    }

    /// The items a field of a source shows, sorted, for a report filter.
    pub fn pivot_items(&self, source: &str, home: usize, field: u32) -> Vec<String> {
        let Ok((sheet, r)) = self.pivot_source(source, home) else { return Vec::new() };
        let mut items: BTreeMap<Item, String> = BTreeMap::new();
        for row in r.start.row + 1..=r.end.row {
            let at = CellRef::new(row, r.start.col + field);
            let shown = self.view(sheet, at).text.to_string();
            items.entry(item(self.value(sheet, at), StyleId(0))).or_insert(shown);
        }
        items.into_values().collect()
    }

    /// Work a report out from its source.
    pub fn pivot_report(&self, t: &PivotTable, home: usize) -> Result<Report, String> {
        let names = self.pivot_fields(&t.source, home)?;
        let (sheet, r) = self.pivot_source(&t.source, home)?;
        let width = names.len() as u32;
        let used = t.rows.iter().chain(&t.cols).chain(t.values.iter().map(|v| &v.field)).chain(t.filters.iter().map(|f| &f.field));
        if used.into_iter().any(|&f| f >= width) {
            return Err("The source has fewer columns than the pivot table uses; choose its fields again.".into());
        }
        let s = self.sheet(sheet);
        let cell = |row: u32, f: u32| -> (Value, StyleId) {
            let at = CellRef::new(row, r.start.col + f);
            (s.get(at).map(|c| c.value.clone()).unwrap_or(Value::Empty), s.style_id_at(at))
        };
        // Rows of data, after the report filters.
        let rows: Vec<u32> = (r.start.row + 1..=r.end.row)
            .filter(|&row| {
                t.filters.iter().all(|f| match &f.item {
                    None => true,
                    Some(want) => *self.view(sheet, CellRef::new(row, r.start.col + f.field)).text == **want,
                })
            })
            .collect();
        let key_of = |row: u32, fields: &[u32]| -> Vec<Item> {
            fields
                .iter()
                .map(|&f| {
                    let (v, st) = cell(row, f);
                    item(&v, st)
                })
                .collect()
        };
        let nv = t.values.len();
        // (row key, column key) -> one accumulator per value field.
        let mut grid: BTreeMap<(Vec<Item>, Vec<Item>), Vec<Acc>> = BTreeMap::new();
        let mut row_keys: BTreeMap<Vec<Item>, ()> = BTreeMap::new();
        let mut col_keys: BTreeMap<Vec<Item>, ()> = BTreeMap::new();
        for &row in &rows {
            // Without row fields every row folds into one line.
            let rk = key_of(row, &t.rows);
            let ck = key_of(row, &t.cols);
            row_keys.insert(rk.clone(), ());
            col_keys.insert(ck.clone(), ());
            let accs = grid.entry((rk, ck)).or_insert_with(|| vec![Acc::default(); nv]);
            for (i, v) in t.values.iter().enumerate() {
                accs[i].add(&cell(row, v.field).0);
            }
        }
        if col_keys.is_empty() {
            col_keys.insert(Vec::new(), ());
        }
        let value_style: Vec<StyleId> = t
            .values
            .iter()
            .map(|v| match v.summary {
                Summary::Count | Summary::CountNumbers => StyleId(0),
                _ => rows.first().map(|&row| cell(row, v.field).1).unwrap_or(StyleId(0)),
            })
            .collect();
        let value_name = |v: &ValueField| format!("{} of {}", v.summary.name(), names[v.field as usize]);
        let plain = |v: Value| (v, StyleId(0));
        let text = |t: &str| plain(Value::Text(t.to_string()));
        let date1904 = self.date1904();
        let label = |k: &[Item]| {
            k.iter().map(|i| crate::numfmt::format_value(&i.value, "", date1904).text).collect::<Vec<_>>().join(" / ")
        };

        let mut out = Report::default();
        // Filters above the report, as Excel puts them, then a gap.
        for f in &t.filters {
            out.cells.push(vec![text(&names[f.field as usize]), text(f.item.as_deref().unwrap_or("(All)"))]);
        }
        if !t.filters.is_empty() {
            out.cells.push(Vec::new());
        }
        let col_keys: Vec<Vec<Item>> = col_keys.into_keys().collect();
        let mut row_keys: Vec<Vec<Item>> = row_keys.into_keys().collect();
        if row_keys.is_empty() {
            row_keys.push(Vec::new());
        }
        let show_col_totals = t.grand_totals && !t.cols.is_empty();

        // The heading row.
        let mut head: Vec<(Value, StyleId)> =
            if t.rows.is_empty() { vec![text("")] } else { t.rows.iter().map(|&f| text(&names[f as usize])).collect() };
        for ck in &col_keys {
            for v in &t.values {
                head.push(text(&match (t.cols.is_empty(), nv) {
                    (true, _) => value_name(v),
                    (false, 1) => label(ck),
                    (false, _) => format!("{} - {}", label(ck), value_name(v)),
                }));
            }
        }
        if show_col_totals {
            for v in &t.values {
                head.push(text(&if nv == 1 { "Grand Total".to_string() } else { format!("Total {}", value_name(v)) }));
            }
        }
        out.bold_rows.push(out.cells.len());
        out.cells.push(head);

        // One line per row key.
        let empty = vec![Acc::default(); nv];
        let mut col_total: Vec<Vec<Acc>> = vec![vec![Acc::default(); nv]; col_keys.len()];
        let mut grand = vec![Acc::default(); nv];
        for rk in &row_keys {
            let mut line: Vec<(Value, StyleId)> =
                if t.rows.is_empty() { vec![text("Total")] } else { rk.iter().map(|i| (i.value.clone(), i.style)).collect() };
            let mut row_total = vec![Acc::default(); nv];
            for (ci, ck) in col_keys.iter().enumerate() {
                let accs = grid.get(&(rk.clone(), ck.clone())).unwrap_or(&empty);
                for (i, v) in t.values.iter().enumerate() {
                    line.push(if accs[i].count == 0 { plain(Value::Empty) } else { (accs[i].result(v.summary), value_style[i]) });
                    row_total[i].merge(&accs[i]);
                    col_total[ci][i].merge(&accs[i]);
                    grand[i].merge(&accs[i]);
                }
            }
            if show_col_totals {
                for (i, v) in t.values.iter().enumerate() {
                    line.push((row_total[i].result(v.summary), value_style[i]));
                }
            }
            out.cells.push(line);
        }
        // The Grand Total line.
        if t.grand_totals && !t.rows.is_empty() {
            let mut line = vec![text("Grand Total")];
            line.extend((1..t.rows.len()).map(|_| plain(Value::Empty)));
            for totals in &col_total {
                for (i, v) in t.values.iter().enumerate() {
                    line.push((totals[i].result(v.summary), value_style[i]));
                }
            }
            if show_col_totals {
                for (i, v) in t.values.iter().enumerate() {
                    line.push((grand[i].result(v.summary), value_style[i]));
                }
            }
            out.bold_rows.push(out.cells.len());
            out.cells.push(line);
        }
        Ok(out)
    }

    /// The pivot table whose report covers a cell, by index on its sheet.
    pub fn pivot_at(&self, sheet: usize, c: CellRef) -> Option<usize> {
        self.sheet(sheet).pivots.at(c)
    }

    /// A name no pivot table in the workbook has: PivotTable1, PivotTable2...
    pub fn new_pivot_name(&self) -> String {
        (1..)
            .map(|n| format!("PivotTable{n}"))
            .find(|n| !self.sheets().iter().any(|s| s.pivots.tables.iter().any(|t| t.name.eq_ignore_ascii_case(n))))
            .unwrap_or_default()
    }

    /// Put a pivot table on `sheet`, its report starting at
    /// `t.location.start`, as one undo step.
    pub fn add_pivot(&mut self, sheet: usize, mut t: PivotTable) -> Result<(), String> {
        if t.name.is_empty() {
            t.name = self.new_pivot_name();
        }
        self.write_pivot(sheet, None, t)
    }

    /// Change a pivot table's fields (or anything else of it) and write its
    /// report again, as one undo step.
    pub fn update_pivot(&mut self, sheet: usize, index: usize, t: PivotTable) -> Result<(), String> {
        self.write_pivot(sheet, Some(index), t)
    }

    /// Work a report out again from its source (Refresh).
    pub fn refresh_pivot(&mut self, sheet: usize, index: usize) -> Result<(), String> {
        let t = self.sheet(sheet).pivots.tables.get(index).cloned().ok_or("There is no such pivot table.")?;
        self.write_pivot(sheet, Some(index), t)
    }

    /// Refresh every pivot table in the workbook (Refresh All), as one undo
    /// step. The first refusal is returned; the others still refresh.
    pub fn refresh_all_pivots(&mut self) -> Result<(), String> {
        self.transaction(|b| {
            let mut first = Ok(());
            for s in 0..b.sheets().len() {
                for i in 0..b.sheet(s).pivots.tables.len() {
                    if let Err(e) = b.refresh_pivot(s, i)
                        && first.is_ok()
                    {
                        first = Err(e);
                    }
                }
            }
            first
        })
    }

    /// Remove a pivot table and its report.
    pub fn delete_pivot(&mut self, sheet: usize, index: usize) {
        let Some(t) = self.sheet(sheet).pivots.tables.get(index).cloned() else { return };
        self.transaction(|b| {
            b.clear(sheet, &[t.location], Clear::All);
            b.edit_meta(sheet, |m| {
                if index < m.pivots.tables.len() {
                    m.pivots.tables.remove(index);
                }
            });
        });
    }

    fn write_pivot(&mut self, sheet: usize, index: Option<usize>, mut t: PivotTable) -> Result<(), String> {
        let report = self.pivot_report(&t, sheet)?;
        let (h, w) = report.size();
        let start = t.location.start;
        let end = CellRef::new(start.row + h.max(1) - 1, start.col + w.max(1) - 1);
        if end.row >= MAX_ROWS || end.col >= MAX_COLS {
            return Err("The pivot table does not fit on the sheet there.".into());
        }
        let area = Range::new(start, end);
        let old = index.and_then(|i| self.sheet(sheet).pivots.tables.get(i)).map(|o| o.location);
        // Nothing of anyone else's is written over, as Excel refuses.
        let s = self.sheet(sheet);
        if let Some(c) = s.cells_in(area).find(|(c, cell)| !cell.is_blank() && old.is_none_or(|o| !o.contains(*c))).map(|(c, _)| c) {
            return Err(format!("There is already data in {}. Move it, or put the pivot table somewhere else.", c.a1()));
        }
        if s.pivots.tables.iter().enumerate().any(|(i, o)| Some(i) != index && o.location.intersects(&area)) {
            return Err("A pivot table cannot overlap another one.".into());
        }
        t.location = area;
        self.transaction(|b| {
            if let Some(o) = old {
                b.clear(sheet, &[o], Clear::All);
            }
            let mut cells = Vec::new();
            for (dr, line) in report.cells.iter().enumerate() {
                for (dc, (v, st)) in line.iter().enumerate() {
                    if v.is_empty() && *st == StyleId(0) {
                        continue;
                    }
                    let at = CellRef::new(start.row + dr as u32, start.col + dc as u32);
                    cells.push((at, Some(Cell { value: v.clone(), formula: None, style: *st, rich: None })));
                }
            }
            b.edit_cells(sheet, cells);
            let bold: Vec<Range> = report
                .bold_rows
                .iter()
                .map(|&r| Range::new(CellRef::new(start.row + r as u32, start.col), CellRef::new(start.row + r as u32, end.col)))
                .collect();
            b.apply_style(sheet, &bold, &|s| s.bold = true);
            b.edit_meta(sheet, |m| match index {
                Some(i) if i < m.pivots.tables.len() => m.pivots.tables[i] = t,
                _ => m.pivots.tables.push(t),
            });
        });
        Ok(())
    }
}

/// Read the pivot tables a worksheet part points at. Those of a file are
/// kept as their parts by `io::keep`, not read into the model.
pub(crate) fn read_xlsx(_src: &mut SheetSource, _sheet: &mut Sheet) -> Result<(), String> {
    Ok(())
}

/// Read the workbook's pivot caches (kept by `io::keep`).
pub(crate) fn read_caches(_src: &mut BookSource, _parts: &mut BookParts) -> Result<(), String> {
    Ok(())
}

/// The reports are cells, written with the rest.
pub(crate) fn write_xlsx(_sheet: &Sheet, _ws: &mut Worksheet) -> Result<(), XlsxError> {
    Ok(())
}

/// Whether the finished archive needs pivot parts added.
pub(crate) fn wants_patch(_book: &Book) -> bool {
    false
}

/// Pivot table parts are not written; see the module notes.
pub(crate) fn patch_xlsx(_book: &Book, _files: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Book {
        let mut b = Book::new();
        let rows = [
            ["Region", "Product", "Units", "Price"],
            ["East", "Pens", "10", "1.5"],
            ["West", "Pens", "4", "1.5"],
            ["East", "Ink", "3", "9"],
            ["East", "Pens", "6", "1.5"],
            ["West", "Ink", "", "9"],
        ];
        let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
        b.set_inputs(0, CellRef::new(0, 0), &rows).unwrap();
        b
    }

    fn shown(b: &Book, a1: &str) -> Value {
        b.value(0, CellRef::parse(a1).unwrap()).clone()
    }

    fn t(rows: Vec<u32>, cols: Vec<u32>, values: Vec<ValueField>) -> PivotTable {
        PivotTable {
            source: "Sheet1!$A$1:$D$6".into(),
            location: Range::cell(CellRef::parse("G1").unwrap()),
            rows,
            cols,
            values,
            ..PivotTable::default()
        }
    }

    #[test]
    fn rows_and_a_sum() {
        let mut b = book();
        b.add_pivot(0, t(vec![0], vec![], vec![ValueField { field: 2, summary: Summary::Sum }])).unwrap();
        assert_eq!(shown(&b, "G1"), Value::Text("Region".into()));
        assert_eq!(shown(&b, "H1"), Value::Text("Sum of Units".into()));
        assert_eq!(shown(&b, "G2"), Value::Text("East".into()));
        assert_eq!(shown(&b, "H2"), Value::Number(19.0));
        assert_eq!(shown(&b, "H3"), Value::Number(4.0));
        assert_eq!(shown(&b, "G4"), Value::Text("Grand Total".into()));
        assert_eq!(shown(&b, "H4"), Value::Number(23.0));
        assert_eq!(b.sheet(0).pivots.tables[0].name, "PivotTable1");
        assert_eq!(b.pivot_at(0, CellRef::parse("H3").unwrap()), Some(0));
        assert_eq!(b.pivot_items("Sheet1!A1:D6", 0, 1), vec!["Ink".to_string(), "Pens".to_string()]);
    }

    #[test]
    fn columns_counts_and_refresh() {
        let mut b = book();
        b.add_pivot(0, t(vec![0], vec![1], vec![ValueField { field: 2, summary: Summary::Count }])).unwrap();
        // Columns sort as text: Ink before Pens.
        assert_eq!(shown(&b, "H1"), Value::Text("Ink".into()));
        assert_eq!(shown(&b, "I1"), Value::Text("Pens".into()));
        assert_eq!(shown(&b, "J1"), Value::Text("Grand Total".into()));
        assert_eq!(shown(&b, "I2"), Value::Number(2.0), "East pens");
        assert_eq!(shown(&b, "H3"), Value::Empty, "West ink has no units counted");
        assert_eq!(shown(&b, "J4"), Value::Number(4.0));
        b.set_input(0, CellRef::parse("C6").unwrap(), "5").unwrap();
        assert_eq!(shown(&b, "H3"), Value::Empty, "not until refreshed");
        b.refresh_pivot(0, 0).unwrap();
        assert_eq!(shown(&b, "H3"), Value::Number(1.0));
        b.undo();
        assert_eq!(shown(&b, "H3"), Value::Empty, "refresh is one undo step");
    }

    #[test]
    fn filters_and_refusals() {
        let mut b = book();
        let mut p = t(vec![1], vec![], vec![ValueField { field: 2, summary: Summary::Sum }]);
        p.filters = vec![FilterField { field: 0, item: Some("West".into()) }];
        b.add_pivot(0, p).unwrap();
        assert_eq!(shown(&b, "G1"), Value::Text("Region".into()));
        assert_eq!(shown(&b, "H1"), Value::Text("West".into()));
        assert_eq!(shown(&b, "G4"), Value::Text("Ink".into()));
        assert_eq!(shown(&b, "H5"), Value::Number(4.0), "West pens");
        // A report may not land on data.
        let mut q = t(vec![0], vec![], vec![ValueField { field: 2, summary: Summary::Sum }]);
        q.location = Range::cell(CellRef::parse("A3").unwrap());
        assert!(b.add_pivot(0, q).is_err());
        // Nor over another report.
        let mut r = t(vec![0], vec![], vec![]);
        r.location = Range::cell(CellRef::parse("H2").unwrap());
        assert!(b.add_pivot(0, r).is_err());
    }

    #[test]
    fn reports_move_with_inserted_rows() {
        let mut b = book();
        b.add_pivot(0, t(vec![0], vec![], vec![ValueField { field: 3, summary: Summary::Average }])).unwrap();
        b.insert_rows(0, 0, 2);
        let p = &b.sheet(0).pivots.tables[0];
        assert_eq!(p.location.start, CellRef::parse("G3").unwrap());
        assert_eq!(p.source, "Sheet1!$A$3:$D$8");
        b.refresh_pivot(0, 0).unwrap();
        assert_eq!(shown(&b, "H4"), Value::Number(4.0), "East average price");
    }
}
