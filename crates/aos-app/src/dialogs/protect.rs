//! The Review tab's dialogs: Protect Sheet, Unprotect Sheet, Protect
//! Workbook, Unprotect Workbook, Allow Edit Ranges, Unlock Range, Format
//! Cells > Protection, Encrypt with Password, Spelling, Workbook Statistics
//! and Check Accessibility.
//!
//! They share this file's key; the low four bits of `arg` say which dialog
//! and the rest which sheet (for Unlock Range: the range in the next twelve
//! bits, the sheet above them). Every password field is masked.

use std::collections::HashSet;

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem};
use aos_core::protect::{self, Act, Allow, EditRange, PERMISSIONS, Password};
use aos_core::{CellRef, Value};
use gpui::{App, ClickEvent, Context, Entity, Focusable, SharedString, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::{Button, Checkbox, TextInput};
use crate::review;
use crate::state::{AppState, Dialog, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "protect";

pub const PROTECT_SHEET: usize = 0;
pub const UNPROTECT_SHEET: usize = 1;
pub const PROTECT_WORKBOOK: usize = 2;
pub const UNPROTECT_WORKBOOK: usize = 3;
pub const EDIT_RANGES: usize = 4;
/// Asks for an edit range's password; `index` is `range | sheet << 12`.
pub const UNLOCK_RANGE: usize = 5;
pub const CELL_PROTECTION: usize = 6;
pub const ENCRYPT: usize = 7;
pub const SPELLING: usize = 8;
pub const STATISTICS: usize = 9;
pub const ACCESSIBILITY: usize = 10;

/// What Excel says when the two passwords differ.
const NOT_IDENTICAL: &str = "Confirmation password is not identical.";

/// Excel's warning beside a new password.
const CAUTION: &str = "Caution: If you lose or forget the password, it cannot be recovered. It is advisable to keep a list of passwords and their corresponding workbook and sheet names in a safe place. (Remember that passwords are case-sensitive.)";

/// Open one of this file's dialogs on `index` (a sheet, as a rule).
pub fn open(s: &mut AppState, which: usize, index: usize) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg: which | index << 4 });
}

/// The dialog `arg` names, as it opens.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (which, index) = (arg & 15, arg >> 4);
    match which {
        UNPROTECT_SHEET | UNPROTECT_WORKBOOK | UNLOCK_RANGE => Box::new(Prompt { which, index, input: password(host, window, cx), error: None }),
        PROTECT_WORKBOOK => Box::new(ProtectBook { new: NewPassword::new(host, window, cx), structure: true, windows: false }),
        EDIT_RANGES => Box::new(RangesPanel::new(index, host, window, cx)),
        CELL_PROTECTION => {
            let s = host.shared().state.read(cx);
            let style = s.active_style();
            Box::new(CellPanel { locked: !style.unlocked, hidden: style.hidden, touched: [false; 2] })
        }
        ENCRYPT => Box::new(Encrypt { new: NewPassword::new(host, window, cx) }),
        SPELLING => Box::new(SpellingPanel::new(index, host, window, cx)),
        STATISTICS => Box::new(Statistics { sheet: index }),
        ACCESSIBILITY => Box::new(Accessibility),
        _ => {
            let allow = host.shared().state.read(cx).book.sheets().get(index).and_then(|s| s.protection.as_ref()).map(|p| p.allow).unwrap_or_default();
            Box::new(ProtectSheet { sheet: index, new: NewPassword::new(host, window, cx), allow: allow.list() })
        }
    }
}

// ------------------------------------------------------------- helpers

/// A masked text field, wired to the dialog like any other.
fn password(host: &mut DialogHost, window: &mut Window, cx: &mut Context<DialogHost>) -> Entity<TextInput> {
    let input = host.input("", "", window, cx);
    input.update(cx, |field, cx| {
        let plain = std::mem::replace(field, TextInput::new("", cx));
        *field = plain.masked();
    });
    input
}

