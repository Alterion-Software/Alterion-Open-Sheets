//! The workbook: the facade the application edits everything through.
//!
//! Every edit is one undo step made of reversible changes, each recording
//! exactly what it touched before and after. A single-cell edit on a sheet of
//! a million cells therefore stores two cells, not a copy of the sheet.
//! Edits that change the shape of the workbook (rows, columns, sheets) record
//! the formulas they rewrote and the cells they removed, and rebuild the
//! dependency graph afterwards; everything else recalculates incrementally.

use std::collections::{BTreeMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{Local, Timelike};

use crate::addr::{CellRef, Range};
use crate::calc::{Calc, Step};
use crate::date;
use crate::formula::eval::{Ctx, number_text};
use crate::formula::parser::{self, Expr, Resolver};
use crate::input::{self, Entry};
use crate::numfmt::{self, Formatted};
use crate::sheet::{Axis, AutoFilter, Cell, Sheet, SheetPart};
use crate::style::{HAlign, Rgb, Style, StyleId, StyleTable};
use crate::value::Value;

/// What `clear` removes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Clear {
    Contents,
    Formats,
    All,
}

/// Options for find and replace.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub struct FindOptions {
    pub match_case: bool,
    pub whole_cell: bool,
    /// Search formula text rather than shown values.
    pub in_formulas: bool,
    pub all_sheets: bool,
}

/// A cell as the grid draws it.
#[derive(Clone, Debug)]
pub struct CellView<'a> {
    pub text: String,
    /// The colour to draw the text in: a `[Red]`-style format section wins,
    /// then the style's font colour.
    pub color: Option<Rgb>,
    pub style: &'a Style,
    /// General alignment resolved: numbers right, text left, TRUE/FALSE and
    /// errors centred.
    pub align: HAlign,
    pub is_number: bool,
}

/// What `copy` puts on the internal clipboard.
#[derive(Clone, Debug, Default)]
pub struct Clip {
    /// The copied cells as Excel-compatible tab-separated text.
    pub tsv: String,
    /// Cells relative to the top-left of the copied range, with styles by
    /// value so a clip can be pasted into another workbook.
    pub(crate) cells: Vec<(u32, u32, Cell, Style)>,
    pub(crate) origin: Range,
}

/// A named range or constant.
#[derive(Clone, Debug, PartialEq)]
pub struct DefinedName {
    pub name: String,
    /// None for the whole workbook, else the index of the sheet it belongs to.
    pub scope: Option<usize>,
    /// Without the leading '='.
    pub refers_to: String,
}

/// Everything about a sheet except its cells, restored as a whole by undo.
///
/// Work packages change what they keep on a sheet through
/// [`Book::edit_meta`], which records the change as one undo step.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetMeta {
    pub name: String,
    pub cols: Axis,
    pub rows: Axis,
    pub merges: Vec<Range>,
    pub freeze: Option<CellRef>,
    pub filter: Option<AutoFilter>,
    pub tab_color: Option<Rgb>,
    pub show_gridlines: bool,
    pub col_styles: BTreeMap<u32, StyleId>,
    pub row_styles: BTreeMap<u32, StyleId>,
    pub rules: crate::rules::SheetRules,
    pub tables: crate::table::SheetTables,
    pub notes: crate::notes::SheetNotes,
    pub drawings: crate::chart::Drawings,
    pub pivots: crate::pivot::SheetPivots,
    pub protection: Option<crate::protect::SheetProtection>,
    pub print: crate::print::SheetPrint,
    /// Outline levels and what the file had that is kept as it was (WP11).
    pub kept: crate::io::keep::SheetKept,
}

impl SheetMeta {
    pub(crate) fn of(s: &Sheet) -> SheetMeta {
        SheetMeta {
            name: s.name.clone(),
            cols: s.cols.clone(),
            rows: s.rows.clone(),
            merges: s.merges.clone(),
            freeze: s.freeze,
            filter: s.filter.clone(),
            tab_color: s.tab_color,
            show_gridlines: s.show_gridlines,
            col_styles: s.col_styles.clone(),
            row_styles: s.row_styles.clone(),
            rules: s.rules.clone(),
            tables: s.tables.clone(),
            notes: s.notes.clone(),
            drawings: s.drawings.clone(),
            pivots: s.pivots.clone(),
            protection: s.protection.clone(),
            print: s.print.clone(),
            kept: s.kept.clone(),
        }
    }

