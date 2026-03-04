//! The Data tab's dialogs: Sort (several levels, by values, cell colour or
//! font colour, custom lists, case, left to right), a filter column's
//! drop-down with its Custom AutoFilter and Top 10 dialogs, Remove
//! Duplicates, and the Text to Columns wizard.
//!
//! They share this file's one key; `arg` says which dialog, and for the
//! filter's dialogs which column: the low four bits are the dialog, the next
//! four a preset, the rest the column.

use std::collections::HashSet;

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem, tick};
use aos_core::data::{
    CUSTOM_LISTS, ColumnFilter, ColumnKind, Condition, DateOrder, Dynamic, Op, SortKey, SortOn, SortState, Split,
};
use aos_core::{CellRef, Range, Rgb, Value};
use gpui::{AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, SharedString, Stateful, Window, div, prelude::*, px};

use super::{DialogHost, Panel, Unbuilt, panel_change};
use crate::controls::{Button, Checkbox, Choice, Select, TextInput};
use crate::filter;
use crate::state::{AppState, Dialog, Edit};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "sort";

const SORT: usize = 0;
const DUPLICATES: usize = 1;
const TEXT_COLUMNS: usize = 2;
const FILTER: usize = 3;
const CUSTOM: usize = 4;
const TOP10: usize = 5;

/// Custom AutoFilter presets past the single comparisons (which are indexes
/// into `OPS`): Between, and the column's own filter as it is.
const BETWEEN: usize = 12;
const AS_IS: usize = 15;

fn show(s: &mut AppState, dialog: usize, preset: usize, col: u32) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg: dialog | preset << 4 | (col as usize) << 8 });
}

/// Open the Sort dialog, as Data > Sort and Home > Custom Sort do.
pub fn open(s: &mut AppState) {
    show(s, SORT, 0, 0);
}

/// Data > Remove Duplicates.
pub fn open_remove_duplicates(s: &mut AppState) {
    show(s, DUPLICATES, 0, 0);
}

/// Data > Text to Columns: refused, as Excel refuses it, for more than one
/// column.
pub fn open_text_to_columns(s: &mut AppState) {
    if s.selection.current().cols() > 1 {
        s.dialog = Some(Dialog::Message {
            title: "Text to Columns".into(),
            body: "Text to Columns can convert only one column at a time. The range can be many rows tall but no more than one column wide. Try again by selecting cells in one column only.".into(),
        });
    } else {
        show(s, TEXT_COLUMNS, 0, 0);
    }
}

/// A filter column's drop-down.
pub fn open_filter(s: &mut AppState, col: u32) {
    show(s, FILTER, 0, col);
}

/// The dialog `arg` names, as it opens.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (dialog, preset, col) = (arg & 15, (arg >> 4) & 15, (arg >> 8) as u32);
    let filtered = host.shared().state.read(cx).sheet_ref().filter.is_some();
    match dialog {
        DUPLICATES => Box::new(DuplicatesPanel::new(host, cx)),
        TEXT_COLUMNS => Box::new(TextColumnsPanel::new(host, window, cx)),
        FILTER | CUSTOM | TOP10 if !filtered => Box::new(Unbuilt("Filter")),
        FILTER => Box::new(FilterPanel::new(col, host, window, cx)),
        CUSTOM => Box::new(CustomPanel::new(col, preset, host, window, cx)),
        TOP10 => Box::new(Top10Panel::new(col, host, window, cx)),
        _ => Box::new(SortPanel::new(host, cx)),
    }
}

// ------------------------------------------------------------- helpers

/// What a column holds, for the words its menus use.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Number,
    Date,
}

fn column_kind(s: &AppState, col: u32, rows: std::ops::RangeInclusive<u32>) -> Kind {
    let (mut text, mut number, mut date) = (0, 0, 0);
    for row in rows {
        let c = CellRef::new(row, col);
        match s.book.value(s.sheet, c) {
            Value::Number(_) if aos_core::numfmt::is_date_format(s.book.style_at(s.sheet, c).format_code()) => date += 1,
            Value::Number(_) => number += 1,
            Value::Text(_) => text += 1,
            _ => {}
        }
    }
    if text >= number + date {
        Kind::Text
    } else if date > number {
        Kind::Date
    } else {
        Kind::Number
    }
}

/// Ascending and descending, in the words Excel uses for a kind of column.
fn order_words(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Text => ("A to Z", "Z to A"),
        Kind::Number => ("Smallest to Largest", "Largest to Smallest"),
        Kind::Date => ("Oldest to Newest", "Newest to Oldest"),
    }
}

/// A column's name: its heading, or "Column B".
fn column_title(s: &AppState, header: Option<u32>, col: u32) -> String {
    let title = header.map(|row| s.book.view(s.sheet, CellRef::new(row, col)).text).unwrap_or_default();
    if title.trim().is_empty() { format!("Column {}", aos_core::col_name(col)) } else { title }
}

/// A click that closes the dialog, gives the keyboard back to the sheet and
/// makes one change, which may open another dialog.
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

/// A row of a drop-down menu.
fn menu_row(id: impl Into<ElementId>, glyph: &str, label: impl Into<SharedString>, enabled: bool, c: Colours, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(6.0))
        .py(px(4.0))
        .rounded(px(3.0))
        .when(enabled, |d| d.cursor_pointer().hover(move |d| d.bg(c.hover)))
        .when(!enabled, |d| d.text_color(c.ink_faint))
        .child(div().w(px(14.0)).flex_none().child(crate::icons::icon(glyph, 13.0, cx)))
        .child(div().flex_1().child(label.into()))
}

fn rule(c: Colours) -> Div {
    div().h(px(1.0)).my(px(4.0)).bg(c.line)
}

/// A tick box with its words after it.
fn ticked(
    id: impl Into<ElementId>,
    on: bool,
    label: impl Into<SharedString>,
    change: impl Fn(&str, &mut Window, &mut App) + 'static,
) -> Checkbox {
    Checkbox::new(id, on).label(label).on_toggle(move |on, window, cx| change(if on { "1" } else { "" }, window, cx))
}

/// One of a few, drawn as a row of ticks of which one is on.
fn choose<P: Panel>(
    id: &'static str,
    options: &[(&str, bool)],
    pick: impl Fn(&mut P, usize) + Copy + 'static,
    c: Colours,
    cx: &mut Context<DialogHost>,
) -> Div {
    let mut row = div().flex().flex_wrap().items_center().gap(px(14.0));
    for (i, (label, on)) in options.iter().enumerate() {
        let change = panel_change(cx, move |p: &mut P, _| pick(p, i));
        row = row.child(
            div()
                .id((id, i))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .on_click(move |_, window, cx| change("", window, cx))
                .child(tick(*on, c, cx))
                .child(label.to_string()),
        );
    }
    row
}

