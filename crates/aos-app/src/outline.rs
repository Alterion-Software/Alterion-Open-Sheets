//! Data > Outline: Group, Ungroup, Subtotal, Show Detail, Hide Detail and
//! the level buttons, with What-If Analysis beside them. The model is `aos_core::outline`; Subtotal's dialog is
//! `dialogs/subtotal.rs`.

use aos_core::protect::Act;
use gpui::{AnyElement, App, Window};

use alterion_shell::ribbon::{LARGE, SMALL, col};

use crate::controls::MenuOption;
use crate::ribbon::Kit;
use crate::state::{AppState, Dialog, Edit};
use crate::workspace::Shared;

fn span(s: &AppState, rows: bool) -> (u32, u32) {
    let r = s.selection.current();
    if rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) }
}

pub fn group(s: &mut AppState, rows: bool) {
    if !s.allowed(Act::Never) {
        return;
    }
    let sheet = s.sheet;
    let (a, b) = span(s, rows);
    if s.book.outline_level(sheet, rows, a) >= aos_core::outline::MAX_LEVEL {
        s.note("Outlines go seven levels deep at most.");
        return;
    }
    s.apply(|book| book.group(sheet, rows, a, b));
}

pub fn ungroup(s: &mut AppState, rows: bool) {
    if !s.allowed(Act::Never) {
        return;
    }
    let sheet = s.sheet;
    let (a, b) = span(s, rows);
    s.apply(|book| book.ungroup(sheet, rows, a, b));
}

/// Show Detail (`show`) or Hide Detail of the group the active cell is in,
/// by rows, else by columns.
pub fn detail(s: &mut AppState, show: bool) {
    let sheet = s.sheet;
    let at = s.active();
    let done = s.apply(|b| b.show_detail(sheet, true, at.row, show) || b.show_detail(sheet, false, at.col, show));
    if !done {
        s.note("The active cell is not in a group.");
    }
}

/// The Forecast and Outline groups of the Data tab.
pub fn ribbon(k: &Kit, cx: &App) -> Vec<AnyElement> {
    let depth = {
        let s = k.host.state.read(cx);
        s.book.outline_depth(s.sheet, true)
    };
    let lines = |what: &str| {
        vec![
            MenuOption::new("rows-insert", &format!("{what} Rows"), "rows"),
            MenuOption::new("cols-insert", &format!("{what} Columns"), "cols"),
        ]
    };
    let mut levels: Vec<MenuOption> =
        (1..=depth.max(1) + 1).map(|l| MenuOption::new("level", &format!("Show Level {l}"), &l.to_string())).collect();
    levels.push(MenuOption::separator());
    levels.push(MenuOption::new("trash", "Clear Outline", "clear"));
    let what_if = k.menu(
        ("data-what-if", "compare"),
        "What-If Analysis",
        LARGE,
        vec![MenuOption::new("compare", "Goal Seek...", "seek")],
        |shared, _, _, cx| shared.state.edit(cx, |s| s.dialog = Some(Dialog::Panel { key: crate::dialogs::goalseek::KEY, arg: 0 })),
        cx,
    );
    let outline = k.group("Outline", vec![
        k.menu(("data-group", "outline"), "Group", LARGE, lines("Group"), |shared, value, _, cx| {
            shared.state.edit(cx, |s| group(s, value == "rows"));
        }, cx),
        k.menu(("data-ungroup", "outdent"), "Ungroup", LARGE, lines("Ungroup"), |shared, value, _, cx| {
            shared.state.edit(cx, |s| ungroup(s, value == "rows"));
        }, cx),
        k.big("data-subtotal", "summary", "Subtotal", true, |shared: &Shared, _: &mut Window, cx: &mut App| {
            shared.state.edit(cx, |s| s.dialog = Some(Dialog::Panel { key: crate::dialogs::subtotal::KEY, arg: 0 }));
        }, cx),
        col(vec![
            k.small("data-show-detail", "plus", "Show Detail", true, |shared: &Shared, _: &mut Window, cx: &mut App| {
                shared.state.edit(cx, |s| detail(s, true))
            }, cx),
            k.small("data-hide-detail", "minus", "Hide Detail", true, |shared: &Shared, _: &mut Window, cx: &mut App| {
                shared.state.edit(cx, |s| detail(s, false))
            }, cx),
            k.menu(("data-levels", "level"), "Levels", SMALL, levels, |shared, value, _, cx| {
                shared.state.edit(cx, |s| {
                    let sheet = s.sheet;
                    if value == "clear" {
                        s.apply(|b| b.clear_outline(sheet));
                    } else if let Ok(level) = value.parse::<u8>() {
                        s.apply(|b| b.show_levels(sheet, true, level));
                    }
                });
            }, cx),
        ]),
    ]);
    vec![k.group("Forecast", vec![what_if]), outline]
}
