//! Formula auditing: Trace Precedents and Dependents arrows, Error Checking
//! with its green triangles, Evaluate Formula, the Watch Window and the
//! Name Manager. Their dialogs are `dialogs/names.rs`.
//!
//! ```text
//!    A1 o-----------> C1      blue: a precedent and the formula reading it
//!   [A1:A3] boxed in blue     a range is outlined, its arrow starts inside
//!    #DIV/0! o------> D1      red: the value it passes on is an error
//!   [sheet] - - - - > E1      dashed black: from or to another sheet
//! ```
//!
//! Owned by WP10 (with `autocomplete.rs`). What the arrows join is
//! `graph.rs`, the error rules `check.rs`, the stepping `evaluate.rs`.

pub mod check;
pub mod evaluate;
pub mod graph;

use std::collections::HashSet;
use std::ops::Range as Span;

use aos_core::{Book, CellRef, Range, Value};
use alterion_shell::ribbon::{LARGE, SMALL};
use gpui::{AnyElement, App, Bounds, Focusable, Global, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px, size};

use crate::autocomplete::{catalog, syntax};
use crate::contextmenu::Rows;
use crate::controls::MenuOption;
use crate::dialogs::names as dialog;
use crate::grid::{Frame, rgb};
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Edit};
use crate::workspace::Shared;

/// Whether `Action::NameManager` is offered.
pub const READY: bool = true;

/// One end of a trace arrow: a range on the sheet the arrow is drawn on, or
/// another sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Cells(Range),
    OtherSheet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Arrow {
    sheet: usize,
    from: End,
    to: End,
    /// What flows along it is an error value.
    error: bool,
    /// Drawn by Trace Dependents rather than Trace Precedents.
    dependents: bool,
}

/// The trace arrows showing, the watches, the errors set aside, and where
/// Function Arguments writes back into a formula being typed.
#[derive(Debug, Default)]
pub struct Ui {
    arrows: Vec<Arrow>,
    /// The cells whose precedents (false) or dependents (true) are drawn.
    traced: HashSet<(usize, CellRef, bool)>,
    /// The workbook's edit count when the arrows were drawn: any edit since
    /// takes them away, as Excel's go.
    generation: u64,
    /// The Watch Window's cells.
    pub watches: Vec<(usize, CellRef)>,
    /// Cells whose error Ignore Error set aside.
    pub ignored: HashSet<(usize, CellRef)>,
    /// The part of the formula being typed that Function Arguments replaces
    /// (an empty span inserts at it); `None` writes a new formula.
    pub call: Option<Span<usize>>,
}

impl Ui {
    fn current(&self, book: &Book) -> bool {
        self.generation == book.generation()
    }
}

// ------------------------------------------------------------- tracing

/// Trace Precedents: the first time, arrows from what the active cell's
/// formula reads; each time after, one level further back. False when there
/// was nothing more to draw.
fn trace(ui: &mut Ui, book: &Book, sheet: usize, cell: CellRef, dependents: bool) -> bool {
    if !ui.current(book) {
        ui.arrows.clear();
        ui.traced.clear();
        ui.generation = book.generation();
    }
    let frontier: Vec<(usize, CellRef)> = if !ui.traced.contains(&(sheet, cell, dependents)) {
        vec![(sheet, cell)]
    } else {
        // The far ends of the arrows drawn so far, not traced themselves.
        let mut next = Vec::new();
        for a in ui.arrows.iter().filter(|a| a.dependents == dependents) {
            let far = if dependents { a.to } else { a.from };
            let End::Cells(range) = far else { continue };
            let Some(s) = book.sheets().get(a.sheet) else { continue };
            for (c, held) in s.cells_in(range) {
                let wanted = if dependents { true } else { held.formula.is_some() };
                if wanted && !ui.traced.contains(&(a.sheet, c, dependents)) && !next.contains(&(a.sheet, c)) {
                    next.push((a.sheet, c));
                }
            }
        }
        next
    };
    let before = ui.arrows.len();
    for (s, c) in frontier {
        ui.traced.insert((s, c, dependents));
        let here = End::Cells(Range::cell(c));
        if dependents {
            let error = matches!(book.value(s, c), Value::Error(_));
            for (ds, dc) in graph::dependents(book, s, c) {
                let to = if ds == s { End::Cells(Range::cell(dc)) } else { End::OtherSheet };
                push(ui, Arrow { sheet: s, from: here, to, error, dependents });
            }
        } else {
            for p in graph::precedents(book, s, c) {
                let error = book
                    .sheets()
                    .get(p.sheet)
                    .is_some_and(|sh| sh.cells_in(p.range).any(|(_, held)| matches!(held.value, Value::Error(_))));
                let from = if p.sheet == s { End::Cells(p.range) } else { End::OtherSheet };
                push(ui, Arrow { sheet: s, from, to: here, error, dependents });
            }
        }
    }
    ui.arrows.len() > before
}