fn colour_value(c: Option<Rgb>) -> String {
    c.map(|c| format!("{c:06X}")).unwrap_or_else(|| "none".into())
}

fn parse_colour(v: &str) -> Option<Rgb> {
    u32::from_str_radix(v, 16).ok()
}

// --------------------------------------------------------------- Sort

/// One level of the Sort dialog.
#[derive(Clone)]
struct Level {
    index: u32,
    /// 0 cell values, 1 cell colour, 2 font colour.
    on: usize,
    /// For values: "asc", "desc", or a custom list "l<i>" or reversed "r<i>".
    order: String,
    /// For a colour: which, and On Bottom rather than On Top.
    colour: Option<Rgb>,
    bottom: bool,
}

impl Level {
    fn new(index: u32) -> Self {
        Level { index, on: 0, order: "asc".into(), colour: None, bottom: false }
    }

    fn from_key(k: &SortKey) -> Self {
        let (on, colour) = match k.on {
            SortOn::Values => (0, None),
            SortOn::CellColor(c) => (1, c),
            SortOn::FontColor(c) => (2, c),
        };
        let list = k
            .list
            .as_ref()
            .and_then(|l| CUSTOM_LISTS.iter().position(|b| b.iter().copied().eq(l.iter().map(String::as_str))));
        let order = match (list, k.descending) {
            (Some(i), false) => format!("l{i}"),
            (Some(i), true) => format!("r{i}"),
            (None, false) => "asc".into(),
            (None, true) => "desc".into(),
        };
        Level { index: k.index, on, order, colour, bottom: k.descending }
    }

    fn key(&self) -> SortKey {
        match self.on {
            1 => SortKey { on: SortOn::CellColor(self.colour), ..SortKey::values(self.index, self.bottom) },
            2 => SortKey { on: SortOn::FontColor(self.colour), ..SortKey::values(self.index, self.bottom) },
            _ => {
                let list = self.order.get(1..).and_then(|i| i.parse::<usize>().ok()).and_then(|i| CUSTOM_LISTS.get(i));
                SortKey {
                    list: list.map(|l| l.iter().map(|s| s.to_string()).collect()),
                    ..SortKey::values(self.index, self.order == "desc" || self.order.starts_with('r'))
                }
            }
        }
    }
}

struct SortPanel {
    /// The data, headers included.
    range: Range,
    header: bool,
    columns: bool,
    case: bool,
    levels: Vec<Level>,
    selected: usize,
    options: bool,
}

impl SortPanel {
    /// The dialog as it opens: the data around the selection, sorted by the
    /// selection's column, ascending, with a header if the first row looks
    /// like one; or the filter's last sort when the data is the filter's.
    fn new(host: &mut DialogHost, cx: &mut Context<'_, DialogHost>) -> Self {
        let s = host.shared().state.read(cx);
        let range = s.data_region();
        let header = s.looks_like_header(range);
        let column = s.selection.current().start.col.clamp(range.start.col, range.end.col);
        let kept = s.sheet_ref().filter.as_ref().filter(|f| f.range == range).and_then(|f| f.sort.clone());
        let mut panel =
            SortPanel { range, header, columns: false, case: false, levels: vec![Level::new(column)], selected: 0, options: false };
        if let Some(st) = kept.filter(|st| !st.keys.is_empty()) {
            panel.header = true;
            panel.columns = st.columns;
            panel.case = st.case_sensitive;
            panel.levels = st.keys.iter().map(Level::from_key).collect();
        }
        panel
    }

    /// The cells that move: the range without its header row.
    fn data(&self) -> Range {
        if self.header && !self.columns && self.range.rows() > 1 {
            Range::new(CellRef::new(self.range.start.row + 1, self.range.start.col), self.range.end)
        } else {
            self.range
        }
    }

    /// The columns (or, left to right, rows) a level can sort on.
    fn lines(&self) -> std::ops::RangeInclusive<u32> {
        if self.columns { self.range.start.row..=self.range.end.row } else { self.range.start.col..=self.range.end.col }
    }

    fn level_row(&self, i: usize, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> AnyElement {
        let c = *cx.colours();
        let level = self.levels[i].clone();
        let (lines, kind, colours) = {
            let s = host.shared().state.read(cx);
            let data = self.data();
            let header = (self.header && !self.columns).then_some(self.range.start.row);
            let lines: Vec<Choice> = self
                .lines()
                .map(|n| {
                    let label = if self.columns { format!("Row {}", n + 1) } else { column_title(s, header, n) };
                    Choice::new(n.to_string(), label)
                })
                .collect();
            let kind = if self.columns { Kind::Text } else { column_kind(s, level.index, data.start.row..=data.end.row) };
            let colours = if level.on == 0 || self.columns {
                Vec::new()
            } else {
                s.book.column_colours(s.sheet, level.index, data.start.row..=data.end.row, level.on == 2)
            };
            (lines, kind, colours)
        };
        let pick_line = panel_change(cx, move |p: &mut SortPanel, v| {
            if let Ok(n) = v.parse() {
                p.levels[i].index = n;
                p.levels[i].colour = None;
            }
        });
        let pick_on = panel_change(cx, move |p: &mut SortPanel, v| {
            p.levels[i].on = v.parse().unwrap_or(0);
            p.levels[i].colour = None;
        });
        let select = panel_change(cx, move |p: &mut SortPanel, _| p.selected = i);
        let mut row = div()
            .id(("sort-level", i))
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(6.0))
            .py(px(4.0))
            .rounded(px(3.0))
            .when(self.selected == i, |d| d.bg(c.accent_dim))
            .on_click(move |_, window, cx| select("", window, cx))
            .child(div().w(px(56.0)).flex_none().text_color(c.ink_soft).child(if i == 0 { "Sort by" } else { "Then by" }))
            .child(Select::new(("sort-col", i), level.index.to_string(), lines).width(150.0).on_change(pick_line))
            .child(
                Select::new(
                    ("sort-on", i),
                    level.on.to_string(),
                    vec![Choice::new("0", "Cell Values"), Choice::new("1", "Cell Color"), Choice::new("2", "Font Color")],
                )
                .width(110.0)
                .on_change(pick_on),
            );
        if level.on == 0 {
            let (up, down) = order_words(kind);
            let mut orders = vec![Choice::new("asc", up), Choice::new("desc", down)];
            for (n, list) in CUSTOM_LISTS.iter().enumerate() {
                orders.push(Choice::new(format!("l{n}"), list.join(", ")));
                orders.push(Choice::new(format!("r{n}"), list.iter().rev().copied().collect::<Vec<_>>().join(", ")));
            }
            let pick = panel_change(cx, move |p: &mut SortPanel, v| p.levels[i].order = v.to_string());
            row = row.child(Select::new(("sort-order", i), level.order.clone(), orders).width(170.0).on_change(pick));
        } else {
            let font = level.on == 2;
            let mut choices: Vec<Choice> =
                colours.iter().map(|&col| Choice::new(colour_value(col), filter::colour_name(col, font))).collect();
            if !colours.contains(&level.colour) {
                choices.insert(0, Choice::new(colour_value(level.colour), filter::colour_name(level.colour, font)));
            }
            let pick = panel_change(cx, move |p: &mut SortPanel, v| p.levels[i].colour = parse_colour(v));
            let place = panel_change(cx, move |p: &mut SortPanel, v| p.levels[i].bottom = v == "bottom");
            row = row
                .child(filter::swatch(level.colour, cx))
                .child(Select::new(("sort-colour", i), colour_value(level.colour), choices).width(90.0).on_change(pick))
                .child(
                    Select::new(
                        ("sort-place", i),
                        if level.bottom { "bottom" } else { "top" },
                        vec![Choice::new("top", "On Top"), Choice::new("bottom", "On Bottom")],
                    )
                    .width(90.0)
                    .on_change(place),
                );
        }
        row.into_any_element()
    }
}

