//! Printing: cutting a sheet into pages and drawing the pages as PDF.
//!
//! The PDF uses the base-14 Helvetica family, which every PDF reader has, so
//! no font is embedded and the file stays small. Text is measured with the
//! Adobe metrics for those fonts, which is what lets numbers line up on the
//! right and long text be clipped at the cell edge.

use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str};

use crate::addr::{CellRef, Range};
use crate::book::Book;
use crate::input::cp1252_code;
use crate::io::parts::SheetSource;
use crate::sheet::{Sheet, SheetPart};
use crate::style::{Border, BorderStyle, HAlign, Rgb, VAlign};
use crate::addr::col_name;

/// What a sheet keeps for printing beyond the page setup chosen on the
/// Print page: print titles, manual page breaks, header and footer.
///
/// Owned by WP8. P0 stub: kept on the sheet (`Sheet::print`) and under undo
/// through `Book::edit_meta` (`m.print`), but not yet used when paginating,
/// read or written.
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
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
}

/// Titles and breaks move with inserted and deleted rows and columns: WP8
/// overrides `shift`.
impl SheetPart for SheetPrint {}

/// Read `<rowBreaks>`, `<colBreaks>`, `<headerFooter>` and the print titles.
/// (Print titles live in the workbook's `_xlnm.Print_Titles` names, which
/// `xlsx_read` skips; WP8 reads them through `src.part("xl/workbook.xml")`.)
pub(crate) fn read_xlsx(_src: &mut SheetSource, _sheet: &mut Sheet) -> Result<(), String> {
    Ok(())
}

