//! The PivotTable Fields pane beside the grid, and Insert > PivotTable. The
//! pivot model is `aos_core::pivot`; the dialogs are `dialogs/pivot.rs`.
//!
//! Owned by WP4. P0 stub: no pane and no controls.

use gpui::{AnyElement, App, Window};

use crate::contextmenu::Rows;
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::ContextMenu;
use crate::workspace::Shared;

/// Whether `Action::InsertPivotTable` is offered.
pub const READY: bool = false;

/// Whether the pane is open, and the field being dragged.
#[derive(Debug, Default)]
pub struct Ui {}

/// PivotTable in `Slot::InsertTables`.
pub fn ribbon(_slot: Slot, _k: &Kit, _cx: &App) -> Vec<AnyElement> {
    Vec::new()
}

/// The pane, drawn at the right of the grid when `ui` says it is open;
/// None draws nothing.
pub fn pane(_ui: &Ui, _shared: &Shared, _cx: &App) -> Option<AnyElement> {
    None
}

/// Refresh and Show Field List, on a pivot table's cells.
pub fn context_menu(_menu: &ContextMenu, _rows: &mut Rows, _cx: &App) {}

/// `Action::InsertPivotTable`.
pub fn run(_shared: &Shared, _action: Action, _window: &mut Window, _cx: &mut App) {}