fn push(ui: &mut Ui, arrow: Arrow) {
    if !ui.arrows.contains(&arrow) {
        ui.arrows.push(arrow);
    }
}

/// Remove Arrows, or only one kind of them.
fn remove(ui: &mut Ui, which: Option<bool>) {
    ui.arrows.retain(|a| which.is_some_and(|d| a.dependents != d));
    ui.traced.retain(|t| which.is_some_and(|d| t.2 != d));
}

fn run_trace(shared: &Shared, dependents: bool, cx: &mut App) {
    remember(shared, cx);
    shared.state.edit(cx, |s| {
        let (sheet, cell) = (s.sheet, s.active());
        let drew = trace(&mut s.features.audit, &s.book, sheet, cell, dependents);
        if !drew {
            s.status = if dependents {
                "No formulas read the active cell, or every one is traced already.".into()
            } else {
                "The active cell has no formula to trace, or every precedent is traced already.".into()
            };
        }
    });
}

// ------------------------------------------------------------- commands

/// Insert Function (Shift+F3): Function Arguments for the call the caret is
/// in while a formula is typed, otherwise the function list. False when a
/// dialog is already up.
pub fn insert_function(shared: &Shared, window: &mut Window, cx: &mut App) -> bool {
    if shared.state.read(cx).dialog.is_some() {
        return false;
    }
    let editing = shared.state.read(cx).editing.is_some();
    if !editing {
        shared.state.edit(cx, |s| {
            s.features.audit.call = None;
            dialog::open(s, dialog::INSERT_FUNCTION, 0);
        });
        return true;
    }
    let text = shared.cell_input.read(cx).text().to_string();
    let caret = crate::autocomplete::caret(shared, window, cx).min(text.len());
    let call = syntax::call_at(&text, caret).and_then(|call| {
        let name = catalog::get(&call.name)?.name;
        let index = aos_core::formula::FUNCTIONS.iter().position(|f| *f == name)?;
        let open = call.name_span.end;
        let end = match syntax::call_args(&text, open).1 {
            Some(close) => close + 1,
            None => text.len(),
        };
        Some((index, call.name_span.start..end))
    });
    shared.state.edit(cx, |s| match call {
        Some((index, span)) => {
            s.features.audit.call = Some(span);
            dialog::open(s, dialog::ARGUMENTS, index);
        }
        None => {
            // A new call goes in at the caret, after an `=` if there is none.
            s.features.audit.call = Some(caret..caret);
            dialog::open(s, dialog::INSERT_FUNCTION, 0);
        }
    });
    true
}

/// Show Formulas (Ctrl+`). False while typing or with a dialog up.
pub fn toggle_formulas(shared: &Shared, cx: &mut App) -> bool {
    let s = shared.state.read(cx);
    if s.dialog.is_some() || s.editing.is_some() {
        return false;
    }
    shared.state.edit(cx, |s| s.show_formulas = !s.show_formulas);
    true
}

/// Use in Formula: the name at the caret of the formula being typed, or a
/// new formula of it in the active cell.
fn use_in_formula(shared: &Shared, name: &str, window: &mut Window, cx: &mut App) {
    if shared.state.read(cx).editing.is_some() {
        crate::autocomplete::insert_at_caret(shared, name, window, cx);
    } else {
        crate::editing::begin(shared, Some(format!("={name}")), true, window, cx);
    }
}

/// Name Manager in `Slot::FormulasNames`, the trace and evaluate buttons in
/// `Slot::FormulasAuditing`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    match slot {
        Slot::FormulasNames => names_ribbon(k, cx),
        Slot::FormulasAuditing => auditing_ribbon(k, cx),
        _ => Vec::new(),
    }
}

