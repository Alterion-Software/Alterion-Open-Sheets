//! Create PivotTable and PivotTable Fields, as one dialog: the source range,
//! where the report goes, and for each field of the source which area it is
//! in (Rows, Columns, Values or Filters), how a value is summed and which
//! item a filter shows.
//!
//! `arg` 0 creates a pivot table from the selection; `arg` n + 1 edits the
//! active sheet's pivot table n.

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem, tick};
use aos_core::pivot::{FilterField, PivotTable, Summary, ValueField};
use aos_core::{CellRef, Range};
use gpui::{App, Context, Div, Entity, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::{Choice, Select, TextInput};
use super::quote_sheet;
use crate::state::Edit;
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "pivot";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Area {
    None,
    Rows,
    Columns,
    Values,
    Filters,
}

const AREAS: [(Area, &str); 5] =
    [(Area::None, "(not used)"), (Area::Rows, "Rows"), (Area::Columns, "Columns"), (Area::Values, "Values"), (Area::Filters, "Filters")];

/// One field of the source as the dialog has it.
#[derive(Debug, Clone)]
struct FieldChoice {
    area: Area,
    summary: Summary,
    item: Option<String>,
    /// When it was put in its area, to keep the order fields were added in.
    order: usize,
}

impl Default for FieldChoice {
    fn default() -> Self {
        FieldChoice { area: Area::None, summary: Summary::Sum, item: None, order: 0 }
    }
}

pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (existing, source, place) = {
        let s = host.shared().state.read(cx);
        let sheet_name = quote_sheet(&s.sheet_ref().name);
        match arg.checked_sub(1).and_then(|i| s.sheet_ref().pivots.tables.get(i).cloned().map(|t| (i, t))) {
            Some((i, t)) => {
                let place = format!("{sheet_name}!{}", t.location.start.a1());
                let source = t.source.clone();
                (Some((i, t)), source, place)
            }
            None => {
                let current = s.selection.current();
                let area = if current.area() > 1 { current } else { crate::state::current_region(s.sheet_ref(), s.active()) };
                (None, format!("{sheet_name}!{}", crate::state::absolute(area)), String::new())
            }
        }
    };
    let mut fields: Vec<FieldChoice> = Vec::new();
    let mut new_sheet = true;
    let mut grand_totals = true;
    if let Some((_, t)) = &existing {
        new_sheet = false;
        grand_totals = t.grand_totals;
        let used = t.rows.iter().chain(&t.cols).chain(t.values.iter().map(|v| &v.field)).chain(t.filters.iter().map(|f| &f.field));
        let width = used.max().map_or(0, |m| *m as usize + 1);
        fields = vec![FieldChoice::default(); width];
        let mut n = 0;
        let mut put = |f: u32, area: Area| {
            n += 1;
            let c = &mut fields[f as usize];
            c.area = area;
            c.order = n;
        };
        for &f in &t.rows {
            put(f, Area::Rows);
        }
        for &f in &t.cols {
            put(f, Area::Columns);
        }
        for v in &t.values {
            put(v.field, Area::Values);
        }
        for f in &t.filters {
            put(f.field, Area::Filters);
        }
        for v in &t.values {
            fields[v.field as usize].summary = v.summary;
        }
        for f in &t.filters {
            fields[f.field as usize].item = f.item.clone();
        }
    }
    Box::new(PivotPanel {
        editing: existing.map(|(i, _)| i),
        source: host.input("Data!$A$1:$D$100", source, window, cx),
        place: host.input("Sheet1!$H$3", place, window, cx),
        new_sheet,
        grand_totals,
        fields,
        next: 100,
        error: None,
    })
}

struct PivotPanel {
    /// The pivot table being changed, by index on the active sheet.
    editing: Option<usize>,
    source: Entity<TextInput>,
    place: Entity<TextInput>,
    new_sheet: bool,
    grand_totals: bool,
    /// One per source field; grown when the source has more.
    fields: Vec<FieldChoice>,
    next: usize,
    error: Option<String>,
}

