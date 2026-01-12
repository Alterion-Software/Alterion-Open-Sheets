//! Charts in .xlsx: a worksheet's `<drawing>` points at a drawing part
//! (`xl/drawings/`) of `<xdr:twoCellAnchor>`s, each holding a graphic frame
//! that points at a chart part (`xl/charts/`, a DrawingML `<c:chartSpace>`).
//!
//! Reading builds the model from those parts and keeps each chart part's
//! XML as it was. Writing hands the model to rust_xlsxwriter, which writes
//! the drawing, the chart parts, their relationships and content types;
//! then [`patch_xlsx`] puts back the chart part as it was read for every
//! chart that has not changed, so what the model does not hold (3-D, chart
//! styles, fonts, effects, extensions) survives a round trip.

use std::collections::HashMap;

use rust_xlsxwriter::{
    Chart as XChart, ChartDataLabel, ChartEmptyCells, ChartFormat, ChartLegendPosition, ChartLine, ChartMarker, ChartMarkerType,
    ChartSolidFill, ChartTrendline, ChartTrendlineType, ChartType, Color, Worksheet, XlsxError,
};

use super::{AxisOpts, Chart, Empty, Grouping, Kept, Kind, LegendPos, Series, Text, palette_color};
use crate::addr::CellRef;
use crate::book::Book;
use crate::io::parts::{SheetSource, resolve};
use crate::io::xml::{Node, tree};
use crate::sheet::Sheet;

/// English Metric Units in a pixel at 96 dots an inch.
const EMU: f64 = 9525.0;

// ------------------------------------------------------------------ reading

/// The relationship id on a worksheet's `<drawing r:id="..."/>`, found
/// without parsing the cells.
fn drawing_id(xml: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = xml[from..].find("drawing") {
        let at = from + i;
        from = at + 7;
        let after = xml[from..].chars().next();
        if !matches!(after, Some(' ' | '/' | '>')) {
            continue;
        }
        let open = xml[..at].rfind('<')?;
        let name = &xml[open + 1..at];
        if !(name.is_empty() || (name.ends_with(':') && !name.contains([' ', '>', '/']))) {
            continue;
        }
        let close = at + xml[at..].find('>')?;
        let tag = &xml[open..=close];
        let tag = if tag.ends_with("/>") { tag.to_string() } else { format!("{}/>", &tag[..tag.len() - 1]) };
        return tree(&tag).ok()?.attr("id").map(str::to_string);
    }
    None
}

/// A part's relationships: id to target part name.
fn rels_of(src: &mut SheetSource, part: &str) -> HashMap<String, String> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let Some(xml) = src.part(&format!("{dir}/_rels/{file}.rels")) else { return HashMap::new() };
    let Ok(root) = tree(&xml) else { return HashMap::new() };
    root.all("Relationship").filter_map(|r| Some((r.attr("Id")?.to_string(), resolve(dir, r.attr("Target")?)))).collect()
}

fn val<'a>(n: &'a Node, child: &str) -> Option<&'a str> {
    n.child(child)?.attr("val")
}

/// `<c:x val="1"/>` read as a switch; a bare element is on.
fn flag(n: &Node, child: &str) -> Option<bool> {
    n.child(child).map(|c| !matches!(c.attr("val"), Some("0" | "false")))
}

/// Every `<a:t>` under a node, joined.
fn rich_text(n: &Node) -> String {
    let mut out = String::new();
    fn walk(n: &Node, out: &mut String) {
        if n.name == "t" {
            out.push_str(&n.text);
        }
        if n.name == "p" && !out.is_empty() {
            out.push('\n');
        }
        for c in &n.children {
            walk(c, out);
        }
    }
    walk(n, &mut out);
    out.trim_end().to_string()
}

/// A `<c:tx>`, `<c:cat>` or `<c:val>`: the reference it holds, without the
/// `=`, or its literal text.
fn reference(n: &Node) -> Option<String> {
    Some(n.find("f")?.text.trim().trim_start_matches('=').to_string())
}

fn series_text(n: &Node) -> Option<Text> {
    if let Some(f) = reference(n) {
        return Some(Text::Ref(f));
    }
    n.child("v").map(|v| Text::Lit(v.text.clone())).or_else(|| n.find("rich").map(|r| Text::Lit(rich_text(r))))
}

