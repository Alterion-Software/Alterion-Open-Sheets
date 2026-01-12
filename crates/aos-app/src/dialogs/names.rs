//! The Formulas tab's dialogs: Name Manager, New and Edit Name, Create from
//! Selection (here), Insert Function and Function Arguments
//! (`names/function.rs`), Evaluate Formula (`names/evaluate.rs`), the Watch
//! Window and Error Checking (`names/watch.rs`).
//!
//! They share this file's key; `arg`'s low four bits say which dialog and
//! the rest which name or function.

mod evaluate;
mod function;
mod watch;

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem, tick};
use aos_core::{Book, DefinedName, Range, Value};
use gpui::{App, Context, Entity, FontWeight, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::audit::evaluate::{BookEval, Evaluate};
use crate::controls::{Button, Choice, Select, TextInput};
use crate::state::{AppState, Dialog, Edit};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "names";

pub const MANAGER: usize = 0;
const NEW_NAME: usize = 1;
const EDIT_NAME: usize = 2;
pub const FROM_SELECTION: usize = 3;
pub const INSERT_FUNCTION: usize = 4;
pub const ARGUMENTS: usize = 5;
pub const EVALUATE: usize = 6;
pub const WATCH: usize = 7;
pub const ERRORS: usize = 8;

/// Open one of this file's dialogs; `param` is the name's or the function's
/// index where the dialog needs one.
pub fn open(s: &mut AppState, which: usize, param: usize) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg: which | param << 4 });
}

/// The dialog `arg` names, as it opens.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (which, param) = (arg & 15, arg >> 4);
    match which {
        NEW_NAME => Box::new(NameForm::new(None, host, window, cx)),
        EDIT_NAME => Box::new(NameForm::new(Some(param), host, window, cx)),
        FROM_SELECTION => Box::new(FromSelection::new(host, cx)),
        INSERT_FUNCTION => function::insert(host, window, cx),
        ARGUMENTS => function::arguments(param, host, window, cx),
        EVALUATE => evaluate::build(host, cx),
        WATCH => watch::watch(host),
        ERRORS => watch::errors(host),
        _ => Box::new(Manager::new(host, window, cx)),
    }
}

// ------------------------------------------------------------- helpers