impl PivotPanel {
    fn field_row(&self, i: usize, name: &str, items: Vec<String>, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let f = self.fields.get(i).cloned().unwrap_or_default();
        let area_name = AREAS.iter().find(|(a, _)| *a == f.area).map(|(_, n)| *n).unwrap_or("(not used)");
        let area = Select::new(("pivot-area", i), area_name, AREAS.iter().map(|(_, n)| Choice::plain(*n)).collect())
            .width(120.0)
            .on_change(panel_change(cx, move |p: &mut PivotPanel, v| {
                if let Some((a, _)) = AREAS.iter().find(|(_, n)| *n == v) {
                    if p.fields.len() <= i {
                        p.fields.resize(i + 1, FieldChoice::default());
                    }
                    p.next += 1;
                    p.fields[i].area = *a;
                    p.fields[i].order = p.next;
                    p.error = None;
                }
            }));
        let extra: gpui::AnyElement = match f.area {
            Area::Values => Select::new(("pivot-summary", i), f.summary.name(), Summary::ALL.iter().map(|s| Choice::plain(s.name())).collect())
                .width(140.0)
                .on_change(panel_change(cx, move |p: &mut PivotPanel, v| {
                    if let Some(s) = Summary::named(v) {
                        p.fields[i].summary = s;
                    }
                }))
                .into_any_element(),
            Area::Filters => {
                let mut choices = vec![Choice::plain("(All)")];
                choices.extend(items.iter().map(|t| Choice::plain(t.as_str())));
                Select::new(("pivot-item", i), f.item.clone().unwrap_or_else(|| "(All)".into()), choices)
                    .width(140.0)
                    .on_change(panel_change(cx, move |p: &mut PivotPanel, v| {
                        p.fields[i].item = (v != "(All)").then(|| v.to_string());
                    }))
                    .into_any_element()
            }
            _ => div().w(px(140.0)).into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(28.0))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(c.ink).child(name.to_string()))
            .child(area)
            .child(extra)
    }

    /// The fields in an area, in the order they were put there.
    fn in_area(&self, area: Area) -> Vec<u32> {
        let mut v: Vec<(usize, u32)> =
            self.fields.iter().enumerate().filter(|(_, f)| f.area == area).map(|(i, f)| (f.order, i as u32)).collect();
        v.sort();
        v.into_iter().map(|(_, i)| i).collect()
    }

    fn table(&self, source: String, location: CellRef) -> PivotTable {
        PivotTable {
            source,
            location: Range::cell(location),
            rows: self.in_area(Area::Rows),
            cols: self.in_area(Area::Columns),
            values: self.in_area(Area::Values).into_iter().map(|f| ValueField { field: f, summary: self.fields[f as usize].summary }).collect(),
            filters: self.in_area(Area::Filters).into_iter().map(|f| FilterField { field: f, item: self.fields[f as usize].item.clone() }).collect(),
            grand_totals: self.grand_totals,
            ..PivotTable::default()
        }
    }
}

