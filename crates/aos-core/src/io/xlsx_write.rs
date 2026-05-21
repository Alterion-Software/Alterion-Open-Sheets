//! Writing .xlsx with rust_xlsxwriter, which produces files Excel opens
//! without repair prompts. What it cannot write (the 1904 date system, the
//! parts the work packages add, and what the file had that is kept) is
//! patched into the finished archive by `parts::finish`.

use std::collections::HashMap;

use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, FormatPattern, FormatScript, FormatUnderline, Formula, Workbook, Worksheet, XlsxError};

use crate::addr::CellRef;
use crate::book::Book;
use super::keep::{Package, Visibility};
use crate::formula::eval::number_text;
use crate::rich::Script;
use crate::sheet::{Cell, Sheet};
use crate::style::{BorderStyle, HAlign, Style, StyleId, VAlign};
use crate::value::Value;

/// Excel's limit on the characters in one cell.
const MAX_TEXT: usize = 32_767;

fn border(s: BorderStyle) -> FormatBorder {
    match s {
        BorderStyle::None => FormatBorder::None,
        BorderStyle::Thin => FormatBorder::Thin,
        BorderStyle::Medium => FormatBorder::Medium,
        BorderStyle::Thick => FormatBorder::Thick,
        BorderStyle::Dashed => FormatBorder::Dashed,
        BorderStyle::Dotted => FormatBorder::Dotted,
        BorderStyle::Double => FormatBorder::Double,
        BorderStyle::Hair => FormatBorder::Hair,
    }
}

/// The format a style is written as. Every format names its font, the cell's
/// own or the workbook's default: a format that named none would be written in
/// rust_xlsxwriter's own default, Calibri, whatever the workbook is set in.
pub(crate) fn format_of(s: &Style, default_font: &str) -> Format {
    let mut f = Format::new().set_font_name(s.font.as_deref().unwrap_or(default_font));
    if !s.num_fmt.is_empty() {
        f = f.set_num_format(&s.num_fmt);
    }
    if s.bold {
        f = f.set_bold();
    }
    if s.italic {
        f = f.set_italic();
    }
    if s.underline {
        f = f.set_underline(FormatUnderline::Single);
    }
    if s.strike {
        f = f.set_font_strikethrough();
    }
    if let Some(size) = s.size {
        f = f.set_font_size(size);
    }
    if let Some(c) = s.color {
        f = f.set_font_color(Color::RGB(c));
    }
    if let Some(c) = s.fill {
        f = f.set_pattern(FormatPattern::Solid).set_background_color(Color::RGB(c));
    }
    f = match s.h_align {
        HAlign::General => f,
        HAlign::Left => f.set_align(FormatAlign::Left),
        HAlign::Center => f.set_align(FormatAlign::Center),
        HAlign::Right => f.set_align(FormatAlign::Right),
        HAlign::Fill => f.set_align(FormatAlign::Fill),
        HAlign::Justify => f.set_align(FormatAlign::Justify),
        HAlign::CenterAcross => f.set_align(FormatAlign::CenterAcross),
    };
    f = match s.v_align {
        VAlign::Bottom => f,
        VAlign::Top => f.set_align(FormatAlign::Top),
        VAlign::Center => f.set_align(FormatAlign::VerticalCenter),
    };
    if s.wrap {
        f = f.set_text_wrap();
    }
    if s.indent > 0 {
        f = f.set_indent(s.indent);
    }
    // Format Cells > Protection (WP9).
    if s.unlocked {
        f = f.set_unlocked();
    }
    if s.hidden {
        f = f.set_hidden();
    }
    let b = &s.borders;
    if b.left.style != BorderStyle::None {
        f = f.set_border_left(border(b.left.style));
        if let Some(c) = b.left.color {
            f = f.set_border_left_color(Color::RGB(c));
        }
    }
    if b.right.style != BorderStyle::None {
        f = f.set_border_right(border(b.right.style));
        if let Some(c) = b.right.color {
            f = f.set_border_right_color(Color::RGB(c));
        }
    }
    if b.top.style != BorderStyle::None {
        f = f.set_border_top(border(b.top.style));
        if let Some(c) = b.top.color {
            f = f.set_border_top_color(Color::RGB(c));
        }
    }
    if b.bottom.style != BorderStyle::None {
        f = f.set_border_bottom(border(b.bottom.style));
        if let Some(c) = b.bottom.color {
            f = f.set_border_bottom_color(Color::RGB(c));
        }
    }
    f
}

struct Formats<'a> {
    book: &'a Book,
    cache: HashMap<StyleId, Format>,
}

impl Formats<'_> {
    fn get(&mut self, id: StyleId) -> &Format {
        let book = self.book;
        self.cache.entry(id).or_insert_with(|| format_of(book.style_of(id), book.default_font()))
    }
}

