//! The interface to Excel tables: Insert > Table, Home > Format as Table
//! and the Table Design commands. The model and its banding are
//! `aos_core::table`; the dialogs are `dialogs/table.rs`.
//!
//! Owned by WP6. Excel puts the Table Design commands on a tab of their own
//! that shows while the selection is in a table; until the ribbon has
//! contextual tabs they are a Table Design menu beside Insert > Table, shown
//! on the same condition. On a totals row cell the menu also holds the
//! column's total function, which Excel offers from a drop-down on the cell.

use alterion_shell::ribbon::LARGE;
use aos_core::table::TotalFn;
use gpui::{AnyElement, App, Window};

use crate::contextmenu::Rows;
use crate::controls::MenuOption;
use crate::dialogs::table as dialog;
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Edit};
use crate::workspace::{Shared, run_action};

/// Whether `Action::InsertTable` is offered.
pub const READY: bool = true;

/// Table (and, in a table, Table Design) in `Slot::InsertTables`, Format as
/// Table in `Slot::HomeStyles`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    match slot {
        Slot::InsertTables => {
            let table = k.big(
                "insert-table",
                "tables",
                "Table",
                true,
                |shared: &Shared, window: &mut Window, cx: &mut App| run_action(shared, Action::InsertTable, window, cx),
                cx,
            );
            [Some(table), design_menu(k, cx)].into_iter().flatten().collect()
        }
        Slot::HomeStyles => vec![k.big(
            "format-as-table",
            "text-styles",
            "Format as Table",
            true,
            |shared: &Shared, _: &mut Window, cx: &mut App| shared.state.edit(cx, dialog::open_gallery),
            cx,
        )],
        _ => Vec::new(),
    }
}

/// The table the active cell is in, by index on the active sheet.
fn current(s: &AppState) -> Option<usize> {
    s.book.table_at(s.sheet, s.active())
}

/// Table Design, as one menu: Properties, Tools, Table Style Options, Table
/// Styles, and on a totals cell its function.
fn design_menu(k: &Kit, cx: &App) -> Option<AnyElement> {
    let s = k.host.state.read(cx);
    let t = &s.sheet_ref().tables.tables[current(s)?];
    let mut options = vec![
        MenuOption::new("tag", &format!("Table Name: {}...", t.name), "rename"),
        MenuOption::new("scale", "Resize Table...", "resize"),
        MenuOption::separator(),
        MenuOption::new("trash", "Remove Duplicates", "duplicates"),
        MenuOption::new("unlink", "Convert to Range", "convert"),
        MenuOption::separator(),
        MenuOption::new("check", "Header Row", "header").checked(t.header_row),
        MenuOption::new("check", "Total Row", "totals").checked(t.totals_row),
        MenuOption::new("check", "Banded Rows", "banded-rows").checked(t.banded_rows),
        MenuOption::new("check", "First Column", "first-col").checked(t.first_col),
        MenuOption::new("check", "Last Column", "last-col").checked(t.last_col),
        MenuOption::new("check", "Banded Columns", "banded-cols").checked(t.banded_cols),
        MenuOption::new("check", "Filter Button", "filter").checked(t.filter_button),
        MenuOption::separator(),
        MenuOption::new("text-styles", "Table Styles...", "styles"),
    ];
    let active = s.active();
    if t.totals() == Some(active.row) {
        let chosen = t.columns[(active.col - t.range.start.col) as usize].total;
        options.push(MenuOption::separator());
        options.extend(
            TotalFn::MENU
                .iter()
                .enumerate()
                .map(|(i, f)| MenuOption::new("sigma", &format!("Total: {}", f.label()), &format!("total{i}")).checked(*f == chosen)),
        );
    }
    Some(k.menu(("table-design", "tables"), "Table Design", LARGE, options, |shared, value, _, cx| shared.state.edit(cx, |s| choose(s, value)), cx))
}

/// Carry out one Table Design command on the table the active cell is in.
fn choose(s: &mut AppState, value: &str) {
    let sheet = s.sheet;
    let Some(idx) = current(s) else { return };
    let t = s.sheet_ref().tables.tables[idx].clone();
    if let Some(f) = value.strip_prefix("total").and_then(|i| i.parse::<usize>().ok()).and_then(|i| TotalFn::MENU.get(i).copied()) {
        let j = (s.active().col - t.range.start.col) as usize;
        s.apply(|b| b.set_table_total(sheet, idx, j, f));
        return;
    }
    match value {
        "rename" => dialog::open_rename(s),
        "resize" => dialog::open_resize(s),
        "styles" => dialog::open_gallery(s),
        "convert" => s.apply(|b| b.convert_table_to_range(sheet, idx)),
        "header" => s.apply(|b| b.set_table_header_row(sheet, idx, !t.header_row)),
        "totals" => s.apply(|b| b.set_table_totals_row(sheet, idx, !t.totals_row)),
        "duplicates" => remove_duplicates(s, idx),
        flag => s.apply(|b| {
            b.set_table_look(sheet, idx, |t| match flag {
                "banded-rows" => t.banded_rows = !t.banded_rows,
                "banded-cols" => t.banded_cols = !t.banded_cols,
                "first-col" => t.first_col = !t.first_col,
                "last-col" => t.last_col = !t.last_col,
                _ => t.filter_button = !t.filter_button,
            })
        }),
    }
}

/// Remove Duplicates on the table's data, every column compared (WP2's
/// `remove_duplicates`), and the table shrunk to the rows left, one step.
fn remove_duplicates(s: &mut AppState, idx: usize) {
    let sheet = s.sheet;
    let t = s.sheet_ref().tables.tables[idx].clone();
    let data = t.data_range();
    let cols: Vec<u32> = (data.start.col..=data.end.col).collect();
    let (removed, left) = s.apply(|b| {
        let (removed, left) = b.remove_duplicates(sheet, data, &cols, false);
        if removed > 0 && left > 0 {
            // The emptied rows at the bottom leave the table. The header stays
            // put and the range only shrinks, so this cannot be refused.
            let mut range = t.range;
            range.end.row -= removed as u32;
            let _ = b.resize_table(sheet, idx, range);
        }
        (removed, left)
    });
    s.note(format!("{removed} duplicate values found and removed; {left} unique values remain."));
}

/// The cells menu. The table's commands need to know whether the menu was
/// opened in a table, which `Rows` does not tell yet; they are in the Table
/// Design menu meanwhile.
pub fn context_menu(_menu: &ContextMenu, _rows: &mut Rows, _cx: &App) {}

/// `Action::InsertTable`: Create Table, unless the selection already is in
/// a table.
pub fn run(shared: &Shared, action: Action, _window: &mut Window, cx: &mut App) {
    if action != Action::InsertTable {
        return;
    }
    shared.state.edit(cx, |s| {
        if current(s).is_some() {
            s.note("The selection is already in a table.");
        } else {
            dialog::open_create(s, None);
        }
    });
}