impl Panel for SortPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let add = panel_change(cx, |p: &mut SortPanel, _| {
            let next = p.levels.last().map(|l| l.index).unwrap_or(p.range.start.col);
            p.levels.push(Level::new(next));
            p.selected = p.levels.len() - 1;
        });
        let delete = panel_change(cx, |p: &mut SortPanel, _| {
            if p.levels.len() > 1 {
                p.levels.remove(p.selected);
                p.selected = p.selected.min(p.levels.len() - 1);
            }
        });
        let copy = panel_change(cx, |p: &mut SortPanel, _| {
            let level = p.levels[p.selected].clone();
            p.levels.insert(p.selected + 1, level);
            p.selected += 1;
        });
        let up = panel_change(cx, |p: &mut SortPanel, _| {
            if p.selected > 0 {
                p.levels.swap(p.selected, p.selected - 1);
                p.selected -= 1;
            }
        });
        let down = panel_change(cx, |p: &mut SortPanel, _| {
            if p.selected + 1 < p.levels.len() {
                p.levels.swap(p.selected, p.selected + 1);
                p.selected += 1;
            }
        });
        let options = panel_change(cx, |p: &mut SortPanel, _| p.options = !p.options);
        let header = panel_change(cx, |p: &mut SortPanel, _| p.header = !p.header);
        let case = panel_change(cx, |p: &mut SortPanel, _| p.case = !p.case);
        let orient = panel_change(cx, |p: &mut SortPanel, v| {
            p.columns = v == "cols";
            let first = if p.columns { p.range.start.row } else { p.range.start.col };
            p.levels = vec![Level::new(first)];
            p.selected = 0;
        });
        let n = self.levels.len();
        let tools = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .mb(px(8.0))
            .child(Button::new("sort-add", "Add Level").icon("plus").on_click(move |_, w, cx| add("", w, cx)))
            .child(Button::new("sort-delete", "Delete Level").icon("trash").disabled(n < 2).on_click(move |_, w, cx| delete("", w, cx)))
            .child(Button::new("sort-copy", "Copy Level").icon("copy").on_click(move |_, w, cx| copy("", w, cx)))
            .child(
                Button::icon_only("sort-up", "caret-up")
                    .tooltip("Move Up")
                    .disabled(self.selected == 0)
                    .on_click(move |_, w, cx| up("", w, cx)),
            )
            .child(
                Button::icon_only("sort-down", "caret-down")
                    .tooltip("Move Down")
                    .disabled(self.selected + 1 >= n)
                    .on_click(move |_, w, cx| down("", w, cx)),
            )
            .child(Button::new("sort-options", "Options...").selected(self.options).on_click(move |_, w, cx| options("", w, cx)))
            .child(div().flex_1())
            .when(!self.columns, |d| d.child(ticked("sort-header", self.header, "My data has headers", header)));
        let mut levels = div().id("sort-levels").flex().flex_col().gap(px(2.0)).max_h(px(260.0)).overflow_y_scroll();
        for i in 0..n {
            levels = levels.child(self.level_row(i, host, cx));
        }
        let body = div()
            .child(div().text_color(c.ink_soft).mb(px(8.0)).child(format!("Sorting {}", self.data().a1())))
            .child(tools)
            .child(levels)
            .when(self.options, |d| {
                d.child(rule(c)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(16.0))
                        .child(ticked("sort-case", self.case, "Case sensitive", case))
                        .child(
                            Select::new(
                                "sort-orient",
                                if self.columns { "cols" } else { "rows" },
                                vec![Choice::new("rows", "Sort top to bottom"), Choice::new("cols", "Sort left to right")],
                            )
                            .width(170.0)
                            .on_change(orient),
                        ),
                )
            });
        Shape::new("Sort", 640.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let state = SortState {
            range: self.data(),
            columns: self.columns,
            case_sensitive: self.case,
            keys: self.levels.iter().map(Level::key).collect(),
        };
        shared.state.edit(cx, |s| {
            let sheet = s.sheet;
            if !s.allowed(aos_core::protect::Act::Sort(state.range)) {
                return;
            }
            s.apply(|b| b.sort_by_keys(sheet, &state));
            s.note(format!("Sorted {}", state.range.a1()));
        });
        true
    }
}

// ----------------------------------------------------- filter drop-down

/// The parts of the drop-down that open as Excel's submenus do.
#[derive(Clone, Copy, PartialEq)]
enum Section {
    SortColour,
    FilterColour,
    Criteria,
}

/// What a row of Text, Number or Date Filters does.
#[derive(Clone, Copy)]
enum Pick {
    Custom(usize),
    Top10,
    Dynamic(Dynamic),
}

struct FilterPanel {
    col: u32,
    name: String,
    kind: Kind,
    values: Vec<String>,
    ticked: HashSet<String>,
    search: Entity<TextInput>,
    section: Option<Section>,
    fills: Vec<Option<Rgb>>,
    fonts: Vec<Option<Rgb>>,
    filtered: bool,
}