/// A tick box that changes the open panel.
fn ticked(id: impl Into<gpui::ElementId>, on: bool, label: impl Into<SharedString>, change: impl Fn(&str, &mut Window, &mut App) + 'static) -> Checkbox {
    Checkbox::new(id, on).label(label).on_toggle(move |on, window, cx| change(if on { "1" } else { "" }, window, cx))
}

/// A click that closes the dialog, gives the keyboard back to the sheet and
/// makes one change.
fn run(shared: &Shared, f: impl Fn(&mut AppState) + 'static) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let shared = shared.clone();
    move |_, window, cx| {
        shared.state.edit(cx, |s| {
            s.dialog = None;
            f(s);
        });
        window.focus(&shared.grid_focus, cx);
    }
}

/// A new password typed twice, as Excel asks for one: the field, then a
/// Confirm Password step.
struct NewPassword {
    first: Entity<TextInput>,
    again: Entity<TextInput>,
    confirming: bool,
    error: Option<String>,
}

impl NewPassword {
    fn new(host: &mut DialogHost, window: &mut Window, cx: &mut Context<DialogHost>) -> Self {
        NewPassword { first: password(host, window, cx), again: password(host, window, cx), confirming: false, error: None }
    }

    /// The Confirm Password step.
    fn confirm_shape(&self, cx: &mut Context<DialogHost>) -> gpui::Div {
        let c = *cx.colours();
        div()
            .child(form_row("Reenter password", c).child(grow(self.again.clone())))
            .when_some(self.error.clone(), |d, e| d.child(problem(e, c)))
            .child(hint(CAUTION, c))
    }

    /// OK: Some(password) once it is settled (empty for none); None while
    /// the dialog has to stay up for the second typing.
    fn settle(&mut self, window: &mut Window, cx: &mut App) -> Option<String> {
        let first = self.first.read(cx).text().to_string();
        if first.is_empty() {
            return Some(first);
        }
        if !self.confirming {
            self.confirming = true;
            self.error = None;
            window.focus(&self.again.read(cx).focus_handle(cx), cx);
            return None;
        }
        if self.again.read(cx).text() != first {
            self.error = Some(NOT_IDENTICAL.into());
            self.again.update(cx, |i, cx| i.set_text("", cx));
            return None;
        }
        Some(first)
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![if self.confirming { self.again.clone() } else { self.first.clone() }]
    }
}

// --------------------------------------------------------- Protect Sheet

struct ProtectSheet {
    sheet: usize,
    new: NewPassword,
    allow: [bool; 15],
}

impl Panel for ProtectSheet {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        if self.new.confirming {
            return Shape::new("Confirm Password", 400.0, self.new.confirm_shape(cx)).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx));
        }
        let mut list = div()
            .id("protect-allow")
            .flex()
            .flex_col()
            .gap(px(3.0))
            .p(px(6.0))
            .max_h(px(260.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0));
        for (i, (label, _, _)) in PERMISSIONS.iter().enumerate() {
            let change = panel_change(cx, move |p: &mut ProtectSheet, on| p.allow[i] = on == "1");
            list = list.child(ticked(("protect-allow", i), self.allow[i], *label, change));
        }
        let body = div()
            .child(div().mb(px(8.0)).child("Protect worksheet and contents of locked cells"))
            .child(form_row("Password to unprotect sheet", c).child(grow(self.new.first.clone())))
            .child(div().mb(px(4.0)).text_color(c.ink_soft).child("Allow all users of this worksheet to:"))
            .child(list);
        Shape::new("Protect Sheet", 420.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, window: &mut Window, cx: &mut App) -> bool {
        let Some(password) = self.new.settle(window, cx) else { return false };
        let (sheet, allow) = (self.sheet, Allow::from_list(self.allow));
        shared.state.edit(cx, |s| {
            if let Err(why) = s.apply(|b| b.protect_sheet(sheet, &password, allow)) {
                review::refused(s, why);
            }
        });
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.new.inputs()
    }
}

