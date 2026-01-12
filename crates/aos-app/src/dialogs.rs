//! Modal dialogs: the unsaved work question, Find and Replace, Go To, the
//! names, sizes and formats a selection can be given, sorting, and the
//! update question.
//!
//! One host stays mounted, so a dialog's half typed fields are kept by hand:
//! the host remembers which `Dialog` its form was built for, and builds a new
//! one (new text inputs, new subscriptions) the moment `state.dialog` names a
//! different one. Closing a dialog and opening the same one again therefore
//! starts from the workbook, not from the abandoned edit.
//!
//! Keyboard: Enter does what the dialog's primary button does, Escape closes
//! it, and Tab moves between its text fields in the order they are laid out,
//! staying inside the dialog rather than wandering off into the sheet behind.

pub mod chart;
pub mod names;
pub mod notes;
pub mod pagesetup;
pub mod paste;
pub mod pivot;
pub mod protect;
pub mod rules;
pub mod sort;
pub mod table;

use std::any::Any;

use alterion_shell::dialogs::{Answers, Shape, form_row, grow, hint, problem, sync_row, tick};
use aos_core::{CellRef, FindOptions};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, Subscription, Window, div,
    prelude::*, px,
};

use crate::controls::{Button, TextInput, TextInputEvent};
use crate::state::{AppState, Dialog, Edit, PendingAction};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// Whichever dialog `state.dialog` names, as a modal.
pub struct DialogHost {
    shared: Shared,
    /// Held by the dialog's content, so Enter, Escape and Tab reach it when
    /// no text field has the keyboard.
    focus: FocusHandle,
    /// The dialog the form below was built for, and the form.
    open: Option<(Dialog, Form)>,
    /// The form's text inputs, dropped with it.
    subscriptions: Vec<Subscription>,
}

