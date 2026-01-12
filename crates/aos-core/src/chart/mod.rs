//! Charts: the drawing layer over a sheet.
//!
//! Owned by WP3 (this folder and `aos-app/src/chart/`). A chart is kept as
//! Excel keeps it: series that point at ranges of cells by reference, never
//! copies of the numbers, so a chart follows its cells as they change. The
//! pieces:
//!
//! - this file: the model, making a chart from a selection the way Insert
//!   Chart and Recommended Charts do, Switch Row/Column, Quick Layout, and
//!   keeping anchors and references right as rows, columns and sheets change;
//! - `data`: reading what a chart's references point at, as numbers and
//!   labels to plot;
//! - `scale`: Excel's automatic axis bounds and major unit;
//! - `scene`: laying a chart out as boxes, lines, polygons and text, which
//!   the grid paints and the PDF writer can draw;
//! - `xlsx`: DrawingML chart parts and drawing anchors in .xlsx.

pub mod data;
pub mod scale;
pub mod scene;
pub mod xlsx;

use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, Range};
use crate::book::Book;
use crate::formula::rewrite::{Edit, rewrite};
use crate::sheet::{Sheet, SheetPart};
use crate::value::Value;

pub use data::{Plot, PlotSeries, resolve};
pub use scene::{Align, Prim, render};

/// Everything drawn over one sheet. Changed through `Book::edit_meta`
/// (`m.drawings`), one undo step per change.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Drawings {
    pub charts: Vec<Chart>,
}

/// The chart families Insert Chart offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Column,
    Bar,
    Line,
    Area,
    Pie,
    Doughnut,
    Scatter,
}

impl Kind {
    /// Pie and doughnut have no axes and plot one series as slices.
    pub fn is_round(self) -> bool {
        matches!(self, Kind::Pie | Kind::Doughnut)
    }

    /// Whether the family has clustered, stacked and 100% forms.
    pub fn groups(self) -> bool {
        matches!(self, Kind::Column | Kind::Bar | Kind::Line | Kind::Area)
    }
}

/// How the series of one family sit against each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Grouping {
    /// Side by side (columns, bars) or each on its own (lines, areas).
    #[default]
    Clustered,
    Stacked,
    /// Stacked, each category scaled to 100%.
    Percent,
}

/// Where the legend sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LegendPos {
    Right,
    #[default]
    Bottom,
    Top,
    Left,
}

/// What an empty cell in a series becomes (Hidden and Empty Cells).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Empty {
    #[default]
    Gap,
    Zero,
    /// Connect the line across it.
    Span,
}

/// A piece of chart text: typed, or taken from a cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Text {
    /// A reference such as `Sheet1!$B$1`, without the `=`.
    Ref(String),
    Lit(String),
}

/// One axis's options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AxisOpts {
    pub visible: bool,
    pub title: Option<String>,
    pub gridlines: bool,
    /// The number format of the labels; None takes the source cells'
    /// ("Linked to source").
    pub num_fmt: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl AxisOpts {
    fn new(gridlines: bool) -> Self {
        AxisOpts { visible: true, title: None, gridlines, num_fmt: None, min: None, max: None }
    }
}

/// One series: references to its name, categories and values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub name: Option<Text>,
    /// The category labels, or the X values of a scatter chart.
    pub categories: Option<String>,
    pub values: String,
    /// The family this series is drawn as when it differs from the chart's
    /// (a combo chart).
    pub kind: Option<Kind>,
    /// Plotted against a second value axis on the right.
    pub secondary: bool,
    /// Its fill or line colour, `0xRRGGBB`, when not the palette's.
    pub color: Option<u32>,
    /// A linear trendline through it.
    pub trendline: bool,
}

impl Series {
    pub fn new(values: impl Into<String>) -> Self {
        Series { name: None, categories: None, values: values.into(), kind: None, secondary: false, color: None, trendline: false }
    }
}