/// The colour a series is drawn in, where its shape properties name one.
fn series_color(ser: &Node) -> Option<u32> {
    let fill = |sp: &Node| {
        let fill = sp.child("solidFill").or_else(|| sp.child("ln").and_then(|l| l.child("solidFill")))?;
        u32::from_str_radix(fill.child("srgbClr")?.attr("val")?, 16).ok()
    };
    ser.child("spPr").and_then(fill).or_else(|| ser.child("marker")?.child("spPr").and_then(fill))
}

fn read_series(ser: &Node, kind: Kind) -> Option<Series> {
    let (cats, vals) = if kind == Kind::Scatter { ("xVal", "yVal") } else { ("cat", "val") };
    let mut s = Series::new(reference(ser.child(vals)?)?);
    s.categories = ser.child(cats).and_then(reference);
    s.name = ser.child("tx").and_then(series_text);
    s.color = series_color(ser);
    s.trendline = ser.all("trendline").any(|t| val(t, "trendlineType") == Some("linear"));
    Some(s)
}

/// The family and grouping of a plot area's chart group element.
fn group_kind(g: &Node) -> Option<(Kind, Grouping, bool)> {
    let grouping = match val(g, "grouping") {
        Some("stacked") => Grouping::Stacked,
        Some("percentStacked") => Grouping::Percent,
        _ => Grouping::Clustered,
    };
    let kind = match g.name.as_str() {
        "barChart" | "bar3DChart" => {
            if val(g, "barDir") == Some("bar") {
                Kind::Bar
            } else {
                Kind::Column
            }
        }
        "lineChart" | "line3DChart" => Kind::Line,
        "areaChart" | "area3DChart" => Kind::Area,
        "pieChart" | "pie3DChart" | "ofPieChart" => Kind::Pie,
        "doughnutChart" => Kind::Doughnut,
        "scatterChart" => Kind::Scatter,
        _ => return None,
    };
    // A line chart draws markers unless its series all say none; a scatter
    // chart is "markers only" unless its style draws lines.
    let markers = match kind {
        Kind::Line => !g.all("ser").all(|s| s.child("marker").and_then(|m| val(m, "symbol")) == Some("none")),
        Kind::Scatter => scatter_markers_only(g),
        _ => true,
    };
    Some((kind, grouping, markers))
}

/// Excel writes "lineMarker" for both scatter forms and hides the line with
/// `<a:ln><a:noFill/>` on each series when it is markers only.
fn scatter_markers_only(g: &Node) -> bool {
    g.all("ser").all(|s| s.child("spPr").and_then(|p| p.child("ln")).is_some_and(|l| l.child("noFill").is_some()))
        || val(g, "scatterStyle") == Some("marker")
}

fn read_axis(ax: &Node, gridlines_default: bool) -> AxisOpts {
    let mut a = AxisOpts::new(gridlines_default);
    a.visible = flag(ax, "delete") != Some(true);
    a.title = ax.child("title").map(|t| t.find("rich").map(rich_text).unwrap_or_else(|| "Axis Title".to_string()));
    a.gridlines = ax.child("majorGridlines").is_some();
    a.num_fmt = ax
        .child("numFmt")
        .filter(|f| !matches!(f.attr("sourceLinked"), Some("1" | "true")))
        .and_then(|f| f.attr("formatCode"))
        .filter(|f| !f.eq_ignore_ascii_case("general"))
        .map(str::to_string);
    if let Some(sc) = ax.child("scaling") {
        a.min = val(sc, "min").and_then(|v| v.parse().ok());
        a.max = val(sc, "max").and_then(|v| v.parse().ok());
    }
    a
}

