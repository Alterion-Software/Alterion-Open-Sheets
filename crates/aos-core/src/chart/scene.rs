//! A chart laid out as shapes: boxes, polygons, lines, dots and text, in
//! pixels from the chart's top left corner. The grid paints these with
//! gpui paths; the PDF writer can draw the same list.
//!
//! The look is Excel's default chart style: a white chart area with a light
//! border, grey labels in 9 point text, light gridlines, and the title in 14
//! point above the plot area.

use super::data::{Plot, PlotSeries};
use super::scale::{Scale, nice};
use super::{Chart, Empty, Grouping, Kind, LegendPos, palette_color};
use crate::numfmt::format_value;
use crate::value::Value;

/// How a piece of text sits on its point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// One shape of a drawn chart. Colours are `0xRRGGBB`; text is placed by
/// the middle of its line.
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    Rect { x: f32, y: f32, w: f32, h: f32, fill: Option<u32>, stroke: Option<u32> },
    Poly { pts: Vec<(f32, f32)>, fill: u32 },
    Line { pts: Vec<(f32, f32)>, color: u32, width: f32, dashed: bool },
    Dot { x: f32, y: f32, r: f32, fill: u32 },
    Text { x: f32, y: f32, text: String, size: f32, color: u32, align: Align, bold: bool },
}

const INK: u32 = 0x595959;
const RULE: u32 = 0xD9D9D9;
const AXIS: u32 = 0xBFBFBF;

/// How wide a line of text is taken to be when laying out, near enough for
/// the proportional faces charts use.
fn text_w(t: &str, size: f32) -> f32 {
    t.chars().count() as f32 * size * 0.55
}

/// A box: left, top, width, height.
#[derive(Clone, Copy, Debug)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn right(&self) -> f32 {
        self.x + self.w
    }
    fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// Everything there is to draw of `chart` with `plot` (its data), at `w` by
/// `h` pixels with text scaled by `scale` (the zoom).
pub fn render(chart: &Chart, plot: &Plot, w: f32, h: f32, scale: f32, date1904: bool) -> Vec<Prim> {
    let mut out = vec![Prim::Rect { x: 0.0, y: 0.0, w, h, fill: Some(0xFFFFFF), stroke: Some(RULE) }];
    let s = scale.max(0.1);
    let font = 12.0 * s;
    let pad = 8.0 * s;
    let mut area = Area { x: pad, y: pad, w: (w - 2.0 * pad).max(1.0), h: (h - 2.0 * pad).max(1.0) };

    if let Some(title) = chart.shown_title(plot) {
        let size = 18.6 * s;
        out.push(Prim::Text { x: w / 2.0, y: area.y + size * 0.6, text: title, size, color: INK, align: Align::Center, bold: false });
        area.y += size * 1.5;
        area.h -= size * 1.5;
    }
    if let Some(pos) = chart.legend {
        legend(chart, plot, pos, &mut area, font, &mut out);
    }
    if area.w < 4.0 || area.h < 4.0 {
        return out;
    }
    let fmt = |v: f64, code: &str| format_value(&Value::Number(v), code, date1904).text;
    if chart.kind.is_round() {
        round(chart, plot, area, font, &fmt, &mut out);
    } else {
        axes(chart, plot, area, font, &fmt, &mut out);
    }
    out
}

