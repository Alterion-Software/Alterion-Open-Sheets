//! The Page Layout tab, headers and footers, print titles, page breaks and
//! Page Break Preview. The print model is `aos_core::print` (`SheetPrint`);
//! Page Setup is `dialogs/pagesetup.rs`.
//!
//! Every command here changes the active sheet's `SheetPrint` through
//! `Book::edit_meta`, so it is one undo step, is saved in the .xlsx, and is
//! what the Print page and Export PDF start from.

use std::cell::RefCell;

use alterion_shell::ribbon::{LARGE, SMALL};
use aos_core::print::{Margins, Paper, PrintSetup, SheetPrint};
use aos_core::{CellRef, Range};
use gpui::{AnyElement, App, Bounds, Hsla, Window, point, px, size};

use crate::controls::MenuOption;
use crate::dialogs::pagesetup;
use crate::grid::Frame;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, Dialog, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// Whether the Page Layout tab is shown.
pub const READY: bool = true;

/// Page Break Preview, on or off, and the page edges last worked out for it.
#[derive(Debug, Default)]
pub struct Ui {
    pub preview: bool,
    /// Where pages start, cut again only when the workbook or sheet changes.
    cache: RefCell<Option<Edges>>,
}

/// Where pages start on one sheet: the generation and sheet they were cut
/// for, the rows and columns each page after the first starts at, and the
/// range that prints.
#[derive(Debug, Clone, PartialEq)]
struct Edges {
    generation: u64,
    sheet: usize,
    rows: Vec<u32>,
    cols: Vec<u32>,
    printed: Option<Range>,
}

/// Work out where pages start on the active sheet, from its own setup.
fn edges(s: &AppState) -> Edges {
    let setup = s.sheet_ref().print.setup.clone();
    let cuts = aos_core::print::paginate(&s.book, s.sheet, &setup);
    let mut rows: Vec<u32> = cuts.iter().map(|c| c.rows.0).collect();
    let mut cols: Vec<u32> = cuts.iter().map(|c| c.cols.0).collect();
    rows.sort_unstable();
    rows.dedup();
    cols.sort_unstable();
    cols.dedup();
    let printed = cuts.iter().fold(None::<Range>, |acc, c| {
        let r = Range::new(CellRef::new(c.rows.0, c.cols.0), CellRef::new(c.rows.1, c.cols.1));
        Some(acc.map_or(r, |a| a.union(&r)))
    });
    // The first page's start is the edge of the print, not a break.
    if !rows.is_empty() {
        rows.remove(0);
    }
    if !cols.is_empty() {
        cols.remove(0);
    }
    Edges { generation: s.book.generation(), sheet: s.sheet, rows, cols, printed }
}

/// Change the active sheet's print settings as one undo step.
fn edit(s: &mut AppState, f: impl FnOnce(&mut SheetPrint)) {
    let sheet = s.sheet;
    s.apply(|b| b.edit_meta(sheet, |m| f(&mut m.print)));
}

fn edit_setup(s: &mut AppState, f: impl FnOnce(&mut PrintSetup)) {
    edit(s, |p| f(&mut p.setup));
}

/// Open Page Setup on one of its pages.
pub fn open_setup(s: &mut AppState, page: usize) {
    s.dialog = Some(Dialog::Panel { key: pagesetup::KEY, arg: page });
}

fn pages_label(n: u32) -> String {
    match n {
        0 => "Automatic".to_string(),
        1 => "1 page".to_string(),
        n => format!("{n} pages"),
    }
}

/// The Scale to Fit menus: Automatic, then 1 to 9 pages.
fn pages_options(current: u32) -> Vec<MenuOption> {
    (0..=9).map(|n| MenuOption::new("scale", &pages_label(n), &n.to_string()).checked(current == n)).collect()
}

/// The Scale menu: Excel's spin box steps, as a list.
const SCALES: [u16; 12] = [25, 40, 50, 60, 70, 75, 80, 85, 90, 100, 125, 150];

