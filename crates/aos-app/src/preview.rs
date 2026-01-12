//! Read-only drawings of a workbook: the small sheet thumbnails on the Home
//! and New pages, and the pages on the Print page.
//!
//! A thumbnail is built as one SVG string and handed to a gpui `img` (through
//! `alterion_shell::preview::as_image`), which is
//! still the cheapest way to draw a picture nobody clicks. A printed page is
//! laid out from the same page cut the PDF writer is given, so the preview
//! breaks its pages where the print does.

use aos_core::print::{PageCut, PrintSetup};
use aos_core::{Book, CellRef, HAlign, Range};
use gpui::{Div, FontWeight, div, prelude::*, px};

// ------------------------------------------------------------ a thumbnail

/// How much of a sheet a thumbnail shows: enough rows and columns to show the
/// shape of the data, few enough that each one is still a visible mark.
const THUMB_ROWS: u32 = 12;
const THUMB_COLS: u32 = 6;

/// The thumbnail's colours. Drawn in the card's well, which is dark in both
/// themes, so these are fixed rather than read from a theme.
const PAPER: &str = "#15191a";
const RULE: &str = "rgba(216,231,232,0.12)";
const INK: &str = "#cfe3e3";
const HEADING: &str = "#a5d3d3";
const NUMBER: &str = "#5fa8a8";

/// Draw the start of a workbook's first sheet as a small grid.
///
/// Not a rendering of it. A thumbnail three centimetres across cannot show
/// figures, so it shows the shape of the sheet: which cells hold something,
/// how long it is, whether it is a number or words, and which row is the
/// heading. That is what somebody picking a template or a recent workbook is
/// actually recognising, and it is read from the workbook rather than invented.
pub fn sheet_markup(book: &Book, width: f64, height: f64) -> String {
    let mut out = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}' viewBox='0 0 {width} {height}'>\
         <rect width='{width}' height='{height}' fill='{PAPER}'/>"
    );
    let cell_w = width / f64::from(THUMB_COLS);
    let cell_h = height / f64::from(THUMB_ROWS);
    for col in 1..THUMB_COLS {
        let x = f64::from(col) * cell_w;
        out.push_str(&format!("<line x1='{x:.1}' y1='0' x2='{x:.1}' y2='{height}' stroke='{RULE}'/>"));
    }
    for row in 1..THUMB_ROWS {
        let y = f64::from(row) * cell_h;
        out.push_str(&format!("<line x1='0' y1='{y:.1}' x2='{width}' y2='{y:.1}' stroke='{RULE}'/>"));
    }

    let Some(sheet) = book.sheets().first() else {
        out.push_str("</svg>");
        return out;
    };
    let origin = sheet.used_range().map(|used| used.start).unwrap_or_default();
    let shown = Range::new(origin, CellRef::new(origin.row + THUMB_ROWS - 1, origin.col + THUMB_COLS - 1));
    for (at, _) in sheet.cells_in(shown) {
        let view = book.view(0, at);
        let text = view.text.trim();
        if text.is_empty() {
            continue;
        }
        let row = f64::from(at.row - origin.row);
        let col = f64::from(at.col - origin.col);
        // The mark's length follows the text's, so a long label and a short
        // figure look different, capped at the cell it sits in.
        let room = cell_w - 6.0;
        let length = (text.chars().count() as f64 * room / 12.0).clamp(room * 0.25, room);
        let x = if view.is_number || view.align == HAlign::Right {
            col * cell_w + cell_w - 3.0 - length
        } else {
            col * cell_w + 3.0
        };
        let y = row * cell_h + cell_h * 0.35;
        let colour = if view.style.bold {
            HEADING
        } else if view.is_number {
            NUMBER
        } else {
            INK
        };
        let thick = if view.style.bold { cell_h * 0.38 } else { cell_h * 0.28 };
        out.push_str(&format!(
            "<rect x='{x:.1}' y='{y:.1}' width='{length:.1}' height='{thick:.1}' rx='1' fill='{colour}'/>"
        ));
    }
    out.push_str("</svg>");
    out
}

// ---------------------------------------------------------- a printed page

/// Points on paper per pixel of the grid: the grid is measured in pixels at
/// 96 to the inch and a page in points at 72.
const POINTS_PER_PIXEL: f32 = 0.75;

