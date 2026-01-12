//! The chart dialogs: Insert Chart (Recommended Charts and All Charts, with
//! a preview), Change Chart Type, Select Data Source, Move Chart, and the
//! Format pane's settings for the selected chart.
//!
//! Owned by WP3. Each opens with `s.dialog = Some(Dialog::Panel { key: KEY,
//! arg })`, `arg` naming which (the constants below). Every one but Insert
//! acts on the selected chart (`features.chart.selected`), and each OK is
//! one undo step.

use std::any::Any;

use alterion_shell::colour_picker::{self, STANDARD};
use alterion_shell::dialogs::{Shape, form_row, grow, problem, tick};
use aos_core::chart::{self as model, Anchor, Chart, Empty, LegendPos, PALETTES, Series, Suggestion, Text};
use aos_core::{Book, CellRef};
use gpui::{AnyElement, App, Context, Entity, Window, canvas, div, prelude::*, px};

use super::{DialogHost, Form, Panel, Unbuilt, panel_change};
use crate::controls::{Button, Choice, Select, TextInput};
use crate::grid::rgb;
use crate::state::{AppState, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "chart";

/// Insert Chart, from the selection.
pub const INSERT: usize = 0;
/// Change Chart Type, of the selected chart.
pub const CHANGE_TYPE: usize = 1;
/// Select Data Source.
pub const SELECT_DATA: usize = 2;
/// Move Chart.
pub const MOVE: usize = 3;
/// Format: titles, axes, legend, labels and colours.
pub const FORMAT: usize = 4;

/// The dialog `arg` names, as it opens.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (chart, sheet, active, free_name) = {
        let s = host.shared().state.read(cx);
        if arg == INSERT {
            let sheet = s.sheet;
            let range = s.data_region();
            let recommended = model::recommend(&s.book, sheet, range);
            let base = model::from_range(&s.book, sheet, range, aos_core::chart::Kind::Column, None);
            return Box::new(TypePanel::new(true, base, sheet, recommended));
        }
        let chart = s.features.chart.selected.and_then(|(sh, i)| Some((s.book.sheet(sh).drawings.charts.get(i)?.clone(), sh)));
        let free_name = (1..).map(|n| format!("Chart{n}")).find(|n| s.book.sheet_index(n).is_none()).unwrap_or_default();
        (chart.as_ref().map(|(c, _)| c.clone()), chart.map_or(0, |(_, sh)| sh), s.sheet, free_name)
    };
    let Some(chart) = chart else { return Box::new(Unbuilt("Select a chart first")) };
    match arg {
        CHANGE_TYPE => Box::new(TypePanel::new(false, Some(chart), sheet, Vec::new())),
        SELECT_DATA => Box::new(DataPanel::new(host, chart, sheet, window, cx)),
        MOVE => {
            let name = host.input("Sheet name", free_name, window, cx);
            Box::new(MovePanel { new_sheet: true, name, target: active, error: None })
        }
        _ => Box::new(FormatPanel::new(host, chart, window, cx)),
    }
}

/// A callback for a control inside a panel that needs the workbook and the
/// window as well as the panel (to fill text fields, to read the cells).
fn on<P: Panel>(
    cx: &mut Context<DialogHost>,
    f: impl Fn(&mut P, &Shared, &mut App) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = cx.entity().downgrade();
    move |_, cx| {
        let _ = this.update(cx, |host, cx| {
            let shared = host.shared.clone();
            if let Some((_, Form::Panel(panel))) = &mut host.open
                && let Some(panel) = (panel.as_mut() as &mut dyn Any).downcast_mut::<P>()
            {
                f(panel, &shared, cx);
            }
            cx.notify();
        });
    }
}

/// A chart drawn into the dialog, as Insert Chart's preview shows it.
fn preview(chart: &Chart, book: &Book, sheet: usize, w: f32, h: f32) -> AnyElement {
    let plot = model::resolve(book, sheet, chart);
    let prims = model::render(chart, &plot, w, h, 0.8, book.date1904());
    canvas(|_, _, _| {}, move |bounds, _, window, cx| crate::chart::paint(&prims, bounds.origin, window, cx))
        .w(px(w))
        .h(px(h))
        .into_any_element()
}