// ------------------------------------------------------- Protect Workbook

struct ProtectBook {
    new: NewPassword,
    structure: bool,
    windows: bool,
}

impl Panel for ProtectBook {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        if self.new.confirming {
            return Shape::new("Confirm Password", 400.0, self.new.confirm_shape(cx)).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx));
        }
        let structure = panel_change(cx, |p: &mut ProtectBook, on| p.structure = on == "1");
        let windows = panel_change(cx, |p: &mut ProtectBook, on| p.windows = on == "1");
        let body = div()
            .child(div().mb(px(8.0)).child("Protect workbook for"))
            .child(div().flex().flex_col().gap(px(4.0)).mb(px(10.0)).child(ticked("book-structure", self.structure, "Structure", structure)).child(ticked(
                "book-windows",
                self.windows,
                "Windows",
                windows,
            )))
            .child(form_row("Password (optional)", c).child(grow(self.new.first.clone())));
        Shape::new("Protect Structure and Windows", 400.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, window: &mut Window, cx: &mut App) -> bool {
        if !self.structure && !self.windows {
            return true;
        }
        let Some(password) = self.new.settle(window, cx) else { return false };
        let (structure, windows) = (self.structure, self.windows);
        shared.state.edit(cx, |s| {
            if let Err(why) = s.apply(|b| b.protect_workbook(&password, structure, windows)) {
                review::refused(s, why);
            }
        });
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.new.inputs()
    }
}

// ------------------------------------------------ Encrypt with Password

struct Encrypt {
    new: NewPassword,
}

impl Panel for Encrypt {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        if self.new.confirming {
            return Shape::new("Confirm Password", 400.0, self.new.confirm_shape(cx)).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx));
        }
        let encrypted = host.shared().state.read(cx).book.encrypted();
        let body = div()
            .child(div().mb(px(8.0)).child("Encrypt the contents of this file"))
            .child(form_row("Password", c).child(grow(self.new.first.clone())))
            .when(encrypted, |d| d.child(hint("The workbook is encrypted now. Leave the password empty to save it without one.", c)))
            .child(hint(CAUTION, c));
        Shape::new("Encrypt Document", 420.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, window: &mut Window, cx: &mut App) -> bool {
        let Some(password) = self.new.settle(window, cx) else { return false };
        shared.state.edit(cx, |s| {
            s.apply(|b| b.set_encryption(Some(&password)));
            s.note(if password.is_empty() { "The workbook will be saved without a password" } else { "The workbook will be saved encrypted" });
        });
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.new.inputs()
    }
}

// ------------------------------------- Unprotect Sheet, Workbook, Range

/// One password asked for: Unprotect Sheet, Unprotect Workbook, Unlock
/// Range.
struct Prompt {
    which: usize,
    index: usize,
    input: Entity<TextInput>,
    error: Option<String>,
}

