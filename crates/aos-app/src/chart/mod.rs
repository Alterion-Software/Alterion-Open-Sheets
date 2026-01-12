//! Charts on the grid: drawing them over the cells, selecting, moving and
//! sizing them, the Insert tab's Charts group, and the Chart Design and
//! Format commands for the selected chart. The chart model is
//! `aos_core::chart`; the chart dialogs are `dialogs/chart.rs`.
//!
//! Owned by WP3 (this folder and `aos-core/src/chart/`).
//!
//! A chart is drawn from its cells every frame, so it follows them as they
//! change. A press on a chart selects it; dragging moves it and dragging one
//! of its eight handles sizes it, with Alt snapping the edges to the cells.
//! The new place is written as one undo step when the button comes up.

mod paint;

use aos_core::chart::{self as model, Anchor, Chart, Kind, LAYOUTS, LegendPos, PALETTES, Suggestion};
use aos_core::{Book, CellRef, Range};
use alterion_shell::ribbon::LARGE;
use gpui::{
    AnyElement, App, DispatchPhase, Global, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    WeakEntity, Window, point, px,
};

use crate::contextmenu::Rows;
use crate::controls::MenuOption;
use crate::dialogs::chart as dialog;
use crate::grid::{Frame, rgb};
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Dialog, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

pub use paint::paint;

/// Whether `Action::InsertChart` is offered.
pub const READY: bool = true;

/// The selected chart, and one being moved or sized.
#[derive(Default)]
pub struct Ui {
    /// The sheet and the index of the selected chart in its list.
    pub selected: Option<(usize, usize)>,
    drag: Option<Drag>,
}

/// Which part of a chart a drag holds: the whole of it, or a handle on
/// its edge (each a pair of -1, 0 or 1: which way the handle's edges move).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Move,
    Size(i8, i8),
}

/// A chart being moved or sized, in grid pixels.
#[derive(Clone, Copy, Debug)]
struct Drag {
    sheet: usize,
    index: usize,
    grip: Grip,
    /// Where the press was, and where the pointer is now.
    from: (f32, f32),
    now: (f32, f32),
    alt: bool,
}

/// The workbook's state, for the hooks that are handed none (the menu and
/// the listeners a frame registers).
struct Host(WeakEntity<AppState>);

impl Global for Host {}

fn remember(shared: &Shared, cx: &mut App) {
    if !cx.has_global::<Host>() {
        cx.set_global(Host(shared.state.downgrade()));
    }
}

/// How sheet pixels (at 100% zoom) land on the grid, worked out from the
/// last visible cell, which is always in the scrolled band.
#[derive(Clone, Copy)]
struct Map {
    at_x: f32,
    at_y: f32,
    sheet_x: f64,
    sheet_y: f64,
    scale: f32,
}

impl Map {
    fn of(frame: &Frame, s: &AppState) -> Option<Map> {
        let col = frame.col_at(f32::MAX)?.checked_sub(1)?;
        let row = frame.row_at(f32::MAX)?.checked_sub(1)?;
        let (x, y, _, _) = frame.rect_of(Range::cell(CellRef::new(row, col)))?;
        let sheet = s.sheet_ref();
        Some(Map { at_x: x, at_y: y, sheet_x: sheet.cols.offset(col), sheet_y: sheet.rows.offset(row), scale: s.scale() })
    }

    /// A chart's box on the grid: left, top, width, height.
    fn rect(&self, (x, y, w, h): (f64, f64, f64, f64)) -> (f32, f32, f32, f32) {
        let s = f64::from(self.scale);
        (
            self.at_x + ((x - self.sheet_x) * s) as f32,
            self.at_y + ((y - self.sheet_y) * s) as f32,
            (w * s) as f32,
            (h * s) as f32,
        )
    }
}

/// The window position of the grid's top left corner.
fn origin(frame: &Frame) -> Point<Pixels> {
    let (x, y) = frame.local(point(px(0.0), px(0.0)));
    point(px(-x), px(-y))
}

/// Where the eight handles of a box are, with the way each one sizes it.
fn handles((x, y, w, h): (f32, f32, f32, f32)) -> Vec<((f32, f32), Grip)> {
    let mut out = Vec::new();
    for (gy, hy) in [(-1, y), (0, y + h / 2.0), (1, y + h)] {
        for (gx, hx) in [(-1, x), (0, x + w / 2.0), (1, x + w)] {
            if (gx, gy) != (0, 0) {
                out.push(((hx, hy), Grip::Size(gx, gy)));
            }
        }
    }
    out
}

