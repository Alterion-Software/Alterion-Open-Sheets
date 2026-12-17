//! Data > What-If Analysis > Goal Seek: set a formula cell to a value by
//! changing one of its inputs.

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem};
use aos_core::CellRef;
use gpui::{App, Context, Entity, Window, div, prelude::*};

use super::{DialogHost, Panel};
use crate::controls::TextInput;
use crate::state::Edit;
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "goalseek";

pub fn build(_arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let active = host.shared().state.read(cx).active().a1();
    Box::new(SeekPanel {
        set: host.input("B5", active, window, cx),
        to: host.input("0", "", window, cx),
        changing: host.input("B1", "", window, cx),
        error: None,
    })
}

struct SeekPanel {
    set: Entity<TextInput>,
    to: Entity<TextInput>,
    changing: Entity<TextInput>,
    error: Option<String>,
}

fn cell(field: &str, text: &str) -> Result<CellRef, String> {
    let t = text.trim().trim_start_matches('=').replace('$', "");
    let t = t.rsplit('!').next().unwrap_or_default();
    CellRef::parse(t).ok_or_else(|| format!("{field} needs a cell, such as B5."))
}

impl Panel for SeekPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let body = div()
            .flex()
            .flex_col()
            .child(form_row("Set cell", c).child(grow(self.set.clone())))
            .child(form_row("To value", c).child(grow(self.to.clone())))
            .child(form_row("By changing cell", c).child(grow(self.changing.clone())))
            .children(self.error.clone().map(|e| problem(e, c)))
            .child(hint("The set cell holds a formula that depends, directly or not, on the cell to change.", c));
        Shape::new("Goal Seek", 400.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let read = |e: &Entity<TextInput>| e.read(cx).text().to_string();
        let parsed = (|| -> Result<(CellRef, f64, CellRef), String> {
            let set = cell("Set cell", &read(&self.set))?;
            let to: f64 = read(&self.to).trim().parse().map_err(|_| "To value needs a number.".to_string())?;
            let changing = cell("By changing cell", &read(&self.changing))?;
            Ok((set, to, changing))
        })();
        let (set, to, changing) = match parsed {
            Ok(p) => p,
            Err(why) => {
                self.error = Some(why);
                return false;
            }
        };
        let outcome = shared.state.edit(cx, |s| {
            if !s.allowed(aos_core::protect::Act::Contents(&[aos_core::Range::cell(changing)])) {
                return Err(String::new());
            }
            let sheet = s.sheet;
            s.apply(|b| b.goal_seek(sheet, set, to, changing))
        });
        match outcome {
            Ok(seek) => {
                let message = if seek.found {
                    format!("Goal Seek found a solution: {} gives {}.", changing.a1(), seek.input)
                } else {
                    format!("Goal Seek may not have found a solution. The closest is {} = {}, giving {}.", changing.a1(), seek.input, seek.result)
                };
                shared.state.edit(cx, |s| s.note(message));
                true
            }
            Err(why) if why.is_empty() => true,
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.set.clone(), self.to.clone(), self.changing.clone()]
    }
}