impl Panel for Prompt {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let (title, lead) = match self.which {
            UNPROTECT_SHEET => ("Unprotect Sheet", String::new()),
            UNPROTECT_WORKBOOK => ("Unprotect Workbook", String::new()),
            _ => {
                let s = host.shared().state.read(cx);
                let name = s
                    .book
                    .sheets()
                    .get(self.index >> 12)
                    .and_then(|sh| sh.protection.as_ref())
                    .and_then(|p| p.ranges.get(self.index & 0xFFF))
                    .map(|r| r.title.clone())
                    .unwrap_or_default();
                ("Unlock Range", format!("A cell you are trying to change is protected and therefore read-only. Range '{name}' requires a password to change."))
            }
        };
        let body = div()
            .when(!lead.is_empty(), |d| d.child(div().mb(px(10.0)).line_height(px(18.0)).child(lead)))
            .child(form_row("Password", c).child(grow(self.input.clone())))
            .when_some(self.error.clone(), |d, e| d.child(problem(e, c)));
        Shape::new(title, 400.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let password = self.input.read(cx).text().to_string();
        let (which, index) = (self.which, self.index);
        let done = shared.state.edit(cx, |s| match which {
            UNPROTECT_SHEET => s.apply(|b| b.unprotect_sheet(index, &password)),
            UNPROTECT_WORKBOOK => s.apply(|b| b.unprotect_workbook(&password)),
            _ => s.book.unlock_edit_range(index >> 12, index & 0xFFF, &password),
        });
        match done {
            Ok(()) => true,
            Err(why) => {
                self.error = Some(why);
                self.input.update(cx, |i, cx| i.set_text("", cx));
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.input.clone()]
    }
}

// ----------------------------------------------- Format Cells > Protection

struct CellPanel {
    locked: bool,
    hidden: bool,
    /// Which of the two were changed: only those are applied, so a
    /// selection mixing locked and unlocked cells keeps what was not touched.
    touched: [bool; 2],
}

impl Panel for CellPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let locked = panel_change(cx, |p: &mut CellPanel, on| {
            p.locked = on == "1";
            p.touched[0] = true;
        });
        let hidden = panel_change(cx, |p: &mut CellPanel, on| {
            p.hidden = on == "1";
            p.touched[1] = true;
        });
        let body = div()
            .child(div().flex().flex_col().gap(px(6.0)).child(ticked("cell-locked", self.locked, "Locked", locked)).child(ticked(
                "cell-hidden",
                self.hidden,
                "Hidden",
                hidden,
            )))
            .child(hint(
                "Locking cells or hiding formulas has no effect until you protect the worksheet (Review tab, Protect group, Protect Sheet button).",
                c,
            ));
        Shape::new("Format Cells: Protection", 400.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let (locked, hidden, touched) = (self.locked, self.hidden, self.touched);
        if touched == [false; 2] {
            return true;
        }
        shared.state.edit(cx, |s| {
            if let Err(why) = protect::check(&s.book, s.sheet, Act::Never) {
                review::refused(s, why);
                return;
            }
            s.restyle(move |st| {
                if touched[0] {
                    st.unlocked = !locked;
                }
                if touched[1] {
                    st.hidden = hidden;
                }
            });
        });
        true
    }
}

// ------------------------------------------------------ Allow Edit Ranges

struct RangesPanel {
    sheet: usize,
    ranges: Vec<EditRange>,
    chosen: Option<usize>,
    title: Entity<TextInput>,
    refers: Entity<TextInput>,
    password: Entity<TextInput>,
    error: Option<String>,
}

/// What separates the fields handed from a click to the panel.
const SEP: char = '\u{1f}';

impl RangesPanel {
    fn new(sheet: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<DialogHost>) -> Self {
        let (ranges, selection) = {
            let s = host.shared().state.read(cx);
            let ranges = s.book.sheets().get(sheet).and_then(|sh| sh.protection.as_ref()).map(|p| p.ranges.clone()).unwrap_or_default();
            (ranges, s.selection.current().a1())
        };
        let title = host.input("Title", format!("Range{}", ranges.len() + 1), window, cx);
        let refers = host.input("Refers to cells", format!("={selection}"), window, cx);
        RangesPanel { sheet, ranges, chosen: None, title, refers, password: password(host, window, cx), error: None }
    }

    /// New (`chosen` None) or Modify, from the fields' text.
    fn put(&mut self, modify: bool, title: &str, refers: &str, password: &str) {
        let Some(cells) = review::parse_ranges(refers) else {
            self.error = Some("The reference is not valid. Type a range such as =A1:B4 or =A1:B4,D2.".into());
            return;
        };
        let title = if title.trim().is_empty() { format!("Range{}", self.ranges.len() + 1) } else { title.trim().to_string() };
        let keep = if modify { self.chosen.and_then(|i| self.ranges.get(i)).and_then(|r| r.password.clone()) } else { None };
        let password = if password.is_empty() {
            keep
        } else {
            match Password::new(password) {
                Ok(p) => Some(p),
                Err(why) => {
                    self.error = Some(why);
                    return;
                }
            }
        };
        let range = EditRange { title, ranges: cells, password, unlocked: false };
        match self.chosen.filter(|_| modify) {
            Some(i) if i < self.ranges.len() => self.ranges[i] = range,
            _ => {
                self.ranges.push(range);
                self.chosen = Some(self.ranges.len() - 1);
            }
        }
        self.error = None;
    }
}

