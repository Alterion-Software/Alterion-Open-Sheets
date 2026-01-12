//! The interface to conditional formatting and data validation: Home's
//! Conditional Formatting menu and Data's Data Validation menu. The rules
//! themselves, and what they draw on the grid, are `aos_core::rules`; their
//! dialogs are `dialogs/rules.rs`.

use alterion_shell::ribbon::LARGE;
use gpui::{AnyElement, App};

use crate::controls::MenuOption;
use crate::dialogs::rules as dialog;
use crate::ribbon::{Kit, Slot};
use crate::state::Edit;

/// Conditional Formatting in `Slot::HomeStyles`, Data Validation in
/// `Slot::DataTools`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    match slot {
        Slot::HomeStyles => vec![conditional_formatting(k, cx)],
        Slot::DataTools => vec![data_validation(k, cx)],
        _ => Vec::new(),
    }
}

/// Excel's menu, flattened: its Highlight Cells Rules and Top/Bottom Rules
/// submenus are rows here, and Data Bars, Color Scales and Icon Sets open
/// the New Formatting Rule dialog on that kind of rule, where the
/// galleries' presets are.
fn conditional_formatting(k: &Kit, cx: &App) -> AnyElement {
    let mut options: Vec<MenuOption> = dialog::QUICK
        .iter()
        .enumerate()
        .flat_map(|(i, quick)| {
            // A line between Highlight Cells, Top/Bottom and the graphics.
            let gap = matches!(i, 7 | 13).then(MenuOption::separator);
            gap.into_iter().chain([MenuOption::new(quick.glyph, quick.menu, &format!("quick{i}"))])
        })
        .collect();
    options.extend([
        MenuOption::separator(),
        MenuOption::new("add", "New Rule...", "new"),
        MenuOption::new("clear", "Clear Rules from Selected Cells", "clear-selection"),
        MenuOption::new("clear", "Clear Rules from Entire Sheet", "clear-sheet"),
        MenuOption::new("settings", "Manage Rules...", "manage"),
    ]);
    k.menu(
        ("rules-conditional", "highlight"),
        "Conditional Formatting",
        LARGE,
        options,
        |shared, value, _, cx| {
            shared.state.edit(cx, |s| match value {
                "new" => dialog::open(s, dialog::NEW),
                "manage" => dialog::open(s, dialog::MANAGE),
                "clear-selection" => {
                    let (sheet, ranges) = (s.sheet, s.ranges());
                    s.apply(|b| b.clear_conditional_formats(sheet, Some(&ranges)));
                }
                "clear-sheet" => {
                    let sheet = s.sheet;
                    s.apply(|b| b.clear_conditional_formats(sheet, None));
                }
                other => {
                    if let Some(i) = other.strip_prefix("quick").and_then(|i| i.parse::<usize>().ok()) {
                        dialog::open(s, dialog::QUICK_BASE + i);
                    }
                }
            })
        },
        cx,
    )
}

fn data_validation(k: &Kit, cx: &App) -> AnyElement {
    k.menu(
        ("rules-validation", "check"),
        "Data Validation",
        LARGE,
        vec![
            MenuOption::new("check", "Data Validation...", "dialog"),
            MenuOption::new("warning", "Circle Invalid Data", "circle"),
            MenuOption::new("clear", "Clear Validation Circles", "uncircle"),
        ],
        |shared, value, _, cx| {
            shared.state.edit(cx, |s| {
                let sheet = s.sheet;
                match value {
                    "dialog" => dialog::open(s, dialog::VALIDATION),
                    // Not an edit: Excel neither saves the circles nor undoes them.
                    on => s.book.set_validation_circles(sheet, on == "circle"),
                }
            })
        },
        cx,
    )
}
