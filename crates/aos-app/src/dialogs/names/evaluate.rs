//! Evaluate Formula: the active cell's formula worked out a part at a time,
//! the next part underlined. Step In opens the formula of a cell the next
//! part refers to; Step Out comes back with its value.

use alterion_shell::dialogs::{Shape, hint};
use aos_core::{CellRef, Range};
use gpui::{App, Context, Window, div, prelude::*, px};

use super::absolute_ref;
use crate::audit::evaluate::{BookEval, Evaluate, Evaluation, literal};
use crate::controls::Button;
use crate::dialogs::{DialogHost, Panel, panel_change};
use crate::state::{AppState, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// One formula on the stack: the cell's, or one stepped into.
#[derive(Clone)]
struct Level {
    sheet: usize,
    cell: CellRef,
    label: String,
    formula: String,
    eval: Evaluation,
}

impl Level {
    fn of(s: &AppState, sheet: usize, cell: CellRef) -> Option<Self> {
        let formula = format!("={}", s.book.sheets().get(sheet)?.get(cell)?.formula.as_ref()?);
        let label = absolute_ref(&s.book.sheets()[sheet].name, Range::cell(cell));
        Some(Level { sheet, cell, label, eval: Evaluation::new(&formula), formula })
    }
}

/// What the evaluator said, carried into a click handler.
struct Fixed(Option<String>);

impl Evaluate for Fixed {
    fn eval(&self, _src: &str) -> Option<String> {
        self.0.clone()
    }
}

pub fn build(host: &mut DialogHost, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let shared = host.shared().clone();
    let first = {
        let s = shared.state.read(cx);
        Level::of(s, s.sheet, s.active())
    };
    Box::new(EvaluatePanel { shared, stack: first.into_iter().collect() })
}

struct EvaluatePanel {
    shared: Shared,
    stack: Vec<Level>,
}

/// The value of the next part of the top level, as the workbook gives it.
fn next_value(s: &AppState, level: &Level) -> Option<String> {
    let src = level.eval.next_source()?;
    BookEval { book: &s.book, sheet: level.sheet, cell: level.cell }.eval(src)
}

/// The cell the next part names, when it is one cell holding a formula.
fn step_in_target(s: &AppState, level: &Level) -> Option<Level> {
    let src = level.eval.next_source()?;
    let refs = aos_core::formula::references(src);
    let [(span, sheet, range)] = refs.as_slice() else { return None };
    if *span != (0..src.len()) || range.start != range.end {
        return None;
    }
    let sheet = match sheet {
        Some(name) => s.book.sheet_index(name)?,
        None => level.sheet,
    };
    Level::of(s, sheet, range.start)
}

impl EvaluatePanel {
    fn step(&mut self, s: &AppState) {
        let Some(top) = self.stack.last_mut() else { return };
        if top.eval.done() {
            top.eval = Evaluation::new(&top.formula);
            return;
        }
        let value = next_value(s, top);
        top.eval.step(&Fixed(value));
    }
}

impl Panel for EvaluatePanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let Some(top) = self.stack.last() else {
            let body = hint("The active cell does not contain a formula.", c);
            return Shape::new("Evaluate Formula", 420.0, body).foot(host.cancel_button(cx));
        };
        let (value, into, back) = {
            let s = self.shared.state.read(cx);
            let value = next_value(s, top);
            let into = step_in_target(s, top);
            // Step Out comes back with the inner formula's value.
            let back = (self.stack.len() > 1).then(|| literal(s.book.value(top.sheet, top.cell), s.book.date1904()));
            (value, into, back)
        };
        let mut body = div().flex().flex_col().gap(px(8.0));
        for level in &self.stack {
            let (text, mark) = level.eval.shown();
            let line = match mark {
                Some(m) => div()
                    .flex()
                    .flex_wrap()
                    .child(div().whitespace_nowrap().child(text[..m.start].to_string()))
                    .child(div().whitespace_nowrap().border_b_1().border_color(c.ink).font_weight(gpui::FontWeight::SEMIBOLD).child(text[m.clone()].to_string()))
                    .child(div().whitespace_nowrap().child(text[m.end..].to_string())),
                None => div().child(level.eval.result().map(str::to_string).unwrap_or(text)),
            };
            body = body.child(
                div()
                    .child(div().text_color(c.ink_soft).mb(px(2.0)).child(format!("Reference: {}", level.label)))
                    .child(
                        div()
                            .p(px(8.0))
                            .min_h(px(36.0))
                            .border_1()
                            .border_color(c.line)
                            .rounded(px(3.0))
                            .bg(c.paper)
                            .font_family(cx.theme().mono.clone())
                            .child(line),
                    ),
            );
        }
        body = body.child(hint(
            "To show the result of the underlined expression, click Evaluate. The most recent result appears in bold.",
            c,
        ));
        let done = top.eval.done();
        let can_in = !done && into.is_some();
        let step_in = panel_change(cx, move |p: &mut EvaluatePanel, _| {
            if let Some(level) = into.clone() {
                p.stack.push(level);
            }
        });
        let step_out = panel_change(cx, move |p: &mut EvaluatePanel, _| {
            if p.stack.len() > 1 {
                p.stack.pop();
                if let (Some(top), Some(v)) = (p.stack.last_mut(), back.clone()) {
                    top.eval.supply(v);
                }
            }
        });
        let fixed = value;
        let evaluate = panel_change(cx, move |p: &mut EvaluatePanel, _| {
            if let Some(top) = p.stack.last_mut() {
                if top.eval.done() {
                    top.eval = Evaluation::new(&top.formula);
                } else {
                    top.eval.step(&Fixed(fixed.clone()));
                }
            }
        });
        let shared = self.shared.clone();
        Shape::new("Evaluate Formula", 560.0, body)
            .foot(Button::new("eval-in", "Step In").disabled(!can_in).on_click(move |_, w, cx| step_in("", w, cx)))
            .foot(Button::new("eval-out", "Step Out").disabled(self.stack.len() < 2).on_click(move |_, w, cx| step_out("", w, cx)))
            .spacer()
            .foot(
                Button::new("eval-step", if done && self.stack.len() == 1 { "Restart" } else { "Evaluate" })
                    .primary()
                    .disabled(done && self.stack.len() > 1)
                    .on_click(move |_, w, cx| evaluate("", w, cx)),
            )
            .foot(Button::new("eval-close", "Close").on_click(move |_, window, cx| {
                shared.state.edit(cx, |s| s.dialog = None);
                window.focus(&shared.grid_focus, cx);
            }))
    }

    /// Enter: Evaluate.
    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let s = shared.state.read(cx);
        self.step(s);
        cx.notify(shared.state.entity_id());
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_answer_steps_one_part() {
        let mut e = Evaluation::new("=A1+1");
        e.step(&Fixed(Some("2".into())));
        assert_eq!(e.shown().0, "=2+1");
        e.step(&Fixed(None));
        assert!(e.done());
    }
}