/// The colour palettes of Chart Styles > Change Colors.
pub const PALETTES: [(&str, [u32; 6]); 5] = [
    ("Colorful", [0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47]),
    ("Colorful 2", [0xED7D31, 0xFFC000, 0x70AD47, 0x4472C4, 0xA5A5A5, 0x5B9BD5]),
    ("Monochromatic Blue", [0x264478, 0x335AA1, 0x4472C4, 0x698ED0, 0x8FAADC, 0xB4C7E7]),
    ("Monochromatic Orange", [0x9E480E, 0xC55A11, 0xED7D31, 0xF1975A, 0xF4B183, 0xF8CBAD]),
    ("Monochromatic Gray", [0x3B3B3B, 0x595959, 0x7F7F7F, 0xA5A5A5, 0xBFBFBF, 0xD9D9D9]),
];

/// The colour of series (or slice) `i` in palette `palette`.
pub fn palette_color(palette: usize, i: usize) -> u32 {
    let colors = PALETTES[palette.min(PALETTES.len() - 1)].1;
    colors[i % colors.len()]
}

/// The Quick Layouts Chart Design offers, by name.
pub const LAYOUTS: [&str; 5] = [
    "Layout 1: title, legend on the right",
    "Layout 2: title, legend on top, data labels, no value axis",
    "Layout 3: title, legend at the bottom",
    "Layout 4: data labels and legend, no title",
    "Layout 5: title and axis titles, no legend",
];

/// One chart and where it sits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    pub anchor: Anchor,
    /// The name on the Selection pane, "Chart 1".
    pub name: String,
    pub kind: Kind,
    pub grouping: Grouping,
    /// Line and scatter charts draw a marker at each point.
    pub markers: bool,
    pub series: Vec<Series>,
    /// None: no title. Some(""): the automatic one (the series' name when
    /// there is one series, "Chart Title" otherwise).
    pub title: Option<String>,
    pub legend: Option<LegendPos>,
    pub data_labels: bool,
    /// The category (X) axis and the value (Y) axis.
    pub cat_axis: AxisOpts,
    pub val_axis: AxisOpts,
    /// Index into [`PALETTES`].
    pub palette: usize,
    pub empty: Empty,
    /// Plot the cells of hidden rows and columns too.
    pub show_hidden: bool,
    /// The chart part as it was read, written back as it was while the
    /// chart is unchanged, so what this model does not hold survives.
    pub kept: Option<Box<Kept>>,
}

/// A chart part as read, and the model read from it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub xml: String,
    pub as_read: Chart,
}

impl Default for Chart {
    fn default() -> Self {
        Chart {
            anchor: Anchor::default(),
            name: String::new(),
            kind: Kind::Column,
            grouping: Grouping::Clustered,
            markers: true,
            series: Vec::new(),
            title: Some(String::new()),
            legend: Some(LegendPos::Bottom),
            data_labels: false,
            cat_axis: AxisOpts::new(false),
            val_axis: AxisOpts::new(true),
            palette: 0,
            empty: Empty::Gap,
            show_hidden: false,
            kept: None,
        }
    }
}

/// Where a drawing is anchored: the cell its top left corner is in and the
/// cell its bottom right corner is in, as `<xdr:twoCellAnchor>` gives them,
/// each with how far into that cell (pixels at 100% zoom).
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Anchor {
    pub from: CellRef,
    pub to: CellRef,
    pub from_dx: f32,
    pub from_dy: f32,
    pub to_dx: f32,
    pub to_dy: f32,
}