const HANDLE: f32 = 4.0;

/// A box moved or sized by a drag from `from` to `to`, in grid pixels.
fn dragged((x, y, w, h): (f32, f32, f32, f32), grip: Grip, from: (f32, f32), to: (f32, f32)) -> (f32, f32, f32, f32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    match grip {
        Grip::Move => (x + dx, y + dy, w, h),
        Grip::Size(gx, gy) => {
            let (mut l, mut t, mut r, mut b) = (x, y, x + w, y + h);
            match gx {
                -1 => l = (l + dx).min(r - 8.0),
                1 => r = (r + dx).max(l + 8.0),
                _ => {}
            }
            match gy {
                -1 => t = (t + dy).min(b - 8.0),
                1 => b = (b + dy).max(t + 8.0),
                _ => {}
            }
            (l, t, r - l, b - t)
        }
    }
}

/// The selected chart of the sheet on screen, if there is one.
fn selected(s: &AppState) -> Option<(usize, &Chart)> {
    let (sheet, i) = s.features.chart.selected?;
    (sheet == s.sheet).then_some(())?;
    Some((i, s.book.sheet(sheet).drawings.charts.get(i)?))
}

// ---------------------------------------------------------------- editing

/// Change the selected chart as one undo step. `f` gets a copy, the book and
/// the sheet; it returns false to leave the chart as it was.
pub fn change(s: &mut AppState, f: impl FnOnce(&mut Chart, &Book, usize) -> bool) {
    let Some((sheet, i)) = s.features.chart.selected else { return };
    let Some(mut chart) = s.book.sheet(sheet).drawings.charts.get(i).cloned() else { return };
    if !f(&mut chart, &s.book, sheet) {
        return;
    }
    s.apply(|b| {
        b.edit_meta(sheet, |m| {
            if let Some(c) = m.drawings.charts.get_mut(i) {
                *c = chart;
            }
        })
    });
}

/// Insert a chart of `t` from the selection, or from the data around the
/// active cell when one cell is selected, as Insert > Charts and Alt+F1 do.
pub fn insert(s: &mut AppState, t: Suggestion) {
    let sheet = s.sheet;
    let range = s.data_region();
    let Some(mut chart) = model::from_range(&s.book, sheet, range, t.kind, None) else {
        s.status = "Select the cells with the data to chart.".to_string();
        return;
    };
    chart.set_type(t.kind, t.grouping, t.combo);
    let at = CellRef::new(range.start.row, (range.end.col + 2).min(aos_core::MAX_COLS - 9));
    chart.anchor = Anchor::place(s.sheet_ref(), at);
    chart.name = s.sheet_ref().drawings.next_name();
    let index = s.sheet_ref().drawings.charts.len();
    s.apply(|b| b.edit_meta(sheet, |m| m.drawings.charts.push(chart)));
    s.features.chart.selected = Some((sheet, index));
}

/// Delete the selected chart. False when no chart is selected, so Delete
/// clears cells instead.
pub fn delete_selected(shared: &Shared, cx: &mut App) -> bool {
    shared.state.edit(cx, |s| {
        let Some((i, _)) = selected(s) else { return false };
        let sheet = s.sheet;
        s.apply(|b| {
            b.edit_meta(sheet, |m| {
                m.drawings.charts.remove(i);
            })
        });
        s.features.chart.selected = None;
        true
    })
}

/// Open one of the chart dialogs on the selected chart.
fn open(s: &mut AppState, arg: usize) {
    s.close_menu();
    s.dialog = Some(Dialog::Panel { key: dialog::KEY, arg });
}

// ------------------------------------------------------------------ ribbon

fn menu_of(types: &[Suggestion]) -> Vec<MenuOption> {
    types.iter().map(|t| MenuOption::new(glyph(t.kind), t.label, t.label)).collect()
}

/// The picture of a chart family.
pub fn glyph(kind: Kind) -> &'static str {
    match kind {
        Kind::Column | Kind::Bar => "resource-usage",
        Kind::Line | Kind::Area => "report-progress",
        Kind::Pie | Kind::Doughnut => "visual-report",
        Kind::Scatter => "burnup",
    }
}

fn by_label(label: &str) -> Option<Suggestion> {
    model::ALL_TYPES.iter().find(|t| t.label == label).copied()
}

