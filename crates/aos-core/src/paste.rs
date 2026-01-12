//! Paste Special: which parts of a copy to paste (formulas, values, formats,
//! notes, validation, column widths), arithmetic with what is already there,
//! skipping blanks, transposing, linking, filling a selection with copies of
//! the block, and the HTML clipboard flavour Excel, LibreOffice, Google Sheets
//! and browsers read and write.
//!
//! Owned by WP12 (with `aos-app/src/clipboard.rs`). Every paste here is one
//! undo step.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, Clip, SheetMeta};
use crate::edit::{parse_delimited, tsv_field};
use crate::formula::lexer::{Area, AreaKind, Pt, Tok, sheet_prefix, tokenize};
use crate::formula::rewrite::{Edit, adjust_for_copy, normalize};
use crate::input::{Entry, parse_entry};
use crate::notes::{Hyperlink, Note};
use crate::rules::{ConditionalFormat, SheetRules, Validation};
use crate::sheet::{Cell, SheetPart};
use crate::style::{Border, BorderStyle, Borders, HAlign, Rgb, Style, VAlign};
use crate::value::{CellError, Value};

/// A paste never fills more cells than this by repeating the block; a
/// selection bigger than that takes one copy at its top-left.
const TILE_LIMIT: u64 = 4_000_000;

/// The Paste choices of Excel's Paste Special dialog, and two more the paste
/// options menu offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Paste {
    #[default]
    All,
    Formulas,
    Values,
    Formats,
    /// Comments and Notes.
    Notes,
    Validation,
    AllUsingSourceTheme,
    AllExceptBorders,
    ColumnWidths,
    FormulasAndNumberFormats,
    ValuesAndNumberFormats,
    AllMergingConditionalFormats,
    /// Keep Source Column Widths: everything, and the widths too.
    KeepSourceColumnWidths,
    /// Values and Source Formatting: the values, with every format.
    ValuesAndSourceFormatting,
}

impl Paste {
    /// The dialog's choices, in its two columns read down.
    pub const DIALOG: [Paste; 12] = [
        Paste::All,
        Paste::Formulas,
        Paste::Values,
        Paste::Formats,
        Paste::Notes,
        Paste::Validation,
        Paste::AllUsingSourceTheme,
        Paste::AllExceptBorders,
        Paste::ColumnWidths,
        Paste::FormulasAndNumberFormats,
        Paste::ValuesAndNumberFormats,
        Paste::AllMergingConditionalFormats,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Paste::All => "All",
            Paste::Formulas => "Formulas",
            Paste::Values => "Values",
            Paste::Formats => "Formats",
            Paste::Notes => "Comments and Notes",
            Paste::Validation => "Validation",
            Paste::AllUsingSourceTheme => "All using Source theme",
            Paste::AllExceptBorders => "All except borders",
            Paste::ColumnWidths => "Column widths",
            Paste::FormulasAndNumberFormats => "Formulas and number formats",
            Paste::ValuesAndNumberFormats => "Values and number formats",
            Paste::AllMergingConditionalFormats => "All merging conditional formats",
            Paste::KeepSourceColumnWidths => "Keep Source Column Widths",
            Paste::ValuesAndSourceFormatting => "Values and Source Formatting",
        }
    }

    /// Whether this choice takes anything of the cells' contents, which is
    /// what an operation works on.
    pub fn takes_contents(self) -> bool {
        plan(self).contents != Contents::Keep
    }
}

/// Arithmetic between what is pasted and what is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Operation {
    #[default]
    None,
    Add,
    Subtract,
    Multiply,
    Divide,
}

impl Operation {
    pub const ALL: [Operation; 5] = [Operation::None, Operation::Add, Operation::Subtract, Operation::Multiply, Operation::Divide];

    pub fn label(self) -> &'static str {
        match self {
            Operation::None => "None",
            Operation::Add => "Add",
            Operation::Subtract => "Subtract",
            Operation::Multiply => "Multiply",
            Operation::Divide => "Divide",
        }
    }

    fn symbol(self) -> Option<char> {
        match self {
            Operation::None => None,
            Operation::Add => Some('+'),
            Operation::Subtract => Some('-'),
            Operation::Multiply => Some('*'),
            Operation::Divide => Some('/'),
        }
    }

    fn apply(self, a: f64, b: f64) -> Value {
        match self {
            Operation::None => Value::Number(b),
            Operation::Add => Value::Number(a + b),
            Operation::Subtract => Value::Number(a - b),
            Operation::Multiply => Value::Number(a * b),
            Operation::Divide if b == 0.0 => Value::Error(CellError::Div0),
            Operation::Divide => Value::Number(a / b),
        }
    }
}

/// Everything the Paste Special dialog asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PasteSpecial {
    pub paste: Paste,
    pub operation: Operation,
    pub skip_blanks: bool,
    pub transpose: bool,
}

impl PasteSpecial {
    pub fn new(paste: Paste) -> Self {
        PasteSpecial { paste, ..PasteSpecial::default() }
    }
}

/// What a copy carries besides its cells: notes and links, validation,
/// conditional formats, merged cells and column widths, every position
/// relative to the copied range's top-left.
#[derive(Clone, Debug, Default)]
pub struct Carried {
    /// The sheet copied from, by name, for Paste Link. Empty when the copy
    /// came from another program.
    pub sheet: String,
    /// The range copied.
    pub range: Range,
    notes: Vec<(CellRef, Note)>,
    links: Vec<(CellRef, Hyperlink)>,
    /// Each rule cut down to the copied range, and where its formulas were
    /// anchored on the sheet.
    conditional: Vec<(ConditionalFormat, CellRef)>,
    validations: Vec<(Validation, CellRef)>,
    merges: Vec<Range>,
    widths: Vec<f32>,
}

impl Carried {
    /// Whether Paste Link can point at the copy: it came from this workbook.
    pub fn linkable(&self) -> bool {
        !self.sheet.is_empty()
    }
}

