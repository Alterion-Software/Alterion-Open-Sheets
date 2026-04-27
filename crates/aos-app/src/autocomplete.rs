//! Function autocomplete and argument tips while a formula is typed.
//!
//! ```text
//!   =vl|            the word at the caret is where an operand goes
//!   +--------------------+
//!   | fx VLOOKUP         |  functions, defined names and tables that
//!   | fx VAR             |  start with it, then those that contain it;
//!   +--------------------+  Up and Down move, Tab puts it in
//!
//!   =ROUND(A1, |    the call the caret is in
//!   ROUND(number, *num_digits*)   with the argument it is on in bold
//! ```
//!
//! Owned by WP10 (with `audit.rs`). The list of what each function takes and
//! does is `catalog.rs`; reading the half typed formula is `syntax.rs`.

pub mod catalog;
pub mod syntax;

use std::ops::Range as Span;

use aos_core::Range;
use aos_core::CellRef;
use gpui::{AnyElement, App, Focusable, FontWeight, Window, div, prelude::*, px};

use crate::grid::Frame;
use crate::state::{AppState, Edit};
use crate::theme::Colours;
use crate::workspace::Shared;

/// Where a suggestion comes from, which decides what Tab puts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Function,
    Name,
    Table,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub text: String,
    pub source: Source,
    /// The function's description, or what a name refers to.
    pub detail: String,
}

impl Suggestion {
    /// What accepting it writes: a function with its bracket opened.
    fn insert(&self) -> String {
        match self.source {
            Source::Function => format!("{}(", self.text),
            _ => self.text.clone(),
        }
    }
}