impl Panel for RangesPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let mut list = div().id("edit-ranges").flex().flex_col().p(px(4.0)).min_h(px(90.0)).max_h(px(160.0)).overflow_y_scroll().border_1().border_color(c.line).rounded(px(3.0));
        for (i, r) in self.ranges.iter().enumerate() {
            let pick = panel_change(cx, move |p: &mut RangesPanel, _| p.chosen = Some(i));
            let cells = r.ranges.iter().map(|x| x.a1()).collect::<Vec<_>>().join(",");
            let (title, refers, pass) = (self.title.clone(), self.refers.clone(), self.password.clone());
            let (t, f) = (r.title.clone(), format!("={cells}"));
            list = list.child(
                div()
                    .id(("edit-range", i))
                    .flex()
                    .gap(px(10.0))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(3.0))
                    .when(self.chosen == Some(i), |d| d.bg(c.accent_dim).text_color(c.accent_bright))
                    .hover(move |s| s.bg(c.hover))
                    .on_click(move |_, window, cx| {
                        title.update(cx, |i, cx| i.set_text(t.clone(), cx));
                        refers.update(cx, |i, cx| i.set_text(f.clone(), cx));
                        pass.update(cx, |i, cx| i.set_text("", cx));
                        pick("", window, cx);
                    })
                    .child(div().w(px(120.0)).flex_none().child(r.title.clone()))
                    .child(div().flex_1().child(cells))
                    .child(div().text_color(c.ink_soft).child(if r.password.is_some() { "Password" } else { "" })),
            );
        }
        let put = panel_change(cx, |p: &mut RangesPanel, v| {
            let mut parts = v.split(SEP);
            let (op, title, refers, password) = (parts.next(), parts.next(), parts.next(), parts.next());
            p.put(op == Some("modify"), title.unwrap_or_default(), refers.unwrap_or_default(), password.unwrap_or_default());
        });
        let put = std::rc::Rc::new(put);
        let button = |id: &'static str, label: &'static str, op: &'static str| {
            let (title, refers, pass, put) = (self.title.clone(), self.refers.clone(), self.password.clone(), put.clone());
            Button::new(id, label).on_click(move |_, window, cx| {
                let v = format!("{op}{SEP}{}{SEP}{}{SEP}{}", title.read(cx).text(), refers.read(cx).text(), pass.read(cx).text());
                put(&v, window, cx);
            })
        };
        let delete = panel_change(cx, |p: &mut RangesPanel, _| {
            if let Some(i) = p.chosen.filter(|i| *i < p.ranges.len()) {
                p.ranges.remove(i);
                p.chosen = None;
            }
        });
        let body = div()
            .child(div().mb(px(4.0)).text_color(c.ink_soft).child("Ranges unlocked by a password when sheet is protected:"))
            .child(list)
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .my(px(8.0))
                    .child(button("ranges-new", "New", "new"))
                    .child(button("ranges-modify", "Modify", "modify").disabled(self.chosen.is_none()))
                    .child(Button::new("ranges-delete", "Delete").disabled(self.chosen.is_none()).on_click(move |_, w, cx| delete("", w, cx))),
            )
            .child(form_row("Title", c).child(grow(self.title.clone())))
            .child(form_row("Refers to cells", c).child(grow(self.refers.clone())))
            .child(form_row("Range password", c).child(grow(self.password.clone())))
            .when_some(self.error.clone(), |d, e| d.child(problem(e, c)))
            .child(hint("Leave the password empty for a range anyone may change; Modify with it empty keeps the range's password.", c));
        Shape::new("Allow Users to Edit Ranges", 480.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let (sheet, ranges) = (self.sheet, self.ranges.clone());
        shared.state.edit(cx, |s| {
            if let Err(why) = s.apply(|b| b.set_edit_ranges(sheet, ranges)) {
                review::refused(s, why);
            }
        });
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.title.clone(), self.refers.clone(), self.password.clone()]
    }
}

