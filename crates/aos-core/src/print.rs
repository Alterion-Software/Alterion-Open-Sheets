//! Printing: the page setup a sheet keeps, cutting a sheet into pages, and
//! drawing the pages as PDF.
//!
//! The PDF uses the base-14 Helvetica family, which every PDF reader has, so
//! no font is embedded and the file stays small. Text is measured with the
//! Adobe metrics for those fonts, which is what lets numbers line up on the
//! right and long text be clipped at the cell edge.
//!
//! The page setup (paper, orientation, margins, scaling, print area, print
//! titles, manual breaks, header and footer) lives on the sheet, as it does
//! in Excel, and is read from and written to the .xlsx with it.

use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str};
use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, Range, col_index, col_name};
use crate::book::Book;
use crate::input::cp1252_code;
use crate::io::parts::SheetSource;
use crate::io::xml::{Ev, tree, walk};
use crate::sheet::{Sheet, SheetPart};
use crate::style::{Border, BorderStyle, HAlign, Rgb, VAlign};

// ---------------------------------------------------------------------------
// The model

/// What a sheet keeps for printing: its page setup, print titles, manual
/// page breaks, header and footer. Changed through `Book::edit_meta`
/// (`m.print`), so every change is one undo step.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SheetPrint {
    /// Rows repeated at the top of every page, first and last.
    pub title_rows: Option<(u32, u32)>,
    /// Columns repeated at the left of every page, first and last.
    pub title_cols: Option<(u32, u32)>,
    /// Manual breaks: a page starts at each of these rows and columns.
    pub row_breaks: Vec<u32>,
    pub col_breaks: Vec<u32>,
    /// Excel's header and footer codes (`&L`, `&C`, `&R`, `&P`, ...).
    pub header: String,
    pub footer: String,
    /// Paper, orientation, margins, scaling and the print area.
    pub setup: PrintSetup,
}

impl SheetPrint {
    /// Add a manual break before row (or column) `at`, or take it away when
    /// there is one. Row 0 and column 0 never take a break.
    pub fn toggle_break(&mut self, rows: bool, at: u32) {
        if at == 0 {
            return;
        }
        let list = if rows { &mut self.row_breaks } else { &mut self.col_breaks };
        match list.binary_search(&at) {
            Ok(i) => {
                list.remove(i);
            }
            Err(i) => list.insert(i, at),
        }
    }
}

/// An index after rows (or columns) `at..at + count` were inserted or
/// deleted; None when it was deleted.
fn shift_index(i: u32, at: u32, count: u32, insert: bool) -> Option<u32> {
    if i < at {
        Some(i)
    } else if insert {
        Some(i + count)
    } else if i >= at + count {
        Some(i - count)
    } else {
        None
    }
}

/// A span of rows (or columns) after an insert or delete; None when all of it
/// was deleted.
fn shift_span((a, b): (u32, u32), at: u32, count: u32, insert: bool) -> Option<(u32, u32)> {
    if insert {
        return Some((shift_index(a, at, count, true)?, shift_index(b, at, count, true)?));
    }
    let end = at + count;
    if a >= at && b < end {
        return None;
    }
    let a2 = if a < at { a } else if a >= end { a - count } else { at };
    let b2 = if b < at { b } else if b >= end { b - count } else { at.saturating_sub(1) };
    (b2 >= a2).then_some((a2, b2))
}

impl SheetPart for SheetPrint {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        let (titles, breaks) =
            if rows { (&mut self.title_rows, &mut self.row_breaks) } else { (&mut self.title_cols, &mut self.col_breaks) };
        *titles = titles.and_then(|t| shift_span(t, at, count, insert));
        *breaks = breaks.iter().filter_map(|&b| shift_index(b, at, count, insert)).filter(|&b| b > 0).collect();
        breaks.dedup();
        if let Some(area) = self.setup.area {
            let span = if rows { (area.start.row, area.end.row) } else { (area.start.col, area.end.col) };
            self.setup.area = shift_span(span, at, count, insert).map(|(a, b)| {
                let mut r = area;
                if rows {
                    r.start.row = a;
                    r.end.row = b;
                } else {
                    r.start.col = a;
                    r.end.col = b;
                }
                r
            });
        }
    }
}

/// Paper sizes, with the numbers .xlsx files give them.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Paper {
    #[default]
    Letter,
    Legal,
    Tabloid,
    Executive,
    A3,
    A4,
    A5,
}

impl Paper {
    pub const ALL: [Paper; 7] = [Paper::Letter, Paper::Legal, Paper::Tabloid, Paper::Executive, Paper::A3, Paper::A4, Paper::A5];

    pub fn name(self) -> &'static str {
        match self {
            Paper::Letter => "Letter",
            Paper::Legal => "Legal",
            Paper::Tabloid => "Tabloid",
            Paper::Executive => "Executive",
            Paper::A3 => "A3",
            Paper::A4 => "A4",
            Paper::A5 => "A5",
        }
    }

    pub fn named(name: &str) -> Option<Paper> {
        Paper::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name))
    }

    /// Width and height in points, portrait.
    pub fn size_pt(self) -> (f32, f32) {
        match self {
            Paper::Letter => (612.0, 792.0),
            Paper::Legal => (612.0, 1008.0),
            Paper::Tabloid => (792.0, 1224.0),
            Paper::Executive => (522.0, 756.0),
            Paper::A3 => (841.89, 1190.55),
            Paper::A4 => (595.28, 841.89),
            Paper::A5 => (419.53, 595.28),
        }
    }

    /// The `paperSize` code of `<pageSetup>`.
    pub fn xlsx_code(self) -> u8 {
        match self {
            Paper::Letter => 1,
            Paper::Tabloid => 3,
            Paper::Legal => 5,
            Paper::Executive => 7,
            Paper::A3 => 8,
            Paper::A4 => 9,
            Paper::A5 => 11,
        }
    }

    pub fn from_xlsx_code(code: u32) -> Paper {
        match code {
            3 => Paper::Tabloid,
            5 => Paper::Legal,
            7 => Paper::Executive,
            8 => Paper::A3,
            9 => Paper::A4,
            11 => Paper::A5,
            _ => Paper::Letter,
        }
    }
}

/// Page margins in inches, as Excel keeps them.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Margins {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    /// From the top edge of the paper to the header.
    pub header: f32,
    /// From the bottom edge of the paper to the footer.
    pub footer: f32,
}