impl FilterPanel {
    fn new(col: u32, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Self {
        let (name, kind, values, ticked, fills, fonts, filtered) = {
            let s = host.shared().state.read(cx);
            let sheet = s.sheet;
            let f = s.sheet_ref().filter.clone().unwrap_or_else(|| aos_core::AutoFilter::new(Range::cell(CellRef::new(0, col))));
            let data = f.range.start.row + 1..=f.range.end.row;
            let values = s.book.filter_choices(sheet, col);
            let ticked: HashSet<String> = match f.keep.get(&col) {
                Some(k) => k.iter().cloned().collect(),
                None if f.criteria.contains_key(&col) => data
                    .clone()
                    .filter(|&r| !s.sheet_ref().rows.is_hidden(r))
                    .map(|r| s.book.view(sheet, CellRef::new(r, col)).text)
                    .collect(),
                None => values.iter().cloned().collect(),
            };
            (
                column_title(s, Some(f.range.start.row), col),
                column_kind(s, col, data.clone()),
                values,
                ticked,
                s.book.column_colours(sheet, col, data.clone(), false),
                s.book.column_colours(sheet, col, data, true),
                s.book.column_filtered(sheet, col),
            )
        };
        let search = host.input("Search", "", window, cx);
        FilterPanel { col, name, kind, values, ticked, search, section: None, fills, fonts, filtered }
    }

    /// The values the search leaves in the list.
    fn shown(&self, cx: &App) -> Vec<String> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        self.values.iter().filter(|v| query.is_empty() || label(v).to_lowercase().contains(&query)).cloned().collect()
    }

    /// Text, Number or Date Filters, as Excel's submenu lists them.
    fn criteria_rows(&self) -> Vec<(String, Pick)> {
        let custom = |label: &str, preset: usize| (label.to_string(), Pick::Custom(preset));
        let mut rows = match self.kind {
            Kind::Text => vec![
                custom("Equals...", 0),
                custom("Does Not Equal...", 1),
                custom("Begins With...", 6),
                custom("Ends With...", 8),
                custom("Contains...", 10),
                custom("Does Not Contain...", 11),
            ],
            Kind::Number => vec![
                custom("Equals...", 0),
                custom("Does Not Equal...", 1),
                custom("Greater Than...", 2),
                custom("Greater Than Or Equal To...", 3),
                custom("Less Than...", 4),
                custom("Less Than Or Equal To...", 5),
                custom("Between...", BETWEEN),
                ("Top 10...".into(), Pick::Top10),
                ("Above Average".into(), Pick::Dynamic(Dynamic::AboveAverage)),
                ("Below Average".into(), Pick::Dynamic(Dynamic::BelowAverage)),
            ],
            Kind::Date => {
                let mut rows =
                    vec![custom("Equals...", 0), custom("Before...", 4), custom("After...", 2), custom("Between...", BETWEEN)];
                rows.extend(Dynamic::PERIODS.iter().map(|d| (d.label(), Pick::Dynamic(*d))));
                rows.extend((1..=4).map(|q| (format!("All Dates in Quarter {q}"), Pick::Dynamic(Dynamic::Quarter(q)))));
                rows.extend(
                    (1..=12).map(|m| (format!("All Dates in {}", Dynamic::Month(m).label()), Pick::Dynamic(Dynamic::Month(m)))),
                );
                rows
            }
        };
        rows.push(custom("Custom Filter...", AS_IS));
        rows
    }

    /// The colours to sort or filter by, fills or text.
    fn colour_rows(&self, font: bool, sort: bool, shared: &Shared, c: Colours, cx: &App) -> Div {
        let col = self.col;
        let list = if font { &self.fonts } else { &self.fills };
        let mut out = div()
            .flex()
            .flex_col()
            .pl(px(20.0))
            .child(div().text_size(px(11.0)).text_color(c.ink_soft).child(if font { "Font Color" } else { "Cell Color" }));
        for (i, &colour) in list.iter().enumerate() {
            let id = SharedString::from(format!("flt-{}-{}-{i}", if sort { "sort" } else { "filter" }, if font { "font" } else { "fill" }));
            let row = menu_row(id, "palette", filter::colour_name(colour, font), true, c, cx).child(filter::swatch(colour, cx));
            out = out.child(if sort {
                let on = if font { SortOn::FontColor(colour) } else { SortOn::CellColor(colour) };
                row.on_click(run(shared, move |s| filter::sort_column(s, col, on, false)))
            } else {
                let by = ColumnFilter::Color { font, color: colour };
                row.on_click(run(shared, move |s| filter::apply_column(s, col, None, Some(by.clone()))))
            });
        }
        out
    }
}

/// Open or close one of the drop-down's parts.
fn toggle(cx: &mut Context<DialogHost>, section: Section) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let change = panel_change(cx, move |p: &mut FilterPanel, _| {
        p.section = if p.section == Some(section) { None } else { Some(section) };
    });
    move |_, window, cx| change("", window, cx)
}

/// How a value is listed: blanks as Excel lists them.
fn label(v: &str) -> String {
    if v.is_empty() { "(Blanks)".into() } else { v.to_string() }
}