impl Anchor {
    /// The box in sheet pixels at 100% zoom: left, top, width, height.
    pub fn rect(&self, sheet: &Sheet) -> (f64, f64, f64, f64) {
        let x0 = sheet.cols.offset(self.from.col) + f64::from(self.from_dx);
        let y0 = sheet.rows.offset(self.from.row) + f64::from(self.from_dy);
        let x1 = sheet.cols.offset(self.to.col) + f64::from(self.to_dx);
        let y1 = sheet.rows.offset(self.to.row) + f64::from(self.to_dy);
        (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// The anchor of a box given in sheet pixels at 100% zoom. With `snap`,
    /// the corners go to the nearest cell edges, as Alt does while dragging.
    pub fn from_rect(sheet: &Sheet, x: f64, y: f64, w: f64, h: f64, snap: bool) -> Anchor {
        let corner = |axis: &crate::sheet::Axis, at: f64| -> (u32, f32) {
            let at = at.max(0.0);
            let i = axis.index_at(at);
            let start = axis.offset(i);
            let size = f64::from(axis.size(i));
            let d = (at - start).clamp(0.0, size);
            if !snap {
                (i, d as f32)
            } else if d * 2.0 >= size {
                (i + 1, 0.0)
            } else {
                (i, 0.0)
            }
        };
        let (fc, fdx) = corner(&sheet.cols, x);
        let (fr, fdy) = corner(&sheet.rows, y);
        let (tc, tdx) = corner(&sheet.cols, x + w.max(1.0));
        let (tr, tdy) = corner(&sheet.rows, y + h.max(1.0));
        Anchor { from: CellRef::new(fr, fc), to: CellRef::new(tr.max(fr), tc.max(fc)), from_dx: fdx, from_dy: fdy, to_dx: tdx, to_dy: tdy }
    }

    /// A chart's default place: Excel's 480 by 288 pixels, its top left on
    /// `at`.
    pub fn place(sheet: &Sheet, at: CellRef) -> Anchor {
        let (x, y) = (sheet.cols.offset(at.col), sheet.rows.offset(at.row));
        Anchor::from_rect(sheet, x, y, 480.0, 288.0, false)
    }
}

impl Chart {
    /// The title as drawn, or None when there is none.
    pub fn shown_title(&self, plot: &Plot) -> Option<String> {
        match self.title.as_deref() {
            None => None,
            Some("") if plot.series.len() == 1 && !plot.series[0].name.is_empty() => Some(plot.series[0].name.clone()),
            Some("") => Some("Chart Title".to_string()),
            Some(t) => Some(t.to_string()),
        }
    }

    /// Whether two charts write the same chart part: everything but where
    /// they sit and what they are called.
    pub fn part_eq(&self, other: &Chart) -> bool {
        let strip = |c: &Chart| Chart { anchor: Anchor::default(), name: String::new(), kept: None, ..c.clone() };
        strip(self) == strip(other)
    }

    /// Quick Layout `n` (0 based, see [`LAYOUTS`]).
    pub fn apply_layout(&mut self, n: usize) {
        let (title, legend, labels, val_axis, axis_titles) = match n {
            0 => (true, Some(LegendPos::Right), false, true, false),
            1 => (true, Some(LegendPos::Top), true, false, false),
            2 => (true, Some(LegendPos::Bottom), false, true, false),
            3 => (false, Some(LegendPos::Bottom), true, true, false),
            _ => (true, None, false, true, true),
        };
        self.title = if title { Some(self.title.clone().unwrap_or_default()) } else { None };
        self.legend = legend;
        self.data_labels = labels;
        self.val_axis.visible = val_axis;
        let name = |t: &Option<String>| if axis_titles { Some(t.clone().unwrap_or_else(|| "Axis Title".to_string())) } else { None };
        self.cat_axis.title = name(&self.cat_axis.title);
        self.val_axis.title = name(&self.val_axis.title);
    }

    /// Change Chart Type: a family and grouping for the whole chart, or a
    /// combo (the chart's family with the last series as a line on a second
    /// axis, Excel's "Clustered Column - Line on Secondary Axis").
    pub fn set_type(&mut self, kind: Kind, grouping: Grouping, combo: bool) {
        self.kind = kind;
        self.grouping = if kind.groups() { grouping } else { Grouping::Clustered };
        let last = self.series.len().saturating_sub(1);
        for (i, s) in self.series.iter_mut().enumerate() {
            let line = combo && i == last && i > 0;
            s.kind = line.then_some(Kind::Line);
            s.secondary = line;
        }
    }

    /// Whether this is a combo chart.
    pub fn is_combo(&self) -> bool {
        self.series.iter().any(|s| s.kind.is_some_and(|k| k != self.kind))
    }

    /// The block of cells the series were made from, and whether they run
    /// along its rows: what Switch Row/Column and Select Data's range read.
    pub fn source(&self, book: &Book, home: usize) -> Option<(usize, Range, bool)> {
        let mut sheet = None;
        let mut block: Option<Range> = None;
        let mut by_rows = None;
        let mut take = |r: &str, values: bool| -> Option<()> {
            let (s, range) = data::parse_ref(book, home, r)?;
            if *sheet.get_or_insert(s) != s || (values && range.rows() > 1 && range.cols() > 1) {
                return None;
            }
            if values && (range.rows() > 1 || range.cols() > 1) {
                by_rows.get_or_insert(range.rows() == 1);
            }
            block = Some(block.map_or(range, |b| b.union(&range)));
            Some(())
        };
        for s in &self.series {
            take(&s.values, true)?;
            if let Some(c) = &s.categories {
                take(c, false)?;
            }
            if let Some(Text::Ref(n)) = &s.name {
                take(n, false)?;
            }
        }
        Some((sheet?, block?, by_rows.unwrap_or(false)))
    }

    /// Switch Row/Column: the same block of cells read the other way. False
    /// when the series do not come from one block.
    pub fn switch_row_col(&mut self, book: &Book, home: usize) -> bool {
        let Some((sheet, block, by_rows)) = self.source(book, home) else { return false };
        self.set_source(book, sheet, block, Some(!by_rows))
    }

    /// Select Data's Chart data range: the series made again from `range`,
    /// keeping the chart's type and look.
    pub fn set_source(&mut self, book: &Book, sheet: usize, range: Range, by_rows: Option<bool>) -> bool {
        let Some(made) = from_range(book, sheet, range, self.kind, by_rows) else { return false };
        let combo = self.is_combo();
        self.series = made.series;
        if self.kind.is_round() {
            self.series.truncate(1);
        }
        if combo {
            self.set_type(self.kind, self.grouping, true);
        }
        true
    }
}

/// Whether a cell counts as a label (text) rather than data when deciding
/// which row and column of a selection are headings.
fn is_label(book: &Book, sheet: usize, c: CellRef) -> bool {
    matches!(book.value(sheet, c), Value::Text(_))
}

fn is_blank(book: &Book, sheet: usize, c: CellRef) -> bool {
    matches!(book.value(sheet, c), Value::Empty)
}

/// An absolute reference to `r` on `sheet`, as a series keeps it.
pub fn abs_ref(book: &Book, sheet: usize, r: Range) -> String {
    let prefix = crate::formula::lexer::sheet_prefix(&book.sheet(sheet).name);
    let cell = |c: CellRef| format!("${}${}", crate::addr::col_name(c.col), c.row + 1);
    if r.start == r.end { format!("{prefix}{}", cell(r.start)) } else { format!("{prefix}{}:{}", cell(r.start), cell(r.end)) }
}

/// A chart of `kind` made from the cells of `range`, as Insert Chart makes
/// one: a first row of labels names the series, a first column of labels
/// gives the categories (a blank top left corner makes both headings), and
/// the series run down the columns unless there are more columns than rows
/// (`by_rows` overrides). A scatter chart takes the first column of numbers
/// as the X values. None when there is nothing to plot.
pub fn from_range(book: &Book, sheet: usize, range: Range, kind: Kind, by_rows: Option<bool>) -> Option<Chart> {
    let Range { start, end } = range;
    let labels = |cells: &mut dyn Iterator<Item = CellRef>| {
        let cells: Vec<CellRef> = cells.collect();
        cells.iter().all(|&c| is_label(book, sheet, c) || is_blank(book, sheet, c)) && cells.iter().any(|&c| is_label(book, sheet, c))
    };
    let corner_blank = is_blank(book, sheet, start);
    let row_labels = labels(&mut (start.col + 1..=end.col).map(|c| CellRef::new(start.row, c)));
    let col_labels = labels(&mut (start.row + 1..=end.row).map(|r| CellRef::new(r, start.col)));
    let multi = range.rows() > 1 && range.cols() > 1;
    let head_row = multi && (row_labels || (corner_blank && col_labels) || (row_labels && is_label(book, sheet, start)));
    let head_col = multi && (col_labels || (corner_blank && row_labels));
    let first_row = start.row + u32::from(head_row);
    let first_col = start.col + u32::from(head_col);
    if first_row > end.row || first_col > end.col {
        return None;
    }
    let data = Range::new(CellRef::new(first_row, first_col), end);
    let by_rows = by_rows.unwrap_or(data.cols() > data.rows());
    let line = |r: Range| abs_ref(book, sheet, r);
    let mut series = Vec::new();
    // A scatter chart's first data column (row) is the X values, unless the
    // first column is already the categories.
    let scatter_x = kind == Kind::Scatter && !head_col && if by_rows { data.rows() > 1 } else { data.cols() > 1 };
    // Lines of the data block: rows when the series run along rows.
    let (lines, span) = if by_rows { (first_row..=end.row, (first_col, end.col)) } else { (first_col..=end.col, (first_row, end.row)) };
    let along = |i: u32| {
        if by_rows {
            Range::new(CellRef::new(i, span.0), CellRef::new(i, span.1))
        } else {
            Range::new(CellRef::new(span.0, i), CellRef::new(span.1, i))
        }
    };
    let heading = |i: u32| if by_rows { CellRef::new(i, start.col) } else { CellRef::new(start.row, i) };
    let (has_name, has_cats) = if by_rows { (head_col, head_row) } else { (head_row, head_col) };
    let cats = has_cats.then(|| {
        if by_rows {
            Range::new(CellRef::new(start.row, first_col), CellRef::new(start.row, end.col))
        } else {
            Range::new(CellRef::new(first_row, start.col), CellRef::new(end.row, start.col))
        }
    });
    let mut lines = lines;
    let xs = if scatter_x { lines.next().map(along) } else { cats };
    for i in lines {
        let mut s = Series::new(line(along(i)));
        s.categories = xs.map(line);
        s.name = has_name.then(|| Text::Ref(line(Range::cell(heading(i)))));
        series.push(s);
    }
    if series.is_empty() {
        return None;
    }
    let mut chart = Chart { kind, series, ..Chart::default() };
    if kind.is_round() {
        chart.series.truncate(1);
    }
    Some(chart)
}

/// One of Insert Chart's chart types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: Kind,
    pub grouping: Grouping,
    pub combo: bool,
    pub label: &'static str,
}

const fn suggest(kind: Kind, grouping: Grouping, combo: bool, label: &'static str) -> Suggestion {
    Suggestion { kind, grouping, combo, label }
}

/// Every chart type Insert Chart's All Charts list offers.
pub const ALL_TYPES: [Suggestion; 15] = [
    suggest(Kind::Column, Grouping::Clustered, false, "Clustered Column"),
    suggest(Kind::Column, Grouping::Stacked, false, "Stacked Column"),
    suggest(Kind::Column, Grouping::Percent, false, "100% Stacked Column"),
    suggest(Kind::Bar, Grouping::Clustered, false, "Clustered Bar"),
    suggest(Kind::Bar, Grouping::Stacked, false, "Stacked Bar"),
    suggest(Kind::Bar, Grouping::Percent, false, "100% Stacked Bar"),
    suggest(Kind::Line, Grouping::Clustered, false, "Line with Markers"),
    suggest(Kind::Line, Grouping::Stacked, false, "Stacked Line"),
    suggest(Kind::Area, Grouping::Clustered, false, "Area"),
    suggest(Kind::Area, Grouping::Stacked, false, "Stacked Area"),
    suggest(Kind::Area, Grouping::Percent, false, "100% Stacked Area"),
    suggest(Kind::Pie, Grouping::Clustered, false, "Pie"),
    suggest(Kind::Doughnut, Grouping::Clustered, false, "Doughnut"),
    suggest(Kind::Scatter, Grouping::Clustered, false, "Scatter"),
    suggest(Kind::Column, Grouping::Clustered, true, "Clustered Column - Line on Secondary Axis"),
];

/// Recommended Charts for the cells of `range`, best first, after the shape
/// of the data: numbers against numbers suggest a scatter chart, a long run
/// of categories or dates a line, one short series of positive numbers a
/// pie, several series stacked columns and a combo.
pub fn recommend(book: &Book, sheet: usize, range: Range) -> Vec<Suggestion> {
    let Some(chart) = from_range(book, sheet, range, Kind::Column, None) else { return Vec::new() };
    let plot = resolve(book, sheet, &chart);
    let n_series = plot.series.len();
    let n_points = plot.series.first().map_or(0, |s| s.values.len());
    let cats = chart.series[0].categories.as_ref().and_then(|c| data::parse_ref(book, sheet, c));
    // Numbers against numbers: numeric categories, or two or more columns of
    // numbers with no labels beside them.
    let numeric_cats = cats.is_some_and(|(s, r)| data::cells(r).all(|c| matches!(book.value(s, c), Value::Number(_))))
        || (cats.is_none() && n_series >= 2);
    let dated = cats.is_some_and(|(s, r)| data::cells(r).any(|c| book.style_at(s, c).format_code().contains(['d', 'y'])));
    let all_positive = plot.series.iter().flat_map(|s| s.values.iter().flatten()).all(|v| *v >= 0.0);
    let pick = |label: &str| *ALL_TYPES.iter().find(|t| t.label == label).unwrap_or(&ALL_TYPES[0]);
    let mut out = Vec::new();
    if numeric_cats && !dated {
        out.push(pick("Scatter"));
    }
    if dated || n_points > 12 {
        out.push(pick("Line with Markers"));
    }
    out.push(pick("Clustered Column"));
    out.push(pick("Clustered Bar"));
    if n_series == 1 && n_points <= 8 && all_positive {
        out.push(pick("Pie"));
    }
    if n_series > 1 {
        out.push(pick("Stacked Column"));
        out.push(pick("Clustered Column - Line on Secondary Axis"));
    }
    out.push(pick("Line with Markers"));
    out.push(pick("Area"));
    let mut seen = Vec::new();
    out.retain(|s| {
        let fresh = !seen.contains(s);
        seen.push(*s);
        fresh
    });
    out
}

/// One chart of a sheet laid out for printing or export: its box in sheet
/// pixels at 100% zoom and its shapes, from the box's top left corner.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub prims: Vec<Prim>,
}