// --------------------------------------------------------------- Spelling

struct SpellingPanel {
    sheet: usize,
    cells: Vec<CellRef>,
    /// The cell being checked, and how far into its text.
    at: usize,
    passed: usize,
    /// Ignore All, for this run.
    ignored: HashSet<String>,
    /// The misspelling on screen: cell, where in its text, the word.
    current: Option<(CellRef, usize, String)>,
    change_to: Entity<TextInput>,
    suggestions: Vec<String>,
}

impl SpellingPanel {
    fn new(sheet: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<DialogHost>) -> Self {
        let cells = review::spelling_cells(host.shared().state.read(cx), sheet);
        let change_to = host.input("Change to", "", window, cx);
        SpellingPanel { sheet, cells, at: 0, passed: 0, ignored: HashSet::new(), current: None, change_to, suggestions: Vec::new() }
    }

    /// Move on to the next word not in the dictionary, from where the check
    /// stands; None at the end.
    fn find(&mut self, s: &AppState) -> Option<(CellRef, usize, String)> {
        review::with_dictionary(|d| {
            while let Some(&cell) = self.cells.get(self.at) {
                if let Value::Text(text) = s.book.value(self.sheet, cell)
                    && let Some((start, word)) = review::words_in(text)
                        .into_iter()
                        .find(|(start, w)| *start >= self.passed && !self.ignored.contains(&w.to_lowercase()) && !d.contains(w))
                {
                    return Some((cell, start, word.to_string()));
                }
                self.at += 1;
                self.passed = 0;
            }
            None
        })
    }

    /// Replace the word on screen with `with`, if the cell may be changed.
    fn change(&mut self, shared: &Shared, with: &str, cx: &mut App) {
        let Some((cell, start, word)) = self.current.clone() else { return };
        let sheet = self.sheet;
        let with = with.to_string();
        let changed = shared.state.edit(cx, |s| {
            if let Err(why) = protect::check_edit(&s.book, sheet, cell) {
                review::refused(s, why);
                return false;
            }
            let Some(mut c) = s.book.sheet(sheet).get(cell).cloned() else { return false };
            let Value::Text(text) = &c.value else { return false };
            if text.get(start..start + word.len()) != Some(word.as_str()) {
                return false;
            }
            c.value = Value::Text(format!("{}{with}{}", &text[..start], &text[start + word.len()..]));
            s.apply(|b| b.edit_cells(sheet, vec![(cell, Some(c))]));
            true
        });
        self.passed = start + if changed { with.len() } else { word.len() };
    }
}