/// What a dialog keeps between frames: the edits not yet applied. Everything
/// else is read from the workbook as it is drawn.
enum Form {
    /// Nothing held: the dialog shows the workbook and its buttons act on it.
    Plain,
    /// One field and what was wrong with it the last time OK was pressed.
    Field { input: Entity<TextInput>, error: Option<String> },
    /// A name and what it refers to.
    Name { name: Entity<TextInput>, refers: Entity<TextInput>, error: Option<String> },
    Find(Box<FindForm>),
    Function { search: Entity<TextInput>, chosen: Option<&'static str> },
    /// A dialog from its own file under `dialogs/`.
    Panel(Box<dyn Panel>),
}

/// A dialog that lives in its own file under `dialogs/`, so a work package
/// adds dialogs without touching this one.
///
/// A file registers a key and a builder in [`PANELS`]; `Dialog::Panel { key,
/// arg }` opens it, and the host builds it once, keeps it while it is open
/// (so what it holds is the dialog's half made edits), draws it with `shape`
/// every frame, and calls `confirm` for Enter and OK. Controls inside it
/// change it through [`panel_change`]; text fields come from
/// `DialogHost::input`, which wires Enter, Escape and Tab, and are listed by
/// `inputs` for Tab order. `dialogs/sort.rs` is the worked example.
pub trait Panel: Any {
    /// The dialog as it should look now.
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape;
    /// Enter, or the primary button. True closes the dialog; false keeps it
    /// up (say why inside it).
    fn confirm(&mut self, shared: &Shared, window: &mut Window, cx: &mut App) -> bool;
    /// The text fields, in the order Tab visits them.
    fn inputs(&self) -> Vec<Entity<TextInput>> {
        Vec::new()
    }
}

/// Builds a registered dialog as it opens: `arg` from `Dialog::Panel`, and
/// the host, for `DialogHost::input`.
pub type Builder = fn(usize, &mut DialogHost, &mut Window, &mut Context<'_, DialogHost>) -> Box<dyn Panel>;

/// Every dialog that lives in its own file, by key. One line per file.
const PANELS: [(&str, Builder); 10] = [
    (rules::KEY, rules::build),         // WP1
    (sort::KEY, sort::build),           // WP2
    (chart::KEY, chart::build),         // WP3
    (pivot::KEY, pivot::build),         // WP4
    (table::KEY, table::build),         // WP6
    (notes::KEY, notes::build),         // WP7
    (pagesetup::KEY, pagesetup::build), // WP8
    (protect::KEY, protect::build),     // WP9
    (names::KEY, names::build),         // WP10
    (paste::KEY, paste::build),         // WP12
];

/// A callback for a control inside a panel (a select's choice, a tick box)
/// that changes the open panel, of type `P`, and draws it again. Controls
/// that hand over no value are called with "".
pub fn panel_change<P: Panel>(
    cx: &mut Context<DialogHost>,
    change: impl Fn(&mut P, &str) + 'static,
) -> impl Fn(&str, &mut Window, &mut App) + 'static {
    let this = cx.entity().downgrade();
    move |value, _, cx| {
        let _ = this.update(cx, |this, cx| {
            if let Some((_, Form::Panel(panel))) = &mut this.open
                && let Some(panel) = (panel.as_mut() as &mut dyn Any).downcast_mut::<P>()
            {
                change(panel, value);
            }
            cx.notify();
        });
    }
}

/// What a registered dialog shows until its work package builds it: its
/// title and a way out.
pub struct Unbuilt(pub &'static str);

impl Panel for Unbuilt {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        Shape::new(self.0, 360.0, div()).foot(host.cancel_button(cx))
    }

    fn confirm(&mut self, _shared: &Shared, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }
}

struct FindForm {
    what: Entity<TextInput>,
    with: Option<Entity<TextInput>>,
    match_case: bool,
    whole_cell: bool,
    in_formulas: bool,
    /// What the last search found, said under the fields.
    note: Option<String>,
}

impl FindForm {
    fn options(&self) -> FindOptions {
        FindOptions {
            match_case: self.match_case,
            whole_cell: self.whole_cell,
            in_formulas: self.in_formulas,
            all_sheets: false,
        }
    }
}

/// Excel gives a column's width in characters of the default font, and a
/// character is seven pixels with five of padding. These turn one into the
/// other, the way Excel does, so a width typed here matches one typed there.
pub fn chars_to_px(chars: f32) -> f32 {
    (chars * 7.0 + 5.0).round()
}

pub fn px_to_chars(px: f32) -> f32 {
    (((px - 5.0) / 7.0).max(0.0) * 100.0).round() / 100.0
}

/// A row's height is given in points.
pub fn points_to_px(points: f32) -> f32 {
    (points * 96.0 / 72.0).round()
}

pub fn px_to_points(px: f32) -> f32 {
    (px * 72.0 / 96.0 * 4.0).round() / 4.0
}

impl DialogHost {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&shared.state, |this, state, cx| {
            // The workspace stops drawing the host the moment the dialog
            // closes, so render never sees that frame. The form is dropped
            // here instead, or opening the same dialog again would bring back
            // the edits that were cancelled.
            if state.read(cx).dialog.is_none() && this.open.is_some() {
                this.open = None;
                this.subscriptions.clear();
            }
            cx.notify();
        })
        .detach();
        Self { shared: shared.clone(), focus: cx.focus_handle(), open: None, subscriptions: Vec::new() }
    }

    fn state(&self) -> Entity<AppState> {
        self.shared.state.clone()
    }

    /// The handles the host was built with, for a panel.
    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// Close the dialog without doing anything, which is what the close
    /// button, a click on the scrim, Escape and every Cancel mean. The
    /// keyboard goes back to the sheet.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shared.state.edit(cx, |s| s.dialog = None);
        window.focus(&self.shared.grid_focus, cx);
    }

    /// A text field belonging to the current form. Escape in it closes the
    /// dialog, Enter runs the primary button, Tab moves on.
    pub fn input(&mut self, placeholder: &str, value: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let placeholder = placeholder.to_string();
        let value = value.into();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(placeholder, cx);
            input.set_text(value, cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &TextInputEvent, window, cx| match event {
            TextInputEvent::Submit | TextInputEvent::SubmitBack | TextInputEvent::SubmitEverywhere => {
                this.confirm(window, cx)
            }
            TextInputEvent::Cancel => this.dismiss(window, cx),
            TextInputEvent::Tab { back } => this.tab(*back, window, cx),
            TextInputEvent::Changed => cx.notify(),
            TextInputEvent::Leave(_) => {}
        });
        self.subscriptions.push(subscription);
        input
    }

    /// Build the form for a dialog that has just opened, filled in from the
    /// selection.
    fn build(&mut self, dialog: &Dialog, window: &mut Window, cx: &mut Context<Self>) -> Form {
        let (selection, sheet_name, width, height, code) = {
            let s = self.shared.state.read(cx);
            let active = s.active();
            let sheet = s.sheet_ref();
            (
                s.selection.current(),
                sheet.name.clone(),
                sheet.cols.size(active.col),
                sheet.rows.size(active.row),
                s.active_style().format_code().to_string(),
            )
        };
        match dialog {
            Dialog::Find { replace } => {
                let what = self.input("Find what", "", window, cx);
                let with = replace.then(|| self.input("Replace with", "", window, cx));
                Form::Find(Box::new(FindForm {
                    what,
                    with,
                    match_case: false,
                    whole_cell: false,
                    in_formulas: false,
                    note: None,
                }))
            }
            Dialog::GoTo => Form::Field { input: self.input("Reference, such as B12 or Sheet2!A1:C4", "", window, cx), error: None },
            Dialog::RenameSheet(index) => {
                let name = self.shared.state.read(cx).book.sheets().get(*index).map(|s| s.name.clone()).unwrap_or(sheet_name);
                Form::Field { input: self.input("Sheet name", name, window, cx), error: None }
            }
            Dialog::ColumnWidth => {
                Form::Field { input: self.input("Characters", format!("{}", px_to_chars(width)), window, cx), error: None }
            }
            Dialog::RowHeight => {
                Form::Field { input: self.input("Points", format!("{}", px_to_points(height)), window, cx), error: None }
            }
            Dialog::FormatCells => {
                let code = if code.is_empty() { "General".to_string() } else { code };
                Form::Field { input: self.input("Format code", code, window, cx), error: None }
            }
            Dialog::DefineName => {
                let refers = format!("={}!{}", quote_sheet(&sheet_name), crate::state::absolute(selection));
                Form::Name {
                    name: self.input("Name", "", window, cx),
                    refers: self.input("Refers to", refers, window, cx),
                    error: None,
                }
            }
            Dialog::InsertFunction => Form::Function { search: self.input("Search for a function", "", window, cx), chosen: None },
            Dialog::Panel { key, arg } => match PANELS.iter().find(|(k, _)| k == key) {
                Some((_, build)) => Form::Panel(build(*arg, self, window, cx)),
                None => Form::Plain,
            },
            _ => Form::Plain,
        }
    }

    /// The text fields of what is on screen, in the order they are laid out.
    fn tab_order(&self) -> Vec<Entity<TextInput>> {
        let Some((_, form)) = &self.open else { return Vec::new() };
        match form {
            Form::Field { input, .. } => vec![input.clone()],
            Form::Name { name, refers, .. } => vec![name.clone(), refers.clone()],
            Form::Find(f) => std::iter::once(f.what.clone()).chain(f.with.clone()).collect(),
            Form::Function { search, .. } => vec![search.clone()],
            Form::Panel(panel) => panel.inputs(),
            Form::Plain => Vec::new(),
        }
    }

    /// Tab and Shift+Tab: the next or previous field, wrapping, and never
    /// out of the dialog.
    fn tab(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.tab_order();
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|input| input.focus_handle(cx).is_focused(window));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(at), false) => (at + 1) % order.len(),
            (Some(at), true) => (at + order.len() - 1) % order.len(),
        };
        let handle = order[next].focus_handle(cx);
        window.focus(&handle, cx);
        order[next].update(cx, |input, cx| input.select_everything(cx));
    }

    /// What Enter means: the dialog's primary button. Dialogs whose primary
    /// button destroys something (replacing a file, installing) leave Enter
    /// alone, so a stray key is never the thing that answered.
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state();
        let Some((dialog, _)) = &self.open else { return };
        match dialog.clone() {
            Dialog::UnsavedChanges(action) => state.edit(cx, |s| s.save_then(action)),
            Dialog::Recover(found) => state.edit(cx, |s| s.recover(found)),
            Dialog::Find { .. } => self.find_next(cx),
            Dialog::GoTo => self.apply_go_to(window, cx),
            Dialog::RenameSheet(index) => self.apply_rename(index, window, cx),
            Dialog::ColumnWidth | Dialog::RowHeight => self.apply_size(window, cx),
            Dialog::FormatCells => self.apply_format(window, cx),
            Dialog::DefineName => self.apply_name(window, cx),
            Dialog::InsertFunction => self.apply_function(window, cx),
            Dialog::Panel { .. } => self.confirm_panel(window, cx),
            Dialog::ConfirmOverwrite { .. } | Dialog::UpdateAvailable => {}
            Dialog::Message { .. } => self.dismiss(window, cx),
        }
    }

    /// The text of the form's single field.
    fn field_text(&self, cx: &App) -> String {
        match &self.open {
            Some((_, Form::Field { input, .. })) => input.read(cx).text().trim().to_string(),
            _ => String::new(),
        }
    }

    /// Say what was wrong under the form's field, and keep the dialog up.
    fn refuse(&mut self, why: impl Into<String>, cx: &mut Context<Self>) {
        let why = why.into();
        match &mut self.open {
            Some((_, Form::Field { error, .. })) | Some((_, Form::Name { error, .. })) => *error = Some(why),
            _ => {}
        }
        cx.notify();
    }

    /// Change the form and redraw, from a control inside it.
    fn change(cx: &mut Context<Self>, change: impl Fn(&mut Form) + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some((_, form)) = &mut this.open {
                    change(form);
                }
                cx.notify();
            });
        }
    }
}