fn open(which: usize) -> impl Fn(&Shared, &mut Window, &mut App) + 'static {
    move |shared: &Shared, _: &mut Window, cx: &mut App| {
        remember(shared, cx);
        shared.state.edit(cx, |s| dialog::open(s, which, 0))
    }
}

fn names_ribbon(k: &Kit, cx: &App) -> Vec<AnyElement> {
    let names: Vec<String> = {
        let s = k.host.state.read(cx);
        s.book.names().iter().filter(|n| n.scope.is_none_or(|i| i == s.sheet)).map(|n| n.name.clone()).collect()
    };
    let mut options: Vec<MenuOption> = names.iter().map(|n| MenuOption::new("tag", n, n)).collect();
    if !options.is_empty() {
        options.push(MenuOption::separator());
    }
    options.push(MenuOption::new("tag", "Paste Names...", "\u{1}paste"));
    vec![
        k.big("audit-name-manager", "tag", "Name Manager", true, open(dialog::MANAGER), cx),
        alterion_shell::ribbon::col(vec![
            k.menu(("audit-use-in-formula", "function"), "Use in Formula", SMALL, options, |shared, value, window, cx| {
                if value == "\u{1}paste" {
                    shared.state.edit(cx, |s| dialog::open(s, dialog::MANAGER, 0));
                } else {
                    use_in_formula(shared, value, window, cx);
                }
            }, cx),
            k.small("audit-from-selection", "select-all", "Create from Selection", true, open(dialog::FROM_SELECTION), cx),
        ]),
    ]
}

fn auditing_ribbon(k: &Kit, cx: &App) -> Vec<AnyElement> {
    let checking = vec![
        MenuOption::new("warning", "Error Checking...", "check"),
        MenuOption::new("links-between", "Trace Error", "trace"),
    ];
    let removing = vec![
        MenuOption::new("clear", "Remove Arrows", "all"),
        MenuOption::new("clear", "Remove Precedent Arrows", "precedents"),
        MenuOption::new("clear", "Remove Dependent Arrows", "dependents"),
    ];
    vec![
        alterion_shell::ribbon::col(vec![
            k.small("audit-precedents", "links-between", "Trace Precedents", true,
                |shared, _, cx| run_trace(shared, false, cx), cx),
            k.small("audit-dependents", "network", "Trace Dependents", true,
                |shared, _, cx| run_trace(shared, true, cx), cx),
            k.menu(("audit-remove", "clear"), "Remove Arrows", SMALL, removing, |shared, value, _, cx| {
                let which = match value {
                    "precedents" => Some(false),
                    "dependents" => Some(true),
                    _ => None,
                };
                shared.state.edit(cx, |s| remove(&mut s.features.audit, which));
            }, cx),
        ]),
        alterion_shell::ribbon::col(vec![
            k.menu(("audit-errors", "warning"), "Error Checking", SMALL, checking, |shared, value, _, cx| {
                if value == "trace" {
                    trace_error(shared, cx);
                } else {
                    shared.state.edit(cx, |s| dialog::open(s, dialog::ERRORS, 0));
                }
            }, cx),
            k.small("audit-evaluate", "inspect", "Evaluate Formula", true, open(dialog::EVALUATE), cx),
        ]),
        k.menu(("audit-watch", "eye"), "Watch Window", LARGE, vec![
            MenuOption::new("eye", "Watch Window", "show"),
            MenuOption::new("plus", "Add Watch for Selection", "add"),
        ], |shared, value, _, cx| {
            shared.state.edit(cx, |s| {
                if value == "add" {
                    add_watches(s);
                }
                dialog::open(s, dialog::WATCH, 0);
            })
        }, cx),
    ]
}

/// Add Watch: the selected cells, up to a hundred, that are not watched.
pub fn add_watches(s: &mut AppState) {
    let sheet = s.sheet;
    let ranges = s.ranges();
    let ui = &mut s.features.audit;
    for range in ranges {
        for row in range.start.row..=range.end.row {
            for col in range.start.col..=range.end.col {
                if ui.watches.len() >= 100 {
                    return;
                }
                let at = (sheet, CellRef::new(row, col));
                if !ui.watches.contains(&at) {
                    ui.watches.push(at);
                }
            }
        }
    }
}

