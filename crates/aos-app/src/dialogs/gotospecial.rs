//! Go To Special (Home > Find & Select): pick a kind of cell, and OK selects
//! every such cell in the selection, or on the whole sheet when one cell is
//! selected.

use alterion_shell::dialogs::{Shape, hint, problem};
use gpui::{App, Context, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::state::{Edit, Special};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "gotospecial";

pub fn build(_arg: usize, _host: &mut DialogHost, _window: &mut Window, _cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    Box::new(SpecialPanel { kind: Special::Constants, error: None })
}

struct SpecialPanel {
    kind: Special,
    error: Option<String>,
}

impl Panel for SpecialPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let mut list = div().flex().flex_col().gap(px(2.0));
        for (i, (kind, label)) in Special::ALL.iter().enumerate() {
            let kind = *kind;
            let on = kind == self.kind;
            let pick = panel_change(cx, move |panel: &mut SpecialPanel, _| {
                panel.kind = kind;
                panel.error = None;
            });
            list = list.child(
                div()
                    .id(("special", i))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(24.0))
                    .px(px(6.0))
                    .rounded(px(3.0))
                    .cursor_pointer()
                    .when(on, |d| d.bg(c.accent_dim).text_color(c.accent_bright))
                    .hover(move |s| s.bg(c.hover))
                    .child(div().w(px(10.0)).child(if on { "\u{25CF}" } else { "\u{25CB}" }))
                    .child(*label)
                    .on_click(move |_, window, cx| pick("", window, cx)),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .child(list)
            .children(self.error.clone().map(|e| problem(e, c)))
            .child(hint("Searches the selection, or the whole sheet when a single cell is selected.", c));
        Shape::new("Go To Special", 360.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let kind = self.kind;
        let found = shared.state.edit(cx, |s| s.go_to_special(kind));
        if !found {
            self.error = Some("No cells were found.".into());
        }
        found
    }
}