impl Render for DialogHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(dialog) = self.shared.state.read(cx).dialog.clone() else {
            // The workspace only mounts the host while a dialog is up; this
            // is the frame it closes on, and the form goes with it.
            self.open = None;
            self.subscriptions.clear();
            return div().into_any_element();
        };
        if self.open.as_ref().is_none_or(|(built_for, _)| *built_for != dialog) {
            self.subscriptions.clear();
            self.open = None;
            let form = self.build(&dialog, window, cx);
            self.open = Some((dialog.clone(), form));
            // The first field takes the keyboard, or the dialog itself when
            // it has none, so Enter and Escape answer it straight away.
            let first = self.tab_order().into_iter().next();
            let handle = first.as_ref().map(|input| input.focus_handle(cx)).unwrap_or_else(|| self.focus.clone());
            window.defer(cx, move |window, cx| {
                window.focus(&handle, cx);
                if let Some(input) = first {
                    input.update(cx, |input, cx| input.select_everything(cx));
                }
            });
        }

        let Some((built_for, mut form)) = self.open.take() else {
            return div().into_any_element();
        };
        let shape = self.shape(&built_for, &mut form, cx);
        self.open = Some((built_for, form));

        let shared = self.shared.clone();
        alterion_shell::dialogs::frame(
            shape,
            &self.focus,
            Answers { dismiss: Self::dismiss, confirm: Self::confirm, tab: Self::tab },
            move |window, cx| {
                shared.state.edit(cx, |s| s.dialog = None);
                window.focus(&shared.grid_focus, cx);
            },
            cx,
        )
    }
}

// ------------------------------------------------------------- the dialogs

impl DialogHost {
    fn shape(&mut self, dialog: &Dialog, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        match dialog {
            Dialog::UnsavedChanges(action) => self.unsaved_changes(action, cx),
            Dialog::Recover(found) => self.recover(found, cx),
            Dialog::UpdateAvailable => self.update_available(cx),
            Dialog::ConfirmOverwrite { path, beside } => self.confirm_overwrite(path, beside, cx),
            Dialog::Message { title, body } => self.message_box(title, body, cx),
            Dialog::Find { replace } => self.find(*replace, form, cx),
            Dialog::GoTo => self.go_to(form, cx),
            Dialog::RenameSheet(_) => self.one_field("Rename Sheet", "Sheet name", form, cx),
            Dialog::ColumnWidth => self.one_field("Column Width", "Column width (characters)", form, cx),
            Dialog::RowHeight => self.one_field("Row Height", "Row height (points)", form, cx),
            Dialog::FormatCells => self.format_cells(form, cx),
            Dialog::DefineName => self.define_name(form, cx),
            Dialog::InsertFunction => self.insert_function(form, cx),
            Dialog::Panel { .. } => match form {
                Form::Panel(panel) => panel.shape(self, cx),
                _ => Shape::new("", 360.0, div()).foot(self.cancel_button(cx)),
            },
        }
    }

