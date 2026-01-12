//! The Page Layout tab, headers and footers, print titles, page breaks and
//! Page Break Preview. The print model is `aos_core::print` (`SheetPrint`);
//! Page Setup is `dialogs/pagesetup.rs`.
//!
//! Owned by WP8 (with `aos-core/src/print.rs`). P0 stub: the tab stays
//! hidden and nothing is drawn.

use gpui::{AnyElement, App, Window};

use crate::grid::Frame;
use crate::ribbon::{Kit, Slot};
use crate::state::AppState;

/// Whether the Page Layout tab is shown.
pub const READY: bool = false;

/// Page Break Preview, on or off.
#[derive(Debug, Default)]
pub struct Ui {}

/// `Slot::PageSetup`, `Slot::PageScale`, `Slot::PageSheetOptions`, Header &
/// Footer in `Slot::InsertText`, Page Break Preview in `Slot::ViewWorkbook`.
pub fn ribbon(_slot: Slot, _k: &Kit, _cx: &App) -> Vec<AnyElement> {
    Vec::new()
}

/// Page breaks, dashed for automatic ones and solid for manual, under
/// everything else drawn over the cells.
pub fn paint_overlay(_ui: &Ui, _s: &AppState, _frame: &Frame, _window: &mut Window, _cx: &mut App) {}