/// The legend's entries: one per series, or one per slice of a pie.
fn legend(chart: &Chart, plot: &Plot, pos: LegendPos, area: &mut Area, font: f32, out: &mut Vec<Prim>) {
    let entries: Vec<(String, u32, bool)> = if chart.kind.is_round() {
        let n = plot.series.first().map_or(0, |s| s.values.len());
        plot.categories.iter().take(n).enumerate().map(|(i, c)| (c.clone(), palette_color(chart.palette, i), false)).collect()
    } else {
        plot.series.iter().map(|s| (s.name.clone(), s.color, matches!(s.kind, Kind::Line | Kind::Scatter))).collect()
    };
    if entries.is_empty() {
        return;
    }
    let sw = font * 0.65;
    let gap = font * 0.35;
    let width = |t: &str| sw + gap + text_w(t, font) + font;
    let row_h = font * 1.5;
    let draw = |x: f32, y: f32, (text, color, line): &(String, u32, bool), out: &mut Vec<Prim>| {
        if *line {
            out.push(Prim::Line { pts: vec![(x - sw * 0.3, y), (x + sw * 1.3, y)], color: *color, width: 2.0 * font / 12.0, dashed: false });
        } else {
            out.push(Prim::Rect { x, y: y - sw / 2.0, w: sw, h: sw, fill: Some(*color), stroke: None });
        }
        out.push(Prim::Text { x: x + sw + gap, y, text: text.clone(), size: font, color: INK, align: Align::Left, bold: false });
    };
    match pos {
        LegendPos::Bottom | LegendPos::Top => {
            let total: f32 = entries.iter().map(|e| width(&e.0)).sum();
            let mut x = area.x + ((area.w - total) / 2.0).max(0.0);
            let y = if pos == LegendPos::Bottom { area.bottom() - row_h / 2.0 } else { area.y + row_h / 2.0 };
            for e in &entries {
                if x + width(&e.0) > area.right() + font {
                    break;
                }
                draw(x, y, e, out);
                x += width(&e.0);
            }
            area.h -= row_h * 1.2;
            if pos == LegendPos::Top {
                area.y += row_h * 1.2;
            }
        }
        LegendPos::Right | LegendPos::Left => {
            let col_w = entries.iter().map(|e| width(&e.0)).fold(0.0, f32::max).min(area.w * 0.4);
            let total = entries.len() as f32 * row_h;
            let mut y = area.y + ((area.h - total) / 2.0).max(0.0) + row_h / 2.0;
            let x = if pos == LegendPos::Right { area.right() - col_w } else { area.x };
            for e in &entries {
                if y > area.bottom() {
                    break;
                }
                draw(x, y, e, out);
                y += row_h;
            }
            area.w -= col_w + font * 0.5;
            if pos == LegendPos::Left {
                area.x += col_w + font * 0.5;
            }
        }
    }
}

/// A pie or doughnut of the first series, from twelve o'clock clockwise.
fn round(chart: &Chart, plot: &Plot, area: Area, font: f32, fmt: &dyn Fn(f64, &str) -> String, out: &mut Vec<Prim>) {
    let Some(series) = plot.series.first() else { return };
    let values: Vec<f64> = series.values.iter().map(|v| v.unwrap_or(0.0).max(0.0)).collect();
    let total: f64 = values.iter().sum();
    if total <= 0.0 {
        return;
    }
    let (cx, cy) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
    let r = (area.w.min(area.h) / 2.0 * 0.92).max(1.0);
    let hole = if chart.kind == Kind::Doughnut { r * 0.5 } else { 0.0 };
    let mut start = -std::f64::consts::FRAC_PI_2;
    for (i, v) in values.iter().enumerate() {
        let sweep = v / total * std::f64::consts::TAU;
        if sweep <= 0.0 {
            continue;
        }
        let steps = ((sweep / 0.05).ceil() as usize).max(2);
        let at = |a: f64, rad: f32| (cx + rad * a.cos() as f32, cy + rad * a.sin() as f32);
        let mut pts: Vec<(f32, f32)> = (0..=steps).map(|k| at(start + sweep * k as f64 / steps as f64, r)).collect();
        if hole > 0.0 {
            pts.extend((0..=steps).rev().map(|k| at(start + sweep * k as f64 / steps as f64, hole)));
        } else {
            pts.push((cx, cy));
        }
        let color = if i == 0 { series.color } else { palette_color(chart.palette, i) };
        out.push(Prim::Poly { pts: pts.clone(), fill: color });
        pts.push(pts[0]);
        out.push(Prim::Line { pts, color: 0xFFFFFF, width: font / 12.0, dashed: false });
        if chart.data_labels {
            let mid = start + sweep / 2.0;
            let (lx, ly) = at(mid, if hole > 0.0 { (r + hole) / 2.0 } else { r * 0.65 });
            out.push(Prim::Text { x: lx, y: ly, text: fmt(*v, &plot.value_format), size: font, color: 0xFFFFFF, align: Align::Center, bold: false });
        }
        start += sweep;
    }
}

/// One value axis: its scale, the format of its labels, and where it is.
struct ValueAxis {
    scale: Scale,
    format: String,
}