/// Trace Error: the precedents of an error, followed back while what they
/// pass on is an error, in red.
fn trace_error(shared: &Shared, cx: &mut App) {
    remember(shared, cx);
    shared.state.edit(cx, |s| {
        let (sheet, cell) = (s.sheet, s.active());
        if !matches!(s.book.value(sheet, cell), Value::Error(_)) {
            s.status = "The active cell does not contain an error.".into();
            return;
        }
        let ui = &mut s.features.audit;
        trace(ui, &s.book, sheet, cell, false);
        // Further back, as long as the trail carries an error.
        for _ in 0..16 {
            let erroring = ui.arrows.iter().any(|a| !a.dependents && a.error);
            if !erroring || !trace(ui, &s.book, sheet, cell, false) {
                break;
            }
        }
    });
}

// ------------------------------------------------------------- painting

/// The trace arrows and the error triangles, over the cells.
pub fn paint_overlay(ui: &Ui, s: &AppState, frame: &Frame, window: &mut Window, _cx: &mut App) {
    let (lx, ly) = frame.local(point(px(0.0), px(0.0)));
    let at = |x: f32, y: f32| point(px(x - lx), px(y - ly));
    let scale = s.scale();
    triangles(ui, s, frame, &at, scale, window);
    if !ui.current(&s.book) {
        return;
    }
    let blue = rgb(0x1F4FD8);
    let red = rgb(0xD0302A);
    let black = rgb(0x202020);
    for a in ui.arrows.iter().filter(|a| a.sheet == s.sheet) {
        let colour = if a.error { red } else { blue };
        let centre = |range: Range| {
            frame.rect_of(Range::cell(range.start)).map(|(x, y, w, h)| (x + w / 2.0, y + h / 2.0))
        };
        // The end on this sheet decides where the other sheet's icon goes.
        let (from, to, dashed) = match (a.from, a.to) {
            (End::Cells(f), End::Cells(t)) => (centre(f), centre(t), false),
            (End::OtherSheet, End::Cells(t)) => {
                let t = centre(t);
                (t.map(|(x, y)| (x - 60.0 * scale, y - 30.0 * scale)), t, true)
            }
            (End::Cells(f), End::OtherSheet) => {
                let f = centre(f);
                (f, f.map(|(x, y)| (x + 60.0 * scale, y - 30.0 * scale)), true)
            }
            (End::OtherSheet, End::OtherSheet) => continue,
        };
        let (Some(from), Some(to)) = (from, to) else { continue };
        if let End::Cells(range) = a.from
            && range.area() > 1
            && let Some((x, y, w, h)) = frame.rect_of(range)
        {
            outline(&at, (x, y, w, h), 1.5 * scale, colour, window);
        }
        let ink = if dashed { black } else { colour };
        arrow(&at, from, to, dashed, scale, ink, window);
        if dashed {
            let icon = if matches!(a.from, End::OtherSheet) { from } else { to };
            sheet_icon(&at, icon, scale, window);
        }
    }
}

type At<'a> = dyn Fn(f32, f32) -> Point<Pixels> + 'a;

fn outline(at: &At, (x, y, w, h): (f32, f32, f32, f32), width: f32, colour: Hsla, window: &mut Window) {
    for (bx, by, bw, bh) in [(x, y, w, width), (x, y + h - width, w, width), (x, y, width, h), (x + w - width, y, width, h)] {
        window.paint_quad(fill(Bounds::new(at(bx, by), size(px(bw), px(bh))), colour));
    }
}

/// A line with a dot where it starts and a head where it ends.
fn arrow(at: &At, (x0, y0): (f32, f32), (x1, y1): (f32, f32), dashed: bool, scale: f32, colour: Hsla, window: &mut Window) {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let head = 9.0 * scale;
    let mut line = PathBuilder::stroke(px(1.4 * scale));
    if dashed {
        line = line.dash_array(&[px(5.0 * scale), px(3.0 * scale)]);
    }
    line.move_to(at(x0, y0));
    line.line_to(at(x1 - ux * head, y1 - uy * head));
    if let Ok(path) = line.build() {
        window.paint_path(path, colour);
    }
    let mut tip = PathBuilder::fill();
    tip.move_to(at(x1, y1));
    tip.line_to(at(x1 - ux * head - uy * head * 0.45, y1 - uy * head + ux * head * 0.45));
    tip.line_to(at(x1 - ux * head + uy * head * 0.45, y1 - uy * head - ux * head * 0.45));
    tip.close();
    if let Ok(path) = tip.build() {
        window.paint_path(path, colour);
    }
    let d = 5.0 * scale;
    window.paint_quad(gpui::quad(
        Bounds::new(at(x0 - d / 2.0, y0 - d / 2.0), size(px(d), px(d))),
        px(d / 2.0),
        colour,
        0.0,
        gpui::transparent_black(),
        gpui::BorderStyle::Solid,
    ));
}