/// A sheet name as a reference writes it, quoted when it has to be.
fn quote_sheet(name: &str) -> String {
    if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

/// `Sheet1!$B$2:$B$9`.
fn absolute_ref(sheet: &str, range: Range) -> String {
    format!("{}!{}", quote_sheet(sheet), crate::state::absolute(range))
}

/// A value as a dialog shows it: what the cell would show.
fn shown(value: &Value, book: &Book) -> String {
    match value {
        Value::Text(t) => format!("\"{t}\""),
        other => aos_core::numfmt::format_value(other, "General", book.date1904()).text,
    }
}

/// What a name or an argument comes to where the active cell is, for the
/// previews.
fn preview(s: &AppState, src: &str) -> String {
    let src = src.trim().trim_start_matches('=');
    if src.is_empty() {
        return String::new();
    }
    BookEval { book: &s.book, sheet: s.sheet, cell: s.active() }.eval(src).unwrap_or_default()
}

/// Whether two names are the same name: the same text, any case, and the
/// same scope.
fn same(a: &DefinedName, b: &DefinedName) -> bool {
    a.name.eq_ignore_ascii_case(&b.name) && a.scope == b.scope
}

/// Make the workbook's names `after`, as one undo step.
///
/// Adding a workbook name and changing what one refers to go through
/// `Book::define_name`. Removing or renaming a name and names scoped to a
/// sheet need an edit of the whole list that the core does not offer yet
/// (see the report's Hooks), and are refused with that said.
pub fn apply_names(book: &mut Book, after: Vec<DefinedName>) -> Result<(), String> {
    let before = book.names().to_vec();
    let removed = before.iter().any(|b| !after.iter().any(|a| same(a, b)));
    let scoped = after.iter().any(|a| a.scope.is_some() && !before.contains(a));
    if removed || scoped {
        return Err("Deleting or renaming a name, and names scoped to one sheet, are not available yet.".into());
    }
    for a in &after {
        aos_core::formula::check(&a.refers_to)?;
    }
    book.transaction(|book| {
        for a in after.iter().filter(|a| !before.contains(a)) {
            book.define_name(&a.name, &a.refers_to)?;
        }
        Ok(())
    })
}

/// A label made into a name, as Create from Selection makes one: spaces and
/// other characters a name cannot hold become `_`, and a label that starts
/// with a digit or reads as a cell reference gets a `_` in front.
fn label_to_name(label: &str) -> Option<String> {
    let mut name: String =
        label.trim().chars().map(|c| if c.is_alphanumeric() || c == '_' || c == '.' { c } else { '_' }).collect();
    if name.is_empty() {
        return None;
    }
    let first_ok = name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_');
    if !first_ok || aos_core::CellRef::parse(&name).is_some() || name.eq_ignore_ascii_case("true") || name.eq_ignore_ascii_case("false") {
        name.insert(0, '_');
    }
    Some(name)
}

/// A row of a list: highlighted when chosen, the whole row clickable.
fn list_row(id: (&'static str, usize), on: bool, c: Colours) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .when(on, |d| d.bg(c.accent_dim).text_color(c.accent_bright))
        .hover(move |s| s.bg(c.hover))
}

/// A scrolling box for a list.
fn list_box(id: &'static str, height: f32, c: Colours) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .h(px(height))
        .overflow_y_scroll()
        .border_1()
        .border_color(c.line)
        .rounded(px(4.0))
        .p(px(3.0))
}

fn cell_text(text: impl Into<gpui::SharedString>, width: f32) -> gpui::Div {
    div().w(px(width)).flex_none().overflow_hidden().text_ellipsis().whitespace_nowrap().child(text.into())
}

// --------------------------------------------------------- Name Manager

/// The list's filter, as Excel's Filter button offers it.
const FILTERS: [(&str, &str); 7] = [
    ("all", "All names"),
    ("sheet", "Names scoped to worksheet"),
    ("book", "Names scoped to workbook"),
    ("errors", "Names with errors"),
    ("clean", "Names without errors"),
    ("defined", "Defined names"),
    ("tables", "Table names"),
];

struct Manager {
    shared: Shared,
    filter: String,
    /// The defined name chosen, by its place in `Book::names`.
    selected: Option<usize>,
    refers: Entity<TextInput>,
    error: Option<String>,
}

impl Manager {
    fn new(host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Self {
        let shared = host.shared().clone();
        let first = shared.state.read(cx).book.names().first().map(|n| format!("={}", n.refers_to));
        let refers = host.input("Refers to", first.clone().unwrap_or_default(), window, cx);
        Manager { shared, filter: "all".into(), selected: first.map(|_| 0), refers, error: None }
    }
}

/// One row of the Name Manager: a defined name or a table.
struct Row {
    index: Option<usize>,
    name: String,
    value: String,
    refers: String,
    scope: String,
    error: bool,
}

fn manager_rows(s: &AppState) -> Vec<Row> {
    let mut rows: Vec<Row> = s
        .book
        .names()
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let value = preview(s, &n.refers_to);
            Row {
                index: Some(i),
                name: n.name.clone(),
                error: value.starts_with('#'),
                value,
                refers: format!("={}", n.refers_to),
                scope: n.scope.and_then(|i| s.book.sheets().get(i)).map(|sh| sh.name.clone()).unwrap_or("Workbook".into()),
            }
        })
        .collect();
    for sheet in s.book.sheets() {
        for t in &sheet.tables.tables {
            rows.push(Row {
                index: None,
                name: t.name.clone(),
                value: format!("{} rows", t.data_range().rows()),
                refers: format!("={}", absolute_ref(&sheet.name, t.range)),
                scope: "Workbook".into(),
                error: false,
            });
        }
    }
    rows.sort_by_key(|r| r.name.to_lowercase());
    rows
}

impl Panel for Manager {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let rows: Vec<Row> = {
            let s = self.shared.state.read(cx);
            manager_rows(s)
                .into_iter()
                .filter(|r| match self.filter.as_str() {
                    "sheet" => r.scope != "Workbook",
                    "book" => r.scope == "Workbook",
                    "errors" => r.error,
                    "clean" => !r.error,
                    "defined" => r.index.is_some(),
                    "tables" => r.index.is_none(),
                    _ => true,
                })
                .collect()
        };
        let head = div()
            .flex()
            .gap(px(8.0))
            .px(px(6.0))
            .pb(px(3.0))
            .text_color(c.ink_soft)
            .font_weight(FontWeight::SEMIBOLD)
            .child(cell_text("Name", 130.0))
            .child(cell_text("Value", 110.0))
            .child(cell_text("Refers To", 170.0))
            .child(cell_text("Scope", 80.0));
        let mut list = list_box("names-list", 200.0, c);
        for (i, r) in rows.into_iter().enumerate() {
            let on = r.index.is_some() && r.index == self.selected;
            let pick = panel_change(cx, move |p: &mut Manager, v| p.selected = v.parse().ok());
            let refers_input = self.refers.clone();
            let (index, refers) = (r.index, r.refers.clone());
            list = list.child(
                list_row(("names-row", i), on, c)
                    .on_click(move |_, window, cx| {
                        if let Some(index) = index {
                            refers_input.update(cx, |input, cx| input.set_text(refers.clone(), cx));
                            pick(&index.to_string(), window, cx);
                        }
                    })
                    .child(cell_text(r.name, 130.0))
                    .child(cell_text(r.value, 110.0).when(r.error, |d| d.text_color(c.danger)))
                    .child(cell_text(r.refers, 170.0))
                    .child(cell_text(r.scope, 80.0)),
            );
        }
        let filter = Select::new(
            "names-filter",
            self.filter.clone(),
            FILTERS.iter().map(|(v, l)| Choice::new(*v, *l)).collect(),
        )
        .width(220.0)
        .on_change(panel_change(cx, |p: &mut Manager, v| p.filter = v.to_string()));
        let shared = self.shared.clone();
        let new = Button::new("names-new", "New...").on_click(move |_, _, cx| shared.state.edit(cx, |s| open(s, NEW_NAME, 0)));
        let shared = self.shared.clone();
        let selected = self.selected;
        let edit = Button::new("names-edit", "Edit...")
            .disabled(selected.is_none())
            .on_click(move |_, _, cx| {
                if let Some(i) = selected {
                    shared.state.edit(cx, |s| open(s, EDIT_NAME, i));
                }
            });
        let shared = self.shared.clone();
        let refuse = panel_change(cx, |p: &mut Manager, why| p.error = (!why.is_empty()).then(|| why.to_string()));
        let delete = Button::new("names-delete", "Delete").disabled(selected.is_none()).on_click(move |_, window, cx| {
            let Some(i) = selected else { return };
            let outcome = shared.state.edit(cx, |s| {
                let mut after = s.book.names().to_vec();
                if i < after.len() {
                    after.remove(i);
                }
                s.apply(|b| apply_names(b, after))
            });
            refuse(&outcome.err().unwrap_or_default(), window, cx);
        });
        let body = div()
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .mb(px(8.0))
                    .child(new)
                    .child(edit)
                    .child(delete)
                    .child(div().flex_1())
                    .child(filter),
            )
            .child(head)
            .child(list)
            .child(div().mt(px(8.0)).child(form_row("Refers to", c).child(grow(self.refers.clone()))))
            .when_some(self.error.clone(), |d, e| d.child(problem(e, c)));
        Shape::new("Name Manager", 560.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("Close", cx))
    }

    /// Close, keeping a change made to the chosen name's Refers to.
    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let Some(i) = self.selected else { return true };
        let typed = self.refers.read(cx).text().trim().trim_start_matches('=').to_string();
        let outcome = shared.state.edit(cx, |s| {
            let mut after = s.book.names().to_vec();
            match after.get_mut(i) {
                Some(n) if n.refers_to != typed => n.refers_to = typed.clone(),
                _ => return Ok(()),
            }
            s.apply(|b| apply_names(b, after))
        });
        match outcome {
            Ok(()) => true,
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.refers.clone()]
    }
}