/// The model of one chart part.
pub fn read_chart(xml: &str) -> Option<Chart> {
    let space = tree(xml).ok()?;
    let c = space.child("chart")?;
    let plot = c.child("plotArea")?;
    let groups: Vec<&Node> = plot.children.iter().filter(|g| group_kind(g).is_some()).collect();
    let first = groups.first()?;
    let (kind, grouping, markers) = group_kind(first)?;
    let ax_ids = |g: &Node| g.all("axId").filter_map(|a| a.attr("val").map(str::to_string)).collect::<Vec<_>>();
    let main_ids = ax_ids(first);
    let mut chart = Chart { kind, grouping, markers, ..Chart::default() };
    for g in &groups {
        let Some((gk, _, _)) = group_kind(g) else { continue };
        let secondary = !ax_ids(g).is_empty() && ax_ids(g) != main_ids;
        for ser in g.all("ser") {
            let Some(mut s) = read_series(ser, gk) else { continue };
            if gk != kind {
                s.kind = Some(gk);
            }
            s.secondary = secondary;
            chart.series.push(s);
        }
        let shows = |n: &Node| n.child("dLbls").is_some_and(|d| flag(d, "showVal") == Some(true) || flag(d, "showPercent") == Some(true));
        if shows(g) || g.all("ser").any(shows) {
            chart.data_labels = true;
        }
    }
    // The category axis and the value axis of the first group.
    for ax in &plot.children {
        let id = val(ax, "axId").unwrap_or_default().to_string();
        if !main_ids.contains(&id) {
            continue;
        }
        let across = matches!(val(ax, "axPos"), Some("b" | "t"));
        let is_cat = match ax.name.as_str() {
            "catAx" | "dateAx" => true,
            "valAx" => kind == Kind::Scatter && across,
            _ => continue,
        };
        if is_cat {
            chart.cat_axis = read_axis(ax, false);
        } else {
            chart.val_axis = read_axis(ax, true);
        }
    }
    let auto_deleted = flag(c, "autoTitleDeleted") == Some(true);
    chart.title = match c.child("title") {
        Some(t) => Some(t.find("rich").map(rich_text).unwrap_or_default()),
        None if !auto_deleted && chart.series.len() == 1 && !kind.is_round() => Some(String::new()),
        None => None,
    };
    chart.legend = c.child("legend").map(|l| match val(l, "legendPos") {
        Some("r" | "tr") => LegendPos::Right,
        Some("t") => LegendPos::Top,
        Some("l") => LegendPos::Left,
        _ => LegendPos::Bottom,
    });
    chart.empty = match val(c, "dispBlanksAs") {
        Some("zero") => Empty::Zero,
        Some("span") => Empty::Span,
        _ => Empty::Gap,
    };
    chart.show_hidden = flag(c, "plotVisOnly") == Some(false);
    Some(chart)
}

fn cell_at(n: &Node) -> (CellRef, f32, f32) {
    let num = |k: &str| n.child(k).and_then(|c| c.text.trim().parse::<f64>().ok()).unwrap_or(0.0);
    let at = CellRef::new(num("row") as u32, num("col") as u32);
    (at, (num("colOff") / EMU) as f32, (num("rowOff") / EMU) as f32)
}

/// Read the charts of the drawing a worksheet part points at.
pub(crate) fn read(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    if !src.xml.contains("drawing") {
        return Ok(());
    }
    let Some(id) = drawing_id(src.xml) else { return Ok(()) };
    let Some((_, part)) = src.rels().remove(&id) else { return Ok(()) };
    let Some(xml) = src.part(&part) else { return Ok(()) };
    let Ok(root) = tree(&xml) else { return Ok(()) };
    let rels = rels_of(src, &part);
    for anchor in root.all("twoCellAnchor") {
        let Some(frame) = anchor.child("graphicFrame") else { continue };
        let Some(target) = frame.find("chart").and_then(|c| c.attr("id")).and_then(|id| rels.get(id)) else { continue };
        let Some(chart_xml) = src.part(target) else { continue };
        let Some(mut chart) = read_chart(&chart_xml) else { continue };
        let (Some(from), Some(to)) = (anchor.child("from"), anchor.child("to")) else { continue };
        let (f, fdx, fdy) = cell_at(from);
        let (t, tdx, tdy) = cell_at(to);
        chart.anchor = super::Anchor { from: f, to: t, from_dx: fdx, from_dy: fdy, to_dx: tdx, to_dy: tdy };
        chart.name = frame.find("cNvPr").and_then(|p| p.attr("name")).unwrap_or_default().to_string();
        if chart.name.is_empty() {
            chart.name = sheet.drawings.next_name();
        }
        chart.kept = Some(Box::new(Kept { xml: chart_xml, as_read: chart.clone() }));
        sheet.drawings.charts.push(chart);
    }
    Ok(())
}

// ------------------------------------------------------------------ writing