impl Panel for FilterPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let shared = host.shared().clone();
        let col = self.col;
        let (up, down) = order_words(self.kind);
        let (two_fills, two_fonts) = (self.fills.len() > 1, self.fonts.len() > 1);
        let colours = two_fills || two_fonts;
        let what = match self.kind {
            Kind::Text => "Text Filters",
            Kind::Number => "Number Filters",
            Kind::Date => "Date Filters",
        };

        let sort_colour = toggle(cx, Section::SortColour);
        let filter_colour = toggle(cx, Section::FilterColour);
        let criteria = toggle(cx, Section::Criteria);
        let mut menu = div()
            .flex()
            .flex_col()
            .child(
                menu_row("flt-asc", "sort-asc", format!("Sort {up}"), true, c, cx)
                    .on_click(run(&shared, move |s| filter::sort_column(s, col, SortOn::Values, false))),
            )
            .child(
                menu_row("flt-desc", "sort-desc", format!("Sort {down}"), true, c, cx)
                    .on_click(run(&shared, move |s| filter::sort_column(s, col, SortOn::Values, true))),
            )
            .child(menu_row("flt-sort-colour", "palette", "Sort by Color", colours, c, cx).when(colours, |d| d.on_click(sort_colour)));
        if self.section == Some(Section::SortColour) {
            menu = menu
                .when(two_fills, |d| d.child(self.colour_rows(false, true, &shared, c, cx)))
                .when(two_fonts, |d| d.child(self.colour_rows(true, true, &shared, c, cx)));
        }
        menu = menu
            .child(rule(c))
            .child(
                menu_row("flt-clear", "clear", format!("Clear Filter From \"{}\"", self.name), self.filtered, c, cx)
                    .when(self.filtered, |d| d.on_click(run(&shared, move |s| filter::apply_column(s, col, None, None)))),
            )
            .child(
                menu_row("flt-by-colour", "fill-color", "Filter by Color", colours, c, cx)
                    .when(colours, |d| d.on_click(filter_colour)),
            );
        if self.section == Some(Section::FilterColour) {
            menu = menu
                .when(two_fills, |d| d.child(self.colour_rows(false, false, &shared, c, cx)))
                .when(two_fonts, |d| d.child(self.colour_rows(true, false, &shared, c, cx)));
        }
        menu = menu.child(menu_row("flt-criteria", "filter", what, true, c, cx).on_click(criteria));
        if self.section == Some(Section::Criteria) {
            let mut list = div().id("flt-criteria-list").flex().flex_col().pl(px(20.0)).max_h(px(180.0)).overflow_y_scroll();
            for (i, (text, pick)) in self.criteria_rows().into_iter().enumerate() {
                list = list.child(menu_row(("flt-pick", i), "filter", text, true, c, cx).on_click(run(&shared, move |s| {
                    match pick {
                        Pick::Custom(preset) => show(s, CUSTOM, preset, col),
                        Pick::Top10 => show(s, TOP10, 0, col),
                        Pick::Dynamic(d) => filter::apply_column(s, col, None, Some(ColumnFilter::Dynamic(d))),
                    }
                })));
            }
            menu = menu.child(list);
        }

        // The value list, with (Select All) over it.
        let shown = self.shown(cx);
        let all = !shown.is_empty() && shown.iter().all(|v| self.ticked.contains(v));
        let everything = shown.clone();
        let select_all = panel_change(cx, move |p: &mut FilterPanel, on| {
            for v in &everything {
                if on == "1" {
                    p.ticked.insert(v.clone());
                } else {
                    p.ticked.remove(v);
                }
            }
        });
        let mut list = div()
            .id("flt-values")
            .flex()
            .flex_col()
            .gap(px(3.0))
            .p(px(6.0))
            .h(px(190.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0))
            .child(ticked("flt-all", all, "(Select All)", select_all));
        for (i, v) in shown.iter().enumerate() {
            let value = v.clone();
            let change = panel_change(cx, move |p: &mut FilterPanel, on| {
                if on == "1" {
                    p.ticked.insert(value.clone());
                } else {
                    p.ticked.remove(&value);
                }
            });
            list = list.child(ticked(("flt-v", i), self.ticked.contains(v), label(v), change));
        }
        let body = div()
            .flex()
            .flex_col()
            .child(menu)
            .child(rule(c))
            .child(div().mb(px(6.0)).flex().child(grow(self.search.clone())))
            .child(list);
        Shape::new(format!("Filter: {}", self.name), 340.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    /// Keep what is ticked of what the search shows; everything ticked with
    /// no search clears the column's filter.
    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let searching = !self.search.read(cx).text().trim().is_empty();
        let keep: Vec<String> = self.shown(cx).into_iter().filter(|v| self.ticked.contains(v)).collect();
        if keep.is_empty() {
            return false;
        }
        let everything = !searching && keep.len() == self.values.len();
        let col = self.col;
        shared.state.edit(cx, |s| filter::apply_column(s, col, (!everything).then_some(keep), None));
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.search.clone()]
    }
}

// ---------------------------------------------------- Custom AutoFilter

/// One comparison as the Custom AutoFilter dialog offers it: the
/// comparison, and the wildcards it puts around what is typed.
struct UiOp {
    label: &'static str,
    /// The words for a date column.
    date: &'static str,
    op: Op,
    lead: bool,
    trail: bool,
}

const OPS: [UiOp; 12] = [
    UiOp { label: "equals", date: "equals", op: Op::Equal, lead: false, trail: false },
    UiOp { label: "does not equal", date: "does not equal", op: Op::NotEqual, lead: false, trail: false },
    UiOp { label: "is greater than", date: "is after", op: Op::Greater, lead: false, trail: false },
    UiOp { label: "is greater than or equal to", date: "is after or equal to", op: Op::GreaterOrEqual, lead: false, trail: false },
    UiOp { label: "is less than", date: "is before", op: Op::Less, lead: false, trail: false },
    UiOp { label: "is less than or equal to", date: "is before or equal to", op: Op::LessOrEqual, lead: false, trail: false },
    UiOp { label: "begins with", date: "begins with", op: Op::Equal, lead: false, trail: true },
    UiOp { label: "does not begin with", date: "does not begin with", op: Op::NotEqual, lead: false, trail: true },
    UiOp { label: "ends with", date: "ends with", op: Op::Equal, lead: true, trail: false },
    UiOp { label: "does not end with", date: "does not end with", op: Op::NotEqual, lead: true, trail: false },
    UiOp { label: "contains", date: "contains", op: Op::Equal, lead: true, trail: true },
    UiOp { label: "does not contain", date: "does not contain", op: Op::NotEqual, lead: true, trail: true },
];

/// No second comparison.
const NO_OP: usize = OPS.len();

fn to_condition(i: usize, text: &str) -> Condition {
    let o = &OPS[i];
    Condition::new(o.op, format!("{}{text}{}", if o.lead { "*" } else { "" }, if o.trail { "*" } else { "" }))
}

/// A stored comparison as the dialog shows it: which of `OPS`, and what is
/// typed.
fn from_condition(c: &Condition) -> (usize, String) {
    let v = c.value.as_str();
    let wild = matches!(c.op, Op::Equal | Op::NotEqual) && v.chars().count() > 1;
    let lead = wild && v.starts_with('*');
    let trail = wild && v.ends_with('*') && !v.ends_with("~*");
    let plain = OPS.iter().position(|o| o.op == c.op && !o.lead && !o.trail).unwrap_or(0);
    match OPS.iter().position(|o| o.op == c.op && o.lead == lead && o.trail == trail) {
        Some(i) if lead || trail => (i, v[lead as usize..v.len() - trail as usize].to_string()),
        _ => (plain, v.to_string()),
    }
}

struct CustomPanel {
    col: u32,
    name: String,
    date: bool,
    ops: [usize; 2],
    values: [Entity<TextInput>; 2],
    and: bool,
}