    /// The parts that follow the sheet's shape, for `structure.rs`.
    pub(crate) fn parts_mut(&mut self) -> [&mut dyn SheetPart; 7] {
        [&mut self.rules, &mut self.tables, &mut self.notes, &mut self.drawings, &mut self.pivots, &mut self.print, &mut self.kept]
    }

    fn put(self, s: &mut Sheet) {
        s.name = self.name;
        s.cols = self.cols;
        s.rows = self.rows;
        s.merges = self.merges;
        s.freeze = self.freeze;
        s.filter = self.filter;
        s.tab_color = self.tab_color;
        s.show_gridlines = self.show_gridlines;
        s.col_styles = self.col_styles;
        s.row_styles = self.row_styles;
        s.rules = self.rules;
        s.tables = self.tables;
        s.notes = self.notes;
        s.drawings = self.drawings;
        s.pivots = self.pivots;
        s.protection = self.protection;
        s.print = self.print;
        s.kept = self.kept;
    }
}

/// What the workbook holds besides its sheets and names that undo restores
/// as a whole. Changed through [`Book::edit_parts`].
#[derive(Clone, Debug, PartialEq, Default)]
pub struct BookParts {
    /// Workbook structure protection (WP9).
    pub protection: Option<crate::protect::WorkbookProtection>,
    /// The caches pivot tables are built from (WP4).
    pub pivot_caches: Vec<crate::pivot::PivotCache>,
}

/// One reversible change.
#[derive(Clone, Debug)]
pub(crate) enum Change {
    /// Cells of one sheet: (where, before, after).
    Cells { sheet: usize, cells: Vec<(CellRef, Option<Cell>, Option<Cell>)> },
    /// Cells moved by inserting (or deleting) empty rows or columns.
    Shift { sheet: usize, rows: bool, at: u32, count: u32, insert: bool },
    Meta { sheet: usize, before: Box<SheetMeta>, after: Box<SheetMeta> },
    Names { before: Vec<DefinedName>, after: Vec<DefinedName> },
    Parts { before: Box<BookParts>, after: Box<BookParts> },
    /// A sheet added at `at` (the sheet is held here while it is not in the book).
    AddSheet { at: usize, sheet: Option<Box<Sheet>> },
    RemoveSheet { at: usize, sheet: Option<Box<Sheet>> },
    MoveSheet { from: usize, to: usize },
}

#[derive(Clone, Debug)]
struct Patch {
    changes: Vec<Change>,
    structural: bool,
}

/// The workbook.
pub struct Book {
    pub(crate) sheets: Vec<Sheet>,
    pub(crate) styles: StyleTable,
    pub(crate) names: Vec<DefinedName>,
    pub(crate) date1904: bool,
    /// The font a cell with no font of its own is in: font 0 of an .xlsx, or
    /// the font new workbooks are given for one made here.
    pub(crate) default_font: String,
    pub(crate) calc: Calc,
    /// Workbook protection and pivot caches, under undo.
    pub(crate) parts: BookParts,
    /// Parts of the file kept to be written back unchanged (WP11): the
    /// theme, VBA, custom XML and anything else not understood. Not part of
    /// undo, because nothing edits them.
    pub(crate) kept: crate::io::keep::KeptParts,
    undo: Vec<Patch>,
    redo: Vec<Patch>,
    pending: Vec<Change>,
    /// How deep `transaction` calls are nested, and what the commits inside
    /// the outermost one have recorded so far.
    batch: u32,
    batched: Option<Patch>,
    generation: u64,
    rng: u64,
    /// Where array results have spilled (not under undo: the spilled values
    /// are results, worked out again by every recalculation).
    pub(crate) spills: crate::formula::array::spill::Spills,
    /// Formulas whose spills a write took back, and the cells they emptied,
    /// to recalculate when the edit commits.
    spill_dirty: Vec<(usize, CellRef)>,
    /// Under manual calculation: edits have been made since the last full
    /// recalculation, so results may be out of date.
    stale: bool,
}

