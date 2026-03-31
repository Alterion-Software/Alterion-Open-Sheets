//! Data tools: AutoFilter criteria beyond a value list, multi-key sort
//! state, Remove Duplicates and Text to Columns.
//!
//! The AutoFilter's range and its value lists (`Sheet::filter`,
//! `Book::set_filter`) live in `edit.rs`; everything a filter column can say
//! besides a value list, and the filter's evaluation, is here. A column holds
//! either a value list (`AutoFilter::keep`) or one `ColumnFilter`
//! (`AutoFilter::criteria`), never both, as an Excel `<filterColumn>` does.
//!
//! In an .xlsx the whole `<autoFilter>` element (its filter columns and its
//! `<sortState>`) is written into the finished archive by [`patch_xlsx`],
//! since rust_xlsxwriter has no top 10, dynamic or colour filters and no sort
//! state; colours go in as differential formats (`<dxf>`) in the styles part.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};

use rust_xlsxwriter::{Worksheet, XlsxError};
use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, Range};
use crate::book::Book;
use crate::date;
use crate::edit::sort_cmp;
use crate::formula::criteria::wild_match;
use crate::formula::eval::cmp_text;
use crate::formula::rewrite::adjust_for_copy;
use crate::io::parts::SheetSource;
use crate::io::xml::{Node, esc, tree};
use crate::sheet::{AutoFilter, Sheet};
use crate::style::Rgb;
use crate::value::Value;

// ---------------------------------------------------------------------------
// The model

/// A column's filter that a list of kept values cannot say: custom
/// comparisons, top 10, above average, by colour, dynamic dates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ColumnFilter {
    /// One or two comparisons (`<customFilters>`), joined by And or Or.
    Custom { and: bool, conditions: Vec<Condition> },
    /// The largest or smallest `value` items, or `value` percent of them.
    Top10 { top: bool, percent: bool, value: f64 },
    /// Above or below average, or a date period relative to today.
    Dynamic(Dynamic),
    /// Cells filled with a colour, or whose text is in one (`font`). None is
    /// No Fill, or the automatic font colour.
    Color { font: bool, color: Option<Rgb> },
}

/// One comparison of a Custom AutoFilter. `value` is as typed: `*`, `?` and
/// `~` are wildcards for the equal and not-equal tests, and a value that
/// reads as a number or a date is compared as one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub op: Op,
    pub value: String,
}

impl Condition {
    pub fn new(op: Op, value: impl Into<String>) -> Self {
        Condition { op, value: value.into() }
    }
}

/// A Custom AutoFilter comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Equal,
    NotEqual,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
}

impl Op {
    pub const ALL: [Op; 6] = [Op::Equal, Op::NotEqual, Op::Greater, Op::GreaterOrEqual, Op::Less, Op::LessOrEqual];

    fn xml(self) -> &'static str {
        match self {
            Op::Equal => "equal",
            Op::NotEqual => "notEqual",
            Op::Greater => "greaterThan",
            Op::GreaterOrEqual => "greaterThanOrEqual",
            Op::Less => "lessThan",
            Op::LessOrEqual => "lessThanOrEqual",
        }
    }

    fn from_xml(s: &str) -> Op {
        Op::ALL.into_iter().find(|o| o.xml() == s).unwrap_or(Op::Equal)
    }
}

/// Excel's dynamic filters: the averages and the date periods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dynamic {
    AboveAverage,
    BelowAverage,
    Today,
    Yesterday,
    Tomorrow,
    ThisWeek,
    LastWeek,
    NextWeek,
    ThisMonth,
    LastMonth,
    NextMonth,
    ThisQuarter,
    LastQuarter,
    NextQuarter,
    ThisYear,
    LastYear,
    NextYear,
    YearToDate,
    /// A quarter of any year, 1 to 4.
    Quarter(u8),
    /// A month of any year, 1 to 12.
    Month(u8),
}

impl Dynamic {
    /// The relative date periods, in the order Excel's Date Filters menu
    /// lists them.
    pub const PERIODS: [Dynamic; 16] = [
        Dynamic::Tomorrow,
        Dynamic::Today,
        Dynamic::Yesterday,
        Dynamic::NextWeek,
        Dynamic::ThisWeek,
        Dynamic::LastWeek,
        Dynamic::NextMonth,
        Dynamic::ThisMonth,
        Dynamic::LastMonth,
        Dynamic::NextQuarter,
        Dynamic::ThisQuarter,
        Dynamic::LastQuarter,
        Dynamic::NextYear,
        Dynamic::ThisYear,
        Dynamic::LastYear,
        Dynamic::YearToDate,
    ];

    /// The `type` of a `<dynamicFilter>`.
    pub fn xml(self) -> String {
        match self {
            Dynamic::AboveAverage => "aboveAverage".into(),
            Dynamic::BelowAverage => "belowAverage".into(),
            Dynamic::Today => "today".into(),
            Dynamic::Yesterday => "yesterday".into(),
            Dynamic::Tomorrow => "tomorrow".into(),
            Dynamic::ThisWeek => "thisWeek".into(),
            Dynamic::LastWeek => "lastWeek".into(),
            Dynamic::NextWeek => "nextWeek".into(),
            Dynamic::ThisMonth => "thisMonth".into(),
            Dynamic::LastMonth => "lastMonth".into(),
            Dynamic::NextMonth => "nextMonth".into(),
            Dynamic::ThisQuarter => "thisQuarter".into(),
            Dynamic::LastQuarter => "lastQuarter".into(),
            Dynamic::NextQuarter => "nextQuarter".into(),
            Dynamic::ThisYear => "thisYear".into(),
            Dynamic::LastYear => "lastYear".into(),
            Dynamic::NextYear => "nextYear".into(),
            Dynamic::YearToDate => "yearToDate".into(),
            Dynamic::Quarter(q) => format!("Q{q}"),
            Dynamic::Month(m) => format!("M{m}"),
        }
    }