impl Margins {
    /// Excel's three presets.
    pub const NORMAL: Margins = Margins { left: 0.7, right: 0.7, top: 0.75, bottom: 0.75, header: 0.3, footer: 0.3 };
    pub const NARROW: Margins = Margins { left: 0.25, right: 0.25, top: 0.75, bottom: 0.75, header: 0.3, footer: 0.3 };
    pub const WIDE: Margins = Margins { left: 1.0, right: 1.0, top: 1.0, bottom: 1.0, header: 0.5, footer: 0.5 };
    pub const PRESETS: [(&'static str, Margins); 3] =
        [("Normal", Margins::NORMAL), ("Narrow", Margins::NARROW), ("Wide", Margins::WIDE)];

    /// The preset these margins are, if any.
    pub fn preset_name(&self) -> Option<&'static str> {
        let near = |a: f32, b: f32| (a - b).abs() < 0.005;
        Margins::PRESETS
            .iter()
            .find(|(_, m)| {
                near(m.left, self.left)
                    && near(m.right, self.right)
                    && near(m.top, self.top)
                    && near(m.bottom, self.bottom)
                    && near(m.header, self.header)
                    && near(m.footer, self.footer)
            })
            .map(|(n, _)| *n)
    }
}

impl Default for Margins {
    fn default() -> Self {
        Margins::NORMAL
    }
}

/// How a sheet is laid out on paper. Kept on the sheet (`SheetPrint::setup`);
/// the Print page starts from it and writes its choices back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintSetup {
    pub paper: Paper,
    pub landscape: bool,
    pub margins: Margins,
    pub gridlines: bool,
    pub headings: bool,
    /// Percent of normal size, 10 to 400. Used when `fit` is None.
    pub scale: u16,
    /// Shrink to this many pages wide and tall; 0 leaves that direction free.
    pub fit: Option<(u32, u32)>,
    pub center_h: bool,
    pub center_v: bool,
    /// Print only this range.
    pub area: Option<Range>,
    /// The number the first page takes; None counts from 1.
    pub first_page: Option<u32>,
    /// Print every sheet of the book, not only this one. A choice made per
    /// print, never kept.
    #[serde(skip)]
    pub all_sheets: bool,
}

impl Default for PrintSetup {
    fn default() -> Self {
        PrintSetup {
            paper: Paper::Letter,
            landscape: false,
            margins: Margins::NORMAL,
            gridlines: false,
            headings: false,
            scale: 100,
            fit: None,
            center_h: false,
            center_v: false,
            area: None,
            first_page: None,
            all_sheets: false,
        }
    }
}

impl PrintSetup {
    /// Shrink so every column fits across one page.
    pub fn fits_width(&self) -> bool {
        self.fit == Some((1, 0))
    }

    /// The scaling choices Excel offers on its Print page, by name.
    pub fn scaling_name(&self) -> &'static str {
        match self.fit {
            None => "No Scaling",
            Some((1, 1)) => "Fit Sheet on One Page",
            Some((1, 0)) => "Fit All Columns on One Page",
            Some((0, 1)) => "Fit All Rows on One Page",
            Some(_) => "Custom Scaling",
        }
    }
}

/// One printed page: the rows and columns it shows (inclusive), the print
/// titles repeated on it, and the scale they are drawn at.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PageCut {
    pub sheet: usize,
    pub rows: (u32, u32),
    pub cols: (u32, u32),
    pub scale: f32,
    pub title_rows: Option<(u32, u32)>,
    pub title_cols: Option<(u32, u32)>,
}

impl PageCut {
    fn new(sheet: usize, rows: (u32, u32), cols: (u32, u32), scale: f32) -> Self {
        PageCut { sheet, rows, cols, scale, title_rows: None, title_cols: None }
    }
}

/// Points per pixel at 100%, 96 pixels to the inch.
const PT_PER_PX: f32 = 0.75;
const HEAD_ROW_PX: f32 = 20.0;
const HEAD_COL_PX: f32 = 40.0;

pub fn page_size_pt(setup: &PrintSetup) -> (f32, f32) {
    let (w, h) = setup.paper.size_pt();
    if setup.landscape { (h, w) } else { (w, h) }
}

/// The setup sheet `si` prints with: `setup` for the active sheet, its own
/// for the others.
pub fn sheet_setup(book: &Book, active: usize, setup: &PrintSetup, si: usize) -> PrintSetup {
    if si == active { setup.clone() } else { book.sheet(si).print.setup.clone() }
}

/// The part of a sheet that prints: the print area, or the used range
/// widened to take in merges that start inside it.
fn print_range(sheet: &Sheet, area: Option<Range>) -> Option<Range> {
    if let Some(a) = area {
        return Some(a);
    }
    let mut used = sheet.used_range()?;
    for m in &sheet.merges {
        if used.contains(m.start) {
            used = used.union(m);
        }
    }
    Some(used)
}

/// Split `first..=last` into runs whose summed sizes fit the room a run
/// starting at an index has. A run also ends before every manual break.
/// Every run holds at least one entry, so an entry larger than a page gets a
/// page.
fn bands(first: u32, last: u32, size: impl Fn(u32) -> f32, room: impl Fn(u32) -> f32, breaks: &[u32]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut start = first;
    let mut used = 0.0;
    for i in first..=last {
        let s = size(i);
        if i > start && (breaks.binary_search(&i).is_ok() || used + s > room(start)) {
            out.push((start, i - 1));
            start = i;
            used = 0.0;
        }
        used += s;
    }
    out.push((start, last));
    out
}

/// Cut one sheet into pages at one scale.
fn cut_sheet(sheet: &Sheet, si: usize, r: Range, setup: &PrintSetup, scale: f32) -> Vec<PageCut> {
    let (pw, ph) = page_size_pt(setup);
    let m = setup.margins;
    let room_w = (pw - (m.left + m.right) * 72.0).max(36.0);
    let room_h = (ph - (m.top + m.bottom) * 72.0).max(36.0);
    let head_w = if setup.headings { HEAD_COL_PX * PT_PER_PX } else { 0.0 };
    let head_h = if setup.headings { HEAD_ROW_PX * PT_PER_PX } else { 0.0 };
    let col_pt = |c: u32| sheet.cols.size(c) * PT_PER_PX;
    let row_pt = |r: u32| sheet.rows.size(r) * PT_PER_PX;
    let p = &sheet.print;
    let title_w: f32 = p.title_cols.map(|(a, b)| (a..=b).map(col_pt).sum()).unwrap_or(0.0);
    let title_h: f32 = p.title_rows.map(|(a, b)| (a..=b).map(row_pt).sum()).unwrap_or(0.0);
    // Titles are repeated on a page that starts after them; a page that
    // shows them already does not repeat them.
    let repeats = |titles: Option<(u32, u32)>, start: u32| titles.is_some_and(|(_, b)| start > b);
    let col_room = |start: u32| room_w / scale - head_w - if repeats(p.title_cols, start) { title_w } else { 0.0 };
    let row_room = |start: u32| room_h / scale - head_h - if repeats(p.title_rows, start) { title_h } else { 0.0 };
    let col_bands = bands(r.start.col, r.end.col, col_pt, col_room, &p.col_breaks);
    let row_bands = bands(r.start.row, r.end.row, row_pt, row_room, &p.row_breaks);
    let mut out = Vec::new();
    for &cols in &col_bands {
        for &rows in &row_bands {
            let mut cut = PageCut::new(si, rows, cols, scale);
            cut.title_rows = p.title_rows.filter(|_| repeats(p.title_rows, rows.0));
            cut.title_cols = p.title_cols.filter(|_| repeats(p.title_cols, cols.0));
            out.push(cut);
        }
    }
    out
}