/// Formulas > Calculation Options and File > Options > Formulas: how and
/// when the workbook recalculates. Saved in the workbook's `calcPr`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalcOptions {
    /// Recalculate only on F9 (Calculate Now).
    pub manual: bool,
    /// Work circular references out by repeating them, instead of showing
    /// them as errors.
    pub iterate: bool,
    /// At most this many repeats.
    pub max_iterations: u32,
    /// Stop repeating once no result moves by more than this.
    pub max_change: f64,
}

impl Default for CalcOptions {
    fn default() -> Self {
        CalcOptions { manual: false, iterate: false, max_iterations: 100, max_change: 0.001 }
    }
}

impl Default for Book {
    fn default() -> Self {
        Book::new()
    }
}

/// How many steps undo remembers.
const UNDO_LIMIT: usize = 500;

/// Sheet names Excel accepts: 1 to 31 characters, none of : \ / ? * [ ],
/// not starting or ending with an apostrophe.
pub(crate) fn valid_sheet_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("A sheet name cannot be blank.".into());
    }
    if name.chars().count() > 31 {
        return Err("A sheet name can have at most 31 characters.".into());
    }
    if name.contains([':', '\\', '/', '?', '*', '[', ']']) {
        return Err("A sheet name cannot contain : \\ / ? * [ or ].".into());
    }
    if name.starts_with('\'') || name.ends_with('\'') {
        return Err("A sheet name cannot begin or end with an apostrophe.".into());
    }
    Ok(())
}

/// Resolves sheet and defined names while parsing.
pub(crate) struct BookResolver<'a> {
    pub sheets: &'a [Sheet],
    pub names: &'a [DefinedName],
}

impl Resolver for BookResolver<'_> {
    fn sheet_index(&self, name: &str) -> Option<usize> {
        self.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    fn name(&self, name: &str, sheet: usize, depth: u32) -> Option<Expr> {
        let n = self
            .names
            .iter()
            .find(|n| n.scope == Some(sheet) && n.name.eq_ignore_ascii_case(name))
            .or_else(|| self.names.iter().find(|n| n.scope.is_none() && n.name.eq_ignore_ascii_case(name)));
        // Not a defined name: perhaps a structured reference into a table
        // (WP6), which the lexer hands over as one name.
        let Some(n) = n else {
            return crate::formula::structured::resolve(name, sheet, self.sheets);
        };
        let home = n.scope.unwrap_or(sheet);
        Some(parser::parse(&n.refers_to, home, self, depth).map(|p| p.expr).unwrap_or(Expr::Err(crate::value::CellError::Name)))
    }
}