impl CustomPanel {
    fn new(col: u32, preset: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Self {
        let (name, date, existing) = {
            let s = host.shared().state.read(cx);
            let f = s.sheet_ref().filter.as_ref();
            let header = f.map(|f| f.range.start.row);
            let existing = f.and_then(|f| f.criteria.get(&col)).and_then(|c| match c {
                ColumnFilter::Custom { and, conditions } => Some((*and, conditions.clone())),
                _ => None,
            });
            let date = f.is_some_and(|f| column_kind(s, col, f.range.start.row + 1..=f.range.end.row) == Kind::Date);
            (column_title(s, header, col), date, existing)
        };
        let (ops, texts, and) = match (preset, existing) {
            (BETWEEN, _) => ([3, 5], [String::new(), String::new()], true),
            (AS_IS, Some((and, conditions))) => {
                let mut ops = [0, NO_OP];
                let mut texts = [String::new(), String::new()];
                for (i, c) in conditions.iter().take(2).enumerate() {
                    (ops[i], texts[i]) = from_condition(c);
                }
                (ops, texts, and)
            }
            (p, _) if p < OPS.len() => ([p, NO_OP], [String::new(), String::new()], true),
            _ => ([0, NO_OP], [String::new(), String::new()], true),
        };
        let [a, b] = texts;
        let values = [host.input("Value", a, window, cx), host.input("Value", b, window, cx)];
        CustomPanel { col, name, date, ops, values, and }
    }

    fn choices(&self, none: bool) -> Vec<Choice> {
        let mut out: Vec<Choice> =
            OPS.iter().enumerate().map(|(i, o)| Choice::new(i.to_string(), if self.date { o.date } else { o.label })).collect();
        if none {
            out.insert(0, Choice::new(NO_OP.to_string(), "(none)"));
        }
        out
    }
}

impl Panel for CustomPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let pick_first = panel_change(cx, |p: &mut CustomPanel, v| p.ops[0] = v.parse().unwrap_or(0));
        let pick_second = panel_change(cx, |p: &mut CustomPanel, v| p.ops[1] = v.parse().unwrap_or(NO_OP));
        let row = |i: usize, select: Select| {
            div().flex().items_center().gap(px(8.0)).mb(px(8.0)).child(select).child(grow(self.values[i].clone()))
        };
        let first = Select::new("custom-op-0", self.ops[0].to_string(), self.choices(false)).width(200.0).on_change(pick_first);
        let second = Select::new("custom-op-1", self.ops[1].to_string(), self.choices(true)).width(200.0).on_change(pick_second);
        let joins = choose("custom-join", &[("And", self.and), ("Or", !self.and)], |p: &mut CustomPanel, i| p.and = i == 0, c, cx);
        let body = div()
            .child(div().mb(px(10.0)).child(format!("Show rows where: {}", self.name)))
            .child(row(0, first))
            .child(div().mb(px(8.0)).pl(px(12.0)).child(joins))
            .child(row(1, second))
            .child(hint("Use ? to represent any single character. Use * to represent any series of characters.", c));
        Shape::new("Custom AutoFilter", 480.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let mut conditions = Vec::new();
        for i in 0..2 {
            let text = self.values[i].read(cx).text().to_string();
            if self.ops[i] < NO_OP && (i == 0 || !text.trim().is_empty()) {
                conditions.push(to_condition(self.ops[i], text.trim()));
            }
        }
        let (col, and) = (self.col, self.and);
        shared.state.edit(cx, |s| filter::apply_column(s, col, None, Some(ColumnFilter::Custom { and, conditions })));
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.values.to_vec()
    }
}

// --------------------------------------------------------------- Top 10

struct Top10Panel {
    col: u32,
    top: bool,
    percent: bool,
    count: Entity<TextInput>,
    error: Option<String>,
}

impl Top10Panel {
    fn new(col: u32, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Self {
        let kept = host.shared().state.read(cx).sheet_ref().filter.as_ref().and_then(|f| match f.criteria.get(&col) {
            Some(ColumnFilter::Top10 { top, percent, value }) => Some((*top, *percent, *value)),
            _ => None,
        });
        let (top, percent, value) = kept.unwrap_or((true, false, 10.0));
        let count = host.input("Count", value.to_string(), window, cx);
        Top10Panel { col, top, percent, count, error: None }
    }
}

impl Panel for Top10Panel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let pick_end = panel_change(cx, |p: &mut Top10Panel, v| p.top = v == "top");
        let pick_unit = panel_change(cx, |p: &mut Top10Panel, v| p.percent = v == "percent");
        let body = div()
            .child(div().mb(px(10.0)).child("Show"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Select::new("top10-end", if self.top { "top" } else { "bottom" }, vec![Choice::new("top", "Top"), Choice::new("bottom", "Bottom")])
                            .width(100.0)
                            .on_change(pick_end),
                    )
                    .child(div().w(px(80.0)).child(self.count.clone()))
                    .child(
                        Select::new(
                            "top10-unit",
                            if self.percent { "percent" } else { "items" },
                            vec![Choice::new("items", "Items"), Choice::new("percent", "Percent")],
                        )
                        .width(110.0)
                        .on_change(pick_unit),
                    ),
            )
            .when_some(self.error.clone(), |d, e| d.child(problem(e, c)));
        Shape::new("Top 10 AutoFilter", 380.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let most = if self.percent { 100.0 } else { 500.0 };
        let value = match self.count.read(cx).text().trim().parse::<f64>() {
            Ok(v) if (1.0..=most).contains(&v) => v.floor(),
            _ => {
                self.error = Some(format!("Enter a whole number from 1 to {most}."));
                return false;
            }
        };
        let (col, top, percent) = (self.col, self.top, self.percent);
        shared.state.edit(cx, |s| filter::apply_column(s, col, None, Some(ColumnFilter::Top10 { top, percent, value })));
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.count.clone()]
    }
}

// ---------------------------------------------------- Remove Duplicates

struct DuplicatesPanel {
    range: Range,
    header: bool,
    ticked: Vec<bool>,
}

impl DuplicatesPanel {
    fn new(host: &mut DialogHost, cx: &mut Context<'_, DialogHost>) -> Self {
        let s = host.shared().state.read(cx);
        let range = s.data_region();
        DuplicatesPanel { range, header: s.looks_like_header(range), ticked: vec![true; range.cols() as usize] }
    }
}

