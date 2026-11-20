//! Data > Subtotal: at each change in a column, total some others with a
//! SUBTOTAL function, and outline the list.

use alterion_shell::dialogs::{Shape, form_row, hint, problem, tick};
use aos_core::Range;
use aos_core::outline::SUBTOTAL_FUNCTIONS;
use gpui::{App, Context, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::{Choice, Select};
use crate::state::Edit;
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "subtotal";

pub fn build(_arg: usize, host: &mut DialogHost, _window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (range, names) = {
        let s = host.shared().state.read(cx);
        let current = s.selection.current();
        let range = if current.area() > 1 { current } else { crate::state::current_region(s.sheet_ref(), s.active()) };
        let names: Vec<String> = (range.start.col..=range.end.col)
            .map(|c| {
                let t = s.book.view(s.sheet, aos_core::CellRef::new(range.start.row, c)).text.to_string();
                if t.trim().is_empty() { format!("Column {}", aos_core::col_name(c)) } else { t }
            })
            .collect();
        (range, names)
    };
    let mut totals = vec![false; names.len()];
    if let Some(last) = totals.last_mut() {
        *last = true;
    }
    Box::new(SubtotalPanel { range, names, by: 0, func: 9, totals, error: None })
}

struct SubtotalPanel {
    range: Range,
    names: Vec<String>,
    by: usize,
    func: u8,
    totals: Vec<bool>,
    error: Option<String>,
}

impl Panel for SubtotalPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let by = Select::new("subtotal-by", self.names.get(self.by).cloned().unwrap_or_default(), self.names.iter().map(|n| Choice::plain(n.as_str())).collect())
            .width(220.0)
            .on_change(panel_change(cx, |p: &mut SubtotalPanel, v| {
                if let Some(i) = p.names.iter().position(|n| n == v) {
                    p.by = i;
                }
            }));
        let fname = SUBTOTAL_FUNCTIONS.iter().find(|(_, n)| *n == self.func).map_or("Sum", |(name, _)| *name);
        let func = Select::new("subtotal-func", fname, SUBTOTAL_FUNCTIONS.iter().map(|(n, _)| Choice::plain(*n)).collect())
            .width(220.0)
            .on_change(panel_change(cx, |p: &mut SubtotalPanel, v| {
                if let Some((_, n)) = SUBTOTAL_FUNCTIONS.iter().find(|(name, _)| *name == v) {
                    p.func = *n;
                }
            }));
        let mut list = div().flex().flex_col();
        for (i, name) in self.names.iter().enumerate().take(40) {
            let flip = panel_change(cx, move |p: &mut SubtotalPanel, _| p.totals[i] = !p.totals[i]);
            list = list.child(
                div()
                    .id(("subtotal-col", i))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(22.0))
                    .cursor_pointer()
                    .child(tick(self.totals[i], c, cx))
                    .child(name.clone())
                    .on_click(move |_, window, cx| flip("", window, cx)),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .child(form_row("At each change in", c).child(by))
            .child(form_row("Use function", c).child(func))
            .child(div().mt(px(6.0)).mb(px(4.0)).text_color(c.ink_soft).child("Add subtotal to"))
            .child(list)
            .children(self.error.clone().map(|e| problem(e, c)))
            .child(hint(format!("Of {}. Sort the list by that column first, so equal values sit together.", self.range.a1()), c));
        Shape::new("Subtotal", 420.0, body).spacer().foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let cols: Vec<u32> = self.totals.iter().enumerate().filter(|(_, on)| **on).map(|(i, _)| i as u32).collect();
        let (range, by, func) = (self.range, self.by as u32, self.func);
        let outcome = shared.state.edit(cx, |s| {
            if !s.allowed(aos_core::protect::Act::Never) {
                return Ok(0);
            }
            let sheet = s.sheet;
            s.apply(|b| b.subtotal(sheet, range, by, func, &cols))
        });
        match outcome {
            Ok(_) => true,
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }
}