impl Book {
    /// A workbook with one empty sheet, "Sheet1".
    pub fn new() -> Self {
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9E37_79B9);
        Book {
            sheets: vec![Sheet::new("Sheet1")],
            styles: StyleTable::default(),
            names: Vec::new(),
            date1904: false,
            default_font: crate::style::default_font().to_string(),
            calc: Calc::default(),
            parts: BookParts::default(),
            kept: crate::io::keep::KeptParts::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            pending: Vec::new(),
            batch: 0,
            batched: None,
            generation: 0,
            rng: seed | 1,
            spills: Default::default(),
            spill_dirty: Vec::new(),
            stale: false,
        }
    }

    /// A workbook with no sheets, for readers that add their own.
    pub(crate) fn empty() -> Self {
        let mut b = Book::new();
        b.sheets.clear();
        b
    }

    pub fn sheets(&self) -> &[Sheet] {
        &self.sheets
    }

    pub fn sheet(&self, i: usize) -> &Sheet {
        &self.sheets[i]
    }

    /// The index of a sheet by name, ignoring case.
    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        self.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    pub fn names(&self) -> &[DefinedName] {
        &self.names
    }

    /// Workbook protection and pivot caches.
    pub fn parts(&self) -> &BookParts {
        &self.parts
    }

    /// What the file had that is kept to be written back unchanged.
    pub fn kept(&self) -> &crate::io::keep::KeptParts {
        &self.kept
    }

    pub fn style_of(&self, id: StyleId) -> &Style {
        self.styles.get(id)
    }

    pub fn style_at(&self, sheet: usize, c: CellRef) -> &Style {
        self.styles.get(self.sheets[sheet].style_id_at(c))
    }

    /// The value at a cell, Empty when there is none.
    pub fn value(&self, sheet: usize, c: CellRef) -> &Value {
        self.sheets[sheet].value(c)
    }

    pub fn date1904(&self) -> bool {
        self.date1904
    }

    /// The font a cell with no font of its own is in.
    pub fn default_font(&self) -> &str {
        &self.default_font
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// A cell as the grid shows it.
    pub fn view(&self, sheet: usize, c: CellRef) -> CellView<'_> {
        let style = self.style_at(sheet, c);
        let v = self.value(sheet, c);
        let Formatted { text, color } = numfmt::format_value(v, style.format_code(), self.date1904);
        let align = match (style.h_align, v) {
            (HAlign::General, Value::Number(_)) => HAlign::Right,
            (HAlign::General, Value::Bool(_) | Value::Error(_)) => HAlign::Center,
            (HAlign::General, _) => HAlign::Left,
            (a, _) => a,
        };
        CellView { text, color: color.or(style.color), style, align, is_number: matches!(v, Value::Number(_)) }
    }

    /// The text the formula bar shows for a cell: the formula with its '=',
    /// or the constant in a form that types back to the same value.
    pub fn input_text(&self, sheet: usize, c: CellRef) -> String {
        let Some(cell) = self.sheets[sheet].get(c) else {
            return String::new();
        };
        if let Some(f) = &cell.formula {
            return format!("={f}");
        }
        let fmt = self.style_at(sheet, c).format_code().to_string();
        match &cell.value {
            Value::Empty => String::new(),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            Value::Error(e) => e.as_str().into(),
            Value::Text(t) => match input::parse_entry(t, self.date1904) {
                Entry::Value(Value::Text(_), _) => t.clone(),
                _ => format!("'{t}"),
            },
            Value::Number(n) => {
                if numfmt::is_date_format(&fmt) && *n >= 0.0 {
                    let d = numfmt::format_value(&Value::Number(*n), "m/d/yyyy", self.date1904).text;
                    let t = numfmt::format_value(&Value::Number(*n), "h:mm:ss AM/PM", self.date1904).text;
                    let has_time = n.fract() != 0.0;
                    if numfmt::is_time_only_format(&fmt) && *n < 1.0 {
                        t
                    } else if has_time {
                        format!("{d} {t}")
                    } else {
                        d
                    }
                } else if numfmt::is_percent_format(&fmt) {
                    format!("{}%", number_text(n * 100.0))
                } else {
                    number_text(*n)
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Edits and history

    /// Apply one change and remember it as part of the edit in progress.
    pub(crate) fn exec(&mut self, mut ch: Change) {
        self.apply(&mut ch, true);
        self.pending.push(ch);
    }

    /// Set cells of one sheet, recording the change (cells that end up as
    /// they were are left out).
    pub(crate) fn exec_cells(&mut self, sheet: usize, cells: Vec<(CellRef, Option<Cell>)>) {
        // The last write to a position wins; one record per cell keeps undo exact.
        let cells: BTreeMap<CellRef, Option<Cell>> = cells.into_iter().collect();
        // Spilled values are results, not contents: take back any spill over
        // these cells first, so the undo record never holds one.
        self.release_spills(sheet, cells.keys().copied());
        let s = &self.sheets[sheet];
        let rec: Vec<(CellRef, Option<Cell>, Option<Cell>)> = cells
            .into_iter()
            .filter_map(|(c, after)| {
                let before = s.get(c).cloned();
                let after = after.filter(|a| !(a.is_blank() && a.style == StyleId(0)));
                (before != after).then_some((c, before, after))
            })
            .collect();
        if !rec.is_empty() {
            self.exec(Change::Cells { sheet, cells: rec });
        }
    }

    /// Set a sheet's metadata through `f`, recording the change.
    pub(crate) fn exec_meta(&mut self, sheet: usize, f: impl FnOnce(&mut SheetMeta)) {
        let before = SheetMeta::of(&self.sheets[sheet]);
        let mut after = before.clone();
        f(&mut after);
        if after != before {
            self.exec(Change::Meta { sheet, before: Box::new(before), after: Box::new(after) });
        }
    }

    pub(crate) fn exec_names(&mut self, after: Vec<DefinedName>) {
        if after != self.names {
            let before = self.names.clone();
            self.exec(Change::Names { before, after });
        }
    }

    /// Take back every spill that covers or comes from one of `cells`, and
    /// remember what to recalculate.
    fn release_spills(&mut self, sheet: usize, cells: impl Iterator<Item = CellRef>) {
        if self.spills.is_empty() {
            return;
        }
        for c in cells {
            let mut anchors = self.spills.anchors_over(sheet, c);
            if self.spills.has(sheet, c) {
                anchors.push(c);
            }
            for a in anchors {
                if let Some(area) = self.spills.area(sheet, a) {
                    for row in area.start.row..=area.end.row {
                        for col in area.start.col..=area.end.col {
                            self.spill_dirty.push((sheet, CellRef::new(row, col)));
                        }
                    }
                }
                self.spills.release(&mut self.sheets, sheet, a);
                self.spill_dirty.push((sheet, a));
            }
        }
    }

    /// The formula whose spilled result fills `c`, when one does.
    pub fn spill_owner(&self, sheet: usize, c: CellRef) -> Option<CellRef> {
        self.spills.owner(sheet, c)
    }

    /// The range a formula's result spills over, its own cell included.
    pub fn spill_area(&self, sheet: usize, anchor: CellRef) -> Option<Range> {
        self.spills.area(sheet, anchor)
    }

    fn apply(&mut self, ch: &mut Change, forward: bool) {
        match ch {
            Change::Cells { sheet, cells } => {
                let sheet_ix = *sheet;
                self.release_spills(sheet_ix, cells.iter().map(|(c, _, _)| *c));
                let s = &mut self.sheets[sheet_ix];
                if forward {
                    for (c, _, after) in cells.iter() {
                        s.put(*c, after.clone());
                    }
                } else {
                    for (c, before, _) in cells.iter().rev() {
                        s.put(*c, before.clone());
                    }
                }
            }
            Change::Shift { sheet, rows, at, count, insert } => {
                // Rows and columns move under the spills: take them all back,
                // and the recalculation that follows spills them again.
                self.spills.clear_all(&mut self.sheets);
                let ins = *insert == forward;
                if *rows {
                    self.sheets[*sheet].shift_rows(*at, *count, ins);
                } else {
                    self.sheets[*sheet].shift_cols(*at, *count, ins);
                }
            }
            Change::Meta { sheet, before, after } => {
                let m = if forward { after } else { before };
                m.as_ref().clone().put(&mut self.sheets[*sheet]);
            }
            Change::Names { before, after } => {
                self.names = if forward { after.clone() } else { before.clone() };
            }
            Change::Parts { before, after } => {
                self.parts = if forward { after.as_ref().clone() } else { before.as_ref().clone() };
            }
            Change::AddSheet { at, sheet } => {
                self.spills.clear_all(&mut self.sheets);
                if forward {
                    if let Some(s) = sheet.take() {
                        self.sheets.insert(*at, *s);
                    }
                } else {
                    *sheet = Some(Box::new(self.sheets.remove(*at)));
                }
            }
            Change::RemoveSheet { at, sheet } => {
                self.spills.clear_all(&mut self.sheets);
                if forward {
                    *sheet = Some(Box::new(self.sheets.remove(*at)));
                } else if let Some(s) = sheet.take() {
                    self.sheets.insert(*at, *s);
                }
            }
            Change::MoveSheet { from, to } => {
                self.spills.clear_all(&mut self.sheets);
                let (a, b) = if forward { (*from, *to) } else { (*to, *from) };
                let s = self.sheets.remove(a);
                self.sheets.insert(b, s);
            }
        }
    }

    /// Close the edit in progress as one undo step and recalculate. Inside a
    /// `transaction` the step is held and joined to the others made there.
    pub(crate) fn commit(&mut self, structural: bool) {
        if self.pending.is_empty() {
            return;
        }
        let changes = std::mem::take(&mut self.pending);
        self.after_changes(&changes, structural);
        if self.batch > 0 {
            let held = self.batched.get_or_insert_with(|| Patch { changes: Vec::new(), structural: false });
            held.changes.extend(changes);
            held.structural |= structural;
            self.generation += 1;
            return;
        }
        self.push_step(Patch { changes, structural });
    }

    fn push_step(&mut self, patch: Patch) {
        self.undo.push(patch);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.generation += 1;
    }

    fn after_changes(&mut self, changes: &[Change], structural: bool) {
        let manual = self.calc_options().manual;
        if structural {
            self.spill_dirty.clear();
            if manual {
                // The graph follows the moved formulas; their results wait.
                self.rebuild_graph();
                self.stale = true;
            } else {
                self.recalc_all();
            }
            return;
        }
        let mut touched = std::mem::take(&mut self.spill_dirty);
        for ch in changes {
            if let Change::Cells { sheet, cells } = ch {
                touched.extend(cells.iter().map(|(c, _, _)| (*sheet, *c)));
            }
        }
        touched.sort_unstable();
        touched.dedup();
        for &(s, c) in &touched {
            self.update_graph(s, c);
        }
        if manual {
            self.stale = !touched.is_empty() || self.stale;
            return;
        }
        self.recalc(&touched, false);
    }

    /// How the workbook recalculates.
    pub fn calc_options(&self) -> CalcOptions {
        let mut o = CalcOptions::default();
        for (k, v) in &self.kept.calc {
            match k.as_str() {
                "calcMode" => o.manual = v == "manual",
                "iterate" => o.iterate = v == "1" || v == "true",
                "iterateCount" => o.max_iterations = v.parse().unwrap_or(o.max_iterations),
                "iterateDelta" => o.max_change = v.parse().unwrap_or(o.max_change),
                _ => {}
            }
        }
        o
    }

    /// Change how the workbook recalculates. Not an undo step, as in Excel.
    /// Going back to automatic recalculates at once.
    pub fn set_calc_options(&mut self, o: CalcOptions) {
        let was = self.calc_options();
        let keep: Vec<(String, String)> = std::mem::take(&mut self.kept.calc)
            .into_iter()
            .filter(|(k, _)| !matches!(k.as_str(), "calcMode" | "iterate" | "iterateCount" | "iterateDelta"))
            .collect();
        self.kept.calc = keep;
        if o.manual {
            self.kept.calc.push(("calcMode".into(), "manual".into()));
        }
        if o.iterate {
            self.kept.calc.push(("iterate".into(), "1".into()));
        }
        let d = CalcOptions::default();
        if o.max_iterations != d.max_iterations {
            self.kept.calc.push(("iterateCount".into(), o.max_iterations.to_string()));
        }
        if o.max_change != d.max_change {
            self.kept.calc.push(("iterateDelta".into(), o.max_change.to_string()));
        }
        if !o.manual && ((was.manual && self.stale) || was.iterate != o.iterate) {
            self.recalc_all();
        }
        self.generation += 1;
    }

    /// Whether results may be out of date under manual calculation, as the
    /// status bar's "Calculate" says.
    pub fn needs_calc(&self) -> bool {
        self.stale
    }

    /// Bring the graph's entry for one cell in line with its formula.
    fn update_graph(&mut self, sheet: usize, c: CellRef) {
        let parsed = self.sheets[sheet].get(c).and_then(|cell| cell.formula.as_ref()).and_then(|src| {
            parser::parse(src, sheet, &BookResolver { sheets: &self.sheets, names: &self.names }, 0).ok()
        });
        self.calc.set(sheet, c, parsed);
    }

    /// Run `f` as one undo step, however many edits it makes. Each edit
    /// inside recalculates as it goes, so a later one sees the results of an
    /// earlier one; undo takes them all back together. Nested transactions
    /// join the outermost.
    ///
    /// This is how a work package makes one user action out of several
    /// edits: `book.transaction(|b| { b.set_input(..)?; b.edit_meta(..); Ok(()) })`.
    pub fn transaction<R>(&mut self, f: impl FnOnce(&mut Book) -> R) -> R {
        self.batch += 1;
        let out = f(self);
        // An edit that recorded changes and forgot to commit is closed here.
        self.commit(false);
        self.batch -= 1;
        if self.batch == 0
            && let Some(patch) = self.batched.take()
        {
            self.push_step(patch);
        }
        out
    }

    /// Change what a sheet holds besides its cells (its rules, tables, notes,
    /// drawings, pivots, protection, print setup, sizes and merges) as one
    /// undo step. Nothing is recorded when `f` changes nothing.
    pub fn edit_meta(&mut self, sheet: usize, f: impl FnOnce(&mut SheetMeta)) {
        self.exec_meta(sheet, f);
        self.commit(false);
    }

    /// Change workbook protection or the pivot caches as one undo step.
    pub fn edit_parts(&mut self, f: impl FnOnce(&mut BookParts)) {
        let before = self.parts.clone();
        let mut after = before.clone();
        f(&mut after);
        if after != before {
            self.exec(Change::Parts { before: Box::new(before), after: Box::new(after) });
        }
        self.commit(false);
    }

    /// Put cells as they are given (None removes one), as one undo step,
    /// recalculating what depends on them. For edits that are not typing:
    /// rich text, pasting values, writing a pivot table's results.
    pub fn edit_cells(&mut self, sheet: usize, cells: Vec<(CellRef, Option<Cell>)>) {
        self.exec_cells(sheet, cells);
        self.commit(false);
    }

    pub fn undo(&mut self) -> bool {
        let Some(mut p) = self.undo.pop() else { return false };
        for ch in p.changes.iter_mut().rev() {
            self.apply(ch, false);
        }
        self.after_changes(&p.changes, p.structural);
        self.redo.push(p);
        self.generation += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(mut p) = self.redo.pop() else { return false };
        for ch in p.changes.iter_mut() {
            self.apply(ch, true);
        }
        self.after_changes(&p.changes, p.structural);
        self.undo.push(p);
        self.generation += 1;
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Forget the undo history (after loading a file or building a template).
    pub(crate) fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.pending.clear();
        self.batched = None;
    }

    // -----------------------------------------------------------------------
    // Recalculation

    /// NOW() as a serial in this workbook's date system.
    fn now_serial(&self) -> f64 {
        let now = Local::now().naive_local();
        let day = date::serial_from_naive(now.date(), self.date1904).unwrap_or(0.0);
        day + now.num_seconds_from_midnight() as f64 / 86_400.0
    }

    /// Rebuild the dependency graph from every formula and recalculate all
    /// of them: after loading, after structural edits, and for F9.
    pub fn recalc_all(&mut self) {
        self.spills.clear_all(&mut self.sheets);
        self.rebuild_graph();
        self.recalc(&[], true);
        self.stale = false;
        self.generation += 1;
    }

    fn rebuild_graph(&mut self) {
        self.calc.clear();
        for s in 0..self.sheets.len() {
            let formulas: Vec<(CellRef, String)> =
                self.sheets[s].all_cells().filter_map(|(c, cell)| cell.formula.clone().map(|f| (c, f))).collect();
            for (c, src) in formulas {
                let parsed = parser::parse(&src, s, &BookResolver { sheets: &self.sheets, names: &self.names }, 0).ok();
                self.calc.set(s, c, parsed);
            }
        }
    }

    /// Recalculate what depends on `changed` (or everything).
    fn recalc(&mut self, changed: &[(usize, CellRef)], all: bool) {
        let mut changed = changed.to_vec();
        let mut all = all;
        // A spill changes the cells it fills, and what reads them is
        // recalculated in a further pass; a chain of spills feeding spills
        // ends well before this bound.
        for _ in 0..16 {
            let spilled = self.recalc_pass(&changed, all);
            if spilled.is_empty() {
                break;
            }
            changed = spilled;
            all = false;
        }
    }

    /// One pass of the plan; gives back the cells spills filled or emptied.
    fn recalc_pass(&mut self, changed: &[(usize, CellRef)], all: bool) -> Vec<(usize, CellRef)> {
        use crate::formula::array::spill::{Top, eval_spill};
        let plan = self.calc.plan(changed, all);
        let mut spilled = Vec::new();
        if plan.is_empty() {
            return spilled;
        }
        let now = self.now_serial();
        let opts = self.calc_options();
        let mut plan = plan.into_iter().peekable();
        while let Some(step) = plan.next() {
            if opts.iterate
                && let Step::Circular(first) = step
            {
                // The whole circle, repeated until it settles.
                let mut group = vec![first];
                while let Some(Step::Circular(f)) = plan.peek() {
                    group.push(*f);
                    plan.next();
                }
                self.iterate(&group, opts, now);
                continue;
            }
            let (fid, circular) = match step {
                Step::Eval(f) => (f, false),
                Step::Circular(f) => (f, true),
            };
            let (s, c, expr) = self.calc.slot(fid);
            let top = if circular {
                Top::One(Value::Error(crate::value::CellError::Circular))
            } else {
                let mut cx = Ctx { sheets: &self.sheets, sheet: s, cell: c, date1904: self.date1904, now, rng: &mut self.rng };
                eval_spill(&mut cx, expr)
            };
            if self.sheets[s].get(c).is_none() {
                continue;
            }
            let (v, moved) = self.spills.place(&mut self.sheets, s, c, top);
            spilled.extend(moved.into_iter().map(|m| (s, m)));
            if let Some(cell) = self.sheets[s].get_mut(c) {
                cell.value = v;
            }
        }
        spilled
    }

    /// Evaluate a circle of formulas over and over, each from the others'
    /// last results, until no number moves by more than the allowed change
    /// or the repeats run out, as Excel's iterative calculation does.
    fn iterate(&mut self, group: &[crate::calc::Fid], opts: CalcOptions, now: f64) {
        for _ in 0..opts.max_iterations.max(1) {
            let mut moved: f64 = 0.0;
            for &fid in group {
                let (s, c, expr) = self.calc.slot(fid);
                let mut cx = Ctx { sheets: &self.sheets, sheet: s, cell: c, date1904: self.date1904, now, rng: &mut self.rng };
                let v = cx.eval_top(expr);
                if let Some(cell) = self.sheets[s].get_mut(c) {
                    moved = moved.max(match (&cell.value, &v) {
                        (Value::Number(a), Value::Number(b)) => (a - b).abs(),
                        (a, b) if a == b => 0.0,
                        _ => f64::INFINITY,
                    });
                    cell.value = v;
                }
            }
            if moved <= opts.max_change {
                break;
            }
        }
    }

    /// Parse formula source as it would be stored in a cell.
    pub(crate) fn parse_formula(&self, sheet: usize, src: &str) -> Result<(), String> {
        parser::parse(src, sheet, &BookResolver { sheets: &self.sheets, names: &self.names }, 0).map(|_| ())
    }

    /// Every (sheet, cell) holding a formula, with its source.
    pub(crate) fn all_formulas(&self) -> Vec<(usize, CellRef, String)> {
        let mut out = Vec::new();
        for (i, s) in self.sheets.iter().enumerate() {
            out.extend(s.all_cells().filter_map(|(c, cell)| cell.formula.clone().map(|f| (i, c, f))));
        }
        out
    }

    /// The cell at a position, or a blank carrying the style the position
    /// shows (from its row or column).
    pub(crate) fn cell_or_blank(&self, sheet: usize, c: CellRef) -> Cell {
        self.sheets[sheet].get(c).cloned().unwrap_or_else(|| Cell { style: self.sheets[sheet].style_id_at(c), ..Cell::default() })
    }

    /// How many formulas the dependency graph holds (formulas that failed to
    /// parse when loaded are not counted).
    pub fn formula_count(&self) -> usize {
        self.calc.len()
    }

    /// Names of sheets, for uniqueness checks.
    pub(crate) fn sheet_names(&self) -> HashSet<String> {
        self.sheets.iter().map(|s| s.name.to_lowercase()).collect()
    }
}