fn chart_type(kind: Kind, grouping: Grouping, markers: bool) -> ChartType {
    match (kind, grouping) {
        (Kind::Column, Grouping::Clustered) => ChartType::Column,
        (Kind::Column, Grouping::Stacked) => ChartType::ColumnStacked,
        (Kind::Column, Grouping::Percent) => ChartType::ColumnPercentStacked,
        (Kind::Bar, Grouping::Clustered) => ChartType::Bar,
        (Kind::Bar, Grouping::Stacked) => ChartType::BarStacked,
        (Kind::Bar, Grouping::Percent) => ChartType::BarPercentStacked,
        (Kind::Line, Grouping::Clustered) => ChartType::Line,
        (Kind::Line, Grouping::Stacked) => ChartType::LineStacked,
        (Kind::Line, Grouping::Percent) => ChartType::LinePercentStacked,
        (Kind::Area, Grouping::Clustered) => ChartType::Area,
        (Kind::Area, Grouping::Stacked) => ChartType::AreaStacked,
        (Kind::Area, Grouping::Percent) => ChartType::AreaPercentStacked,
        (Kind::Pie, _) => ChartType::Pie,
        (Kind::Doughnut, _) => ChartType::Doughnut,
        (Kind::Scatter, _) if markers => ChartType::Scatter,
        (Kind::Scatter, _) => ChartType::ScatterStraight,
    }
}

/// `Sheet1!$A$1` as rust_xlsxwriter takes a reference: with its `=`.
fn formula(r: &str) -> String {
    format!("={}", r.trim_start_matches('='))
}

fn add_series(x: &mut XChart, chart: &Chart, i: usize, s: &Series, kind: Kind) {
    let explicit = s.color.or_else(|| (chart.palette != 0).then(|| palette_color(chart.palette, i)));
    let series = x.add_series();
    series.set_values(formula(&s.values).as_str());
    if let Some(c) = &s.categories {
        series.set_categories(formula(c).as_str());
    }
    match &s.name {
        Some(Text::Ref(r)) => {
            series.set_name(formula(r).as_str());
        }
        Some(Text::Lit(t)) => {
            series.set_name(t.as_str());
        }
        None => {}
    }
    // A markers-only scatter series keeps its line hidden and takes its
    // colour on the markers.
    let markers_only = kind == Kind::Scatter && chart.markers;
    if let Some(c) = explicit {
        if markers_only {
            series.set_format(ChartFormat::new().set_line(ChartLine::new().set_width(2.25).set_hidden(true)));
        } else if matches!(kind, Kind::Line | Kind::Scatter) {
            series.set_format(ChartFormat::new().set_line(ChartLine::new().set_color(Color::RGB(c))));
        } else if !kind.is_round() {
            series.set_format(ChartFormat::new().set_solid_fill(ChartSolidFill::new().set_color(Color::RGB(c))));
        }
    }
    // An automatic marker, or Excel's circle in the series' colour when it
    // has one of its own.
    let marker_fill = |m: &mut ChartMarker| {
        let Some(c) = explicit else {
            m.set_automatic();
            return;
        };
        m.set_type(ChartMarkerType::Circle).set_size(5).set_format(
            ChartFormat::new()
                .set_solid_fill(ChartSolidFill::new().set_color(Color::RGB(c)))
                .set_border(ChartLine::new().set_color(Color::RGB(c))),
        );
    };
    if markers_only {
        let mut marker = ChartMarker::new();
        marker_fill(&mut marker);
        series.set_marker(&marker);
    }
    if kind.is_round() && chart.palette != 0 {
        let colors: Vec<Color> = (0..6).map(|k| Color::RGB(palette_color(chart.palette, k))).collect();
        series.set_point_colors(&colors);
    }
    if kind == Kind::Line {
        let mut marker = ChartMarker::new();
        if chart.markers {
            marker_fill(&mut marker);
        } else {
            marker.set_none();
        }
        series.set_marker(&marker);
    }
    if s.trendline {
        series.set_trendline(ChartTrendline::new().set_type(ChartTrendlineType::Linear));
    }
    if chart.data_labels {
        series.set_data_label(ChartDataLabel::new().show_value());
    }
    if s.secondary {
        series.set_secondary_axis(true);
    }
}