/// Insert Page Break: above the active cell's row and left of its column,
/// or only one of them when the cell is in the first row or column, which is
/// what Excel does.
pub fn insert_break(s: &mut AppState) {
    let at = s.active();
    edit(s, |p| {
        if at.row > 0 && !p.row_breaks.contains(&at.row) {
            p.toggle_break(true, at.row);
        }
        if at.col > 0 && !p.col_breaks.contains(&at.col) {
            p.toggle_break(false, at.col);
        }
    });
}

/// Remove Page Break: the breaks along the active cell's top and left edges.
pub fn remove_break(s: &mut AppState) {
    let at = s.active();
    edit(s, |p| {
        p.row_breaks.retain(|&r| r != at.row);
        p.col_breaks.retain(|&c| c != at.col);
    });
}

fn margins_pick(shared: &Shared, value: &str, _: &mut Window, cx: &mut App) {
    shared.state.edit(cx, |s| match Margins::PRESETS.iter().find(|(n, _)| *n == value) {
        Some((_, m)) => {
            let m = *m;
            edit_setup(s, |st| st.margins = m);
        }
        None => open_setup(s, pagesetup::MARGINS),
    })
}

fn paper_pick(shared: &Shared, value: &str, _: &mut Window, cx: &mut App) {
    shared.state.edit(cx, |s| match Paper::named(value) {
        Some(paper) => edit_setup(s, |st| st.paper = paper),
        None => open_setup(s, pagesetup::PAGE),
    })
}

fn area_pick(shared: &Shared, value: &str, _: &mut Window, cx: &mut App) {
    let set = value == "set";
    shared.state.edit(cx, |s| {
        let selection = s.selection.current();
        edit_setup(s, |st| st.area = set.then_some(selection));
    })
}

fn breaks_pick(shared: &Shared, value: &str, _: &mut Window, cx: &mut App) {
    shared.state.edit(cx, |s| match value {
        "insert" => insert_break(s),
        "remove" => remove_break(s),
        _ => edit(s, |p| {
            p.row_breaks.clear();
            p.col_breaks.clear();
        }),
    })
}

/// Width or Height in Scale to Fit: pages that way, 0 for automatic.
fn fit_pick(wide_side: bool) -> impl Fn(&Shared, &str, &mut Window, &mut App) + 'static {
    move |shared: &Shared, value: &str, _: &mut Window, cx: &mut App| {
        let n: u32 = value.parse().unwrap_or(0);
        shared.state.edit(cx, |s| {
            edit_setup(s, |st| {
                let (mut w, mut t) = st.fit.unwrap_or((0, 0));
                if wide_side {
                    w = n;
                } else {
                    t = n;
                }
                st.fit = (w > 0 || t > 0).then_some((w, t));
                st.scale = 100;
            })
        })
    }
}

fn scale_pick(shared: &Shared, value: &str, _: &mut Window, cx: &mut App) {
    shared.state.edit(cx, |s| match value.parse::<u16>() {
        Ok(n) => edit_setup(s, |st| st.scale = n),
        Err(_) => open_setup(s, pagesetup::PAGE),
    })
}

