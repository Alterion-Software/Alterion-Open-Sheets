//! Insert Function and Function Arguments.
//!
//! Insert Function searches every function by name and description, by
//! category, and says what the chosen one takes and does. OK goes on to
//! Function Arguments: a box per argument with its value beside it, the
//! function's description, which arguments are needed, and the result.
//! Opened while a formula is typed, Function Arguments edits the call the
//! caret is in, or puts a new call in at the caret.

use alterion_shell::dialogs::{Shape, form_row, grow, hint};
use gpui::{App, Context, Entity, FontWeight, Window, div, prelude::*, px};

use super::{ARGUMENTS, list_box, list_row, open, preview};
use crate::autocomplete::catalog::{self, CATEGORIES, Function};
use crate::autocomplete::syntax;
use crate::controls::{Choice, Select, TextInput};
use crate::dialogs::{DialogHost, Panel, panel_change};
use crate::state::Edit;
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

pub fn insert(host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let search = host.input("Type a brief description of what you want to do", "", window, cx);
    Box::new(Insert { shared: host.shared().clone(), search, category: "all".into(), chosen: None })
}

struct Insert {
    shared: Shared,
    search: Entity<TextInput>,
    category: String,
    chosen: Option<&'static str>,
}

/// The functions a search and a category leave: every word of the search in
/// the name or the description.
fn matching(search: &str, category: &str) -> Vec<&'static Function> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    catalog::all()
        .iter()
        .filter(|f| category == "all" || f.category == category)
        .filter(|f| {
            let hay = format!("{} {}", f.name.to_lowercase(), f.description.to_lowercase());
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// A function's place in the engine's list, which is what `arg` carries.
fn index_of(name: &str) -> Option<usize> {
    aos_core::formula::FUNCTIONS.iter().position(|f| *f == name)
}

impl Panel for Insert {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let typed = self.search.read(cx).text().to_string();
        let found = matching(&typed, &self.category);
        if self.chosen.is_none_or(|name| !found.iter().any(|f| f.name == name)) {
            self.chosen = found.first().map(|f| f.name);
        }
        let mut categories = vec![Choice::new("all", "All")];
        categories.extend(CATEGORIES.iter().map(|c| Choice::new(*c, *c)));
        let category = Select::new("insert-category", self.category.clone(), categories)
            .width(200.0)
            .on_change(panel_change(cx, |p: &mut Insert, v| p.category = v.to_string()));
        let mut list = list_box("insert-list", 200.0, c);
        for (i, f) in found.iter().enumerate() {
            let name = f.name;
            let pick = panel_change(cx, move |p: &mut Insert, _| p.chosen = Some(name));
            let shared = self.shared.clone();
            list = list.child(
                list_row(("insert-row", i), self.chosen == Some(name), c)
                    .on_click(move |event, window, cx| {
                        pick("", window, cx);
                        if event.click_count() >= 2
                            && let Some(index) = index_of(name)
                        {
                            shared.state.edit(cx, |s| open(s, ARGUMENTS, index));
                        }
                    })
                    .child(name),
            );
        }
        let about = self.chosen.and_then(catalog::get).map(|f| {
            div()
                .mt(px(8.0))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(f.signature()))
                .child(div().mt(px(3.0)).text_color(c.ink_soft).child(f.description))
        });
        let body = div()
            .child(form_row("Search for a function", c).child(grow(self.search.clone())))
            .child(div().flex().items_center().gap(px(8.0)).my(px(6.0)).child("Or select a category").child(category))
            .child(list)
            .children(about);
        Shape::new("Insert Function", 480.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    /// On to Function Arguments for the chosen function.
    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        if let Some(index) = self.chosen.and_then(index_of) {
            shared.state.edit(cx, |s| open(s, ARGUMENTS, index));
        }
        false
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.search.clone()]
    }
}

// ---------------------------------------------------- Function Arguments

