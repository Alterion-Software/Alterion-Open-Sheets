//! The AutoFilter's drop-down buttons on a filtered range's header row, the
//! Sort & Filter and Data Tools ribbon controls, and the Filter rows of the
//! cells menu. What a drop-down opens (its sort, colour, value list and
//! Text, Number or Date Filters) is `dialogs/sort.rs`; the filter itself is
//! `aos_core::data`.

use alterion_shell::ribbon::col;
use aos_core::data::{ColumnFilter, SortKey, SortOn, SortState};
use aos_core::{CellRef, Range, Rgb};
use gpui::{AnyElement, App, Bounds, Div, Window, div, point, prelude::*, px, size};

use crate::contextmenu::Rows;
use crate::dialogs::sort;
use crate::grid::Frame;
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// Whether `Action::ToggleFilter` is offered.
pub const READY: bool = true;

/// Nothing is kept between frames: an open drop-down is a dialog, and holds
/// its own ticks.
#[derive(Debug, Default)]
pub struct Ui {}

/// Clear and Reapply in `Slot::DataSortFilter`; Text to Columns and Remove
/// Duplicates in `Slot::DataTools`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    match slot {
        Slot::DataSortFilter => {
            let s = k.host.state.read(cx);
            let (filter, filtering) = (s.sheet_ref().filter.is_some(), s.book.filtering(s.sheet));
            vec![col(vec![
                k.small("filter-clear", "clear", "Clear", filtering, act(clear), cx),
                k.small("filter-reapply", "sync", "Reapply", filter, act(reapply), cx),
            ])]
        }
        Slot::DataTools => vec![
            k.big("data-text-columns", "column-settings", "Text to Columns", true, act(sort::open_text_to_columns), cx),
            k.big("data-remove-duplicates", "trash", "Remove Duplicates", true, act(sort::open_remove_duplicates), cx),
        ],
        _ => Vec::new(),
    }
}

/// A ribbon command that is one change to the state.
fn act(f: fn(&mut AppState)) -> impl Fn(&Shared, &mut Window, &mut App) + 'static {
    move |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, f)
}

// ---------------------------------------------------------------- edits

/// Say in the status bar how many records the filter shows, as Excel does.
fn report(s: &mut AppState) {
    if let Some((shown, all)) = s.book.filter_count(s.sheet) {
        s.note(format!("{shown} of {all} records found"));
    }
}

/// Filter a column by a value list or by criteria, or (both None) clear its
/// filter. One undo step.
pub fn apply_column(s: &mut AppState, col: u32, keep: Option<Vec<String>>, criteria: Option<ColumnFilter>) {
    let sheet = s.sheet;
    s.apply(|b| b.filter_column(sheet, col, keep, criteria));
    report(s);
}

/// Data > Clear.
pub fn clear(s: &mut AppState) {
    let sheet = s.sheet;
    s.apply(|b| b.clear_filters(sheet));
    report(s);
}

/// Data > Reapply.
pub fn reapply(s: &mut AppState) {
    let sheet = s.sheet;
    s.apply(|b| b.reapply_filter(sheet));
    report(s);
}

/// Sort the filter's data by one of its columns, from its drop-down: by
/// value, or one colour first.
pub fn sort_column(s: &mut AppState, col: u32, on: SortOn, descending: bool) {
    let Some(f) = &s.sheet_ref().filter else { return };
    if f.range.rows() < 2 {
        return;
    }
    let range = Range::new(CellRef::new(f.range.start.row + 1, f.range.start.col), f.range.end);
    let key = SortKey { on, ..SortKey::values(col, descending) };
    let state = SortState { range, columns: false, case_sensitive: false, keys: vec![key] };
    let sheet = s.sheet;
    if !s.allowed(aos_core::protect::Act::Sort(state.range)) {
        return;
    }
    s.apply(|b| b.sort_by_keys(sheet, &state));
    s.note(format!("Sorted {}", range.a1()));
}

#[derive(Clone, Copy)]
enum By {
    Value,
    Fill,
    Font,
}

/// The cells menu's Filter by Selected Cell's Value, Color or Font Color: the
/// active cell's column filtered to what it is, the filter switched on around
/// it first if there is none. One undo step.
fn filter_by_cell(s: &mut AppState, by: By) {
    let cell = s.active();
    let sheet = s.sheet;
    let range = match &s.sheet_ref().filter {
        Some(f) => f.range,
        None => s.data_region(),
    };
    if !range.contains(cell) || cell.row == range.start.row {
        s.note("Pick a cell in the filtered data");
        return;
    }
    let (keep, criteria) = match by {
        By::Value => (Some(vec![s.book.view(sheet, cell).text]), None),
        By::Fill => (None, Some(ColumnFilter::Color { font: false, color: s.book.cell_colour(sheet, cell, false) })),
        By::Font => (None, Some(ColumnFilter::Color { font: true, color: s.book.cell_colour(sheet, cell, true) })),
    };
    let fresh = s.sheet_ref().filter.is_none();
    s.apply(|b| {
        if fresh {
            b.set_filter(sheet, Some(range));
        }
        b.filter_column(sheet, cell.col, keep, criteria);
    });
    report(s);
}

// ------------------------------------------------------------ the grid

/// Where a header cell's drop-down button is, relative to the grid: its
/// left, top and side.
fn button_at(frame: &Frame, header: CellRef) -> Option<(f32, f32, f32)> {
    let (x, y, w, h) = frame.rect_of(Range::cell(header))?;
    let side = 15.0_f32.min(h - 2.0).min(w - 2.0);
    (side >= 6.0).then_some((x + w - side - 1.0, y + h - side - 1.0, side))
}