/// The chart buttons in `Slot::InsertCharts`: Recommended Charts and a menu
/// per family; with a chart selected, Chart Design's and Format's commands
/// after them.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    if slot != Slot::InsertCharts {
        return Vec::new();
    }
    let families: [(&'static str, &str, &str, &[Kind]); 4] = [
        ("chart-column", "resource-usage", "Column or Bar", &[Kind::Column, Kind::Bar]),
        ("chart-line", "report-progress", "Line or Area", &[Kind::Line, Kind::Area]),
        ("chart-pie", "visual-report", "Pie", &[Kind::Pie, Kind::Doughnut]),
        ("chart-scatter", "burnup", "Scatter or Combo", &[Kind::Scatter]),
    ];
    let mut out = vec![k.big("chart-recommended", "dashboard", "Recommended Charts", true, |shared, _, cx| {
        shared.state.edit(cx, |s| open(s, dialog::INSERT));
    }, cx)];
    for (id, glyph, caption, kinds) in families {
        let mut types: Vec<Suggestion> = model::ALL_TYPES.iter().filter(|t| kinds.contains(&t.kind) && !t.combo).copied().collect();
        if kinds.contains(&Kind::Scatter) {
            types.extend(model::ALL_TYPES.iter().filter(|t| t.combo));
        }
        out.push(k.menu((id, glyph), caption, LARGE, menu_of(&types), |shared, label, _, cx| {
            if let Some(t) = by_label(label) {
                shared.state.edit(cx, |s| insert(s, t));
            }
        }, cx));
    }
    let state = k.host.state.read(cx);
    let Some((_, chart)) = selected(state) else { return out };
    out.extend(design(k, chart, cx));
    out
}

/// Chart Design and Format, for the selected chart.
fn design(k: &Kit, chart: &Chart, cx: &App) -> Vec<AnyElement> {
    let mut elements = vec![
        MenuOption::new("check", "Chart Title", "title"),
        MenuOption::new("check", "Axes", "axes"),
        MenuOption::new("check", "Axis Titles", "axis-titles"),
        MenuOption::new("check", "Data Labels", "labels"),
        MenuOption::new("check", "Gridlines", "gridlines"),
        MenuOption::new("check", "Trendline", "trendline"),
        MenuOption::separator(),
        MenuOption::new("layout-right", "Legend: Right", "legend-r"),
        MenuOption::new("layout", "Legend: Top", "legend-t"),
        MenuOption::new("layout-left", "Legend: Left", "legend-l"),
        MenuOption::new("layout", "Legend: Bottom", "legend-b"),
        MenuOption::new("x", "Legend: None", "legend-none"),
    ];
    let on = [
        chart.title.is_some(),
        chart.val_axis.visible && chart.cat_axis.visible,
        chart.val_axis.title.is_some(),
        chart.data_labels,
        chart.val_axis.gridlines,
        chart.series.iter().any(|s| s.trendline),
    ];
    for (option, on) in elements.iter_mut().zip(on) {
        option.checked = on;
    }
    let layouts: Vec<MenuOption> = LAYOUTS.iter().enumerate().map(|(i, l)| MenuOption::new("layout", l, &i.to_string())).collect();
    let colours: Vec<MenuOption> = PALETTES
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            let mut o = MenuOption::new("palette", name, &i.to_string());
            o.checked = chart.palette == i;
            o
        })
        .collect();
    vec![
        k.menu(("chart-elements", "plus"), "Add Chart Element", LARGE, elements, |shared, value, _, cx| {
            shared.state.edit(cx, |s| change(s, |c, _, _| {
                toggle_element(c, value);
                true
            }));
        }, cx),
        k.menu(("chart-layout", "layout"), "Quick Layout", LARGE, layouts, |shared, value, _, cx| {
            if let Ok(n) = value.parse::<usize>() {
                shared.state.edit(cx, |s| change(s, |c, _, _| {
                    c.apply_layout(n);
                    true
                }));
            }
        }, cx),
        k.menu(("chart-colours", "palette"), "Change Colors", LARGE, colours, |shared, value, _, cx| {
            if let Ok(n) = value.parse::<usize>() {
                shared.state.edit(cx, |s| change(s, |c, _, _| {
                    c.palette = n;
                    for series in &mut c.series {
                        series.color = None;
                    }
                    true
                }));
            }
        }, cx),
        k.big("chart-switch", "sync", "Switch Row/Column", true, |shared, _, cx| {
            shared.state.edit(cx, |s| {
                change(s, |c, b, sheet| c.switch_row_col(b, sheet));
            });
        }, cx),
        k.big("chart-data", "tables", "Select Data", true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::SELECT_DATA)), cx),
        k.big("chart-type", "resource-usage", "Change Chart Type", true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::CHANGE_TYPE)), cx),
        k.big("chart-move", "move", "Move Chart", true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::MOVE)), cx),
        k.big("chart-format", "fill-color", "Format", true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::FORMAT)), cx),
    ]
}