/// The parts of a paste, as each choice combines them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contents {
    Keep,
    Formulas,
    Values,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Looks {
    Keep,
    All,
    NoBorders,
    NumberFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rules {
    Keep,
    Replace,
    Merge,
}

#[derive(Clone, Copy, Debug)]
struct Plan {
    contents: Contents,
    looks: Looks,
    /// Notes and links come along (and, with the contents, replace the ones
    /// in the paste area).
    notes: bool,
    validation: bool,
    conditional: Rules,
    merges: bool,
    widths: bool,
}

fn plan(p: Paste) -> Plan {
    let all = Plan {
        contents: Contents::Formulas,
        looks: Looks::All,
        notes: true,
        validation: true,
        conditional: Rules::Replace,
        merges: true,
        widths: false,
    };
    let none = Plan {
        contents: Contents::Keep,
        looks: Looks::Keep,
        notes: false,
        validation: false,
        conditional: Rules::Keep,
        merges: false,
        widths: false,
    };
    match p {
        Paste::All | Paste::AllUsingSourceTheme => all,
        Paste::AllExceptBorders => Plan { looks: Looks::NoBorders, ..all },
        Paste::AllMergingConditionalFormats => Plan { conditional: Rules::Merge, ..all },
        Paste::KeepSourceColumnWidths => Plan { widths: true, ..all },
        Paste::Formulas => Plan { contents: Contents::Formulas, ..none },
        Paste::Values => Plan { contents: Contents::Values, ..none },
        Paste::FormulasAndNumberFormats => Plan { contents: Contents::Formulas, looks: Looks::NumberFormat, ..none },
        Paste::ValuesAndNumberFormats => Plan { contents: Contents::Values, looks: Looks::NumberFormat, ..none },
        Paste::ValuesAndSourceFormatting => {
            Plan { contents: Contents::Values, looks: Looks::All, conditional: Rules::Replace, merges: true, ..none }
        }
        Paste::Formats => Plan { looks: Looks::All, conditional: Rules::Replace, merges: true, ..none },
        Paste::Notes => Plan { notes: true, ..none },
        Paste::Validation => Plan { validation: true, ..none },
        Paste::ColumnWidths => Plan { widths: true, ..none },
    }
}

/// What a pasted cell ends up holding.
enum Content {
    Empty,
    Value(Value),
    Formula(String),
}

/// Where the copies of a block `h` rows by `w` columns go for a paste into
/// `target`: once at its top-left, or, when the target is a whole multiple
/// of the block, as many times as fill it, the way Excel repeats a copy (one
/// copied cell fills a whole selection).
fn origins(target: Range, h: u32, w: u32) -> Vec<CellRef> {
    let (rows, cols) = (target.rows(), target.cols());
    let once = target.is_whole_cols()
        || target.is_whole_rows()
        || target.area() > TILE_LIMIT
        || rows % h != 0
        || cols % w != 0
        || (rows == h && cols == w);
    if once {
        return vec![target.start];
    }
    let mut out = Vec::new();
    for i in 0..rows / h {
        for j in 0..cols / w {
            out.extend(target.start.offset(i64::from(i * h), i64::from(j * w)));
        }
    }
    out
}

/// The cells a block `h` by `w` covers from `at`, cut at the sheet's edge.
fn area_at(at: CellRef, h: u32, w: u32) -> Range {
    let end = CellRef::new((at.row + h - 1).min(MAX_ROWS - 1), (at.col + w - 1).min(MAX_COLS - 1));
    Range::new(at, end)
}

/// A position inside a copied block, put down at `at`, its row and column
/// exchanged when transposing.
fn place(rel: CellRef, at: CellRef, transpose: bool) -> Option<CellRef> {
    let (r, c) = if transpose { (rel.col, rel.row) } else { (rel.row, rel.col) };
    at.offset(i64::from(r), i64::from(c))
}

fn place_range(rel: Range, at: CellRef, transpose: bool) -> Option<Range> {
    Some(Range::new(place(rel.start, at, transpose)?, place(rel.end, at, transpose)?))
}

/// A range with a hole taken out of it, as up to four rectangles.
fn subtract(r: Range, hole: &Range) -> Vec<Range> {
    let Some(i) = r.intersection(hole) else { return vec![r] };
    let mut out = Vec::new();
    if i.start.row > r.start.row {
        out.push(Range::new(r.start, CellRef::new(i.start.row - 1, r.end.col)));
    }
    if i.end.row < r.end.row {
        out.push(Range::new(CellRef::new(i.end.row + 1, r.start.col), r.end));
    }
    if i.start.col > r.start.col {
        out.push(Range::new(CellRef::new(i.start.row, r.start.col), CellRef::new(i.end.row, i.start.col - 1)));
    }
    if i.end.col < r.end.col {
        out.push(Range::new(CellRef::new(i.start.row, i.end.col + 1), CellRef::new(i.end.row, r.end.col)));
    }
    out
}

/// The offset from one cell to another.
fn delta(from: CellRef, to: CellRef) -> (i64, i64) {
    (i64::from(to.row) - i64::from(from.row), i64::from(to.col) - i64::from(from.col))
}

/// Rules whose anchor moved from `from` to `to`, their relative references
/// moved with it: Excel keeps a rule's formulas written for the top-left
/// cell of the ranges it applies to.
fn reanchor(mut rules: SheetRules, from: CellRef, to: CellRef) -> SheetRules {
    let (dr, dc) = delta(from, to);
    if (dr, dc) != (0, 0) {
        rules.rewrite("", &Edit::Shift { dr, dc });
    }
    rules
}

/// Take `area` out of every conditional format (or every validation rule),
/// re-anchoring what is left.
fn cut_out(rules: &mut SheetRules, area: &Range, conditional: bool) {
    if conditional {
        let mut kept = Vec::new();
        for mut cf in std::mem::take(&mut rules.conditional) {
            let anchor = cf.anchor();
            cf.ranges = cf.ranges.iter().flat_map(|r| subtract(*r, area)).collect();
            if !cf.ranges.is_empty() {
                let to = cf.anchor();
                kept.extend(reanchor(SheetRules { conditional: vec![cf], ..SheetRules::default() }, anchor, to).conditional);
            }
        }
        rules.conditional = kept;
    } else {
        let mut kept = Vec::new();
        for mut v in std::mem::take(&mut rules.validations) {
            let anchor = v.ranges.first().map(|r| r.start).unwrap_or_default();
            v.ranges = v.ranges.iter().flat_map(|r| subtract(*r, area)).collect();
            if let Some(to) = v.ranges.first().map(|r| r.start) {
                kept.extend(reanchor(SheetRules { validations: vec![v], ..SheetRules::default() }, anchor, to).validations);
            }
        }
        rules.validations = kept;
    }
}

/// Formula source transposed from the cell `from` to the cell `to`: a fully
/// relative reference has its row and column offsets exchanged, so a
/// formula pointing at the cell above points at the cell to the left once
/// transposed, as Excel does; any other reference moves as a copy would.
fn transpose_formula(src: &str, from: CellRef, to: CellRef) -> String {
    let Ok(tokens) = tokenize(src) else { return src.to_string() };
    let (dr, dc) = delta(from, to);
    let (fr, fc) = (i64::from(from.row), i64::from(from.col));
    let (tr, tc) = (i64::from(to.row), i64::from(to.col));
    let mut out = String::with_capacity(src.len());
    let mut last = 0;
    for t in &tokens {
        let Tok::Ref(sheet, area) = &t.tok else { continue };
        let flip = |p: Pt| -> Option<Pt> {
            let (pr, pc) = (i64::from(p.row), i64::from(p.col));
            let (row, col) = match area.kind {
                AreaKind::Cell | AreaKind::Range if !p.row_abs && !p.col_abs => (tr + (pc - fc), tc + (pr - fr)),
                kind => (
                    if p.row_abs || kind == AreaKind::Cols { pr } else { pr + dr },
                    if p.col_abs || kind == AreaKind::Rows { pc } else { pc + dc },
                ),
            };
            let at = CellRef::new(0, 0).offset(row, col)?;
            Some(Pt { row: at.row, col: at.col, ..p })
        };
        let text = match (flip(area.a), flip(area.b)) {
            (Some(a), Some(b)) => {
                format!("{}{}", sheet.as_deref().map(sheet_prefix).unwrap_or_default(), Area { kind: area.kind, a, b }.text())
            }
            _ => "#REF!".to_string(),
        };
        out.push_str(&src[last..t.span.start]);
        out.push_str(&text);
        last = t.span.end;
    }
    out.push_str(&src[last..]);
    out
}

/// A number as formula text, bracketed when negative.
fn number_text(n: f64) -> String {
    if n < 0.0 { format!("({n})") } else { format!("{n}") }
}

/// What pasting `content` with an operation onto `target` leaves there, or
/// None to leave the target as it is (text on either side, or nothing
/// pasted onto nothing).
fn operate(op: Operation, target: &Cell, content: Content) -> Option<Content> {
    let Some(sym) = op.symbol() else { return Some(content) };
    let operand = match &content {
        Content::Empty if target.is_blank() => return None,
        Content::Empty => number_text(0.0),
        Content::Value(Value::Number(n)) => number_text(*n),
        Content::Formula(f) => format!("({f})"),
        Content::Value(_) => return None,
    };
    if let Some(f) = &target.formula {
        return Some(Content::Formula(format!("({f}){sym}{operand}")));
    }
    let t = match &target.value {
        Value::Empty => 0.0,
        Value::Number(n) => *n,
        _ => return None,
    };
    Some(match content {
        Content::Formula(_) => Content::Formula(format!("{}{sym}{operand}", number_text(t))),
        Content::Value(Value::Number(n)) => Content::Value(op.apply(t, n)),
        _ => Content::Value(op.apply(t, 0.0)),
    })
}

impl Book {
    /// What a copy of `r` carries besides its cells, for Paste Special and
    /// Format Painter.
    pub fn carry(&self, sheet: usize, r: Range) -> Carried {
        let s = &self.sheets[sheet];
        let rel = |c: CellRef| CellRef::new(c.row - r.start.row, c.col - r.start.col);
        let inside = |ranges: &[Range]| -> Vec<Range> {
            ranges.iter().filter_map(|x| x.intersection(&r)).map(|x| Range::new(rel(x.start), rel(x.end))).collect()
        };
        Carried {
            sheet: s.name.clone(),
            range: r,
            notes: s.notes.notes.iter().filter(|(c, _)| r.contains(**c)).map(|(c, n)| (rel(*c), n.clone())).collect(),
            links: s.notes.links.iter().filter(|(c, _)| r.contains(**c)).map(|(c, l)| (rel(*c), l.clone())).collect(),
            conditional: s
                .rules
                .conditional
                .iter()
                .filter_map(|cf| {
                    let pieces = inside(&cf.ranges);
                    (!pieces.is_empty()).then(|| (ConditionalFormat { ranges: pieces, ..cf.clone() }, cf.anchor()))
                })
                .collect(),
            validations: s
                .rules
                .validations
                .iter()
                .filter_map(|v| {
                    let pieces = inside(&v.ranges);
                    let anchor = v.ranges.first()?.start;
                    (!pieces.is_empty()).then(|| (Validation { ranges: pieces, ..v.clone() }, anchor))
                })
                .collect(),
            merges: s.merges.iter().filter(|m| r.contains_range(m)).map(|m| Range::new(rel(m.start), rel(m.end))).collect(),
            widths: (r.start.col..=r.end.col).map(|c| s.cols.size(c)).collect(),
        }
    }

    /// Paste a clip into `target` as Paste Special says, as one undo step,
    /// and give back the cells it covered. A target that is a whole multiple
    /// of the copied block takes as many copies as fill it; anything else
    /// takes one copy at its top-left. Formulas are re-pointed by the
    /// distance moved (exchanging rows and columns when transposing); what
    /// `carried` holds goes with the cells when the choice includes it.
    pub fn paste_special(&mut self, sheet: usize, target: Range, clip: &Clip, carried: Option<&Carried>, how: PasteSpecial) -> Range {
        let plan = plan(how.paste);
        let (rows, cols) = (clip.origin.rows(), clip.origin.cols());
        let (h, w) = if how.transpose { (cols, rows) } else { (rows, cols) };
        let origins = origins(target, h, w);
        let source: BTreeMap<(u32, u32), (&Cell, &Style)> =
            clip.cells.iter().map(|(r, c, cell, style)| ((*r, *c), (cell, style))).collect();
        let mut out = Vec::new();
        let touches_cells = plan.contents != Contents::Keep || plan.looks != Looks::Keep;
        for &at in origins.iter().filter(|_| touches_cells) {
            for br in 0..h {
                for bc in 0..w {
                    let Some(pos) = at.offset(i64::from(br), i64::from(bc)) else { continue };
                    let (sr, sc) = if how.transpose { (bc, br) } else { (br, bc) };
                    let from = CellRef::new(clip.origin.start.row + sr, clip.origin.start.col + sc);
                    let src = source.get(&(sr, sc)).copied();
                    if how.skip_blanks && src.is_none_or(|(cell, _)| cell.is_blank()) {
                        continue;
                    }
                    let mut cell = self.cell_or_blank(sheet, pos);
                    if plan.contents != Contents::Keep {
                        let content = match src {
                            None => Content::Empty,
                            Some((c, _)) => match (&c.formula, plan.contents) {
                                (Some(f), Contents::Formulas) if how.transpose => Content::Formula(transpose_formula(f, from, pos)),
                                (Some(f), Contents::Formulas) => {
                                    let (dr, dc) = delta(from, pos);
                                    Content::Formula(adjust_for_copy(f, dr, dc))
                                }
                                _ if c.value.is_empty() => Content::Empty,
                                _ => Content::Value(c.value.clone()),
                            },
                        };
                        // Rich text goes with the cell when the cell itself is
                        // what is pasted.
                        let rich = src
                            .filter(|(c, _)| plan.contents == Contents::Formulas && how.operation == Operation::None && c.formula.is_none())
                            .and_then(|(c, _)| c.rich.clone());
                        match operate(how.operation, &cell, content) {
                            None => {}
                            Some(Content::Empty) => {
                                cell.value = Value::Empty;
                                cell.formula = None;
                                cell.rich = None;
                            }
                            Some(Content::Value(v)) => {
                                cell.value = v;
                                cell.formula = None;
                                cell.rich = rich;
                            }
                            Some(Content::Formula(f)) => {
                                cell.formula = Some(f);
                                cell.value = Value::Empty;
                                cell.rich = None;
                            }
                        }
                    }
                    let look = src.map(|(_, s)| s.clone()).unwrap_or_default();
                    cell.style = match plan.looks {
                        Looks::Keep => cell.style,
                        Looks::All => self.styles.intern(look),
                        Looks::NoBorders => {
                            let borders = self.styles.get(cell.style).borders;
                            self.styles.intern(Style { borders, ..look })
                        }
                        Looks::NumberFormat => self.styles.derive(cell.style, &|s: &mut Style| s.num_fmt = look.num_fmt.clone()),
                    };
                    out.push((pos, Some(cell)));
                }
            }
        }
        self.exec_cells(sheet, out);
        if let Some(carried) = carried {
            let areas: Vec<(CellRef, Range)> = origins.iter().map(|&at| (at, area_at(at, h, w))).collect();
            self.exec_meta(sheet, |m| paste_meta(m, carried, plan, &areas, how.transpose));
        }
        self.commit(false);
        let last = origins.last().copied().unwrap_or(target.start);
        Range::new(target.start, area_at(last, h, w).end)
    }

    /// Paste Link: formulas in `target` pointing at the copied cells,
    /// relative as Excel writes them, with the sheet named when it is
    /// another one. One undo step; gives back the cells covered.
    pub fn paste_link(&mut self, sheet: usize, target: Range, carried: &Carried) -> Range {
        let r = carried.range;
        let prefix = if self.sheets[sheet].name == carried.sheet { String::new() } else { sheet_prefix(&carried.sheet) };
        let origins = origins(target, r.rows(), r.cols());
        let mut out = Vec::new();
        for &at in &origins {
            for i in 0..r.rows() {
                for j in 0..r.cols() {
                    let Some(pos) = at.offset(i64::from(i), i64::from(j)) else { continue };
                    let mut cell = self.cell_or_blank(sheet, pos);
                    cell.formula = Some(format!("{prefix}{}", CellRef::new(r.start.row + i, r.start.col + j).a1()));
                    cell.value = Value::Empty;
                    cell.rich = None;
                    out.push((pos, Some(cell)));
                }
            }
        }
        self.exec_cells(sheet, out);
        self.commit(false);
        let last = origins.last().copied().unwrap_or(target.start);
        Range::new(target.start, area_at(last, r.rows(), r.cols()).end)
    }

    /// Paste another program's text (tab-separated rows) into `target`, each
    /// field typed as if entered by hand, repeated to fill a target that is a
    /// whole multiple of it. One undo step; gives back the cells covered.
    pub fn paste_text_into(&mut self, sheet: usize, target: Range, text: &str) -> Range {
        let rows = parse_delimited(text, '\t');
        let h = (rows.len() as u32).max(1);
        let w = (rows.iter().map(Vec::len).max().unwrap_or(1) as u32).max(1);
        let origins = origins(target, h, w);
        let last = origins.last().copied().unwrap_or(target.start);
        let covered = Range::new(target.start, area_at(last, h, w).end);
        if origins.len() == 1 {
            self.paste_text(sheet, target.start, text);
        } else {
            let tiled: Vec<String> = (0..covered.rows())
                .map(|i| {
                    let row = rows.get((i % h) as usize).map_or(&[][..], Vec::as_slice);
                    (0..covered.cols())
                        .map(|j| tsv_field(row.get((j % w) as usize).map_or("", String::as_str), '\t'))
                        .collect::<Vec<_>>()
                        .join("\t")
                })
                .collect();
            self.paste_text(sheet, target.start, &tiled.join("\r\n"));
        }
        covered
    }

    /// Another program's text as a clip put down at `at`, so Paste Special's
    /// choices (transpose, operations, skip blanks) work on it too. Each field
    /// is read as typing it would be; a formula that does not parse is text.
    pub fn clip_from_text(&self, sheet: usize, text: &str, at: CellRef) -> Clip {
        let rows = parse_delimited(text, '\t');
        let h = (rows.len() as u32).max(1);
        let w = (rows.iter().map(Vec::len).max().unwrap_or(1) as u32).max(1);
        let mut cells = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for (c, field) in row.iter().enumerate() {
                let mut style = Style::default();
                let mut cell = Cell::default();
                match parse_entry(field, self.date1904) {
                    Entry::Clear => continue,
                    Entry::Formula(src) if self.parse_formula(sheet, &src).is_ok() => cell.formula = Some(normalize(&src)),
                    Entry::Formula(_) => cell.value = Value::Text(field.clone()),
                    Entry::Value(v, fmt) => {
                        cell.value = v;
                        style.num_fmt = fmt.unwrap_or_default().to_string();
                    }
                }
                cells.push((r as u32, c as u32, cell, style));
            }
        }
        Clip { tsv: text.to_string(), cells, origin: area_at(at, h, w) }
    }

    /// Copy a range as an HTML table with inline styles: fonts, fills,
    /// borders, alignment, merged cells, and the number shown with its value
    /// and format in the attributes Excel reads (`x:num`,
    /// `mso-number-format`), so a paste into Excel, LibreOffice, Google Sheets
    /// or a document keeps how it looked.
    pub fn copy_html(&self, sheet: usize, r: Range) -> String {
        let s = &self.sheets[sheet];
        let merges: Vec<Range> = s.merges.iter().filter(|m| r.contains_range(m)).copied().collect();
        let covered: BTreeSet<CellRef> = merges.iter().flat_map(|m| cells_of(*m).filter(move |c| *c != m.start)).collect();
        let mut out = String::from(HTML_HEAD);
        for col in r.start.col..=r.end.col {
            let px = s.cols.size(col);
            out.push_str(&format!("<col width={} style='width:{}pt'>", px.round(), points(px)));
        }
        for row in r.start.row..=r.end.row {
            let px = s.rows.size(row);
            out.push_str(&format!("<tr height={} style='height:{}pt'>", px.round(), points(px)));
            for col in r.start.col..=r.end.col {
                let c = CellRef::new(row, col);
                if covered.contains(&c) {
                    continue;
                }
                let view = self.view(sheet, c);
                out.push_str("<td");
                if let Some(m) = merges.iter().find(|m| m.start == c) {
                    if m.rows() > 1 {
                        out.push_str(&format!(" rowspan={}", m.rows()));
                    }
                    if m.cols() > 1 {
                        out.push_str(&format!(" colspan={}", m.cols()));
                    }
                }
                if let Value::Number(n) = self.value(sheet, c) {
                    out.push_str(&format!(" x:num=\"{n}\""));
                }
                let css = css_of(view.style, view.color, self.default_font());
                out.push_str(&format!(" style='{}'>", escape(&css).replace('\'', "&#39;")));
                out.push_str(&escape(&view.text).replace('\n', "<br style='mso-data-placement:same-cell;'>"));
                out.push_str("</td>");
            }
            out.push_str("</tr>");
        }
        out.push_str("</table></body></html>");
        out
    }

    /// An HTML table from another program as a clip put down at `at`, its
    /// merged cells carried, so it pastes through `paste_special` like a copy
    /// made here. Text is read as typing it would be (a formula stays text),
    /// unless the table gives the number or marks the cell as text.
    pub fn clip_from_html(&self, table: &HtmlTable, at: CellRef) -> (Clip, Carried) {
        let default_font = self.default_font().to_string();
        let mut cells = Vec::new();
        let mut grid = vec![vec![String::new(); table.cols as usize]; table.rows as usize];
        for hc in &table.cells {
            let mut style = hc.style.clone();
            if style.font.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(&default_font)) {
                style.font = None;
            }
            if style.size == Some(11.0) {
                style.size = None;
            }
            if style.color == Some(0) {
                style.color = None;
            }
            let mut cell = Cell::default();
            if let Some(n) = hc.number {
                cell.value = Value::Number(n);
            } else if style.num_fmt == "@" {
                if !hc.text.is_empty() {
                    cell.value = Value::Text(hc.text.clone());
                }
            } else {
                match parse_entry(&hc.text, self.date1904) {
                    Entry::Clear => {}
                    Entry::Formula(_) => cell.value = Value::Text(hc.text.clone()),
                    Entry::Value(v, fmt) => {
                        cell.value = v;
                        if let (true, Some(f)) = (style.format_code().is_empty(), fmt) {
                            style.num_fmt = f.to_string();
                        }
                    }
                }
            }
            grid[hc.at.row as usize][hc.at.col as usize] = hc.text.clone();
            // A merged cell's other cells take its look, so its borders show.
            if let Some(m) = table.merges.iter().find(|m| m.start == hc.at) {
                for c in cells_of(*m).filter(|c| *c != m.start) {
                    cells.push((c.row, c.col, Cell::default(), style.clone()));
                }
            }
            cells.push((hc.at.row, hc.at.col, cell, style));
        }
        let tsv = grid.iter().map(|row| row.iter().map(|f| tsv_field(f, '\t')).collect::<Vec<_>>().join("\t") + "\r\n").collect();
        let origin = area_at(at, table.rows.max(1), table.cols.max(1));
        let carried = Carried { range: origin, merges: table.merges.clone(), ..Carried::default() };
        (Clip { tsv, cells, origin }, carried)
    }
}