impl Panel for DuplicatesPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let titles: Vec<String> = {
            let s = host.shared().state.read(cx);
            let header = self.header.then_some(self.range.start.row);
            (self.range.start.col..=self.range.end.col).map(|col| column_title(s, header, col)).collect()
        };
        let all = panel_change(cx, |p: &mut DuplicatesPanel, _| p.ticked.iter_mut().for_each(|t| *t = true));
        let none = panel_change(cx, |p: &mut DuplicatesPanel, _| p.ticked.iter_mut().for_each(|t| *t = false));
        let header = panel_change(cx, |p: &mut DuplicatesPanel, _| p.header = !p.header);
        let mut list = div()
            .id("dup-columns")
            .flex()
            .flex_col()
            .gap(px(3.0))
            .p(px(6.0))
            .max_h(px(220.0))
            .overflow_y_scroll()
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0));
        for (i, title) in titles.into_iter().enumerate() {
            let change = panel_change(cx, move |p: &mut DuplicatesPanel, on| p.ticked[i] = on == "1");
            list = list.child(ticked(("dup-col", i), self.ticked[i], title, change));
        }
        let body = div()
            .child(div().mb(px(10.0)).child("To delete duplicate values, select one or more columns that contain duplicates."))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .mb(px(8.0))
                    .child(Button::new("dup-all", "Select All").on_click(move |_, w, cx| all("", w, cx)))
                    .child(Button::new("dup-none", "Unselect All").on_click(move |_, w, cx| none("", w, cx)))
                    .child(div().flex_1())
                    .child(ticked("dup-header", self.header, "My data has headers", header)),
            )
            .child(list);
        Shape::new("Remove Duplicates", 420.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    /// Remove them, then say what was done, as Excel does, in a message.
    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let cols: Vec<u32> = (self.range.start.col..=self.range.end.col).zip(&self.ticked).filter(|(_, on)| **on).map(|(c, _)| c).collect();
        if cols.is_empty() {
            return false;
        }
        let (range, header) = (self.range, self.header);
        shared.state.edit(cx, |s| {
            let sheet = s.sheet;
            let (removed, left) = s.apply(|b| b.remove_duplicates(sheet, range, &cols, header));
            let body = if removed == 0 {
                "No duplicate values found.".to_string()
            } else {
                format!("{removed} duplicate values found and removed; {left} unique values remain.")
            };
            s.dialog = Some(Dialog::Message { title: "Remove Duplicates".into(), body });
        });
        // The message stands in the dialog's place.
        false
    }
}

// ------------------------------------------------------ Text to Columns

struct TextColumnsPanel {
    source: Range,
    /// The first lines, for the preview.
    lines: Vec<String>,
    step: u8,
    fixed: bool,
    tab: bool,
    semicolon: bool,
    comma: bool,
    space: bool,
    other: bool,
    other_char: Entity<TextInput>,
    consecutive: bool,
    /// 0 double quote, 1 single quote, 2 none.
    qualifier: usize,
    breaks: Entity<TextInput>,
    kinds: Vec<ColumnKind>,
    column: usize,
    dest: Entity<TextInput>,
    error: Option<String>,
}

impl TextColumnsPanel {
    fn new(host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Self {
        let (source, lines) = {
            let s = host.shared().state.read(cx);
            let sel = s.selection.current();
            let col = sel.start.col;
            let rows = if sel.rows() == 1 {
                let region = s.data_region();
                region.start.row..=region.end.row
            } else {
                let last = s.sheet_ref().used_range().map_or(sel.start.row, |u| u.end.row.max(sel.start.row));
                sel.start.row..=sel.end.row.min(last)
            };
            let source = Range::new(CellRef::new(*rows.start(), col), CellRef::new(*rows.end(), col));
            let lines: Vec<String> = rows.take(8).map(|r| s.book.view(s.sheet, CellRef::new(r, col)).text).collect();
            (source, lines)
        };
        let has = |ch: char| lines.iter().any(|l| l.contains(ch));
        let tab = has('\t');
        let comma = !tab && has(',');
        let semicolon = !tab && !comma && has(';');
        let other_char = host.input("", "", window, cx);
        let breaks = host.input("Such as 5, 12", "", window, cx);
        let dest = host.input("Destination", source.start.a1(), window, cx);
        TextColumnsPanel {
            source,
            lines,
            step: 1,
            fixed: false,
            tab: tab || !(comma || semicolon),
            semicolon,
            comma,
            space: false,
            other: false,
            other_char,
            consecutive: false,
            qualifier: 0,
            breaks,
            kinds: Vec::new(),
            column: 0,
            dest,
            error: None,
        }
    }

    fn split(&self, cx: &App) -> Split {
        if self.fixed {
            let breaks = self.breaks.read(cx).text().split([',', ' ']).filter_map(|b| b.trim().parse().ok()).collect();
            return Split::Fixed { breaks };
        }
        let mut delimiters = Vec::new();
        for (on, ch) in [(self.tab, '\t'), (self.semicolon, ';'), (self.comma, ','), (self.space, ' ')] {
            if on {
                delimiters.push(ch);
            }
        }
        if self.other {
            delimiters.extend(self.other_char.read(cx).text().chars().next());
        }
        let qualifier = [Some('"'), Some('\''), None][self.qualifier.min(2)];
        Split::Delimited { delimiters, consecutive_as_one: self.consecutive, qualifier }
    }

    fn kind(&self, i: usize) -> ColumnKind {
        self.kinds.get(i).copied().unwrap_or(ColumnKind::General)
    }

    /// The first lines split as they will be, a column each, with what each
    /// column becomes over it on the last step.
    fn preview(&self, c: Colours, cx: &App) -> Stateful<Div> {
        let split = self.split(cx);
        let rows: Vec<Vec<String>> = self.lines.iter().map(|l| split.split(l)).collect();
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut table = div().flex().gap(px(1.0));
        for k in 0..width {
            let kind = match self.kind(k) {
                ColumnKind::General => "General".to_string(),
                ColumnKind::Text => "Text".to_string(),
                ColumnKind::Date(o) => o.label().to_string(),
                ColumnKind::Skip => "Skip Column".to_string(),
            };
            let chosen = self.step == 3 && k == self.column;
            let mut column = div()
                .w(px(96.0))
                .flex_none()
                .flex()
                .flex_col()
                .when(chosen, |d| d.bg(c.accent_dim))
                .when(self.step == 3, |d| d.child(div().px(px(4.0)).text_size(px(11.0)).text_color(c.ink_soft).child(kind)));
            for row in &rows {
                let text = row.get(k).cloned().unwrap_or_default();
                column = column.child(div().px(px(4.0)).overflow_hidden().whitespace_nowrap().text_size(px(11.5)).child(text));
            }
            table = table.child(column);
        }
        div()
            .id("ttc-preview")
            .mt(px(8.0))
            .p(px(4.0))
            .h(px(150.0))
            .overflow_scroll()
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0))
            .bg(c.paper)
            .child(table)
    }

    fn columns(&self, cx: &App) -> usize {
        let split = self.split(cx);
        self.lines.iter().map(|l| split.split(l).len()).max().unwrap_or(1)
    }
}