/// A list row that can be picked.
fn pick_row(id: (&'static str, usize), label: String, on: bool, c: crate::theme::Colours, click: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    div()
        .id(id)
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .when(on, |d| d.bg(c.accent_dim).text_color(c.ink))
        .hover(move |d| d.bg(c.hover))
        .on_click(move |_, window, cx| click(window, cx))
        .child(label)
        .into_any_element()
}

/// A control's callback, as `panel_change` makes one.
type Callback = Box<dyn Fn(&str, &mut Window, &mut App)>;

// ------------------------------------------------------------------- types

/// Insert Chart and Change Chart Type: a list of types on the left, the
/// chosen one previewed on the right.
struct TypePanel {
    insert: bool,
    /// The chart the preview starts from: the selection's, or the selected.
    base: Option<Chart>,
    sheet: usize,
    /// Recommended first (Insert only), then every type.
    choices: Vec<Suggestion>,
    recommended: usize,
    picked: usize,
}

impl TypePanel {
    fn new(insert: bool, base: Option<Chart>, sheet: usize, recommended: Vec<Suggestion>) -> Self {
        let count = recommended.len();
        let mut choices = recommended;
        choices.extend(model::ALL_TYPES);
        let picked = base
            .as_ref()
            .filter(|_| !insert)
            .and_then(|c| choices.iter().position(|t| crate::chart::is_type(c, t)))
            .unwrap_or(0);
        TypePanel { insert, base, sheet, choices, recommended: count, picked }
    }
}

impl Panel for TypePanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let title = if self.insert { "Insert Chart" } else { "Change Chart Type" };
        let mut list = div().flex().flex_col().w(px(250.0)).max_h(px(330.0)).overflow_y_hidden();
        for (i, t) in self.choices.iter().enumerate() {
            if self.insert && i == 0 && self.recommended > 0 {
                list = list.child(div().text_color(c.ink_soft).py(px(3.0)).child("Recommended Charts"));
            }
            if i == self.recommended {
                list = list.child(div().text_color(c.ink_soft).py(px(3.0)).child("All Charts"));
            }
            let pick = panel_change(cx, move |p: &mut TypePanel, _| p.picked = i);
            list = list.child(pick_row(("chart-type", i), t.label.to_string(), i == self.picked, c, move |w, cx| pick("", w, cx)));
        }
        let shown = {
            let s = host.shared().state.read(cx);
            match (&self.base, self.choices.get(self.picked)) {
                (Some(base), Some(t)) => {
                    let mut chart = base.clone();
                    chart.set_type(t.kind, t.grouping, t.combo);
                    if self.insert {
                        chart.series.truncate(if t.kind.is_round() { 1 } else { chart.series.len() });
                    }
                    preview(&chart, &s.book, self.sheet, 340.0, 230.0)
                }
                _ => div().w(px(340.0)).text_color(c.ink_soft).child("Select the cells with the data to chart.").into_any_element(),
            }
        };
        let body = div().id("chart-types").flex().gap(px(14.0)).child(list).child(shown);
        Shape::new(title, 640.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let Some(t) = self.choices.get(self.picked).copied() else { return true };
        if self.insert {
            shared.state.edit(cx, |s| crate::chart::insert(s, t));
        } else {
            shared.state.edit(cx, |s| {
                crate::chart::change(s, |c, _, _| {
                    c.set_type(t.kind, t.grouping, t.combo);
                    if t.kind.is_round() {
                        c.series.truncate(1);
                    }
                    true
                })
            });
        }
        true
    }
}

// -------------------------------------------------------------- data source

/// Select Data Source: the chart's range, its series one by one (name,
/// values, and the axis labels they share), and what hidden and empty cells
/// do. Edits are made to a copy, applied together on OK.
struct DataPanel {
    chart: Chart,
    sheet: usize,
    range: Entity<TextInput>,
    name: Entity<TextInput>,
    values: Entity<TextInput>,
    labels: Entity<TextInput>,
    current: usize,
    error: Option<String>,
}

fn text_of(t: &Option<Text>) -> String {
    match t {
        Some(Text::Ref(r)) => format!("={r}"),
        Some(Text::Lit(l)) => l.clone(),
        None => String::new(),
    }
}

fn reference_of(r: &str) -> String {
    if r.is_empty() { String::new() } else { format!("={r}") }
}

