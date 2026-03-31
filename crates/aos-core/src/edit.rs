//! Edits to cell contents and looks: typing, clearing, styling, fill,
//! clipboard, sort, filter, find and replace, AutoSum and names.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, Clear, Clip, DefinedName, FindOptions};
use crate::formula::criteria::{has_wildcards, wild_find, wild_match};
use crate::formula::eval::{cmp_text, compare};
use crate::formula::rewrite::{adjust_for_copy, normalize};
use crate::input::{self, Entry};
use crate::numfmt;
use crate::sheet::{AutoFilter, Cell};
use crate::style::{Style, StyleId};
use crate::value::Value;

/// More cells than this in one styled block are styled through whole-column
/// or whole-row styles instead of one by one.
const STYLE_CELL_LIMIT: u64 = 2_000_000;

impl Book {
    /// What typing `text` into a cell makes of it, without changing anything:
    /// the new cell (keeping its style) and the number format typing it
    /// implies, if the cell is still in General.
    fn entry_cell(&self, sheet: usize, c: CellRef, text: &str, lenient: bool) -> Result<(Cell, Option<&'static str>), String> {
        let mut cell = self.cell_or_blank(sheet, c);
        let general = self.styles.get(cell.style).format_code().is_empty();
        let mut fmt = None;
        match input::parse_entry(text, self.date1904) {
            Entry::Clear => {
                cell.value = Value::Empty;
                cell.formula = None;
            }
            Entry::Formula(src) => match self.parse_formula(sheet, &src) {
                Ok(()) => {
                    let src = normalize(&src);
                    fmt = formula_format(&src);
                    cell.formula = Some(src);
                    cell.value = Value::Empty;
                }
                Err(_) if lenient => {
                    cell.formula = None;
                    cell.value = Value::Text(text.to_string());
                }
                Err(e) => return Err(e),
            },
            Entry::Value(v, f) => {
                fmt = f;
                cell.formula = None;
                cell.value = v;
            }
        }
        Ok((cell, fmt.filter(|_| general)))
    }

    /// Give a cell the number format its entry implied.
    fn with_format(&mut self, mut cell: Cell, fmt: Option<&'static str>) -> Cell {
        if let Some(f) = fmt {
            cell.style = self.styles.derive(cell.style, &|s| s.num_fmt = f.to_string());
        }
        cell
    }

    /// Typed entries for many cells as one undo step. Nothing changes if any
    /// entry is refused.
    fn write_entries(&mut self, sheet: usize, items: Vec<(CellRef, String)>, lenient: bool) -> Result<(), String> {
        let mut parsed = Vec::with_capacity(items.len());
        for (c, text) in items {
            // A locked cell on a protected sheet refuses typing (WP9).
            crate::protect::check_edit(self, sheet, c)?;
            let entry = self.entry_cell(sheet, c, &text, lenient)?;
            // Typing (not pasting) is checked against the cell's data
            // validation rule (WP1).
            if !lenient {
                crate::rules::validate(self, sheet, c, &entry.0)?;
            }
            parsed.push((c, entry));
        }
        let cells = parsed.into_iter().map(|(c, (cell, fmt))| (c, Some(self.with_format(cell, fmt)))).collect();
        self.exec_cells(sheet, cells);
        self.commit(false);
        Ok(())
    }

    /// Type into a cell, with Excel's rules for what the text means. A formula
    /// that does not parse is refused with a message and nothing changes.
    pub fn set_input(&mut self, sheet: usize, c: CellRef, text: &str) -> Result<(), String> {
        self.write_entries(sheet, vec![(c, text.to_string())], false)
    }