/// `Slot::PageSetup`, `Slot::PageScale`, `Slot::PageSheetOptions`, Header &
/// Footer in `Slot::InsertText`, Page Break Preview in `Slot::ViewWorkbook`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    let s = k.host.state.read(cx);
    let p = s.sheet_ref().print.clone();
    let st = &p.setup;
    match slot {
        Slot::PageSetup => {
            let mut margins: Vec<MenuOption> = Margins::PRESETS
                .iter()
                .map(|(name, m)| {
                    let label = format!("{name}: top {:.2} in, bottom {:.2} in, left {:.2} in, right {:.2} in", m.top, m.bottom, m.left, m.right);
                    MenuOption::new("layout", &label, name).checked(st.margins == *m)
                })
                .collect();
            margins.push(MenuOption::separator());
            margins.push(MenuOption::new("settings", "Custom Margins...", "custom").checked(st.margins.preset_name().is_none()));
            let orientation = vec![
                MenuOption::new("page-portrait", "Portrait", "portrait").checked(!st.landscape),
                MenuOption::new("page-landscape", "Landscape", "landscape").checked(st.landscape),
            ];
            let mut papers: Vec<MenuOption> = Paper::ALL
                .iter()
                .map(|paper| {
                    let (w, h) = paper.size_pt();
                    let label = format!("{} ({:.2} in x {:.2} in)", paper.name(), w / 72.0, h / 72.0);
                    MenuOption::new("page-single", &label, paper.name()).checked(st.paper == *paper)
                })
                .collect();
            papers.push(MenuOption::separator());
            papers.push(MenuOption::new("settings", "More Paper Sizes...", "more"));
            let area = vec![
                MenuOption::new("select-all", "Set Print Area", "set"),
                MenuOption::new("clear", "Clear Print Area", "clear"),
            ];
            let breaks = vec![
                MenuOption::new("page-break", "Insert Page Break", "insert"),
                MenuOption::new("page-break", "Remove Page Break", "remove"),
                MenuOption::new("clear", "Reset All Page Breaks", "reset"),
            ];
            vec![
                k.menu(("page-margins", "layout"), "Margins", LARGE, margins, margins_pick, cx),
                k.menu(
                    ("page-orientation", if st.landscape { "page-landscape" } else { "page-portrait" }),
                    "Orientation",
                    LARGE,
                    orientation,
                    |shared, value, _, cx| {
                        let landscape = value == "landscape";
                        shared.state.edit(cx, |s| edit_setup(s, |st| st.landscape = landscape))
                    },
                    cx,
                ),
                k.menu(("page-size", "page-single"), "Size", LARGE, papers, paper_pick, cx),
                k.menu(("page-area", "select-all"), "Print Area", LARGE, area, area_pick, cx),
                k.menu(("page-breaks", "page-break"), "Breaks", LARGE, breaks, breaks_pick, cx),
                k.big(
                    "page-titles",
                    "tables",
                    "Print Titles",
                    true,
                    |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| open_setup(s, pagesetup::SHEET)),
                    cx,
                ),
                k.big(
                    "page-setup",
                    "settings",
                    "Page Setup",
                    true,
                    |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| open_setup(s, pagesetup::PAGE)),
                    cx,
                ),
            ]
        }
        Slot::PageScale => {
            let (wide, tall) = st.fit.unwrap_or((0, 0));
            let scale_options: Vec<MenuOption> = SCALES
                .iter()
                .map(|n| MenuOption::new("scale", &format!("{n}%"), &n.to_string()).checked(st.fit.is_none() && st.scale == *n))
                .chain([MenuOption::separator(), MenuOption::new("settings", "More...", "more")])
                .collect();
            vec![
                k.menu(("page-width", "scale"), format!("Width: {}", pages_label(wide)), SMALL, pages_options(wide), fit_pick(true), cx),
                k.menu(("page-height", "scale"), format!("Height: {}", pages_label(tall)), SMALL, pages_options(tall), fit_pick(false), cx),
                // Scale only applies when neither Width nor Height is set, as
                // in Excel, which greys it out otherwise.
                k.menu(
                    ("page-scale", "zoom-in"),
                    format!("Scale: {}%", st.scale),
                    SMALL.enabled(st.fit.is_none()),
                    scale_options,
                    scale_pick,
                    cx,
                ),
            ]
        }
        Slot::PageSheetOptions => {
            let view_grid = s.sheet_ref().show_gridlines;
            let view_heads = s.show_headings;
            vec![
                k.check(
                    "page-grid-view",
                    "View Gridlines",
                    view_grid,
                    |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| s.toggle_gridlines()),
                    cx,
                ),
                k.check(
                    "page-grid-print",
                    "Print Gridlines",
                    st.gridlines,
                    |shared: &Shared, _: &mut Window, cx: &mut App| {
                        shared.state.edit(cx, |s| edit_setup(s, |st| st.gridlines = !st.gridlines))
                    },
                    cx,
                ),
                k.check(
                    "page-head-view",
                    "View Headings",
                    view_heads,
                    |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| s.show_headings = !s.show_headings),
                    cx,
                ),
                k.check(
                    "page-head-print",
                    "Print Headings",
                    st.headings,
                    |shared: &Shared, _: &mut Window, cx: &mut App| {
                        shared.state.edit(cx, |s| edit_setup(s, |st| st.headings = !st.headings))
                    },
                    cx,
                ),
            ]
        }
        Slot::InsertText => vec![k.big(
            "insert-header",
            "paragraph",
            "Header & Footer",
            true,
            |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| open_setup(s, pagesetup::HEADER)),
            cx,
        )],
        Slot::ViewWorkbook => {
            let preview = s.features.pagelayout.preview;
            vec![
                k.big(
                    "view-normal",
                    "task-sheet",
                    "Normal",
                    preview,
                    |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| s.features.pagelayout.preview = false),
                    cx,
                ),
                k.big(
                    "view-page-breaks",
                    "page-break",
                    "Page Break Preview",
                    !preview,
                    |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, |s| s.features.pagelayout.preview = true),
                    cx,
                ),
            ]
        }
        _ => Vec::new(),
    }
}