// ------------------------------------------------------ New, Edit Name

struct NameForm {
    shared: Shared,
    /// The name being edited, by its place in `Book::names`.
    editing: Option<usize>,
    name: Entity<TextInput>,
    refers: Entity<TextInput>,
    /// "0" for the workbook, else one more than the sheet's index.
    scope: String,
    error: Option<String>,
}

impl NameForm {
    fn new(editing: Option<usize>, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Self {
        let shared = host.shared().clone();
        let (name, refers, scope) = {
            let s = shared.state.read(cx);
            match editing.and_then(|i| s.book.names().get(i)) {
                Some(n) => (n.name.clone(), format!("={}", n.refers_to), n.scope.map_or(0, |i| i + 1)),
                None => (String::new(), format!("={}", absolute_ref(&s.sheet_ref().name, s.selection.current())), 0),
            }
        };
        let name = host.input("Name", name, window, cx);
        let refers = host.input("Refers to", refers, window, cx);
        NameForm { shared, editing, name, refers, scope: scope.to_string(), error: None }
    }
}

impl Panel for NameForm {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let sheets: Vec<String> = self.shared.state.read(cx).book.sheets().iter().map(|s| s.name.clone()).collect();
        let mut choices = vec![Choice::new("0", "Workbook")];
        choices.extend(sheets.iter().enumerate().map(|(i, n)| Choice::new((i + 1).to_string(), n.clone())));
        let scope = Select::new("name-scope", self.scope.clone(), choices)
            .width(200.0)
            .disabled(self.editing.is_some())
            .on_change(panel_change(cx, |p: &mut NameForm, v| p.scope = v.to_string()));
        let body = div()
            .child(form_row("Name", c).child(grow(self.name.clone())))
            .child(form_row("Scope", c).child(scope))
            .child(form_row("Refers to", c).child(grow(self.refers.clone())))
            .when_some(self.error.clone(), |d, e| d.child(problem(e, c)))
            .child(hint("A name starts with a letter or an underscore, has no spaces, and is not a cell reference.", c));
        let title = if self.editing.is_some() { "Edit Name" } else { "New Name" };
        Shape::new(title, 460.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    /// Define it, then back to the Name Manager.
    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let name = self.name.read(cx).text().trim().to_string();
        let refers = self.refers.read(cx).text().trim().trim_start_matches('=').to_string();
        let scope = self.scope.parse::<usize>().ok().and_then(|i| i.checked_sub(1));
        let editing = self.editing;
        let outcome = shared.state.edit(cx, |s| {
            let mut after = s.book.names().to_vec();
            let new = DefinedName { name: name.clone(), scope, refers_to: refers.clone() };
            let clash = after.iter().enumerate().any(|(i, n)| Some(i) != editing && same(n, &new));
            if clash {
                return Err(format!("The name \"{name}\" already exists. Enter a unique name."));
            }
            match editing.and_then(|i| after.get_mut(i)) {
                Some(n) => *n = DefinedName { scope: n.scope, ..new },
                None => after.push(new),
            }
            s.apply(|b| apply_names(b, after))
        });
        match outcome {
            Ok(()) => {
                shared.state.edit(cx, |s| open(s, MANAGER, 0));
                false
            }
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.name.clone(), self.refers.clone()]
    }
}

// ------------------------------------------------- Create from Selection

struct FromSelection {
    range: Range,
    sheet_name: String,
    /// Top row, left column, bottom row, right column.
    sides: [bool; 4],
}

impl FromSelection {
    fn new(host: &mut DialogHost, cx: &mut Context<'_, DialogHost>) -> Self {
        let s = host.shared().state.read(cx);
        let range = s.selection.current();
        let is_text = |c: aos_core::CellRef| matches!(s.book.value(s.sheet, c), Value::Text(_));
        // Labels along the top when the first row is text, down the left
        // when the first column is, as Excel guesses.
        let top = range.rows() > 1 && is_text(range.start) && (range.start.col..=range.end.col).skip(1).all(|col| is_text(aos_core::CellRef::new(range.start.row, col)));
        let left = range.cols() > 1 && (range.start.row..=range.end.row).skip(1).all(|row| is_text(aos_core::CellRef::new(row, range.start.col)));
        FromSelection { range, sheet_name: s.sheet_ref().name.clone(), sides: [top || !left, left, false, false] }
    }
}

/// The names Create from Selection makes: (label cell, the range it names).
fn names_from(range: Range, sides: [bool; 4]) -> Vec<(aos_core::CellRef, Range)> {
    use aos_core::CellRef as C;
    let mut out = Vec::new();
    let (top, left, bottom, right) = (sides[0], sides[1], sides[2], sides[3]);
    let r0 = range.start.row + u32::from(top);
    let r1 = range.end.row.saturating_sub(u32::from(bottom));
    let c0 = range.start.col + u32::from(left);
    let c1 = range.end.col.saturating_sub(u32::from(right));
    if r0 > r1 || c0 > c1 {
        return out;
    }
    for col in c0..=c1 {
        if top {
            out.push((C::new(range.start.row, col), Range::new(C::new(r0, col), C::new(r1, col))));
        }
        if bottom {
            out.push((C::new(range.end.row, col), Range::new(C::new(r0, col), C::new(r1, col))));
        }
    }
    for row in r0..=r1 {
        if left {
            out.push((C::new(row, range.start.col), Range::new(C::new(row, c0), C::new(row, c1))));
        }
        if right {
            out.push((C::new(row, range.end.col), Range::new(C::new(row, c0), C::new(row, c1))));
        }
    }
    out
}

impl Panel for FromSelection {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let labels = ["Top row", "Left column", "Bottom row", "Right column"];
        let mut body = div().child(div().mb(px(8.0)).child("Create names from values in the:"));
        for (i, label) in labels.into_iter().enumerate() {
            let flip = panel_change(cx, move |p: &mut FromSelection, _| p.sides[i] = !p.sides[i]);
            body = body.child(
                div()
                    .id(("from-side", i))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .py(px(2.0))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| flip("", window, cx))
                    .child(tick(self.sides[i], c, cx))
                    .child(label),
            );
        }
        Shape::new("Create Names from Selection", 340.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let (range, sides, sheet_name) = (self.range, self.sides, self.sheet_name.clone());
        shared.state.edit(cx, |s| {
            let sheet = s.sheet;
            let wanted: Vec<(String, String)> = names_from(range, sides)
                .into_iter()
                .filter_map(|(label, named)| {
                    let text = s.book.view(sheet, label).text;
                    Some((label_to_name(&text)?, absolute_ref(&sheet_name, named)))
                })
                .collect();
            s.apply(|b| {
                for (name, refers) in &wanted {
                    // A label that cannot be made a name is passed over, as
                    // Excel passes over empty ones.
                    let _ = b.define_name(name, refers);
                }
            });
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aos_core::CellRef;

    #[test]
    fn labels_become_names_excel_would_accept() {
        assert_eq!(label_to_name("Net Sales").as_deref(), Some("Net_Sales"));
        assert_eq!(label_to_name("2024").as_deref(), Some("_2024"));
        assert_eq!(label_to_name("A1").as_deref(), Some("_A1"));
        assert_eq!(label_to_name("  ").as_deref(), None);
    }

    #[test]
    fn create_from_selection_names_each_column_under_its_label() {
        let range = Range::parse("A1:C4").unwrap();
        let made = names_from(range, [true, false, false, false]);
        assert_eq!(made.len(), 3);
        assert_eq!(made[0].0, CellRef::new(0, 0));
        assert_eq!(made[0].1.a1(), "A2:A4");
        let made = names_from(range, [true, true, false, false]);
        assert_eq!(made.iter().map(|(_, r)| r.a1()).collect::<Vec<_>>(), vec!["B2:B4", "C2:C4", "B2:C2", "B3:C3", "B4:C4"]);
    }

    #[test]
    fn name_manager_edits_are_one_undo_step_each() {
        let mut book = Book::new();
        book.define_name("Rate", "Sheet1!$A$1").unwrap();
        let mut after = book.names().to_vec();
        after[0].refers_to = "Sheet1!$B$1".into();
        after.push(DefinedName { name: "Tax".into(), scope: None, refers_to: "0.2".into() });
        apply_names(&mut book, after).unwrap();
        assert_eq!(book.names().len(), 2);
        assert_eq!(book.names()[0].refers_to, "Sheet1!$B$1");
        assert!(book.undo());
        assert_eq!(book.names().len(), 1, "both changes went back together");
        assert_eq!(book.names()[0].refers_to, "Sheet1!$A$1");
        assert!(apply_names(&mut book, Vec::new()).is_err(), "deleting waits for the core");
        let mut bad = book.names().to_vec();
        bad.push(DefinedName { name: "Bad".into(), scope: None, refers_to: "SUM(".into() });
        assert!(apply_names(&mut book, bad).is_err(), "a formula that does not read");
    }
}