/// The little worksheet an arrow to or from another sheet ends on.
fn sheet_icon(at: &At, (x, y): (f32, f32), scale: f32, window: &mut Window) {
    let (w, h) = (16.0 * scale, 12.0 * scale);
    let (x, y) = (x - w / 2.0, y - h / 2.0);
    window.paint_quad(fill(Bounds::new(at(x, y), size(px(w), px(h))), rgb(0xFFFFFF)));
    outline(at, (x, y, w, h), 1.0, rgb(0x202020), window);
    for i in 1..3 {
        let gy = y + h * i as f32 / 3.0;
        window.paint_quad(fill(Bounds::new(at(x, gy), size(px(w), px(1.0))), rgb(0x808080)));
    }
    window.paint_quad(fill(Bounds::new(at(x + w / 2.0, y), size(px(1.0), px(h))), rgb(0x808080)));
}

/// The green triangle in the top left corner of each visible cell Error
/// Checking flags, and the smart tag's diamond beside the active one.
fn triangles(ui: &Ui, s: &AppState, frame: &Frame, at: &At, scale: f32, window: &mut Window) {
    let (Some(r0), Some(r1), Some(c0), Some(c1)) =
        (frame.row_at(f32::MIN), frame.row_at(f32::MAX), frame.col_at(f32::MIN), frame.col_at(f32::MAX))
    else {
        return;
    };
    let visible = Range::new(CellRef::new(r0, c0), CellRef::new(r1, c1));
    let green = rgb(0x1E8E3E);
    let sheet = s.sheet_ref();
    let active = s.active();
    for (c, _) in sheet.cells_in(visible) {
        if ui.ignored.contains(&(s.sheet, c)) || check::check(&s.book, s.sheet, c).is_none() {
            continue;
        }
        let Some((x, y, _, _)) = frame.rect_of(Range::cell(c)) else { continue };
        let side = 6.0 * scale;
        let mut path = PathBuilder::fill();
        path.move_to(at(x + 1.0, y + 1.0));
        path.line_to(at(x + 1.0 + side, y + 1.0));
        path.line_to(at(x + 1.0, y + 1.0 + side));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, green);
        }
        if c == active && s.editing.is_none() {
            // The smart tag: right-click the cell for its menu.
            let d = 12.0 * scale;
            let (tx, ty) = (x - d - 3.0 * scale, y + 2.0 * scale);
            let mut diamond = PathBuilder::fill();
            diamond.move_to(at(tx + d / 2.0, ty));
            diamond.line_to(at(tx + d, ty + d / 2.0));
            diamond.line_to(at(tx + d / 2.0, ty + d));
            diamond.line_to(at(tx, ty + d / 2.0));
            diamond.close();
            if let Ok(path) = diamond.build() {
                window.paint_path(path, rgb(0xE8A317));
            }
            window.paint_quad(fill(Bounds::new(at(tx + d / 2.0 - 0.75, ty + d * 0.25), size(px(1.5), px(d * 0.35))), rgb(0x202020)));
            window.paint_quad(fill(Bounds::new(at(tx + d / 2.0 - 0.75, ty + d * 0.68), size(px(1.5), px(1.5))), rgb(0x202020)));
        }
    }
}

// ----------------------------------------------------------- the menu