/// Write them (rust_xlsxwriter's `set_header`, `set_footer`,
/// `set_repeat_rows`, `set_page_breaks`).
pub(crate) fn write_xlsx(_sheet: &Sheet, _ws: &mut rust_xlsxwriter::Worksheet) -> Result<(), rust_xlsxwriter::XlsxError> {
    Ok(())
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum Paper {
    #[default]
    Letter,
    A4,
    Legal,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrintSetup {
    pub paper: Paper,
    pub landscape: bool,
    pub margin_pt: f32,
    pub gridlines: bool,
    pub headings: bool,
    /// Shrink so every column fits across one page.
    pub fit_width: bool,
    /// Print only this range of the active sheet.
    pub area: Option<Range>,
    pub all_sheets: bool,
}

impl Default for PrintSetup {
    /// Excel's "Normal" margins are 0.75 inch at top and bottom and 0.7 at
    /// the sides; one 0.75 inch margin all round is close and simpler.
    fn default() -> Self {
        PrintSetup {
            paper: Paper::Letter,
            landscape: false,
            margin_pt: 54.0,
            gridlines: false,
            headings: false,
            fit_width: false,
            area: None,
            all_sheets: false,
        }
    }
}

/// One printed page: the rows and columns it shows (inclusive) and the scale
/// they are drawn at.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PageCut {
    pub sheet: usize,
    pub rows: (u32, u32),
    pub cols: (u32, u32),
    pub scale: f32,
}

/// Points per pixel at 100%, 96 pixels to the inch.
const PT_PER_PX: f32 = 0.75;
const HEAD_ROW_PX: f32 = 20.0;
const HEAD_COL_PX: f32 = 40.0;

pub fn page_size_pt(setup: &PrintSetup) -> (f32, f32) {
    let (w, h) = match setup.paper {
        Paper::Letter => (612.0, 792.0),
        Paper::A4 => (595.28, 841.89),
        Paper::Legal => (612.0, 1008.0),
    };
    if setup.landscape { (h, w) } else { (w, h) }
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

/// Split `first..=last` into runs whose summed sizes fit in `room`. Every run
/// holds at least one entry, so an entry larger than a page gets a page.
fn bands(first: u32, last: u32, size: impl Fn(u32) -> f32, room: f32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut start = first;
    let mut used = 0.0;
    for i in first..=last {
        let s = size(i);
        if used + s > room && i > start {
            out.push((start, i - 1));
            start = i;
            used = 0.0;
        }
        used += s;
    }
    out.push((start, last));
    out
}

/// Cut the sheets to print into pages, down then across as Excel does.
pub fn paginate(book: &Book, active: usize, setup: &PrintSetup) -> Vec<PageCut> {
    let (pw, ph) = page_size_pt(setup);
    let room_w = (pw - 2.0 * setup.margin_pt).max(36.0);
    let room_h = (ph - 2.0 * setup.margin_pt).max(36.0);
    let sheets: Vec<usize> = if setup.all_sheets { (0..book.sheets().len()).collect() } else { vec![active] };
    let mut out = Vec::new();
    for si in sheets {
        let sheet = book.sheet(si);
        let area = if si == active { setup.area } else { None };
        let Some(r) = print_range(sheet, area) else { continue };
        let head_w = if setup.headings { HEAD_COL_PX * PT_PER_PX } else { 0.0 };
        let head_h = if setup.headings { HEAD_ROW_PX * PT_PER_PX } else { 0.0 };
        let col_pt = |c: u32| sheet.cols.size(c) * PT_PER_PX;
        let row_pt = |r: u32| sheet.rows.size(r) * PT_PER_PX;
        let total_w: f32 = (r.start.col..=r.end.col).map(col_pt).sum();
        let scale = if setup.fit_width && total_w + head_w > room_w { (room_w / (total_w + head_w)).max(0.1) } else { 1.0 };
        let col_bands = bands(r.start.col, r.end.col, col_pt, room_w / scale - head_w);
        let row_bands = bands(r.start.row, r.end.row, row_pt, room_h / scale - head_h);
        for &cols in &col_bands {
            for &rows in &row_bands {
                out.push(PageCut { sheet: si, rows, cols, scale });
            }
        }
    }
    out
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
    cut: PageCut,
    /// Top-left of the cell area in PDF space (y up).
    x0: f32,
    y0: f32,
    head_w: f32,
    head_h: f32,
    gridlines: bool,
    headings: bool,
}

impl Page<'_> {
    /// x of the left edge of column c, in unscaled points from x0.
    fn col_x(&self, c: u32) -> f32 {
        ((self.sheet.cols.offset(c) - self.sheet.cols.offset(self.cut.cols.0)) as f32) * PT_PER_PX
    }

    fn row_y(&self, r: u32) -> f32 {
        ((self.sheet.rows.offset(r) - self.sheet.rows.offset(self.cut.rows.0)) as f32) * PT_PER_PX
    }

    /// The rectangle of a range in page space: x, y of the bottom-left,
    /// width, height, all scaled.
    fn rect(&self, r: Range) -> (f32, f32, f32, f32) {
        let s = self.cut.scale;
        let x = self.col_x(r.start.col);
        let w = self.col_x(r.end.col + 1) - x;
        let y = self.row_y(r.start.row);
        let h = self.row_y(r.end.row + 1) - y;
        (self.x0 + (self.head_w + x) * s, self.y0 - (self.head_h + y + h) * s, w * s, h * s)
    }

    fn draw(&self, c: &mut Content) {
        let s = self.cut.scale;
        let page = Range::new(CellRef::new(self.cut.rows.0, self.cut.cols.0), CellRef::new(self.cut.rows.1, self.cut.cols.1));
        // A merge is drawn as one cell, from wherever it starts; the parts of
        // it on this page are clipped by the page itself.
        let merges: Vec<Range> = self.sheet.merges.iter().filter(|m| m.intersects(&page)).copied().collect();
        let covered = |at: CellRef| merges.iter().any(|m| m.contains(at) && m.start != at);
        let boxes = || {
            let merges = &merges;
            (page.start.row..=page.end.row).flat_map(move |r| (page.start.col..=page.end.col).map(move |col| CellRef::new(r, col))).filter_map(
                move |at| {
                    if self.sheet.rows.is_hidden(at.row) || self.sheet.cols.is_hidden(at.col) {
                        return None;
                    }
                    if covered(at) {
                        // The part of a merge starting off this page still gets drawn once.
                        let m = merges.iter().find(|m| m.contains(at))?;
                        let first_here = CellRef::new(m.start.row.max(page.start.row), m.start.col.max(page.start.col));
                        return (at == first_here).then_some((m.start, *m));
                    }
                    let r = merges.iter().find(|m| m.start == at).copied().unwrap_or(Range::cell(at));
                    Some((at, r))
                },
            )
        };
        let (px, py, pw, ph) = self.rect(page);
        c.save_state();
        c.rect(px, py, pw, ph).clip_nonzero().end_path();
        // Fills.
        for (at, r) in boxes() {
            if let Some(fill) = self.book.style_at(self.si, at).fill {
                let (x, y, w, h) = self.rect(r);
                let (cr, cg, cb) = rgb(fill);
                c.set_fill_rgb(cr, cg, cb).rect(x, y, w, h).fill_nonzero();
            }
        }
        // Gridlines.
        if self.gridlines {
            c.set_stroke_rgb(0.8, 0.8, 0.8).set_line_width(0.5 * s);
            for (_, r) in boxes() {
                let (x, y, w, h) = self.rect(r);
                c.rect(x, y, w, h).stroke();
            }
        }
        // Text, each clipped to its cell (or its merge).
        for (at, r) in boxes() {
            self.draw_text(c, at, r);
        }
        // Borders last so text and fills never cover them.
        for (at, r) in boxes() {
            let b = self.book.style_at(self.si, at).borders;
            let (x, y, w, h) = self.rect(r);
            line(c, b.top, x, y + h, x + w, y + h, s);
            line(c, b.bottom, x, y, x + w, y, s);
            line(c, b.left, x, y, x, y + h, s);
            line(c, b.right, x + w, y, x + w, y + h, s);
        }
        c.restore_state();
        if self.headings {
            self.draw_headings(c);
        }
    }

    fn draw_text(&self, c: &mut Content, at: CellRef, r: Range) {
        let view = self.book.view(self.si, at);
        if view.text.is_empty() {
            return;
        }
        let s = self.cut.scale;
        let st = view.style;
        let size = st.points() * s;
        let bold = st.bold;
        let font = FONT_KEYS[bold as usize + 2 * st.italic as usize];
        let (x, y, w, h) = self.rect(r);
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
        let s = self.cut.scale;
        let size = 9.0 * s;
        c.set_stroke_rgb(0.6, 0.6, 0.6).set_line_width(0.5 * s);
        let label = |c: &mut Content, text: &str, x: f32, y: f32, w: f32, h: f32| {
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
        for col in self.cut.cols.0..=self.cut.cols.1 {
            if self.sheet.cols.is_hidden(col) {
                continue;
            }
            let (x, _, w, _) = self.rect(Range::cell(CellRef::new(self.cut.rows.0, col)));
            label(c, &col_name(col), x, self.y0 - self.head_h * s, w, self.head_h * s);
        }
        for row in self.cut.rows.0..=self.cut.rows.1 {
            if self.sheet.rows.is_hidden(row) {
                continue;
            }
            let (_, y, _, h) = self.rect(Range::cell(CellRef::new(row, self.cut.cols.0)));
            label(c, &(row + 1).to_string(), self.x0, y, self.head_w * s, h);
        }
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
    let (pw, ph) = page_size_pt(setup);
    let mut cuts = paginate(book, active, setup);
    let blank = cuts.is_empty();
    if blank {
        cuts.push(PageCut { sheet: active.min(book.sheets().len().saturating_sub(1)), rows: (0, 0), cols: (0, 0), scale: 1.0 });
    }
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
    for cut in &cuts {
        let page_id = Ref::new(next);
        let content_id = Ref::new(next + 1);
        next += 2;
        page_ids.push(page_id);
        let mut c = Content::new();
        if !blank {
            let sheet = book.sheet(cut.sheet);
            let head = setup.headings;
            let p = Page {
                book,
                sheet,
                si: cut.sheet,
                cut: *cut,
                x0: setup.margin_pt,
                y0: ph - setup.margin_pt,
                head_w: if head { HEAD_COL_PX * PT_PER_PX } else { 0.0 },
                head_h: if head { HEAD_ROW_PX * PT_PER_PX } else { 0.0 },
                gridlines: setup.gridlines,
                headings: head,
            };
            p.draw(&mut c);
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
        assert_eq!(bands(0, 9, |_| 10.0, 35.0), vec![(0, 2), (3, 5), (6, 8), (9, 9)]);
        assert_eq!(bands(0, 1, |_| 100.0, 35.0), vec![(0, 0), (1, 1)]);
    }
}
