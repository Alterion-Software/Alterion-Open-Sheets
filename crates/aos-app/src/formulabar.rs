//! The formula bar: the name box, the function button, and the text of the
//! active cell.
//!
//! ```text
//!   [ B7        v ]  x  v  fx | =SUM(B2:B6)                            |
//!    name box        cancel    the same text as the editor over the cell
//!                    enter
//! ```
//!
//! The name box shows where the active cell is. Typing a reference or a name
//! into it and pressing Enter goes there; typing a name that is not one yet
//! gives the selection that name, which is how Excel defines a name in one
//! step.

use gpui::{Context, Entity, MouseButton, Render, Window, div, prelude::*, px};

use crate::controls::{TextInput, TextInputEvent, Tooltip};
use crate::state::{AppState, Dialog, Edit, Step};
use crate::theme::{ActiveTheme, text};
use crate::workspace::Shared;

pub struct FormulaBar {
    shared: Shared,
    name_box: Entity<TextInput>,
}

impl FormulaBar {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_box = cx.new(|cx| TextInput::new("", cx));
        cx.subscribe_in(&name_box, window, |this, _, event, window, cx| this.name_event(*event, window, cx))
            .detach();
        cx.observe(&shared.state, |this, _, cx| this.follow(cx)).detach();
        let this = Self { shared: shared.clone(), name_box };
        this.follow(cx);
        this
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    /// The name box and the bar follow the selection while nobody is typing in
    /// either.
    fn follow(&self, cx: &mut Context<Self>) {
        let label = {
            let s = self.state().read(cx);
            s.active().a1()
        };
        if self.name_box.read(cx).text() != label {
            self.name_box.update(cx, |input, cx| input.set_text(label, cx));
        }
        crate::editing::show_active(&self.shared, cx);
        cx.notify();
    }

    fn name_event(&mut self, event: TextInputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TextInputEvent::Submit => {
                let typed = self.name_box.read(cx).text().trim().to_string();
                if !typed.is_empty() {
                    self.state().edit(cx, |s| {
                        if s.go_to(&typed) {
                            return;
                        }
                        match s.define_name(&typed) {
                            Ok(()) => s.note(format!("Named the selection {typed}")),
                            Err(why) => {
                                s.dialog = Some(Dialog::Message { title: "Name Box".into(), body: why })
                            }
                        }
                    });
                }
                window.focus(&self.shared.grid_focus, cx);
                self.follow(cx);
            }
            TextInputEvent::Cancel => {
                window.focus(&self.shared.grid_focus, cx);
                self.follow(cx);
            }
            _ => {}
        }
    }
}

impl Render for FormulaBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let editing = self.state().read(cx).editing.is_some();
        let shared = self.shared.clone();
        let cancel = self.shared.clone();
        let enter = self.shared.clone();
        let function = self.state().clone();
        let bar = self.shared.clone();

        let mark = |id: &'static str, glyph: &'static str, tip: &'static str| {
            div()
                .id(id)
                .w(px(22.0))
                .h(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.0))
                .text_color(c.ink_soft)
                .hover(move |s| s.bg(c.hover).text_color(c.ink))
                .tooltip(Tooltip::text(tip))
                .child(glyph)
        };

        div()
            .flex_none()
            .h(px(30.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(px(6.0))
            .bg(c.surface)
            .border_b_1()
            .border_color(c.line)
            .text_size(px(text::BODY))
            .child(div().w(px(110.0)).flex_none().child(self.name_box.clone()))
            .child(div().w(px(1.0)).h(px(18.0)).bg(c.line).mx(px(2.0)))
            .when(editing, |row| {
                row.child(mark("bar-cancel", "\u{2715}", "Cancel").on_click(move |_, window, cx| {
                    crate::editing::cancel(&cancel, window, cx)
                }))
                .child(mark("bar-enter", "\u{2713}", "Enter").on_click(move |_, window, cx| {
                    crate::editing::commit(&enter, Step::Stay, window, cx);
                }))
            })
            .child(
                mark("bar-function", "fx", "Insert Function (Shift+F3)")
                    .italic()
                    .on_click(move |_, _, cx| function.edit(cx, |s| s.dialog = Some(Dialog::InsertFunction))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| crate::editing::begin_in_bar(&bar, cx))
                    .child(shared.bar_input.clone()),
            )
    }
}