    /// Type a block of entries, row by row from `origin`, as one undo step.
    pub fn set_inputs(&mut self, sheet: usize, origin: CellRef, rows: &[Vec<String>]) -> Result<(), String> {
        let mut items = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (k, text) in row.iter().enumerate() {
                if let Some(c) = origin.offset(r as i64, k as i64) {
                    items.push((c, text.clone()));
                }
            }
        }
        self.write_entries(sheet, items, false)
    }

    /// Clear contents, formats or both.
    pub fn clear(&mut self, sheet: usize, ranges: &[Range], what: Clear) {
        let mut cells = Vec::new();
        for r in ranges {
            for (c, cell) in self.sheets[sheet].cells_in_columns(*r) {
                let after = match what {
                    Clear::All => None,
                    Clear::Contents => Some(Cell { style: cell.style, ..Cell::default() }),
                    Clear::Formats => Some(Cell { style: StyleId(0), ..cell.clone() }),
                };
                cells.push((c, after));
            }
        }
        self.exec_cells(sheet, cells);
        if what == Clear::All {
            // Clear All takes the notes, comments and links too.
            self.clear_attached(sheet, ranges);
        }
        if what != Clear::Contents {
            let ranges = ranges.to_vec();
            self.exec_meta(sheet, |m| {
                for r in &ranges {
                    if r.is_whole_cols() {
                        for c in r.start.col..=r.end.col {
                            m.col_styles.remove(&c);
                        }
                    }
                    if r.is_whole_rows() {
                        for row in r.start.row..=r.end.row {
                            m.row_styles.remove(&row);
                        }
                    }
                }
            });
        }
        self.commit(false);
    }

    /// Change the style of every cell in the ranges. Whole columns and rows
    /// get a column or row style, so formatting column A does not create a
    /// million cells.
    pub fn apply_style(&mut self, sheet: usize, ranges: &[Range], f: &dyn Fn(&mut Style)) {
        let mut cells = Vec::new();
        let mut col_updates = Vec::new();
        let mut row_updates = Vec::new();
        for r in ranges {
            let whole = r.is_whole_cols() || r.is_whole_rows() || r.area() > STYLE_CELL_LIMIT;
            if whole {
                for (c, cell) in self.sheets[sheet].cells_in_columns(*r) {
                    let id = self.styles.derive(cell.style, f);
                    cells.push((c, Some(Cell { style: id, ..cell.clone() })));
                }
                if r.is_whole_rows() {
                    for row in r.start.row..=r.end.row {
                        let cur = self.sheets[sheet].row_styles.get(&row).copied().unwrap_or_default();
                        row_updates.push((row, self.styles.derive(cur, f)));
                    }
                } else {
                    for col in r.start.col..=r.end.col {
                        let cur = self.sheets[sheet].col_styles.get(&col).copied().unwrap_or_default();
                        col_updates.push((col, self.styles.derive(cur, f)));
                    }
                }
            } else {
                for row in r.start.row..=r.end.row {
                    for col in r.start.col..=r.end.col {
                        let c = CellRef::new(row, col);
                        let cell = self.cell_or_blank(sheet, c);
                        let id = self.styles.derive(cell.style, f);
                        cells.push((c, Some(Cell { style: id, ..cell })));
                    }
                }
            }
        }
        self.exec_cells(sheet, cells);
        if !col_updates.is_empty() || !row_updates.is_empty() {
            self.exec_meta(sheet, |m| {
                for (c, id) in col_updates {
                    m.col_styles.insert(c, id);
                }
                for (r, id) in row_updates {
                    m.row_styles.insert(r, id);
                }
            });
        }
        self.commit(false);
    }

    /// Define (or redefine) a workbook-level name.
    pub fn define_name(&mut self, name: &str, refers_to: &str) -> Result<(), String> {
        let name = name.trim();
        let ok_chars = name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '\\')
            && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '\\');
        if !ok_chars || CellRef::parse(name).is_some() || name.eq_ignore_ascii_case("true") || name.eq_ignore_ascii_case("false") {
            return Err(format!("\"{name}\" is not a valid name."));
        }
        let refers = refers_to.trim().trim_start_matches('=').to_string();
        crate::formula::check(&refers)?;
        let mut names = self.names.clone();
        match names.iter_mut().find(|n| n.scope.is_none() && n.name.eq_ignore_ascii_case(name)) {
            Some(n) => n.refers_to = refers,
            None => names.push(DefinedName { name: name.to_string(), scope: None, refers_to: refers }),
        }
        self.exec_names(names);
        self.commit(true);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Fill

    /// The fill handle: extend `source` over `target` (which contains it and
    /// grows it in one direction), continuing series and shifting formulas.
    pub fn fill(&mut self, sheet: usize, source: Range, target: Range) {
        if !target.contains_range(&source) || target == source {
            return;
        }
        let vertical = target.rows() > source.rows();
        let backward = if vertical { target.start.row < source.start.row } else { target.start.col < source.start.col };
        let mut out = Vec::new();
        let mut pairs = Vec::new();
        let lines = if vertical { source.start.col..=source.end.col } else { source.start.row..=source.end.row };
        for line in lines {
            let k = if vertical { source.rows() } else { source.cols() } as i64;
            let at = |i: i64| -> CellRef {
                if vertical {
                    CellRef::new((source.start.row as i64 + i) as u32, line)
                } else {
                    CellRef::new(line, (source.start.col as i64 + i) as u32)
                }
            };
            let src_cells: Vec<Cell> = (0..k).map(|i| self.cell_or_blank(sheet, at(i))).collect();
            let series = Series::detect(&src_cells, |c| self.styles.get(c.style).format_code().to_string());
            let (first, last) = if vertical {
                (target.start.row as i64 - source.start.row as i64, target.end.row as i64 - source.start.row as i64)
            } else {
                (target.start.col as i64 - source.start.col as i64, target.end.col as i64 - source.start.col as i64)
            };
            let range: Box<dyn Iterator<Item = i64>> = if backward { Box::new((first..0).rev()) } else { Box::new(k..=last) };
            for i in range {
                let pos = at(i);
                let from = i.rem_euclid(k);
                let model = &src_cells[from as usize];
                let mut cell = Cell { style: model.style, ..Cell::default() };
                if let Some(f) = &model.formula {
                    let (dr, dc) = if vertical { (i - from, 0) } else { (0, i - from) };
                    cell.formula = Some(adjust_for_copy(f, dr, dc));
                } else {
                    cell.value = series.value_at(i, model);
                }
                pairs.push((at(from), pos));
                out.push((pos, Some(cell)));
            }
        }
        self.exec_cells(sheet, out);
        // Notes and links are filled with their cells, as Excel fills them.
        self.copy_attached(sheet, &pairs);
        self.commit(false);
    }

    // -----------------------------------------------------------------------
    // Clipboard

    /// Copy a range: Excel-compatible TSV of the shown text, plus the cells
    /// themselves for pasting with formulas and styles.
    pub fn copy(&self, sheet: usize, r: Range) -> Clip {
        let s = &self.sheets[sheet];
        let r = clip_to_used(s.used_range(), r);
        let mut tsv = String::new();
        for row in r.start.row..=r.end.row {
            let fields: Vec<String> =
                (r.start.col..=r.end.col).map(|col| tsv_field(&self.view(sheet, CellRef::new(row, col)).text, '\t')).collect();
            tsv.push_str(&fields.join("\t"));
            tsv.push_str("\r\n");
        }
        let cells = s
            .cells_in(r)
            .map(|(c, cell)| (c.row - r.start.row, c.col - r.start.col, cell.clone(), self.styles.get(cell.style).clone()))
            .collect();
        Clip { tsv, cells, origin: r }
    }

    /// Paste a clip with its top-left at `at`: formulas re-pointed by the
    /// distance moved, styles kept, blanks pasted as blanks.
    pub fn paste(&mut self, sheet: usize, at: CellRef, clip: &Clip) {
        let (dr, dc) = (at.row as i64 - clip.origin.start.row as i64, at.col as i64 - clip.origin.start.col as i64);
        let mut out = Vec::new();
        for r in 0..clip.origin.rows() {
            for c in 0..clip.origin.cols() {
                if let Some(pos) = at.offset(r as i64, c as i64) {
                    out.push((pos, None));
                }
            }
        }
        for (r, c, cell, style) in &clip.cells {
            let Some(pos) = at.offset(*r as i64, *c as i64) else { continue };
            let mut cell = cell.clone();
            cell.style = self.styles.intern(style.clone());
            if let Some(f) = &cell.formula {
                cell.formula = Some(adjust_for_copy(f, dr, dc));
            }
            let i = (*r * clip.origin.cols() + *c) as usize;
            out[i] = (pos, Some(cell));
        }
        out.retain(|(p, _)| p.row < MAX_ROWS && p.col < MAX_COLS);
        self.exec_cells(sheet, out);
        self.commit(false);
    }

    /// Paste text from the system clipboard: tab-separated rows, each field
    /// typed as if entered by hand. A formula that does not parse is kept as
    /// text rather than refused.
    pub fn paste_text(&mut self, sheet: usize, at: CellRef, tsv: &str) {
        let rows = parse_delimited(tsv, '\t');
        let mut items = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (k, text) in row.iter().enumerate() {
                if let Some(c) = at.offset(r as i64, k as i64) {
                    items.push((c, text.clone()));
                }
            }
        }
        // Lenient entry turns a formula that does not parse into text, so
        // nothing here can be refused.
        let _ = self.write_entries(sheet, items, true);
    }

    // -----------------------------------------------------------------------
    // Sort and filter

    /// Sort the rows of a range by keys (absolute column, ascending), Excel's
    /// way: stable, numbers before text before TRUE/FALSE before errors,
    /// text without regard to case, blanks last in both directions.
    pub fn sort(&mut self, sheet: usize, r: Range, keys: &[(u32, bool)], has_header: bool) {
        let s = &self.sheets[sheet];
        let r = clip_to_used(s.used_range(), r);
        let first = r.start.row + has_header as u32;
        if first > r.end.row || keys.is_empty() {
            return;
        }
        let rows: Vec<u32> = (first..=r.end.row).collect();
        let mut order = rows.clone();
        order.sort_by(|&a, &b| {
            for &(col, asc) in keys {
                let (va, vb) = (s.value(CellRef::new(a, col)), s.value(CellRef::new(b, col)));
                let o = sort_cmp(va, vb, asc);
                if o != Ordering::Equal {
                    return o;
                }
            }
            Ordering::Equal
        });
        let mut out = Vec::new();
        for (i, &src_row) in order.iter().enumerate() {
            let dst_row = rows[i];
            for col in r.start.col..=r.end.col {
                let mut cell = s.get(CellRef::new(src_row, col)).cloned();
                if let Some(cl) = cell.as_mut()
                    && let Some(f) = &cl.formula
                {
                    cl.formula = Some(adjust_for_copy(f, dst_row as i64 - src_row as i64, 0));
                }
                out.push((CellRef::new(dst_row, col), cell));
            }
        }
        self.exec_cells(sheet, out);
        // Notes, comments and links travel with their rows.
        let moves: Vec<(u32, u32)> = rows.iter().copied().zip(order.iter().copied()).filter(|(d, s)| d != s).collect();
        if !moves.is_empty() {
            self.reorder_attached(sheet, false, &moves, (r.start.col, r.end.col));
        }
        self.commit(false);
    }

    /// Turn the AutoFilter on for a range (header row first) or off. Turning
    /// it off shows the rows it hid.
    pub fn set_filter(&mut self, sheet: usize, r: Option<Range>) {
        let old = self.sheets[sheet].filter.clone();
        self.exec_meta(sheet, |m| {
            if let Some(f) = &old {
                for row in f.range.start.row + 1..=f.range.end.row {
                    if m.rows.is_hidden(row) {
                        m.rows.set_hidden(row, row, false);
                    }
                }
            }
            m.filter = r.map(AutoFilter::new);
        });
        self.commit(false);
    }

    /// The distinct shown texts in a filter column, in sort order; "" stands
    /// for blanks.
    pub fn filter_values(&self, sheet: usize, col: u32) -> Vec<String> {
        let Some(f) = &self.sheets[sheet].filter else { return Vec::new() };
        let mut vals: Vec<(Value, String)> = (f.range.start.row + 1..=f.range.end.row)
            .map(|row| {
                let c = CellRef::new(row, col);
                (self.value(sheet, c).clone(), self.view(sheet, c).text)
            })
            .collect();
        vals.sort_by(|a, b| sort_cmp(&a.0, &b.0, true));
        let mut seen = BTreeSet::new();
        vals.into_iter().filter(|(_, t)| seen.insert(t.clone())).map(|(_, t)| t).collect()
    }

    /// Keep only rows whose shown text in `col` is in `keep` (None shows all
    /// for that column); rows failing any column's filter are hidden.
    pub fn apply_filter(&mut self, sheet: usize, col: u32, keep: Option<Vec<String>>) {
        let Some(mut f) = self.sheets[sheet].filter.clone() else { return };
        match keep {
            Some(k) => {
                f.keep.insert(col, k);
            }
            None => {
                f.keep.remove(&col);
            }
        }
        let hide: Vec<(u32, bool)> = (f.range.start.row + 1..=f.range.end.row)
            .map(|row| {
                let visible = f.keep.iter().all(|(c, k)| k.contains(&self.view(sheet, CellRef::new(row, *c)).text));
                (row, !visible)
            })
            .collect();
        self.exec_meta(sheet, |m| {
            for (row, h) in hide {
                if m.rows.is_hidden(row) != h {
                    m.rows.set_hidden(row, row, h);
                }
            }
            m.filter = Some(f);
        });
        self.commit(false);
    }

    // -----------------------------------------------------------------------
    // Find and replace

    fn cell_matches(&self, sheet: usize, c: CellRef, cell: &Cell, query: &str, o: &FindOptions) -> bool {
        let text = match (&cell.formula, o.in_formulas) {
            (Some(f), true) => format!("={f}"),
            _ => self.view(sheet, c).text,
        };
        if has_wildcards(query) {
            return if o.whole_cell { wild_match(query, &text) } else { wild_find(query, &text, 0).is_some() };
        }
        let (t, q) = if o.match_case { (text, query.to_string()) } else { (text.to_lowercase(), query.to_lowercase()) };
        if o.whole_cell { t == q } else { t.contains(&q) }
    }

    /// Cells whose shown text (or formula) contains `query`, sheet by sheet
    /// and row by row from the given sheet.
    pub fn find(&self, sheet: usize, query: &str, o: &FindOptions) -> Vec<(usize, CellRef)> {
        if query.is_empty() {
            return Vec::new();
        }
        let order: Vec<usize> = if o.all_sheets {
            (sheet..self.sheets.len()).chain(0..sheet).collect()
        } else {
            vec![sheet]
        };
        let mut out = Vec::new();
        for s in order {
            let Some(used) = self.sheets[s].used_range() else { continue };
            for (c, cell) in self.sheets[s].cells_in(used) {
                if !cell.is_blank() && self.cell_matches(s, c, cell, query, o) {
                    out.push((s, c));
                }
            }
        }
        out
    }

    /// Replace every match, one undo step. Returns how many cells changed.
    pub fn replace_all(&mut self, sheet: usize, query: &str, with: &str, o: &FindOptions) -> usize {
        let hits = self.find(sheet, query, o);
        let mut by_sheet: Vec<(usize, CellRef, String)> = Vec::new();
        for (s, c) in hits {
            let input = self.input_text(s, c);
            let new = if o.whole_cell { with.to_string() } else { replace_text(&input, query, with, o.match_case) };
            if new != input {
                by_sheet.push((s, c, new));
            }
        }
        let mut count = 0;
        let sheets: BTreeSet<usize> = by_sheet.iter().map(|x| x.0).collect();
        for s in sheets {
            let mut cells = Vec::new();
            for (_, c, text) in by_sheet.iter().filter(|x| x.0 == s) {
                if let Ok((cell, fmt)) = self.entry_cell(s, *c, text, false) {
                    let cell = self.with_format(cell, fmt);
                    cells.push((*c, Some(cell)));
                    count += 1;
                }
            }
            self.exec_cells(s, cells);
        }
        self.commit(false);
        count
    }

    // -----------------------------------------------------------------------
    // AutoSum

    /// Excel's AutoSum. On one cell, total the run of numbers above it (or,
    /// failing that, to its left) and return the cell. On a range, write a
    /// total under each column (in the range's last row when that row is
    /// empty) and return the last total written.
    pub fn autosum(&mut self, sheet: usize, sel: Range, func: &str) -> Option<CellRef> {
        let func = func.to_ascii_uppercase();
        let s = &self.sheets[sheet];
        let is_num = |c: CellRef| matches!(s.value(c), Value::Number(_));
        let mut writes: Vec<(CellRef, String)> = Vec::new();
        if sel.area() == 1 {
            let c = sel.start;
            let run = |dr: i64, dc: i64| -> Option<Range> {
                let mut cur = c.offset(dr, dc)?;
                // Skip blanks right next to the cell, as Excel does, then take the run.
                while s.is_empty_at(cur) {
                    cur = cur.offset(dr, dc)?;
                    if (dr != 0 && c.row.abs_diff(cur.row) > 1) || (dc != 0 && c.col.abs_diff(cur.col) > 1) {
                        return None;
                    }
                }
                if !is_num(cur) {
                    return None;
                }
                let end = cur;
                let mut start = cur;
                while let Some(n) = start.offset(dr, dc) {
                    if !is_num(n) {
                        break;
                    }
                    start = n;
                }
                Some(Range::new(start, end))
            };
            let r = run(-1, 0).or_else(|| run(0, -1))?;
            writes.push((c, format!("={func}({})", r.a1())));
        } else {
            let bottom_empty = (sel.start.col..=sel.end.col).all(|col| s.is_empty_at(CellRef::new(sel.end.row, col)));
            let (last_data, total_row) =
                if bottom_empty && sel.rows() > 1 { (sel.end.row - 1, sel.end.row) } else { (sel.end.row, sel.end.row + 1) };
            if total_row >= MAX_ROWS {
                return None;
            }
            for col in sel.start.col..=sel.end.col {
                let has_numbers = (sel.start.row..=last_data).any(|r| is_num(CellRef::new(r, col)));
                if has_numbers {
                    let r = Range::new(CellRef::new(sel.start.row, col), CellRef::new(last_data, col));
                    writes.push((CellRef::new(total_row, col), format!("={func}({})", r.a1())));
                }
            }
        }
        let last = writes.last().map(|w| w.0)?;
        self.write_entries(sheet, writes, false).ok()?;
        Some(last)
    }
}