impl DataPanel {
    fn new(host: &mut DialogHost, chart: Chart, sheet: usize, window: &mut Window, cx: &mut Context<DialogHost>) -> Self {
        let range = {
            let s = host.shared().state.read(cx);
            chart.source(&s.book, sheet).map(|(sh, r, _)| reference_of(&model::abs_ref(&s.book, sh, r))).unwrap_or_default()
        };
        let first = chart.series.first().cloned().unwrap_or_else(|| Series::new(""));
        let range = host.input("=Sheet1!$A$1:$C$5", range, window, cx);
        let name = host.input("Series name", text_of(&first.name), window, cx);
        let values = host.input("=Sheet1!$B$2:$B$5", reference_of(&first.values), window, cx);
        let labels = host.input("=Sheet1!$A$2:$A$5", reference_of(first.categories.as_deref().unwrap_or_default()), window, cx);
        DataPanel { chart, sheet, range, name, values, labels, current: 0, error: None }
    }

    /// The fields into the series being edited.
    fn commit(&mut self, cx: &App) {
        let name = self.name.read(cx).text().trim().to_string();
        let values = self.values.read(cx).text().trim().trim_start_matches('=').to_string();
        let labels = self.labels.read(cx).text().trim().trim_start_matches('=').to_string();
        if let Some(s) = self.chart.series.get_mut(self.current) {
            s.name = match name.strip_prefix('=') {
                Some(r) => Some(Text::Ref(r.to_string())),
                None if name.is_empty() => None,
                None => Some(Text::Lit(name)),
            };
            s.values = values;
        }
        let labels = (!labels.is_empty()).then_some(labels);
        for s in &mut self.chart.series {
            s.categories = labels.clone();
        }
    }

    /// The fields from series `i`.
    fn load(&mut self, i: usize, cx: &mut App) {
        self.current = i;
        let s = self.chart.series.get(i).cloned().unwrap_or_else(|| Series::new(""));
        let set = |input: &Entity<TextInput>, text: String, cx: &mut App| input.update(cx, |t, cx| t.set_text(text, cx));
        set(&self.name, text_of(&s.name), cx);
        set(&self.values, reference_of(&s.values), cx);
        set(&self.labels, reference_of(s.categories.as_deref().unwrap_or_default()), cx);
    }

    /// The series made again from the range field, read as Excel reads a
    /// selection, or the other way round with `switch`.
    fn rebuild(&mut self, shared: &Shared, switch: bool, cx: &mut App) {
        self.commit(cx);
        let text = self.range.read(cx).text().to_string();
        let ok = {
            let s = shared.state.read(cx);
            match model::data::parse_ref(&s.book, self.sheet, &text) {
                Some((sheet, range)) => {
                    let by_rows = switch.then(|| self.chart.source(&s.book, self.sheet).is_some_and(|(_, _, rows)| !rows));
                    self.chart.set_source(&s.book, sheet, range, by_rows)
                }
                None => false,
            }
        };
        self.error = (!ok).then(|| "The chart data range must be a reference such as =Sheet1!$A$1:$C$5.".to_string());
        self.load(0, cx);
    }
}

