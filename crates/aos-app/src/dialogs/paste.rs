//! Paste Special: what of the copy to paste, an operation with what is
//! there, Skip blanks and Transpose, and Paste Link, laid out as Excel's
//! dialog is. The paste itself is `clipboard::paste_special`.
//!
//! Owned by WP12.

use alterion_shell::dialogs::{Shape, tick};
use aos_core::paste::{Operation, Paste, PasteSpecial};
use gpui::{App, ClickEvent, Context, Div, ElementId, Stateful, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::Button;
use crate::state::Edit;
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "paste";

/// The dialog, as it opens: All, no operation.
pub fn build(_arg: usize, _host: &mut DialogHost, _window: &mut Window, _cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    Box::new(PastePanel { how: PasteSpecial::default() })
}

struct PastePanel {
    how: PasteSpecial,
}

/// One choice of a group: a round button and its label.
fn radio(id: impl Into<ElementId>, label: &'static str, on: bool, enabled: bool, c: Colours) -> Stateful<Div> {
    let dot = div()
        .size(px(12.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(if on { c.accent } else { c.ink_faint })
        .when(on, |d| d.child(div().size(px(6.0)).rounded_full().bg(c.accent)));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(7.0))
        .h(px(22.0))
        .whitespace_nowrap()
        .when(enabled, |d| d.cursor_pointer())
        .when(!enabled, |d| d.opacity(0.4))
        .child(dot)
        .child(label)
}

/// A group's heading.
fn heading(text: &'static str, c: Colours) -> Div {
    div().mt(px(6.0)).mb(px(2.0)).text_color(c.ink_soft).child(text)
}

/// Choices laid out in two columns, read down, as Excel lays them.
fn two_columns(items: Vec<Stateful<Div>>) -> Div {
    let half = items.len().div_ceil(2);
    let mut left = div().flex().flex_col().flex_1();
    let mut right = div().flex().flex_col().flex_1();
    for (i, item) in items.into_iter().enumerate() {
        if i < half {
            left = left.child(item);
        } else {
            right = right.child(item);
        }
    }
    div().flex().gap(px(16.0)).child(left).child(right)
}

impl Panel for PastePanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let pastes = Paste::DIALOG
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let choose = panel_change(cx, move |panel: &mut PastePanel, _| panel.how.paste = p);
                radio(("paste-what", i), p.label(), self.how.paste == p, true, c).on_click(move |_, window, cx| choose("", window, cx))
            })
            .collect();
        // An operation needs contents to work on.
        let counts = self.how.paste.takes_contents();
        let operations = Operation::ALL
            .iter()
            .enumerate()
            .map(|(i, &op)| {
                let choose = panel_change(cx, move |panel: &mut PastePanel, _| panel.how.operation = op);
                radio(("paste-op", i), op.label(), self.how.operation == op, counts, c).when(counts, |d| {
                    d.on_click(move |_, window, cx| choose("", window, cx))
                })
            })
            .collect();
        let flag = |id: &'static str, label: &'static str, ticked: Div| {
            div().id(id).flex().items_center().gap(px(7.0)).h(px(22.0)).cursor_pointer().child(ticked).child(label)
        };
        let toggle_skip = panel_change(cx, |panel: &mut PastePanel, _| panel.how.skip_blanks = !panel.how.skip_blanks);
        let skip = flag("paste-skip", "Skip blanks", tick(self.how.skip_blanks, c, cx))
            .on_click(move |_, window, cx| toggle_skip("", window, cx));
        let toggle_transpose = panel_change(cx, |panel: &mut PastePanel, _| panel.how.transpose = !panel.how.transpose);
        let transpose = flag("paste-transpose", "Transpose", tick(self.how.transpose, c, cx))
            .on_click(move |_, window, cx| toggle_transpose("", window, cx));
        let body = div()
            .flex()
            .flex_col()
            .child(heading("Paste", c))
            .child(two_columns(pastes))
            .child(heading("Operation", c))
            .child(two_columns(operations))
            .child(div().mt(px(8.0)).flex().gap(px(16.0)).child(div().flex_1().child(skip)).child(div().flex_1().child(transpose)));
        let shared = host.shared().clone();
        let link = Button::new("paste-link", "Paste Link")
            .disabled(!crate::clipboard::can_link(shared.state.read(cx)))
            .on_click(move |_: &ClickEvent, window, cx| {
                crate::clipboard::paste_link(&shared, cx);
                shared.state.edit(cx, |s| s.dialog = None);
                window.focus(&shared.grid_focus, cx);
            });
        Shape::new("Paste Special", 470.0, body).foot(link).spacer().foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let how = self.how;
        // Closed first, so the paste lands on the sheet with the keyboard.
        shared.state.edit(cx, |s| s.dialog = None);
        crate::clipboard::paste_special(shared, how, cx);
        true
    }
}