/// The number format Excel gives a cell when a formula's outermost call is a
/// date or time function.
fn formula_format(src: &str) -> Option<&'static str> {
    let up = src.trim_start().to_ascii_uppercase();
    let call = up.split('(').next()?.trim();
    match call {
        "TODAY" | "DATE" | "EDATE" | "EOMONTH" | "WORKDAY" | "DATEVALUE" => Some("m/d/yyyy"),
        "NOW" => Some("m/d/yyyy h:mm"),
        "TIME" | "TIMEVALUE" => Some("h:mm AM/PM"),
        _ => None,
    }
}

/// The part of a range that holds cells; a whole column copies only as far as
/// the data goes.
fn clip_to_used(used: Option<Range>, r: Range) -> Range {
    if !(r.is_whole_cols() || r.is_whole_rows()) {
        return r;
    }
    match used.and_then(|u| u.intersection(&r)) {
        Some(i) => Range::new(r.start, CellRef::new(i.end.row.max(r.start.row), i.end.col.max(r.start.col))),
        None => Range::cell(r.start),
    }
}

/// Sort order of values, ascending or descending, with blanks last either way.
pub(crate) fn sort_cmp(a: &Value, b: &Value, asc: bool) -> Ordering {
    let blank = |v: &Value| matches!(v, Value::Empty);
    match (blank(a), blank(b)) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    let rank = |v: &Value| match v {
        Value::Number(_) => 0,
        Value::Text(_) => 1,
        Value::Bool(_) => 2,
        _ => 3,
    };
    let o = match (a, b) {
        (Value::Text(x), Value::Text(y)) => cmp_text(x, y),
        (Value::Error(x), Value::Error(y)) => x.code().cmp(&y.code()),
        _ if rank(a) == rank(b) => compare(a, b),
        _ => rank(a).cmp(&rank(b)),
    };
    if asc { o } else { o.reverse() }
}

