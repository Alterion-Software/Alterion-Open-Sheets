//! Excel tables (list objects): name, range, header and totals rows,
//! columns with their calculated formulas and totals, and the built-in
//! table styles drawn as banding.
//!
//! Owned by WP6 (with `formula/structured.rs`).
//!
//! The header cells hold the column names as text, and the model keeps the
//! same names, which structured references resolve against. Every edit that
//! changes a table commits as structural, so formulas reparse and follow
//! the table's new shape.

use std::collections::BTreeMap;

use rust_xlsxwriter::{Worksheet, XlsxError};
use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::Book;
use crate::decor::Decoration;
use crate::formula::rewrite::{Edit, rewrite};
use crate::formula::structured::{self, Rows, Spec};
use crate::io::parts::SheetSource;
use crate::io::xml::{Ev, esc, tree, walk};
use crate::sheet::{Cell, Sheet, SheetPart};
use crate::style::Rgb;
use crate::value::Value;

/// The tables on one sheet. Changed through `Book::edit_meta` (`m.tables`),
/// or better through the `Book` methods below, which keep cells, names and
/// formulas in step.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SheetTables {
    pub tables: Vec<Table>,
}

/// The function a column's total uses, `SUBTOTAL`'s codes that ignore
/// filtered-out rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TotalFn {
    #[default]
    None,
    Average,
    Count,
    CountNums,
    Max,
    Min,
    Sum,
    StdDev,
    Var,
    /// A formula of the user's own, in `TableColumn::total_formula`.
    Custom,
}

impl TotalFn {
    /// The total row's drop-down, in Excel's order (More Functions is a
    /// formula typed into the cell).
    pub const MENU: [TotalFn; 9] = [
        TotalFn::None,
        TotalFn::Average,
        TotalFn::Count,
        TotalFn::CountNums,
        TotalFn::Max,
        TotalFn::Min,
        TotalFn::Sum,
        TotalFn::StdDev,
        TotalFn::Var,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TotalFn::None => "None",
            TotalFn::Average => "Average",
            TotalFn::Count => "Count",
            TotalFn::CountNums => "Count Numbers",
            TotalFn::Max => "Max",
            TotalFn::Min => "Min",
            TotalFn::Sum => "Sum",
            TotalFn::StdDev => "StdDev",
            TotalFn::Var => "Var",
            TotalFn::Custom => "More Functions",
        }
    }

    /// `SUBTOTAL`'s first argument.
    pub fn code(self) -> Option<u32> {
        Some(match self {
            TotalFn::Average => 101,
            TotalFn::CountNums => 102,
            TotalFn::Count => 103,
            TotalFn::Max => 104,
            TotalFn::Min => 105,
            TotalFn::StdDev => 107,
            TotalFn::Sum => 109,
            TotalFn::Var => 110,
            TotalFn::None | TotalFn::Custom => return None,
        })
    }

    fn xml(self) -> &'static str {
        match self {
            TotalFn::None => "none",
            TotalFn::Average => "average",
            TotalFn::Count => "count",
            TotalFn::CountNums => "countNums",
            TotalFn::Max => "max",
            TotalFn::Min => "min",
            TotalFn::Sum => "sum",
            TotalFn::StdDev => "stdDev",
            TotalFn::Var => "var",
            TotalFn::Custom => "custom",
        }
    }

    fn from_xml(s: &str) -> TotalFn {
        [TotalFn::Custom].into_iter().chain(TotalFn::MENU).find(|f| f.xml() == s).unwrap_or_default()
    }
}

/// One column of a table.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct TableColumn {
    /// The header's text, unique in the table ignoring case.
    pub name: String,
    /// A calculated column's formula (without '='), as it reads in the first
    /// data row.
    #[serde(default)]
    pub formula: Option<String>,
    #[serde(default)]
    pub total: TotalFn,
    /// Text in the totals row instead of a function ("Total").
    #[serde(default)]
    pub total_label: Option<String>,
    /// The totals row formula when `total` is `Custom`.
    #[serde(default)]
    pub total_formula: Option<String>,
}

/// One table: its workbook-wide name, the cells it covers (header and
/// totals rows included), its columns and its look.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Table {
    pub name: String,
    pub range: Range,
    pub columns: Vec<TableColumn>,
    pub header_row: bool,
    pub totals_row: bool,
    /// A built-in style's name, such as `TableStyleMedium2`; empty for None.
    pub style: String,
    pub banded_rows: bool,
    pub banded_cols: bool,
    pub first_col: bool,
    pub last_col: bool,
    /// The filter buttons in the header row.
    pub filter_button: bool,
}

impl Default for Table {
    fn default() -> Self {
        Table {
            name: String::new(),
            range: Range::default(),
            columns: Vec::new(),
            header_row: true,
            totals_row: false,
            style: DEFAULT_STYLE.to_string(),
            banded_rows: true,
            banded_cols: false,
            first_col: false,
            last_col: false,
            filter_button: true,
        }
    }
}

/// The style a new table gets, as in Excel.
pub const DEFAULT_STYLE: &str = "TableStyleMedium2";

impl Table {
    /// The column called `name`, ignoring case.
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// The header row, if the table shows one.
    pub fn header(&self) -> Option<u32> {
        self.header_row.then_some(self.range.start.row)
    }

    /// The totals row, if the table shows one.
    pub fn totals(&self) -> Option<u32> {
        self.totals_row.then_some(self.range.end.row)
    }

    /// The data rows, first and last.
    pub fn data_rows(&self) -> (u32, u32) {
        (self.range.start.row + u32::from(self.header_row), self.range.end.row.saturating_sub(u32::from(self.totals_row)))
    }

    /// The data rows as a range, for sorting, filtering and Remove
    /// Duplicates.
    pub fn data_range(&self) -> Range {
        let (a, b) = self.data_rows();
        Range::new(CellRef::new(a, self.range.start.col), CellRef::new(b, self.range.end.col))
    }

    /// The cells under the filter buttons: header and data, not totals.
    pub fn filter_range(&self) -> Range {
        Range::new(self.range.start, CellRef::new(self.data_rows().1, self.range.end.col))
    }

    /// A column name not yet taken: `base`, else `base2`, `base3`...
    fn unique_column(&self, base: &str, skip: Option<usize>) -> String {
        let taken = |n: &str| self.columns.iter().enumerate().any(|(i, c)| Some(i) != skip && c.name.eq_ignore_ascii_case(n));
        if !taken(base) {
            return base.to_string();
        }
        (2..).map(|k| format!("{base}{k}")).find(|n| !taken(n)).unwrap_or_default()
    }

    /// A name for a column with an empty header: `Column1`, `Column2`...
    fn fresh_column(&self) -> String {
        (1..).map(|k| format!("Column{k}")).find(|n| self.column_index(n).is_none()).unwrap_or_default()
    }

    /// The reference a total uses for column `j`: `Table1[Amount]`.
    fn column_ref(&self, j: usize) -> String {
        let name = self.columns[j].name.clone();
        Spec { table: Some(self.name.clone()), rows: Rows::Data, cols: Some((name.clone(), name)) }.text(false)
    }

    /// What the totals row cell of column `j` holds.
    fn total_cell(&self, j: usize) -> (Option<String>, Value) {
        let c = &self.columns[j];
        match (c.total, &c.total_label) {
            (TotalFn::None, Some(label)) => (None, Value::Text(label.clone())),
            (TotalFn::Custom, _) => (c.total_formula.clone(), Value::Empty),
            (f, _) => (f.code().map(|n| format!("SUBTOTAL({n},{})", self.column_ref(j))), Value::Empty),
        }
    }