fn write_cell(ws: &mut Worksheet, c: CellRef, cell: &Cell, fmt: &Format) -> Result<(), XlsxError> {
    let (r, col) = (c.row, c.col as u16);
    if let Some(src) = &cell.formula {
        let result = match &cell.value {
            Value::Number(n) => number_text(*n),
            Value::Text(t) => t.clone(),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
            Value::Error(e) => e.as_str().to_string(),
            Value::Empty => String::new(),
        };
        ws.write_formula_with_format(r, col, Formula::new(format!("={src}")).set_result(result), fmt)?;
        return Ok(());
    }
    match &cell.value {
        Value::Number(n) => ws.write_number_with_format(r, col, *n, fmt)?,
        Value::Text(t) => {
            let t: String = t.chars().take(MAX_TEXT).collect();
            ws.write_string_with_format(r, col, t, fmt)?
        }
        Value::Bool(b) => ws.write_boolean_with_format(r, col, *b, fmt)?,
        // A constant error is stored as the formula that gives it, the
        // closest rust_xlsxwriter allows.
        Value::Error(e) => ws.write_formula_with_format(r, col, Formula::new(format!("={}", e.as_str())).set_result(e.as_str()), fmt)?,
        Value::Empty => ws.write_blank(r, col, fmt)?,
    };
    Ok(())
}

/// A text cell's runs as rust_xlsxwriter takes them: each run's text with
/// its format, a run in the cell's font in the cell's format. None when the
/// cell has no runs, or they no longer match its text.
fn rich_runs(cell: &Cell, fmt: &Format, formats: &Formats) -> Option<Vec<(Format, String)>> {
    let rich = cell.rich.as_deref()?;
    let Value::Text(text) = &cell.value else { return None };
    if cell.formula.is_some() || text.chars().count() > MAX_TEXT || !rich.matches(text) {
        return None;
    }
    let book = formats.book;
    let base = book.style_of(cell.style);
    let runs: Vec<(Format, String)> = rich
        .runs
        .iter()
        .filter(|r| !r.text.is_empty())
        .enumerate()
        .map(|(i, r)| {
            let f = match &r.font {
                Some(font) => {
                    let f = format_of(&font.over(base), book.default_font());
                    match font.script {
                        Script::Baseline => f,
                        Script::Superscript => f.set_font_script(FormatScript::Superscript),
                        Script::Subscript => f.set_font_script(FormatScript::Subscript),
                    }
                }
                // The first run is written without a font, which puts it in
                // the cell's; a later one is written in the cell's format.
                None if i == 0 => Format::default(),
                None => fmt.clone(),
            };
            (f, r.text.clone())
        })
        .collect();
    (!runs.is_empty()).then_some(runs)
}

/// Rows or columns given an outline level, grouped that many times.
fn group(levels: &[(u32, u8)], mut each: impl FnMut(u32) -> Result<(), XlsxError>) -> Result<(), XlsxError> {
    for &(i, level) in levels {
        for _ in 0..level.min(7) {
            each(i)?;
        }
    }
    Ok(())
}