impl Panel for DataPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let use_range = on(cx, |p: &mut DataPanel, shared, cx| p.rebuild(shared, false, cx));
        let switch = on(cx, |p: &mut DataPanel, shared, cx| p.rebuild(shared, true, cx));
        let add = on(cx, |p: &mut DataPanel, _, cx| {
            p.commit(cx);
            let mut s = Series::new("");
            s.name = Some(Text::Lit(format!("Series{}", p.chart.series.len() + 1)));
            s.categories = p.chart.series.first().and_then(|f| f.categories.clone());
            p.chart.series.push(s);
            let last = p.chart.series.len() - 1;
            p.load(last, cx);
        });
        let remove = on(cx, |p: &mut DataPanel, _, cx| {
            if p.current < p.chart.series.len() && p.chart.series.len() > 1 {
                p.chart.series.remove(p.current);
                p.load(0, cx);
            }
        });
        let mut list = div().flex().flex_col().w(px(180.0)).min_h(px(120.0)).border_1().border_color(c.line).rounded(px(3.0)).p(px(3.0));
        let names: Vec<String> = {
            let s = host.shared().state.read(cx);
            self.chart
                .series
                .iter()
                .enumerate()
                .map(|(i, series)| {
                    let name = series.name.as_ref().map(|t| model::data::text(&s.book, self.sheet, t));
                    name.filter(|t| !t.is_empty()).unwrap_or_else(|| format!("Series{}", i + 1))
                })
                .collect()
        };
        {
            for (i, label) in names.into_iter().enumerate() {
                let pick = on(cx, move |p: &mut DataPanel, _, cx| {
                    p.commit(cx);
                    p.load(i, cx);
                });
                list = list.child(pick_row(("chart-series", i), label, i == self.current, c, pick));
            }
        }
        let hidden = panel_change(cx, |p: &mut DataPanel, _| p.chart.show_hidden = !p.chart.show_hidden);
        let empty = panel_change(cx, |p: &mut DataPanel, v| {
            p.chart.empty = match v {
                "zero" => Empty::Zero,
                "span" => Empty::Span,
                _ => Empty::Gap,
            }
        });
        let empty_value = match self.chart.empty {
            Empty::Gap => "gap",
            Empty::Zero => "zero",
            Empty::Span => "span",
        };
        let body = div()
            .child(
                form_row("Chart data range", c)
                    .child(grow(self.range.clone()))
                    .child(Button::new("chart-use-range", "Use").on_click(move |_, w, cx| use_range(w, cx))),
            )
            .children(self.error.clone().map(|e| problem(e, c)))
            .child(div().flex().justify_center().my(px(6.0)).child(Button::new("chart-switch-rc", "Switch Row/Column").on_click(move |_, w, cx| switch(w, cx))))
            .child(
                div()
                    .flex()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_color(c.ink_soft).child("Legend Entries (Series)"))
                            .child(list)
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .child(Button::new("chart-add-series", "Add").on_click(move |_, w, cx| add(w, cx)))
                                    .child(Button::new("chart-remove-series", "Remove").on_click(move |_, w, cx| remove(w, cx))),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(form_row("Series name", c).child(grow(self.name.clone())))
                            .child(form_row("Series values", c).child(grow(self.values.clone())))
                            .child(form_row("Axis labels", c).child(grow(self.labels.clone()))),
                    ),
            )
            .child(
                div()
                    .id("chart-hidden")
                    .mt(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .on_click(move |_, w, cx| hidden("", w, cx))
                    .child(tick(self.chart.show_hidden, c, cx))
                    .child("Show data in hidden rows and columns"),
            )
            .child(
                form_row("Show empty cells as", c).child(
                    Select::new("chart-empty", empty_value, vec![Choice::new("gap", "Gaps"), Choice::new("zero", "Zero"), Choice::new("span", "Connect data points with line")])
                        .on_change(empty),
                ),
            );
        Shape::new("Select Data Source", 620.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        self.commit(cx);
        let bad = {
            let s = shared.state.read(cx);
            self.chart.series.iter().any(|series| model::data::parse_ref(&s.book, self.sheet, &series.values).is_none())
        };
        if bad {
            self.error = Some("Each series' values must be a reference such as =Sheet1!$B$2:$B$5.".to_string());
            return false;
        }
        let chart = self.chart.clone();
        shared.state.edit(cx, |s| {
            crate::chart::change(s, |c, _, _| {
                c.series = chart.series;
                c.show_hidden = chart.show_hidden;
                c.empty = chart.empty;
                true
            })
        });
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.range.clone(), self.name.clone(), self.values.clone(), self.labels.clone()]
    }
}

// --------------------------------------------------------------------- move

/// Move Chart: to a new sheet of its own, or onto another sheet.
struct MovePanel {
    new_sheet: bool,
    name: Entity<TextInput>,
    target: usize,
    error: Option<String>,
}