    /// Follow rows or columns inserted or deleted; false when the whole
    /// table was deleted.
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) -> bool {
        let (lo, hi) = if rows { (self.range.start.row, self.range.end.row) } else { (self.range.start.col, self.range.end.col) };
        let max = if rows { MAX_ROWS } else { MAX_COLS } - 1;
        let (nlo, nhi) = if insert {
            if at <= lo {
                ((lo + count).min(max), (hi + count).min(max))
            } else if at <= hi {
                if !rows {
                    for k in 0..count {
                        let name = self.fresh_column();
                        let i = (at - lo + k) as usize;
                        self.columns.insert(i.min(self.columns.len()), TableColumn { name, ..TableColumn::default() });
                    }
                }
                (lo, (hi + count).min(max))
            } else {
                return true;
            }
        } else {
            let end = at + count;
            if at <= lo && end > hi {
                return false;
            }
            let gone = at.max(lo)..end.min(hi + 1);
            if rows {
                if self.header_row && gone.contains(&lo) {
                    self.header_row = false;
                }
                if self.totals_row && gone.contains(&hi) {
                    self.totals_row = false;
                }
            } else if !gone.is_empty() {
                self.columns.drain((gone.start - lo) as usize..((gone.end - lo) as usize).min(self.columns.len()));
            }
            let nlo = if lo < at { lo } else if lo < end { at } else { lo - count };
            let nhi = if hi < at { hi } else if hi < end { at - 1 } else { hi - count };
            (nlo, nhi)
        };
        if rows {
            self.range.start.row = nlo;
            self.range.end.row = nhi;
        } else {
            self.range.start.col = nlo;
            self.range.end.col = nhi;
        }
        true
    }
}

impl SheetTables {
    /// The table a cell is in.
    pub fn at(&self, c: CellRef) -> Option<usize> {
        self.tables.iter().position(|t| t.range.contains(c))
    }
}