fn write_sheet(ws: &mut Worksheet, si: usize, sheet: &Sheet, formats: &mut Formats, active: bool) -> Result<(), XlsxError> {
    ws.set_name(&sheet.name)?;
    if sheet.rows.default_size() != 20.0 {
        ws.set_default_row_height_pixels(sheet.rows.default_size().round() as u32);
    }
    for (c, id) in &sheet.col_styles {
        ws.set_column_format(*c as u16, formats.get(*id))?;
    }
    for (r, id) in &sheet.row_styles {
        ws.set_row_format(*r, formats.get(*id))?;
    }
    // With a non-default column width every column that has data gets it
    // explicitly, since rust_xlsxwriter has no default-width setting.
    let default_w = sheet.cols.default_size();
    if default_w != 64.0
        && let Some(used) = sheet.used_range()
    {
        for c in 0..=used.end.col {
            if sheet.cols.custom_size(c).is_none() {
                ws.set_column_width_pixels(c as u16, default_w.round() as u32)?;
            }
        }
    }
    for (c, px) in sheet.cols.custom_sizes() {
        ws.set_column_width_pixels(c as u16, px.round() as u32)?;
    }
    for c in sheet.cols.hidden() {
        ws.set_column_hidden(c as u16)?;
    }
    for (r, px) in sheet.rows.custom_sizes() {
        ws.set_row_height_pixels(r, px.round() as u32)?;
    }
    for r in sheet.rows.hidden() {
        ws.set_row_hidden(r)?;
    }
    group(&sheet.kept.row_levels, |r| ws.group_rows(r, r).map(|_| ()))?;
    group(&sheet.kept.col_levels, |c| ws.group_columns(c as u16, c as u16).map(|_| ()))?;
    for m in &sheet.merges {
        let fmt = formats.get(sheet.style_id_at(m.start)).clone();
        ws.merge_range(m.start.row, m.start.col as u16, m.end.row, m.end.col as u16, "", &fmt)?;
    }
    // Cells are written after the merges so the top-left keeps its content.
    let book = formats.book;
    for (c, cell) in sheet.all_cells() {
        let fmt = formats.get(cell.style).clone();
        // A spilled value is the result of the formula it came from, written
        // there as a dynamic array; its cells keep only their formats.
        if book.spill_owner(si, c).is_some() {
            if cell.style != StyleId(0) {
                ws.write_blank(c.row, c.col as u16, &fmt)?;
            }
            continue;
        }
        if let (Some(src), Some(area)) = (&cell.formula, book.spill_area(si, c)) {
            let first = match &cell.value {
                Value::Number(n) => number_text(*n),
                Value::Text(t) => t.clone(),
                Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
                Value::Error(e) => e.as_str().to_string(),
                Value::Empty => String::new(),
            };
            let f = Formula::new(format!("={src}")).set_result(first);
            ws.write_dynamic_array_formula_with_format(c.row, c.col as u16, area.end.row, area.end.col as u16, f, &fmt)?;
            continue;
        }
        match rich_runs(cell, &fmt, formats) {
            Some(runs) => {
                let runs: Vec<(&Format, &str)> = runs.iter().map(|(f, t)| (f, t.as_str())).collect();
                ws.write_rich_string_with_format(c.row, c.col as u16, &runs, &fmt)?;
            }
            None => write_cell(ws, c, cell, &fmt)?,
        }
    }
    if let Some(f) = &sheet.filter {
        ws.autofilter(f.range.start.row, f.range.start.col as u16, f.range.end.row, f.range.end.col as u16)?;
    }
    if let Some(fz) = sheet.freeze {
        ws.set_freeze_panes(fz.row, fz.col as u16)?;
    }
    if let Some(c) = sheet.tab_color {
        ws.set_tab_color(Color::RGB(c));
    }
    ws.set_screen_gridlines(sheet.show_gridlines);
    if let Some(z) = sheet.kept.zoom {
        ws.set_zoom(z);
    }
    if let Some(name) = &sheet.kept.vba_name {
        ws.set_vba_name(name)?;
    }
    // The active sheet is always shown, as Excel requires.
    if !active {
        match sheet.kept.visibility {
            Visibility::Hidden => ws.set_hidden(true),
            Visibility::VeryHidden => ws.set_very_hidden(true),
            Visibility::Visible => ws.set_hidden(false),
        };
    }
    // What the work packages keep on the sheet: rules, tables, charts,
    // notes, print setup, protection.
    super::parts::write_sheet(sheet, ws)
}

/// The workbook as the kind of package it was read as (an .xlsm stays an
/// .xlsm, with its macros).
pub(crate) fn to_bytes(book: &Book, active: usize) -> Result<Vec<u8>, String> {
    to_bytes_as(book, active, book.kept().package)
}

/// The workbook as a given kind of package: saving an .xlsm as .xlsx leaves
/// the macros out, and a template is marked as one.
pub(crate) fn to_bytes_as(book: &Book, active: usize, package: Package) -> Result<Vec<u8>, String> {
    let err = |e: XlsxError| format!("Could not write the .xlsx file: {e}");
    let mut wb = Workbook::new();
    // Font 0 is the workbook's default font, which a cell with no font of its
    // own is in, wherever the file is opened. rust_xlsxwriter's is Calibri 11,
    // so a workbook set in anything else says so before its sheets are added.
    let size = book.kept().default_size.unwrap_or(11.0);
    if book.default_font() != "Calibri" || size != 11.0 {
        let default = Format::new().set_font_name(book.default_font()).set_font_size(size);
        wb.set_default_format(&default, 20, 64).map_err(err)?;
    }
    if let Some(name) = &book.kept().vba_name {
        wb.set_vba_name(name).map_err(err)?;
    }
    let mut formats = Formats { book, cache: HashMap::new() };
    for (i, sheet) in book.sheets().iter().enumerate() {
        let ws = wb.add_worksheet();
        write_sheet(ws, i, sheet, &mut formats, i == active).map_err(err)?;
        if i == active {
            ws.set_active(true);
        }
    }
    for n in book.names() {
        let name = match n.scope.and_then(|i| book.sheets().get(i)) {
            Some(s) => format!("{}!{}", crate::formula::lexer::sheet_prefix(&s.name).trim_end_matches('!'), n.name),
            None => n.name.clone(),
        };
        wb.define_name(name, &format!("={}", n.refers_to)).map_err(err)?;
    }
    let bytes = super::parts::finish(book, wb.save_to_buffer().map_err(err)?)?;
    if package == book.kept().package { Ok(bytes) } else { super::keep::retarget(bytes, package) }
}