    pub fn from_xml(s: &str) -> Option<Dynamic> {
        let numbered = |prefix: char, max: u8| {
            s.strip_prefix(prefix).and_then(|n| n.parse::<u8>().ok()).filter(|n| (1..=max).contains(n))
        };
        if let Some(q) = numbered('Q', 4) {
            return Some(Dynamic::Quarter(q));
        }
        if let Some(m) = numbered('M', 12) {
            return Some(Dynamic::Month(m));
        }
        [Dynamic::AboveAverage, Dynamic::BelowAverage].into_iter().chain(Dynamic::PERIODS).find(|d| d.xml() == s)
    }

    /// The words Excel's menus use.
    pub fn label(self) -> String {
        const MONTHS: [&str; 12] = [
            "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
            "November", "December",
        ];
        match self {
            Dynamic::AboveAverage => "Above Average".into(),
            Dynamic::BelowAverage => "Below Average".into(),
            Dynamic::Today => "Today".into(),
            Dynamic::Yesterday => "Yesterday".into(),
            Dynamic::Tomorrow => "Tomorrow".into(),
            Dynamic::ThisWeek => "This Week".into(),
            Dynamic::LastWeek => "Last Week".into(),
            Dynamic::NextWeek => "Next Week".into(),
            Dynamic::ThisMonth => "This Month".into(),
            Dynamic::LastMonth => "Last Month".into(),
            Dynamic::NextMonth => "Next Month".into(),
            Dynamic::ThisQuarter => "This Quarter".into(),
            Dynamic::LastQuarter => "Last Quarter".into(),
            Dynamic::NextQuarter => "Next Quarter".into(),
            Dynamic::ThisYear => "This Year".into(),
            Dynamic::LastYear => "Last Year".into(),
            Dynamic::NextYear => "Next Year".into(),
            Dynamic::YearToDate => "Year to Date".into(),
            Dynamic::Quarter(q) => format!("Quarter {q}"),
            Dynamic::Month(m) => MONTHS.get((m as usize).wrapping_sub(1)).copied().unwrap_or("Month").into(),
        }
    }

    /// The serials `[start, end)` a relative period covers, given today's.
    fn span(self, today: f64, date1904: bool) -> Option<(f64, f64)> {
        let (y, m, _) = date::ymd_from_serial(today, date1904)?;
        let (y, m) = (y as i64, m as i64);
        let first = |yy: i64, mm: i64| date::serial_from_ymd(yy, mm, 1, date1904);
        let months = |from: i64, len: i64| Some((first(y, from)?, first(y, from + len)?));
        let week = today - date::weekday_sun0(today, date1904) as f64;
        let quarter = (m - 1) / 3 * 3 + 1;
        Some(match self {
            Dynamic::Today => (today, today + 1.0),
            Dynamic::Yesterday => (today - 1.0, today),
            Dynamic::Tomorrow => (today + 1.0, today + 2.0),
            Dynamic::ThisWeek => (week, week + 7.0),
            Dynamic::LastWeek => (week - 7.0, week),
            Dynamic::NextWeek => (week + 7.0, week + 14.0),
            Dynamic::ThisMonth => months(m, 1)?,
            Dynamic::LastMonth => months(m - 1, 1)?,
            Dynamic::NextMonth => months(m + 1, 1)?,
            Dynamic::ThisQuarter => months(quarter, 3)?,
            Dynamic::LastQuarter => months(quarter - 3, 3)?,
            Dynamic::NextQuarter => months(quarter + 3, 3)?,
            Dynamic::ThisYear => (first(y, 1)?, first(y + 1, 1)?),
            Dynamic::LastYear => (first(y - 1, 1)?, first(y, 1)?),
            Dynamic::NextYear => (first(y + 1, 1)?, first(y + 2, 1)?),
            Dynamic::YearToDate => (first(y, 1)?, today + 1.0),
            Dynamic::AboveAverage | Dynamic::BelowAverage | Dynamic::Quarter(_) | Dynamic::Month(_) => return None,
        })
    }
}

/// The keys a range was last sorted by, as Excel's `<sortState>` keeps them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SortState {
    /// The cells sorted, headers left out.
    pub range: Range,
    /// Left to right: columns are reordered by the values in rows.
    pub columns: bool,
    pub case_sensitive: bool,
    /// The levels, most significant first.
    pub keys: Vec<SortKey>,
}

/// One level of a sort.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SortKey {
    /// The column (or, sorting left to right, the row) sorted on.
    pub index: u32,
    pub on: SortOn,
    /// Z to A; for a colour, On Bottom.
    pub descending: bool,
    /// A custom order, such as the days of the week. Values not in it come
    /// after those that are.
    pub list: Option<Vec<String>>,
}

impl SortKey {
    pub fn values(index: u32, descending: bool) -> Self {
        SortKey { index, on: SortOn::Values, descending, list: None }
    }
}

/// What a sort level compares.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SortOn {
    Values,
    /// Cells filled with this colour first (None: no fill).
    CellColor(Option<Rgb>),
    /// Cells whose text is in this colour first (None: automatic).
    FontColor(Option<Rgb>),
}