/// How many pages across and down a set of cuts is.
fn page_counts(cuts: &[PageCut]) -> (u32, u32) {
    let mut across: Vec<(u32, u32)> = cuts.iter().map(|c| c.cols).collect();
    across.sort_unstable();
    across.dedup();
    let mut down: Vec<(u32, u32)> = cuts.iter().map(|c| c.rows).collect();
    down.sort_unstable();
    down.dedup();
    (across.len() as u32, down.len() as u32)
}

/// Cut the sheets to print into pages, down then across as Excel does.
pub fn paginate(book: &Book, active: usize, setup: &PrintSetup) -> Vec<PageCut> {
    let sheets: Vec<usize> = if setup.all_sheets { (0..book.sheets().len()).collect() } else { vec![active] };
    let mut out = Vec::new();
    for si in sheets {
        let sheet = book.sheet(si);
        let st = sheet_setup(book, active, setup, si);
        let Some(r) = print_range(sheet, st.area) else { continue };
        let cuts = match st.fit {
            None => cut_sheet(sheet, si, r, &st, (st.scale.clamp(10, 400) as f32) / 100.0),
            Some((wide, tall)) => {
                // Shrink until the pages fit, never below 10% and never
                // above 100%, which is what Fit To does in Excel.
                let mut scale = 1.0f32;
                let mut cuts = cut_sheet(sheet, si, r, &st, scale);
                for _ in 0..80 {
                    let (across, down) = page_counts(&cuts);
                    let fits = (wide == 0 || across <= wide) && (tall == 0 || down <= tall);
                    if fits || scale <= 0.1 {
                        break;
                    }
                    // Jump close to the answer first, then creep.
                    let need_w = if wide > 0 && across > wide { wide as f32 / across as f32 } else { 1.0 };
                    let need_h = if tall > 0 && down > tall { tall as f32 / down as f32 } else { 1.0 };
                    let step = need_w.min(need_h).clamp(0.5, 0.97);
                    scale = (scale * step).max(0.1);
                    cuts = cut_sheet(sheet, si, r, &st, scale);
                }
                cuts
            }
        };
        out.extend(cuts);
    }
    out
}

/// Where the rows and columns of a page sit on the paper, in points from the
/// top left corner of the page, already scaled.
#[derive(Clone, Debug, PartialEq)]
pub struct PageGrid {
    /// Row, top, height; print titles first.
    pub rows: Vec<(u32, f32, f32)>,
    /// Column, left, width; print titles first.
    pub cols: Vec<(u32, f32, f32)>,
    /// The top left corner of the headings (or of the cells, without them).
    pub left: f32,
    pub top: f32,
    /// The size of the headings, scaled; 0 when they are not printed.
    pub head_w: f32,
    pub head_h: f32,
    /// The right and bottom edge of the last column and row.
    pub right: f32,
    pub bottom: f32,
}

impl PageGrid {
    /// The rectangle of a range on this page (left, top, width, height), from
    /// the rows and columns of it the page shows.
    pub fn rect(&self, r: Range) -> Option<(f32, f32, f32, f32)> {
        let span = |list: &[(u32, f32, f32)], a: u32, b: u32| {
            let mut lo = f32::MAX;
            let mut hi = f32::MIN;
            for &(i, at, size) in list {
                if i >= a && i <= b {
                    lo = lo.min(at);
                    hi = hi.max(at + size);
                }
            }
            (lo <= hi).then_some((lo, hi))
        };
        let (x0, x1) = span(&self.cols, r.start.col, r.end.col)?;
        let (y0, y1) = span(&self.rows, r.start.row, r.end.row)?;
        Some((x0, y0, x1 - x0, y1 - y0))
    }
}

/// Lay out one page: which rows and columns it shows and where.
pub fn page_grid(book: &Book, cut: &PageCut, setup: &PrintSetup) -> PageGrid {
    let sheet = book.sheet(cut.sheet);
    let s = cut.scale;
    let (pw, ph) = page_size_pt(setup);
    let m = setup.margins;
    let head_w = if setup.headings { HEAD_COL_PX * PT_PER_PX * s } else { 0.0 };
    let head_h = if setup.headings { HEAD_ROW_PX * PT_PER_PX * s } else { 0.0 };
    let list = |titles: Option<(u32, u32)>, body: (u32, u32), size: &dyn Fn(u32) -> f32| {
        let mut out = Vec::new();
        let mut at = 0.0;
        let spans = titles.into_iter().chain(std::iter::once(body));
        for (a, b) in spans {
            for i in a..=b {
                let px = size(i);
                if px <= 0.0 {
                    continue;
                }
                let pt = px * PT_PER_PX * s;
                out.push((i, at, pt));
                at += pt;
            }
        }
        (out, at)
    };
    let (mut cols, width) = list(cut.title_cols, cut.cols, &|c| sheet.cols.size(c));
    let (mut rows, height) = list(cut.title_rows, cut.rows, &|r| sheet.rows.size(r));
    let room_w = pw - (m.left + m.right) * 72.0;
    let room_h = ph - (m.top + m.bottom) * 72.0;
    let mut left = m.left * 72.0;
    let mut top = m.top * 72.0;
    if setup.center_h {
        left += ((room_w - head_w - width) / 2.0).max(0.0);
    }
    if setup.center_v {
        top += ((room_h - head_h - height) / 2.0).max(0.0);
    }
    for c in &mut cols {
        c.1 += left + head_w;
    }
    for r in &mut rows {
        r.1 += top + head_h;
    }
    PageGrid { rows, cols, left, top, head_w, head_h, right: left + head_w + width, bottom: top + head_h + height }
}

// ---------------------------------------------------------------------------
// Headers and footers