fn replace_text(s: &str, query: &str, with: &str, match_case: bool) -> String {
    if match_case {
        return s.replace(query, with);
    }
    let lower = s.to_lowercase();
    let q = query.to_lowercase();
    if q.is_empty() || lower.len() != s.len() {
        return s.replace(query, with);
    }
    let mut out = String::new();
    let mut last = 0;
    for (i, _) in lower.match_indices(&q) {
        out.push_str(&s[last..i]);
        out.push_str(with);
        last = i + q.len();
    }
    out.push_str(&s[last..]);
    out
}

/// Quote a field for delimited text when it holds the delimiter, a quote or
/// a line break, doubling the quotes inside.
pub(crate) fn tsv_field(s: &str, delim: char) -> String {
    if s.contains([delim, '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// Split delimited text (RFC 4180 quoting) into rows of fields. A trailing
/// line break does not make an extra empty row.
pub(crate) fn parse_delimited(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    let mut at_field_start = true;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if at_field_start => {
                in_quotes = true;
                at_field_start = false;
            }
            c if c == delim => {
                row.push(std::mem::take(&mut field));
                at_field_start = true;
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                at_field_start = true;
            }
            _ => {
                field.push(c);
                at_field_start = false;
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// How a fill continues the source cells of one line.
enum Series {
    /// Copy the source cyclically.
    Copy,
    /// a + b * i.
    Linear(f64, f64),
    /// Text with a number at the end: prefix, first number, step, digits.
    Numbered(String, i64, i64, usize),
    /// Day or month names: list, first index, step, case style.
    Names(&'static [&'static str], i64, i64, Case),
}

#[derive(Clone, Copy)]
enum Case {
    Title,
    Upper,
    Lower,
}

const DAYS_SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS_SHORT: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

impl Series {
    fn detect(cells: &[Cell], fmt: impl Fn(&Cell) -> String) -> Series {
        if cells.iter().any(|c| c.formula.is_some()) || cells.is_empty() {
            return Series::Copy;
        }
        let k = cells.len();
        let nums: Vec<f64> = cells.iter().filter_map(|c| c.value.as_number()).collect();
        if nums.len() == k {
            if k == 1 {
                // One date steps by a day; one plain number copies.
                return if numfmt::is_date_format(&fmt(&cells[0])) { Series::Linear(nums[0], 1.0) } else { Series::Copy };
            }
            // Least squares through the sources, Excel's linear trend.
            let n = k as f64;
            let mx = (n - 1.0) / 2.0;
            let my = nums.iter().sum::<f64>() / n;
            let sxy: f64 = nums.iter().enumerate().map(|(i, y)| (i as f64 - mx) * (y - my)).sum();
            let sxx: f64 = (0..k).map(|i| (i as f64 - mx).powi(2)).sum();
            let b = sxy / sxx;
            return Series::Linear(my - b * mx, b);
        }
        let texts: Vec<&str> = cells.iter().filter_map(|c| if let Value::Text(t) = &c.value { Some(t.as_str()) } else { None }).collect();
        if texts.len() != k {
            return Series::Copy;
        }
        for list in [&numfmt::DAYS[..], &DAYS_SHORT[..], &numfmt::MONTHS[..], &MONTHS_SHORT[..]] {
            let idx: Option<Vec<i64>> =
                texts.iter().map(|t| list.iter().position(|n| n.eq_ignore_ascii_case(t)).map(|i| i as i64)).collect();
            if let Some(idx) = idx {
                let step = if k > 1 { idx[1] - idx[0] } else { 1 };
                let case = if texts[0].chars().all(|c| c.is_uppercase()) && texts[0].len() > 1 {
                    Case::Upper
                } else if texts[0].chars().all(|c| c.is_lowercase()) {
                    Case::Lower
                } else {
                    Case::Title
                };
                return Series::Names(list, idx[0], step, case);
            }
        }
        let split = |t: &str| -> Option<(String, i64, usize)> {
            let digits = t.chars().rev().take_while(|c| c.is_ascii_digit()).count();
            if digits == 0 || digits > 15 {
                return None;
            }
            let (p, n) = t.split_at(t.len() - digits);
            Some((p.to_string(), n.parse().ok()?, digits))
        };
        let parts: Option<Vec<(String, i64, usize)>> = texts.iter().map(|t| split(t)).collect();
        if let Some(parts) = parts
            && parts.iter().all(|p| p.0 == parts[0].0)
        {
            let step = if k > 1 { parts[1].1 - parts[0].1 } else { 1 };
            let width = if parts[0].2 > 1 && texts[0].ends_with(&format!("{:0w$}", parts[0].1, w = parts[0].2)) { parts[0].2 } else { 1 };
            return Series::Numbered(parts[0].0.clone(), parts[0].1, step, width);
        }
        Series::Copy
    }

    /// The value at position i (0 is the first source cell; negative is
    /// before it).
    fn value_at(&self, i: i64, model: &Cell) -> Value {
        match self {
            Series::Copy => model.value.clone(),
            Series::Linear(a, b) => Value::num(crate::value::round15(a + b * i as f64)),
            Series::Numbered(prefix, first, step, width) => {
                let n = first + step * i;
                if n < 0 {
                    return model.value.clone();
                }
                Value::Text(format!("{prefix}{:0w$}", n, w = *width))
            }
            Series::Names(list, first, step, case) => {
                let name = list[(first + step * i).rem_euclid(list.len() as i64) as usize];
                Value::Text(match case {
                    Case::Title => name.to_string(),
                    Case::Upper => name.to_uppercase(),
                    Case::Lower => name.to_lowercase(),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimited_text() {
        let rows = parse_delimited("a\t\"b\tc\"\r\n\"say \"\"hi\"\"\"\tx\n\"multi\nline\"\r\n", '\t');
        assert_eq!(rows, vec![vec!["a".to_string(), "b\tc".into()], vec!["say \"hi\"".into(), "x".into()], vec!["multi\nline".into()]]);
        assert_eq!(tsv_field("a\tb", '\t'), "\"a\tb\"");
        assert_eq!(tsv_field("say \"x\"", '\t'), "\"say \"\"x\"\"\"");
        assert_eq!(tsv_field("plain", '\t'), "plain");
        assert_eq!(parse_delimited("1,2\n3", ','), vec![vec!["1".to_string(), "2".into()], vec!["3".into()]]);
    }

    #[test]
    fn sort_order() {
        let mut v = vec![Value::Text("b".into()), Value::Empty, Value::Bool(true), Value::Number(2.0), Value::Text("A".into()), Value::Number(-1.0)];
        v.sort_by(|a, b| sort_cmp(a, b, true));
        assert_eq!(v, vec![Value::Number(-1.0), Value::Number(2.0), Value::Text("A".into()), Value::Text("b".into()), Value::Bool(true), Value::Empty]);
        v.sort_by(|a, b| sort_cmp(a, b, false));
        assert_eq!(v[0], Value::Bool(true));
        assert_eq!(v[5], Value::Empty);
        assert_eq!(replace_text("Hello hello", "HELLO", "bye", false), "bye bye");
    }
}