/// The smart tag's menu, on the cells menu of a flagged cell.
pub fn context_menu(menu: &ContextMenu, rows: &mut Rows, cx: &App) {
    if !matches!(menu, ContextMenu::Cells { .. }) {
        return;
    }
    let Some(shared) = host(cx) else { return };
    let (sheet, cell, issue) = {
        let s = shared.state.read(cx);
        let (sheet, cell) = (s.sheet, s.active());
        if s.features.audit.ignored.contains(&(sheet, cell)) {
            return;
        }
        match check::check(&s.book, sheet, cell) {
            Some(issue) => (sheet, cell, issue),
            None => return,
        }
    };
    rows.header(issue.title());
    if let Some((label, fix)) = issue.fix() {
        rows.item("check", label, None, true, move |shared, _, cx| {
            shared.state.edit(cx, |s| {
                let outcome = s.apply(|b| b.set_input(sheet, cell, &fix));
                if let Err(why) = outcome {
                    s.status = why;
                }
            })
        }, cx);
    }
    if matches!(issue, check::Issue::ErrorValue(_)) {
        rows.item("links-between", "Trace Error", None, true, |shared, _, cx| trace_error(shared, cx), cx);
    }
    rows.item("inspect", "Show Calculation Steps...", None, true, open(dialog::EVALUATE), cx);
    rows.item("hide", "Ignore Error", None, true, move |shared, _, cx| {
        shared.state.edit(cx, |s| {
            s.features.audit.ignored.insert((sheet, cell));
        })
    }, cx);
    rows.item("function", "Edit in Formula Bar", None, true, |shared, window, cx| {
        crate::editing::begin(shared, None, false, window, cx);
        let bar = shared.bar_input.read(cx).focus_handle(cx);
        window.focus(&bar, cx);
    }, cx);
    rows.separator();
}

/// The application's state for the hook that is handed none (the cells
/// menu). Set from every hook that is handed it.
struct Host(Shared);

impl Global for Host {}

/// Keep the handles for `context_menu`.
pub fn remember(shared: &Shared, cx: &mut App) {
    cx.set_global(Host(shared.clone()));
}

fn host(cx: &App) -> Option<Shared> {
    cx.try_global::<Host>().map(|h| h.0.clone())
}

/// `Action::NameManager`.
pub fn run(shared: &Shared, action: Action, _window: &mut Window, cx: &mut App) {
    crate::autocomplete::listen(shared, cx);
    remember(shared, cx);
    if action == Action::NameManager {
        shared.state.edit(cx, |s| dialog::open(s, dialog::MANAGER, 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(a1: &str) -> CellRef {
        CellRef::parse(a1).unwrap()
    }

    #[test]
    fn each_trace_goes_one_level_further() {
        let mut book = Book::new();
        book.set_input(0, at("A1"), "1").unwrap();
        book.set_input(0, at("B1"), "=A1*2").unwrap();
        book.set_input(0, at("C1"), "=B1+1").unwrap();
        let mut ui = Ui::default();
        assert!(trace(&mut ui, &book, 0, at("C1"), false));
        assert_eq!(ui.arrows.len(), 1);
        assert_eq!(ui.arrows[0].from, End::Cells(Range::cell(at("B1"))));
        assert!(trace(&mut ui, &book, 0, at("C1"), false), "then B1's");
        assert_eq!(ui.arrows.len(), 2);
        assert!(!trace(&mut ui, &book, 0, at("C1"), false), "A1 is a constant: nothing further");

        let mut ui = Ui::default();
        assert!(trace(&mut ui, &book, 0, at("A1"), true));
        assert!(trace(&mut ui, &book, 0, at("A1"), true));
        assert_eq!(ui.arrows.len(), 2);
        remove(&mut ui, Some(false));
        assert_eq!(ui.arrows.len(), 2, "only precedent arrows go");
        remove(&mut ui, None);
        assert!(ui.arrows.is_empty() && ui.traced.is_empty());
    }

    #[test]
    fn arrows_from_errors_and_other_sheets_are_marked() {
        let mut book = Book::new();
        book.add_sheet(1);
        book.set_input(0, at("A1"), "=1/0").unwrap();
        book.set_input(1, at("A1"), "5").unwrap();
        book.set_input(0, at("B1"), "=A1+Sheet2!A1").unwrap();
        let mut ui = Ui::default();
        trace(&mut ui, &book, 0, at("B1"), false);
        assert_eq!(ui.arrows.len(), 2);
        assert!(ui.arrows[0].error);
        assert_eq!(ui.arrows[1].from, End::OtherSheet);
        assert!(!ui.arrows[1].error);
    }

    #[test]
    fn an_edit_takes_the_arrows_away() {
        let mut book = Book::new();
        book.set_input(0, at("B1"), "=A1").unwrap();
        let mut ui = Ui::default();
        trace(&mut ui, &book, 0, at("B1"), false);
        assert!(ui.current(&book));
        book.set_input(0, at("A1"), "3").unwrap();
        assert!(!ui.current(&book));
    }
}