impl Panel for SpellingPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        if review::with_dictionary(|d| d.is_empty()) {
            let body = div().line_height(px(18.0)).child(
                "No word list was found on this computer, so spelling cannot be checked. Install one (such as the hunspell-en-us or words package) and try again.",
            );
            return Shape::new("Spelling", 420.0, body).foot(host.ok_button("OK", cx));
        }
        let found = self.find(host.shared().state.read(cx));
        if found.as_ref().map(|(cell, start, _)| (*cell, *start)) != self.current.as_ref().map(|(cell, start, _)| (*cell, *start)) {
            self.suggestions = found.as_ref().map(|(_, _, w)| review::with_dictionary(|d| d.suggest(w, 6))).unwrap_or_default();
            let first = self.suggestions.first().cloned().unwrap_or_else(|| found.as_ref().map(|f| f.2.clone()).unwrap_or_default());
            self.change_to.update(cx, |i, cx| i.set_text(first, cx));
        }
        self.current = found;
        let Some((cell, _, word)) = self.current.clone() else {
            let body = div().child("Spell check complete. You're good to go!");
            return Shape::new("Spelling", 360.0, body).foot(host.ok_button("OK", cx));
        };
        let shared = host.shared().clone();
        let ignore_once = panel_change(cx, |p: &mut SpellingPanel, _| {
            if let Some((_, start, word)) = &p.current {
                p.passed = start + word.len();
            }
        });
        let ignore_all = panel_change(cx, |p: &mut SpellingPanel, _| {
            if let Some((_, _, word)) = &p.current {
                p.ignored.insert(word.to_lowercase());
            }
        });
        let add = {
            let word = word.clone();
            let refresh = panel_change(cx, |_: &mut SpellingPanel, _| {});
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                review::with_dictionary(|d| d.add(&word));
                refresh("", window, cx);
            }
        };
        let change_all = {
            let (shared, sheet, cells, input) = (shared.clone(), self.sheet, self.cells[self.at..].to_vec(), self.change_to.clone());
            let word = word.clone();
            let ignore = panel_change(cx, |p: &mut SpellingPanel, _| {
                if let Some((_, _, word)) = &p.current {
                    p.ignored.insert(word.to_lowercase());
                }
            });
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                let with = input.read(cx).text().to_string();
                shared.state.edit(cx, |s| change_all(s, sheet, &cells, &word, &with));
                ignore("", window, cx);
            }
        };
        let mut list = div().id("spelling-suggestions").flex().flex_col().p(px(4.0)).h(px(120.0)).overflow_y_scroll().border_1().border_color(c.line).rounded(px(3.0));
        for (i, s) in self.suggestions.iter().enumerate() {
            let (input, s2) = (self.change_to.clone(), s.clone());
            list = list.child(
                div()
                    .id(("spelling-suggestion", i))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(3.0))
                    .hover(move |st| st.bg(c.hover))
                    .on_click(move |_, _, cx| input.update(cx, |i, cx| i.set_text(s2.clone(), cx)))
                    .child(s.clone()),
            );
        }
        if self.suggestions.is_empty() {
            list = list.child(div().text_color(c.ink_soft).child("(No Suggestions)"));
        }
        let buttons = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w(px(150.0))
            .flex_none()
            .child(Button::new("spelling-ignore", "Ignore Once").on_click(move |_, w, cx| ignore_once("", w, cx)))
            .child(Button::new("spelling-ignore-all", "Ignore All").on_click(move |_, w, cx| ignore_all("", w, cx)))
            .child(Button::new("spelling-add", "Add to Dictionary").on_click(add))
            .child(Button::new("spelling-change-all", "Change All").on_click(change_all));
        let body = div()
            .flex()
            .gap(px(14.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_color(c.ink_soft).mb(px(4.0)).child(format!("Not in Dictionary ({}):", cell.a1())))
                    .child(div().px(px(8.0)).py(px(5.0)).mb(px(10.0)).border_1().border_color(c.line).rounded(px(3.0)).bg(c.paper).child(word))
                    .child(form_row("Change to", c).child(grow(self.change_to.clone())))
                    .child(div().text_color(c.ink_soft).mb(px(4.0)).child("Suggestions:"))
                    .child(list),
            )
            .child(buttons);
        Shape::new("Spelling", 560.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("Change", cx))
    }

    /// Enter and Change: change the word, then move on. OK at the end
    /// closes.
    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        if self.current.is_none() {
            return true;
        }
        let with = self.change_to.read(cx).text().to_string();
        self.change(shared, &with, cx);
        false
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.change_to.clone()]
    }
}

