//! Insert > PivotTable, PivotTable Analyze's commands on the Data tab, and
//! the pivot table rows of the cell context menu. The model is
//! `aos_core::pivot`; the dialog is `dialogs/pivot.rs`.
//!
//! Fields are arranged in the PivotTable Fields dialog rather than a pane
//! beside the grid, so `pane` draws nothing.

use gpui::{AnyElement, App, Window};

use crate::contextmenu::Rows;
use crate::dialogs::pivot::KEY;
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Dialog, Edit};
use crate::workspace::Shared;

/// Whether `Action::InsertPivotTable` is offered.
pub const READY: bool = true;

/// Nothing is kept between frames.
#[derive(Debug, Default)]
pub struct Ui {}

/// The pivot table the active cell is in, by index on the active sheet.
fn current(s: &AppState) -> Option<usize> {
    s.book.pivot_at(s.sheet, s.active())
}

fn open_fields(s: &mut AppState) {
    match current(s) {
        Some(i) => s.dialog = Some(Dialog::Panel { key: KEY, arg: i + 1 }),
        None => s.note("Select a cell in a pivot table first."),
    }
}

fn refresh(s: &mut AppState) {
    let sheet = s.sheet;
    let Some(i) = current(s) else {
        s.note("Select a cell in a pivot table first.");
        return;
    };
    if let Err(why) = s.apply(|b| b.refresh_pivot(sheet, i)) {
        s.dialog = Some(Dialog::Message { title: "PivotTable".into(), body: why });
    }
}

fn refresh_all(s: &mut AppState) {
    match s.apply(|b| b.refresh_all_pivots()) {
        Ok(()) => s.note("Pivot tables refreshed"),
        Err(why) => s.dialog = Some(Dialog::Message { title: "PivotTable".into(), body: why }),
    }
}

fn delete(s: &mut AppState) {
    let sheet = s.sheet;
    if let Some(i) = current(s) {
        s.apply(|b| b.delete_pivot(sheet, i));
    }
}

/// PivotTable in `Slot::InsertTables`; Refresh All in `Slot::DataTools`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    match slot {
        Slot::InsertTables => vec![k.big(
            "insert-pivot",
            "tables",
            "PivotTable",
            true,
            |shared: &Shared, window: &mut Window, cx: &mut App| run(shared, Action::InsertPivotTable, window, cx),
            cx,
        )],
        Slot::DataTools => {
            let any = k.host.state.read(cx).book.sheets().iter().any(|s| !s.pivots.tables.is_empty());
            vec![k.big(
                "data-refresh-all",
                "sync",
                "Refresh All",
                any,
                |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, refresh_all),
                cx,
            )]
        }
        _ => Vec::new(),
    }
}

/// Fields are chosen in a dialog; there is no pane.
pub fn pane(_ui: &Ui, _shared: &Shared, _cx: &App) -> Option<AnyElement> {
    None
}

/// Refresh, PivotTable Fields and Delete PivotTable, on a pivot table's cells.
pub fn context_menu(menu: &ContextMenu, rows: &mut Rows, cx: &App) {
    if !matches!(menu, ContextMenu::Cells { .. }) || current(rows.shared().state.read(cx)).is_none() {
        return;
    }
    rows.separator();
    rows.item("sync", "Refresh", None, true, |shared, _, cx| shared.state.edit(cx, refresh), cx);
    rows.item("tables", "PivotTable Fields...", None, true, |shared, _, cx| shared.state.edit(cx, open_fields), cx);
    rows.item("trash", "Delete PivotTable", None, true, |shared, _, cx| shared.state.edit(cx, delete), cx);
}

/// `Action::InsertPivotTable`: the fields of the pivot table the active
/// cell is in, or Create PivotTable from the selection.
pub fn run(shared: &Shared, action: Action, _window: &mut Window, cx: &mut App) {
    if action != Action::InsertPivotTable {
        return;
    }
    shared.state.edit(cx, |s| {
        if current(s).is_some() {
            open_fields(s);
        } else {
            s.dialog = Some(Dialog::Panel { key: KEY, arg: 0 });
        }
    });
}