/// Excel's built-in custom lists.
pub const CUSTOM_LISTS: [&[&str]; 4] = [
    &["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    &["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"],
    &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    &[
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ],
];

// ---------------------------------------------------------------------------
// Filtering

/// One column's test, with what it needs worked out once for the column.
enum Test<'a> {
    Keep(HashSet<&'a str>),
    Custom { and: bool, conditions: &'a [Condition] },
    /// Numbers at or past the threshold pass.
    Threshold { top: bool, at: Option<f64> },
    Average { above: bool, mean: Option<f64> },
    Span(Option<(f64, f64)>),
    Quarter(u8),
    Month(u8),
    Color { font: bool, color: Option<Rgb> },
}

/// Whether a cell's value and shown text pass one custom comparison.
fn condition_passes(c: &Condition, v: &Value, text: &str) -> bool {
    let want = c.value.trim();
    let wanted_number = crate::input::text_to_number(want);
    if let (Value::Number(n), Some(w)) = (v, wanted_number) {
        return op_holds(c.op, n.partial_cmp(&w).unwrap_or(Ordering::Equal));
    }
    match c.op {
        Op::Equal => wild_match(want, text),
        Op::NotEqual => !wild_match(want, text),
        // Text against a number, or a number against text, never compares.
        _ if wanted_number.is_some() || matches!(v, Value::Number(_)) || text.is_empty() => false,
        op => op_holds(op, cmp_text(text, want)),
    }
}

fn op_holds(op: Op, o: Ordering) -> bool {
    match op {
        Op::Equal => o == Ordering::Equal,
        Op::NotEqual => o != Ordering::Equal,
        Op::Greater => o == Ordering::Greater,
        Op::GreaterOrEqual => o != Ordering::Less,
        Op::Less => o == Ordering::Less,
        Op::LessOrEqual => o != Ordering::Greater,
    }
}

/// The value at or past which a number is among the top (or bottom) `value`
/// items, or `value` percent of them.
fn threshold(mut nums: Vec<f64>, top: bool, percent: bool, value: f64) -> Option<f64> {
    if nums.is_empty() {
        return None;
    }
    nums.sort_by(|a, b| if top { b.total_cmp(a) } else { a.total_cmp(b) });
    let count = if percent { (nums.len() as f64 * value / 100.0).floor() } else { value.floor() };
    let count = (count.max(1.0) as usize).min(nums.len());
    nums.get(count - 1).copied()
}

/// The data rows of a filter: below its header row.
fn filter_rows(f: &AutoFilter) -> std::ops::RangeInclusive<u32> {
    f.range.start.row + 1..=f.range.end.row
}

impl Book {
    /// Today's serial, in this workbook's date system.
    fn today(&self) -> f64 {
        date::serial_from_naive(chrono::Local::now().date_naive(), self.date1904).unwrap_or(0.0)
    }

    /// A cell's fill (`font` false) or text colour, as the grid shows it:
    /// conditional formatting and tables over the cell's own.
    pub fn cell_colour(&self, sheet: usize, c: CellRef, font: bool) -> Option<Rgb> {
        let d = self.decoration(sheet, c);
        if font { d.color.or(self.view(sheet, c).color) } else { d.fill.or(self.style_at(sheet, c).fill) }
    }

    fn column_test<'a>(&self, sheet: usize, f: &'a AutoFilter, col: u32, today: f64) -> Option<Test<'a>> {
        if let Some(k) = f.keep.get(&col) {
            return Some(Test::Keep(k.iter().map(String::as_str).collect()));
        }
        let numbers = || -> Vec<f64> {
            filter_rows(f)
                .filter_map(|row| match self.value(sheet, CellRef::new(row, col)) {
                    Value::Number(n) => Some(*n),
                    _ => None,
                })
                .collect()
        };
        Some(match f.criteria.get(&col)? {
            ColumnFilter::Custom { and, conditions } => Test::Custom { and: *and, conditions },
            ColumnFilter::Top10 { top, percent, value } => {
                Test::Threshold { top: *top, at: threshold(numbers(), *top, *percent, *value) }
            }
            ColumnFilter::Dynamic(d @ (Dynamic::AboveAverage | Dynamic::BelowAverage)) => {
                let nums = numbers();
                let mean = (!nums.is_empty()).then(|| nums.iter().sum::<f64>() / nums.len() as f64);
                Test::Average { above: *d == Dynamic::AboveAverage, mean }
            }
            ColumnFilter::Dynamic(Dynamic::Quarter(q)) => Test::Quarter(*q),
            ColumnFilter::Dynamic(Dynamic::Month(m)) => Test::Month(*m),
            ColumnFilter::Dynamic(d) => Test::Span(d.span(today, self.date1904)),
            ColumnFilter::Color { font, color } => Test::Color { font: *font, color: *color },
        })
    }

    fn passes(&self, sheet: usize, c: CellRef, test: &Test) -> bool {
        let v = self.value(sheet, c);
        let number = match v {
            Value::Number(n) => Some(*n),
            _ => None,
        };
        let month = || number.and_then(|n| date::ymd_from_serial(n, self.date1904)).map(|(_, m, _)| m as u8);
        match test {
            Test::Keep(k) => k.contains(self.view(sheet, c).text.as_str()),
            Test::Custom { and, conditions } => {
                let text = self.view(sheet, c).text;
                let mut results = conditions.iter().map(|cond| condition_passes(cond, v, &text));
                if *and { results.all(|r| r) } else { results.any(|r| r) }
            }
            Test::Threshold { top, at } => match (number, at) {
                (Some(n), Some(t)) => {
                    if *top { n >= *t } else { n <= *t }
                }
                _ => false,
            },
            Test::Average { above, mean } => match (number, mean) {
                (Some(n), Some(m)) => {
                    if *above { n > *m } else { n < *m }
                }
                _ => false,
            },
            Test::Span(span) => match (number, span) {
                (Some(n), Some((a, b))) => n.floor() >= *a && n.floor() < *b,
                _ => false,
            },
            Test::Quarter(q) => month().is_some_and(|m| (m - 1) / 3 + 1 == *q),
            Test::Month(want) => month() == Some(*want),
            Test::Color { font, color } => self.cell_colour(sheet, c, *font) == *color,
        }
    }

    /// Every data row of a filter and whether it is shown, with every
    /// column's filter but `except`'s applied.
    fn filter_verdicts(&self, sheet: usize, f: &AutoFilter, except: Option<u32>) -> Vec<(u32, bool)> {
        let today = self.today();
        let cols: BTreeSet<u32> = f.keep.keys().chain(f.criteria.keys()).copied().collect();
        let tests: Vec<(u32, Test)> = cols
            .into_iter()
            .filter(|&col| Some(col) != except)
            .filter_map(|col| self.column_test(sheet, f, col, today).map(|t| (col, t)))
            .collect();
        filter_rows(f)
            .map(|row| (row, tests.iter().all(|(col, t)| self.passes(sheet, CellRef::new(row, *col), t))))
            .collect()
    }

    /// Hide the filter's data rows that fail it and show the rest, and keep
    /// `f` as the sheet's filter. Not committed.
    fn exec_filter(&mut self, sheet: usize, f: AutoFilter) {
        let verdicts = self.filter_verdicts(sheet, &f, None);
        self.exec_meta(sheet, |m| {
            for (row, shown) in verdicts {
                if m.rows.is_hidden(row) == shown {
                    m.rows.set_hidden(row, row, !shown);
                }
            }
            m.filter = Some(f);
        });
    }

    /// Filter one column of the sheet's AutoFilter by a value list (`keep`:
    /// the shown texts to keep, "" for blanks) or by criteria, or, both None,
    /// clear its filter; then hide the rows that fail. One undo step.
    pub fn filter_column(&mut self, sheet: usize, col: u32, keep: Option<Vec<String>>, criteria: Option<ColumnFilter>) {
        let Some(mut f) = self.sheets[sheet].filter.clone() else { return };
        f.keep.remove(&col);
        f.criteria.remove(&col);
        if let Some(k) = keep {
            f.keep.insert(col, k);
        } else if let Some(c) = criteria {
            f.criteria.insert(col, c);
        }
        self.exec_filter(sheet, f);
        self.commit(false);
    }

    /// Data > Clear: every column's filter removed and every row shown, the
    /// drop-down buttons left in place.
    pub fn clear_filters(&mut self, sheet: usize) {
        let Some(mut f) = self.sheets[sheet].filter.clone() else { return };
        f.keep.clear();
        f.criteria.clear();
        self.exec_filter(sheet, f);
        self.commit(false);
    }

    /// Data > Reapply: run the filter again over the data as it is now.
    pub fn reapply_filter(&mut self, sheet: usize) {
        let Some(f) = self.sheets[sheet].filter.clone() else { return };
        self.exec_filter(sheet, f);
        self.commit(false);
    }

    /// The filter's shown data rows, and all of them: "N of M records found".
    pub fn filter_count(&self, sheet: usize) -> Option<(usize, usize)> {
        let f = self.sheets[sheet].filter.as_ref()?;
        let rows = &self.sheets[sheet].rows;
        Some((filter_rows(f).filter(|&r| !rows.is_hidden(r)).count(), f.range.rows().saturating_sub(1) as usize))
    }

    /// Whether any column of the sheet's filter filters anything.
    pub fn filtering(&self, sheet: usize) -> bool {
        self.sheets[sheet].filter.as_ref().is_some_and(|f| !f.keep.is_empty() || !f.criteria.is_empty())
    }

    /// Whether one column of the sheet's filter filters anything.
    pub fn column_filtered(&self, sheet: usize, col: u32) -> bool {
        self.sheets[sheet].filter.as_ref().is_some_and(|f| f.keep.contains_key(&col) || f.criteria.contains_key(&col))
    }

    /// The values a filter column's drop-down lists: the distinct shown texts
    /// in the rows the other columns' filters leave, in sort order, with ""
    /// for blanks last.
    pub fn filter_choices(&self, sheet: usize, col: u32) -> Vec<String> {
        let Some(f) = &self.sheets[sheet].filter else { return Vec::new() };
        let mut vals: Vec<(Value, String)> = self
            .filter_verdicts(sheet, f, Some(col))
            .into_iter()
            .filter(|&(_, shown)| shown)
            .map(|(row, _)| {
                let c = CellRef::new(row, col);
                (self.value(sheet, c).clone(), self.view(sheet, c).text)
            })
            .collect();
        vals.sort_by(|a, b| sort_cmp(&a.0, &b.0, true));
        let mut seen = HashSet::new();
        vals.into_iter().filter(|(_, t)| seen.insert(t.clone())).map(|(_, t)| t).collect()
    }

    /// The distinct fill (or text) colours in some rows of a column: what
    /// Sort by Color and Filter by Color offer.
    pub fn column_colours(&self, sheet: usize, col: u32, rows: std::ops::RangeInclusive<u32>, font: bool) -> Vec<Option<Rgb>> {
        let mut out = Vec::new();
        for row in rows {
            let colour = self.cell_colour(sheet, CellRef::new(row, col), font);
            if !out.contains(&colour) {
                out.push(colour);
            }
        }
        out
    }

    // -----------------------------------------------------------------------
    // Sorting

    /// Sort by several levels, Excel's way: each level by values (with an
    /// optional custom order), by cell colour or by font colour; top to
    /// bottom or left to right; with or without regard to case. Inside a
    /// filter only the rows it shows move. The sort is kept on the filter
    /// when it sorts the filter's data. One undo step.
    pub fn sort_by_keys(&mut self, sheet: usize, state: &SortState) {
        let s = &self.sheets[sheet];
        let r = state.range;
        if state.keys.is_empty() {
            return;
        }
        let in_filter = s.filter.as_ref().is_some_and(|f| !state.columns && f.range.contains_range(&r));
        let lines: Vec<u32> = if state.columns {
            (r.start.col..=r.end.col).collect()
        } else {
            (r.start.row..=r.end.row).filter(|&row| !in_filter || !s.rows.is_hidden(row)).collect()
        };
        let at = |line: u32, index: u32| if state.columns { CellRef::new(index, line) } else { CellRef::new(line, index) };
        let mut order = lines.clone();
        order.sort_by(|&a, &b| {
            for key in &state.keys {
                let (ca, cb) = (at(a, key.index), at(b, key.index));
                let o = match key.on {
                    SortOn::Values => self.sort_values(sheet, ca, cb, key, state.case_sensitive),
                    SortOn::CellColor(want) | SortOn::FontColor(want) => {
                        let font = matches!(key.on, SortOn::FontColor(_));
                        let rank = |c| self.cell_colour(sheet, c, font) != want;
                        let o = rank(ca).cmp(&rank(cb));
                        if key.descending { o.reverse() } else { o }
                    }
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
            Ordering::Equal
        });
        let across = if state.columns { r.start.row..=r.end.row } else { r.start.col..=r.end.col };
        let mut out = Vec::new();
        for (&dst, &src) in lines.iter().zip(&order) {
            for i in across.clone() {
                let mut cell = s.get(at(src, i)).cloned();
                if let Some(cl) = cell.as_mut()
                    && let Some(f) = &cl.formula
                {
                    let d = dst as i64 - src as i64;
                    cl.formula = Some(if state.columns { adjust_for_copy(f, 0, d) } else { adjust_for_copy(f, d, 0) });
                }
                out.push((at(dst, i), cell));
            }
        }
        let on_filter = s.filter.as_ref().is_some_and(|f| {
            !state.columns && f.range.start.row + 1 == r.start.row && f.range.end.row == r.end.row && f.range.contains_range(&r)
        });
        self.exec_cells(sheet, out);
        // Notes, comments and links travel with their rows (or columns).
        let moves: Vec<(u32, u32)> = lines.iter().copied().zip(order.iter().copied()).filter(|(d, s)| d != s).collect();
        if !moves.is_empty() {
            let across = if state.columns { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
            self.reorder_attached(sheet, state.columns, &moves, across);
        }
        if on_filter {
            let kept = state.clone();
            self.exec_meta(sheet, |m| {
                if let Some(f) = m.filter.as_mut() {
                    f.sort = Some(kept);
                }
            });
        }
        self.commit(false);
    }

    fn sort_values(&self, sheet: usize, a: CellRef, b: CellRef, key: &SortKey, case: bool) -> Ordering {
        let (va, vb) = (self.value(sheet, a), self.value(sheet, b));
        if let Some(list) = &key.list
            && !matches!(va, Value::Empty)
            && !matches!(vb, Value::Empty)
        {
            let place = |c: CellRef| {
                let text = self.view(sheet, c).text.to_lowercase();
                list.iter().position(|item| item.to_lowercase() == text)
            };
            let o = match (place(a), place(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => return Ordering::Less,
                (None, Some(_)) => return Ordering::Greater,
                (None, None) => Ordering::Equal,
            };
            if o != Ordering::Equal {
                return if key.descending { o.reverse() } else { o };
            }
        }
        let o = sort_cmp(va, vb, !key.descending);
        match (va, vb) {
            (Value::Text(x), Value::Text(y)) if case && o == Ordering::Equal => {
                let o = case_order(x, y);
                if key.descending { o.reverse() } else { o }
            }
            _ => o,
        }
    }

    // -----------------------------------------------------------------------
    // Remove Duplicates

    /// Remove the rows of `range` that repeat an earlier row in `cols`
    /// (compared by shown text, without regard to case, as Excel does). The
    /// rows left close up inside the range; cells outside it do not move.
    /// Returns how many rows were removed and how many remain. One undo step.
    pub fn remove_duplicates(&mut self, sheet: usize, range: Range, cols: &[u32], header: bool) -> (usize, usize) {
        let first = range.start.row + header as u32;
        if first > range.end.row || cols.is_empty() {
            return (0, range.rows().saturating_sub(header as u32) as usize);
        }
        let mut seen = HashSet::new();
        let survivors: Vec<u32> = (first..=range.end.row)
            .filter(|&row| {
                let key: Vec<String> =
                    cols.iter().map(|&c| self.view(sheet, CellRef::new(row, c)).text.to_lowercase()).collect();
                seen.insert(key)
            })
            .collect();
        let removed = (range.end.row - first + 1) as usize - survivors.len();
        if removed > 0 {
            let s = &self.sheets[sheet];
            let mut out = Vec::new();
            for (i, row) in (first..=range.end.row).enumerate() {
                for col in range.start.col..=range.end.col {
                    let cell = survivors.get(i).and_then(|&src| {
                        let mut cell = s.get(CellRef::new(src, col)).cloned()?;
                        if let Some(f) = &cell.formula {
                            cell.formula = Some(adjust_for_copy(f, row as i64 - src as i64, 0));
                        }
                        Some(cell)
                    });
                    out.push((CellRef::new(row, col), cell));
                }
            }
            self.exec_cells(sheet, out);
            self.commit(false);
        }
        (removed, survivors.len())
    }

    // -----------------------------------------------------------------------
    // Text to Columns

    /// Split the text of a one-column range into columns from `dest`, each
    /// column read as `kinds` says (General once `kinds` runs out, skipped
    /// columns taking no place). One undo step; nothing changes when an entry
    /// is refused.
    pub fn text_to_columns(
        &mut self,
        sheet: usize,
        source: Range,
        split: &Split,
        kinds: &[ColumnKind],
        dest: CellRef,
    ) -> Result<(), String> {
        if source.cols() != 1 {
            return Err("Text to Columns can convert only one column at a time.".into());
        }
        let date1904 = self.date1904;
        let mut rows = Vec::new();
        let mut text_cells = Vec::new();
        for (i, row) in (source.start.row..=source.end.row).enumerate() {
            let line = self.view(sheet, CellRef::new(row, source.start.col)).text;
            let mut out = Vec::new();
            for (k, field) in split.split(&line).into_iter().enumerate() {
                let entry = match kinds.get(k).copied().unwrap_or(ColumnKind::General) {
                    ColumnKind::Skip => continue,
                    ColumnKind::General => field,
                    ColumnKind::Text => {
                        if let Some(c) = dest.offset(i as i64, out.len() as i64) {
                            text_cells.push(Range::cell(c));
                        }
                        format!("'{field}")
                    }
                    ColumnKind::Date(order) => match order.parse(&field, date1904) {
                        Some((y, m, d)) => format!("{m}/{d}/{y}"),
                        None => field,
                    },
                };
                out.push(entry);
            }
            rows.push(out);
        }
        self.transaction(|book| {
            book.set_inputs(sheet, dest, &rows)?;
            if !text_cells.is_empty() {
                book.apply_style(sheet, &text_cells, &|s| s.num_fmt = "@".into());
            }
            Ok(())
        })
    }
}

/// Text that is equal but for case, ordered as Excel's case-sensitive sort
/// orders it: lower case first.
fn case_order(a: &str, b: &str) -> Ordering {
    for (x, y) in a.chars().zip(b.chars()) {
        if x != y {
            return match (x.is_lowercase(), y.is_lowercase()) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => x.cmp(&y),
            };
        }
    }
    a.len().cmp(&b.len())
}

// ---------------------------------------------------------------------------
// Text to Columns

/// How Text to Columns splits a line.
#[derive(Clone, Debug, PartialEq)]
pub enum Split {
    /// At any of `delimiters`; text between two `qualifier`s is kept whole.
    Delimited { delimiters: Vec<char>, consecutive_as_one: bool, qualifier: Option<char> },
    /// At these character positions.
    Fixed { breaks: Vec<usize> },
}

impl Split {
    pub fn split(&self, line: &str) -> Vec<String> {
        match self {
            Split::Fixed { breaks } => {
                let chars: Vec<char> = line.chars().collect();
                let mut cuts: Vec<usize> = breaks.iter().copied().filter(|&b| b > 0 && b < chars.len()).collect();
                cuts.sort_unstable();
                cuts.dedup();
                let mut out = Vec::new();
                let mut from = 0;
                for cut in cuts.into_iter().chain(std::iter::once(chars.len())) {
                    out.push(chars[from..cut].iter().collect::<String>().trim().to_string());
                    from = cut;
                }
                out
            }
            Split::Delimited { delimiters, consecutive_as_one, qualifier } => {
                let mut out: Vec<String> = Vec::new();
                let mut field = String::new();
                let mut quoted = false;
                let mut was_quoted = false;
                // With consecutive delimiters as one, an empty unquoted field
                // between two delimiters is dropped.
                let end_field = |field: &mut String, was_quoted: &mut bool, out: &mut Vec<String>| {
                    if !(*consecutive_as_one && field.is_empty() && !*was_quoted && !out.is_empty()) {
                        out.push(std::mem::take(field));
                    }
                    *was_quoted = false;
                };
                let mut chars = line.chars().peekable();
                while let Some(ch) = chars.next() {
                    if Some(ch) == *qualifier {
                        if quoted && chars.peek() == Some(&ch) {
                            field.push(ch);
                            chars.next();
                        } else if quoted || field.is_empty() {
                            quoted = !quoted;
                            was_quoted = true;
                        } else {
                            field.push(ch);
                        }
                    } else if !quoted && delimiters.contains(&ch) {
                        end_field(&mut field, &mut was_quoted, &mut out);
                    } else {
                        field.push(ch);
                    }
                }
                end_field(&mut field, &mut was_quoted, &mut out);
                out
            }
        }
    }
}

/// How a column of Text to Columns' result is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnKind {
    /// Numbers become numbers, dates dates, the rest text.
    General,
    Text,
    /// A date written in this order.
    Date(DateOrder),
    /// Do not import the column.
    Skip,
}

/// The order of day, month and year in a date column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateOrder {
    Mdy,
    Dmy,
    Ymd,
    Myd,
    Dym,
    Ydm,
}

impl DateOrder {
    pub const ALL: [DateOrder; 6] =
        [DateOrder::Mdy, DateOrder::Dmy, DateOrder::Ymd, DateOrder::Myd, DateOrder::Dym, DateOrder::Ydm];

    pub fn label(self) -> &'static str {
        match self {
            DateOrder::Mdy => "MDY",
            DateOrder::Dmy => "DMY",
            DateOrder::Ymd => "YMD",
            DateOrder::Myd => "MYD",
            DateOrder::Dym => "DYM",
            DateOrder::Ydm => "YDM",
        }
    }

    /// Year, month and day of a date written in this order, with any of
    /// `/`, `-`, `.` or a space between the parts. Two-digit years below 30
    /// are in this century, as Excel reads them.
    pub fn parse(self, text: &str, date1904: bool) -> Option<(i64, i64, i64)> {
        let parts: Vec<i64> = text
            .split(['/', '-', '.', ' '])
            .filter(|p| !p.is_empty())
            .map(|p| p.parse::<i64>().ok())
            .collect::<Option<_>>()?;
        let [a, b, c] = parts[..] else { return None };
        let (y, m, d) = match self {
            DateOrder::Mdy => (c, a, b),
            DateOrder::Dmy => (c, b, a),
            DateOrder::Ymd => (a, b, c),
            DateOrder::Myd => (b, a, c),
            DateOrder::Dym => (b, c, a),
            DateOrder::Ydm => (a, c, b),
        };
        let y = match y {
            0..30 => y + 2000,
            30..100 => y + 1900,
            _ => y,
        };
        let valid = (1..=12).contains(&m)
            && d >= 1
            && d <= date::days_in_month(y as i32, m as u32) as i64
            && date::serial_from_ymd(y, m, d, date1904).is_some();
        valid.then_some((y, m, d))
    }
}