/// Add Chart Element: switch one element on or off, or place the legend.
pub fn toggle_element(c: &mut Chart, which: &str) {
    match which {
        "title" => c.title = if c.title.is_some() { None } else { Some(String::new()) },
        "axes" => {
            let on = !(c.val_axis.visible && c.cat_axis.visible);
            c.val_axis.visible = on;
            c.cat_axis.visible = on;
        }
        "axis-titles" => {
            let on = c.val_axis.title.is_none();
            let title = |on: bool| on.then(|| "Axis Title".to_string());
            c.val_axis.title = title(on);
            c.cat_axis.title = title(on);
        }
        "labels" => c.data_labels = !c.data_labels,
        "gridlines" => c.val_axis.gridlines = !c.val_axis.gridlines,
        "trendline" => {
            let on = !c.series.iter().any(|s| s.trendline);
            if let Some(first) = c.series.first_mut() {
                first.trendline = on;
            }
            if !on {
                c.series.iter_mut().for_each(|s| s.trendline = false);
            }
        }
        "legend-r" => c.legend = Some(LegendPos::Right),
        "legend-t" => c.legend = Some(LegendPos::Top),
        "legend-l" => c.legend = Some(LegendPos::Left),
        "legend-b" => c.legend = Some(LegendPos::Bottom),
        "legend-none" => c.legend = None,
        _ => {}
    }
}

// ----------------------------------------------------------------- drawing

/// Every chart of the sheet on screen, over the cells, at its anchor; the
/// selected one with its handles; a chart being dragged as an outline where
/// it would go.
pub fn paint_overlay(ui: &Ui, s: &AppState, frame: &Frame, window: &mut Window, cx: &mut App) {
    let sheet = s.sheet_ref();
    if sheet.drawings.charts.is_empty() {
        return;
    }
    let Some(map) = Map::of(frame, s) else { return };
    let at = origin(frame);
    let c = *cx.colours();
    let date1904 = s.book.date1904();
    for (i, chart) in sheet.drawings.charts.iter().enumerate() {
        let (x, y, w, h) = map.rect(chart.anchor.rect(sheet));
        if w < 2.0 || h < 2.0 || x + w < 0.0 || y + h < 0.0 {
            continue;
        }
        let plot = model::resolve(&s.book, s.sheet, chart);
        let prims = model::render(chart, &plot, w, h, map.scale, date1904);
        paint(&prims, point(at.x + px(x), at.y + px(y)), window, cx);
        if ui.selected == Some((s.sheet, i)) {
            let outline = gpui::Bounds::new(point(at.x + px(x - 1.0), at.y + px(y - 1.0)), gpui::size(px(w + 2.0), px(h + 2.0)));
            window.paint_quad(gpui::quad(outline, px(0.0), gpui::transparent_black(), px(1.0), c.accent, gpui::BorderStyle::Solid));
            for ((hx, hy), _) in handles((x, y, w, h)) {
                let b = gpui::Bounds::new(point(at.x + px(hx - HANDLE), at.y + px(hy - HANDLE)), gpui::size(px(HANDLE * 2.0), px(HANDLE * 2.0)));
                window.paint_quad(gpui::quad(b, px(HANDLE), rgb(0xFFFFFF), px(1.0), c.accent, gpui::BorderStyle::Solid));
            }
        }
    }
    if let Some(d) = ui.drag.filter(|d| d.sheet == s.sheet)
        && let Some(chart) = sheet.drawings.charts.get(d.index)
    {
        let (x, y, w, h) = dragged(map.rect(chart.anchor.rect(sheet)), d.grip, d.from, d.now);
        let (x, y, w, h) = if d.alt { snapped(&map, s, (x, y, w, h)) } else { (x, y, w, h) };
        let b = gpui::Bounds::new(point(at.x + px(x), at.y + px(y)), gpui::size(px(w), px(h)));
        window.paint_quad(gpui::quad(b, px(0.0), gpui::transparent_black(), px(1.5), c.accent_bright, gpui::BorderStyle::Dashed));
    }
    listen(at, map, window, cx);
}