/// A tick box's change to one of the wizard's switches.
fn flip(cx: &mut Context<DialogHost>, f: fn(&mut TextColumnsPanel) -> &mut bool) -> impl Fn(&str, &mut Window, &mut App) + 'static {
    panel_change(cx, move |p: &mut TextColumnsPanel, on| *f(p) = on == "1")
}

impl Panel for TextColumnsPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let step = self.step;
        let mut body = div().child(div().text_color(c.ink_soft).mb(px(8.0)).child(format!(
            "Convert Text to Columns Wizard, step {step} of 3 ({})",
            self.source.a1()
        )));
        match step {
            1 => {
                body = body
                    .child(div().mb(px(6.0)).child("Choose the file type that best describes your data:"))
                    .child(choose(
                        "ttc-type",
                        &[
                            ("Delimited: characters such as commas or tabs separate each field", !self.fixed),
                            ("Fixed width: fields are aligned in columns with spaces between each field", self.fixed),
                        ],
                        |p: &mut TextColumnsPanel, i| p.fixed = i == 1,
                        c,
                        cx,
                    ));
            }
            2 if self.fixed => {
                body = body
                    .child(form_row("Column breaks at", c).child(grow(self.breaks.clone())))
                    .child(hint("Character positions from the start of the text, separated by commas.", c));
            }
            2 => {
                let qualifier = panel_change(cx, |p: &mut TextColumnsPanel, v| p.qualifier = v.parse().unwrap_or(0));
                body = body
                    .child(div().mb(px(6.0)).child("Delimiters"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(14.0))
                            .mb(px(8.0))
                            .child(ticked("ttc-tab", self.tab, "Tab", flip(cx, |p| &mut p.tab)))
                            .child(ticked("ttc-semicolon", self.semicolon, "Semicolon", flip(cx, |p| &mut p.semicolon)))
                            .child(ticked("ttc-comma", self.comma, "Comma", flip(cx, |p| &mut p.comma)))
                            .child(ticked("ttc-space", self.space, "Space", flip(cx, |p| &mut p.space)))
                            .child(ticked("ttc-other", self.other, "Other:", flip(cx, |p| &mut p.other)))
                            .child(div().w(px(40.0)).child(self.other_char.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .child(ticked("ttc-consecutive", self.consecutive, "Treat consecutive delimiters as one", flip(cx, |p| &mut p.consecutive)))
                            .child(div().text_color(c.ink_soft).child("Text qualifier"))
                            .child(
                                Select::new(
                                    "ttc-qualifier",
                                    self.qualifier.to_string(),
                                    vec![Choice::new("0", "\""), Choice::new("1", "'"), Choice::new("2", "{none}")],
                                )
                                .width(80.0)
                                .on_change(qualifier),
                            ),
                    );
            }
            _ => {
                let width = self.columns(cx);
                self.column = self.column.min(width.saturating_sub(1));
                let i = self.column;
                let kind = self.kind(i);
                let set = move |p: &mut TextColumnsPanel, k: ColumnKind| {
                    if p.kinds.len() <= i {
                        p.kinds.resize(i + 1, ColumnKind::General);
                    }
                    p.kinds[i] = k;
                };
                let order = match kind {
                    ColumnKind::Date(o) => o,
                    _ => DateOrder::Mdy,
                };
                let pick_column = panel_change(cx, |p: &mut TextColumnsPanel, v| p.column = v.parse().unwrap_or(0));
                let pick_order = panel_change(cx, move |p: &mut TextColumnsPanel, v| {
                    if let Some(o) = DateOrder::ALL.into_iter().find(|o| o.label() == v) {
                        set(p, ColumnKind::Date(o));
                    }
                });
                let kinds = choose(
                    "ttc-kind",
                    &[
                        ("General", kind == ColumnKind::General),
                        ("Text", kind == ColumnKind::Text),
                        ("Date", matches!(kind, ColumnKind::Date(_))),
                        ("Do not import column (skip)", kind == ColumnKind::Skip),
                    ],
                    move |p: &mut TextColumnsPanel, k| {
                        set(p, [ColumnKind::General, ColumnKind::Text, ColumnKind::Date(order), ColumnKind::Skip][k])
                    },
                    c,
                    cx,
                );
                body = body
                    .child(
                        form_row("Column", c).child(
                            Select::new(
                                "ttc-column",
                                i.to_string(),
                                (0..width).map(|k| Choice::new(k.to_string(), format!("Column {}", k + 1))).collect(),
                            )
                            .width(120.0)
                            .on_change(pick_column),
                        ),
                    )
                    .child(div().mb(px(8.0)).child(kinds))
                    .child(
                        form_row("Date order", c).child(
                            Select::new(
                                "ttc-order",
                                order.label(),
                                DateOrder::ALL.iter().map(|o| Choice::new(o.label(), o.label())).collect(),
                            )
                            .width(90.0)
                            .disabled(!matches!(kind, ColumnKind::Date(_)))
                            .on_change(pick_order),
                        ),
                    )
                    .child(form_row("Destination", c).child(grow(self.dest.clone())));
            }
        }
        body = body.child(self.preview(c, cx)).when_some(self.error.clone(), |d, e| d.child(problem(e, c)));
        let back = panel_change(cx, |p: &mut TextColumnsPanel, _| p.step = p.step.saturating_sub(1).max(1));
        let next = panel_change(cx, |p: &mut TextColumnsPanel, _| p.step = (p.step + 1).min(3));
        Shape::new("Convert Text to Columns", 600.0, body)
            .foot(host.cancel_button(cx))
            .spacer()
            .foot(Button::new("ttc-back", "< Back").disabled(step == 1).on_click(move |_, w, cx| back("", w, cx)))
            .foot(Button::new("ttc-next", "Next >").disabled(step == 3).on_click(move |_, w, cx| next("", w, cx)))
            .foot(host.ok_button("Finish", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let typed = self.dest.read(cx).text().to_string();
        let plain = typed.rsplit('!').next().unwrap_or_default().replace('$', "");
        let Some(dest) = CellRef::parse(plain.trim()) else {
            self.error = Some("The destination reference is not valid.".into());
            return false;
        };
        let split = self.split(cx);
        let (source, kinds) = (self.source, self.kinds.clone());
        let done = shared.state.edit(cx, |s| {
            let sheet = s.sheet;
            let done = s.apply(|b| b.text_to_columns(sheet, source, &split, &kinds, dest));
            if done.is_ok() {
                s.note(format!("Split {}", source.a1()));
            }
            done
        });
        match done {
            Ok(()) => true,
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        match self.step {
            2 if self.fixed => vec![self.breaks.clone()],
            2 => vec![self.other_char.clone()],
            3 => vec![self.dest.clone()],
            _ => Vec::new(),
        }
    }
}