/// What the codes of a header or footer stand for on one page.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct HeaderFields {
    pub page: u32,
    pub pages: u32,
    pub sheet: String,
    pub file: String,
    pub date: String,
    pub time: String,
}

impl HeaderFields {
    /// Today's date and time as Excel prints them.
    pub fn now(page: u32, pages: u32, sheet: &str, file: &str) -> Self {
        let now = chrono::Local::now();
        HeaderFields {
            page,
            pages,
            sheet: sheet.to_string(),
            file: file.to_string(),
            date: now.format("%-m/%-d/%Y").to_string(),
            time: now.format("%-I:%M %p").to_string(),
        }
    }
}

/// The left, centre and right text of a header or footer, with its codes
/// replaced. Text before any `&L`, `&C` or `&R` goes in the centre, as Excel
/// does. Font, size, colour and style codes are read and left out.
pub fn header_sections(code: &str, f: &HeaderFields) -> [String; 3] {
    let mut out = [String::new(), String::new(), String::new()];
    let mut part = 1;
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out[part].push(c);
            continue;
        }
        let Some(k) = chars.next() else { break };
        match k {
            'L' | 'l' => part = 0,
            'C' | 'c' => part = 1,
            'R' | 'r' => part = 2,
            'P' | 'p' => {
                // `&P+2` and `&P-1` shift the number.
                let mut n = f.page as i64;
                if let Some(&sign) = chars.peek()
                    && (sign == '+' || sign == '-')
                {
                    chars.next();
                    let mut digits = String::new();
                    while let Some(&d) = chars.peek()
                        && d.is_ascii_digit()
                    {
                        digits.push(d);
                        chars.next();
                    }
                    let by: i64 = digits.parse().unwrap_or(0);
                    n += if sign == '+' { by } else { -by };
                }
                out[part].push_str(&n.to_string());
            }
            'N' | 'n' => out[part].push_str(&f.pages.to_string()),
            'D' | 'd' => out[part].push_str(&f.date),
            'T' | 't' => out[part].push_str(&f.time),
            'F' | 'f' => out[part].push_str(&f.file),
            'A' | 'a' => out[part].push_str(&f.sheet),
            '&' => out[part].push('&'),
            '"' => {
                // A font name and style, up to the closing quote.
                for d in chars.by_ref() {
                    if d == '"' {
                        break;
                    }
                }
            }
            'K' | 'k' => {
                // A colour: six hex digits, or a theme colour like 01+000.
                for _ in 0..6 {
                    chars.next();
                }
            }
            d if d.is_ascii_digit() => {
                // A font size.
                while let Some(&d) = chars.peek()
                    && d.is_ascii_digit()
                {
                    chars.next();
                }
            }
            // &B, &I, &U, &E, &S, &X, &Y, &O, &H, &Z, &G: styles, a path or a
            // picture, none of which this prints.
            _ => {}
        }
    }
    out
}

/// The header and footer choices Excel lists, as codes.
pub const HEADER_PRESETS: [(&str, &str); 9] = [
    ("(none)", ""),
    ("Page 1", "&CPage &P"),
    ("Page 1 of ?", "&CPage &P of &N"),
    ("Sheet1", "&C&A"),
    ("File name", "&C&F"),
    ("Sheet1, Page 1", "&L&A&RPage &P"),
    ("File name, Page 1", "&L&F&RPage &P"),
    ("Prepared by date", "&LPrepared &D&RPage &P"),
    ("Date and time", "&L&D&R&T"),
];

// ---------------------------------------------------------------------------
// .xlsx

/// The 0-based index of the sheet a worksheet part belongs to, from the
/// workbook's sheet list and relationships.
fn sheet_index(src: &mut SheetSource) -> Option<usize> {
    let rels = tree(&src.part("xl/_rels/workbook.xml.rels")?).ok()?;
    let id = rels
        .all("Relationship")
        .find(|r| r.attr("Target").is_some_and(|t| crate::io::parts::resolve("xl", t) == src.path))?
        .attr("Id")?
        .to_string();
    let book = tree(&src.part("xl/workbook.xml")?).ok()?;
    book.find("sheets")?.all("sheet").position(|s| s.attr("id") == Some(id.as_str()))
}

/// A print title or area reference without its sheet and `$` signs: rows
/// (`1:2`), columns (`A:B`) or a range (`A1:D20`).
enum TitleRef {
    Rows(u32, u32),
    Cols(u32, u32),
    Area(Range),
}

fn parse_title_ref(text: &str) -> Option<TitleRef> {
    let r = text.rsplit('!').next()?.replace('$', "");
    let (a, b) = r.split_once(':').unwrap_or((&r, &r));
    if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
        return (a >= 1 && b >= a).then(|| TitleRef::Rows(a - 1, b - 1));
    }
    if a.chars().all(|c| c.is_ascii_alphabetic()) && b.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(TitleRef::Cols(col_index(a)?, col_index(b)?));
    }
    Range::parse(&r).map(TitleRef::Area)
}