/// One printed page as an element `width` pixels wide: the paper, the cells
/// of `cut` with their text, and the gridlines when the setup prints them.
///
/// Laid out from the page cut the PDF writer is given and at the scale it is
/// given, so a column that starts a new page in the print starts one here.
pub fn page(book: &Book, cut: &PageCut, setup: &PrintSetup, width: f32) -> Div {
    let (page_w, _) = aos_core::print::page_size_pt(setup);
    let factor = width / page_w;
    let height = page_height(setup, width);
    let margin = setup.margin_pt * factor;
    let sheet = book.sheet(cut.sheet);
    // Pixels in the grid to pixels on this picture of the page.
    let scale = POINTS_PER_PIXEL * cut.scale * factor;

    let mut lefts = Vec::new();
    let mut x = margin;
    for col in cut.cols.0..=cut.cols.1 {
        lefts.push(x);
        x += sheet.cols.size(col) * scale;
    }
    let right = x;
    let mut tops = Vec::new();
    let mut y = margin;
    for row in cut.rows.0..=cut.rows.1 {
        tops.push(y);
        y += sheet.rows.size(row) * scale;
    }
    let bottom = y;

    let line = |left: f32, top: f32, w: f32, h: f32| {
        div().absolute().left(px(left)).top(px(top)).w(px(w)).h(px(h)).bg(gpui::rgba(0x0000_0040))
    };
    let mut paper = div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .overflow_hidden()
        .bg(gpui::white())
        .text_color(gpui::black());
    if setup.gridlines {
        for left in lefts.iter().copied().chain(std::iter::once(right)) {
            paper = paper.child(line(left, margin, 0.5, bottom - margin));
        }
        for top in tops.iter().copied().chain(std::iter::once(bottom)) {
            paper = paper.child(line(margin, top, right - margin, 0.5));
        }
    }

    let range = Range::new(CellRef::new(cut.rows.0, cut.cols.0), CellRef::new(cut.rows.1, cut.cols.1));
    for (at, _) in sheet.cells_in(range) {
        let view = book.view(cut.sheet, at);
        if view.text.is_empty() {
            continue;
        }
        let row = (at.row - cut.rows.0) as usize;
        let col = (at.col - cut.cols.0) as usize;
        let (Some(&left), Some(&top)) = (lefts.get(col), tops.get(row)) else { continue };
        let w = sheet.cols.size(at.col) * scale;
        let h = sheet.rows.size(at.row) * scale;
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        let size = (view.style.points() * cut.scale * factor).max(1.0);
        let colour = view.color.map(|rgb| gpui::rgb(rgb).into()).unwrap_or(gpui::black());
        let cell = div()
            .absolute()
            .left(px(left + 1.0))
            .top(px(top))
            .w(px((w - 2.0).max(0.0)))
            .h(px(h))
            .flex()
            .items_end()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(size))
            .line_height(px(h))
            .text_color(colour)
            .when(view.style.bold, |d| d.font_weight(FontWeight::BOLD))
            .when(view.style.italic, |d| d.italic())
            .when(view.style.underline, |d| d.underline());
        let cell = match view.align {
            HAlign::Right => cell.justify_end(),
            HAlign::Center | HAlign::CenterAcross => cell.justify_center(),
            _ => cell,
        };
        paper = paper.child(cell.child(view.text.clone()));
    }
    paper
}

/// The height a page `width` pixels wide is drawn at.
pub fn page_height(setup: &PrintSetup, width: f32) -> f32 {
    let (page_w, page_h) = aos_core::print::page_size_pt(setup);
    page_h * width / page_w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_workbook_is_still_a_grid() {
        let markup = sheet_markup(&Book::new(), 82.0, 116.0);
        assert!(markup.starts_with("<svg"));
        assert!(markup.ends_with("</svg>"));
        assert!(markup.contains("<line"));
        assert!(!markup.contains("rx='1'"), "an empty sheet has no marks");
    }

    #[test]
    fn a_filled_cell_leaves_a_mark() {
        let mut book = Book::new();
        book.set_input(0, CellRef::new(0, 0), "Revenue").expect("text goes in");
        book.set_input(0, CellRef::new(1, 0), "1200").expect("a number goes in");
        let markup = sheet_markup(&book, 82.0, 116.0);
        assert_eq!(markup.matches("rx='1'").count(), 2);
        assert!(markup.contains(NUMBER), "a number is drawn as a number");
    }

    #[test]
    fn a_page_keeps_the_shape_of_its_paper() {
        let setup = PrintSetup::default();
        let (w, h) = aos_core::print::page_size_pt(&setup);
        assert!((page_height(&setup, 200.0) - 200.0 * h / w).abs() < 0.01);
    }
}