    /// Enter or OK on a dialog from its own file: it decides, and closes
    /// when it says so.
    fn confirm_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((dialog, form)) = self.open.take() else { return };
        let Form::Panel(mut panel) = form else {
            self.open = Some((dialog, form));
            return;
        };
        let shared = self.shared.clone();
        let close = panel.confirm(&shared, window, cx);
        self.open = Some((dialog, Form::Panel(panel)));
        if close {
            self.dismiss(window, cx);
        }
    }

    /// Cancel, which every dialog with edits offers.
    pub fn cancel_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("dlg-cancel", "Cancel").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.dismiss(window, cx)))
    }

    /// The one button of a dialog that only shows things.
    fn close_button(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("dlg-close", label)
            .primary()
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.dismiss(window, cx)))
    }

    /// OK, which runs what Enter runs.
    pub fn ok_button(&self, label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("dlg-ok", label)
            .primary()
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.confirm(window, cx)))
    }

    // ---------------------------------------------------- message boxes

    fn message_box(&mut self, title: &str, body: &str, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let body = div()
            .flex()
            .gap(px(12.0))
            .items_start()
            .child(crate::icons::icon("warning", 28.0, cx).text_color(c.warn))
            .child(div().flex_1().line_height(px(18.0)).child(body.to_string()));
        Shape::new(title.to_string(), 470.0, body).foot(self.close_button("OK", cx))
    }
    /// Ask what to do with unsaved work before something throws it away.
    ///
    /// The wording names the workbook and what is about to happen, because the
    /// whole point of the question is that the answer is not recoverable:
    /// Don't Save cannot be undone once the workbook is gone.
    fn unsaved_changes(&mut self, action: &PendingAction, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let (name, saved_to) = {
            let s = self.shared.state.read(cx);
            (s.name(), s.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default())
        };
        let what = action.describe();
        let body = div()
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(crate::icons::icon("warning", 28.0, cx).text_color(c.contextual).flex_none())
            .child(
                div()
                    .flex_1()
                    .line_height(px(19.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).mb(px(4.0)).child(format!("Save changes to \"{name}\"?")))
                    .child(
                        div()
                            .text_color(c.ink_soft)
                            .text_size(px(12.0))
                            .child("Your changes will be lost if you continue without saving."),
                    )
                    // The path wraps, and may break inside a word, because a
                    // path is one long word: left to the ordinary rules it
                    // would run off the side of the dialog and take the
                    // buttons with it.
                    .when(!saved_to.is_empty(), |d| {
                        d.child(
                            div()
                                .text_color(c.ink_faint)
                                .text_size(px(11.0))
                                .mt(px(6.0))
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_normal()
                                .child(saved_to),
                        )
                    }),
            );
        // Each button owns its own copy, since a click handler outlives this
        // render.
        let (state, discard, save) = (self.state(), action.clone(), action.clone());
        let save_state = state.clone();
        Shape::new(aos_core::APP_NAME, 470.0, body)
            .foot(
                Button::new("unsaved-cancel", format!("Cancel {what}"))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.dismiss(window, cx))),
            )
            .foot(
                Button::new("unsaved-discard", "Don't Save")
                    .danger()
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.carry_out(discard.clone()))),
            )
            .foot(
                Button::new("unsaved-save", "Save")
                    .primary()
                    .on_click(move |_, _, cx| save_state.edit(cx, |s| s.save_then(save.clone()))),
            )
    }

    /// Offer back work left behind by a session that never finished.
    ///
    /// The offer is deliberately not automatic. Loading it without asking
    /// would replace whatever the user opened the application to look at, and
    /// a snapshot is not necessarily the version they want.
    fn recover(&mut self, found: &crate::recovery::Recovered, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let origin = found
            .origin
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "a workbook that was never saved".into());
        let body = div()
            .flex()
            .gap(px(14.0))
            .items_start()
            .child(crate::icons::icon("history", 28.0, cx).text_color(c.accent_bright).flex_none())
            .child(
                div()
                    .flex_1()
                    .line_height(px(19.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .mb(px(4.0))
                            .child(format!("\"{}\" was not saved before it closed.", found.name)),
                    )
                    .child(div().text_color(c.ink_soft).text_size(px(12.0)).child(
                        "A snapshot of it was kept. Opening it brings the changes back unsaved, so you choose where they go.",
                    ))
                    .child(div().text_color(c.ink_faint).text_size(px(11.0)).mt(px(6.0)).child(format!("From {origin}"))),
            );
        let (state, take, drop) = (self.state(), found.clone(), found.clone());
        let drop_state = state.clone();
        Shape::new("Recover unsaved work", 470.0, body)
            .foot(Button::new("recover-discard", "Discard").danger().on_click(move |_, _, cx| {
                crate::recovery::clear(&drop.snapshot);
                drop_state.edit(cx, |s| s.dialog = None);
            }))
            .foot(
                Button::new("recover-take", "Recover")
                    .primary()
                    .on_click(move |_, _, cx| state.edit(cx, |s| s.recover(take.clone()))),
            )
    }

    /// Saving would write over a file that is already there.
    ///
    /// Three answers rather than two. Replacing is what somebody usually
    /// means when they type a name that already exists, but not always, and
    /// the way out has to be as easy as the way through or people stop
    /// reading the question. The suggested name is worked out before the
    /// question is asked, so the button can say exactly what it will do
    /// rather than promising to pick something.
    fn confirm_overwrite(&mut self, path: &std::path::Path, beside: &std::path::Path, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let name_of = |p: &std::path::Path| {
            p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
        };
        let existing = name_of(path);
        let suggested = name_of(beside);
        let folder = path.parent().map(|dir| dir.display().to_string()).unwrap_or_default();
        // Only offered when a free name was actually found. A folder holding
        // every numbered name up to the bound is stranger than the question
        // itself, and a button that might not work is worse than one fewer.
        let can_keep_both = beside != path;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .line_height(px(18.0))
            .child(div().text_color(c.ink_soft).text_size(px(11.0)).child(format!("In {folder}.")))
            .child("Replacing it cannot be undone: the file on disk is gone, whatever is in this workbook.")
            .when(can_keep_both, |d| {
                d.child(div().text_color(c.ink_soft).text_size(px(11.0)).child(format!("Keeping both saves as {suggested}.")))
            });
        let mut shape = Shape::new(format!("{existing} already exists"), 460.0, body)
            .foot(self.cancel_button(cx))
            .spacer();
        if can_keep_both {
            let (state, beside) = (self.state(), beside.to_path_buf());
            shape = shape.foot(Button::new("overwrite-beside", format!("Save as {suggested}")).on_click(
                move |_, _, cx| {
                    state.edit(cx, |s| {
                        s.dialog = None;
                        s.save_workbook(beside.clone());
                    })
                },
            ));
        }
        let (state, path) = (self.state(), path.to_path_buf());
        shape.foot(Button::new("overwrite-replace", "Replace").danger().on_click(move |_, _, cx| {
            state.edit(cx, |s| {
                s.dialog = None;
                s.save_workbook(path.clone());
            })
        }))
    }

    // ----------------------------------------------------- one field

    /// A dialog that asks for one thing: a label, the field, and what was
    /// wrong last time.
    fn one_field(&mut self, title: &'static str, label: &'static str, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let Form::Field { input, error } = form else { return Shape::new(title, 360.0, div()) };
        let body = div()
            .child(form_row(label, c).child(grow(input.clone())))
            .when_some(error.clone(), |d, error| d.child(problem(error, c)));
        Shape::new(title, 400.0, body).foot(self.cancel_button(cx)).foot(self.ok_button("OK", cx))
    }

    fn apply_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.field_text(cx);
        let outcome = self.shared.state.edit(cx, |s| s.book.rename_sheet(index, &name));
        match outcome {
            Ok(()) => self.dismiss(window, cx),
            Err(why) => self.refuse(why, cx),
        }
    }

    /// Column Width and Row Height, which differ only in their unit.
    fn apply_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = matches!(self.open, Some((Dialog::RowHeight, _)));
        let typed = self.field_text(cx);
        let (limit, unit) = if rows { (409.0, "points") } else { (255.0, "characters") };
        match typed.parse::<f32>() {
            Ok(value) if (0.0..=limit).contains(&value) => {
                self.shared.state.edit(cx, |s| {
                    if rows {
                        s.set_row_height(points_to_px(value));
                    } else {
                        s.set_col_width(chars_to_px(value));
                    }
                });
                self.dismiss(window, cx);
            }
            _ => self.refuse(format!("Type a number of {unit} from 0 to {limit}."), cx),
        }
    }

    // ------------------------------------------------------------- Go To

    /// Go To: a reference or a name, and the names this workbook defines to
    /// pick from.
    fn go_to(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let Form::Field { input, error } = form else { return Shape::new("Go To", 420.0, div()) };
        let names: Vec<String> = self.shared.state.read(cx).book.names().iter().map(|n| n.name.clone()).collect();
        let list = names.into_iter().enumerate().map(|(index, name)| {
            let input = input.clone();
            div()
                .id(("goto-name", index))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(3.0))
                .hover(move |s| s.bg(c.hover))
                .child(name.clone())
                .on_click(move |_, _, cx| input.update(cx, |input, cx| input.set_text(name.clone(), cx)))
        });
        let body = div()
            .child(form_row("Reference", c).child(grow(input.clone())))
            .when_some(error.clone(), |d, error| d.child(problem(error, c)))
            .child(
                div()
                    .id("goto-names")
                    // A wheel turn that reaches the end of the list stops here.
                    // Passed on, it scrolled the dialog under its own title.
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .h(px(130.0))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .p(px(4.0))
                    .children(list),
            );
        Shape::new("Go To", 420.0, body).foot(self.cancel_button(cx)).foot(self.ok_button("OK", cx))
    }

    fn apply_go_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.field_text(cx);
        if self.shared.state.edit(cx, |s| s.go_to(&typed)) {
            self.dismiss(window, cx);
        } else {
            self.refuse("Reference isn't valid.", cx);
        }
    }

    // ------------------------------------------------------ Format Cells

    /// Format Cells, Number tab: the categories Excel lists, the code they
    /// stand for, and the active cell as it would look.
    fn format_cells(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let Form::Field { input, error } = form else { return Shape::new("Format Cells", 480.0, div()) };
        let code = input.read(cx).text().to_string();
        let sample = {
            let s = self.shared.state.read(cx);
            let value = s.book.value(s.sheet, s.active()).clone();
            aos_core::numfmt::format_value(&value, &code, s.book.date1904()).text
        };
        let categories = crate::ribbon::NUMBER_FORMATS.iter().enumerate().map(|(index, (name, preset))| {
            let chosen = *preset == code;
            let (input, preset) = (input.clone(), *preset);
            div()
                .id(("format-category", index))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(3.0))
                .when(chosen, |d| d.bg(c.accent_dim).text_color(c.accent_bright))
                .hover(move |s| s.bg(c.hover))
                .on_click(move |_, _, cx| input.update(cx, |input, cx| input.set_text(preset, cx)))
                .child(*name)
        });
        let body = div()
            .flex()
            .gap(px(14.0))
            .child(
                div()
                    .w(px(140.0))
                    .flex_none()
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .p(px(4.0))
                    .children(categories),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_color(c.ink_soft).mb(px(4.0)).child("Sample"))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .mb(px(12.0))
                            .border_1()
                            .border_color(c.line)
                            .rounded(px(3.0))
                            .bg(c.paper)
                            .min_h(px(28.0))
                            .child(sample),
                    )
                    .child(div().text_color(c.ink_soft).mb(px(4.0)).child("Type"))
                    .child(input.clone())
                    .when_some(error.clone(), |d, error| d.child(problem(error, c)))
                    .child(hint(
                        "Sections are separated by semicolons: positive; negative; zero; text. \
                         0 and # are digits, a comma groups thousands, % multiplies by 100, \
                         and d, m, y, h and s are parts of a date or time.",
                        c,
                    )),
            );
        Shape::new("Format Cells", 520.0, body).foot(self.cancel_button(cx)).foot(self.ok_button("OK", cx))
    }

    fn apply_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = self.field_text(cx);
        if code.is_empty() {
            self.refuse("Type a number format, or pick one from the list.", cx);
            return;
        }
        self.shared.state.edit(cx, |s| s.set_number_format(&code));
        self.dismiss(window, cx);
    }

    // ------------------------------------------------------- Define Name

    fn define_name(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let Form::Name { name, refers, error } = form else { return Shape::new("New Name", 460.0, div()) };
        let body = div()
            .child(form_row("Name", c).child(grow(name.clone())))
            .child(form_row("Refers to", c).child(grow(refers.clone())))
            .when_some(error.clone(), |d, error| d.child(problem(error, c)))
            .child(hint(
                "A name starts with a letter or an underscore, has no spaces, and is not a cell reference.",
                c,
            ));
        Shape::new("New Name", 460.0, body).foot(self.cancel_button(cx)).foot(self.ok_button("OK", cx))
    }

    fn apply_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Form::Name { name, refers, .. })) = &self.open else { return };
        let name = name.read(cx).text().trim().to_string();
        let refers = refers.read(cx).text().trim().trim_start_matches('=').to_string();
        let outcome = self.shared.state.edit(cx, |s| s.book.define_name(&name, &refers));
        match outcome {
            Ok(()) => self.dismiss(window, cx),
            Err(why) => self.refuse(why, cx),
        }
    }

    // --------------------------------------------------- Insert Function

    /// Insert Function: every function the engine has, narrowed by what is
    /// typed. Picking one starts a formula with it in the active cell.
    fn insert_function(&mut self, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let Form::Function { search, chosen } = form else { return Shape::new("Insert Function", 420.0, div()) };
        let typed = search.read(cx).text().trim().to_ascii_uppercase();
        let matching: Vec<&'static str> =
            aos_core::formula::FUNCTIONS.iter().copied().filter(|name| name.contains(typed.as_str())).collect();
        // What Enter picks: the one clicked, else the first that matches.
        if chosen.is_none_or(|name| !matching.contains(&name)) {
            *chosen = matching.first().copied();
        }
        let current = *chosen;
        let rows: Vec<AnyElement> = matching.into_iter().enumerate().map(|(index, name)| {
            let on = current == Some(name);
            let pick = Self::change(cx, move |form| {
                if let Form::Function { chosen, .. } = form {
                    *chosen = Some(name);
                }
            });
            div()
                .id(("function", index))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(3.0))
                .when(on, |d| d.bg(c.accent_dim).text_color(c.accent_bright))
                .hover(move |s| s.bg(c.hover))
                .on_click(move |event, window, cx| {
                    pick(window, cx);
                    if event.click_count() >= 2 {
                        window.dispatch_action(Box::new(ConfirmDialog), cx);
                    }
                })
                .child(name)
                .into_any_element()
        }).collect();
        let body = div()
            .on_action(cx.listener(|this, _: &ConfirmDialog, window, cx| this.confirm(window, cx)))
            .child(form_row("Search", c).child(grow(search.clone())))
            .child(
                div()
                    .id("function-list")
                    // A wheel turn that reaches the end of the list stops here.
                    // Passed on, it scrolled the dialog under its own title.
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .h(px(240.0))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .p(px(4.0))
                    .children(rows),
            );
        Shape::new("Insert Function", 420.0, body).foot(self.cancel_button(cx)).foot(self.ok_button("OK", cx))
    }

    fn apply_function(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Form::Function { chosen: Some(name), .. })) = &self.open else { return };
        let name = *name;
        self.dismiss(window, cx);
        crate::editing::begin(&self.shared, Some(format!("={name}(")), true, window, cx);
    }

    // -------------------------------------------------------------- Sort

    // ------------------------------------------------- Find and Replace

    fn find(&mut self, replace: bool, form: &mut Form, cx: &mut Context<Self>) -> Shape {
        let c = *cx.colours();
        let Form::Find(f) = form else { return Shape::new("Find", 460.0, div()) };
        let option = |id: &'static str, label: &'static str, on: bool, flip: fn(&mut FindForm), cx: &mut Context<Self>| {
            let toggle = Self::change(cx, move |form| {
                if let Form::Find(f) = form {
                    flip(f);
                }
            });
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(7.0))
                .py(px(2.0))
                .cursor_pointer()
                .on_click(move |_, window, cx| toggle(window, cx))
                .child(tick(on, c, cx))
                .child(label)
        };
        let body = div()
            .child(form_row("Find what", c).child(grow(f.what.clone())))
            .when_some(f.with.clone(), |d, with| d.child(form_row("Replace with", c).child(grow(with))))
            .child(option("find-case", "Match case", f.match_case, |f| f.match_case = !f.match_case, cx))
            .child(option("find-whole", "Match entire cell contents", f.whole_cell, |f| f.whole_cell = !f.whole_cell, cx))
            .child(option("find-formulas", "Look in formulas", f.in_formulas, |f| f.in_formulas = !f.in_formulas, cx))
            .when_some(f.note.clone(), |d, note| d.child(hint(note, c)));

        let mut shape = Shape::new(if replace { "Find and Replace" } else { "Find" }, 480.0, body);
        if replace {
            shape = shape
                .foot(Button::new("find-replace-all", "Replace All").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.replace_all(cx))))
                .foot(Button::new("find-replace", "Replace").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.replace_one(cx))));
        }
        shape
            .spacer()
            .foot(Button::new("find-next", "Find Next").primary().on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find_next(cx))))
            .foot(self.close_button("Close", cx))
    }

    /// The query, the replacement and the options, as the form holds them.
    fn find_query(&self, cx: &App) -> Option<(String, String, FindOptions)> {
        let Some((_, Form::Find(f))) = &self.open else { return None };
        let what = f.what.read(cx).text().to_string();
        let with = f.with.as_ref().map(|with| with.read(cx).text().to_string()).unwrap_or_default();
        Some((what, with, f.options()))
    }

    fn set_note(&mut self, note: String, cx: &mut Context<Self>) {
        if let Some((_, Form::Find(f))) = &mut self.open {
            f.note = Some(note);
        }
        cx.notify();
    }

    /// Select the next match after the active cell, by rows and wrapping, as
    /// Excel's Find Next does.
    fn find_next(&mut self, cx: &mut Context<Self>) {
        let Some((what, _, options)) = self.find_query(cx) else { return };
        if what.is_empty() {
            return;
        }
        let next = self.shared.state.edit(cx, |s| {
            let found = s.book.find(s.sheet, &what, &options);
            let active = s.active();
            let after = |cell: &CellRef| (cell.row, cell.col) > (active.row, active.col);
            let next = found
                .iter()
                .filter(|(sheet, _)| *sheet == s.sheet)
                .map(|(_, cell)| *cell)
                .find(after)
                .or_else(|| found.iter().find(|(sheet, _)| *sheet == s.sheet).map(|(_, cell)| *cell));
            if let Some(cell) = next {
                s.select_cell(cell);
            }
            (next, found.len())
        });
        let note = match next {
            (Some(cell), count) => format!("{} of {count} found.", cell.a1()),
            (None, _) => format!("Nothing was found for \"{what}\"."),
        };
        self.set_note(note, cx);
    }

    /// Replace in the active cell when it matches, then go on to the next.
    fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some((what, with, options)) = self.find_query(cx) else { return };
        if what.is_empty() {
            return;
        }
        let outcome = self.shared.state.edit(cx, |s| {
            let active = s.active();
            let found = s.book.find(s.sheet, &what, &options);
            if !found.iter().any(|(sheet, cell)| *sheet == s.sheet && *cell == active) {
                return Ok(false);
            }
            let before = s.book.input_text(s.sheet, active);
            let after = replace_text(&before, &what, &with, options.match_case, options.whole_cell);
            s.book.set_input(s.sheet, active, &after).map(|()| true)
        });
        match outcome {
            Ok(_) => self.find_next(cx),
            Err(why) => self.set_note(why, cx),
        }
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some((what, with, options)) = self.find_query(cx) else { return };
        if what.is_empty() {
            return;
        }
        let count = self.shared.state.edit(cx, |s| s.book.replace_all(s.sheet, &what, &with, &options));
        let note = match count {
            0 => format!("Nothing was found for \"{what}\"."),
            1 => "All done. 1 replacement was made.".to_string(),
            n => format!("All done. {n} replacements were made."),
        };
        self.set_note(note, cx);
    }
    /// A newer release, and what this copy is allowed to do about it.
    ///
    /// The refusals are the interesting part. A copy a package manager
    /// installed is told the new version exists and told the command that
    /// fetches it, rather than being given a button that would write over
    /// files pacman owns and leave the next system upgrade to clean up after
    /// it. A workbook with unsaved changes stops the install too: it replaces the
    /// running program, and work that only exists in this window would go
    /// with it.
    fn update_available(&mut self, cx: &mut Context<Self>) -> Shape {
        use alterion_shell::updates::Installed;
        let c = *cx.colours();
        let mono = cx.theme().mono.clone();
        let (found, message, working, ready, blocked) = {
            let s = self.shared.state.read(cx);
            (s.update_found.clone(), s.update_message.clone(), s.updating, s.update_ready.clone(), s.update_blocked())
        };
        let why = |text: String| div().mt(px(12.0)).text_size(px(11.0)).line_height(px(16.5)).text_color(c.ink_soft).child(text);

        let mut body = div();
        match (&found, &ready) {
            (_, Some(Installed::Downloaded { installer, .. })) => {
                body = body
                    .child(
                        hint(
                            "The installer has been downloaded and checked against the checksum published with it. \
                             Installing closes this application, which is what frees its files to be replaced, and \
                             starts the new version when it is done.",
                            c,
                        )
                        .mt(px(0.0)),
                    )
                    .child(sync_row("Installer", installer.display().to_string(), Some(c.accent), Some(mono.clone()), c));
                // Closing is no longer something to walk through a wizard
                // first: this window goes the moment the button is pressed,
                // so anything unsaved has to be said before it rather than
                // after.
                if let Some(blocked) = &blocked {
                    body = body.child(why(blocked.clone()));
                }
            }
            (Some(found), _) => {
                body = body
                    .child(sync_row("Installed", crate::identity::IDENTITY.version.to_string(), None, None, c))
                    .child(sync_row("Available", found.version.to_string(), Some(c.accent_bright), None, c));
                if let Some(artefact) = &found.artefact {
                    body = body.child(sync_row("Download", artefact.name.clone(), Some(c.accent), Some(mono.clone()), c));
                }
                body = body.child(sync_row("Release page", found.page.to_string(), Some(c.accent), Some(mono.clone()), c));
                body = match &blocked {
                    Some(blocked) => body.child(why(blocked.clone())),
                    None => body.child(hint(
                        "The download is checked against the checksum published beside it, and refused if it does not \
                         match. The current version is kept, so a new one that will not start can be put back.",
                        c,
                    )),
                };
            }
            (None, _) => {
                body = body.child(
                    hint(
                        message
                            .clone()
                            .unwrap_or_else(|| format!("Version {} is the newest there is.", crate::identity::IDENTITY.version)),
                        c,
                    )
                    .mt(px(0.0)),
                );
            }
        }
        if working {
            body = body.child(hint("Fetching and checking the new version...", c));
        } else if let Some(message) = message.clone().filter(|_| found.is_some()) {
            body = body.child(why(message));
        }

        let state = self.state();
        let ask_state = state.clone();
        let mut shape = Shape::new("Update", 500.0, body)
            .foot(
                Button::new("update-check", "Check again")
                    .disabled(working)
                    .on_click(move |_, _, cx| crate::updates::ask_in_background(&ask_state, cx)),
            )
            .spacer();
        if let Some(Installed::Downloaded { installer, sha256 }) = ready {
            let run_state = state.clone();
            shape = shape.foot(
                Button::new("update-install", "Install and restart")
                    .primary()
                    .disabled(blocked.is_some() || working)
                    .on_click(move |_, _, cx| match alterion_shell::updates::run_installer(&installer, &sha256) {
                        Ok(()) => run_state.edit(cx, |s| s.quit_requested = true),
                        // Refusing to run it is the point of checking, so say
                        // so rather than closing on a failure.
                        Err(why) => run_state.edit(cx, |s| s.update_message = Some(why)),
                    }),
            );
        } else if found.as_ref().is_some_and(|found| found.installable()) {
            let install_state = state.clone();
            shape = shape.foot(
                Button::new("update-install", "Install it")
                    .primary()
                    .disabled(blocked.is_some() || working)
                    .on_click(move |_, _, cx| crate::updates::install_in_background(&install_state, cx)),
            );
        }
        // Offered for any release that was found, including one this copy
        // will not install itself: somebody told to run a package manager
        // command is exactly the person who may want to be left alone about
        // this version and told about the next.
        if found.is_some() {
            let skip_state = state.clone();
            shape = shape.foot(
                Button::new("update-skip", "Skip this version")
                    .disabled(working)
                    .tooltip("This version is never offered again. Later versions still are.")
                    .on_click(move |_, _, cx| {
                        skip_state.edit(cx, |writer| {
                            writer.skip_the_found_version();
                            writer.dialog = None;
                        })
                    }),
            );
        }
        // What closing the dialog has always meant, said out loud. Leaving it
        // as a dismissal makes "ask me again" the one answer of the three with
        // no button, which reads as though it were not an answer at all.
        shape.foot(
            Button::new("update-close", if found.is_some() { "Not now" } else { "Close" })
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.dismiss(window, cx))),
        )
    }
}