pub fn arguments(index: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let shared = host.shared().clone();
    let Some(function) = aos_core::formula::FUNCTIONS.get(index).and_then(|name| catalog::get(name)) else {
        return Box::new(crate::dialogs::Unbuilt("Function Arguments"));
    };
    // The call being edited, read back into its arguments.
    let given: Vec<String> = {
        let s = shared.state.read(cx);
        let text = shared.cell_input.read(cx).text().to_string();
        match (&s.editing, &s.features.audit.call) {
            (Some(_), Some(span)) if span.end > span.start => text
                .get(span.clone())
                .and_then(|call| call.find('(').map(|open| (call, open)))
                .map(|(call, open)| {
                    let wrapped = format!("={call}");
                    let (args, _) = syntax::call_args(&wrapped, open + 1);
                    args.into_iter().map(|r| wrapped[r].trim().to_string()).collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    };
    let extra = if function.variadic { 2 } else { 0 };
    let count = (function.params.len().max(given.len()) + extra).min(255);
    let inputs = (0..count)
        .map(|i| {
            let label = arg_label(function, i);
            host.input(&label, given.get(i).cloned().unwrap_or_default(), window, cx)
        })
        .collect();
    Box::new(Arguments { shared, function, inputs })
}

/// The name of the `i`th argument: a repeated one numbered on, `number3`.
fn arg_label(f: &Function, i: usize) -> String {
    let Some(p) = f.param_for(i) else { return format!("value{}", i + 1) };
    let base = f.params[p].trim_matches(|c| c == '[' || c == ']');
    if i < f.params.len() {
        return base.to_string();
    }
    let stem = base.trim_end_matches(|c: char| c.is_ascii_digit());
    let number: usize = base[stem.len()..].parse().unwrap_or(1);
    let group = f.params.iter().filter(|p| p.trim_end_matches(']').ends_with('2')).count().max(1);
    format!("{stem}{}", number + (i - f.params.len()) / group + 1)
}

struct Arguments {
    shared: Shared,
    function: &'static Function,
    inputs: Vec<Entity<TextInput>>,
}

impl Arguments {
    /// `NAME(a,b)`, empty optional arguments at the end dropped.
    fn call(&self, cx: &App) -> String {
        let mut args: Vec<String> = self.inputs.iter().map(|i| i.read(cx).text().trim().to_string()).collect();
        while args.last().is_some_and(String::is_empty) && args.len() > self.function.required() {
            args.pop();
        }
        format!("{}({})", self.function.name, args.join(","))
    }
}

impl Panel for Arguments {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let f = self.function;
        let texts: Vec<String> = self.inputs.iter().map(|i| i.read(cx).text().to_string()).collect();
        // A repeating list shows one empty box past the last filled one.
        let shown = if f.variadic {
            let last = texts.iter().rposition(|t| !t.trim().is_empty()).map_or(0, |i| i + 1);
            last.max(f.params.len()).saturating_add(1).min(texts.len())
        } else {
            texts.len()
        };
        let (previews, result) = {
            let s = self.shared.state.read(cx);
            let previews: Vec<String> = texts.iter().take(shown).map(|t| preview(s, t)).collect();
            (previews, preview(s, &self.call(cx)))
        };
        let mut rows = div().flex().flex_col().gap(px(4.0));
        for (i, (input, value)) in self.inputs.iter().take(shown).zip(previews).enumerate() {
            let label = arg_label(f, i);
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(120.0)).flex_none().when(i < f.required(), |d| d.font_weight(FontWeight::SEMIBOLD)).child(label))
                    .child(div().flex_1().min_w_0().child(input.clone()))
                    .child(
                        div()
                            .w(px(130.0))
                            .flex_none()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(c.ink_soft)
                            .child(if value.is_empty() { String::new() } else { format!("= {value}") }),
                    ),
            );
        }
        let required: Vec<String> = (0..f.required()).map(|i| arg_label(f, i)).collect();
        let help = if required.is_empty() {
            "This function takes no arguments, or only optional ones.".to_string()
        } else {
            format!("Needed: {}. Arguments in bold must be given; the others are optional.", required.join(", "))
        };
        let body = div()
            .child(rows)
            .child(div().mt(px(10.0)).font_weight(FontWeight::SEMIBOLD).child(f.signature()))
            .child(div().mt(px(3.0)).child(f.description))
            .child(hint(help, c))
            .child(div().mt(px(8.0)).child(format!("Formula result = {result}")));
        Shape::new("Function Arguments", 560.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    /// Into the formula being typed, at the call it came from or the caret;
    /// otherwise a new formula in the active cell.
    fn confirm(&mut self, shared: &Shared, window: &mut Window, cx: &mut App) -> bool {
        let call = self.call(cx);
        let (editing, span) = {
            let s = shared.state.read(cx);
            (s.editing.is_some(), s.features.audit.call.clone())
        };
        match span.filter(|_| editing) {
            Some(span) => {
                let text = shared.cell_input.read(cx).text().to_string();
                let with = if text.is_empty() || (span.start == 0 && !text.starts_with('=')) { format!("={call}") } else { call };
                shared.state.edit(cx, |s| {
                    s.dialog = None;
                    s.features.audit.call = None;
                });
                crate::autocomplete::replace(shared, span.start.min(text.len())..span.end.min(text.len()), &with, window, cx);
                false
            }
            None => {
                let outcome = shared.state.edit(cx, |s| {
                    let (sheet, cell) = (s.sheet, s.active());
                    s.apply(|b| b.set_input(sheet, cell, &format!("={call}")))
                });
                outcome.is_ok()
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.inputs.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_reads_names_and_descriptions() {
        let names = |s: &str, c: &str| matching(s, c).into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert!(names("vlookup", "all").contains(&"VLOOKUP"));
        assert!(names("standard deviation population", "all").contains(&"STDEV.P"));
        assert!(names("", "Logical").iter().all(|n| catalog::get(n).unwrap().category == "Logical"));
        assert!(names("", "all").len() == catalog::all().len());
    }

    #[test]
    fn repeated_arguments_are_numbered_on() {
        let sum = catalog::get("SUM").unwrap();
        assert_eq!((0..4).map(|i| arg_label(sum, i)).collect::<Vec<_>>(), vec!["number1", "number2", "number3", "number4"]);
        let sumifs = catalog::get("SUMIFS").unwrap();
        assert_eq!(arg_label(sumifs, 5), "criteria_range3");
        assert_eq!(arg_label(sumifs, 6), "criteria3");
        assert_eq!(arg_label(catalog::get("ROUND").unwrap(), 1), "num_digits");
    }
}