/// Every cell of a range, row by row.
fn cells_of(r: Range) -> impl Iterator<Item = CellRef> {
    (r.start.row..=r.end.row).flat_map(move |row| (r.start.col..=r.end.col).map(move |col| CellRef::new(row, col)))
}

/// The sheet-level parts of a paste, for each copy of the block: merged
/// cells, notes and links, validation, conditional formats, column widths.
fn paste_meta(m: &mut SheetMeta, carried: &Carried, plan: Plan, areas: &[(CellRef, Range)], transpose: bool) {
    for &(at, area) in areas {
        if plan.merges {
            m.merges.retain(|x| !x.intersects(&area));
            m.merges.extend(carried.merges.iter().filter_map(|r| place_range(*r, at, transpose)));
        }
        if plan.notes {
            if plan.contents != Contents::Keep {
                m.notes.notes.retain(|c, _| !area.contains(*c));
                m.notes.links.retain(|c, _| !area.contains(*c));
            }
            for (rel, note) in &carried.notes {
                m.notes.notes.extend(place(*rel, at, transpose).map(|c| (c, note.clone())));
            }
            for (rel, link) in &carried.links {
                m.notes.links.extend(place(*rel, at, transpose).map(|c| (c, link.clone())));
            }
        }
        if plan.validation {
            cut_out(&mut m.rules, &area, false);
            for (v, anchor) in &carried.validations {
                let ranges: Vec<Range> = v.ranges.iter().filter_map(|r| place_range(*r, at, transpose)).collect();
                let Some(first) = ranges.first().map(|r| r.start) else { continue };
                let rules = SheetRules { validations: vec![Validation { ranges, ..v.clone() }], ..SheetRules::default() };
                m.rules.validations.extend(reanchor(rules, *anchor, first).validations);
            }
        }
        if plan.conditional != Rules::Keep {
            if plan.conditional == Rules::Replace {
                cut_out(&mut m.rules, &area, true);
            }
            for (cf, anchor) in &carried.conditional {
                let ranges: Vec<Range> = cf.ranges.iter().filter_map(|r| place_range(*r, at, transpose)).collect();
                let Some(first) = ranges.first().map(|r| r.start) else { continue };
                let rules = SheetRules { conditional: vec![ConditionalFormat { ranges, ..cf.clone() }], ..SheetRules::default() };
                m.rules.conditional.extend(reanchor(rules, *anchor, first).conditional);
            }
        }
        if plan.widths && !transpose {
            for (j, width) in carried.widths.iter().enumerate() {
                let col = at.col + j as u32;
                if col < MAX_COLS {
                    m.cols.set_size(col, col, *width);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- HTML out

const HTML_HEAD: &str = "<html xmlns:o=\"urn:schemas-microsoft-com:office:office\" \
xmlns:x=\"urn:schemas-microsoft-com:office:excel\" xmlns=\"http://www.w3.org/TR/REC-html40\">\
<head><meta http-equiv=Content-Type content=\"text/html; charset=utf-8\">\
<meta name=Generator content=\"Alterion Open Sheets\"></head><body>\
<table border=0 cellpadding=0 cellspacing=0 style='border-collapse:collapse;table-layout:fixed'>";

/// Pixels at 100% as points, as Excel's HTML gives sizes.
fn points(px: f32) -> f32 {
    (px * 0.75 * 100.0).round() / 100.0
}

fn hex(c: Rgb) -> String {
    format!("#{c:06X}")
}

/// Text for HTML: the characters that mean something there escaped.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A number format as a CSS string, Excel's way: quotes and backslashes as
/// escapes, so the attribute around it stays whole.
fn css_string(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\0022 "),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn border_css(b: &Border) -> Option<String> {
    let kind = match b.style {
        BorderStyle::None => return None,
        BorderStyle::Thin => ".5pt solid",
        BorderStyle::Medium => "1.0pt solid",
        BorderStyle::Thick => "1.5pt solid",
        BorderStyle::Dashed => ".5pt dashed",
        BorderStyle::Dotted => ".5pt dotted",
        BorderStyle::Double => "2.0pt double",
        BorderStyle::Hair => ".5pt hairline",
    };
    Some(format!("{kind} {}", hex(b.color.unwrap_or(0))))
}

/// A cell's look as inline CSS. General alignment is left out, so the
/// program pasted into aligns numbers and text its own way, as for typing.
fn css_of(style: &Style, color: Option<Rgb>, default_font: &str) -> String {
    let font = style.font.as_deref().unwrap_or(default_font);
    let mut d = vec![
        format!("font-family:{}", if font.contains(' ') { format!("\"{font}\"") } else { font.to_string() }),
        format!("font-size:{}pt", style.points()),
        format!("color:{}", hex(color.or(style.color).unwrap_or(0))),
    ];
    if style.bold {
        d.push("font-weight:700".into());
    }
    if style.italic {
        d.push("font-style:italic".into());
    }
    match (style.underline, style.strike) {
        (true, true) => d.push("text-decoration:underline line-through".into()),
        (true, false) => d.push("text-decoration:underline".into()),
        (false, true) => d.push("text-decoration:line-through".into()),
        (false, false) => {}
    }
    if let Some(fill) = style.fill {
        d.push(format!("background:{}", hex(fill)));
    }
    let h = match style.h_align {
        HAlign::General => None,
        HAlign::Left | HAlign::Fill => Some("left"),
        HAlign::Center => Some("center"),
        HAlign::CenterAcross => Some("center-across"),
        HAlign::Right => Some("right"),
        HAlign::Justify => Some("justify"),
    };
    d.extend(h.map(|h| format!("text-align:{h}")));
    d.push(
        match style.v_align {
            VAlign::Top => "vertical-align:top",
            VAlign::Center => "vertical-align:middle",
            VAlign::Bottom => "vertical-align:bottom",
        }
        .into(),
    );
    d.push(if style.wrap { "white-space:normal" } else { "white-space:nowrap" }.into());
    if style.indent > 0 {
        d.push(format!("padding-left:{}pt;mso-char-indent-count:{}", u32::from(style.indent) * 9, style.indent));
    }
    let sides = [("top", &style.borders.top), ("right", &style.borders.right), ("bottom", &style.borders.bottom), ("left", &style.borders.left)];
    for (side, b) in sides {
        d.extend(border_css(b).map(|v| format!("border-{side}:{v}")));
    }
    if !style.format_code().is_empty() {
        d.push(format!("mso-number-format:{}", css_string(style.format_code())));
    }
    d.join(";")
}

// ---------------------------------------------------------------- HTML in

/// The first table of an HTML document, laid out on a grid.
#[derive(Clone, Debug, Default)]
pub struct HtmlTable {
    pub rows: u32,
    pub cols: u32,
    /// The cells, each at its top-left.
    pub cells: Vec<HtmlCell>,
    /// Cells spanning more than one row or column, relative to the table.
    pub merges: Vec<Range>,
}

#[derive(Clone, Debug, Default)]
pub struct HtmlCell {
    pub at: CellRef,
    /// The text shown, lines kept.
    pub text: String,
    /// The value, when the table gives it apart from the text.
    pub number: Option<f64>,
    pub style: Style,
}

/// One piece of an HTML document.
enum Node {
    Open { name: String, attrs: Vec<(String, String)> },
    Close(String),
    Text(String),
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// HTML's character references decoded; a non-breaking space is a space.
fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[1..].find(|c: char| c == ';' || c == '&' || c.is_whitespace()).map(|e| e + 1);
        let decoded = end.filter(|&e| rest.as_bytes().get(e) == Some(&b';')).and_then(|e| {
            let name = &rest[1..e];
            let ch = if let Some(num) = name.strip_prefix('#') {
                let n = match num.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok(),
                    None => num.parse().ok(),
                };
                n.and_then(char::from_u32).map(|c| if c == '\u{a0}' { ' ' } else { c })
            } else {
                match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => None,
                }
            };
            ch.map(|c| (c, e + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Split HTML into tags and text. Comments, doctypes and processing
/// instructions are dropped; a style or script element's text is kept whole.
fn nodes(html: &str) -> Vec<Node> {
    let lower = html.to_ascii_lowercase();
    let b = html.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut text_from = 0;
    let flush = |out: &mut Vec<Node>, from: usize, to: usize| {
        if to > from {
            out.push(Node::Text(decode(&html[from..to])));
        }
    };
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let after = b.get(i + 1).copied().unwrap_or(0);
        if lower[i..].starts_with("<!--") {
            flush(&mut out, text_from, i);
            i = lower[i + 4..].find("-->").map_or(b.len(), |e| i + 4 + e + 3);
            text_from = i;
        } else if after == b'!' || after == b'?' {
            flush(&mut out, text_from, i);
            i = lower[i..].find('>').map_or(b.len(), |e| i + e + 1);
            text_from = i;
        } else if after == b'/' {
            flush(&mut out, text_from, i);
            let end = lower[i..].find('>').map_or(b.len(), |e| i + e);
            out.push(Node::Close(lower[i + 2..end].trim().to_string()));
            i = (end + 1).min(b.len());
            text_from = i;
        } else if after.is_ascii_alphabetic() {
            flush(&mut out, text_from, i);
            let (name, attrs, end) = tag(html, &lower, i + 1);
            i = end;
            if name == "style" || name == "script" {
                let stop = lower[i..].find(&format!("</{name}")).map_or(b.len(), |e| i + e);
                out.push(Node::Open { name: name.clone(), attrs });
                out.push(Node::Text(html[i..stop].to_string()));
                out.push(Node::Close(name));
                i = lower[stop..].find('>').map_or(b.len(), |e| stop + e + 1);
            } else {
                out.push(Node::Open { name, attrs });
            }
            text_from = i;
        } else {
            i += 1;
        }
    }
    flush(&mut out, text_from, b.len());
    out
}

/// A start tag from just after its `<`: its name, attributes (names lower
/// case, values decoded) and where it ends.
fn tag(html: &str, lower: &str, from: usize) -> (String, Vec<(String, String)>, usize) {
    let b = html.as_bytes();
    let name_end = (from..b.len()).find(|&j| !(b[j].is_ascii_alphanumeric() || b[j] == b':' || b[j] == b'-')).unwrap_or(b.len());
    let name = lower[from..name_end].to_string();
    let mut attrs = Vec::new();
    let mut j = name_end;
    loop {
        while j < b.len() && (b[j].is_ascii_whitespace() || b[j] == b'/') {
            j += 1;
        }
        if j >= b.len() || b[j] == b'>' {
            return (name, attrs, (j + 1).min(b.len()));
        }
        let start = j;
        while j < b.len() && !(b[j].is_ascii_whitespace() || b[j] == b'=' || b[j] == b'>' || b[j] == b'/') {
            j += 1;
        }
        let key = lower[start..j].to_string();
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut value = String::new();
        if j < b.len() && b[j] == b'=' {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
                let q = b[j];
                let vstart = j + 1;
                let vend = (vstart..b.len()).find(|&k| b[k] == q).unwrap_or(b.len());
                value = decode(&html[vstart..vend]);
                j = (vend + 1).min(b.len());
            } else {
                let vstart = j;
                while j < b.len() && !(b[j].is_ascii_whitespace() || b[j] == b'>') {
                    j += 1;
                }
                value = decode(&html[vstart..j]);
            }
        }
        if !key.is_empty() {
            attrs.push((key, value));
        }
    }
}

/// CSS declarations split at the semicolons outside quotes, so a number
/// format holding one stays whole.
fn declarations(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    for (i, ch) in s.char_indices() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, ';') => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// The rules of a document's style sheets, in order, by lower-case selector.
#[derive(Default)]
struct Css {
    rules: Vec<(String, String)>,
}

impl Css {
    fn add(&mut self, text: &str) {
        let mut text = text.replace("<!--", " ").replace("-->", " ");
        while let Some(start) = text.find("/*") {
            let end = text[start + 2..].find("*/").map_or(text.len(), |e| start + 2 + e + 2);
            text.replace_range(start..end, " ");
        }
        for block in text.split('}') {
            let Some((selectors, decls)) = block.split_once('{') else { continue };
            for sel in selectors.split(',') {
                self.rules.push((sel.trim().to_ascii_lowercase(), decls.to_string()));
            }
        }
    }

    /// What applies to an element of this tag and these classes, least
    /// specific first.
    fn applying(&self, tag: &str, classes: &str) -> Vec<&str> {
        let mut out: Vec<&str> = self.rules.iter().filter(|(s, _)| s == tag).map(|(_, d)| d.as_str()).collect();
        for class in classes.split_whitespace().map(str::to_ascii_lowercase) {
            let (plain, tagged) = (format!(".{class}"), format!("{tag}.{class}"));
            out.extend(self.rules.iter().filter(|(s, _)| *s == plain || *s == tagged).map(|(_, d)| d.as_str()));
        }
        out
    }
}

/// A CSS string's escapes undone: `\0022 ` is a quote, `\.` a full stop.
fn css_unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
            hex.extend(chars.next());
        }
        if hex.is_empty() {
            out.extend(chars.next());
        } else {
            if chars.peek() == Some(&' ') {
                chars.next();
            }
            out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
        }
    }
    out
}

/// A CSS colour: `#rgb`, `#rrggbb`, `rgb()`, or a name. None for
/// transparent and for anything not understood.
fn css_color(v: &str) -> Option<Rgb> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(h) = v.strip_prefix('#') {
        return match h.len() {
            3 => {
                let n = u32::from_str_radix(h, 16).ok()?;
                let (r, g, b) = ((n >> 8) & 0xF, (n >> 4) & 0xF, n & 0xF);
                Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
            }
            6 => u32::from_str_radix(h, 16).ok(),
            _ => None,
        };
    }
    if let Some(args) = v.strip_prefix("rgba(").or_else(|| v.strip_prefix("rgb(")) {
        let parts: Vec<&str> = args.trim_end_matches(')').split([',', ' ', '/']).filter(|p| !p.is_empty()).collect();
        if parts.get(3).and_then(|a| a.parse::<f32>().ok()) == Some(0.0) {
            return None;
        }
        let n = |i: usize| -> Option<u32> {
            let p = parts.get(i)?;
            let x = match p.strip_suffix('%') {
                Some(pc) => pc.parse::<f32>().ok()? * 2.55,
                None => p.parse::<f32>().ok()?,
            };
            Some(x.round().clamp(0.0, 255.0) as u32)
        };
        return Some((n(0)? << 16) | (n(1)? << 8) | n(2)?);
    }
    Some(match v.as_str() {
        "black" | "windowtext" => 0x000000,
        "white" | "window" => 0xFFFFFF,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "lime" => 0x00FF00,
        "blue" => 0x0000FF,
        "yellow" => 0xFFFF00,
        "orange" => 0xFFA500,
        "purple" => 0x800080,
        "gray" | "grey" => 0x808080,
        "silver" => 0xC0C0C0,
        "maroon" => 0x800000,
        "navy" => 0x000080,
        "teal" => 0x008080,
        "olive" => 0x808000,
        "aqua" | "cyan" => 0x00FFFF,
        "fuchsia" | "magenta" => 0xFF00FF,
        _ => return None,
    })
}

/// A CSS length in points.
fn css_points(v: &str) -> Option<f32> {
    let v = v.trim().to_ascii_lowercase();
    let (num, unit) = v.find(|c: char| c.is_ascii_alphabetic() || c == '%').map_or((v.as_str(), ""), |i| (&v[..i], &v[i..]));
    let n: f32 = num.trim().parse().ok()?;
    Some(match unit {
        "pt" => n,
        "px" | "" => n * 0.75,
        "em" | "rem" => n * 12.0,
        "in" => n * 72.0,
        "cm" => n * 72.0 / 2.54,
        "mm" => n * 72.0 / 25.4,
        _ => return None,
    })
}

/// A CSS border value (`.5pt solid #000`, `1px solid black`, `none`).
fn css_border(v: &str) -> Border {
    let mut width = None;
    let mut kind = None;
    let mut color = None;
    for part in v.split_whitespace() {
        let p = part.to_ascii_lowercase();
        match p.as_str() {
            "none" | "hidden" => return Border::default(),
            "thin" => width = Some(0.5),
            "medium" => width = Some(1.0),
            "thick" => width = Some(1.5),
            "solid" | "groove" | "ridge" | "inset" | "outset" => kind = Some(BorderStyle::Thin),
            "dashed" => kind = Some(BorderStyle::Dashed),
            "dotted" => kind = Some(BorderStyle::Dotted),
            "double" => kind = Some(BorderStyle::Double),
            "hairline" => kind = Some(BorderStyle::Hair),
            _ if p.starts_with(|c: char| c.is_ascii_digit() || c == '.') => width = css_points(&p).or(width),
            _ => color = css_color(&p).or(color),
        }
    }
    let style = match kind {
        None => return Border::default(),
        Some(BorderStyle::Thin) => match width.unwrap_or(0.5) {
            w if w <= 0.0 => return Border::default(),
            w if w < 0.9 => BorderStyle::Thin,
            w if w < 1.4 => BorderStyle::Medium,
            _ => BorderStyle::Thick,
        },
        Some(k) => k,
    };
    Border { style, color: color.filter(|c| *c != 0) }
}

/// Excel's names for number formats in `mso-number-format`.
fn named_format(v: &str) -> String {
    match v {
        "General" => String::new(),
        "Short Date" => "m/d/yyyy".into(),
        "Medium Date" => "d-mmm-yy".into(),
        "Short Time" => "h:mm".into(),
        "Medium Time" => "h:mm AM/PM".into(),
        "Long Time" => "h:mm:ss".into(),
        "Percent" => "0.00%".into(),
        "Fixed" => "0.00".into(),
        "Standard" => "#,##0.00".into(),
        "Scientific" => "0.00E+00".into(),
        other => other.to_string(),
    }
}

/// Apply CSS declarations to a look.
fn apply_css(style: &mut Style, decls: &str) {
    for decl in declarations(decls) {
        let Some((prop, value)) = decl.split_once(':') else { continue };
        let prop = prop.trim().to_ascii_lowercase();
        let value = value.trim().trim_end_matches("!important").trim();
        let lower = value.to_ascii_lowercase();
        match prop.as_str() {
            "font-family" => {
                let first = value.split(',').next().unwrap_or("").trim().trim_matches(['"', '\'']);
                if !first.is_empty() && !matches!(first, "sans-serif" | "serif" | "monospace" | "inherit") {
                    style.font = Some(first.to_string());
                }
            }
            "font-size" => style.size = css_points(value).map(|p| (p * 2.0).round() / 2.0).or(style.size),
            "font-weight" => style.bold = lower == "bold" || lower == "bolder" || lower.parse::<u32>().is_ok_and(|w| w >= 600),
            "font-style" => style.italic = lower == "italic" || lower == "oblique",
            "text-decoration" | "text-decoration-line" => {
                style.underline = lower.contains("underline");
                style.strike = lower.contains("line-through");
            }
            "text-underline-style" => style.underline = lower != "none",
            "color" => style.color = css_color(value),
            "background" | "background-color" => style.fill = value.split_whitespace().find_map(css_color),
            "text-align" => {
                style.h_align = match lower.as_str() {
                    "left" | "start" => HAlign::Left,
                    "center" => HAlign::Center,
                    "center-across" => HAlign::CenterAcross,
                    "right" | "end" => HAlign::Right,
                    "justify" => HAlign::Justify,
                    "fill" => HAlign::Fill,
                    _ => HAlign::General,
                }
            }
            "vertical-align" => {
                style.v_align = match lower.as_str() {
                    "top" => VAlign::Top,
                    "middle" | "center" => VAlign::Center,
                    _ => VAlign::Bottom,
                }
            }
            "white-space" => style.wrap = matches!(lower.as_str(), "normal" | "pre-wrap" | "pre-line" | "break-spaces"),
            "mso-char-indent-count" => style.indent = lower.parse::<f32>().map_or(0, |n| n.clamp(0.0, 15.0) as u8),
            "border" => {
                let b = css_border(value);
                style.borders = Borders { left: b, right: b, top: b, bottom: b };
            }
            "border-top" => style.borders.top = css_border(value),
            "border-right" => style.borders.right = css_border(value),
            "border-bottom" => style.borders.bottom = css_border(value),
            "border-left" => style.borders.left = css_border(value),
            "mso-number-format" => style.num_fmt = named_format(&css_unescape(value.trim_matches(['"', '\'']))),
            _ => {}
        }
    }
}

/// HTML's old presentational attributes on a cell.
fn legacy_attrs(style: &mut Style, attrs: &[(String, String)]) {
    if let Some(c) = attr(attrs, "bgcolor").and_then(css_color) {
        style.fill = Some(c);
    }
    if let Some(a) = attr(attrs, "align") {
        apply_css(style, &format!("text-align:{a}"));
    }
    if let Some(a) = attr(attrs, "valign") {
        apply_css(style, &format!("vertical-align:{a}"));
    }
    if attr(attrs, "nowrap").is_some() {
        style.wrap = false;
    }
}

/// Text added to a cell being read: runs of white space are one space,
/// including across the pieces between tags.
fn push_text(cell: &mut HtmlCell, t: &str) {
    let collapsed = t.split(|c: char| c.is_ascii_whitespace()).collect::<Vec<_>>().join(" ");
    let s = if cell.text.is_empty() || cell.text.ends_with([' ', '\n']) { collapsed.trim_start_matches(' ') } else { &collapsed };
    cell.text.push_str(s);
}

/// A cell read to its end: each line trimmed, blank lines at either end
/// dropped.
fn finish(mut cell: HtmlCell) -> HtmlCell {
    cell.text = cell.text.split('\n').map(str::trim).collect::<Vec<_>>().join("\n").trim_matches('\n').to_string();
    cell
}

/// The value a table gives for a cell apart from its text: Excel's `x:num`,
/// LibreOffice's `sdval`, Google Sheets' `data-sheets-value`.
fn given_number(attrs: &[(String, String)]) -> Option<f64> {
    if let Some(n) = attr(attrs, "x:num").or_else(|| attr(attrs, "sdval")).and_then(|v| v.trim().parse().ok()) {
        return Some(n);
    }
    let json = attr(attrs, "data-sheets-value")?;
    let at = json.find("\"3\":")? + 4;
    let rest = json[at..].trim_start();
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    rest[..end].trim().parse().ok()
}

/// Read the first table of an HTML document, as Excel, LibreOffice, Google
/// Sheets and browsers put one on the clipboard: cells by row, spans as
/// merged cells, looks from inline styles, style sheet classes and the old
/// attributes (`bgcolor`, `align`, `<b>`, `<font>`). None when there is no
/// table.
pub fn parse_html(html: &str) -> Option<HtmlTable> {
    let nodes = nodes(html);
    let mut css = Css::default();
    for pair in nodes.windows(2) {
        if let [Node::Open { name, .. }, Node::Text(text)] = pair
            && name == "style"
        {
            css.add(text);
        }
    }
    let mut table = HtmlTable::default();
    let mut depth = 0;
    let mut row: Option<u32> = None;
    let mut taken: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut reading: Option<HtmlCell> = None;
    let mut found = false;
    let done = |reading: &mut Option<HtmlCell>, table: &mut HtmlTable| {
        if let Some(cell) = reading.take() {
            table.cells.push(finish(cell));
        }
    };
    for node in &nodes {
        match node {
            Node::Open { name, .. } if name == "table" => {
                depth += 1;
                found = true;
            }
            Node::Close(name) if name == "table" && depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    done(&mut reading, &mut table);
                    break;
                }
            }
            _ if depth != 1 => {
                // Inside a table inside a cell: its text is the cell's.
                if let (Node::Text(t), Some(cell)) = (node, reading.as_mut()) {
                    push_text(cell, t);
                }
            }
            Node::Open { name, .. } if name == "tr" => {
                done(&mut reading, &mut table);
                row = Some(row.map_or(0, |r| r + 1));
            }
            Node::Open { name, attrs } if name == "td" || name == "th" => {
                done(&mut reading, &mut table);
                let r = *row.get_or_insert(0);
                let mut c = 0;
                while taken.contains(&(r, c)) {
                    c += 1;
                }
                let span = |key: &str| attr(attrs, key).and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, 1000);
                let (rs, cs) = (span("rowspan"), span("colspan"));
                for i in 0..rs {
                    for j in 0..cs {
                        taken.insert((r + i, c + j));
                    }
                }
                if rs > 1 || cs > 1 {
                    table.merges.push(Range::new(CellRef::new(r, c), CellRef::new(r + rs - 1, c + cs - 1)));
                }
                table.rows = table.rows.max(r + rs);
                table.cols = table.cols.max(c + cs);
                let mut style = Style { bold: name == "th", ..Style::default() };
                for decls in css.applying(name, attr(attrs, "class").unwrap_or("")) {
                    apply_css(&mut style, decls);
                }
                legacy_attrs(&mut style, attrs);
                if let Some(inline) = attr(attrs, "style") {
                    apply_css(&mut style, inline);
                }
                reading = Some(HtmlCell { at: CellRef::new(r, c), text: String::new(), number: given_number(attrs), style });
            }
            Node::Close(name) if name == "td" || name == "th" || name == "tr" => done(&mut reading, &mut table),
            Node::Open { name, attrs } => {
                let Some(cell) = reading.as_mut() else { continue };
                match name.as_str() {
                    "br" => cell.text.push('\n'),
                    "p" | "div" | "li" if !cell.text.is_empty() && !cell.text.ends_with('\n') => cell.text.push('\n'),
                    "b" | "strong" => cell.style.bold = true,
                    "i" | "em" => cell.style.italic = true,
                    "u" | "ins" => cell.style.underline = true,
                    "s" | "strike" | "del" => cell.style.strike = true,
                    _ => {}
                }
                if matches!(name.as_str(), "font" | "span" | "b" | "i" | "u" | "a") {
                    for decls in css.applying(name, attr(attrs, "class").unwrap_or("")) {
                        apply_css(&mut cell.style, decls);
                    }
                    if let Some(c) = attr(attrs, "color").and_then(css_color) {
                        cell.style.color = Some(c);
                    }
                    if let Some(face) = attr(attrs, "face").and_then(|f| f.split(',').next()).map(str::trim).filter(|f| !f.is_empty()) {
                        cell.style.font = Some(face.to_string());
                    }
                    if let Some(inline) = attr(attrs, "style") {
                        apply_css(&mut cell.style, inline);
                    }
                }
            }
            Node::Text(t) => {
                if let Some(cell) = reading.as_mut() {
                    push_text(cell, t);
                }
            }
            Node::Close(_) => {}
        }
    }
    (found && table.rows > 0 && table.cols > 0).then_some(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{CfFormat, CfRule};

    fn cell(s: &str) -> CellRef {
        CellRef::parse(s).unwrap()
    }

    fn range(s: &str) -> Range {
        Range::parse(s).unwrap()
    }

    fn text(b: &Book, s: &str) -> String {
        b.view(0, cell(s)).text
    }

    fn formula(b: &Book, s: &str) -> Option<String> {
        b.sheet(0).get(cell(s)).and_then(|c| c.formula.clone())
    }

    /// Give cells a look, as one step.
    fn restyle(b: &mut Book, looks: Vec<(&str, Style)>) {
        let cells = looks
            .into_iter()
            .map(|(at, look)| {
                let mut c = b.cell_or_blank(0, cell(at));
                c.style = b.styles.intern(look);
                (cell(at), Some(c))
            })
            .collect();
        b.edit_cells(0, cells);
    }

    fn thin_top() -> Borders {
        Borders { top: Border { style: BorderStyle::Thin, color: None }, ..Borders::default() }
    }

    fn thick_bottom() -> Borders {
        Borders { bottom: Border { style: BorderStyle::Thick, color: None }, ..Borders::default() }
    }

    /// A1 = 1 in bold on yellow with a note and a thin top border, A2 = A1*2
    /// shown with two decimals; validation and a conditional format over
    /// both; column A 100 wide. C1 holds 5 with a thick bottom border, its
    /// own validation and conditional format.
    fn book() -> Book {
        let mut b = Book::new();
        b.set_input(0, cell("A1"), "1").unwrap();
        b.set_input(0, cell("A2"), "=A1*2").unwrap();
        b.set_input(0, cell("C1"), "5").unwrap();
        restyle(
            &mut b,
            vec![
                ("A1", Style { bold: true, fill: Some(0xFFFF00), borders: thin_top(), ..Style::default() }),
                ("A2", Style { num_fmt: "0.00".into(), ..Style::default() }),
                ("C1", Style { borders: thick_bottom(), ..Style::default() }),
            ],
        );
        b.edit_meta(0, |m| {
            m.notes.notes.insert(cell("A1"), Note { author: "me".into(), text: "hello".into(), ..Note::default() });
            m.rules.validations.push(Validation { ranges: vec![range("A1:A2")], formula1: "A1>0".into(), ..Validation::default() });
            m.rules.validations.push(Validation { ranges: vec![range("C1:C2")], formula1: "C1<9".into(), ..Validation::default() });
            m.rules.conditional.push(ConditionalFormat::new(vec![range("A1:A2")], CfRule::Formula("A1>1".into()), CfFormat::default()));
            m.rules.conditional.push(ConditionalFormat::new(vec![range("C1:C9")], CfRule::Formula("C1=5".into()), CfFormat::default()));
            m.cols.set_size(0, 0, 100.0);
        });
        b
    }

    fn paste(b: &mut Book, at: &str, how: PasteSpecial) -> Range {
        let src = range("A1:A2");
        let clip = b.copy(0, src);
        let carried = b.carry(0, src);
        b.paste_special(0, range(at), &clip, Some(&carried), how)
    }

    fn mode(p: Paste) -> PasteSpecial {
        PasteSpecial::new(p)
    }

    #[test]
    fn all_takes_everything_and_is_one_undo_step() {
        let mut b = book();
        let covered = paste(&mut b, "C1", mode(Paste::All));
        assert_eq!(covered.a1(), "C1:C2");
        assert_eq!(text(&b, "C1"), "1");
        assert_eq!(formula(&b, "C2").as_deref(), Some("C1*2"));
        assert_eq!(text(&b, "C2"), "2.00");
        assert!(b.style_at(0, cell("C1")).bold);
        assert_eq!(b.style_at(0, cell("C1")).borders.bottom.style, BorderStyle::None);
        let s = b.sheet(0);
        assert_eq!(s.notes.notes.get(&cell("C1")).map(|n| n.text.as_str()), Some("hello"));
        // C1:C2's own validation gave way to the pasted one, re-pointed.
        assert!(s.rules.validations.iter().any(|v| v.ranges == vec![range("C1:C2")] && v.formula1 == "C1>0"));
        assert!(!s.rules.validations.iter().any(|v| v.formula1 == "C1<9"));
        // The target's rule keeps the rows below the paste, anchored there.
        assert!(s.rules.conditional.iter().any(|cf| cf.ranges == vec![range("C3:C9")] && cf.rule == CfRule::Formula("C3=5".into())));
        assert!(s.rules.conditional.iter().any(|cf| cf.ranges == vec![range("C1:C2")] && cf.rule == CfRule::Formula("C1>1".into())));
        assert!(b.undo());
        assert_eq!(text(&b, "C1"), "5");
        assert!(!b.sheet(0).notes.notes.contains_key(&cell("C1")));
        assert_eq!(b.sheet(0).rules.validations.len(), 2);
    }

    #[test]
    fn formulas_values_and_formats_each_take_their_part() {
        let mut b = book();
        paste(&mut b, "C1", mode(Paste::Formulas));
        assert_eq!(formula(&b, "C2").as_deref(), Some("C1*2"));
        assert_eq!(b.style_at(0, cell("C1")).borders.bottom.style, BorderStyle::Thick);
        assert!(!b.style_at(0, cell("C1")).bold);
        assert!(!b.sheet(0).notes.notes.contains_key(&cell("C1")));

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::Values));
        assert_eq!(formula(&b, "C2"), None);
        assert_eq!(b.value(0, cell("C2")), &Value::Number(2.0));
        assert_eq!(text(&b, "C2"), "2");

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::Formats));
        assert_eq!(text(&b, "C1"), "5");
        assert!(b.style_at(0, cell("C1")).bold);
        assert_eq!(b.style_at(0, cell("C2")).num_fmt, "0.00");

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::FormulasAndNumberFormats));
        assert_eq!(text(&b, "C2"), "2.00");
        assert!(!b.style_at(0, cell("C1")).bold);
        assert_eq!(b.style_at(0, cell("C1")).borders.bottom.style, BorderStyle::Thick);

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::ValuesAndNumberFormats));
        assert_eq!(formula(&b, "C2"), None);
        assert_eq!(text(&b, "C2"), "2.00");

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::ValuesAndSourceFormatting));
        assert_eq!(formula(&b, "C2"), None);
        assert!(b.style_at(0, cell("C1")).bold);
    }

    #[test]
    fn notes_validation_borders_widths_and_merged_rules() {
        let mut b = book();
        paste(&mut b, "C1", mode(Paste::Notes));
        assert_eq!(text(&b, "C1"), "5");
        assert!(b.sheet(0).notes.notes.contains_key(&cell("C1")));
        assert!(!b.style_at(0, cell("C1")).bold);

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::Validation));
        assert_eq!(text(&b, "C1"), "5");
        assert!(b.sheet(0).rules.validations.iter().any(|v| v.formula1 == "C1>0"));
        assert!(!b.sheet(0).notes.notes.contains_key(&cell("C1")));

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::AllExceptBorders));
        assert!(b.style_at(0, cell("C1")).bold);
        assert_eq!(b.style_at(0, cell("C1")).borders.bottom.style, BorderStyle::Thick);
        assert_eq!(b.style_at(0, cell("C1")).borders.top.style, BorderStyle::None);

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::ColumnWidths));
        assert_eq!(b.sheet(0).cols.size(2), 100.0);
        assert_eq!(text(&b, "C1"), "5");

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::AllMergingConditionalFormats));
        assert!(b.sheet(0).rules.conditional.iter().any(|cf| cf.ranges == vec![range("C1:C9")]));
        assert!(b.sheet(0).rules.conditional.iter().any(|cf| cf.ranges == vec![range("C1:C2")]));

        let mut b = book();
        paste(&mut b, "C1", mode(Paste::KeepSourceColumnWidths));
        assert_eq!(b.sheet(0).cols.size(2), 100.0);
        assert!(b.style_at(0, cell("C1")).bold);
    }

    #[test]
    fn operations_work_on_what_is_there() {
        let run = |op: Operation, target: &str| -> Book {
            let mut b = Book::new();
            b.set_input(0, cell("A1"), "4").unwrap();
            b.set_input(0, cell("A2"), "0").unwrap();
            b.set_input(0, cell("C1"), target).unwrap();
            b.set_input(0, cell("C2"), "7").unwrap();
            let clip = b.copy(0, range("A1:A2"));
            b.paste_special(0, range("C1"), &clip, None, PasteSpecial { paste: Paste::Values, operation: op, ..PasteSpecial::default() });
            b
        };
        assert_eq!(run(Operation::Add, "10").value(0, cell("C1")), &Value::Number(14.0));
        assert_eq!(run(Operation::Subtract, "10").value(0, cell("C1")), &Value::Number(6.0));
        assert_eq!(run(Operation::Multiply, "10").value(0, cell("C1")), &Value::Number(40.0));
        assert_eq!(run(Operation::Divide, "10").value(0, cell("C1")), &Value::Number(2.5));
        assert_eq!(run(Operation::Divide, "10").value(0, cell("C2")), &Value::Error(CellError::Div0));
        // Text is left alone; a formula takes the operation into itself.
        assert_eq!(run(Operation::Add, "abc").value(0, cell("C1")), &Value::Text("abc".into()));
        let b = run(Operation::Multiply, "=2+3");
        assert_eq!(formula(&b, "C1").as_deref(), Some("(2+3)*4"));
        assert_eq!(b.value(0, cell("C1")), &Value::Number(20.0));
    }

    #[test]
    fn skip_blanks_keeps_what_the_blanks_would_cover() {
        let mut b = Book::new();
        b.set_input(0, cell("A1"), "1").unwrap();
        b.set_input(0, cell("A3"), "3").unwrap();
        b.set_input(0, cell("C2"), "keep").unwrap();
        let clip = b.copy(0, range("A1:A3"));
        b.paste_special(0, range("C1"), &clip, None, PasteSpecial { skip_blanks: true, ..PasteSpecial::default() });
        assert_eq!(text(&b, "C1"), "1");
        assert_eq!(text(&b, "C2"), "keep");
        assert_eq!(text(&b, "C3"), "3");
    }

    #[test]
    fn transpose_exchanges_rows_and_columns_in_formulas_too() {
        let mut b = Book::new();
        b.set_input(0, cell("A1"), "1").unwrap();
        b.set_input(0, cell("A2"), "=A1+1").unwrap();
        b.set_input(0, cell("A3"), "=A2+$A$1").unwrap();
        b.set_input(0, cell("B1"), "x").unwrap();
        let clip = b.copy(0, range("A1:B3"));
        let covered = b.paste_special(0, range("D5"), &clip, None, PasteSpecial { transpose: true, ..PasteSpecial::default() });
        assert_eq!(covered.a1(), "D5:F6");
        assert_eq!(text(&b, "D5"), "1");
        assert_eq!(formula(&b, "E5").as_deref(), Some("D5+1"));
        assert_eq!(formula(&b, "F5").as_deref(), Some("E5+$A$1"));
        assert_eq!(text(&b, "F5"), "3");
        assert_eq!(text(&b, "D6"), "x");
        assert_eq!(transpose_formula("SUM(A1:A3)", cell("B1"), cell("D5")), "SUM(D4:F4)");
    }

    #[test]
    fn one_cell_fills_a_selection_and_a_block_repeats_to_fill_a_multiple() {
        let mut b = Book::new();
        b.set_input(0, cell("A1"), "=ROW()").unwrap();
        let clip = b.copy(0, range("A1"));
        let covered = b.paste_special(0, range("C1:D3"), &clip, None, PasteSpecial::default());
        assert_eq!(covered.a1(), "C1:D3");
        assert_eq!(text(&b, "D3"), "3");

        let mut b = Book::new();
        b.set_input(0, cell("A1"), "a").unwrap();
        b.set_input(0, cell("A2"), "b").unwrap();
        let clip = b.copy(0, range("A1:A2"));
        assert_eq!(b.paste_special(0, range("C1:C6"), &clip, None, PasteSpecial::default()).a1(), "C1:C6");
        assert_eq!(text(&b, "C5"), "a");
        assert_eq!(text(&b, "C6"), "b");
        // Not a multiple: one copy at the top-left.
        assert_eq!(b.paste_special(0, range("E1:E3"), &clip, None, PasteSpecial::default()).a1(), "E1:E2");
        assert_eq!(text(&b, "E3"), "");

        let covered = b.paste_text_into(0, range("G1:H2"), "z");
        assert_eq!(covered.a1(), "G1:H2");
        assert_eq!(text(&b, "H2"), "z");
    }

    #[test]
    fn paste_link_points_at_the_copy() {
        let mut b = Book::new();
        b.set_input(0, cell("A1"), "1").unwrap();
        b.set_input(0, cell("B1"), "2").unwrap();
        let carried = b.carry(0, range("A1:B1"));
        b.paste_link(0, range("A3"), &carried);
        assert_eq!(formula(&b, "B3").as_deref(), Some("B1"));
        let other = b.add_sheet(1);
        b.paste_link(other, range("A1"), &carried);
        assert_eq!(b.sheet(other).get(cell("A1")).and_then(|c| c.formula.clone()).as_deref(), Some("Sheet1!A1"));
        assert_eq!(b.value(other, cell("B1")), &Value::Number(2.0));
    }

    #[test]
    fn tsv_reads_quotes_tabs_and_line_breaks_inside_fields() {
        let mut b = Book::new();
        b.paste_text_into(0, range("A1"), "a\t\"b\tc\"\r\n\"line1\nline2\"\t\"say \"\"hi\"\"\"\r\n");
        assert_eq!(b.value(0, cell("A1")), &Value::Text("a".into()));
        assert_eq!(b.value(0, cell("B1")), &Value::Text("b\tc".into()));
        assert_eq!(b.value(0, cell("A2")), &Value::Text("line1\nline2".into()));
        assert_eq!(b.value(0, cell("B2")), &Value::Text("say \"hi\"".into()));
        assert!(b.sheet(0).get(cell("A3")).is_none());
        let clip = b.clip_from_text(0, "1\t=D1+1", cell("D1"));
        b.paste_special(0, range("D1"), &clip, None, PasteSpecial { transpose: true, ..PasteSpecial::default() });
        assert_eq!(formula(&b, "D2").as_deref(), Some("D1+1"));
        assert_eq!(text(&b, "D2"), "2");
    }

    #[test]
    fn a_styled_block_survives_html_both_ways() {
        let mut b = Book::new();
        b.set_input(0, cell("A1"), "Title & <more>").unwrap();
        b.set_input(0, cell("A2"), "1234.5").unwrap();
        b.set_input(0, cell("B2"), "two\nlines").unwrap();
        let look = Style {
            font: Some("Liberation Serif".into()),
            size: Some(14.0),
            bold: true,
            italic: true,
            underline: true,
            color: Some(0xC00000),
            fill: Some(0xDDEBF7),
            h_align: HAlign::Center,
            v_align: VAlign::Top,
            borders: Borders {
                bottom: Border { style: BorderStyle::Medium, color: Some(0x0070C0) },
                left: Border { style: BorderStyle::Dashed, color: None },
                ..Borders::default()
            },
            ..Style::default()
        };
        restyle(
            &mut b,
            vec![
                ("A1", look),
                ("A2", Style { num_fmt: "#,##0.00;[Red]-#,##0.00".into(), ..Style::default() }),
                ("B2", Style { wrap: true, ..Style::default() }),
            ],
        );
        b.edit_meta(0, |m| m.merges.push(range("A1:B1")));
        let html = b.copy_html(0, range("A1:B2"));
        assert!(html.contains("colspan=2"));
        assert!(html.contains("x:num=\"1234.5\""));
        let table = parse_html(&html).unwrap();
        assert_eq!((table.rows, table.cols), (2, 2));

        let mut other = Book::new();
        let (clip, carried) = other.clip_from_html(&table, cell("C3"));
        let covered = other.paste_special(0, range("C3"), &clip, Some(&carried), PasteSpecial::default());
        assert_eq!(covered.a1(), "C3:D4");
        assert_eq!(text(&other, "C3"), "Title & <more>");
        assert_eq!(other.value(0, cell("C4")), &Value::Number(1234.5));
        assert_eq!(other.style_at(0, cell("C4")).num_fmt, "#,##0.00;[Red]-#,##0.00");
        assert_eq!(text(&other, "C4"), "1,234.50");
        assert_eq!(text(&other, "D4"), "two\nlines");
        assert!(other.style_at(0, cell("D4")).wrap);
        assert_eq!(other.sheet(0).merges, vec![range("C3:D3")]);
        let got = other.style_at(0, cell("C3")).clone();
        assert_eq!(got.font.as_deref(), Some("Liberation Serif"));
        assert_eq!(got.size, Some(14.0));
        assert!(got.bold && got.italic && got.underline && !got.strike);
        assert_eq!((got.color, got.fill), (Some(0xC00000), Some(0xDDEBF7)));
        assert_eq!((got.h_align, got.v_align), (HAlign::Center, VAlign::Top));
        assert_eq!(got.borders.bottom, Border { style: BorderStyle::Medium, color: Some(0x0070C0) });
        assert_eq!(got.borders.left.style, BorderStyle::Dashed);
        assert_eq!(got.borders.top.style, BorderStyle::None);
        assert_eq!(other.style_at(0, cell("C4")).h_align, HAlign::General);
    }

    #[test]
    fn html_from_other_programs() {
        // Excel: classes in a style sheet, a hex-escaped format, comments.
        let excel = "Version:0.9\r\nStartHTML:0000000105\r\n<html><head><style><!--\n\
            td {font-family:Calibri, sans-serif; font-size:11.0pt; color:black; mso-number-format:General;}\n\
            .xl65 {font-weight:700; background:#FFFF00; mso-number-format:\"\\0022$\\0022\\#\\,\\#\\#0\\.00\";}\n\
            --></style></head><body><!--StartFragment--><table>\
            <tr><td class=xl65 x:num=\"12.5\">$12.50</td><td>plain&nbsp;text</td></tr>\
            </table><!--EndFragment--></body></html>";
        let t = parse_html(excel).unwrap();
        let a = &t.cells[0];
        assert!(a.style.bold);
        assert_eq!(a.style.fill, Some(0xFFFF00));
        assert_eq!(a.style.font.as_deref(), Some("Calibri"));
        assert_eq!(a.style.num_fmt, "\"$\"#,##0.00");
        assert_eq!(a.number, Some(12.5));
        assert_eq!(t.cells[1].text, "plain text");

        // LibreOffice and browsers: old attributes, inline tags, spans.
        let lo = "<table><tr><td rowspan=2 bgcolor=\"#ff0000\" align=right><b><font color=\"#0000ff\" face=\"DejaVu Sans\">A</font></b></td>\
            <td style=\"border: 1px solid #000000; text-decoration: line-through\">B<br>C</td></tr>\
            <tr><td sdval=\"3\">three</td></tr></table>";
        let t = parse_html(lo).unwrap();
        assert_eq!((t.rows, t.cols), (2, 2));
        assert_eq!(t.merges, vec![range("A1:A2")]);
        let a = &t.cells[0];
        assert_eq!((a.style.fill, a.style.color, a.style.h_align), (Some(0xFF0000), Some(0x0000FF), HAlign::Right));
        assert!(a.style.bold);
        assert_eq!(a.style.font.as_deref(), Some("DejaVu Sans"));
        assert_eq!(t.cells[1].text, "B\nC");
        assert!(t.cells[1].style.strike);
        assert_eq!(t.cells[1].style.borders.left.style, BorderStyle::Thin);
        // The second row's cell goes right of the one spanning down.
        assert_eq!(t.cells[2].at, cell("B2"));
        assert_eq!(t.cells[2].number, Some(3.0));

        // Google Sheets: the value in JSON.
        let g = "<google-sheets-html-origin><table><tr><td data-sheets-value='{\"1\":3,\"3\":0.25}' style=\"font-size:10pt\">25%</td></tr></table>";
        let t = parse_html(g).unwrap();
        assert_eq!(t.cells[0].number, Some(0.25));
        assert_eq!(t.cells[0].style.size, Some(10.0));

        assert!(parse_html("<p>no table here</p>").is_none());
    }

    #[test]
    fn a_hole_leaves_up_to_four_pieces() {
        assert_eq!(subtract(range("A1:C3"), &range("B2")).len(), 4);
        assert_eq!(subtract(range("A1:C3"), &range("E5")), vec![range("A1:C3")]);
        assert!(subtract(range("B2"), &range("A1:C3")).is_empty());
        assert_eq!(subtract(range("A1:A9"), &range("A1:A2")), vec![range("A3:A9")]);
    }
}