// ------------------------------------------------------------- helpers

gpui::actions!(dialogs, [ConfirmDialog]);

/// A sheet name as a reference writes it: quoted when it has anything but
/// letters, digits and underscores, with its own quotes doubled.
fn quote_sheet(name: &str) -> String {
    if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

/// Replace `what` with `with` in one cell's text, as Replace does it: every
/// occurrence, or the whole text when only whole cells match.
fn replace_text(text: &str, what: &str, with: &str, match_case: bool, whole_cell: bool) -> String {
    if whole_cell {
        return with.to_string();
    }
    if match_case {
        return text.replace(what, with);
    }
    // Case blind, but the parts of the text that are not replaced keep their
    // own case. Found in the lowered text, cut from the original, which is
    // safe because lowering ASCII and most letters keeps byte offsets; where
    // it would not, the text is replaced as it is.
    let lower = text.to_lowercase();
    let needle = what.to_lowercase();
    if lower.len() != text.len() || needle.is_empty() {
        return text.replace(what, with);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find(&needle) {
        out.push_str(&text[at..at + found]);
        out.push_str(with);
        at += found + needle.len();
    }
    out.push_str(&text[at..]);
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dialog_file_has_a_key_of_its_own() {
        let mut keys: Vec<&str> = PANELS.iter().map(|(key, _)| *key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), PANELS.len());
    }

    #[test]
    fn widths_and_heights_go_both_ways_as_excel_counts_them() {
        // Excel's default column is 8.43 characters, 64 pixels.
        assert_eq!(chars_to_px(8.43), 64.0);
        assert_eq!(px_to_chars(64.0), 8.43);
        // And its default row is 15 points, 20 pixels.
        assert_eq!(points_to_px(15.0), 20.0);
        assert_eq!(px_to_points(20.0), 15.0);
    }

    #[test]
    fn a_sheet_name_is_quoted_only_when_it_has_to_be() {
        assert_eq!(quote_sheet("Sheet1"), "Sheet1");
        assert_eq!(quote_sheet("Q1 Sales"), "'Q1 Sales'");
        assert_eq!(quote_sheet("Bob's"), "'Bob''s'");
    }

    #[test]
    fn replace_keeps_the_case_of_what_it_does_not_touch() {
        assert_eq!(replace_text("Apple pie and APPLE", "apple", "pear", false, false), "pear pie and pear");
        assert_eq!(replace_text("Apple apple", "apple", "pear", true, false), "Apple pear");
        assert_eq!(replace_text("Apple", "apple", "pear", false, true), "pear");
    }
}