/// A box on the grid with its edges moved to the nearest cell edges.
fn snapped(map: &Map, s: &AppState, r: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    let a = to_anchor(map, s, r, true);
    map.rect(a.rect(s.sheet_ref()))
}

/// The anchor of a box on the grid.
fn to_anchor(map: &Map, s: &AppState, (x, y, w, h): (f32, f32, f32, f32), snap: bool) -> Anchor {
    let k = f64::from(map.scale);
    let sx = map.sheet_x + f64::from(x - map.at_x) / k;
    let sy = map.sheet_y + f64::from(y - map.at_y) / k;
    Anchor::from_rect(s.sheet_ref(), sx.max(0.0), sy.max(0.0), f64::from(w) / k, f64::from(h) / k, snap)
}

/// The pointer listeners of this frame: a drag follows the pointer and ends
/// when the button comes up, and a right click on a chart selects it and
/// opens its menu instead of the cells'.
fn listen(at: Point<Pixels>, map: Map, window: &mut Window, cx: &mut App) {
    let Some(host) = cx.try_global::<Host>().map(|h| h.0.clone()) else { return };
    let local = move |p: Point<Pixels>| (f32::from(p.x - at.x), f32::from(p.y - at.y));
    let moving = host.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let _ = moving.update(cx, |s, cx| {
            if let Some(d) = &mut s.features.chart.drag {
                d.now = local(e.position);
                d.alt = e.modifiers.alt;
                cx.notify();
            }
        });
    });
    let ending = host.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let _ = ending.update(cx, |s, cx| {
            if s.features.chart.drag.is_some() {
                cx.notify();
            }
            finish(s, map);
        });
    });
    window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
        if phase != DispatchPhase::Capture || e.button != MouseButton::Right {
            return;
        }
        let (x, y) = local(e.position);
        let taken = host
            .update(cx, |s, cx| {
                let hit = hit_at(s, &map, x, y)?;
                s.features.chart.selected = Some((s.sheet, hit));
                let (wx, wy) = (f64::from(f32::from(e.position.x)), f64::from(f32::from(e.position.y)));
                s.context_menu = Some(ContextMenu::Cells { x: wx, y: wy });
                cx.notify();
                Some(())
            })
            .ok()
            .flatten()
            .is_some();
        if taken {
            cx.stop_propagation();
        }
    });
}

/// The chart under a grid point.
fn hit_at(s: &AppState, map: &Map, x: f32, y: f32) -> Option<usize> {
    let sheet = s.sheet_ref();
    let k = f64::from(map.scale);
    let sx = map.sheet_x + f64::from(x - map.at_x) / k;
    let sy = map.sheet_y + f64::from(y - map.at_y) / k;
    sheet.drawings.hit(sheet, sx, sy)
}

/// The button came up: a drag that moved puts the chart at its new place,
/// one undo step.
fn finish(s: &mut AppState, map: Map) {
    let Some(d) = s.features.chart.drag.take() else { return };
    if d.sheet != s.sheet || (d.now.0 - d.from.0).abs() + (d.now.1 - d.from.1).abs() < 2.0 {
        return;
    }
    let Some(chart) = s.sheet_ref().drawings.charts.get(d.index) else { return };
    let r = dragged(map.rect(chart.anchor.rect(s.sheet_ref())), d.grip, d.from, d.now);
    let anchor = to_anchor(&map, s, r, d.alt);
    let sheet = s.sheet;
    s.apply(|b| {
        b.edit_meta(sheet, |m| {
            if let Some(c) = m.drawings.charts.get_mut(d.index) {
                c.anchor = anchor;
            }
        })
    });
}

// ------------------------------------------------------------------- mouse