fn axis_opts(axis: &mut rust_xlsxwriter::ChartAxis, o: &AxisOpts) {
    if !o.visible {
        axis.set_hidden(true);
    }
    if let Some(t) = &o.title {
        axis.set_name(t.as_str());
    }
    axis.set_major_gridlines(o.gridlines);
    if let Some(f) = &o.num_fmt {
        axis.set_num_format(f);
    }
    if let Some(v) = o.min {
        axis.set_min(v);
    }
    if let Some(v) = o.max {
        axis.set_max(v);
    }
}

/// The chart as rust_xlsxwriter builds it. A chart read from a file whose
/// series this model could not read is written as a stand-in, which
/// [`patch_xlsx`] swaps for the part as it was read.
fn build(sheet: &Sheet, chart: &Chart) -> XChart {
    let mut x = XChart::new(chart_type(chart.kind, chart.grouping, chart.markers));
    let mut combo: Option<XChart> = None;
    for (i, s) in chart.series.iter().enumerate() {
        match s.kind.filter(|k| *k != chart.kind) {
            Some(k) => {
                let other = combo.get_or_insert_with(|| XChart::new(chart_type(k, Grouping::Clustered, chart.markers)));
                add_series(other, chart, i, s, k);
            }
            None => add_series(&mut x, chart, i, s, chart.kind),
        }
    }
    if chart.series.is_empty() {
        let at = format!("={}$A$1", crate::formula::lexer::sheet_prefix(&sheet.name));
        x.add_series().set_values(at.as_str());
    }
    if let Some(other) = &combo {
        x.combine(other);
    }
    match chart.title.as_deref() {
        None => {
            x.title().set_hidden();
        }
        Some("") if chart.series.len() > 1 || chart.kind.is_round() => {
            x.title().set_name("Chart Title");
        }
        Some("") => {}
        Some(t) => {
            x.title().set_name(t);
        }
    }
    match chart.legend {
        None => {
            x.legend().set_hidden();
        }
        Some(p) => {
            x.legend().set_position(match p {
                LegendPos::Right => ChartLegendPosition::Right,
                LegendPos::Bottom => ChartLegendPosition::Bottom,
                LegendPos::Top => ChartLegendPosition::Top,
                LegendPos::Left => ChartLegendPosition::Left,
            });
        }
    }
    // rust_xlsxwriter's X axis is the horizontal one, which for a bar chart
    // is the value axis.
    if chart.kind == Kind::Bar {
        axis_opts(x.x_axis(), &chart.val_axis);
        axis_opts(x.y_axis(), &chart.cat_axis);
    } else if !chart.kind.is_round() {
        axis_opts(x.x_axis(), &chart.cat_axis);
        axis_opts(x.y_axis(), &chart.val_axis);
    }
    x.show_empty_cells_as(match chart.empty {
        Empty::Gap => ChartEmptyCells::Gaps,
        Empty::Zero => ChartEmptyCells::Zero,
        Empty::Span => ChartEmptyCells::Connected,
    });
    if chart.show_hidden {
        x.show_hidden_data();
    }
    let (_, _, w, h) = chart.anchor.rect(sheet);
    x.set_width(w.round().max(20.0) as u32).set_height(h.round().max(20.0) as u32);
    if !chart.name.is_empty() {
        x.set_name(&chart.name);
    }
    x
}

/// Where each chart of a sheet is inserted: its top left cell and the pixel
/// offsets into it. rust_xlsxwriter keeps one chart per place, so a chart on
/// the very spot of another is nudged a pixel right.
fn places(sheet: &Sheet) -> Vec<(u32, u32, u32, u32)> {
    let mut out: Vec<(u32, u32, u32, u32)> = Vec::new();
    for c in &sheet.drawings.charts {
        let a = c.anchor;
        let mut key = (a.from.row, a.from.col, a.from_dy.round().max(0.0) as u32, a.from_dx.round().max(0.0) as u32);
        while out.contains(&key) {
            key.3 += 1;
        }
        out.push(key);
    }
    out
}

/// Write the sheet's charts through rust_xlsxwriter.
pub(crate) fn write(sheet: &Sheet, ws: &mut Worksheet) -> Result<(), XlsxError> {
    for (chart, (row, col, dy, dx)) in sheet.drawings.charts.iter().zip(places(sheet)) {
        let col = u16::try_from(col).map_err(|_| XlsxError::RowColumnLimitError)?;
        ws.insert_chart_with_offset(row, col, &build(sheet, chart), dx, dy)?;
    }
    Ok(())
}