/// Split a defined name's references at the commas that are not inside a
/// quoted sheet name.
fn split_refs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut quoted = false;
    let mut from = 0;
    for (i, c) in text.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            ',' if !quoted => {
                out.push(&text[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&text[from..]);
    out
}

/// Read `<pageMargins>`, `<pageSetup>`, `<printOptions>`, `<headerFooter>`,
/// the page breaks, and the print titles and area (which live in the
/// workbook's `_xlnm.Print_Titles` and `_xlnm.Print_Area` names).
pub(crate) fn read_xlsx(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    use crate::protect::element;
    let mut p = SheetPrint::default();
    let xml = src.xml;
    if let Some(n) = element(xml, "pageMargins") {
        let get = |k: &str, d: f32| n.attrs.num::<f32>(k).unwrap_or(d);
        let d = Margins::NORMAL;
        p.setup.margins = Margins {
            left: get("left", d.left),
            right: get("right", d.right),
            top: get("top", d.top),
            bottom: get("bottom", d.bottom),
            header: get("header", d.header),
            footer: get("footer", d.footer),
        };
    }
    let fit_to_page = element(xml, "pageSetUpPr").and_then(|n| n.attrs.flag("fitToPage")).unwrap_or(false);
    if let Some(n) = element(xml, "pageSetup") {
        if let Some(code) = n.attrs.num::<u32>("paperSize") {
            p.setup.paper = Paper::from_xlsx_code(code);
        }
        p.setup.landscape = n.attr("orientation") == Some("landscape");
        if let Some(scale) = n.attrs.num::<u16>("scale") {
            p.setup.scale = scale.clamp(10, 400);
        }
        if fit_to_page {
            let w = n.attrs.num::<u32>("fitToWidth").unwrap_or(1);
            let h = n.attrs.num::<u32>("fitToHeight").unwrap_or(1);
            p.setup.fit = Some((w, h));
        }
        if n.attrs.flag("useFirstPageNumber") == Some(true) {
            p.setup.first_page = n.attrs.num::<u32>("firstPageNumber");
        }
    } else if fit_to_page {
        p.setup.fit = Some((1, 1));
    }
    if let Some(n) = element(xml, "printOptions") {
        p.setup.gridlines = n.attrs.flag("gridLines").unwrap_or(false);
        p.setup.headings = n.attrs.flag("headings").unwrap_or(false);
        p.setup.center_h = n.attrs.flag("horizontalCentered").unwrap_or(false);
        p.setup.center_v = n.attrs.flag("verticalCentered").unwrap_or(false);
    }
    if let Some(n) = element(xml, "headerFooter") {
        p.header = n.child("oddHeader").map(|h| h.text.clone()).unwrap_or_default();
        p.footer = n.child("oddFooter").map(|h| h.text.clone()).unwrap_or_default();
    }
    for (name, list) in [("rowBreaks", &mut p.row_breaks), ("colBreaks", &mut p.col_breaks)] {
        if let Some(n) = element(xml, name) {
            list.extend(n.all("brk").filter_map(|b| b.attrs.num::<u32>("id")).filter(|&b| b > 0));
            list.sort_unstable();
            list.dedup();
        }
    }
    if let Some(index) = sheet_index(src)
        && let Some(book) = src.part("xl/workbook.xml")
    {
        // Only the definedNames element is wanted; walk the part for it
        // rather than building a tree of the whole workbook.
        let mut current: Option<(String, Option<usize>)> = None;
        let mut found: Vec<(String, String)> = Vec::new();
        walk(&book, |ev| {
            match ev {
                Ev::Start("definedName", a) => {
                    current = Some((a.get("name").unwrap_or_default().to_string(), a.num::<usize>("localSheetId")));
                }
                Ev::Text(t) => {
                    if let Some((name, Some(local))) = &current
                        && *local == index
                    {
                        found.push((name.clone(), t.to_string()));
                    }
                }
                Ev::End("definedName") => current = None,
                _ => {}
            }
            Ok(())
        })?;
        for (name, text) in found {
            let kind = name.to_ascii_lowercase();
            for piece in split_refs(&text) {
                match (kind.as_str(), parse_title_ref(piece.trim())) {
                    ("_xlnm.print_titles", Some(TitleRef::Rows(a, b))) => p.title_rows = Some((a, b)),
                    ("_xlnm.print_titles", Some(TitleRef::Cols(a, b))) => p.title_cols = Some((a, b)),
                    ("_xlnm.print_area", Some(TitleRef::Area(r))) => p.setup.area = Some(r),
                    _ => {}
                }
            }
        }
    }
    sheet.print = p;
    Ok(())
}

/// Write the page setup through rust_xlsxwriter, leaving out what is at its
/// default so a sheet nobody set up for printing writes nothing.
pub(crate) fn write_xlsx(sheet: &Sheet, ws: &mut rust_xlsxwriter::Worksheet) -> Result<(), rust_xlsxwriter::XlsxError> {
    let p = &sheet.print;
    let st = &p.setup;
    if st.paper != Paper::Letter {
        ws.set_paper_size(st.paper.xlsx_code());
    }
    if st.landscape {
        ws.set_landscape();
    }
    if st.margins != Margins::NORMAL {
        let m = st.margins;
        ws.set_margins(m.left.into(), m.right.into(), m.top.into(), m.bottom.into(), m.header.into(), m.footer.into());
    }
    match st.fit {
        Some((w, h)) => {
            ws.set_print_fit_to_pages(w.min(u16::MAX as u32) as u16, h.min(u16::MAX as u32) as u16);
        }
        None if st.scale != 100 => {
            ws.set_print_scale(st.scale.clamp(10, 400));
        }
        None => {}
    }
    if st.center_h {
        ws.set_print_center_horizontally(true);
    }
    if st.center_v {
        ws.set_print_center_vertically(true);
    }
    if st.gridlines {
        ws.set_print_gridlines(true);
    }
    if st.headings {
        ws.set_print_headings(true);
    }
    if let Some(n) = st.first_page {
        ws.set_print_first_page_number(n.min(u16::MAX as u32) as u16);
    }
    if let Some(a) = st.area {
        ws.set_print_area(a.start.row, a.start.col as u16, a.end.row, a.end.col as u16)?;
    }
    if let Some((a, b)) = p.title_rows {
        ws.set_repeat_rows(a, b)?;
    }
    if let Some((a, b)) = p.title_cols {
        ws.set_repeat_columns(a as u16, b as u16)?;
    }
    if !p.row_breaks.is_empty() {
        ws.set_page_breaks(&p.row_breaks)?;
    }
    if !p.col_breaks.is_empty() {
        ws.set_vertical_page_breaks(&p.col_breaks)?;
    }
    if !p.header.is_empty() {
        ws.set_header(p.header.as_str());
    }
    if !p.footer.is_empty() {
        ws.set_footer(p.footer.as_str());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Font metrics

/// Advance widths (1/1000 em) of Helvetica for codes 32..=126.
const HELV: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556,
    278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667,
    611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833,
    556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

/// Advance widths of Helvetica-Bold for codes 32..=126.
const HELV_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556,
    333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667,
    611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889,
    611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// The width of a WinAnsi code. Accented letters take their base letter's
/// width, which is what the Adobe metrics give them.
fn code_width(code: u8, bold: bool) -> u16 {
    let table = if bold { &HELV_BOLD } else { &HELV };
    let ascii = |c: u8| table[(c - 32) as usize];
    match code {
        32..=126 => ascii(code),
        0xC0..=0xC5 => ascii(b'A'),
        0xC6 => 1000,
        0xC7 => ascii(b'C'),
        0xC8..=0xCB => ascii(b'E'),
        0xCC..=0xCF => ascii(b'I'),
        0xD0 => ascii(b'D'),
        0xD1 => ascii(b'N'),
        0xD2..=0xD6 | 0xD8 => ascii(b'O'),
        0xD9..=0xDC => ascii(b'U'),
        0xDD => ascii(b'Y'),
        0xE0..=0xE5 => ascii(b'a'),
        0xE6 => 889,
        0xE7 => ascii(b'c'),
        0xE8..=0xEB => ascii(b'e'),
        0xEC..=0xEF => 278,
        0xF1 => ascii(b'n'),
        0xF2..=0xF6 => ascii(b'o'),
        0xF9..=0xFC => ascii(b'u'),
        0xFD | 0xFF => ascii(b'y'),
        0x91 | 0x92 => if bold { 278 } else { 222 },
        0x93 | 0x94 => if bold { 500 } else { 333 },
        0x95 => 350,
        0x96 => 556,
        0x97 | 0x85 | 0x89 => 1000,
        0xA0 => 278,
        _ => 556,
    }
}

fn encode(text: &str) -> Vec<u8> {
    text.chars().map(cp1252_code).collect()
}

fn text_width(bytes: &[u8], size: f32, bold: bool) -> f32 {
    bytes.iter().map(|&b| code_width(b, bold) as f32).sum::<f32>() * size / 1000.0
}

/// Break text into lines that fit a width, at spaces where possible.
fn wrap(text: &str, size: f32, bold: bool, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && text_width(&encode(&candidate), size, bold) > width {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            } else {
                line = candidate;
            }
        }
        lines.push(line);
    }
    lines
}

// ---------------------------------------------------------------------------
// Drawing

fn rgb(c: Rgb) -> (f32, f32, f32) {
    (((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0)
}

const FONTS: [&[u8]; 4] = [b"Helvetica", b"Helvetica-Bold", b"Helvetica-Oblique", b"Helvetica-BoldOblique"];
const FONT_KEYS: [&[u8]; 4] = [b"F1", b"F2", b"F3", b"F4"];

struct Page<'a> {
    book: &'a Book,
    sheet: &'a Sheet,
    si: usize,
    grid: PageGrid,
    /// The page height, to turn top-down points into PDF's bottom-up ones.
    ph: f32,
    scale: f32,
    gridlines: bool,
}

impl Page<'_> {
    /// A rectangle from the grid (left, top, width, height) in PDF space:
    /// left, bottom, width, height.
    fn pdf(&self, (x, top, w, h): (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
        (x, self.ph - top - h, w, h)
    }

    /// Each cell box on the page once: a cell, or a merge drawn from the
    /// first of its cells the page shows.
    fn boxes(&self) -> Vec<(CellRef, Range)> {
        let mut out = Vec::new();
        let mut drawn: Vec<Range> = Vec::new();
        for &(row, _, _) in &self.grid.rows {
            for &(col, _, _) in &self.grid.cols {
                let at = CellRef::new(row, col);
                match self.sheet.merge_at(at) {
                    Some(m) => {
                        if !drawn.contains(&m) {
                            drawn.push(m);
                            out.push((m.start, m));
                        }
                    }
                    None => out.push((at, Range::cell(at))),
                }
            }
        }
        out
    }

    fn draw(&self, c: &mut Content) {
        let s = self.scale;
        let g = &self.grid;
        let boxes = self.boxes();
        let cells = (g.left + g.head_w, g.top + g.head_h, g.right - g.left - g.head_w, g.bottom - g.top - g.head_h);
        let (px, py, pw, ph) = self.pdf(cells);
        c.save_state();
        c.rect(px, py, pw, ph).clip_nonzero().end_path();
        for (at, r) in &boxes {
            if let Some(fill) = self.book.style_at(self.si, *at).fill
                && let Some(rect) = g.rect(*r)
            {
                let (x, y, w, h) = self.pdf(rect);
                let (cr, cg, cb) = rgb(fill);
                c.set_fill_rgb(cr, cg, cb).rect(x, y, w, h).fill_nonzero();
            }
        }
        if self.gridlines {
            c.set_stroke_rgb(0.8, 0.8, 0.8).set_line_width(0.5 * s);
            for (_, r) in &boxes {
                if let Some(rect) = g.rect(*r) {
                    let (x, y, w, h) = self.pdf(rect);
                    c.rect(x, y, w, h).stroke();
                }
            }
        }
        for (at, r) in &boxes {
            if let Some(rect) = g.rect(*r) {
                self.draw_text(c, *at, self.pdf(rect));
            }
        }
        // Borders last so text and fills never cover them.
        for (at, r) in &boxes {
            let Some(rect) = g.rect(*r) else { continue };
            let b = self.book.style_at(self.si, *at).borders;
            let (x, y, w, h) = self.pdf(rect);
            line(c, b.top, x, y + h, x + w, y + h, s);
            line(c, b.bottom, x, y, x + w, y, s);
            line(c, b.left, x, y, x, y + h, s);
            line(c, b.right, x + w, y, x + w, y + h, s);
        }
        c.restore_state();
        if g.head_w > 0.0 {
            self.draw_headings(c);
        }
    }

    fn draw_text(&self, c: &mut Content, at: CellRef, (x, y, w, h): (f32, f32, f32, f32)) {
        let view = self.book.view(self.si, at);
        if view.text.is_empty() {
            return;
        }
        let s = self.scale;
        let st = view.style;
        let size = st.points() * s;
        let bold = st.bold;
        let font = FONT_KEYS[bold as usize + 2 * st.italic as usize];
        let pad = 2.0 * s;
        let room = (w - 2.0 * pad).max(0.0);
        let mut lines: Vec<Vec<u8>> = if st.wrap {
            wrap(&view.text, size, bold, room).iter().map(|l| encode(l)).collect()
        } else {
            vec![encode(&view.text.replace('\n', " "))]
        };
        // Excel shows a number that does not fit as hashes rather than cut digits.
        if view.is_number && !st.wrap && text_width(&lines[0], size, bold) > room {
            let n = (room / (code_width(b'#', bold) as f32 * size / 1000.0)).floor().max(1.0) as usize;
            lines = vec![vec![b'#'; n]];
        }
        let lead = size * 1.2;
        let block = lead * lines.len() as f32;
        let top = match st.v_align {
            VAlign::Top => y + h - pad,
            VAlign::Center => y + (h + block) / 2.0,
            VAlign::Bottom => y + block + pad.min(h * 0.1),
        };
        let (cr, cg, cb) = rgb(view.color.unwrap_or(0));
        c.save_state();
        c.rect(x, y, w, h).clip_nonzero().end_path();
        c.set_fill_rgb(cr, cg, cb);
        for (i, l) in lines.iter().enumerate() {
            let tw = text_width(l, size, bold);
            let indent = st.indent as f32 * 9.0 * s;
            let tx = match view.align {
                HAlign::Right => x + w - pad - tw - indent,
                HAlign::Center | HAlign::CenterAcross => x + (w - tw) / 2.0,
                _ => x + pad + indent,
            };
            // The baseline sits about a fifth of the size above the line's bottom.
            let ty = top - lead * (i as f32 + 1.0) + size * 0.25;
            c.begin_text();
            c.set_font(Name(font), size);
            c.set_text_matrix([1.0, 0.0, 0.0, 1.0, tx, ty]);
            c.show(Str(l));
            c.end_text();
            if st.underline || st.strike {
                c.set_stroke_rgb(cr, cg, cb).set_line_width(size * 0.06);
                let ly = if st.underline { ty - size * 0.12 } else { ty + size * 0.3 };
                c.move_to(tx, ly).line_to(tx + tw, ly).stroke();
            }
        }
        c.restore_state();
    }

    fn draw_headings(&self, c: &mut Content) {
        let s = self.scale;
        let g = &self.grid;
        let size = 9.0 * s;
        c.set_stroke_rgb(0.6, 0.6, 0.6).set_line_width(0.5 * s);
        let label = |c: &mut Content, text: &str, rect: (f32, f32, f32, f32)| {
            let (x, y, w, h) = self.pdf(rect);
            c.set_fill_rgb(0.93, 0.93, 0.93).rect(x, y, w, h).fill_nonzero();
            c.rect(x, y, w, h).stroke();
            let bytes = encode(text);
            let tw = text_width(&bytes, size, false);
            c.set_fill_rgb(0.2, 0.2, 0.2);
            c.begin_text();
            c.set_font(Name(FONT_KEYS[0]), size);
            c.set_text_matrix([1.0, 0.0, 0.0, 1.0, x + (w - tw) / 2.0, y + (h - size) / 2.0 + size * 0.2]);
            c.show(Str(&bytes));
            c.end_text();
        };
        for &(col, x, w) in &g.cols {
            label(c, &col_name(col), (x, g.top, w, g.head_h));
        }
        for &(row, y, h) in &g.rows {
            label(c, &(row + 1).to_string(), (g.left, y, g.head_w, h));
        }
    }
}

/// Draw a header or footer line: left, centre and right text with its
/// baseline at `baseline` (PDF space).
fn draw_header_line(c: &mut Content, parts: &[String; 3], setup: &PrintSetup, pw: f32, baseline: f32) {
    let size = 10.0;
    let left = setup.margins.left * 72.0;
    let right = pw - setup.margins.right * 72.0;
    for (i, text) in parts.iter().enumerate() {
        if text.is_empty() {
            continue;
        }
        let bytes = encode(text);
        let tw = text_width(&bytes, size, false);
        let x = match i {
            0 => left,
            1 => (left + right - tw) / 2.0,
            _ => right - tw,
        };
        c.set_fill_rgb(0.0, 0.0, 0.0);
        c.begin_text();
        c.set_font(Name(FONT_KEYS[0]), size);
        c.set_text_matrix([1.0, 0.0, 0.0, 1.0, x, baseline]);
        c.show(Str(&bytes));
        c.end_text();
    }
}

fn line(c: &mut Content, b: Border, x1: f32, y1: f32, x2: f32, y2: f32, s: f32) {
    let width = match b.style {
        BorderStyle::None => return,
        BorderStyle::Hair => 0.25,
        BorderStyle::Thin | BorderStyle::Dashed | BorderStyle::Dotted => 0.75,
        BorderStyle::Medium => 1.5,
        BorderStyle::Thick => 2.25,
        BorderStyle::Double => 0.6,
    } * s;
    let (r, g, bl) = rgb(b.color.unwrap_or(0));
    c.save_state();
    c.set_stroke_rgb(r, g, bl).set_line_width(width);
    match b.style {
        BorderStyle::Dashed => {
            c.set_dash_pattern([3.0 * s, 2.0 * s], 0.0);
        }
        BorderStyle::Dotted => {
            c.set_dash_pattern([1.0 * s, 1.5 * s], 0.0);
        }
        _ => {}
    }
    if b.style == BorderStyle::Double {
        // Two thin lines either side of the edge.
        let (dx, dy) = if x1 == x2 { (1.0 * s, 0.0) } else { (0.0, 1.0 * s) };
        c.move_to(x1 - dx, y1 - dy).line_to(x2 - dx, y2 - dy).stroke();
        c.move_to(x1 + dx, y1 + dy).line_to(x2 + dx, y2 + dy).stroke();
    } else {
        c.move_to(x1, y1).line_to(x2, y2).stroke();
    }
    c.restore_state();
}

fn compress(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing to a Vec cannot fail.
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

/// Draw the pages `paginate` gives as a PDF. A book with nothing to print
/// still gives one blank page, so the result is always a valid document.
pub fn export_pdf(book: &Book, active: usize, setup: &PrintSetup) -> Vec<u8> {
    export_pdf_named(book, active, setup, "")
}

/// As `export_pdf`, with the file name `&F` in a header or footer prints.
pub fn export_pdf_named(book: &Book, active: usize, setup: &PrintSetup, file: &str) -> Vec<u8> {
    let mut cuts = paginate(book, active, setup);
    let blank = cuts.is_empty();
    if blank {
        cuts.push(PageCut::new(active.min(book.sheets().len().saturating_sub(1)), (0, 0), (0, 0), 1.0));
    }
    let total = cuts.len() as u32;
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let pages_id = Ref::new(2);
    let font_ids: Vec<Ref> = (0..4).map(|i| Ref::new(3 + i)).collect();
    let mut next = 7;
    let mut page_ids = Vec::new();
    pdf.catalog(catalog).pages(pages_id);
    for (i, f) in FONTS.iter().enumerate() {
        pdf.type1_font(font_ids[i]).base_font(Name(f)).encoding_predefined(Name(b"WinAnsiEncoding"));
    }
    for (n, cut) in cuts.iter().enumerate() {
        let st = sheet_setup(book, active, setup, cut.sheet);
        let (pw, ph) = page_size_pt(&st);
        let page_id = Ref::new(next);
        let content_id = Ref::new(next + 1);
        next += 2;
        page_ids.push(page_id);
        let mut c = Content::new();
        let sheet = book.sheet(cut.sheet);
        if !blank {
            let p = Page {
                book,
                sheet,
                si: cut.sheet,
                grid: page_grid(book, cut, &st),
                ph,
                scale: cut.scale,
                gridlines: st.gridlines,
            };
            p.draw(&mut c);
        }
        let first = st.first_page.unwrap_or(1);
        let fields = HeaderFields::now(first + n as u32, first + total - 1, &sheet.name, file);
        if !sheet.print.header.is_empty() {
            let parts = header_sections(&sheet.print.header, &fields);
            draw_header_line(&mut c, &parts, &st, pw, ph - st.margins.header * 72.0 - 10.0);
        }
        if !sheet.print.footer.is_empty() {
            let parts = header_sections(&sheet.print.footer, &fields);
            draw_header_line(&mut c, &parts, &st, pw, st.margins.footer * 72.0);
        }
        let data = compress(&c.finish());
        pdf.stream(content_id, &data).filter(Filter::FlateDecode);
        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, pw, ph)).parent(pages_id).contents(content_id);
        let mut res = page.resources();
        let mut fonts = res.fonts();
        for (i, key) in FONT_KEYS.iter().enumerate() {
            fonts.pair(Name(key), font_ids[i]);
        }
        fonts.finish();
        res.finish();
        page.finish();
    }
    let count = page_ids.len() as i32;
    pdf.pages(pages_id).kids(page_ids).count(count);
    pdf.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics() {
        assert_eq!(text_width(b"Hello", 10.0, false), (722.0 + 556.0 + 222.0 + 222.0 + 556.0) / 100.0);
        assert!(text_width(b"Hello", 10.0, true) > text_width(b"Hello", 10.0, false));
        assert_eq!(wrap("one two three", 10.0, false, 40.0), vec!["one two", "three"]);
    }

    #[test]
    fn bands_split_by_room() {
        assert_eq!(bands(0, 9, |_| 10.0, |_| 35.0, &[]), vec![(0, 2), (3, 5), (6, 8), (9, 9)]);
        assert_eq!(bands(0, 1, |_| 100.0, |_| 35.0, &[]), vec![(0, 0), (1, 1)]);
    }

    #[test]
    fn manual_breaks_start_a_page() {
        assert_eq!(bands(0, 9, |_| 10.0, |_| 1000.0, &[4, 7]), vec![(0, 3), (4, 6), (7, 9)]);
    }

    fn filled(rows: u32, cols: u32) -> Book {
        let mut book = Book::new();
        for r in 0..rows {
            for c in 0..cols {
                book.set_input(0, CellRef::new(r, c), "x").unwrap();
            }
        }
        book
    }

    #[test]
    fn print_titles_repeat_after_the_first_page() {
        let mut book = filled(200, 3);
        book.edit_meta(0, |m| m.print.title_rows = Some((0, 0)));
        let cuts = paginate(&book, 0, &book.sheet(0).print.setup.clone());
        assert!(cuts.len() > 1);
        assert_eq!(cuts[0].title_rows, None, "the first page shows row 1 itself");
        assert!(cuts[1..].iter().all(|c| c.title_rows == Some((0, 0))));
        let grid = page_grid(&book, &cuts[1], &PrintSetup::default());
        assert_eq!(grid.rows[0].0, 0, "the title row is drawn first");
        assert_eq!(grid.rows[1].0, cuts[1].rows.0);
    }

    #[test]
    fn fit_to_one_page_shrinks() {
        let book = filled(300, 30);
        let mut setup = PrintSetup::default();
        assert!(paginate(&book, 0, &setup).len() > 1);
        setup.fit = Some((1, 1));
        let cuts = paginate(&book, 0, &setup);
        assert_eq!(cuts.len(), 1);
        assert!(cuts[0].scale < 1.0);
        setup.fit = Some((1, 0));
        let cuts = paginate(&book, 0, &setup);
        assert_eq!(page_counts(&cuts).0, 1, "one page wide");
        assert!(page_counts(&cuts).1 > 1, "but free to run down");
    }

    #[test]
    fn scale_changes_the_page_count() {
        let book = filled(300, 3);
        let mut setup = PrintSetup::default();
        let normal = paginate(&book, 0, &setup).len();
        setup.scale = 50;
        assert!(paginate(&book, 0, &setup).len() < normal);
    }

    #[test]
    fn header_codes() {
        let f = HeaderFields { page: 3, pages: 9, sheet: "Data".into(), file: "Q1.xlsx".into(), date: "1/2/2026".into(), time: "9:05 AM".into() };
        assert_eq!(header_sections("&LPage &P of &N&C&A&R&F", &f), ["Page 3 of 9".to_string(), "Data".into(), "Q1.xlsx".into()]);
        assert_eq!(header_sections("Plain", &f), [String::new(), "Plain".into(), String::new()]);
        assert_eq!(header_sections("&C&\"Arial,Bold\"&14Tom && Jerry &P+1", &f)[1], "Tom & Jerry 4");
        assert_eq!(header_sections("&L&D&R&T&KFF0000", &f), ["1/2/2026".to_string(), String::new(), "9:05 AM".into()]);
    }

    #[test]
    fn titles_and_breaks_follow_inserted_rows() {
        let mut p = SheetPrint { title_rows: Some((2, 3)), row_breaks: vec![10, 20], ..SheetPrint::default() };
        p.setup.area = Some(Range::parse("A5:C30").unwrap());
        p.shift(true, 0, 2, true);
        assert_eq!(p.title_rows, Some((4, 5)));
        assert_eq!(p.row_breaks, vec![12, 22]);
        assert_eq!(p.setup.area, Range::parse("A7:C32"));
        p.shift(true, 4, 2, false);
        assert_eq!(p.title_rows, None);
        assert_eq!(p.row_breaks, vec![10, 20]);
        p.toggle_break(true, 15);
        p.toggle_break(true, 10);
        assert_eq!(p.row_breaks, vec![15, 20]);
    }

    #[test]
    fn page_setup_survives_xlsx() {
        let mut book = filled(5, 3);
        book.edit_meta(0, |m| {
            m.print.title_rows = Some((0, 1));
            m.print.title_cols = Some((0, 0));
            m.print.row_breaks = vec![3];
            m.print.col_breaks = vec![2];
            m.print.header = "&CPage &P of &N".into();
            m.print.footer = "&L&A&R&D".into();
            m.print.setup.paper = Paper::A4;
            m.print.setup.landscape = true;
            m.print.setup.margins = Margins::NARROW;
            m.print.setup.fit = Some((1, 0));
            m.print.setup.gridlines = true;
            m.print.setup.center_h = true;
            m.print.setup.area = Range::parse("A1:C5");
        });
        let dir = std::env::temp_dir().join(format!("aos-print-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.xlsx");
        crate::io::save(&book, &path, crate::io::FileFormat::Xlsx, 0).unwrap();
        let back = crate::io::open(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back.sheet(0).print, book.sheet(0).print);
    }

    #[test]
    fn pdf_has_one_page_per_cut() {
        let mut book = filled(200, 3);
        book.edit_meta(0, |m| m.print.footer = "&CPage &P".into());
        let setup = PrintSetup::default();
        let pages = paginate(&book, 0, &setup).len();
        let pdf = export_pdf(&book, 0, &setup);
        assert!(pdf.starts_with(b"%PDF"));
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains(&format!("/Count {pages}")));
    }
}