/// Move the selected chart to sheet `to`, or to a new sheet called `name`,
/// as one undo step; the chart keeps its size, and on a new sheet fills
/// the top left of it.
fn move_chart(s: &mut AppState, to: Option<usize>, name: &str) {
    let Some((from, i)) = s.features.chart.selected else { return };
    let Some(mut chart) = s.book.sheet(from).drawings.charts.get(i).cloned() else { return };
    if to == Some(from) {
        return;
    }
    let (_, _, w, h) = chart.anchor.rect(s.book.sheet(from));
    let at = s.book.sheets().len();
    let target = s.apply(|b| {
        let to = match to {
            Some(t) => t,
            None => {
                let t = b.add_sheet(at);
                if b.rename_sheet(t, name).is_err() {
                    return None;
                }
                t
            }
        };
        let (w, h) = if to == at { (960.0, 600.0) } else { (w, h) };
        b.edit_meta(from, |m| {
            m.drawings.charts.remove(i);
        });
        chart.anchor = Anchor::from_rect(b.sheet(to), 0.0, 0.0, w, h, false);
        chart.anchor.from = CellRef::new(0, 0);
        chart.name = b.sheet(to).drawings.next_name();
        b.edit_meta(to, |m| m.drawings.charts.push(chart));
        Some(to)
    });
    if let Some(t) = target {
        s.sheet = t;
        let index = s.book.sheet(t).drawings.charts.len() - 1;
        s.features.chart.selected = Some((t, index));
    }
}

impl Panel for MovePanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let sheets: Vec<Choice> = {
            let s = host.shared().state.read(cx);
            s.book.sheets().iter().enumerate().map(|(i, sh)| Choice::new(i.to_string(), sh.name.clone())).collect()
        };
        let new_sheet = panel_change(cx, |p: &mut MovePanel, _| p.new_sheet = true);
        let object = panel_change(cx, |p: &mut MovePanel, _| p.new_sheet = false);
        let pick = panel_change(cx, |p: &mut MovePanel, v| {
            if let Ok(i) = v.parse() {
                p.target = i;
                p.new_sheet = false;
            }
        });
        let option = |id: &'static str, on: bool, label: &'static str, f: Callback, cx: &App| {
            div().id(id).flex().items_center().gap(px(7.0)).cursor_pointer().on_click(move |_, w, cx| f("", w, cx)).child(tick(on, c, cx)).child(label)
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().text_color(c.ink_soft).child("Choose where you want the chart to be placed:"))
            .child(option("chart-move-new", self.new_sheet, "New sheet", Box::new(new_sheet), cx))
            .child(form_row("Name", c).child(grow(self.name.clone())))
            .child(option("chart-move-object", !self.new_sheet, "Object in", Box::new(object), cx))
            .child(form_row("Sheet", c).child(Select::new("chart-move-sheet", self.target.to_string(), sheets).on_change(pick)))
            .children(self.error.clone().map(|e| problem(e, c)));
        Shape::new("Move Chart", 420.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let name = self.name.read(cx).text().trim().to_string();
        if self.new_sheet {
            let taken = shared.state.read(cx).book.sheet_index(&name).is_some();
            if name.is_empty() || taken {
                self.error = Some(if taken { "A sheet with that name already exists." } else { "Type a name for the new sheet." }.to_string());
                return false;
            }
        }
        let to = (!self.new_sheet).then_some(self.target);
        shared.state.edit(cx, |s| move_chart(s, to, &name));
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.name.clone()]
    }
}

// ------------------------------------------------------------------- format

/// The Format pane's settings that matter most: the title and axis titles,
/// the value axis's bounds and number format, gridlines, legend, data
/// labels, the colour palette and each series' own colour and trendline.
struct FormatPanel {
    chart: Chart,
    title: Entity<TextInput>,
    cat_title: Entity<TextInput>,
    val_title: Entity<TextInput>,
    num_fmt: Entity<TextInput>,
    min: Entity<TextInput>,
    max: Entity<TextInput>,
    series: usize,
    error: Option<String>,
}

/// A tick box's callback that switches something on the chart being formatted.
fn toggle(cx: &mut Context<DialogHost>, f: fn(&mut Chart)) -> impl Fn(&str, &mut Window, &mut App) + 'static {
    panel_change(cx, move |p: &mut FormatPanel, _| f(&mut p.chart))
}