impl Panel for PivotPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let source = self.source.read(cx).text().to_string();
        let (names, items): (Result<Vec<String>, String>, Vec<Vec<String>>) = {
            let s = host.shared().state.read(cx);
            let names = s.book.pivot_fields(&source, s.sheet);
            let items = match &names {
                Ok(n) => (0..n.len())
                    .map(|i| {
                        if self.fields.get(i).is_some_and(|f| f.area == Area::Filters) {
                            s.book.pivot_items(&source, s.sheet, i as u32)
                        } else {
                            Vec::new()
                        }
                    })
                    .collect(),
                Err(_) => Vec::new(),
            };
            (names, items)
        };
        let mut body = div().flex().flex_col().child(form_row("Source range", c).child(grow(self.source.clone())));
        if self.editing.is_none() {
            let dest = Select::new(
                "pivot-dest",
                if self.new_sheet { "New Worksheet" } else { "Existing Worksheet" },
                vec![Choice::plain("New Worksheet"), Choice::plain("Existing Worksheet")],
            )
            .width(200.0)
            .on_change(panel_change(cx, |p: &mut PivotPanel, v| p.new_sheet = v == "New Worksheet"));
            body = body.child(form_row("Put it on", c).child(dest));
            if !self.new_sheet {
                body = body.child(form_row("Location", c).child(grow(self.place.clone())));
            }
        }
        match &names {
            Ok(names) => {
                if self.fields.len() < names.len() {
                    self.fields.resize(names.len(), FieldChoice::default());
                }
                let mut list = div().flex().flex_col();
                for (i, name) in names.iter().enumerate().take(40) {
                    list = list.child(self.field_row(i, name, items.get(i).cloned().unwrap_or_default(), c, cx));
                }
                body = body.child(div().mt(px(6.0)).mb(px(4.0)).text_color(c.ink_soft).child("Fields")).child(list);
                if names.len() > 40 {
                    body = body.child(hint("Only the first 40 fields are listed.", c));
                }
            }
            Err(why) => body = body.child(problem(why.clone(), c)),
        }
        let totals = panel_change(cx, |p: &mut PivotPanel, _| p.grand_totals = !p.grand_totals);
        body = body
            .child(
                div()
                    .id("pivot-totals")
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(24.0))
                    .mt(px(6.0))
                    .cursor_pointer()
                    .child(tick(self.grand_totals, c, cx))
                    .child("Grand totals")
                    .on_click(move |_, window, cx| totals("", window, cx)),
            )
            .children(self.error.clone().map(|e| problem(e, c)))
            .child(hint("Rows and columns group the data by the items of their fields; values are summed for each group.", c));
        let title = if self.editing.is_some() { "PivotTable Fields" } else { "Create PivotTable" };
        Shape::new(title, 560.0, body).spacer().foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let source = self.source.read(cx).text().trim().trim_start_matches('=').to_string();
        if self.in_area(Area::Rows).is_empty() && self.in_area(Area::Columns).is_empty() && self.in_area(Area::Values).is_empty() {
            self.error = Some("Put at least one field in Rows, Columns or Values.".into());
            return false;
        }
        let place = self.place.read(cx).text().trim().to_string();
        let outcome = shared.state.edit(cx, |s| self.apply(s, source, place));
        match outcome {
            Ok(()) => true,
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        if self.new_sheet || self.editing.is_some() { vec![self.source.clone()] } else { vec![self.source.clone(), self.place.clone()] }
    }
}

impl PivotPanel {
    /// OK: change the pivot table being edited, or make one where asked.
    fn apply(&self, s: &mut crate::state::AppState, source: String, place: String) -> Result<(), String> {
        let sheet = s.sheet;
        if let Some(i) = self.editing {
            let Some(old) = s.sheet_ref().pivots.tables.get(i).cloned() else { return Err("The pivot table is gone.".into()) };
            let mut t = self.table(source, old.location.start);
            t.name = old.name;
            return s.apply(|b| b.update_pivot(sheet, i, t));
        }
        // Checked before a new sheet is added for it.
        s.book.pivot_report(&self.table(source.clone(), CellRef::new(0, 0)), sheet)?;
        // The source names its sheet, since the report may be on another.
        let qualified = if source.contains('!') { source } else { format!("{}!{source}", quote_sheet(&s.sheet_ref().name)) };
        if self.new_sheet {
            let at = sheet + 1;
            let table = self.table(qualified, CellRef::new(2, 0));
            s.apply(|b| {
                let index = b.add_sheet(at);
                b.add_pivot(index, table)
            })?;
            s.sheet = at;
            s.select_range(Range::cell(CellRef::new(2, 0)));
            return Ok(());
        }
        let refs = aos_core::formula::references(place.trim_start_matches('='));
        let Some((_, sheet_name, range)) = refs.first() else { return Err("Type where the report goes, such as Sheet1!H3.".into()) };
        let target = match sheet_name {
            Some(n) => s.book.sheet_index(n).ok_or_else(|| format!("There is no sheet called {n}."))?,
            None => sheet,
        };
        let start = range.start;
        s.apply(|b| b.add_pivot(target, self.table(qualified, start)))?;
        s.sheet = target;
        s.select_range(Range::cell(start));
        Ok(())
    }
}