/// A press on the grid at (`x`, `y`). True when it landed on a chart: on a
/// handle of the selected one it starts sizing it, anywhere else on a chart
/// it selects that chart and starts moving it. A press elsewhere lets go of
/// the selected chart.
pub fn mouse_down(shared: &Shared, frame: &Frame, x: f32, y: f32, window: &mut Window, cx: &mut App) -> bool {
    remember(shared, cx);
    let alt = window.modifiers().alt;
    shared.state.edit(cx, |s| {
        let map = Map::of(frame, s)?;
        let sheet = s.sheet_ref();
        if let Some((i, chart)) = selected(s) {
            let r = map.rect(chart.anchor.rect(sheet));
            let grip = handles(r).into_iter().find(|((hx, hy), _)| (x - hx).abs() <= HANDLE + 1.0 && (y - hy).abs() <= HANDLE + 1.0);
            if let Some((_, grip)) = grip {
                s.features.chart.drag = Some(Drag { sheet: s.sheet, index: i, grip, from: (x, y), now: (x, y), alt });
                return Some(());
            }
        }
        let Some(i) = hit_at(s, &map, x, y) else {
            s.features.chart.selected = None;
            return None;
        };
        s.features.chart.selected = Some((s.sheet, i));
        s.features.chart.drag = Some(Drag { sheet: s.sheet, index: i, grip: Grip::Move, from: (x, y), now: (x, y), alt });
        Some(())
    })
    .is_some()
}

// -------------------------------------------------------------------- menu

/// Rows for a selected chart's menu, under the cells' rows.
pub fn context_menu(menu: &ContextMenu, rows: &mut Rows, cx: &App) {
    if !matches!(menu, ContextMenu::Cells { .. }) {
        return;
    }
    let Some(state) = cx.try_global::<Host>().and_then(|h| h.0.upgrade()) else { return };
    let s = state.read(cx);
    let Some((_, chart)) = selected(s) else { return };
    rows.separator();
    rows.header(chart.name.clone());
    rows.item("resource-usage", "Change Chart Type...", None, true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::CHANGE_TYPE)), cx);
    rows.item("tables", "Select Data...", None, true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::SELECT_DATA)), cx);
    rows.item("move", "Move Chart...", None, true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::MOVE)), cx);
    rows.item("fill-color", "Format Chart Area...", None, true, |shared, _, cx| shared.state.edit(cx, |s| open(s, dialog::FORMAT)), cx);
    rows.item("trash", "Delete Chart", None, true, |shared, _, cx| {
        shared.state.edit(cx, |s| s.close_menu());
        delete_selected(shared, cx);
    }, cx);
}

/// `Action::InsertChart` (Alt+F1): a clustered column chart of the data.
pub fn run(shared: &Shared, action: Action, _window: &mut Window, cx: &mut App) {
    remember(shared, cx);
    if action == Action::InsertChart {
        shared.state.edit(cx, |s| insert(s, model::ALL_TYPES[0]));
    }
}

/// Whether a suggestion is the selected chart's own type.
pub fn is_type(c: &Chart, t: &Suggestion) -> bool {
    c.kind == t.kind && (!t.kind.groups() || c.grouping == t.grouping) && c.is_combo() == t.combo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_sizes_its_edges_and_the_body_moves() {
        let r = (10.0, 20.0, 100.0, 50.0);
        assert_eq!(dragged(r, Grip::Move, (0.0, 0.0), (5.0, -5.0)), (15.0, 15.0, 100.0, 50.0));
        assert_eq!(dragged(r, Grip::Size(1, 1), (0.0, 0.0), (10.0, 10.0)), (10.0, 20.0, 110.0, 60.0));
        assert_eq!(dragged(r, Grip::Size(-1, 0), (0.0, 0.0), (10.0, 10.0)), (20.0, 20.0, 90.0, 50.0));
        // Never inside out.
        assert_eq!(dragged(r, Grip::Size(1, 0), (0.0, 0.0), (-500.0, 0.0)).2, 8.0);
        assert_eq!(handles(r).len(), 8);
    }

    #[test]
    fn elements_switch_on_and_off() {
        let mut c = Chart::default();
        toggle_element(&mut c, "title");
        assert!(c.title.is_none());
        toggle_element(&mut c, "axis-titles");
        assert_eq!(c.cat_axis.title.as_deref(), Some("Axis Title"));
        toggle_element(&mut c, "legend-none");
        assert!(c.legend.is_none());
    }

    #[test]
    fn every_icon_and_letter_the_charts_ask_for_exists() {
        let sources = [include_str!("mod.rs"), include_str!("../dialogs/chart.rs")];
        let wrong = alterion_shell::icons::missing(&sources);
        assert!(wrong.is_empty(), "these fall back to a blank document: {wrong:?}");
        let unlisted = alterion_shell::fonts::undrawn(&sources);
        assert!(unlisted.is_empty(), "not in the bundled font: {}", unlisted.join(", "));
    }
}