fn rgb_u32(c: colour_picker::Rgb) -> u32 {
    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

impl FormatPanel {
    fn new(host: &mut DialogHost, chart: Chart, window: &mut Window, cx: &mut Context<DialogHost>) -> Self {
        let num = |v: Option<f64>| v.map(|v| v.to_string()).unwrap_or_default();
        let title = host.input("Automatic", chart.title.clone().unwrap_or_default(), window, cx);
        let cat_title = host.input("None", chart.cat_axis.title.clone().unwrap_or_default(), window, cx);
        let val_title = host.input("None", chart.val_axis.title.clone().unwrap_or_default(), window, cx);
        let num_fmt = host.input("Linked to source", chart.val_axis.num_fmt.clone().unwrap_or_default(), window, cx);
        let min = host.input("Auto", num(chart.val_axis.min), window, cx);
        let max = host.input("Auto", num(chart.val_axis.max), window, cx);
        FormatPanel { chart, title, cat_title, val_title, num_fmt, min, max, series: 0, error: None }
    }
}

impl Panel for FormatPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let check = |id: &'static str, on: bool, label: &'static str, f: Callback, cx: &App| {
            div().id(id).flex().items_center().gap(px(7.0)).cursor_pointer().on_click(move |_, w, cx| f("", w, cx)).child(tick(on, c, cx)).child(label)
        };
        let show_title = toggle(cx, |c| c.title = if c.title.is_some() { None } else { Some(String::new()) });
        let labels = toggle(cx, |c| c.data_labels = !c.data_labels);
        let val_grid = toggle(cx, |c| c.val_axis.gridlines = !c.val_axis.gridlines);
        let cat_grid = toggle(cx, |c| c.cat_axis.gridlines = !c.cat_axis.gridlines);
        let trend = panel_change(cx, |p: &mut FormatPanel, _| {
            if let Some(s) = p.chart.series.get_mut(p.series) {
                s.trendline = !s.trendline;
            }
        });
        let legend = panel_change(cx, |p: &mut FormatPanel, v| {
            p.chart.legend = match v {
                "r" => Some(LegendPos::Right),
                "t" => Some(LegendPos::Top),
                "l" => Some(LegendPos::Left),
                "b" => Some(LegendPos::Bottom),
                _ => None,
            }
        });
        let palette = panel_change(cx, |p: &mut FormatPanel, v| {
            if let Ok(i) = v.parse() {
                p.chart.palette = i;
            }
        });
        let pick_series = panel_change(cx, |p: &mut FormatPanel, v| {
            if let Ok(i) = v.parse() {
                p.series = i;
            }
        });
        let legend_value = match self.chart.legend {
            Some(LegendPos::Right) => "r",
            Some(LegendPos::Top) => "t",
            Some(LegendPos::Left) => "l",
            Some(LegendPos::Bottom) => "b",
            None => "none",
        };
        let series_choices: Vec<Choice> = {
            let s = host.shared().state.read(cx);
            let sheet = s.features.chart.selected.map_or(s.sheet, |(sh, _)| sh);
            self.chart
                .series
                .iter()
                .enumerate()
                .map(|(i, ser)| {
                    let name = ser.name.as_ref().map(|t| model::data::text(&s.book, sheet, t)).filter(|t| !t.is_empty());
                    Choice::new(i.to_string(), name.unwrap_or_else(|| format!("Series{}", i + 1)))
                })
                .collect()
        };
        // Swatches: the theme's six accents and Office's standard colours.
        let mut colours: Vec<(String, u32)> = colour_picker::theme(|_| None)
            .into_iter()
            .skip(4)
            .map(|t| (t.name.to_string(), rgb_u32(t.rgb)))
            .collect();
        colours.extend(STANDARD.iter().map(|(n, c)| (n.to_string(), rgb_u32(*c))));
        let current = self.chart.series.get(self.series).and_then(|s| s.color);
        let mut swatches = div().flex().flex_wrap().gap(px(4.0));
        let automatic = panel_change(cx, |p: &mut FormatPanel, _| {
            if let Some(s) = p.chart.series.get_mut(p.series) {
                s.color = None;
            }
        });
        swatches = swatches.child(
            div()
                .id("chart-colour-auto")
                .px(px(6.0))
                .h(px(18.0))
                .border_1()
                .border_color(if current.is_none() { c.accent } else { c.line })
                .rounded(px(2.0))
                .cursor_pointer()
                .on_click(move |_, w, cx| automatic("", w, cx))
                .child("Automatic"),
        );
        for (i, (_, colour)) in colours.into_iter().enumerate() {
            let set = panel_change(cx, move |p: &mut FormatPanel, _| {
                if let Some(s) = p.chart.series.get_mut(p.series) {
                    s.color = Some(colour);
                }
            });
            swatches = swatches.child(
                div()
                    .id(("chart-colour", i))
                    .size(px(18.0))
                    .bg(rgb(colour))
                    .border_1()
                    .border_color(if current == Some(colour) { c.accent_bright } else { c.line })
                    .rounded(px(2.0))
                    .cursor_pointer()
                    .on_click(move |_, w, cx| set("", w, cx)),
            );
        }
        let round = self.chart.kind.is_round();
        let trend_on = self.chart.series.get(self.series).is_some_and(|s| s.trendline);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(check("chart-show-title", self.chart.title.is_some(), "Chart title", Box::new(show_title), cx))
            .child(form_row("Title text", c).child(grow(self.title.clone())))
            .when(!round, |d| {
                d.child(form_row("Horizontal axis title", c).child(grow(self.cat_title.clone())))
                    .child(form_row("Vertical axis title", c).child(grow(self.val_title.clone())))
                    .child(form_row("Value axis minimum", c).child(grow(self.min.clone())))
                    .child(form_row("Value axis maximum", c).child(grow(self.max.clone())))
                    .child(form_row("Value number format", c).child(grow(self.num_fmt.clone())))
                    .child(check("chart-val-grid", self.chart.val_axis.gridlines, "Major gridlines", Box::new(val_grid), cx))
                    .child(check("chart-cat-grid", self.chart.cat_axis.gridlines, "Vertical gridlines", Box::new(cat_grid), cx))
            })
            .child(check("chart-labels", self.chart.data_labels, "Data labels", Box::new(labels), cx))
            .child(
                form_row("Legend", c).child(
                    Select::new(
                        "chart-legend",
                        legend_value,
                        vec![
                            Choice::new("r", "Right"),
                            Choice::new("t", "Top"),
                            Choice::new("l", "Left"),
                            Choice::new("b", "Bottom"),
                            Choice::new("none", "None"),
                        ],
                    )
                    .on_change(legend),
                ),
            )
            .child(
                form_row("Colors", c).child(
                    Select::new(
                        "chart-palette",
                        self.chart.palette.to_string(),
                        PALETTES.iter().enumerate().map(|(i, (n, _))| Choice::new(i.to_string(), *n)).collect(),
                    )
                    .on_change(palette),
                ),
            )
            .child(form_row("Series", c).child(Select::new("chart-series", self.series.to_string(), series_choices).on_change(pick_series)))
            .child(form_row("Series color", c).child(swatches))
            .when(!round, |d| d.child(check("chart-trend", trend_on, "Linear trendline", Box::new(trend), cx)))
            .children(self.error.clone().map(|e| problem(e, c)));
        Shape::new("Format Chart", 520.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let read = |e: &Entity<TextInput>| e.read(cx).text().trim().to_string();
        let bound = |t: String| -> Result<Option<f64>, ()> { if t.is_empty() { Ok(None) } else { t.parse().map(Some).map_err(|_| ()) } };
        let (Ok(min), Ok(max)) = (bound(read(&self.min)), bound(read(&self.max))) else {
            self.error = Some("The axis bounds must be numbers, or empty for automatic.".to_string());
            return false;
        };
        let mut chart = self.chart.clone();
        if chart.title.is_some() {
            chart.title = Some(read(&self.title));
        }
        let optional = |t: String| (!t.is_empty()).then_some(t);
        chart.cat_axis.title = optional(read(&self.cat_title));
        chart.val_axis.title = optional(read(&self.val_title));
        chart.val_axis.num_fmt = optional(read(&self.num_fmt));
        chart.val_axis.min = min;
        chart.val_axis.max = max;
        shared.state.edit(cx, |s| {
            crate::chart::change(s, |c, _, _| {
                let (anchor, name, kept) = (c.anchor, c.name.clone(), c.kept.take());
                *c = Chart { anchor, name, kept, ..chart };
                true
            })
        });
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.title.clone(), self.cat_title.clone(), self.val_title.clone(), self.min.clone(), self.max.clone(), self.num_fmt.clone()]
    }
}