/// The suggestions showing, and which is highlighted.
#[derive(Debug, Default)]
pub struct Ui {
    list: Vec<Suggestion>,
    selected: usize,
    /// The word the highlighted suggestion replaces.
    span: Span<usize>,
    /// The function the caret is in, and the argument.
    tip: Option<(&'static catalog::Function, usize)>,
    /// The cell being typed in when the list was made, so a list left from
    /// an edit that ended is not shown over the next one.
    cell: Option<(usize, CellRef)>,
}

/// Everything that could complete `prefix`, best first: what starts with it
/// before what only contains it, an exact match first in each, then by name.
pub fn suggest(prefix: &str, names: &[(String, String)], tables: &[String]) -> Vec<Suggestion> {
    let upper = prefix.to_uppercase();
    if upper.is_empty() {
        return Vec::new();
    }
    let functions = catalog::all().iter().map(|f| Suggestion {
        text: f.name.to_string(),
        source: Source::Function,
        detail: f.description.to_string(),
    });
    let names = names.iter().map(|(name, refers)| Suggestion {
        text: name.clone(),
        source: Source::Name,
        detail: format!("={refers}"),
    });
    let tables = tables.iter().map(|name| Suggestion { text: name.clone(), source: Source::Table, detail: "Table".into() });
    let mut ranked: Vec<(u8, Suggestion)> = functions
        .chain(names)
        .chain(tables)
        .filter_map(|s| {
            let key = s.text.to_uppercase();
            let rank = if key == upper {
                0
            } else if key.starts_with(&upper) {
                1
            } else if key.contains(&upper) {
                2
            } else {
                return None;
            };
            Some((rank, s))
        })
        .collect();
    ranked.sort_by(|(ra, a), (rb, b)| ra.cmp(rb).then_with(|| a.text.to_uppercase().cmp(&b.text.to_uppercase())));
    ranked.dedup_by(|(_, a), (_, b)| a.text.eq_ignore_ascii_case(&b.text));
    ranked.into_iter().map(|(_, s)| s).collect()
}

/// The text being typed changed (in the cell or in the formula bar).
pub fn changed(shared: &Shared, text: &str, window: &mut Window, cx: &mut App) {
    listen(shared, cx);
    let caret = caret(shared, window, cx).min(text.len());
    refresh(shared, text, caret, cx);
}

/// Work out the list and the tip again for the text and caret.
fn refresh(shared: &Shared, text: &str, caret: usize, cx: &mut App) {
    let (names, tables) = {
        let s = shared.state.read(cx);
        let sheet = s.editing.as_ref().map(|e| e.sheet).unwrap_or(s.sheet);
        let names: Vec<(String, String)> = s
            .book
            .names()
            .iter()
            .filter(|n| n.scope.is_none_or(|scope| scope == sheet))
            .map(|n| (n.name.clone(), n.refers_to.clone()))
            .collect();
        let tables: Vec<String> =
            s.book.sheets().iter().flat_map(|sh| sh.tables.tables.iter().map(|t| t.name.clone())).collect();
        (names, tables)
    };
    let (list, span) = match syntax::completion_span(text, caret) {
        Some(span) => (suggest(&text[span.clone()], &names, &tables), span),
        None => (Vec::new(), 0..0),
    };
    let tip = syntax::call_at(text, caret).and_then(|call| catalog::get(&call.name).map(|f| (f, call.index)));
    shared.state.edit(cx, |s| {
        let ui = &mut s.features.autocomplete;
        // The highlight stays on the same suggestion while it is still listed.
        let keep = ui.list.get(ui.selected).and_then(|old| list.iter().position(|s| s.text == old.text));
        ui.selected = keep.unwrap_or(0);
        ui.list = list;
        ui.span = span;
        ui.tip = tip;
        ui.cell = s.editing.as_ref().map(|e| (e.sheet, e.cell));
    });
}

/// Keys taken before the editor and the keymap see them, for as long as
/// the application runs (a workbook opened afterwards keeps them).
struct Listening {
    _subscription: gpui::Subscription,
}

impl gpui::Global for Listening {}

/// Start taking the keys the formula aids answer, once: Tab, Up, Down and
/// Escape while the list is open, F4 while a formula is typed, Shift+F3 for
/// Insert Function and Ctrl+` for Show Formulas.
pub fn listen(shared: &Shared, cx: &mut App) {
    crate::audit::remember(shared, cx);
    if cx.has_global::<Listening>() {
        return;
    }
    let state = shared.state.downgrade();
    let cell = shared.cell_input.downgrade();
    let bar = shared.bar_input.downgrade();
    let grid_focus = shared.grid_focus.clone();
    let subscription = cx.intercept_keystrokes(move |event, window, cx| {
        let (Some(state), Some(cell_input), Some(bar_input)) = (state.upgrade(), cell.upgrade(), bar.upgrade()) else {
            return;
        };
        let shared = Shared { state, cell_input, bar_input, grid_focus: grid_focus.clone() };
        let k = &event.keystroke;
        let m = k.modifiers;
        if !typing(&shared, window, cx) && shared.state.read(cx).features.autocomplete.cell.is_some() {
            // Whatever was showing belonged to an edit that is over.
            shared.state.edit(cx, |s| {
                let ui = &mut s.features.autocomplete;
                ui.list.clear();
                ui.tip = None;
                ui.cell = None;
            });
        }
        let plain = !(m.shift || m.control || m.alt || m.platform);
        let taken = match k.key.as_str() {
            "tab" | "up" | "down" | "escape" if plain => key(&shared, k.key.as_str(), window, cx),
            "f4" if plain => typing(&shared, window, cx) && {
                cycle_reference(&shared, window, cx);
                true
            },
            "f3" if m.shift && !m.control && !m.alt => crate::audit::insert_function(&shared, window, cx),
            "`" if m.control && !m.shift && !m.alt => crate::audit::toggle_formulas(&shared, cx),
            _ => false,
        };
        if taken {
            cx.stop_propagation();
        }
    });
    cx.set_global(Listening { _subscription: subscription });
}

/// Whether a formula is being typed with the keyboard in one of the inputs.
fn typing(shared: &Shared, window: &Window, cx: &App) -> bool {
    shared.state.read(cx).editing.is_some()
        && (shared.cell_input.focus_handle(cx).is_focused(window) || shared.bar_input.focus_handle(cx).is_focused(window))
}

/// A key while typing, offered here first. True when the open list took
/// it: Up and Down move the highlight, Tab accepts, Escape closes the list
/// and leaves the edit open.
fn key(shared: &Shared, key: &str, window: &mut Window, cx: &mut App) -> bool {
    if !typing(shared, window, cx) || shared.state.read(cx).features.autocomplete.list.is_empty() {
        return false;
    }
    match key {
        "up" | "down" => {
            shared.state.edit(cx, |s| {
                let ui = &mut s.features.autocomplete;
                let n = ui.list.len();
                ui.selected = if key == "down" { (ui.selected + 1) % n } else { (ui.selected + n - 1) % n };
            });
        }
        "tab" => accept(shared, window, cx),
        _ => shared.state.edit(cx, |s| s.features.autocomplete.list.clear()),
    }
    true
}

/// Put the highlighted suggestion in place of the word being typed.
fn accept(shared: &Shared, window: &mut Window, cx: &mut App) {
    let Some((span, insert)) = ({
        let ui = &shared.state.read(cx).features.autocomplete;
        ui.list.get(ui.selected).map(|s| (ui.span.clone(), s.insert()))
    }) else {
        return;
    };
    replace(shared, span, &insert, window, cx);
}

/// Put `text` in at the caret of the formula being typed, as Use in
/// Formula does.
pub fn insert_at_caret(shared: &Shared, text: &str, window: &mut Window, cx: &mut App) {
    let at = caret(shared, window, cx);
    replace(shared, at..at, text, window, cx);
}

/// Replace `span` in both inputs, keep the caret after it and look again.
pub fn replace(shared: &Shared, span: Span<usize>, with: &str, window: &mut Window, cx: &mut App) {
    shared.cell_input.update(cx, |input, cx| input.splice(span.clone(), with, cx));
    shared.bar_input.update(cx, |input, cx| input.splice(span.clone(), with, cx));
    let text = shared.cell_input.read(cx).text().to_string();
    refresh(shared, &text, span.start + with.len(), cx);
    crate::editing::refocus(shared, window, cx);
}

/// F4 while typing a formula: the reference at the caret goes round its
/// `$` anchors.
fn cycle_reference(shared: &Shared, window: &mut Window, cx: &mut App) {
    let text = shared.cell_input.read(cx).text().to_string();
    let at = caret(shared, window, cx);
    if let Some((span, new)) = syntax::cycle_reference(&text, at) {
        replace(shared, span, &new, window, cx);
    }
}

/// Whichever of the two inputs has the keyboard, and where its caret is.
pub fn caret(shared: &Shared, window: &Window, cx: &App) -> usize {
    let bar = shared.bar_input.read(cx);
    if bar.focus_handle(cx).is_focused(window) { bar.caret() } else { shared.cell_input.read(cx).caret() }
}

/// The suggestion list and the argument tip, under the cell being edited.
pub fn elements(ui: &Ui, s: &AppState, frame: &Frame, c: &Colours) -> Vec<AnyElement> {
    let Some(editing) = s.editing.as_ref().filter(|e| e.sheet == s.sheet) else { return Vec::new() };
    if (ui.list.is_empty() && ui.tip.is_none()) || ui.cell != Some((editing.sheet, editing.cell)) {
        return Vec::new();
    }
    let area = s.sheet_ref().merge_at(editing.cell).unwrap_or(Range::cell(editing.cell));
    let Some((x, y, _, h)) = frame.rect_of(area) else { return Vec::new() };
    let c = *c;
    let mut column = div().absolute().left(px(x)).top(px(y + h + 2.0)).flex().flex_col().gap(px(2.0)).text_size(px(11.5));
    if let Some((function, index)) = ui.tip {
        column = column.child(tip(function, index, c));
    }
    if !ui.list.is_empty() {
        column = column.child(list(ui, c));
    }
    vec![column.into_any_element()]
}

/// `ROUND(number, num_digits)` with the argument the caret is on in bold.
fn tip(function: &catalog::Function, index: usize, c: Colours) -> impl IntoElement {
    let on = function.param_for(index);
    let mut line = div().flex().flex_wrap().child(div().child(format!("{}(", function.name)));
    let count = function.params.len();
    for (i, param) in function.params.iter().enumerate() {
        let comma = if i + 1 < count || function.variadic { ", " } else { "" };
        let mut piece = div().child(param.to_string());
        if on == Some(i) {
            piece = piece.font_weight(FontWeight::BOLD).text_color(c.ink);
        }
        line = line.child(piece).child(div().whitespace_nowrap().child(comma));
    }
    if function.variadic {
        line = line.child(div().child("..."));
    }
    line = line.child(div().child(")"));
    div()
        .px(px(6.0))
        .py(px(3.0))
        .bg(c.surface)
        .border_1()
        .border_color(c.line)
        .rounded(px(3.0))
        .text_color(c.ink_soft)
        .shadow_sm()
        .child(line)
}

/// The suggestions, nine at a time around the highlight, and what the
/// highlighted one does beside them.
fn list(ui: &Ui, c: Colours) -> impl IntoElement {
    const SHOWN: usize = 9;
    let first = ui.selected.saturating_sub(SHOWN - 1).min(ui.list.len().saturating_sub(SHOWN));
    let rows = ui.list.iter().enumerate().skip(first).take(SHOWN).map(|(i, s)| {
        let badge = match s.source {
            Source::Function => "fx",
            Source::Name => "N",
            Source::Table => "T",
        };
        let on = i == ui.selected;
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(6.0))
            .py(px(2.0))
            .when(on, |d| d.bg(c.accent_dim).text_color(c.accent_bright))
            .child(div().w(px(16.0)).text_size(px(9.5)).text_color(c.ink_faint).child(badge))
            .child(s.text.clone())
    });
    let detail = ui.list.get(ui.selected).map(|s| s.detail.clone()).unwrap_or_default();
    div()
        .flex()
        .items_start()
        .gap(px(4.0))
        .child(
            div()
                .min_w(px(170.0))
                .py(px(2.0))
                .bg(c.surface)
                .border_1()
                .border_color(c.line)
                .rounded(px(3.0))
                .text_color(c.ink)
                .shadow_md()
                .children(rows),
        )
        .child(
            div()
                .max_w(px(280.0))
                .px(px(6.0))
                .py(px(3.0))
                .bg(c.surface)
                .border_1()
                .border_color(c.line)
                .rounded(px(3.0))
                .text_color(c.ink_soft)
                .whitespace_normal()
                .child(detail),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(list: &[Suggestion]) -> Vec<&str> {
        list.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn suggestions_start_with_what_was_typed_then_contain_it() {
        let list = suggest("vl", &[], &[]);
        assert_eq!(texts(&list), vec!["VLOOKUP"]);
        let list = suggest("lookup", &[], &[]);
        assert_eq!(texts(&list)[0], "LOOKUP", "the exact one first");
        assert!(texts(&list).contains(&"VLOOKUP") && texts(&list).contains(&"XLOOKUP"));
        let list = suggest("su", &[], &[]);
        let at = |name: &str| texts(&list).iter().position(|t| *t == name).unwrap();
        assert!(at("SUM") < at("SUMIF") && at("SUMIF") < at("SUMIFS"), "by name");
        assert!(at("SUMXMY2") < at("IMSUB"), "starting with it before containing it");
        assert!(suggest("", &[], &[]).is_empty());
        assert!(suggest("qqq", &[], &[]).is_empty());
    }

    #[test]
    fn names_and_tables_are_offered_with_the_functions() {
        let names = vec![("Sales_Tax".to_string(), "Sheet1!$B$1".to_string())];
        let tables = vec!["SalesTable".to_string()];
        let list = suggest("sa", &names, &tables);
        // By name, as the text sorts: `T` comes before `_`.
        assert_eq!(texts(&list), vec!["SalesTable", "Sales_Tax"]);
        assert_eq!(list[1].source, Source::Name);
        assert_eq!(list[1].detail, "=Sheet1!$B$1");
        assert_eq!(list[0].insert(), "SalesTable");
        assert_eq!(suggest("sum", &[], &[])[0].insert(), "SUM(");
    }
}