// ---------------------------------------------------------------------------
// .xlsx

/// Where a worksheet part's `<autoFilter>` element is, if it has one.
fn auto_filter_span(xml: &str) -> Option<(usize, usize)> {
    let start = xml.find("<autoFilter")?;
    let open_end = start + xml[start..].find('>')?;
    if xml[..open_end].ends_with('/') {
        return Some((start, open_end + 1));
    }
    let close = "</autoFilter>";
    Some((start, open_end + xml[open_end..].find(close)? + close.len()))
}

/// The colour of a differential format: its fill, or its font's.
fn dxf_colour(dxf: &Node, font: bool) -> Option<Rgb> {
    let argb = |n: &Node| n.attr("rgb").and_then(|v| u32::from_str_radix(v, 16).ok()).map(|v| v & 0xFF_FFFF);
    if font {
        dxf.child("font")?.child("color").and_then(argb)
    } else {
        let p = dxf.child("fill")?.child("patternFill")?;
        p.child("bgColor").and_then(argb).or_else(|| p.child("fgColor").and_then(argb))
    }
}

/// Read the filter criteria and sort state from a worksheet part.
pub(crate) fn read_xlsx(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    let Some(f) = sheet.filter.as_mut() else { return Ok(()) };
    let Some((a, b)) = auto_filter_span(src.xml) else { return Ok(()) };
    let Ok(node) = tree(&src.xml[a..b]) else { return Ok(()) };
    let wants_dxfs = node.find("colorFilter").is_some()
        || node.find("sortState").is_some_and(|s| s.all("sortCondition").any(|c| c.attr("dxfId").is_some()));
    let dxfs: Vec<Node> = if wants_dxfs {
        src.part("xl/styles.xml")
            .and_then(|x| tree(&x).ok())
            .and_then(|s| s.child("dxfs").map(|d| d.all("dxf").cloned().collect()))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let colour = |id: Option<usize>, font: bool| id.and_then(|i| dxfs.get(i)).and_then(|d| dxf_colour(d, font));
    let base = f.range.start.col;
    for fc in node.all("filterColumn") {
        let Some(col) = fc.attrs.num::<u32>("colId").map(|c| base + c) else { continue };
        if let Some(list) = fc.child("filters") {
            let mut keep: Vec<String> = list.all("filter").filter_map(|v| v.attr("val").map(str::to_string)).collect();
            if list.attrs.flag("blank") == Some(true) {
                keep.push(String::new());
            }
            f.keep.insert(col, keep);
        } else if let Some(c) = fc.child("customFilters") {
            let conditions = c
                .all("customFilter")
                .map(|x| Condition::new(Op::from_xml(x.attr("operator").unwrap_or("equal")), x.attr("val").unwrap_or("")))
                .collect();
            f.criteria.insert(col, ColumnFilter::Custom { and: c.attrs.flag("and") == Some(true), conditions });
        } else if let Some(t) = fc.child("top10") {
            f.criteria.insert(col, ColumnFilter::Top10 {
                top: t.attrs.flag("top") != Some(false),
                percent: t.attrs.flag("percent") == Some(true),
                value: t.attrs.num("val").unwrap_or(10.0),
            });
        } else if let Some(d) = fc.child("dynamicFilter").and_then(|d| Dynamic::from_xml(d.attr("type")?)) {
            f.criteria.insert(col, ColumnFilter::Dynamic(d));
        } else if let Some(c) = fc.child("colorFilter") {
            let font = c.attrs.flag("cellColor") == Some(false);
            f.criteria.insert(col, ColumnFilter::Color { font, color: colour(c.attrs.num("dxfId"), font) });
        }
    }
    if let Some(ss) = node.child("sortState")
        && let Some(range) = ss.attr("ref").and_then(Range::parse)
    {
        let columns = ss.attrs.flag("columnSort") == Some(true);
        let keys = ss
            .all("sortCondition")
            .filter_map(|c| {
                let r = Range::parse(c.attr("ref")?)?;
                let id = c.attrs.num::<usize>("dxfId");
                let on = match c.attr("sortBy") {
                    Some("cellColor") => SortOn::CellColor(colour(id, false)),
                    Some("fontColor") => SortOn::FontColor(colour(id, true)),
                    _ => SortOn::Values,
                };
                Some(SortKey {
                    index: if columns { r.start.row } else { r.start.col },
                    on,
                    descending: c.attrs.flag("descending") == Some(true),
                    list: c.attr("customList").map(|l| l.split(',').map(str::to_string).collect()),
                })
            })
            .collect();
        f.sort = Some(SortState { range, columns, case_sensitive: ss.attrs.flag("caseSensitive") == Some(true), keys });
    }
    Ok(())
}

/// Nothing is written here: rust_xlsxwriter writes the filter's range, and
/// [`patch_xlsx`] writes the rest into the finished archive.
pub(crate) fn write_xlsx(_sheet: &Sheet, _ws: &mut Worksheet) -> Result<(), XlsxError> {
    Ok(())
}

/// Whether any sheet's filter has more than its range to write.
pub fn wants_patch(book: &Book) -> bool {
    book.sheets().iter().any(|s| s.filter.as_ref().is_some_and(has_more_than_range))
}

fn has_more_than_range(f: &AutoFilter) -> bool {
    !f.keep.is_empty() || !f.criteria.is_empty() || f.sort.is_some()
}

/// A number as an attribute value, without a needless ".0".
fn num_attr(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 { format!("{}", n as i64) } else { format!("{n}") }
}

/// The `<dxf>` for a colour, as a fill or as the font's.
fn dxf_xml(font: bool, colour: Option<Rgb>) -> String {
    match (font, colour) {
        (true, Some(c)) => format!("<dxf><font><color rgb=\"FF{c:06X}\"/></font></dxf>"),
        (true, None) => "<dxf><font><color auto=\"1\"/></font></dxf>".into(),
        (false, Some(c)) => format!(
            "<dxf><fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{c:06X}\"/><bgColor rgb=\"FF{c:06X}\"/></patternFill></fill></dxf>"
        ),
        (false, None) => "<dxf><fill><patternFill patternType=\"none\"/></fill></dxf>".into(),
    }
}

/// A sheet's whole `<autoFilter>` element. The colours it needs are added to
/// `dxfs`, which the styles part numbers from `base`.
fn auto_filter_xml(book: &Book, sheet: usize, f: &AutoFilter, base: usize, dxfs: &mut Vec<String>) -> String {
    let mut dxf = |font: bool, colour: Option<Rgb>| {
        dxfs.push(dxf_xml(font, colour));
        base + dxfs.len() - 1
    };
    let today = book.today();
    let mut x = format!("<autoFilter ref=\"{}\">", f.range.a1());
    let cols: BTreeSet<u32> = f.keep.keys().chain(f.criteria.keys()).copied().collect();
    for col in cols.into_iter().filter(|c| (f.range.start.col..=f.range.end.col).contains(c)) {
        x.push_str(&format!("<filterColumn colId=\"{}\">", col - f.range.start.col));
        if let Some(keep) = f.keep.get(&col) {
            x.push_str(if keep.iter().any(String::is_empty) { "<filters blank=\"1\">" } else { "<filters>" });
            for v in keep.iter().filter(|v| !v.is_empty()) {
                x.push_str(&format!("<filter val=\"{}\"/>", esc(v)));
            }
            x.push_str("</filters>");
        } else if let Some(c) = f.criteria.get(&col) {
            match c {
                ColumnFilter::Custom { and, conditions } => {
                    x.push_str(if *and { "<customFilters and=\"1\">" } else { "<customFilters>" });
                    for cond in conditions.iter().take(2) {
                        // A date or a number is kept as the number Excel
                        // compares, not as it was typed.
                        let val = crate::input::text_to_number(&cond.value)
                            .filter(|_| !cond.value.contains(['*', '?']))
                            .map(num_attr)
                            .unwrap_or_else(|| cond.value.clone());
                        let op = if cond.op == Op::Equal { String::new() } else { format!(" operator=\"{}\"", cond.op.xml()) };
                        x.push_str(&format!("<customFilter{op} val=\"{}\"/>", esc(&val)));
                    }
                    x.push_str("</customFilters>");
                }
                ColumnFilter::Top10 { top, percent, value } => {
                    let at = match book.column_test(sheet, f, col, today) {
                        Some(Test::Threshold { at: Some(t), .. }) => format!(" filterVal=\"{}\"", num_attr(t)),
                        _ => String::new(),
                    };
                    x.push_str(&format!(
                        "<top10{}{} val=\"{}\"{at}/>",
                        if *top { "" } else { " top=\"0\"" },
                        if *percent { " percent=\"1\"" } else { "" },
                        num_attr(*value)
                    ));
                }
                ColumnFilter::Dynamic(d) => {
                    let vals = match (d.span(today, book.date1904), book.column_test(sheet, f, col, today)) {
                        (Some((a, b)), _) => format!(" val=\"{}\" maxVal=\"{}\"", num_attr(a), num_attr(b)),
                        (None, Some(Test::Average { mean: Some(m), .. })) => format!(" val=\"{}\"", num_attr(m)),
                        _ => String::new(),
                    };
                    x.push_str(&format!("<dynamicFilter type=\"{}\"{vals}/>", d.xml()));
                }
                ColumnFilter::Color { font, color } => {
                    let id = dxf(*font, *color);
                    x.push_str(&format!("<colorFilter dxfId=\"{id}\"{}/>", if *font { " cellColor=\"0\"" } else { "" }));
                }
            }
        }
        x.push_str("</filterColumn>");
    }
    if let Some(s) = &f.sort {
        x.push_str(&format!(
            "<sortState ref=\"{}\"{}{}>",
            s.range.a1(),
            if s.columns { " columnSort=\"1\"" } else { "" },
            if s.case_sensitive { " caseSensitive=\"1\"" } else { "" }
        ));
        for k in &s.keys {
            let line = if s.columns {
                Range::new(CellRef::new(k.index, s.range.start.col), CellRef::new(k.index, s.range.end.col))
            } else {
                Range::new(CellRef::new(s.range.start.row, k.index), CellRef::new(s.range.end.row, k.index))
            };
            let by = match k.on {
                SortOn::Values => String::new(),
                SortOn::CellColor(c) => format!(" sortBy=\"cellColor\" dxfId=\"{}\"", dxf(false, c)),
                SortOn::FontColor(c) => format!(" sortBy=\"fontColor\" dxfId=\"{}\"", dxf(true, c)),
            };
            let list = k.list.as_ref().map(|l| format!(" customList=\"{}\"", esc(&l.join(",")))).unwrap_or_default();
            x.push_str(&format!(
                "<sortCondition{}{by} ref=\"{}\"{list}/>",
                if k.descending { " descending=\"1\"" } else { "" },
                line.a1()
            ));
        }
        x.push_str("</sortState>");
    }
    x.push_str("</autoFilter>");
    x
}

/// How many `<dxf>` a styles part has.
fn dxf_count(styles: &str) -> usize {
    tree(styles).ok().and_then(|s| s.child("dxfs").map(|d| d.all("dxf").count())).unwrap_or(0)
}

/// A styles part with `more` differential formats after its own.
fn add_dxfs(styles: &str, more: &[String]) -> String {
    let count = dxf_count(styles) + more.len();
    let body = more.concat();
    if let Some(start) = styles.find("<dxfs")
        && let Some(len) = styles[start..].find('>')
    {
        let open_end = start + len;
        let (head, tail) = (&styles[..start], &styles[open_end + 1..]);
        if styles[..open_end].ends_with('/') {
            return format!("{head}<dxfs count=\"{count}\">{body}</dxfs>{tail}");
        }
        let inner = tail.find("</dxfs>").unwrap_or(0);
        return format!("{head}<dxfs count=\"{count}\">{}{body}{}", &tail[..inner], &tail[inner..]);
    }
    let at = ["<tableStyles", "<colors", "<extLst", "</styleSheet>"]
        .iter()
        .find_map(|t| styles.find(t))
        .unwrap_or(styles.len());
    format!("{}<dxfs count=\"{count}\">{body}</dxfs>{}", &styles[..at], &styles[at..])
}

/// Write every filtered sheet's `<autoFilter>` (filter columns and sort
/// state) into the finished archive, over the bare one rust_xlsxwriter wrote.
pub fn patch_xlsx(book: &Book, files: &mut [(String, Vec<u8>)]) -> Result<(), String> {
    let styles_at = files.iter().position(|(n, _)| n == "xl/styles.xml");
    let mut base = styles_at.map(|i| dxf_count(&String::from_utf8_lossy(&files[i].1))).unwrap_or(0);
    let mut dxfs = Vec::new();
    for (i, sheet) in book.sheets().iter().enumerate() {
        let Some(f) = sheet.filter.as_ref().filter(|f| has_more_than_range(f)) else { continue };
        let name = format!("xl/worksheets/sheet{}.xml", i + 1);
        let Some(part) = files.iter_mut().find(|(n, _)| *n == name) else { continue };
        let xml = String::from_utf8_lossy(&part.1).into_owned();
        let Some((a, b)) = auto_filter_span(&xml) else { continue };
        let mut added = Vec::new();
        let element = auto_filter_xml(book, i, f, base, &mut added);
        base += added.len();
        dxfs.extend(added);
        part.1 = format!("{}{element}{}", &xml[..a], &xml[b..]).into_bytes();
    }
    if !dxfs.is_empty() {
        let i = styles_at.ok_or("The workbook has no styles part.")?;
        let styles = String::from_utf8_lossy(&files[i].1).into_owned();
        files[i].1 = add_dxfs(&styles, &dxfs).into_bytes();
    }
    Ok(())
}