/// The lowest and highest value a group of series reaches, stacked where
/// the chart stacks them.
fn range_of(chart: &Chart, series: &[&PlotSeries]) -> (f64, f64) {
    let stacked = chart.grouping != Grouping::Clustered;
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut take = |v: f64| {
        lo = lo.min(v);
        hi = hi.max(v);
    };
    let n = series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    let mut stack_pos = vec![0.0; n];
    let mut stack_neg = vec![0.0; n];
    for s in series {
        let stacks = stacked && s.kind == chart.kind;
        for (i, v) in s.values.iter().enumerate() {
            let Some(v) = *v else { continue };
            if stacks {
                if v >= 0.0 {
                    stack_pos[i] += v;
                } else {
                    stack_neg[i] += v;
                }
            } else {
                take(v);
            }
        }
    }
    if stacked && series.iter().any(|s| s.kind == chart.kind) {
        stack_pos.iter().chain(stack_neg.iter()).for_each(|v| take(*v));
    }
    if lo > hi { (0.0, 1.0) } else { (lo, hi) }
}

fn value_axis(chart: &Chart, plot: &Plot, series: &[&PlotSeries]) -> ValueAxis {
    let opts = &chart.val_axis;
    if chart.grouping == Grouping::Percent && series.iter().any(|s| s.kind == chart.kind) {
        let neg = series.iter().any(|s| s.values.iter().flatten().any(|v| *v < 0.0));
        let scale = Scale { min: if neg { -1.0 } else { 0.0 }, max: 1.0, major: if neg { 0.2 } else { 0.1 } };
        return ValueAxis { scale, format: opts.num_fmt.clone().unwrap_or_else(|| "0%".to_string()) };
    }
    let (lo, hi) = range_of(chart, series);
    let format = opts.num_fmt.clone().unwrap_or_else(|| plot.value_format.clone());
    ValueAxis { scale: nice(lo, hi, opts.min, opts.max), format }
}

/// The stacked (or plain) value each point is drawn to, and the value it
/// starts from: per series, per point.
fn stacked(chart: &Chart, series: &[&PlotSeries]) -> Vec<Vec<Option<(f64, f64)>>> {
    let n = series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    let stacking = chart.grouping != Grouping::Clustered;
    let mut totals = vec![0.0; n];
    if chart.grouping == Grouping::Percent {
        for s in series.iter().filter(|s| s.kind == chart.kind) {
            for (i, v) in s.values.iter().enumerate() {
                totals[i] += v.unwrap_or(0.0).abs();
            }
        }
    }
    let mut pos = vec![0.0; n];
    let mut neg = vec![0.0; n];
    series
        .iter()
        .map(|s| {
            s.values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let v = (*v)?;
                    if !(stacking && s.kind == chart.kind) {
                        return Some((0.0, v));
                    }
                    let v = if chart.grouping == Grouping::Percent && totals[i] > 0.0 { v / totals[i] } else { v };
                    let base = if v >= 0.0 { &mut pos[i] } else { &mut neg[i] };
                    let from = *base;
                    *base += v;
                    Some((from, *base))
                })
                .collect()
        })
        .collect()
}