/// Ranges grow and shrink with inserted and deleted rows and columns, and
/// calculated column and custom total formulas are rewritten.
impl SheetPart for SheetTables {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        self.tables.retain_mut(|t| t.shift(rows, at, count, insert));
    }

    fn rewrite(&mut self, home: &str, edit: &Edit) {
        for t in &mut self.tables {
            for c in &mut t.columns {
                for f in [&mut c.formula, &mut c.total_formula].into_iter().flatten() {
                    if let Some(new) = rewrite(f, home, edit) {
                        *f = new;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ styles

/// The three families of built-in styles and how many each has, as in
/// Excel's gallery.
pub const FAMILIES: [(&str, u32); 3] = [("Light", 21), ("Medium", 28), ("Dark", 11)];

/// Every built-in style's name, in the gallery's order.
pub fn style_names() -> Vec<String> {
    FAMILIES.iter().flat_map(|(f, n)| (1..=*n).map(move |i| format!("TableStyle{f}{i}"))).collect()
}

/// How a style draws a table, worked out from the Office theme's colours.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Look {
    pub header_fill: Option<Rgb>,
    pub header_text: Option<Rgb>,
    /// Every data row's fill.
    pub body_fill: Option<Rgb>,
    pub body_text: Option<Rgb>,
    /// The fill of every other row (or column), starting with the first.
    pub band_fill: Option<Rgb>,
    pub total_fill: Option<Rgb>,
    pub total_text: Option<Rgb>,
}

/// The Office theme: dark 1, then accents 1 to 6.
const THEME: [Rgb; 7] = [0x000000, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47];
const WHITE: Rgb = 0xFFFFFF;
const BLACK: Rgb = 0x000000;

/// A colour lightened toward white by `t` (0 to 1).
fn tint(c: Rgb, t: f32) -> Rgb {
    let ch = |s: u32| {
        let v = ((c >> s) & 0xFF) as f32;
        ((v + (255.0 - v) * t).round() as u32).min(255) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// A colour darkened toward black by `s` (0 to 1).
fn shade(c: Rgb, s: f32) -> Rgb {
    let ch = |k: u32| ((((c >> k) & 0xFF) as f32 * (1.0 - s)).round() as u32) << k;
    ch(16) | ch(8) | ch(0)
}

/// The look of a built-in style, None for no style (or one not built in).
pub fn look(style: &str) -> Option<Look> {
    let rest = style.strip_prefix("TableStyle")?;
    let (family, n) = FAMILIES.iter().find_map(|(f, max)| {
        let n: u32 = rest.strip_prefix(f)?.parse().ok()?;
        (1..=*max).contains(&n).then_some((*f, n))
    })?;
    let i = ((n - 1) % 7) as usize;
    let base = THEME[i];
    // Black's light shade is a grey, as in Excel's first column of styles.
    let light = |t: f32| if i == 0 { tint(base, t + 0.05) } else { tint(base, t) };
    let strong = Look { header_fill: Some(base), header_text: Some(WHITE), ..Look::default() };
    Some(match (family, (n - 1) / 7) {
        ("Light", 0) => {
            // Light 2 to 7 write their text in a darker shade of the accent.
            let text = (i > 0).then(|| shade(base, 0.25));
            Look { band_fill: Some(light(0.8)), header_text: text, body_text: text, total_text: text, ..Look::default() }
        }
        ("Light", 1) => Look { band_fill: Some(light(0.9)), ..strong },
        ("Light", _) => Look { band_fill: Some(light(0.8)), ..Look::default() },
        ("Medium", 0) => Look { band_fill: Some(light(0.8)), ..strong },
        ("Medium", 1) => Look { body_fill: Some(light(0.8)), band_fill: Some(light(0.6)), ..strong },
        ("Medium", 2) => Look { header_fill: Some(BLACK), band_fill: Some(light(0.8)), ..strong },
        ("Medium", _) => Look { header_fill: Some(light(0.6)), body_fill: Some(light(0.8)), band_fill: Some(light(0.6)), ..Look::default() },
        ("Dark", 0) => {
            let body = if i == 0 { 0x737373 } else { base };
            Look {
                header_fill: Some(BLACK),
                header_text: Some(WHITE),
                body_fill: Some(body),
                body_text: Some(WHITE),
                band_fill: Some(shade(body, 0.25)),
                total_fill: Some(BLACK),
                total_text: Some(WHITE),
            }
        }
        _ => {
            // Dark 8 to 11: grey, then accents 1, 3 and 5.
            let base = THEME[[0, 1, 3, 5][(n - 8) as usize]];
            let light = |t: f32| if n == 8 { tint(base, t + 0.05) } else { tint(base, t) };
            Look {
                header_fill: Some(BLACK),
                header_text: Some(WHITE),
                body_fill: Some(light(0.8)),
                band_fill: Some(light(0.6)),
                ..Look::default()
            }
        }
    })
}

/// Fill in the banding and header look of the table a cell is in. The
/// cell's own fill and font colour win over the style's, as in Excel.
pub(crate) fn decorate(book: &Book, sheet: usize, c: CellRef, out: &mut Decoration) {
    let tables = &book.sheet(sheet).tables;
    let Some(t) = tables.at(c).map(|i| &tables.tables[i]) else { return };
    let look = look(&t.style).unwrap_or_default();
    let j = c.col - t.range.start.col;
    let last = t.range.end.col - t.range.start.col;
    let (fill, text, bold) = if t.header() == Some(c.row) {
        (look.header_fill, look.header_text, true)
    } else if t.totals() == Some(c.row) {
        (look.total_fill, look.total_text, true)
    } else {
        let k = c.row - t.data_rows().0;
        let band = (t.banded_rows && k.is_multiple_of(2)) || (t.banded_cols && j.is_multiple_of(2));
        let edge = (t.first_col && j == 0) || (t.last_col && j == last);
        let fill = if band { look.band_fill.or(look.body_fill) } else { look.body_fill };
        (if edge && look.header_fill.is_some() && look.body_text.is_some() { look.header_fill } else { fill }, look.body_text, edge)
    };
    let own = book.style_at(sheet, c);
    if own.fill.is_none() && fill.is_some() {
        out.fill = fill;
    }
    if own.color.is_none() && text.is_some() {
        out.color = text;
    }
    if bold && !own.bold {
        out.bold = Some(true);
    }
}

// ------------------------------------------------------------------- names

/// Whether `name` may name a table: Excel's rules for names, and not taken
/// by another table (other than `except`, sheet and index) or a defined name.
pub fn check_name(book: &Book, name: &str, except: Option<(usize, usize)>) -> Result<(), String> {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '\\');
    if !first_ok || !chars.all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
        return Err("A table name starts with a letter, underscore or backslash, and holds only letters, numbers, periods and underscores.".into());
    }
    if name.chars().count() > 255 {
        return Err("A table name can be at most 255 characters long.".into());
    }
    let upper = name.to_ascii_uppercase();
    let r1c1 = upper.strip_prefix('R').is_some_and(|r| {
        let r = r.trim_start_matches(|c: char| c.is_ascii_digit());
        r.is_empty() || r.strip_prefix('C').is_some_and(|c| c.chars().all(|d| d.is_ascii_digit()))
    }) || upper.strip_prefix('C').is_some_and(|c| c.chars().all(|d| d.is_ascii_digit()));
    if CellRef::parse(name).is_some() || r1c1 {
        return Err(format!("\"{name}\" looks like a cell reference, which a table name cannot be."));
    }
    let taken_by_table = book.sheets().iter().enumerate().any(|(s, sh)| {
        sh.tables.tables.iter().enumerate().any(|(i, t)| Some((s, i)) != except && t.name.eq_ignore_ascii_case(name))
    });
    if taken_by_table || book.names().iter().any(|n| n.name.eq_ignore_ascii_case(name)) {
        return Err(format!("There is already a table or name called \"{name}\"."));
    }
    Ok(())
}

/// The first of `Table1`, `Table2`... not taken.
pub fn fresh_name(book: &Book) -> String {
    (1..).map(|k| format!("Table{k}")).find(|n| check_name(book, n, None).is_ok()).unwrap_or_default()
}

fn blank(sheet: &Sheet, c: CellRef) -> bool {
    sheet.get(c).is_none_or(Cell::is_blank)
}

/// Formula source moved down by `dr` rows, as a calculated column fills.
fn shifted(src: &str, dr: i64) -> String {
    rewrite(src, "", &Edit::Shift { dr, dc: 0 }).unwrap_or_else(|| src.to_string())
}

// ------------------------------------------------------------------- edits

impl Book {
    /// The table a cell is in, by index on its sheet.
    pub fn table_at(&self, sheet: usize, c: CellRef) -> Option<usize> {
        self.sheet(sheet).tables.at(c)
    }

    /// A cell holding text, keeping its style.
    fn text_cell(&self, sheet: usize, c: CellRef, text: &str) -> Cell {
        Cell { value: Value::Text(text.to_string()), formula: None, rich: None, ..self.cell_or_blank(sheet, c) }
    }

    /// Put the header names into the header cells where they differ.
    fn write_headers(&mut self, sheet: usize, t: &Table) {
        let Some(row) = t.header() else { return };
        let cells: Vec<(CellRef, Option<Cell>)> = t
            .columns
            .iter()
            .enumerate()
            .map(|(j, col)| (CellRef::new(row, t.range.start.col + j as u32), &col.name))
            .filter(|(c, name)| !matches!(self.value(sheet, *c), Value::Text(s) if s.as_str() == name.as_str()) || self.sheet(sheet).get(*c).is_some_and(|x| x.formula.is_some()))
            .map(|(c, name)| (c, Some(self.text_cell(sheet, c, name))))
            .collect();
        self.exec_cells(sheet, cells);
    }

    /// Put each column's total into the totals row.
    fn write_totals(&mut self, sheet: usize, t: &Table) {
        let Some(row) = t.totals() else { return };
        let cells = (0..t.columns.len())
            .map(|j| {
                let c = CellRef::new(row, t.range.start.col + j as u32);
                let (formula, value) = t.total_cell(j);
                (c, Some(Cell { value, formula, rich: None, ..self.cell_or_blank(sheet, c) }))
            })
            .collect();
        self.exec_cells(sheet, cells);
    }

    /// Clear one row of a table's columns, keeping the cells' styles.
    fn clear_row(&mut self, sheet: usize, range: Range, row: u32) {
        let cells = (range.start.col..=range.end.col)
            .map(|col| {
                let c = CellRef::new(row, col);
                (c, Some(Cell { style: self.cell_or_blank(sheet, c).style, ..Cell::default() }))
            })
            .collect();
        self.exec_cells(sheet, cells);
    }

    /// Whether a row is empty across some columns.
    fn row_empty(&self, sheet: usize, row: u32, cols: (u32, u32)) -> bool {
        (cols.0..=cols.1).all(|col| blank(self.sheet(sheet), CellRef::new(row, col)))
    }

    /// Replace a table, as one recorded change that reparses every formula.
    fn put_table(&mut self, sheet: usize, idx: usize, t: Table) {
        self.exec_meta(sheet, |m| m.tables.tables[idx] = t);
    }

    /// Rewrite every formula in the workbook through `f` (sheet, cell, source):
    /// cells, defined names, and the formulas tables keep.
    fn rewrite_formulas(&mut self, f: &dyn Fn(usize, CellRef, &str) -> Option<String>) {
        let mut per_sheet: BTreeMap<usize, Vec<(CellRef, Option<Cell>)>> = BTreeMap::new();
        for (s, c, src) in self.all_formulas() {
            if let Some(new) = f(s, c, &src) {
                let cell = Cell { formula: Some(new), ..self.cell_or_blank(s, c) };
                per_sheet.entry(s).or_default().push((c, Some(cell)));
            }
        }
        for (s, cells) in per_sheet {
            self.exec_cells(s, cells);
        }
        let mut names = self.names().to_vec();
        for n in &mut names {
            if let Some(new) = f(n.scope.unwrap_or(0), CellRef::default(), &n.refers_to) {
                n.refers_to = new;
            }
        }
        self.exec_names(names);
        for s in 0..self.sheets().len() {
            self.exec_meta(s, |m| {
                for t in &mut m.tables.tables {
                    let first = CellRef::new(t.data_rows().0, t.range.start.col);
                    for c in &mut t.columns {
                        for src in [&mut c.formula, &mut c.total_formula].into_iter().flatten() {
                            if let Some(new) = f(s, first, src) {
                                *src = new;
                            }
                        }
                    }
                }
            });
        }
    }

    /// Format as Table: make the cells of `range` a table. With `headers`
    /// the first row holds the column names; without, a row is inserted
    /// above for them. Returns the new table's name.
    pub fn create_table(&mut self, sheet: usize, range: Range, headers: bool, style: &str) -> Result<String, String> {
        let sh = self.sheet(sheet);
        if sh.tables.tables.iter().any(|t| t.range.intersects(&range)) {
            return Err("A table cannot overlap another table.".into());
        }
        if sh.merges.iter().any(|m| m.intersects(&range)) {
            return Err("A table cannot contain merged cells. Unmerge them first.".into());
        }
        if range.is_whole_cols() || range.is_whole_rows() {
            return Err("A table cannot take whole rows or columns.".into());
        }
        let name = fresh_name(self);
        self.transaction(|b| {
            let mut range = range;
            if !headers {
                // Excel shifts the cells down for a header row: move them when
                // the row below is free, else insert a whole row.
                let below = range.end.row + 1;
                if below < MAX_ROWS && b.row_empty(sheet, below, (range.start.col, range.end.col)) {
                    b.cut_paste(sheet, range, CellRef::new(range.start.row + 1, range.start.col));
                } else {
                    b.insert_rows(sheet, range.start.row, 1);
                }
                range.end.row += 1;
            }
            if range.rows() == 1 {
                range.end.row += 1;
            }
            let mut t = Table { name: name.clone(), range, style: style.to_string(), ..Table::default() };
            for col in range.start.col..=range.end.col {
                let text = if headers { b.view(sheet, CellRef::new(range.start.row, col)).text } else { String::new() };
                let name = if text.trim().is_empty() { t.fresh_column() } else { t.unique_column(&text, None) };
                t.columns.push(TableColumn { name, ..TableColumn::default() });
            }
            b.write_headers(sheet, &t);
            b.exec_meta(sheet, |m| {
                // A sheet's filter cannot overlap a table: the table brings
                // its own buttons.
                if m.filter.as_ref().is_some_and(|f| f.range.intersects(&range)) {
                    m.filter = None;
                }
                m.tables.tables.push(t);
            });
            b.commit(true);
            Ok(name)
        })
    }

    /// Change how a table looks (style, banding, first and last column,
    /// filter buttons), one undo step.
    pub fn set_table_look(&mut self, sheet: usize, idx: usize, f: impl FnOnce(&mut Table)) {
        let mut t = self.sheet(sheet).tables.tables[idx].clone();
        f(&mut t);
        let keep = self.sheet(sheet).tables.tables[idx].clone();
        let t = Table { name: keep.name, range: keep.range, columns: keep.columns, header_row: keep.header_row, totals_row: keep.totals_row, ..t };
        self.edit_meta(sheet, |m| m.tables.tables[idx] = t);
    }

    /// Rename a table, and every reference to it.
    pub fn rename_table(&mut self, sheet: usize, idx: usize, name: &str) -> Result<(), String> {
        let name = name.trim();
        let old = self.sheet(sheet).tables.tables[idx].name.clone();
        if old == name {
            return Ok(());
        }
        check_name(self, name, Some((sheet, idx)))?;
        self.transaction(|b| {
            let new = name.to_string();
            b.exec_meta(sheet, |m| m.tables.tables[idx].name = new);
            b.rewrite_formulas(&|_, _, src| structured::rename_table(src, &old, name));
            b.commit(true);
        });
        Ok(())
    }

    /// Show or hide the totals row. Showing takes the row below the table,
    /// inserting one if it holds anything; the first column says "Total"
    /// and the last sums (or counts) when no totals were chosen before.
    pub fn set_table_totals_row(&mut self, sheet: usize, idx: usize, on: bool) {
        let mut t = self.sheet(sheet).tables.tables[idx].clone();
        if t.totals_row == on {
            return;
        }
        self.transaction(|b| {
            if on {
                let below = t.range.end.row + 1;
                if below >= MAX_ROWS {
                    return;
                }
                if !b.row_empty(sheet, below, (t.range.start.col, t.range.end.col)) {
                    b.insert_rows(sheet, below, 1);
                }
                t = b.sheet(sheet).tables.tables[idx].clone();
                t.range.end.row = below;
                t.totals_row = true;
                if t.columns.iter().all(|c| c.total == TotalFn::None && c.total_label.is_none()) {
                    let last = t.columns.len() - 1;
                    let data = t.data_range();
                    let col = data.start.col + last as u32;
                    let numeric = (data.start.row..=data.end.row).any(|r| matches!(b.value(sheet, CellRef::new(r, col)), Value::Number(_)));
                    t.columns[last].total = if numeric { TotalFn::Sum } else { TotalFn::Count };
                    if last > 0 {
                        t.columns[0].total_label = Some("Total".into());
                    }
                }
                b.write_totals(sheet, &t);
            } else {
                b.clear_row(sheet, t.range, t.range.end.row);
                t.range.end.row -= 1;
                t.totals_row = false;
            }
            b.put_table(sheet, idx, t);
            b.commit(true);
        });
    }

    /// Show or hide the header row. Hiding clears it; showing takes the row
    /// above, inserting one if it holds anything.
    pub fn set_table_header_row(&mut self, sheet: usize, idx: usize, on: bool) {
        let mut t = self.sheet(sheet).tables.tables[idx].clone();
        if t.header_row == on || (!on && t.range.rows() < 2 + u32::from(t.totals_row)) {
            return;
        }
        self.transaction(|b| {
            if on {
                let start = t.range.start.row;
                if start == 0 || !b.row_empty(sheet, start - 1, (t.range.start.col, t.range.end.col)) {
                    b.insert_rows(sheet, start, 1);
                    t = b.sheet(sheet).tables.tables[idx].clone();
                }
                t.range.start.row -= 1;
                t.header_row = true;
                b.write_headers(sheet, &t);
            } else {
                b.clear_row(sheet, t.range, t.range.start.row);
                t.range.start.row += 1;
                t.header_row = false;
            }
            b.put_table(sheet, idx, t);
            b.commit(true);
        });
    }

    /// Choose the function in column `col`'s total.
    pub fn set_table_total(&mut self, sheet: usize, idx: usize, col: usize, f: TotalFn) {
        let mut t = self.sheet(sheet).tables.tables[idx].clone();
        let Some(c) = t.columns.get_mut(col) else { return };
        c.total = f;
        c.total_label = None;
        self.transaction(|b| {
            b.write_totals(sheet, &t);
            b.put_table(sheet, idx, t);
            b.commit(true);
        });
    }

    /// Resize Table: the header row stays where it is and the new range must
    /// overlap the old one. Columns that join take their header cells'
    /// text as names; columns that leave are forgotten.
    pub fn resize_table(&mut self, sheet: usize, idx: usize, range: Range) -> Result<(), String> {
        let old = self.sheet(sheet).tables.tables[idx].clone();
        if range.start.row != old.range.start.row {
            return Err("The header row must stay in the same row, and the table must overlap its old range.".into());
        }
        if !range.intersects(&old.range) {
            return Err("The new range must overlap the table's old range.".into());
        }
        let sh = self.sheet(sheet);
        if sh.tables.tables.iter().enumerate().any(|(i, t)| i != idx && t.range.intersects(&range)) {
            return Err("A table cannot overlap another table.".into());
        }
        if sh.merges.iter().any(|m| m.intersects(&range)) {
            return Err("A table cannot contain merged cells.".into());
        }
        if range.rows() < 1 + u32::from(old.header_row) + u32::from(old.totals_row) {
            return Err("A table needs at least one row of data.".into());
        }
        self.transaction(|b| {
            if old.totals_row && old.range.end.row != range.end.row {
                b.clear_row(sheet, old.range, old.range.end.row);
            }
            let mut t = Table { range, columns: Vec::new(), ..old.clone() };
            for col in range.start.col..=range.end.col {
                if old.range.start.col <= col && col <= old.range.end.col {
                    t.columns.push(old.columns[(col - old.range.start.col) as usize].clone());
                    continue;
                }
                let text = if t.header_row { b.view(sheet, CellRef::new(range.start.row, col)).text } else { String::new() };
                let name = if text.trim().is_empty() { t.fresh_column() } else { t.unique_column(&text, None) };
                t.columns.push(TableColumn { name, ..TableColumn::default() });
            }
            b.write_headers(sheet, &t);
            b.write_totals(sheet, &t);
            b.put_table(sheet, idx, t);
            b.commit(true);
        });
        Ok(())
    }

    /// Convert to Range: the table goes, its look stays as the cells' own
    /// formatting, and references to it become plain A1 references.
    pub fn convert_table_to_range(&mut self, sheet: usize, idx: usize) {
        let t = self.sheet(sheet).tables.tables[idx].clone();
        let sheet_name = self.sheet(sheet).name.clone();
        self.transaction(|b| {
            let mut cells = Vec::new();
            for row in t.range.start.row..=t.range.end.row {
                for col in t.range.start.col..=t.range.end.col {
                    let c = CellRef::new(row, col);
                    let d = b.decoration(sheet, c);
                    if d.fill.is_none() && d.color.is_none() && d.bold.is_none() {
                        continue;
                    }
                    let mut cell = b.cell_or_blank(sheet, c);
                    cell.style = b.styles.derive(cell.style, &|s| {
                        s.fill = s.fill.or(d.fill);
                        s.color = s.color.or(d.color);
                        s.bold |= d.bold == Some(true);
                    });
                    cells.push((c, Some(cell)));
                }
            }
            b.exec_cells(sheet, cells);
            let table = t.clone();
            b.rewrite_formulas(&|s, c, src| structured::to_a1(src, s, c, sheet, &sheet_name, &table));
            b.exec_meta(sheet, |m| {
                m.tables.tables.remove(idx);
            });
            b.commit(true);
        });
    }
}

/// After rows or columns were inserted or deleted on a sheet, before the
/// step is committed: a column inserted inside a table has a name but an
/// empty header cell, which gets the name, as in Excel.
pub fn sync_headers(book: &mut Book, sheet: usize) {
    let tables = book.sheet(sheet).tables.tables.clone();
    for t in &tables {
        book.write_headers(sheet, t);
    }
}

/// After cells were typed (or pasted) on a sheet, before the step is
/// committed: tables grow to take an entry right below or right beside
/// them, a header typed over renames its column (and every reference to
/// it), and a formula typed into an empty column (or over a calculated
/// column's formula) fills the column. All of it is one undo step with the
/// typing, structural when any table changed.
pub fn after_entry(book: &mut Book, sheet: usize, typed: &[CellRef]) {
    book.transaction(|book| {
        // What was typed is calculated first, so a header typed as a formula
        // is named by its result.
        book.commit(false);
        follow_entry(book, sheet, typed);
    });
}

fn follow_entry(book: &mut Book, sheet: usize, typed: &[CellRef]) {
    let before = book.sheet(sheet).tables.clone();
    let mut tables = before.clone();
    let mut writes: BTreeMap<CellRef, Cell> = BTreeMap::new();
    let mut renames: Vec<(String, Range, String, String)> = Vec::new();
    let sh = book.sheet(sheet);
    let filled = |c: &CellRef| !blank(sh, *c);
    for ti in 0..tables.tables.len() {
        let others: Vec<Range> = tables.tables.iter().enumerate().filter(|(i, _)| *i != ti).map(|(_, t)| t.range).collect();
        let free = |c: CellRef| !others.iter().any(|r| r.contains(c));
        let t = &mut tables.tables[ti];
        // Auto-expansion: an entry right below, or right beside.
        loop {
            let (r, (_, data_end)) = (t.range, t.data_rows());
            let down = !t.totals_row
                && r.end.row + 1 < MAX_ROWS
                && typed.iter().any(|c| c.row == r.end.row + 1 && (r.start.col..=r.end.col).contains(&c.col) && filled(c) && free(*c));
            let right = r.end.col + 1 < MAX_COLS
                && typed.iter().any(|c| c.col == r.end.col + 1 && (r.start.row..=data_end).contains(&c.row) && filled(c) && free(*c));
            if !(down || right) {
                break;
            }
            if down {
                t.range.end.row += 1;
                let (first, _) = t.data_rows();
                let row = t.range.end.row;
                for (j, col) in t.columns.iter().enumerate() {
                    let c = CellRef::new(row, r.start.col + j as u32);
                    if let Some(f) = col.formula.as_ref().filter(|_| !typed.contains(&c) && !filled(&c)) {
                        let cell = Cell { formula: Some(shifted(f, i64::from(row) - i64::from(first))), ..book.cell_or_blank(sheet, c) };
                        writes.insert(c, cell);
                    }
                }
            }
            if right {
                t.range.end.col += 1;
                let col = t.range.end.col;
                let head = t.header().map(|h| CellRef::new(h, col));
                let text = head.map(|h| book.view(sheet, h).text).unwrap_or_default();
                let name = if text.trim().is_empty() { t.fresh_column() } else { t.unique_column(&text, None) };
                if let Some(h) = head.filter(|_| text != name) {
                    writes.insert(h, book.text_cell(sheet, h, &name));
                }
                t.columns.push(TableColumn { name, ..TableColumn::default() });
            }
        }
        // Header cells typed over rename their columns.
        if let Some(h) = t.header() {
            for c in typed.iter().filter(|c| c.row == h && (t.range.start.col..=t.range.end.col).contains(&c.col)) {
                let j = (c.col - t.range.start.col) as usize;
                let Some(old) = t.columns.get(j).map(|col| col.name.clone()) else { continue };
                let text = book.view(sheet, *c).text;
                let name = if text.trim().is_empty() { format!("Column{}", j + 1) } else { text.clone() };
                let name = t.unique_column(&name, Some(j));
                if text != name || !matches!(book.value(sheet, *c), Value::Text(_)) {
                    writes.insert(*c, book.text_cell(sheet, *c, &name));
                }
                if old != name {
                    renames.push((t.name.clone(), t.range, old, name.clone()));
                    t.columns[j].name = name;
                }
            }
        }
        // Calculated columns.
        let (first, last) = t.data_rows();
        for c in typed.iter().filter(|c| (first..=last).contains(&c.row) && (t.range.start.col..=t.range.end.col).contains(&c.col)) {
            let Some(f) = sh.get(*c).and_then(|x| x.formula.clone()) else { continue };
            let j = (c.col - t.range.start.col) as usize;
            let at_first = shifted(&f, i64::from(first) - i64::from(c.row));
            let rows = (first..=last).filter(|r| *r != c.row);
            let empty = rows.clone().map(|r| CellRef::new(r, c.col)).all(|o| !filled(&o) && !typed.contains(&o));
            let matching = t.columns[j].formula.as_ref().is_some_and(|old| {
                rows.clone().all(|r| sh.get(CellRef::new(r, c.col)).and_then(|x| x.formula.as_deref()) == Some(&shifted(old, i64::from(r) - i64::from(first))))
            });
            let same = t.columns[j].formula.as_deref() == Some(at_first.as_str());
            if !(empty || matching) || (same && !empty) {
                continue;
            }
            for r in rows {
                let o = CellRef::new(r, c.col);
                let cell = Cell { formula: Some(shifted(&at_first, i64::from(r) - i64::from(first))), value: Value::Empty, rich: None, ..book.cell_or_blank(sheet, o) };
                writes.insert(o, cell);
            }
            t.columns[j].formula = Some(at_first);
        }
    }
    if tables == before && writes.is_empty() {
        return;
    }
    book.exec_cells(sheet, writes.into_iter().map(|(c, cell)| (c, Some(cell))).collect());
    book.exec_meta(sheet, |m| m.tables = tables);
    for (table, range, old, new) in renames {
        book.rewrite_formulas(&|s, c, src| structured::rename_column(src, &table, s == sheet && range.contains(c), &old, &new));
    }
    book.commit(true);
}

// -------------------------------------------------------------------- xlsx

/// Read the tables a worksheet part points at, and write references to a
/// table's own row the short way Excel shows them (`Table1[@Amount]`).
pub(crate) fn read_xlsx(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    let mut ids = Vec::new();
    walk(src.xml, |ev| {
        if let Ev::Empty("tablePart", a) | Ev::Start("tablePart", a) = ev
            && let Some(id) = a.get("id")
        {
            ids.push(id.to_string());
        }
        Ok(())
    })?;
    if ids.is_empty() {
        return Ok(());
    }
    let rels = src.rels();
    for id in ids {
        let Some((_, part)) = rels.get(&id).filter(|(kind, _)| kind == "table") else { continue };
        let Some(xml) = src.part(part) else { continue };
        let Ok(root) = tree(&xml) else { continue };
        let Some(range) = root.attr("ref").and_then(Range::parse) else { continue };
        let name = root.attr("displayName").or(root.attr("name")).unwrap_or_default().to_string();
        let style = root.child("tableStyleInfo");
        let flag = |k: &str| style.and_then(|s| s.attr(k)).is_some_and(|v| v == "1" || v == "true");
        let mut t = Table {
            name,
            range,
            header_row: root.attr("headerRowCount") != Some("0"),
            totals_row: root.attr("totalsRowCount").is_some_and(|n| n != "0"),
            style: style.and_then(|s| s.attr("name")).unwrap_or_default().to_string(),
            banded_rows: flag("showRowStripes"),
            banded_cols: flag("showColumnStripes"),
            first_col: flag("showFirstColumn"),
            last_col: flag("showLastColumn"),
            filter_button: root.child("autoFilter").is_some(),
            columns: Vec::new(),
        };
        let text = |n: &crate::io::xml::Node, k: &str| n.child(k).map(|f| f.text.trim().replace("_xlfn.", ""));
        for c in root.child("tableColumns").into_iter().flat_map(|n| n.all("tableColumn")) {
            t.columns.push(TableColumn {
                name: c.attr("name").unwrap_or_default().to_string(),
                formula: text(c, "calculatedColumnFormula").map(|f| structured::short_form(&f).unwrap_or(f)),
                total: TotalFn::from_xml(c.attr("totalsRowFunction").unwrap_or_default()),
                total_label: c.attr("totalsRowLabel").map(str::to_string),
                total_formula: text(c, "totalsRowFormula"),
            });
        }
        let width = (range.end.col - range.start.col + 1) as usize;
        while t.columns.len() < width {
            let name = t.fresh_column();
            t.columns.push(TableColumn { name, ..TableColumn::default() });
        }
        t.columns.truncate(width);
        let formulas: Vec<(CellRef, String)> = sheet
            .cells_in_columns(range)
            .filter_map(|(c, cell)| Some((c, structured::short_form(cell.formula.as_deref()?)?)))
            .collect();
        for (c, f) in formulas {
            if let Some(cell) = sheet.get_mut(c) {
                cell.formula = Some(f);
            }
        }
        sheet.tables.tables.push(t);
    }
    Ok(())
}

/// Nothing to do while the worksheet is written: rust_xlsxwriter's tables
/// rewrite the header and total cells without their formats, so the tables
/// are added to the finished archive by [`patch_xlsx`] instead.
pub(crate) fn write_xlsx(_sheet: &Sheet, _ws: &mut Worksheet) -> Result<(), XlsxError> {
    Ok(())
}

/// Whether [`patch_xlsx`] has anything to add.
pub fn wants_patch(book: &Book) -> bool {
    book.sheets().iter().any(|s| !s.tables.tables.is_empty() || s.all_cells().any(|(_, c)| c.formula.as_deref().is_some_and(|f| f.contains('['))))
}

fn unesc(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The worksheet parts in sheet order, from the workbook part and its
/// relationships.
fn sheet_parts(files: &[(String, Vec<u8>)]) -> Vec<String> {
    let get = |name: &str| files.iter().find(|(n, _)| n == name).map(|(_, d)| String::from_utf8_lossy(d).into_owned());
    let (Some(wb), Some(rels)) = (get("xl/workbook.xml"), get("xl/_rels/workbook.xml.rels")) else { return Vec::new() };
    let (Ok(wb), Ok(rels)) = (tree(&wb), tree(&rels)) else { return Vec::new() };
    let targets: BTreeMap<&str, &str> = rels.all("Relationship").filter_map(|r| Some((r.attr("Id")?, r.attr("Target")?))).collect();
    wb.child("sheets")
        .into_iter()
        .flat_map(|s| s.all("sheet"))
        .filter_map(|s| targets.get(s.attr("id")?).map(|t| crate::io::parts::resolve("xl", t)))
        .collect()
}

/// One table's part.
fn table_xml(t: &Table, id: usize) -> String {
    let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    x.push_str(&format!(
        "<table xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" id=\"{id}\" name=\"{n}\" displayName=\"{n}\" ref=\"{r}\"",
        n = esc(&t.name),
        r = t.range.a1()
    ));
    if !t.header_row {
        x.push_str(" headerRowCount=\"0\"");
    }
    x.push_str(if t.totals_row { " totalsRowCount=\"1\">" } else { " totalsRowShown=\"0\">" });
    if t.header_row && t.filter_button {
        x.push_str(&format!("<autoFilter ref=\"{}\"/>", t.filter_range().a1()));
    }
    x.push_str(&format!("<tableColumns count=\"{}\">", t.columns.len()));
    for (i, c) in t.columns.iter().enumerate() {
        x.push_str(&format!("<tableColumn id=\"{}\" name=\"{}\"", i + 1, esc(&c.name)));
        if let Some(label) = &c.total_label {
            x.push_str(&format!(" totalsRowLabel=\"{}\"", esc(label)));
        }
        if c.total != TotalFn::None {
            x.push_str(&format!(" totalsRowFunction=\"{}\"", c.total.xml()));
        }
        let calc = c.formula.as_ref().map(|f| structured::file_form(f, Some(&t.name)).unwrap_or_else(|| f.clone()));
        let custom = c.total_formula.as_ref().filter(|_| c.total == TotalFn::Custom);
        if calc.is_none() && custom.is_none() {
            x.push_str("/>");
            continue;
        }
        x.push('>');
        if let Some(f) = calc {
            x.push_str(&format!("<calculatedColumnFormula>{}</calculatedColumnFormula>", esc(&f)));
        }
        if let Some(f) = custom {
            x.push_str(&format!("<totalsRowFormula>{}</totalsRowFormula>", esc(f)));
        }
        x.push_str("</tableColumn>");
    }
    x.push_str("</tableColumns>");
    let bit = |b: bool| u8::from(b);
    let name = if t.style.is_empty() { String::new() } else { format!(" name=\"{}\"", esc(&t.style)) };
    x.push_str(&format!(
        "<tableStyleInfo{name} showFirstColumn=\"{}\" showLastColumn=\"{}\" showRowStripes=\"{}\" showColumnStripes=\"{}\"/>",
        bit(t.first_col),
        bit(t.last_col),
        bit(t.banded_rows),
        bit(t.banded_cols)
    ));
    x.push_str("</table>");
    x
}

/// Cell formulas in a worksheet part written the way the file format keeps
/// structured references: table named, own row as `[#This Row]`.
fn patch_formulas(xml: &str, sheet: &Sheet) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    let mut cell = CellRef::default();
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(after) = rest.strip_prefix("<c ")
            && let Some(r) = after.split("r=\"").nth(1).and_then(|s| s.split('"').next())
        {
            cell = CellRef::parse(r).unwrap_or(cell);
        }
        let open = rest.starts_with("<f>") || rest.starts_with("<f ");
        let (Some(gt), true) = (rest.find('>'), open) else {
            let end = rest[1..].find('<').map_or(rest.len(), |k| k + 1);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        };
        let Some(close) = rest.find("</f>").filter(|_| !rest[..gt].ends_with('/')) else {
            out.push_str(&rest[..=gt]);
            rest = &rest[gt + 1..];
            continue;
        };
        let src = unesc(&rest[gt + 1..close]);
        let home = sheet.tables.at(cell).map(|i| sheet.tables.tables[i].name.as_str());
        let new = structured::file_form(&src, home).unwrap_or(src);
        out.push_str(&rest[..=gt]);
        out.push_str(&esc(&new));
        out.push_str("</f>");
        rest = &rest[close + 4..];
    }
    out.push_str(rest);
    out
}

/// Add the table parts to the archive rust_xlsxwriter wrote: each table's
/// part, its relationship from the worksheet, the worksheet's
/// `<tableParts>`, the content type, and structured references in cell
/// formulas as the file format keeps them.
pub fn patch_xlsx(book: &Book, files: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let parts = sheet_parts(files);
    let mut next = 1;
    let mut types = String::new();
    for (sheet, path) in book.sheets().iter().zip(parts) {
        let Some(k) = files.iter().position(|(n, _)| *n == path) else { continue };
        let mut xml = patch_formulas(&String::from_utf8_lossy(&files[k].1), sheet);
        if sheet.tables.tables.is_empty() {
            files[k].1 = xml.into_bytes();
            continue;
        }
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", &path));
        let rels_path = format!("{dir}/_rels/{file}.rels");
        let mut rels = files
            .iter()
            .find(|(n, _)| *n == rels_path)
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .unwrap_or_else(|| {
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".into()
            });
        let mut list = String::new();
        for t in &sheet.tables.tables {
            while files.iter().any(|(n, _)| *n == format!("xl/tables/table{next}.xml")) {
                next += 1;
            }
            let id = format!("rIdTable{next}");
            rels = rels.replacen(
                "</Relationships>",
                &format!("<Relationship Id=\"{id}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/table\" Target=\"../tables/table{next}.xml\"/></Relationships>"),
                1,
            );
            list.push_str(&format!("<tablePart r:id=\"{id}\"/>"));
            types.push_str(&format!(
                "<Override PartName=\"/xl/tables/table{next}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml\"/>"
            ));
            files.push((format!("xl/tables/table{next}.xml"), table_xml(t, next).into_bytes()));
            next += 1;
        }
        let parts = format!("<tableParts count=\"{}\">{list}</tableParts>", sheet.tables.tables.len());
        let at = xml.find("<extLst").or_else(|| xml.rfind("</worksheet>")).ok_or("A worksheet part has no end.")?;
        xml.insert_str(at, &parts);
        if !xml.contains("xmlns:r=") {
            xml = xml.replacen("<worksheet ", "<worksheet xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" ", 1);
        }
        files[k].1 = xml.into_bytes();
        match files.iter_mut().find(|(n, _)| *n == rels_path) {
            Some(f) => f.1 = rels.into_bytes(),
            None => files.push((rels_path, rels.into_bytes())),
        }
    }
    if !types.is_empty()
        && let Some(f) = files.iter_mut().find(|(n, _)| n == "[Content_Types].xml")
    {
        f.1 = String::from_utf8_lossy(&f.1).replacen("</Types>", &format!("{types}</Types>"), 1).into_bytes();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::CellError;

    fn at(s: &str) -> CellRef {
        CellRef::parse(s).unwrap()
    }

    fn rng(s: &str) -> Range {
        Range::parse(s).unwrap()
    }

    fn val(b: &Book, s: &str) -> Value {
        b.value(0, at(s)).clone()
    }

    /// Typing as the hook in `edit.rs` will do it: the entry and what the
    /// tables make of it, one undo step.
    fn typed(b: &mut Book, cell: &str, text: &str) {
        b.transaction(|b| {
            b.set_input(0, at(cell), text).unwrap();
            after_entry(b, 0, &[at(cell)]);
        });
    }

    /// Region, Amount, Qty in A1:C4.
    fn sample() -> Book {
        let mut b = Book::new();
        let rows = [["Region", "Amount", "Qty"], ["North", "10", "1"], ["South", "20", "2"], ["East", "30", "3"]];
        let rows: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect();
        b.set_inputs(0, at("A1"), &rows).unwrap();
        b.create_table(0, rng("A1:C4"), true, DEFAULT_STYLE).unwrap();
        b
    }

    #[test]
    fn creating_a_table_names_it_and_its_columns() {
        let mut b = sample();
        let t = &b.sheet(0).tables.tables[0];
        assert_eq!(t.name, "Table1");
        assert_eq!(t.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Region", "Amount", "Qty"]);
        assert_eq!(b.table_at(0, at("B3")), Some(0));
        assert!(b.create_table(0, rng("B2:D5"), true, DEFAULT_STYLE).is_err(), "no overlap");
        // Without headers a row goes in above for them.
        b.set_input(0, at("F1"), "5").unwrap();
        b.set_input(0, at("F2"), "6").unwrap();
        assert_eq!(b.create_table(0, rng("F1:F2"), false, "").unwrap(), "Table2");
        assert_eq!(val(&b, "F1"), Value::Text("Column1".into()));
        assert_eq!(val(&b, "F2"), Value::Number(5.0));
        assert_eq!(b.sheet(0).tables.tables[1].range, rng("F1:F3"));
        assert!(b.undo());
        assert_eq!(b.sheet(0).tables.tables.len(), 1);
        assert_eq!(val(&b, "F1"), Value::Number(5.0));
    }

    #[test]
    fn structured_references_resolve_in_every_form() {
        let mut b = sample();
        for (cell, f, want) in [
            ("E1", "=SUM(Table1[Amount])", 60.0),
            ("E2", "=ROWS(Table1[#All])", 4.0),
            ("E3", "=ROWS(Table1[#Data])", 3.0),
            ("E4", "=COUNTA(Table1[[#Headers],[Amount]:[Qty]])", 2.0),
            ("E5", "=SUM(Table1[[Amount]:[Qty]])", 66.0),
            ("E6", "=ROWS(Table1)", 3.0),
            ("E7", "=SUM(Table1[[#Headers],[#Data],[Qty]])", 6.0),
        ] {
            b.set_input(0, at(cell), f).unwrap();
            assert_eq!(val(&b, cell), Value::Number(want), "{f}");
        }
        b.set_input(0, at("E8"), "=Table1[#Totals]").unwrap();
        assert_eq!(val(&b, "E8"), Value::Error(CellError::Ref), "no totals row");
        b.set_input(0, at("E9"), "=Table1[Nope]").unwrap();
        assert_eq!(val(&b, "E9"), Value::Error(CellError::Ref));
        b.set_input(0, at("E10"), "=Nowhere[Amount]").unwrap();
        assert_eq!(val(&b, "E10"), Value::Error(CellError::Name));
        // The own row, from beside the table and from another sheet.
        b.set_input(0, at("F3"), "=Table1[@Amount]*2").unwrap();
        assert_eq!(val(&b, "F3"), Value::Number(40.0));
        b.set_input(0, at("F9"), "=Table1[@Amount]").unwrap();
        assert_eq!(val(&b, "F9"), Value::Error(CellError::Value), "no row of the table");
        b.set_input(0, at("G2"), "=Table1[[#This Row],[Qty]]").unwrap();
        assert_eq!(val(&b, "G2"), Value::Number(1.0));
    }

    #[test]
    fn a_formula_typed_in_an_empty_column_fills_it() {
        let mut b = sample();
        // Typing right beside the table adds a column.
        typed(&mut b, "D1", "Total");
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("A1:D4"));
        typed(&mut b, "D2", "=Table1[@Amount]*Table1[@Qty]");
        assert_eq!(val(&b, "D3"), Value::Number(40.0));
        assert_eq!(val(&b, "D4"), Value::Number(90.0));
        assert_eq!(b.sheet(0).tables.tables[0].columns[3].formula.as_deref(), Some("Table1[@Amount]*Table1[@Qty]"));
        assert!(b.undo());
        assert_eq!(val(&b, "D3"), Value::Empty, "one step");
        assert!(b.redo());
        // A new row below takes the calculated column.
        typed(&mut b, "A5", "West");
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("A1:D5"));
        b.set_input(0, at("B5"), "5").unwrap();
        b.set_input(0, at("C5"), "2").unwrap();
        assert_eq!(val(&b, "D5"), Value::Number(10.0));
        b.set_input(0, at("F1"), "=SUM(Table1[Total])").unwrap();
        assert_eq!(val(&b, "F1"), Value::Number(150.0));
        // Relative A1 references fill down as they would by hand.
        typed(&mut b, "E1", "Twice");
        typed(&mut b, "E3", "=B3*2");
        assert_eq!(b.sheet(0).get(at("E5")).and_then(|c| c.formula.clone()).as_deref(), Some("B5*2"));
        assert_eq!(b.sheet(0).tables.tables[0].columns[4].formula.as_deref(), Some("B2*2"));
    }

    #[test]
    fn bare_references_mean_the_table_the_formula_is_in() {
        let mut b = sample();
        let expr = structured::resolve("[@Amount]", 0, b.sheets()).unwrap();
        let mut seen = Vec::new();
        expr.refs(&mut seen);
        assert_eq!(seen, [(0, rng("B1:B4"))]);
        typed(&mut b, "D1", "Double");
        // The bare form needs the lexer's `[` branch; written out it is the
        // same table.
        typed(&mut b, "D2", "=Table1[@Amount]*2");
        assert_eq!(val(&b, "D4"), Value::Number(60.0));
    }

    #[test]
    fn renaming_follows_into_formulas() {
        let mut b = sample();
        b.set_input(0, at("E1"), "=SUM(Table1[Amount])").unwrap();
        b.rename_table(0, 0, "Sales").unwrap();
        assert_eq!(b.sheet(0).get(at("E1")).and_then(|c| c.formula.clone()).as_deref(), Some("SUM(Sales[Amount])"));
        assert_eq!(val(&b, "E1"), Value::Number(60.0));
        assert!(b.rename_table(0, 0, "A1").is_err());
        assert!(b.rename_table(0, 0, "R1C1").is_err());
        assert!(b.rename_table(0, 0, "1st").is_err());
        typed(&mut b, "B1", "Net Amount");
        assert_eq!(b.sheet(0).get(at("E1")).and_then(|c| c.formula.clone()).as_deref(), Some("SUM(Sales[Net Amount])"));
        assert_eq!(val(&b, "E1"), Value::Number(60.0));
        // A duplicate header is made unique, as Excel does.
        typed(&mut b, "C1", "region");
        assert_eq!(val(&b, "C1"), Value::Text("region2".into()));
        assert!(b.undo());
        assert_eq!(val(&b, "C1"), Value::Text("Qty".into()));
    }

    #[test]
    fn references_follow_inserted_and_deleted_rows_and_columns() {
        let mut b = sample();
        b.set_input(0, at("F1"), "=SUM(Table1[Qty])").unwrap();
        b.insert_rows(0, 2, 1);
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("A1:C5"));
        b.set_input(0, at("C3"), "4").unwrap();
        assert_eq!(val(&b, "F1"), Value::Number(10.0));
        b.insert_cols(0, 0, 1);
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("B1:D5"));
        assert_eq!(val(&b, "G1"), Value::Number(10.0));
        b.transaction(|b| {
            b.insert_cols(0, 2, 1);
            // As the hook in `structure.rs` will do it.
            sync_headers(b, 0);
        });
        assert_eq!(b.sheet(0).tables.tables[0].columns[1].name, "Column1");
        assert_eq!(val(&b, "C1"), Value::Text("Column1".into()));
        b.delete_cols(0, 4, 1);
        assert_eq!(b.sheet(0).tables.tables[0].columns.len(), 3);
        assert_eq!(val(&b, "G1"), Value::Error(CellError::Ref), "its column went");
        b.delete_rows(0, 0, 10);
        assert!(b.sheet(0).tables.tables.is_empty());
    }

    #[test]
    fn totals_row_writes_subtotals() {
        let mut b = sample();
        // Put there, not typed: typing it would grow the table.
        b.edit_cells(0, vec![(at("A5"), Some(Cell { value: Value::Text("note".into()), ..Cell::default() }))]);
        b.set_table_totals_row(0, 0, true);
        let t = b.sheet(0).tables.tables[0].clone();
        assert_eq!(t.range, rng("A1:C5"), "a row went in, for the note below");
        assert_eq!(val(&b, "A6"), Value::Text("note".into()));
        assert_eq!(val(&b, "A5"), Value::Text("Total".into()));
        assert_eq!(b.sheet(0).get(at("C5")).and_then(|c| c.formula.clone()).as_deref(), Some("SUBTOTAL(109,Table1[Qty])"));
        assert_eq!(val(&b, "C5"), Value::Number(6.0));
        b.set_table_total(0, 0, 1, TotalFn::Average);
        assert_eq!(val(&b, "B5"), Value::Number(20.0));
        b.set_input(0, at("E1"), "=Table1[[#Totals],[Amount]]").unwrap();
        assert_eq!(val(&b, "E1"), Value::Number(20.0));
        // Typing below a table with totals does not grow it.
        typed(&mut b, "B6", "1");
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("A1:C5"));
        b.set_table_totals_row(0, 0, false);
        assert_eq!(val(&b, "A5"), Value::Empty);
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("A1:C4"));
        assert_eq!(b.sheet(0).tables.tables[0].columns[1].total, TotalFn::Average, "remembered");
    }

    #[test]
    fn header_row_hides_and_comes_back() {
        let mut b = sample();
        b.set_table_header_row(0, 0, false);
        assert_eq!(val(&b, "A1"), Value::Empty);
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("A2:C4"));
        b.set_input(0, at("E1"), "=SUM(Table1[Amount])").unwrap();
        assert_eq!(val(&b, "E1"), Value::Number(60.0));
        b.set_table_header_row(0, 0, true);
        assert_eq!(val(&b, "B1"), Value::Text("Amount".into()));
        assert_eq!(b.sheet(0).tables.tables[0].range, rng("A1:C4"));
    }

    #[test]
    fn resize_and_convert_to_range() {
        let mut b = sample();
        b.set_input(0, at("D1"), "Extra").unwrap();
        assert!(b.resize_table(0, 0, rng("A2:D4")).is_err(), "header row stays");
        b.resize_table(0, 0, rng("A1:D5")).unwrap();
        let t = &b.sheet(0).tables.tables[0];
        assert_eq!(t.columns[3].name, "Extra");
        b.set_input(0, at("F1"), "=SUM(Table1[Amount])+Table1[@Qty]").unwrap();
        b.set_input(0, at("F3"), "=Table1[@Qty]").unwrap();
        b.convert_table_to_range(0, 0);
        assert!(b.sheet(0).tables.tables.is_empty());
        assert_eq!(b.sheet(0).get(at("F3")).and_then(|c| c.formula.clone()).as_deref(), Some("$C3"));
        assert_eq!(val(&b, "F3"), Value::Number(2.0));
        assert!(b.sheet(0).get(at("F1")).and_then(|c| c.formula.clone()).unwrap().starts_with("SUM($B$2:$B$5)"));
        // The banding stays as formatting.
        assert!(b.style_at(0, at("A1")).fill.is_some());
        assert!(b.style_at(0, at("A1")).bold);
    }

    #[test]
    fn banding_follows_the_style() {
        let mut b = sample();
        let d = |b: &Book, s: &str| b.decoration(0, at(s));
        assert_eq!(d(&b, "A1").fill, Some(0x4472C4));
        assert_eq!(d(&b, "A1").bold, Some(true));
        assert!(d(&b, "A2").fill.is_some());
        assert_eq!(d(&b, "A3").fill, None);
        assert_eq!(d(&b, "E1"), Decoration::default());
        b.set_table_look(0, 0, |t| {
            t.banded_rows = false;
            t.style = String::new();
        });
        assert_eq!(d(&b, "A2").fill, None);
        assert_eq!(d(&b, "A1").fill, None);
        assert_eq!(style_names().len(), 60);
        assert!(style_names().iter().all(|s| look(s).is_some()));
        assert!(look("TableStyleMedium29").is_none());
    }

    #[test]
    fn tables_round_trip_through_xlsx() {
        let mut b = sample();
        typed(&mut b, "D1", "Value");
        typed(&mut b, "D2", "=Table1[@Amount]*Table1[@Qty]");
        b.set_table_totals_row(0, 0, true);
        b.set_table_look(0, 0, |t| {
            t.style = "TableStyleDark3".into();
            t.first_col = true;
        });
        let other = b.add_sheet(1);
        b.set_input(other, at("A1"), "=SUM(Table1[Value])").unwrap();
        let dir = std::env::temp_dir().join(format!("aos-table-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tables.xlsx");
        crate::io::save(&b, &path, crate::io::FileFormat::Xlsx, 0).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let mut files = Vec::new();
        {
            let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
            for i in 0..z.len() {
                let mut f = z.by_index(i).unwrap();
                let mut data = Vec::new();
                std::io::Read::read_to_end(&mut f, &mut data).unwrap();
                files.push((f.name().unwrap().to_string(), data));
            }
        }
        // Until the writer calls `patch_xlsx` itself.
        if !files.iter().any(|(n, _)| n.starts_with("xl/tables/")) {
            patch_xlsx(&b, &mut files).unwrap();
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (n, d) in &files {
                w.start_file(n.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
                std::io::Write::write_all(&mut w, d).unwrap();
            }
            bytes = w.finish().unwrap().into_inner();
        }
        let get = |n: &str| files.iter().find(|(f, _)| f == n).map(|(_, d)| String::from_utf8_lossy(d).into_owned()).unwrap();
        let table = get("xl/tables/table1.xml");
        assert!(table.contains("displayName=\"Table1\" ref=\"A1:D5\" totalsRowCount=\"1\""), "{table}");
        assert!(table.contains("<calculatedColumnFormula>Table1[[#This Row],[Amount]]*Table1[[#This Row],[Qty]]</calculatedColumnFormula>"), "{table}");
        assert!(table.contains("totalsRowFunction=\"sum\""));
        assert!(table.contains("name=\"TableStyleDark3\" showFirstColumn=\"1\""));
        assert!(get("xl/worksheets/sheet1.xml").contains("<tableParts count=\"1\"><tablePart r:id=\"rIdTable1\"/></tableParts>"));
        assert!(get("[Content_Types].xml").contains("/xl/tables/table1.xml"));
        std::fs::write(&path, &bytes).unwrap();
        let back = crate::io::open(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let t = &back.sheet(0).tables.tables[0];
        let orig = &b.sheet(0).tables.tables[0];
        assert_eq!(t, orig);
        assert_eq!(back.sheet(0).get(at("D3")).and_then(|c| c.formula.clone()).as_deref(), Some("Table1[@Amount]*Table1[@Qty]"));
        assert_eq!(back.value(0, at("D3")), &Value::Number(40.0));
        assert_eq!(back.value(other, at("A1")), &Value::Number(140.0));
    }
}
