//! What a chart's references point at, read as it is to be plotted: the
//! category labels and each series' numbers, with hidden and empty cells
//! treated as Select Data's Hidden and Empty Cells settings say.

use super::{Chart, Empty, Kind, Text, palette_color};
use crate::addr::{CellRef, Range};
use crate::book::Book;
use crate::value::Value;

/// A chart's data, read from the workbook.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plot {
    pub categories: Vec<String>,
    pub series: Vec<PlotSeries>,
    /// The number format of the first value cell, for value axes and data
    /// labels "linked to source".
    pub value_format: String,
    /// The same for scatter X values.
    pub x_format: String,
}

/// One series as plotted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlotSeries {
    pub name: String,
    /// None where nothing is plotted (an empty cell left as a gap, or an
    /// error).
    pub values: Vec<Option<f64>>,
    /// A scatter series' X values; empty for other charts.
    pub xs: Vec<Option<f64>>,
    pub kind: Kind,
    pub secondary: bool,
    pub color: u32,
    pub trendline: bool,
}

/// Read a reference such as `Sheet1!$A$1:$A$5` or `'My data'!B2` (an `=`
/// before it is allowed): the sheet, relative to `home` when it names none,
/// and the range.
pub fn parse_ref(book: &Book, home: usize, text: &str) -> Option<(usize, Range)> {
    let text = text.trim().trim_start_matches('=');
    let (sheet, area) = match text.rfind('!') {
        Some(i) => {
            let name = &text[..i];
            let name = match name.strip_prefix('\'').and_then(|n| n.strip_suffix('\'')) {
                Some(quoted) => quoted.replace("''", "'"),
                None => name.to_string(),
            };
            (book.sheet_index(&name)?, &text[i + 1..])
        }
        None => (home, text),
    };
    Some((sheet, Range::parse(area)?))
}

/// The cells of a range in reading order: along the row, then down.
pub fn cells(r: Range) -> impl Iterator<Item = CellRef> {
    (r.start.row..=r.end.row).flat_map(move |row| (r.start.col..=r.end.col).map(move |col| CellRef::new(row, col)))
}

/// The most points a series is read to, so a whole column chosen by mistake
/// does not stall drawing.
const MAX_POINTS: usize = 4000;

/// Which cells of a reference are plotted: all of them, or those not in a
/// hidden row or column.
fn visible(book: &Book, sheet: usize, r: Range, show_hidden: bool) -> Vec<CellRef> {
    let s = book.sheet(sheet);
    cells(r)
        .filter(|c| show_hidden || !(s.rows.is_hidden(c.row) || s.cols.is_hidden(c.col)))
        .take(MAX_POINTS)
        .collect()
}

fn number(v: &Value, empty: Empty) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        // Excel plots text and logical values in a series as zero.
        Value::Text(_) | Value::Bool(_) => Some(0.0),
        Value::Empty if empty == Empty::Zero => Some(0.0),
        Value::Empty | Value::Error(_) => None,
    }
}

/// The text of a chart title or series name.
pub fn text(book: &Book, home: usize, t: &Text) -> String {
    match t {
        Text::Lit(s) => s.clone(),
        Text::Ref(r) => parse_ref(book, home, r)
            .map(|(s, range)| cells(range).map(|c| book.view(s, c).text).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" "))
            .unwrap_or_default(),
    }
}

/// Read everything `chart`, on sheet `home`, plots.
pub fn resolve(book: &Book, home: usize, chart: &Chart) -> Plot {
    let mut plot = Plot::default();
    for (i, s) in chart.series.iter().enumerate() {
        let Some((sheet, range)) = parse_ref(book, home, &s.values) else { continue };
        let at = visible(book, sheet, range, chart.show_hidden);
        if plot.value_format.is_empty()
            && let Some(&first) = at.first()
        {
            plot.value_format = book.style_at(sheet, first).format_code().to_string();
        }
        let values: Vec<Option<f64>> = at.iter().map(|&c| number(book.value(sheet, c), chart.empty)).collect();
        let mut xs = Vec::new();
        if let Some((cs, cr)) = s.categories.as_deref().and_then(|c| parse_ref(book, home, c)) {
            let cat_cells = visible(book, cs, cr, chart.show_hidden);
            if chart.kind == Kind::Scatter {
                xs = cat_cells.iter().map(|&c| number(book.value(cs, c), Empty::Gap)).collect();
                if plot.x_format.is_empty()
                    && let Some(&first) = cat_cells.first()
                {
                    plot.x_format = book.style_at(cs, first).format_code().to_string();
                }
            }
            if plot.categories.is_empty() {
                plot.categories = cat_cells.iter().map(|&c| book.view(cs, c).text).collect();
            }
        }
        let name = s.name.as_ref().map(|t| text(book, home, t)).unwrap_or_else(|| format!("Series{}", i + 1));
        plot.series.push(PlotSeries {
            name,
            values,
            xs,
            kind: s.kind.unwrap_or(chart.kind),
            secondary: s.secondary,
            color: s.color.unwrap_or_else(|| palette_color(chart.palette, i)),
            trendline: s.trendline,
        });
    }
    let longest = plot.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    if plot.categories.len() < longest {
        let from = plot.categories.len();
        plot.categories.extend((from..longest).map(|i| (i + 1).to_string()));
    }
    plot
}