// ------------------------------------------------------------- patching

/// The chart part as read, if it can go back as it was: the chart has not
/// changed, and the part points at nothing but what can be dropped (the
/// embedded workbook and user shapes, whose parts are not kept).
fn reusable(chart: &Chart) -> Option<String> {
    let kept = chart.kept.as_ref()?;
    if !chart.part_eq(&kept.as_read) {
        return None;
    }
    let mut xml = kept.xml.clone();
    for name in ["externalData", "userShapes"] {
        xml = strip_element(&xml, name);
    }
    (!xml.contains("r:id=") && !xml.contains("r:embed=") && !xml.contains("r:link=")).then_some(xml)
}

/// `xml` without the elements of local name `name` (any prefix).
fn strip_element(xml: &str, name: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    loop {
        let found = rest.match_indices('<').find(|(i, _)| {
            let tag = &rest[i + 1..];
            let local = tag.split([' ', '/', '>']).next().unwrap_or_default();
            local.rsplit(':').next() == Some(name) && !local.is_empty()
        });
        let Some((start, _)) = found else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..start]);
        let tag_end = match rest[start..].find('>') {
            Some(e) => start + e,
            None => return out,
        };
        if rest[..tag_end].ends_with('/') {
            rest = &rest[tag_end + 1..];
            continue;
        }
        let qname = rest[start + 1..].split([' ', '/', '>']).next().unwrap_or_default().to_string();
        let close = format!("</{qname}>");
        rest = match rest[tag_end..].find(&close) {
            Some(e) => &rest[tag_end + e + close.len()..],
            None => "",
        };
    }
}

/// Whether any chart's part as read can go back into the saved file.
pub fn wants_patch(book: &Book) -> bool {
    book.sheets().iter().any(|s| s.drawings.charts.iter().any(|c| reusable(c).is_some()))
}

fn rels_in(files: &[(String, Vec<u8>)], part: &str) -> HashMap<String, String> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let path = format!("{dir}/_rels/{file}.rels");
    let Some((_, data)) = files.iter().find(|(n, _)| *n == path) else { return HashMap::new() };
    let Ok(root) = tree(&String::from_utf8_lossy(data)) else { return HashMap::new() };
    root.all("Relationship").filter_map(|r| Some((r.attr("Id")?.to_string(), resolve(dir, r.attr("Target")?)))).collect()
}

/// Put back, in the archive rust_xlsxwriter wrote, the chart part as read
/// for every chart that has not changed since. Charts are found by where
/// they were inserted: rust_xlsxwriter orders them by place, not by the
/// order of the sheet's list.
pub fn patch_xlsx(book: &Book, files: &mut [(String, Vec<u8>)]) -> Result<(), String> {
    for (i, sheet) in book.sheets().iter().enumerate() {
        let wanted: Vec<((u32, u32, u32, u32), String)> = sheet
            .drawings
            .charts
            .iter()
            .zip(places(sheet))
            .filter_map(|(c, key)| Some((key, reusable(c)?)))
            .collect();
        if wanted.is_empty() {
            continue;
        }
        let ws = format!("xl/worksheets/sheet{}.xml", i + 1);
        let Some(drawing) = rels_in(files, &ws).into_values().find(|t| t.contains("/drawings/")) else { continue };
        let Some((_, data)) = files.iter().find(|(n, _)| *n == drawing) else { continue };
        let Ok(root) = tree(&String::from_utf8_lossy(data)) else { continue };
        let rels = rels_in(files, &drawing);
        let mut swaps: Vec<(String, String)> = Vec::new();
        for anchor in root.all("twoCellAnchor") {
            let Some(from) = anchor.child("from") else { continue };
            let (cell, dx, dy) = cell_at(from);
            let key = (cell.row, cell.col, dy.round() as u32, dx.round() as u32);
            let Some((_, xml)) = wanted.iter().find(|(k, _)| *k == key) else { continue };
            let Some(part) = anchor.find("chart").and_then(|c| c.attr("id")).and_then(|id| rels.get(id)) else { continue };
            swaps.push((part.clone(), xml.clone()));
        }
        for (part, xml) in swaps {
            if let Some((_, data)) = files.iter_mut().find(|(n, _)| *n == part) {
                *data = xml.into_bytes();
            }
        }
    }
    Ok(())
}