/// Change All: every whole-word `word` in `cells` becomes `with`, as one
/// undo step; refused if any of those cells is locked on a protected sheet.
fn change_all(s: &mut AppState, sheet: usize, cells: &[CellRef], word: &str, with: &str) {
    let mut edits = Vec::new();
    for &cell in cells {
        let Some(mut c) = s.book.sheet(sheet).get(cell).cloned() else { continue };
        let Value::Text(text) = &c.value else { continue };
        let hits: Vec<usize> = review::words_in(text).into_iter().filter(|(_, w)| *w == word).map(|(at, _)| at).collect();
        if hits.is_empty() {
            continue;
        }
        let mut out = text.clone();
        for at in hits.into_iter().rev() {
            out.replace_range(at..at + word.len(), with);
        }
        c.value = Value::Text(out);
        edits.push((cell, Some(c)));
    }
    let ranges: Vec<aos_core::Range> = edits.iter().map(|(c, _)| aos_core::Range::cell(*c)).collect();
    if let Err(why) = protect::check(&s.book, sheet, Act::Contents(&ranges)) {
        review::refused(s, why);
        return;
    }
    if !edits.is_empty() {
        s.apply(|b| b.edit_cells(sheet, edits));
    }
}

// ----------------------------------------------------- Workbook Statistics

struct Statistics {
    sheet: usize,
}

impl Panel for Statistics {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let (name, rows) = {
            let s = host.shared().state.read(cx);
            let sheet = self.sheet.min(s.book.sheets().len() - 1);
            (s.book.sheet(sheet).name.clone(), review::statistics(&s.book, sheet))
        };
        let line = |a: SharedString, b: SharedString, d: SharedString, head: bool| {
            div()
                .flex()
                .py(px(3.0))
                .border_b_1()
                .border_color(c.line)
                .when(head, |r| r.text_color(c.ink_soft))
                .child(div().flex_1().child(a))
                .child(div().w(px(110.0)).flex_none().child(b))
                .child(div().w(px(90.0)).flex_none().child(d))
        };
        let mut body = div().child(line("".into(), format!("Current sheet: {name}").into(), "Workbook".into(), true));
        for (label, here, all) in rows {
            body = body.child(line(label.into(), here.into(), all.into(), false));
        }
        Shape::new("Workbook Statistics", 460.0, body).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, _shared: &Shared, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }
}

// --------------------------------------------------- Check Accessibility

struct Accessibility;

impl Panel for Accessibility {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let shared = host.shared().clone();
        let (found, names) = {
            let s = shared.state.read(cx);
            (review::accessibility(&s.book), s.book.sheets().iter().map(|sh| sh.name.clone()).collect::<Vec<_>>())
        };
        let mut list = div().id("accessibility").flex().flex_col().max_h(px(320.0)).overflow_y_scroll();
        if found.is_empty() {
            list = list.child(div().child("No accessibility issues found. People with disabilities should not have difficulty reading this workbook."));
        }
        for (i, f) in found.into_iter().enumerate() {
            let (sheet, at) = (f.sheet, f.at);
            let place = format!("{}{}", names.get(sheet).cloned().unwrap_or_default(), at.map(|a| format!("!{}", a.a1())).unwrap_or_default());
            let go = run(&shared, move |s| {
                s.select_sheet(sheet);
                if let Some(a) = at {
                    s.select_cell(a);
                }
            });
            list = list.child(
                div()
                    .id(("accessibility-finding", i))
                    .flex()
                    .gap(px(10.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(c.line)
                    .hover(move |s| s.bg(c.hover))
                    .on_click(go)
                    .child(div().w(px(64.0)).flex_none().text_color(if f.severity == "Error" { c.danger } else { c.ink_soft }).child(f.severity))
                    .child(div().w(px(170.0)).flex_none().child(f.issue))
                    .child(div().flex_1().min_w_0().child(format!("{place} ({})", f.detail))),
            );
        }
        let body = div().child(list).child(hint("Click a finding to go to it.", c));
        Shape::new("Accessibility", 540.0, body).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, _shared: &Shared, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }
}