/// A chart with axes: columns, bars, lines, areas and scatter, and combos
/// of them, with a second value axis on the right when a series asks.
fn axes(chart: &Chart, plot: &Plot, mut area: Area, font: f32, fmt: &dyn Fn(f64, &str) -> String, out: &mut Vec<Prim>) {
    let horizontal = chart.kind == Kind::Bar;
    let scatter = chart.kind == Kind::Scatter;
    let primary: Vec<&PlotSeries> = plot.series.iter().filter(|s| !s.secondary).collect();
    let second: Vec<&PlotSeries> = plot.series.iter().filter(|s| s.secondary).collect();
    let main = value_axis(chart, plot, if primary.is_empty() { &second } else { &primary });
    let other = (!second.is_empty() && !primary.is_empty()).then(|| value_axis(chart, plot, &second));
    let n = plot.categories.len().max(1);

    // The X axis of a scatter chart is a value axis too.
    let x_axis = scatter.then(|| {
        let xs: Vec<f64> = plot
            .series
            .iter()
            .flat_map(|s| (0..s.values.len()).map(|i| s.xs.get(i).copied().flatten().unwrap_or(i as f64 + 1.0)))
            .collect();
        let lo = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let format = chart.cat_axis.num_fmt.clone().unwrap_or_else(|| plot.x_format.clone());
        let (lo, hi) = if lo > hi { (0.0, 1.0) } else { (lo, hi) };
        ValueAxis { scale: nice(lo, hi, chart.cat_axis.min, chart.cat_axis.max), format }
    });

    // Axis titles take a line each: the value axis's above the plot at its
    // left (text is not turned on its side here), the category axis's below.
    let line_h = font * 1.5;
    if let Some(t) = chart.val_axis.title.as_ref().filter(|_| chart.val_axis.visible) {
        let (x, y, align) = if horizontal { (area.x + area.w / 2.0, area.bottom() - line_h / 2.0, Align::Center) } else { (area.x, area.y + line_h / 2.0, Align::Left) };
        out.push(Prim::Text { x, y, text: t.clone(), size: font, color: INK, align, bold: true });
        if horizontal {
            area.h -= line_h;
        } else {
            area.y += line_h;
            area.h -= line_h;
        }
    }
    if let Some(t) = chart.cat_axis.title.as_ref().filter(|_| chart.cat_axis.visible) {
        let (x, y, align) = if horizontal { (area.x, area.y + line_h / 2.0, Align::Left) } else { (area.x + area.w / 2.0, area.bottom() - line_h / 2.0, Align::Center) };
        out.push(Prim::Text { x, y, text: t.clone(), size: font, color: INK, align, bold: true });
        if horizontal {
            area.y += line_h;
            area.h -= line_h;
        } else {
            area.h -= line_h;
        }
    }

    let labels = |axis: &ValueAxis| -> Vec<(f64, String)> { axis.scale.ticks().into_iter().map(|v| (v, fmt(v, &axis.format))).collect() };
    let main_labels = if chart.val_axis.visible { labels(&main) } else { Vec::new() };
    let other_labels = other.as_ref().filter(|_| chart.val_axis.visible).map(labels).unwrap_or_default();
    let x_labels = x_axis.as_ref().filter(|_| chart.cat_axis.visible).map(labels).unwrap_or_default();
    let widest = |l: &[(f64, String)]| l.iter().map(|(_, t)| text_w(t, font)).fold(0.0, f32::max);
    let cat_w = if chart.cat_axis.visible { plot.categories.iter().map(|t| text_w(t, font)).fold(0.0, f32::max) } else { 0.0 };

    // The inner plot area, inside the axis labels.
    let gap = font * 0.4;
    let (left, bottom) = if horizontal {
        (cat_w.min(area.w * 0.4) + gap, if main_labels.is_empty() { 0.0 } else { line_h })
    } else {
        let below = if chart.cat_axis.visible { line_h } else { 0.0 };
        (if main_labels.is_empty() { 0.0 } else { widest(&main_labels) + gap }, below)
    };
    let right = if other_labels.is_empty() { font * 0.5 } else { widest(&other_labels) + gap };
    let plot_area = Area { x: area.x + left, y: area.y + font * 0.5, w: (area.w - left - right).max(1.0), h: (area.h - bottom - font * 0.5).max(1.0) };
    let p = plot_area;

    // Values to pixels along the value direction, and categories to the
    // middle of their band along the other.
    let to_v = |axis: &ValueAxis, v: f64| -> f32 {
        let f = axis.scale.frac(v) as f32;
        if horizontal { p.x + f * p.w } else { p.bottom() - f * p.h }
    };
    let band = if horizontal { p.h } else { p.w } / n as f32;
    let to_c = |i: usize| -> f32 {
        if horizontal { p.bottom() - (i as f32 + 0.5) * band } else { p.x + (i as f32 + 0.5) * band }
    };
    let to_x = |v: f64| -> f32 { x_axis.as_ref().map_or(p.x, |a| p.x + a.scale.frac(v) as f32 * p.w) };

    // Gridlines and labels of the value axis.
    for (v, text) in labels(&main) {
        let at = to_v(&main, v);
        if chart.val_axis.gridlines {
            let pts = if horizontal { vec![(at, p.y), (at, p.bottom())] } else { vec![(p.x, at), (p.right(), at)] };
            out.push(Prim::Line { pts, color: RULE, width: 1.0, dashed: false });
        }
        if !main_labels.is_empty() {
            out.push(if horizontal {
                Prim::Text { x: at, y: p.bottom() + line_h / 2.0, text, size: font, color: INK, align: Align::Center, bold: false }
            } else {
                Prim::Text { x: p.x - gap, y: at, text, size: font, color: INK, align: Align::Right, bold: false }
            });
        }
    }
    if let Some(axis) = &other {
        for (v, text) in &other_labels {
            out.push(Prim::Text { x: p.right() + gap, y: to_v(axis, *v), text: text.clone(), size: font, color: INK, align: Align::Left, bold: false });
        }
    }

    // The category axis: gridlines between bands, labels, and its line.
    if x_axis.is_some() {
        for (v, text) in &x_labels {
            let at = to_x(*v);
            if chart.cat_axis.gridlines {
                out.push(Prim::Line { pts: vec![(at, p.y), (at, p.bottom())], color: RULE, width: 1.0, dashed: false });
            }
            out.push(Prim::Text { x: at, y: p.bottom() + line_h / 2.0, text: text.clone(), size: font, color: INK, align: Align::Center, bold: false });
        }
        let zero = to_v(&main, 0.0_f64.clamp(main.scale.min, main.scale.max));
        out.push(Prim::Line { pts: vec![(p.x, zero), (p.right(), zero)], color: AXIS, width: 1.0, dashed: false });
    } else {
        if chart.cat_axis.gridlines {
            for i in 0..=n {
                let at = if horizontal { p.bottom() - i as f32 * band } else { p.x + i as f32 * band };
                let pts = if horizontal { vec![(p.x, at), (p.right(), at)] } else { vec![(at, p.y), (at, p.bottom())] };
                out.push(Prim::Line { pts, color: RULE, width: 1.0, dashed: false });
            }
        }
        if chart.cat_axis.visible {
            // Every label when they fit, otherwise every second, third...
            let room = if horizontal { font * 1.2 } else { cat_w.max(font) + font * 0.5 };
            let every = ((room / band.max(1.0)).ceil() as usize).max(1);
            for (i, text) in plot.categories.iter().enumerate().step_by(every) {
                out.push(if horizontal {
                    Prim::Text { x: p.x - gap, y: to_c(i), text: text.clone(), size: font, color: INK, align: Align::Right, bold: false }
                } else {
                    Prim::Text { x: to_c(i), y: p.bottom() + line_h / 2.0, text: text.clone(), size: font, color: INK, align: Align::Center, bold: false }
                });
            }
        }
        let zero = to_v(&main, 0.0_f64.clamp(main.scale.min, main.scale.max));
        let pts = if horizontal { vec![(zero, p.y), (zero, p.bottom())] } else { vec![(p.x, zero), (p.right(), zero)] };
        out.push(Prim::Line { pts, color: AXIS, width: 1.0, dashed: false });
    }

    // The series: areas first, then columns or bars, then lines and points.
    let all: Vec<&PlotSeries> = plot.series.iter().collect();
    let stacks = stacked(chart, &all);
    let axis_of = |s: &PlotSeries| if s.secondary { other.as_ref().unwrap_or(&main) } else { &main };
    let sw = font / 12.0;
    let bars: Vec<usize> = (0..all.len()).filter(|&i| matches!(all[i].kind, Kind::Column | Kind::Bar)).collect();
    let mut label_at: Vec<(f32, f32, String, Align)> = Vec::new();
    let value_fmt = |v: f64| fmt(v, &plot.value_format);

    for (si, s) in all.iter().enumerate().filter(|(_, s)| s.kind == Kind::Area) {
        let axis = axis_of(s);
        let pts: Vec<(f32, f32, f32)> =
            stacks[si].iter().enumerate().map(|(i, v)| { let (a, b) = v.unwrap_or((0.0, 0.0)); (to_c(i), to_v(axis, a), to_v(axis, b)) }).collect();
        if pts.is_empty() {
            continue;
        }
        let mut poly: Vec<(f32, f32)> = pts.iter().map(|&(c, _, top)| (c, top)).collect();
        poly.extend(pts.iter().rev().map(|&(c, base, _)| (c, base)));
        out.push(Prim::Poly { pts: poly, fill: s.color });
    }

    let k = bars.iter().filter(|&&i| !(chart.grouping != Grouping::Clustered && all[i].kind == chart.kind)).count().max(1);
    let clustered = chart.grouping == Grouping::Clustered;
    let gap_ratio = if clustered { 2.19 } else { 1.5 };
    let slots = if clustered { k } else { 1 };
    let bw = band / (slots as f32 + gap_ratio);
    for (slot, &si) in bars.iter().enumerate() {
        let s = all[si];
        let axis = axis_of(s);
        let slot = if clustered { slot } else { 0 };
        for (i, v) in stacks[si].iter().enumerate() {
            let Some((from, to)) = *v else { continue };
            let start = to_c(i) - slots as f32 * bw / 2.0 + slot as f32 * bw;
            let (a, b) = (to_v(axis, from), to_v(axis, to));
            let rect = if horizontal {
                Prim::Rect { x: a.min(b), y: start, w: (b - a).abs(), h: bw, fill: Some(s.color), stroke: None }
            } else {
                Prim::Rect { x: start, y: a.min(b), w: bw, h: (b - a).abs(), fill: Some(s.color), stroke: None }
            };
            out.push(rect);
            if chart.data_labels {
                let raw = s.values[i].unwrap_or(0.0);
                if horizontal {
                    label_at.push((b.max(a) + gap, start + bw / 2.0, value_fmt(raw), Align::Left));
                } else {
                    label_at.push((start + bw / 2.0, b.min(a) - font * 0.6, value_fmt(raw), Align::Center));
                }
            }
        }
    }

    for (si, s) in all.iter().enumerate().filter(|(_, s)| matches!(s.kind, Kind::Line | Kind::Scatter)) {
        let axis = axis_of(s);
        let points: Vec<Option<(f32, f32)>> = stacks[si]
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let (_, top) = (*v)?;
                let x = if scatter { to_x(s.xs.get(i).copied().flatten()?) } else { to_c(i) };
                Some((x, to_v(axis, top)))
            })
            .collect();
        let draw_line = !(scatter && chart.markers);
        if draw_line {
            let mut run: Vec<(f32, f32)> = Vec::new();
            for pt in &points {
                match pt {
                    Some(pt) => run.push(*pt),
                    None if chart.empty == Empty::Span => {}
                    None => {
                        if run.len() > 1 {
                            out.push(Prim::Line { pts: std::mem::take(&mut run), color: s.color, width: 2.25 * sw, dashed: false });
                        }
                        run.clear();
                    }
                }
            }
            if run.len() > 1 {
                out.push(Prim::Line { pts: run, color: s.color, width: 2.25 * sw, dashed: false });
            }
        }
        if chart.markers {
            for &(x, y) in points.iter().flatten() {
                out.push(Prim::Dot { x, y, r: 3.0 * sw, fill: s.color });
            }
        }
        if chart.data_labels {
            for (i, pt) in points.iter().enumerate() {
                if let (Some((x, y)), Some(v)) = (pt, s.values[i]) {
                    label_at.push((*x, y - font * 0.8, value_fmt(v), Align::Center));
                }
            }
        }
    }

    // Linear trendlines, fitted by least squares over the points' positions.
    for (si, s) in all.iter().enumerate().filter(|(_, s)| s.trendline) {
        let axis = axis_of(s);
        let pts: Vec<(f64, f64)> = s
            .values
            .iter()
            .enumerate()
            .filter_map(|(i, v)| {
                let x = if scatter { s.xs.get(i).copied().flatten()? } else { i as f64 + 1.0 };
                Some((x, stacks[si][i].map(|(_, top)| top).or(*v)?))
            })
            .collect();
        let Some((slope, icept)) = linear_fit(&pts) else { continue };
        let (x0, x1) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (x, _)| (a.min(*x), b.max(*x)));
        let place = |x: f64| -> (f32, f32) {
            let along = if scatter { to_x(x) } else { to_c(0) + (x - 1.0) as f32 * if horizontal { -band } else { band } };
            let v = to_v(axis, slope * x + icept);
            if horizontal { (v, along) } else { (along, v) }
        };
        out.push(Prim::Line { pts: vec![place(x0), place(x1)], color: s.color, width: 1.5 * sw, dashed: true });
    }

    for (x, y, text, align) in label_at {
        out.push(Prim::Text { x, y, text, size: font, color: INK, align, bold: false });
    }
}

/// The least squares line through `pts`: slope and intercept.
pub fn linear_fit(pts: &[(f64, f64)]) -> Option<(f64, f64)> {
    let n = pts.len() as f64;
    if pts.len() < 2 {
        return None;
    }
    let (sx, sy) = pts.iter().fold((0.0, 0.0), |(a, b), (x, y)| (a + x, b + y));
    let (mx, my) = (sx / n, sy / n);
    let sxx: f64 = pts.iter().map(|(x, _)| (x - mx).powi(2)).sum();
    if sxx == 0.0 {
        return None;
    }
    let sxy: f64 = pts.iter().map(|(x, y)| (x - mx) * (y - my)).sum();
    let slope = sxy / sxx;
    Some((slope, my - slope * mx))
}