/// The drop-down buttons in the header cells of `s.sheet_ref().filter`: an
/// arrow, a funnel once the column is filtered, and a small arrow in the
/// corner of the column the filter was last sorted by.
pub fn paint_overlay(_ui: &Ui, s: &AppState, frame: &Frame, window: &mut Window, cx: &mut App) {
    let Some(f) = &s.sheet_ref().filter else { return };
    let c = *cx.colours();
    // `local` takes the grid's origin off a window position; taking it off
    // the window's own origin gives it back.
    let (ox, oy) = frame.local(point(px(0.0), px(0.0)));
    let at = |x: f32, y: f32| point(px(x - ox), px(y - oy));
    let sorted = f.sort.as_ref().and_then(|st| st.keys.first().map(|k| (k.index, k.descending)));
    for column in f.range.start.col..=f.range.end.col {
        let Some((x, y, side)) = button_at(frame, CellRef::new(f.range.start.row, column)) else { continue };
        let filtered = s.book.column_filtered(s.sheet, column);
        let bounds = Bounds::new(at(x, y), size(px(side), px(side)));
        window.paint_quad(gpui::quad(bounds, px(2.0), c.surface_2, px(1.0), c.line, gpui::BorderStyle::Solid));
        let mid = x + side / 2.0;
        let mut path = gpui::PathBuilder::fill();
        if filtered {
            // A funnel: a wide triangle over a stem.
            let top = y + side * 0.28;
            path.move_to(at(x + side * 0.2, top));
            path.line_to(at(x + side * 0.8, top));
            path.line_to(at(mid + 1.0, top + side * 0.3));
            path.line_to(at(mid + 1.0, top + side * 0.5));
            path.line_to(at(mid - 1.0, top + side * 0.6));
            path.line_to(at(mid - 1.0, top + side * 0.3));
            path.line_to(at(x + side * 0.2, top));
        } else {
            let top = y + side * 0.4;
            path.move_to(at(mid - side * 0.25, top));
            path.line_to(at(mid + side * 0.25, top));
            path.line_to(at(mid, top + side * 0.25));
            path.line_to(at(mid - side * 0.25, top));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, if filtered { c.accent } else { c.ink_soft });
        }
        if let Some((index, descending)) = sorted
            && index == column
        {
            let (tip, base) = if descending { (y + side - 3.0, y + side - 6.0) } else { (y + side - 6.0, y + side - 3.0) };
            let mut arrow = gpui::PathBuilder::fill();
            arrow.move_to(at(x + side - 5.0, base));
            arrow.line_to(at(x + side - 1.5, base));
            arrow.line_to(at(x + side - 3.25, tip));
            arrow.line_to(at(x + side - 5.0, base));
            if let Ok(arrow) = arrow.build() {
                window.paint_path(arrow, c.accent);
            }
        }
    }
}

/// A press on the grid at (`x`, `y`), relative to it. True when it landed on
/// a filter button and was taken: the column's drop-down opens.
pub fn mouse_down(shared: &Shared, frame: &Frame, x: f32, y: f32, _window: &mut Window, cx: &mut App) -> bool {
    let hit = {
        let s = shared.state.read(cx);
        let Some(f) = &s.sheet_ref().filter else { return false };
        (f.range.start.col..=f.range.end.col).find(|&column| {
            button_at(frame, CellRef::new(f.range.start.row, column))
                .is_some_and(|(bx, by, side)| x >= bx && x < bx + side && y >= by && y < by + side)
        })
    };
    match hit {
        Some(column) => {
            shared.state.edit(cx, |s| sort::open_filter(s, column));
            true
        }
        None => false,
    }
}

/// Excel's Filter submenu on the cells menu: Reapply, and filter by the
/// selected cell's value, fill or font colour.
pub fn context_menu(menu: &ContextMenu, rows: &mut Rows, cx: &App) {
    if !matches!(menu, ContextMenu::Cells { .. }) {
        return;
    }
    rows.separator();
    rows.header("Filter");
    rows.item("sync", "Reapply", None, true, |shared, _, cx| shared.state.edit(cx, reapply), cx);
    for (label, by) in [
        ("Filter by Selected Cell's Value", By::Value),
        ("Filter by Selected Cell's Color", By::Fill),
        ("Filter by Selected Cell's Font Color", By::Font),
    ] {
        rows.item("filter", label, None, true, move |shared, _, cx| shared.state.edit(cx, |s| filter_by_cell(s, by)), cx);
    }
}

/// `Action::ToggleFilter`.
pub fn run(shared: &Shared, _action: Action, _window: &mut Window, cx: &mut App) {
    shared.state.edit(cx, |s| s.toggle_filter());
}

/// How a colour is named where the drop-down and the Sort dialog offer it.
pub fn colour_name(colour: Option<Rgb>, font: bool) -> String {
    match colour {
        Some(c) => format!("#{c:06X}"),
        None if font => "Automatic".into(),
        None => "No Fill".into(),
    }
}

/// A colour's swatch, beside its name.
pub fn swatch(colour: Option<Rgb>, cx: &App) -> Div {
    let c = *cx.colours();
    div()
        .size(px(12.0))
        .flex_none()
        .border_1()
        .border_color(c.line)
        .rounded(px(2.0))
        .bg(colour.map(crate::grid::rgb).unwrap_or(c.paper))
}