/// Every chart of a sheet, laid out at its size, for the print path: the
/// PDF writer draws each `Placed` over the cells it covers.
pub fn placed(book: &Book, sheet: usize) -> Vec<Placed> {
    let s = book.sheet(sheet);
    s.drawings
        .charts
        .iter()
        .map(|c| {
            let (x, y, w, h) = c.anchor.rect(s);
            let plot = resolve(book, sheet, c);
            Placed { x, y, w, h, prims: render(c, &plot, w as f32, h as f32, 1.0, book.date1904()) }
        })
        .collect()
}

impl Drawings {
    /// A name no chart on the sheet has yet: "Chart 1", "Chart 2", ...
    pub fn next_name(&self) -> String {
        (1..).map(|n| format!("Chart {n}")).find(|n| !self.charts.iter().any(|c| &c.name == n)).unwrap_or_default()
    }

    /// The topmost chart under a point given in sheet pixels at 100% zoom.
    pub fn hit(&self, sheet: &Sheet, x: f64, y: f64) -> Option<usize> {
        self.charts.iter().rposition(|c| {
            let (cx, cy, w, h) = c.anchor.rect(sheet);
            x >= cx && x <= cx + w && y >= cy && y <= cy + h
        })
    }
}

/// Move one anchor corner for rows (or columns) `at..at + count` inserted
/// or deleted, as "Move and size with cells" does.
fn shift_corner(i: &mut u32, d: &mut f32, at: u32, count: u32, insert: bool) {
    if insert {
        if *i >= at {
            *i += count;
        }
    } else if *i >= at + count {
        *i -= count;
    } else if *i >= at {
        *i = at;
        *d = 0.0;
    }
}

impl SheetPart for Drawings {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        for c in &mut self.charts {
            let a = &mut c.anchor;
            if rows {
                shift_corner(&mut a.from.row, &mut a.from_dy, at, count, insert);
                shift_corner(&mut a.to.row, &mut a.to_dy, at, count, insert);
            } else {
                shift_corner(&mut a.from.col, &mut a.from_dx, at, count, insert);
                shift_corner(&mut a.to.col, &mut a.to_dx, at, count, insert);
            }
        }
    }

    fn rewrite(&mut self, home: &str, edit: &Edit) {
        let fix = |r: &mut String| {
            if let Some(new) = rewrite(r, home, edit) {
                *r = new;
            }
        };
        for c in &mut self.charts {
            for s in &mut c.series {
                fix(&mut s.values);
                if let Some(cats) = &mut s.categories {
                    fix(cats);
                }
                if let Some(Text::Ref(n)) = &mut s.name {
                    fix(n);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