/// Page breaks over the cells. In Page Break Preview the printed range is
/// outlined, automatic breaks are dashed and manual ones solid, both in the
/// accent, and cells outside the print are shaded. Normal view draws nothing.
pub fn paint_overlay(ui: &Ui, s: &AppState, frame: &Frame, window: &mut Window, cx: &mut App) {
    if !ui.preview {
        return;
    }
    let stale = ui.cache.borrow().as_ref().is_none_or(|e| e.generation != s.book.generation() || e.sheet != s.sheet);
    if stale {
        *ui.cache.borrow_mut() = Some(edges(s));
    }
    let Some(e) = ui.cache.borrow().clone() else { return };
    let c = *cx.colours();
    let (ox, oy) = frame.local(point(px(0.0), px(0.0)));
    let (left, top, right, bottom) = frame.cell_area();
    let paint = |window: &mut Window, x: f32, y: f32, w: f32, h: f32, colour: Hsla| {
        let bounds = Bounds::new(point(px(x - ox), px(y - oy)), size(px(w.max(0.0)), px(h.max(0.0))));
        window.paint_quad(gpui::fill(bounds, colour));
    };
    let manual = &s.sheet_ref().print;
    let rows: Vec<(u32, f32, f32)> = frame.visible_rows().collect();
    let cols: Vec<(u32, f32, f32)> = frame.visible_cols().collect();
    // Shade what does not print.
    let shade = c.ink_faint.opacity(0.18);
    match e.printed {
        Some(printed) => {
            for &(row, y, h) in &rows {
                for &(col, x, w) in &cols {
                    if !printed.contains(CellRef::new(row, col)) {
                        paint(window, x, y, w, h, shade);
                    }
                }
            }
        }
        None => paint(window, left, top, right - left, bottom - top, shade),
    }
    let accent = c.accent;
    let rule = |window: &mut Window, horizontal: bool, at: f32, from: f32, to: f32, solid: bool| {
        let thick = if solid { 2.5 } else { 1.5 };
        let (step, len) = if solid { (to - from, to - from) } else { (10.0, 6.0) };
        let mut p = from;
        while p < to && step > 0.0 {
            let l = len.min(to - p);
            if horizontal {
                paint(window, p, at - thick / 2.0, l, thick, accent);
            } else {
                paint(window, at - thick / 2.0, p, thick, l, accent);
            }
            p += step;
        }
    };
    for &(row, y, _) in &rows {
        if e.rows.contains(&row) {
            rule(window, true, y, left, right, manual.row_breaks.contains(&row));
        }
    }
    for &(col, x, _) in &cols {
        if e.cols.contains(&col) {
            rule(window, false, x, top, bottom, manual.col_breaks.contains(&col));
        }
    }
    if let Some(printed) = e.printed
        && let Some((x, y, w, h)) = frame.rect_of(printed)
    {
        rule(window, true, y, x, x + w, true);
        rule(window, true, y + h, x, x + w, true);
        rule(window, false, x, y, y + h, true);
        rule(window, false, x + w, y, y + h, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_menu_marks_the_current_choice() {
        let options = pages_options(2);
        assert_eq!(options.len(), 10);
        assert!(options[2].checked);
        assert!(!options[0].checked);
        assert_eq!(pages_label(0), "Automatic");
        assert_eq!(pages_label(1), "1 page");
    }
}
