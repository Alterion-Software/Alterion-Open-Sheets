//! Conditional formatting and data validation.
//!
//! A sheet keeps its conditional formats in priority order (the first is
//! Excel's priority 1) and its validation rules in file order. Every rule
//! applies to a list of ranges, and the formulas in a rule are written as
//! Excel writes them: relative to the top-left cell of the rule's first
//! range, so `A1>5` on `A2:A9` asks about `A3` when it is drawing `A4`.
//!
//! `decorate` is what the grid draws over a cell; `validate` refuses typed
//! entries a Stop alert forbids; [`entry_alert`] tells the interface what to
//! ask about before it writes an entry. `io/xlsx_rules.rs` reads and writes
//! both kinds of rule.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use chrono::{Datelike, Local, Timelike};
use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, BookResolver};
use crate::date;
use crate::decor::{DataBar, Decoration};
use crate::formula::eval::{Ctx, V, compare, number_text};
use crate::formula::parser;
use crate::formula::rewrite::{Edit, adjust_for_copy, rewrite};
use crate::input::{self, Entry};
use crate::sheet::{Cell, Sheet, SheetPart};
use crate::style::Rgb;
use crate::value::{CellError, Value};

/// Everything WP1 keeps on one sheet. Changed through `Book::edit_meta`
/// (`m.rules`), which makes it one undo step.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SheetRules {
    /// In priority order: the first wins where two set the same property,
    /// and a rule with `stop_if_true` that holds ends the list for that cell.
    pub conditional: Vec<ConditionalFormat>,
    pub validations: Vec<Validation>,
    /// Circle Invalid Data. Neither saved nor an edit.
    #[serde(skip)]
    pub circles: Circles,
}

/// Whether Circle Invalid Data is on for a sheet. Excel neither saves it nor
/// undoes it, so it compares equal to every other value: turning it on
/// records no undo step and never makes a sheet look changed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Circles(pub bool);

impl PartialEq for Circles {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

// ------------------------------------------------------------------ model

/// One conditional formatting rule and the ranges it applies to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConditionalFormat {
    pub ranges: Vec<Range>,
    pub rule: CfRule,
    /// What a rule that holds does to the cell (not used by colour scales,
    /// data bars and icon sets).
    pub format: CfFormat,
    pub stop_if_true: bool,
}

impl ConditionalFormat {
    pub fn new(ranges: Vec<Range>, rule: CfRule, format: CfFormat) -> Self {
        ConditionalFormat { ranges, rule, format, stop_if_true: false }
    }

    /// The cell the rule's relative references are measured from.
    pub fn anchor(&self) -> CellRef {
        self.ranges.first().map(|r| r.start).unwrap_or_default()
    }

    /// The ranges as the Applies To box shows them: `=$A$1:$B$4,$D$2`.
    pub fn applies_to(&self) -> String {
        ranges_text(&self.ranges)
    }

    /// Every formula the rule keeps, for rewriting.
    fn formulas_mut(&mut self) -> Vec<&mut String> {
        fn points(p: &mut Cfvo) -> Option<&mut String> {
            p.kind.takes_value().then_some(&mut p.value)
        }
        match &mut self.rule {
            CfRule::CellIs { a, b, .. } => vec![a, b],
            CfRule::Formula(f) => vec![f],
            CfRule::Scale(s) => {
                let mut out: Vec<&mut String> = Vec::new();
                out.extend(points(&mut s.min.0));
                if let Some((p, _)) = &mut s.mid {
                    out.extend(points(p));
                }
                out.extend(points(&mut s.max.0));
                out
            }
            CfRule::Bar(b) => {
                let BarRule { min, max, .. } = b.as_mut();
                points(min).into_iter().chain(points(max)).collect()
            }
            CfRule::Icons(i) => i.thresholds.iter_mut().filter_map(|t| points(&mut t.point)).collect(),
            _ => Vec::new(),
        }
    }
}

/// Excel's rule types, one variant per kind of `<cfRule>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CfRule {
    /// Cell Value compared with one or two formulas (`5`, `"text"`, `$B$1`).
    CellIs { op: Operator, a: String, b: String },
    Text { op: TextOp, text: String },
    Dates(DatePeriod),
    /// Blanks (true) or No Blanks (false).
    Blanks(bool),
    /// Errors (true) or No Errors (false).
    Errors(bool),
    /// Duplicate values, or unique ones.
    Duplicates { unique: bool },
    /// Top or bottom `rank` items, or `rank` percent.
    Top { bottom: bool, percent: bool, rank: u32 },
    /// Above or below the average, or `std_dev` standard deviations away.
    Average { below: bool, equal: bool, std_dev: u32 },
    /// A formula that is TRUE for the cells to format.
    Formula(String),
    Scale(ColorScale),
    Bar(Box<BarRule>),
    Icons(IconRule),
}

impl CfRule {
    /// Whether the rule paints with its own colours rather than a format.
    pub fn is_graphic(&self) -> bool {
        matches!(self, CfRule::Scale(_) | CfRule::Bar(_) | CfRule::Icons(_))
    }

    /// How the Rules Manager describes the rule.
    pub fn describe(&self) -> String {
        match self {
            CfRule::CellIs { op, a, b } => {
                if op.two() {
                    format!("Cell Value {} {} and {}", op.label(), shown_operand(a), shown_operand(b))
                } else {
                    format!("Cell Value {} {}", op.label(), shown_operand(a))
                }
            }
            CfRule::Text { op, text } => format!("Cell Value {} \"{text}\"", op.label()),
            CfRule::Dates(p) => format!("Date Occurring: {}", p.label()),
            CfRule::Blanks(true) => "Blanks".into(),
            CfRule::Blanks(false) => "No Blanks".into(),
            CfRule::Errors(true) => "Errors".into(),
            CfRule::Errors(false) => "No Errors".into(),
            CfRule::Duplicates { unique: false } => "Duplicate Values".into(),
            CfRule::Duplicates { unique: true } => "Unique Values".into(),
            CfRule::Top { bottom, percent, rank } => {
                format!("{} {rank}{}", if *bottom { "Bottom" } else { "Top" }, if *percent { "%" } else { "" })
            }
            CfRule::Average { below, equal, std_dev } => {
                let side = if *below { "Below" } else { "Above" };
                match (*std_dev, *equal) {
                    (0, false) => format!("{side} Average"),
                    (0, true) => format!("Equal to or {} Average", side.to_lowercase()),
                    (n, _) => format!("{n} std dev {} Average", side.to_lowercase()),
                }
            }
            CfRule::Formula(f) => format!("Formula: ={f}"),
            CfRule::Scale(s) => {
                if s.mid.is_some() { "Graded Color Scale (3 colors)" } else { "Graded Color Scale (2 colors)" }.into()
            }
            CfRule::Bar(_) => "Data Bar".into(),
            CfRule::Icons(i) => format!("Icon Set: {}", i.style.label()),
        }
    }
}

/// What a rule that holds does to its cell. `None` leaves the cell's own.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct CfFormat {
    pub fill: Option<Rgb>,
    pub color: Option<Rgb>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    /// A number format and a border colour, kept from a file and written
    /// back; the grid does not draw them.
    pub num_fmt: Option<String>,
    pub border: Option<Rgb>,
}

/// The formats Excel's quick rules offer, as (name, format).
pub fn presets() -> Vec<(&'static str, CfFormat)> {
    let f = |fill: Option<Rgb>, color: Option<Rgb>| CfFormat { fill, color, ..CfFormat::default() };
    vec![
        ("Light Red Fill with Dark Red Text", f(Some(0xFFC7CE), Some(0x9C0006))),
        ("Yellow Fill with Dark Yellow Text", f(Some(0xFFEB9C), Some(0x9C5700))),
        ("Green Fill with Dark Green Text", f(Some(0xC6EFCE), Some(0x006100))),
        ("Light Red Fill", f(Some(0xFFC7CE), None)),
        ("Red Text", f(None, Some(0x9C0006))),
    ]
}

/// A comparison, shared by Cell Value rules and validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Operator {
    #[default]
    Between,
    NotBetween,
    Equal,
    NotEqual,
    Greater,
    Less,
    GreaterOrEqual,
    LessOrEqual,
}

impl Operator {
    pub const ALL: [Operator; 8] = [
        Operator::Between,
        Operator::NotBetween,
        Operator::Equal,
        Operator::NotEqual,
        Operator::Greater,
        Operator::Less,
        Operator::GreaterOrEqual,
        Operator::LessOrEqual,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Operator::Between => "between",
            Operator::NotBetween => "not between",
            Operator::Equal => "equal to",
            Operator::NotEqual => "not equal to",
            Operator::Greater => "greater than",
            Operator::Less => "less than",
            Operator::GreaterOrEqual => "greater than or equal to",
            Operator::LessOrEqual => "less than or equal to",
        }
    }

    /// The `operator` attribute in the file.
    pub fn ooxml(self) -> &'static str {
        match self {
            Operator::Between => "between",
            Operator::NotBetween => "notBetween",
            Operator::Equal => "equal",
            Operator::NotEqual => "notEqual",
            Operator::Greater => "greaterThan",
            Operator::Less => "lessThan",
            Operator::GreaterOrEqual => "greaterThanOrEqual",
            Operator::LessOrEqual => "lessThanOrEqual",
        }
    }

    pub fn from_ooxml(s: &str) -> Option<Operator> {
        Operator::ALL.into_iter().find(|o| o.ooxml() == s)
    }

    /// Whether the comparison takes two values.
    pub fn two(self) -> bool {
        matches!(self, Operator::Between | Operator::NotBetween)
    }

    /// `v` against `a` (and `b`), the way Excel compares: between is
    /// inclusive and takes its bounds in either order.
    pub fn test(self, v: &Value, a: &Value, b: &Value) -> bool {
        use std::cmp::Ordering::*;
        let ca = compare(v, a);
        match self {
            Operator::Between | Operator::NotBetween => {
                let (lo, hi) = if compare(a, b) == Greater { (b, a) } else { (a, b) };
                let inside = compare(v, lo) != Less && compare(v, hi) != Greater;
                inside == (self == Operator::Between)
            }
            Operator::Equal => ca == Equal,
            Operator::NotEqual => ca != Equal,
            Operator::Greater => ca == Greater,
            Operator::Less => ca == Less,
            Operator::GreaterOrEqual => ca != Less,
            Operator::LessOrEqual => ca != Greater,
        }
    }
}

/// The Specific Text comparisons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOp {
    Contains,
    NotContains,
    BeginsWith,
    EndsWith,
}

impl TextOp {
    pub const ALL: [TextOp; 4] = [TextOp::Contains, TextOp::NotContains, TextOp::BeginsWith, TextOp::EndsWith];

    pub fn label(self) -> &'static str {
        match self {
            TextOp::Contains => "containing",
            TextOp::NotContains => "not containing",
            TextOp::BeginsWith => "beginning with",
            TextOp::EndsWith => "ending with",
        }
    }

    /// The `type` attribute of the rule.
    pub fn ooxml(self) -> &'static str {
        match self {
            TextOp::Contains => "containsText",
            TextOp::NotContains => "notContainsText",
            TextOp::BeginsWith => "beginsWith",
            TextOp::EndsWith => "endsWith",
        }
    }

    pub fn from_ooxml(s: &str) -> Option<TextOp> {
        TextOp::ALL.into_iter().find(|o| o.ooxml() == s)
    }

    fn test(self, value: &str, text: &str) -> bool {
        let (v, t) = (value.to_lowercase(), text.to_lowercase());
        match self {
            TextOp::Contains => v.contains(&t),
            TextOp::NotContains => !v.contains(&t),
            TextOp::BeginsWith => v.starts_with(&t),
            TextOp::EndsWith => v.ends_with(&t),
        }
    }
}

/// A Date Occurring period.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DatePeriod {
    Yesterday,
    Today,
    Tomorrow,
    Last7Days,
    LastWeek,
    ThisWeek,
    NextWeek,
    LastMonth,
    ThisMonth,
    NextMonth,
}

impl DatePeriod {
    pub const ALL: [DatePeriod; 10] = [
        DatePeriod::Yesterday,
        DatePeriod::Today,
        DatePeriod::Tomorrow,
        DatePeriod::Last7Days,
        DatePeriod::LastWeek,
        DatePeriod::ThisWeek,
        DatePeriod::NextWeek,
        DatePeriod::LastMonth,
        DatePeriod::ThisMonth,
        DatePeriod::NextMonth,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DatePeriod::Yesterday => "Yesterday",
            DatePeriod::Today => "Today",
            DatePeriod::Tomorrow => "Tomorrow",
            DatePeriod::Last7Days => "In the last 7 days",
            DatePeriod::LastWeek => "Last week",
            DatePeriod::ThisWeek => "This week",
            DatePeriod::NextWeek => "Next week",
            DatePeriod::LastMonth => "Last month",
            DatePeriod::ThisMonth => "This month",
            DatePeriod::NextMonth => "Next month",
        }
    }

    pub fn ooxml(self) -> &'static str {
        match self {
            DatePeriod::Yesterday => "yesterday",
            DatePeriod::Today => "today",
            DatePeriod::Tomorrow => "tomorrow",
            DatePeriod::Last7Days => "last7Days",
            DatePeriod::LastWeek => "lastWeek",
            DatePeriod::ThisWeek => "thisWeek",
            DatePeriod::NextWeek => "nextWeek",
            DatePeriod::LastMonth => "lastMonth",
            DatePeriod::ThisMonth => "thisMonth",
            DatePeriod::NextMonth => "nextMonth",
        }
    }

    pub fn from_ooxml(s: &str) -> Option<DatePeriod> {
        DatePeriod::ALL.into_iter().find(|p| p.ooxml() == s)
    }

    /// Whether the day `serial` falls in the period, seen from `today`.
    fn test(self, serial: f64, today: f64, date1904: bool) -> bool {
        let day = serial.floor();
        let week = today - date::weekday_sun0(today, date1904) as f64;
        let month = |d: f64| date::ymd_from_serial(d, date1904).map(|(y, m, _)| y as i64 * 12 + m as i64 - 1);
        let in_month = |shift: i64| matches!((month(day), month(today)), (Some(a), Some(b)) if a == b + shift);
        match self {
            DatePeriod::Yesterday => day == today - 1.0,
            DatePeriod::Today => day == today,
            DatePeriod::Tomorrow => day == today + 1.0,
            DatePeriod::Last7Days => day >= today - 6.0 && day <= today,
            DatePeriod::LastWeek => day >= week - 7.0 && day < week,
            DatePeriod::ThisWeek => day >= week && day < week + 7.0,
            DatePeriod::NextWeek => day >= week + 7.0 && day < week + 14.0,
            DatePeriod::LastMonth => in_month(-1),
            DatePeriod::ThisMonth => in_month(0),
            DatePeriod::NextMonth => in_month(1),
        }
    }
}

/// How a colour scale, data bar or icon set finds one of its points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CfvoKind {
    /// Lowest Value.
    Min,
    /// Highest Value.
    Max,
    Number,
    Percent,
    Percentile,
    Formula,
    /// A data bar's Automatic minimum: the lowest value, or 0 if that is
    /// higher.
    AutoMin,
    /// A data bar's Automatic maximum.
    AutoMax,
}

impl CfvoKind {
    pub const ALL: [CfvoKind; 8] = [
        CfvoKind::Min,
        CfvoKind::Max,
        CfvoKind::Number,
        CfvoKind::Percent,
        CfvoKind::Percentile,
        CfvoKind::Formula,
        CfvoKind::AutoMin,
        CfvoKind::AutoMax,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CfvoKind::Min => "Lowest Value",
            CfvoKind::Max => "Highest Value",
            CfvoKind::Number => "Number",
            CfvoKind::Percent => "Percent",
            CfvoKind::Percentile => "Percentile",
            CfvoKind::Formula => "Formula",
            CfvoKind::AutoMin | CfvoKind::AutoMax => "Automatic",
        }
    }

    pub fn ooxml(self) -> &'static str {
        match self {
            CfvoKind::Min => "min",
            CfvoKind::Max => "max",
            CfvoKind::Number => "num",
            CfvoKind::Percent => "percent",
            CfvoKind::Percentile => "percentile",
            CfvoKind::Formula => "formula",
            CfvoKind::AutoMin => "autoMin",
            CfvoKind::AutoMax => "autoMax",
        }
    }

    pub fn from_ooxml(s: &str) -> Option<CfvoKind> {
        CfvoKind::ALL.into_iter().find(|k| k.ooxml() == s)
    }

    /// Whether the kind takes a value from the user.
    pub fn takes_value(self) -> bool {
        matches!(self, CfvoKind::Number | CfvoKind::Percent | CfvoKind::Percentile | CfvoKind::Formula)
    }
}

/// One point of a scale, bar or icon set: a kind, and its number or formula.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cfvo {
    pub kind: CfvoKind,
    pub value: String,
}

impl Cfvo {
    pub fn new(kind: CfvoKind, value: impl Into<String>) -> Self {
        Cfvo { kind, value: value.into() }
    }
}

/// A two- or three-colour scale.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorScale {
    pub min: (Cfvo, Rgb),
    pub mid: Option<(Cfvo, Rgb)>,
    pub max: (Cfvo, Rgb),
}

/// Excel's twelve colour scales: (name, low colour, middle, high colour).
pub const SCALE_PRESETS: [(&str, Rgb, Option<Rgb>, Rgb); 12] = [
    ("Green - Yellow - Red", 0xF8696B, Some(0xFFEB84), 0x63BE7B),
    ("Red - Yellow - Green", 0x63BE7B, Some(0xFFEB84), 0xF8696B),
    ("Green - White - Red", 0xF8696B, Some(0xFCFCFF), 0x63BE7B),
    ("Red - White - Green", 0x63BE7B, Some(0xFCFCFF), 0xF8696B),
    ("Blue - White - Red", 0xF8696B, Some(0xFCFCFF), 0x5A8AC6),
    ("Red - White - Blue", 0x5A8AC6, Some(0xFCFCFF), 0xF8696B),
    ("White - Red", 0xF8696B, None, 0xFCFCFF),
    ("Red - White", 0xFCFCFF, None, 0xF8696B),
    ("Green - White", 0xFCFCFF, None, 0x63BE7B),
    ("White - Green", 0x63BE7B, None, 0xFCFCFF),
    ("Green - Yellow", 0xFFEF9C, None, 0x63BE7B),
    ("Yellow - Green", 0x63BE7B, None, 0xFFEF9C),
];

impl ColorScale {
    /// One of Excel's gallery scales with its default points: lowest,
    /// the 50th percentile, highest.
    pub fn preset(i: usize) -> ColorScale {
        let (_, lo, mid, hi) = SCALE_PRESETS[i.min(SCALE_PRESETS.len() - 1)];
        ColorScale {
            min: (Cfvo::new(CfvoKind::Min, ""), lo),
            mid: mid.map(|m| (Cfvo::new(CfvoKind::Percentile, "50"), m)),
            max: (Cfvo::new(CfvoKind::Max, ""), hi),
        }
    }
}

/// Where a data bar's axis goes when there are negative values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BarAxis {
    #[default]
    Automatic,
    Middle,
    None,
}

/// Which way a data bar grows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BarDirection {
    #[default]
    Context,
    LeftToRight,
    RightToLeft,
}

/// A data bar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BarRule {
    pub min: Cfvo,
    pub max: Cfvo,
    pub color: Rgb,
    pub gradient: bool,
    pub border: Option<Rgb>,
    pub negative: Rgb,
    pub negative_border: Option<Rgb>,
    pub axis: BarAxis,
    pub axis_color: Rgb,
    pub direction: BarDirection,
    pub bar_only: bool,
}

/// Excel's six data bar colours.
pub const BAR_PRESETS: [(&str, Rgb); 6] = [
    ("Blue", 0x638EC6),
    ("Green", 0x63C384),
    ("Red", 0xFF555A),
    ("Orange", 0xFFB628),
    ("Light Blue", 0x008AEF),
    ("Purple", 0xD6007B),
];

impl BarRule {
    /// A gallery data bar: automatic minimum and maximum, a border in the
    /// bar's colour for gradient bars, red for negatives.
    pub fn new(color: Rgb, gradient: bool) -> BarRule {
        BarRule {
            min: Cfvo::new(CfvoKind::AutoMin, ""),
            max: Cfvo::new(CfvoKind::AutoMax, ""),
            color,
            gradient,
            border: gradient.then_some(color),
            negative: 0xFF0000,
            negative_border: gradient.then_some(0xFF0000),
            axis: BarAxis::Automatic,
            axis_color: 0x000000,
            direction: BarDirection::Context,
            bar_only: false,
        }
    }
}

/// Excel's icon sets, in the order its gallery lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconStyle {
    Arrows3,
    ArrowsGray3,
    Triangles3,
    Arrows4,
    ArrowsGray4,
    Arrows5,
    ArrowsGray5,
    TrafficLights3,
    TrafficLightsRimmed3,
    Signs3,
    TrafficLights4,
    RedToBlack4,
    SymbolsCircled3,
    Symbols3,
    Flags3,
    Stars3,
    Rating4,
    Quarters5,
    Rating5,
    Boxes5,
}

impl IconStyle {
    pub const ALL: [IconStyle; 20] = [
        IconStyle::Arrows3,
        IconStyle::ArrowsGray3,
        IconStyle::Triangles3,
        IconStyle::Arrows4,
        IconStyle::ArrowsGray4,
        IconStyle::Arrows5,
        IconStyle::ArrowsGray5,
        IconStyle::TrafficLights3,
        IconStyle::TrafficLightsRimmed3,
        IconStyle::Signs3,
        IconStyle::TrafficLights4,
        IconStyle::RedToBlack4,
        IconStyle::SymbolsCircled3,
        IconStyle::Symbols3,
        IconStyle::Flags3,
        IconStyle::Stars3,
        IconStyle::Rating4,
        IconStyle::Quarters5,
        IconStyle::Rating5,
        IconStyle::Boxes5,
    ];

    pub fn label(self) -> &'static str {
        match self {
            IconStyle::Arrows3 => "3 Arrows (Colored)",
            IconStyle::ArrowsGray3 => "3 Arrows (Gray)",
            IconStyle::Triangles3 => "3 Triangles",
            IconStyle::Arrows4 => "4 Arrows (Colored)",
            IconStyle::ArrowsGray4 => "4 Arrows (Gray)",
            IconStyle::Arrows5 => "5 Arrows (Colored)",
            IconStyle::ArrowsGray5 => "5 Arrows (Gray)",
            IconStyle::TrafficLights3 => "3 Traffic Lights (Unrimmed)",
            IconStyle::TrafficLightsRimmed3 => "3 Traffic Lights (Rimmed)",
            IconStyle::Signs3 => "3 Signs",
            IconStyle::TrafficLights4 => "4 Traffic Lights",
            IconStyle::RedToBlack4 => "Red To Black",
            IconStyle::SymbolsCircled3 => "3 Symbols (Circled)",
            IconStyle::Symbols3 => "3 Symbols (Uncircled)",
            IconStyle::Flags3 => "3 Flags",
            IconStyle::Stars3 => "3 Stars",
            IconStyle::Rating4 => "4 Ratings",
            IconStyle::Quarters5 => "5 Quarters",
            IconStyle::Rating5 => "5 Ratings",
            IconStyle::Boxes5 => "5 Boxes",
        }
    }

    /// The `iconSet` attribute.
    pub fn ooxml(self) -> &'static str {
        match self {
            IconStyle::Arrows3 => "3Arrows",
            IconStyle::ArrowsGray3 => "3ArrowsGray",
            IconStyle::Triangles3 => "3Triangles",
            IconStyle::Arrows4 => "4Arrows",
            IconStyle::ArrowsGray4 => "4ArrowsGray",
            IconStyle::Arrows5 => "5Arrows",
            IconStyle::ArrowsGray5 => "5ArrowsGray",
            IconStyle::TrafficLights3 => "3TrafficLights1",
            IconStyle::TrafficLightsRimmed3 => "3TrafficLights2",
            IconStyle::Signs3 => "3Signs",
            IconStyle::TrafficLights4 => "4TrafficLights",
            IconStyle::RedToBlack4 => "4RedToBlack",
            IconStyle::SymbolsCircled3 => "3Symbols",
            IconStyle::Symbols3 => "3Symbols2",
            IconStyle::Flags3 => "3Flags",
            IconStyle::Stars3 => "3Stars",
            IconStyle::Rating4 => "4Rating",
            IconStyle::Quarters5 => "5Quarters",
            IconStyle::Rating5 => "5Rating",
            IconStyle::Boxes5 => "5Boxes",
        }
    }

    pub fn from_ooxml(s: &str) -> Option<IconStyle> {
        IconStyle::ALL.into_iter().find(|i| i.ooxml() == s)
    }

    /// How many icons the set has.
    pub fn count(self) -> usize {
        match self.ooxml().as_bytes()[0] {
            b'4' => 4,
            b'5' => 5,
            _ => 3,
        }
    }

    /// The colour of icon `i`, 0 being the one for the lowest values.
    pub fn colour(self, i: usize) -> Rgb {
        const RED: Rgb = 0xE0413C;
        const AMBER: Rgb = 0xF2B400;
        const GREEN: Rgb = 0x3D9A47;
        const BLACK: Rgb = 0x404040;
        let n = self.count();
        let i = i.min(n - 1);
        let grey = [0x9A9A9A, 0x7F7F7F, 0x6A6A6A, 0x555555, 0x404040];
        let blue = [0xC9D9EE, 0x9DBBE0, 0x6F9BD1, 0x4477BB, 0x1F4E8C];
        match self {
            IconStyle::ArrowsGray3 | IconStyle::ArrowsGray4 | IconStyle::ArrowsGray5 => grey[i + 5 - n],
            IconStyle::Rating4 | IconStyle::Rating5 | IconStyle::Boxes5 => blue[i + 5 - n],
            IconStyle::Quarters5 => [0xD9D9D9, 0xA6A6A6, 0x7F7F7F, 0x595959, 0x262626][i],
            IconStyle::Stars3 => [0xD9D9D9, 0xF5CF6B, 0xF2B400][i],
            IconStyle::RedToBlack4 => [BLACK, 0x808080, 0xF4A6A6, RED][i],
            IconStyle::TrafficLights4 => [BLACK, RED, AMBER, GREEN][i],
            _ if n == 3 => [RED, AMBER, GREEN][i],
            _ if n == 4 => [RED, AMBER, 0xB5C900, GREEN][i],
            _ => [RED, 0xF08A24, AMBER, 0xB5C900, GREEN][i],
        }
    }
}

/// One threshold of an icon set: the icon shows when the value is at
/// least (`gte`) or above the point.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Threshold {
    pub point: Cfvo,
    pub gte: bool,
}

/// An icon set: the thresholds from the second icon up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IconRule {
    pub style: IconStyle,
    /// `style.count() - 1` thresholds, lowest first: icon `i + 1` shows from
    /// threshold `i` on.
    pub thresholds: Vec<Threshold>,
    pub reverse: bool,
    pub icon_only: bool,
}

impl IconRule {
    /// An icon set with Excel's default thresholds: equal percent steps.
    pub fn new(style: IconStyle) -> IconRule {
        let n = style.count();
        let thresholds = (1..n)
            .map(|i| Threshold { point: Cfvo::new(CfvoKind::Percent, format!("{}", (i * 100) / n)), gte: true })
            .collect();
        IconRule { style, thresholds, reverse: false, icon_only: false }
    }
}

/// What a validation rule allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ValidationKind {
    #[default]
    Any,
    Whole,
    Decimal,
    List,
    Date,
    Time,
    TextLength,
    Custom,
}

impl ValidationKind {
    pub const ALL: [ValidationKind; 8] = [
        ValidationKind::Any,
        ValidationKind::Whole,
        ValidationKind::Decimal,
        ValidationKind::List,
        ValidationKind::Date,
        ValidationKind::Time,
        ValidationKind::TextLength,
        ValidationKind::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ValidationKind::Any => "Any value",
            ValidationKind::Whole => "Whole number",
            ValidationKind::Decimal => "Decimal",
            ValidationKind::List => "List",
            ValidationKind::Date => "Date",
            ValidationKind::Time => "Time",
            ValidationKind::TextLength => "Text length",
            ValidationKind::Custom => "Custom",
        }
    }

    pub fn ooxml(self) -> &'static str {
        match self {
            ValidationKind::Any => "none",
            ValidationKind::Whole => "whole",
            ValidationKind::Decimal => "decimal",
            ValidationKind::List => "list",
            ValidationKind::Date => "date",
            ValidationKind::Time => "time",
            ValidationKind::TextLength => "textLength",
            ValidationKind::Custom => "custom",
        }
    }

    pub fn from_ooxml(s: &str) -> Option<ValidationKind> {
        ValidationKind::ALL.into_iter().find(|k| k.ooxml() == s)
    }

    /// Whether the kind compares with an operator.
    pub fn has_operator(self) -> bool {
        matches!(
            self,
            ValidationKind::Whole | ValidationKind::Decimal | ValidationKind::Date | ValidationKind::Time | ValidationKind::TextLength
        )
    }
}

/// What the Error Alert does with an entry that breaks the rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ErrorStyle {
    /// Refuse it.
    #[default]
    Stop,
    /// Ask whether to keep it, No by default.
    Warning,
    /// Say so, and keep it unless cancelled.
    Information,
}

impl ErrorStyle {
    pub const ALL: [ErrorStyle; 3] = [ErrorStyle::Stop, ErrorStyle::Warning, ErrorStyle::Information];

    pub fn label(self) -> &'static str {
        match self {
            ErrorStyle::Stop => "Stop",
            ErrorStyle::Warning => "Warning",
            ErrorStyle::Information => "Information",
        }
    }

    pub fn ooxml(self) -> &'static str {
        match self {
            ErrorStyle::Stop => "stop",
            ErrorStyle::Warning => "warning",
            ErrorStyle::Information => "information",
        }
    }

    pub fn from_ooxml(s: &str) -> ErrorStyle {
        ErrorStyle::ALL.into_iter().find(|e| e.ooxml() == s).unwrap_or_default()
    }
}

/// One `<dataValidation>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Validation {
    pub ranges: Vec<Range>,
    pub kind: ValidationKind,
    pub op: Operator,
    /// Without '='. A list's own items are one quoted string, `"a,b,c"`;
    /// a list from cells is a reference, `$A$1:$A$9`. Dates and times are
    /// serial numbers.
    pub formula1: String,
    pub formula2: String,
    pub ignore_blank: bool,
    /// The in-cell drop-down arrow of a list.
    pub dropdown: bool,
    pub show_input: bool,
    pub input_title: String,
    pub input_message: String,
    pub show_error: bool,
    pub error_style: ErrorStyle,
    pub error_title: String,
    pub error_message: String,
}

impl Default for Validation {
    /// Excel's new rule: any value, ignore blanks, both messages on.
    fn default() -> Self {
        Validation {
            ranges: Vec::new(),
            kind: ValidationKind::Any,
            op: Operator::Between,
            formula1: String::new(),
            formula2: String::new(),
            ignore_blank: true,
            dropdown: true,
            show_input: true,
            input_title: String::new(),
            input_message: String::new(),
            show_error: true,
            error_style: ErrorStyle::Stop,
            error_title: String::new(),
            error_message: String::new(),
        }
    }
}

impl Validation {
    fn anchor(&self) -> CellRef {
        self.ranges.first().map(|r| r.start).unwrap_or_default()
    }
}

/// The message an entry that breaks a validation rule gets.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub style: ErrorStyle,
    pub title: String,
    pub message: String,
}

// ------------------------------------------------------- ranges and text

/// Ranges as Excel's Applies To box writes them.
pub fn ranges_text(ranges: &[Range]) -> String {
    let abs = |c: CellRef| format!("${}${}", crate::addr::col_name(c.col), c.row + 1);
    let one = |r: &Range| if r.start == r.end { abs(r.start) } else { format!("{}:{}", abs(r.start), abs(r.end)) };
    format!("={}", ranges.iter().map(one).collect::<Vec<_>>().join(","))
}

/// Ranges typed as `=$A$1:$B$4,D2` or `A1:B4 D2` (the file's `sqref`).
pub fn parse_ranges(text: &str) -> Option<Vec<Range>> {
    let text = text.trim().trim_start_matches('=');
    let out: Option<Vec<Range>> =
        text.split([',', ' ']).filter(|p| !p.is_empty()).map(|p| Range::parse(&p.replace('$', ""))).collect();
    out.filter(|v| !v.is_empty())
}

/// `r` without the cells of `hole`: up to four pieces.
pub fn subtract(r: Range, hole: Range) -> Vec<Range> {
    let Some(h) = r.intersection(&hole) else { return vec![r] };
    let mut out = Vec::new();
    let rect = |r0, c0, r1, c1| Range::new(CellRef::new(r0, c0), CellRef::new(r1, c1));
    if h.start.row > r.start.row {
        out.push(rect(r.start.row, r.start.col, h.start.row - 1, r.end.col));
    }
    if h.end.row < r.end.row {
        out.push(rect(h.end.row + 1, r.start.col, r.end.row, r.end.col));
    }
    if h.start.col > r.start.col {
        out.push(rect(h.start.row, r.start.col, h.end.row, h.start.col - 1));
    }
    if h.end.col < r.end.col {
        out.push(rect(h.start.row, h.end.col + 1, h.end.row, r.end.col));
    }
    out
}

/// `ranges` without any cell of `holes`.
fn subtract_all(ranges: &[Range], holes: &[Range]) -> Vec<Range> {
    let mut out = ranges.to_vec();
    for hole in holes {
        out = out.into_iter().flat_map(|r| subtract(r, *hole)).collect();
    }
    out
}

/// Formulas written for `old` as they read from `new`: relative parts move,
/// so each cell still looks where it did.
fn re_anchor(formulas: Vec<&mut String>, old: CellRef, new: CellRef) {
    if old == new {
        return;
    }
    let (dr, dc) = (new.row as i64 - old.row as i64, new.col as i64 - old.col as i64);
    for f in formulas {
        if !f.is_empty() {
            *f = adjust_for_copy(f, dr, dc);
        }
    }
}

/// A Cell Value operand as typed into a dialog, as the formula the rule
/// keeps: `=$B$1` stays a formula, a number stays a number, anything else
/// becomes a quoted string.
pub fn operand_formula(typed: &str) -> String {
    let t = typed.trim();
    if let Some(f) = t.strip_prefix('=') {
        return f.trim().to_string();
    }
    if t.is_empty() || t.parse::<f64>().is_ok() {
        return t.to_string();
    }
    format!("\"{}\"", t.replace('"', "\"\""))
}

/// The other way: what a dialog shows for an operand formula.
pub fn shown_operand(formula: &str) -> String {
    let f = formula.trim();
    if f.is_empty() || f.parse::<f64>().is_ok() {
        return f.to_string();
    }
    if let Some(inner) = f.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        && !inner.replace("\"\"", "").contains('"')
    {
        return inner.replace("\"\"", "\"");
    }
    format!("={f}")
}

/// A list's items as the Source box shows them (`a,b,c`) or its reference
/// (`=$A$1:$A$9`), from the rule's formula.
pub fn shown_list(formula: &str) -> String {
    let f = formula.trim();
    match f.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(items) => items.replace("\"\"", "\""),
        None if f.is_empty() => String::new(),
        None => format!("={f}"),
    }
}

/// The Source box's text as the rule's formula.
pub fn list_formula(typed: &str) -> String {
    let t = typed.trim();
    match t.strip_prefix('=') {
        Some(f) => f.trim().to_string(),
        None if t.is_empty() => String::new(),
        None => format!("\"{}\"", t.replace('"', "\"\"")),
    }
}

/// A validation's Minimum, Maximum or Value box as the rule's formula:
/// `=` starts a formula, and a number, date or time becomes its serial.
pub fn value_formula(typed: &str, date1904: bool) -> Result<String, String> {
    let t = typed.trim();
    if let Some(f) = t.strip_prefix('=') {
        let f = f.trim();
        crate::formula::check(f)?;
        return Ok(f.to_string());
    }
    match input::parse_entry(t, date1904) {
        Entry::Value(Value::Number(n), _) => Ok(number_text(n)),
        Entry::Clear => Err("Enter a value.".into()),
        _ => Err(format!("\"{t}\" is not a number, date or time.")),
    }
}

/// The other way: what the box shows for a rule's formula, dates and
/// times as dates and times.
pub fn shown_value(formula: &str, kind: ValidationKind, date1904: bool) -> String {
    let f = formula.trim();
    let shown = |n: f64, code: &str| crate::numfmt::format_value(&Value::Number(n), code, date1904).text;
    match f.parse::<f64>() {
        _ if f.is_empty() => String::new(),
        Ok(n) if kind == ValidationKind::Date => shown(n, "m/d/yyyy"),
        Ok(n) if kind == ValidationKind::Time => shown(n, "h:mm:ss AM/PM"),
        Ok(_) => f.to_string(),
        Err(_) => format!("={f}"),
    }
}

// ------------------------------------------------------------ evaluation

/// NOW() as a serial in the workbook's date system.
fn now_serial(date1904: bool) -> f64 {
    let now = Local::now().naive_local();
    let day = date::serial_from_naive(now.date(), date1904).unwrap_or(0.0);
    day + now.num_seconds_from_midnight() as f64 / 86_400.0
}

/// Today as a serial in either date system.
pub fn today_serial(date1904: bool) -> f64 {
    let d = Local::now().date_naive();
    date::serial_from_ymd(d.year() as i64, d.month() as i64, d.day() as i64, date1904).unwrap_or(0.0)
}

/// Evaluate `src` (with or without '=') as it reads from `at`, written for
/// `anchor`: relative references move by the distance between them.
fn eval_at(sheets: &[Sheet], book: &Book, sheet: usize, src: &str, anchor: CellRef, at: CellRef) -> Value {
    let src = src.trim();
    let src = src.strip_prefix('=').unwrap_or(src);
    if src.is_empty() {
        return Value::Empty;
    }
    let moved = adjust_for_copy(src, at.row as i64 - anchor.row as i64, at.col as i64 - anchor.col as i64);
    let Ok(parsed) = parser::parse(&moved, sheet, &BookResolver { sheets, names: &book.names }, 0) else {
        return Value::Error(CellError::Name);
    };
    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut cx = Ctx { sheets, sheet, cell: at, date1904: book.date1904, now: now_serial(book.date1904), rng: &mut rng };
    cx.eval_top(&parsed.expr)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0,
        _ => false,
    }
}

fn number_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

/// A value as the text SEARCH and LEN see.
fn value_text(v: &Value) -> String {
    match v {
        Value::Number(n) => number_text(*n),
        Value::Text(t) => t.clone(),
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Error(e) => e.as_str().into(),
        Value::Empty => String::new(),
    }
}

/// What a range rule needs to know about all of its cells at once.
#[derive(Default)]
struct Stats {
    /// The numbers, ascending.
    nums: Vec<f64>,
    mean: f64,
    sd: f64,
    /// How often each value occurs, for duplicates.
    counts: HashMap<String, usize>,
}

/// The key two values share when Excel calls them duplicates.
fn dup_key(v: &Value) -> Option<String> {
    match v {
        Value::Empty => None,
        Value::Number(n) => Some(format!("n{}", crate::value::round15(*n))),
        Value::Text(t) if t.is_empty() => None,
        Value::Text(t) => Some(format!("t{}", t.to_lowercase())),
        Value::Bool(b) => Some(format!("b{b}")),
        Value::Error(e) => Some(format!("e{}", e.as_str())),
    }
}

fn gather(book: &Book, sheet: usize, cf: &ConditionalFormat) -> Stats {
    let s = &book.sheets[sheet];
    let mut st = Stats::default();
    let dups = matches!(cf.rule, CfRule::Duplicates { .. });
    for r in &cf.ranges {
        for (_, cell) in s.cells_in_columns(*r) {
            if let Value::Number(n) = cell.value {
                st.nums.push(n);
            }
            if dups && let Some(k) = dup_key(&cell.value) {
                *st.counts.entry(k).or_default() += 1;
            }
        }
    }
    st.nums.sort_by(f64::total_cmp);
    let n = st.nums.len() as f64;
    if n > 0.0 {
        st.mean = st.nums.iter().sum::<f64>() / n;
        st.sd = (st.nums.iter().map(|x| (x - st.mean).powi(2)).sum::<f64>() / n).sqrt();
    }
    st
}

/// Range statistics, kept between the cells of one drawing: dropped when the
/// workbook changes (its generation moves) or the rule does.
struct StatsCache {
    key: (usize, u64, usize),
    entries: HashMap<(usize, usize), (ConditionalFormat, Rc<Stats>)>,
}

thread_local! {
    static CACHE: RefCell<StatsCache> = RefCell::new(StatsCache { key: (0, 0, 0), entries: HashMap::new() });
}

fn stats(book: &Book, sheet: usize, index: usize, cf: &ConditionalFormat) -> Rc<Stats> {
    let key = (book as *const Book as usize, book.generation(), book.sheets[sheet].cell_count());
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.key != key {
            cache.key = key;
            cache.entries.clear();
        }
        if let Some((rule, st)) = cache.entries.get(&(sheet, index))
            && rule == cf
        {
            return st.clone();
        }
        let st = Rc::new(gather(book, sheet, cf));
        cache.entries.insert((sheet, index), (cf.clone(), st.clone()));
        st
    })
}

/// Excel's PERCENTILE.INC over sorted numbers, `p` from 0 to 1.
fn percentile(nums: &[f64], p: f64) -> Option<f64> {
    let last = nums.len().checked_sub(1)?;
    let k = p.clamp(0.0, 1.0) * last as f64;
    let (i, frac) = (k.floor() as usize, k.fract());
    let lo = nums[i];
    Some(if i < last { lo + (nums[i + 1] - lo) * frac } else { lo })
}

/// The number a point stands for over a range's numbers.
fn point_value(book: &Book, sheet: usize, cf: &ConditionalFormat, st: &Stats, p: &Cfvo) -> Option<f64> {
    let (lo, hi) = (*st.nums.first()?, *st.nums.last()?);
    let given = || number_of(&eval_at(&book.sheets, book, sheet, &p.value, cf.anchor(), cf.anchor()));
    match p.kind {
        CfvoKind::Min => Some(lo),
        CfvoKind::Max => Some(hi),
        CfvoKind::AutoMin => Some(lo.min(0.0)),
        CfvoKind::AutoMax => Some(hi.max(0.0)),
        CfvoKind::Number | CfvoKind::Formula => given(),
        CfvoKind::Percent => given().map(|q| lo + (hi - lo) * q / 100.0),
        CfvoKind::Percentile => given().and_then(|q| percentile(&st.nums, q / 100.0)),
    }
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as f64, ((b >> shift) & 0xFF) as f64);
        ((x + (y - x) * t).round() as u32) << shift
    };
    ch(16) | ch(8) | ch(0)
}

/// What one rule does to one cell, when it holds.
enum Hit {
    Format,
    Fill(Rgb),
    /// A bar, and whether only the bar shows.
    Bar(DataBar, bool),
    /// An icon's colour, and whether only the icon shows.
    Icon(Rgb, bool),
}

/// Whether a formatting rule holds for the cell `c`, or what a graphic rule
/// draws there.
fn evaluate(book: &Book, sheet: usize, index: usize, cf: &ConditionalFormat, c: CellRef) -> Option<Hit> {
    let v = book.value(sheet, c);
    let held = |b: bool| b.then_some(Hit::Format);
    let anchor = cf.anchor();
    match &cf.rule {
        CfRule::CellIs { op, a, b } => {
            if matches!(v, Value::Error(_)) {
                return None;
            }
            let a = eval_at(&book.sheets, book, sheet, a, anchor, c);
            let b = if op.two() { eval_at(&book.sheets, book, sheet, b, anchor, c) } else { Value::Empty };
            held(op.test(v, &a, &b))
        }
        CfRule::Text { op, text } => held(!matches!(v, Value::Error(_)) && op.test(&value_text(v), text)),
        CfRule::Dates(p) => {
            let today = today_serial(book.date1904);
            held(number_of(v).is_some_and(|n| p.test(n, today, book.date1904)))
        }
        CfRule::Blanks(blank) => held(!matches!(v, Value::Error(_)) && value_text(v).trim().is_empty() == *blank),
        CfRule::Errors(errors) => held(matches!(v, Value::Error(_)) == *errors),
        CfRule::Duplicates { unique } => {
            let key = dup_key(v)?;
            let n = stats(book, sheet, index, cf).counts.get(&key).copied().unwrap_or(0);
            held((n > 1) != *unique)
        }
        CfRule::Top { bottom, percent, rank } => {
            let x = number_of(v)?;
            let st = stats(book, sheet, index, cf);
            let len = st.nums.len();
            if len == 0 {
                return None;
            }
            let n = if *percent { len * *rank as usize / 100 } else { *rank as usize }.clamp(1, len);
            held(if *bottom { x <= st.nums[n - 1] } else { x >= st.nums[len - n] })
        }
        CfRule::Average { below, equal, std_dev } => {
            let x = number_of(v)?;
            let st = stats(book, sheet, index, cf);
            let k = *std_dev as f64 * st.sd;
            held(match (*below, *equal) {
                (false, false) => x > st.mean + k,
                (false, true) => x >= st.mean + k,
                (true, false) => x < st.mean - k,
                (true, true) => x <= st.mean - k,
            })
        }
        CfRule::Formula(f) => held(truthy(&eval_at(&book.sheets, book, sheet, f, anchor, c))),
        CfRule::Scale(s) => {
            let x = number_of(v)?;
            let st = stats(book, sheet, index, cf);
            let lo = point_value(book, sheet, cf, &st, &s.min.0)?;
            let hi = point_value(book, sheet, cf, &st, &s.max.0)?;
            let at = |a: f64, b: f64| if b > a { (x - a) / (b - a) } else if x >= b { 1.0 } else { 0.0 };
            let colour = match &s.mid {
                Some((p, mid)) => {
                    let m = point_value(book, sheet, cf, &st, p)?;
                    if x <= m { mix(s.min.1, *mid, at(lo, m)) } else { mix(*mid, s.max.1, at(m, hi)) }
                }
                None => mix(s.min.1, s.max.1, at(lo, hi)),
            };
            Some(Hit::Fill(colour))
        }
        CfRule::Bar(b) => {
            let x = number_of(v)?;
            let st = stats(book, sheet, index, cf);
            let lo = point_value(book, sheet, cf, &st, &b.min)?;
            let hi = point_value(book, sheet, cf, &st, &b.max)?;
            let (fraction, color) = if lo < 0.0 && b.axis != BarAxis::None {
                let span = lo.abs().max(hi.abs());
                (if span > 0.0 { x.abs() / span } else { 0.0 }, if x < 0.0 { b.negative } else { b.color })
            } else {
                (if hi > lo { (x - lo) / (hi - lo) } else { 1.0 }, b.color)
            };
            Some(Hit::Bar(DataBar { fraction: fraction.clamp(0.0, 1.0) as f32, color }, b.bar_only))
        }
        CfRule::Icons(rule) => {
            let x = number_of(v)?;
            let st = stats(book, sheet, index, cf);
            let mut icon = 0;
            for (i, t) in rule.thresholds.iter().enumerate() {
                let p = point_value(book, sheet, cf, &st, &t.point)?;
                if x > p || (t.gte && x == p) {
                    icon = i + 1;
                }
            }
            let n = rule.style.count();
            let icon = icon.min(n - 1);
            let icon = if rule.reverse { n - 1 - icon } else { icon };
            Some(Hit::Icon(rule.style.colour(icon), rule.icon_only))
        }
    }
}

/// Fill in what the sheet's rules draw over one cell: in priority order,
/// each property taken from the first rule that sets it, until a rule that
/// holds says Stop If True. Rules paint over a table's banding.
pub(crate) fn decorate(book: &Book, sheet: usize, c: CellRef, out: &mut Decoration) {
    let rules = &book.sheets[sheet].rules;
    let mut mine = Decoration::default();
    let mut hide_text = false;
    for (i, cf) in rules.conditional.iter().enumerate() {
        if !cf.ranges.iter().any(|r| r.contains(c)) {
            continue;
        }
        let Some(hit) = evaluate(book, sheet, i, cf, c) else { continue };
        match hit {
            Hit::Format => {
                let f = &cf.format;
                mine.fill = mine.fill.or(f.fill);
                mine.color = mine.color.or(f.color);
                mine.bold = mine.bold.or(f.bold);
                mine.italic = mine.italic.or(f.italic);
                mine.underline = mine.underline.or(f.underline);
                mine.strike = mine.strike.or(f.strike);
            }
            Hit::Fill(rgb) => mine.fill = mine.fill.or(Some(rgb)),
            Hit::Bar(bar, only) => {
                if mine.bar.is_none() {
                    mine.bar = Some(bar);
                    hide_text |= only;
                }
            }
            Hit::Icon(rgb, only) => {
                if mine.icon.is_none() {
                    mine.icon = Some(rgb);
                    hide_text |= only;
                }
            }
        }
        if cf.stop_if_true {
            break;
        }
    }
    out.fill = mine.fill.or(out.fill);
    out.color = mine.color.or(out.color);
    out.bold = mine.bold.or(out.bold);
    out.italic = mine.italic.or(out.italic);
    out.underline = mine.underline.or(out.underline);
    out.strike = mine.strike.or(out.strike);
    out.bar = mine.bar.or(out.bar);
    out.icon = mine.icon.or(out.icon);
    // Show Bar Only and Show Icon Only: the text in the colour of what is
    // behind it.
    if hide_text {
        out.color = Some(out.fill.or(book.style_at(sheet, c).fill).unwrap_or(0xFFFFFF));
    }
}

// ------------------------------------------------------------ validation

/// The validation rule covering a cell, if any.
pub fn validation_at(book: &Book, sheet: usize, c: CellRef) -> Option<&Validation> {
    book.sheets.get(sheet)?.rules.validations.iter().find(|v| v.ranges.iter().any(|r| r.contains(c)))
}

/// A list rule's items, as the drop-down shows them.
pub fn list_items(book: &Book, sheet: usize, c: CellRef) -> Option<Vec<String>> {
    let v = validation_at(book, sheet, c)?;
    (v.kind == ValidationKind::List).then(|| items_of(book, sheet, v, c))
}

fn items_of(book: &Book, sheet: usize, v: &Validation, c: CellRef) -> Vec<String> {
    let f = v.formula1.trim();
    if let Some(inner) = f.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return inner.replace("\"\"", "\"").split(',').map(|s| s.trim().to_string()).collect();
    }
    if f.is_empty() {
        return Vec::new();
    }
    let anchor = v.anchor();
    let moved = adjust_for_copy(f, c.row as i64 - anchor.row as i64, c.col as i64 - anchor.col as i64);
    let Ok(parsed) = parser::parse(&moved, sheet, &BookResolver { sheets: &book.sheets, names: &book.names }, 0) else {
        return Vec::new();
    };
    let mut rng = 1u64;
    let mut cx = Ctx { sheets: &book.sheets, sheet, cell: c, date1904: book.date1904, now: now_serial(book.date1904), rng: &mut rng };
    match cx.eval(&parsed.expr) {
        V::Ref(s, r) => {
            let r = cx.clip(s, r);
            let mut out = Vec::new();
            for row in r.start.row..=r.end.row {
                for col in r.start.col..=r.end.col {
                    let text = book.view(s, CellRef::new(row, col)).text;
                    if !text.is_empty() {
                        out.push(text);
                    }
                }
            }
            out
        }
        other => cx.materialize(other).data.iter().map(value_text).filter(|t| !t.is_empty()).collect(),
    }
}

/// Whether a list rule shows its in-cell arrow at `c`.
pub fn has_dropdown(book: &Book, sheet: usize, c: CellRef) -> bool {
    validation_at(book, sheet, c).is_some_and(|v| v.kind == ValidationKind::List && v.dropdown)
}

/// The Input Message to show while `c` is selected: (title, message).
pub fn input_message(book: &Book, sheet: usize, c: CellRef) -> Option<(String, String)> {
    let v = validation_at(book, sheet, c)?;
    (v.show_input && !(v.input_title.is_empty() && v.input_message.is_empty()))
        .then(|| (v.input_title.clone(), v.input_message.clone()))
}

/// Whether `value`, in `c` of `sheets` (which already hold it there for a
/// custom formula to see), passes rule `v`.
fn passes(book: &Book, sheets: &[Sheet], sheet: usize, v: &Validation, c: CellRef, value: &Value) -> bool {
    if matches!(value, Value::Empty) {
        return true;
    }
    let operand = |f: &str| eval_at(sheets, book, sheet, f, v.anchor(), c);
    let compared = |x: Value| -> bool {
        let a = operand(&v.formula1);
        let b = if v.op.two() { operand(&v.formula2) } else { Value::Empty };
        if v.ignore_blank && (a.is_empty() || (v.op.two() && b.is_empty())) {
            return true;
        }
        v.op.test(&x, &a, &b)
    };
    match v.kind {
        ValidationKind::Any => true,
        ValidationKind::Whole => number_of(value).is_some_and(|n| n.fract() == 0.0 && compared(Value::Number(n))),
        ValidationKind::Decimal | ValidationKind::Date | ValidationKind::Time => {
            number_of(value).is_some_and(|n| compared(Value::Number(n)))
        }
        ValidationKind::TextLength => compared(Value::Number(value_text(value).chars().count() as f64)),
        ValidationKind::List => {
            let items = items_of(book, sheet, v, c);
            if items.is_empty() && v.ignore_blank {
                return true;
            }
            items.iter().any(|item| {
                let item = match input::parse_entry(item, book.date1904) {
                    Entry::Value(x, _) => x,
                    _ => Value::Text(item.clone()),
                };
                std::mem::discriminant(value) == std::mem::discriminant(&item)
                    && compare(value, &item) == std::cmp::Ordering::Equal
            })
        }
        ValidationKind::Custom => truthy(&operand(&v.formula1)),
    }
}

/// What an entry will hold once written: its value, or its formula's.
fn entry_value(book: &Book, sheet: usize, c: CellRef, cell: &Cell) -> Value {
    match &cell.formula {
        Some(f) => eval_at(&book.sheets, book, sheet, f, c, c),
        None => cell.value.clone(),
    }
}

/// Whether `cell` going into `c` passes rule `v`.
fn cell_passes(book: &Book, sheet: usize, v: &Validation, c: CellRef, cell: &Cell) -> bool {
    let value = entry_value(book, sheet, c, cell);
    if v.kind == ValidationKind::Custom {
        // The formula looks at the cell, so it has to see the new entry.
        let mut sheets = book.sheets.clone();
        sheets[sheet].put(c, Some(Cell { value: value.clone(), formula: None, ..cell.clone() }));
        return passes(book, &sheets, sheet, v, c, &value);
    }
    passes(book, &book.sheets, sheet, v, c, &value)
}

fn alert_of(v: &Validation) -> Alert {
    Alert {
        style: v.error_style,
        title: if v.error_title.is_empty() { crate::APP_NAME.to_string() } else { v.error_title.clone() },
        message: if v.error_message.is_empty() {
            "This value doesn't match the data validation restrictions defined for this cell.".to_string()
        } else {
            v.error_message.clone()
        },
    }
}

/// What to say before writing `text` into `c`: None when the entry passes
/// (or the rule's error alert is off), else the alert. A Stop alert
/// refuses the entry; Warning and Information leave it to the user, and
/// `set_input` takes the entry if asked to.
pub fn entry_alert(book: &Book, sheet: usize, c: CellRef, text: &str) -> Option<Alert> {
    let v = validation_at(book, sheet, c)?;
    if !v.show_error {
        return None;
    }
    let cell = match input::parse_entry(text, book.date1904) {
        Entry::Clear => return None,
        Entry::Formula(f) => Cell { formula: Some(f), ..Cell::default() },
        Entry::Value(value, _) => Cell { value, ..Cell::default() },
    };
    (!cell_passes(book, sheet, v, c, &cell)).then(|| alert_of(v))
}

/// Whether `cell`, about to be typed into `c`, passes the cell's validation
/// rule. Only a Stop alert refuses; its message is shown to the user.
pub(crate) fn validate(book: &Book, sheet: usize, c: CellRef, cell: &Cell) -> Result<(), String> {
    let Some(v) = validation_at(book, sheet, c) else { return Ok(()) };
    if !v.show_error || v.error_style != ErrorStyle::Stop || cell_passes(book, sheet, v, c, cell) {
        return Ok(());
    }
    Err(alert_of(v).message)
}

/// Whether Circle Invalid Data rings `c`.
pub fn circled(book: &Book, sheet: usize, c: CellRef) -> bool {
    book.sheets[sheet].rules.circles.0 && is_invalid(book, sheet, c)
}

fn is_invalid(book: &Book, sheet: usize, c: CellRef) -> bool {
    let Some(v) = validation_at(book, sheet, c) else { return false };
    let Some(cell) = book.sheets[sheet].get(c) else { return false };
    !passes(book, &book.sheets, sheet, v, c, &cell.value)
}

impl Book {
    /// The cells whose values break their validation rule, as Circle
    /// Invalid Data finds them.
    pub fn invalid_cells(&self, sheet: usize) -> Vec<CellRef> {
        let s = &self.sheets[sheet];
        let mut out: Vec<CellRef> = s
            .rules
            .validations
            .iter()
            .flat_map(|v| v.ranges.iter().flat_map(|r| s.cells_in_columns(*r).map(|(c, _)| c)))
            .filter(|&c| is_invalid(self, sheet, c))
            .collect();
        out.sort_unstable_by_key(|c| (c.row, c.col));
        out.dedup();
        out
    }

    /// Circle Invalid Data (true) and Clear Validation Circles (false).
    /// Not an edit: nothing is recorded and nothing is saved.
    pub fn set_validation_circles(&mut self, sheet: usize, on: bool) {
        self.sheets[sheet].rules.circles = Circles(on);
    }

    /// Put a rule at the top of the sheet's priority order, as Excel does
    /// with a new rule. One undo step.
    pub fn add_conditional_format(&mut self, sheet: usize, cf: ConditionalFormat) {
        self.edit_meta(sheet, |m| m.rules.conditional.insert(0, cf));
    }

    /// Replace the sheet's rules, as the Rules Manager's OK does.
    pub fn set_conditional_formats(&mut self, sheet: usize, rules: Vec<ConditionalFormat>) {
        self.edit_meta(sheet, |m| m.rules.conditional = rules);
    }

    /// Clear Rules: from the given cells (a rule over other cells too keeps
    /// those), or from the whole sheet when `ranges` is None.
    pub fn clear_conditional_formats(&mut self, sheet: usize, ranges: Option<&[Range]>) {
        self.edit_meta(sheet, |m| match ranges {
            None => m.rules.conditional.clear(),
            Some(holes) => {
                for cf in &mut m.rules.conditional {
                    let old = cf.anchor();
                    cf.ranges = subtract_all(&cf.ranges, holes);
                    let new = cf.anchor();
                    re_anchor(cf.formulas_mut(), old, new);
                }
                m.rules.conditional.retain(|cf| !cf.ranges.is_empty());
            }
        });
    }

    /// Give `ranges` a validation rule, or none (Clear All). The cells leave
    /// any rule they had, as in Excel, where a cell has one rule at most.
    pub fn set_validation(&mut self, sheet: usize, ranges: &[Range], rule: Option<Validation>) {
        self.edit_meta(sheet, |m| {
            for v in &mut m.rules.validations {
                let old = v.anchor();
                v.ranges = subtract_all(&v.ranges, ranges);
                let new = v.anchor();
                re_anchor(vec![&mut v.formula1, &mut v.formula2], old, new);
            }
            m.rules.validations.retain(|v| !v.ranges.is_empty());
            if let Some(mut rule) = rule {
                rule.ranges = ranges.to_vec();
                m.rules.validations.push(rule);
            }
        });
    }
}

// ------------------------------------------------- following the sheet

/// A range after rows (or columns) are inserted or deleted, None when it is
/// deleted entirely.
fn shift_range(r: Range, rows: bool, at: u32, count: u32, insert: bool) -> Option<Range> {
    let (lo, hi) = if rows { (r.start.row, r.end.row) } else { (r.start.col, r.end.col) };
    let max = if rows { MAX_ROWS } else { MAX_COLS };
    let (nlo, nhi) = if insert {
        let mv = |v: u32| if v >= at { (v as u64 + count as u64).min(max as u64 - 1) as u32 } else { v };
        (mv(lo), mv(hi))
    } else {
        let end = at + count;
        if lo >= at && hi < end {
            return None;
        }
        let nlo = if lo < at { lo } else if lo < end { at } else { lo - count };
        let nhi = if hi < at { hi } else if hi < end { at - 1 } else { hi - count };
        (nlo, nhi)
    };
    Some(if rows {
        Range::new(CellRef::new(nlo, r.start.col), CellRef::new(nhi, r.end.col))
    } else {
        Range::new(CellRef::new(r.start.row, nlo), CellRef::new(r.end.row, nhi))
    })
}

fn rewrite_all(formulas: Vec<&mut String>, home: &str, edit: &Edit) {
    for f in formulas {
        if let Some(new) = rewrite(f, home, edit) {
            *f = new;
        }
    }
}

/// Ranges move with inserted and deleted rows and columns, and every
/// formula a rule keeps is rewritten as the cells' formulas are.
impl SheetPart for SheetRules {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        let mv = |ranges: &mut Vec<Range>| {
            *ranges = ranges.iter().filter_map(|r| shift_range(*r, rows, at, count, insert)).collect();
        };
        self.conditional.iter_mut().for_each(|cf| mv(&mut cf.ranges));
        self.conditional.retain(|cf| !cf.ranges.is_empty());
        self.validations.iter_mut().for_each(|v| mv(&mut v.ranges));
        self.validations.retain(|v| !v.ranges.is_empty());
    }

    fn rewrite(&mut self, home: &str, edit: &Edit) {
        for cf in &mut self.conditional {
            rewrite_all(cf.formulas_mut(), home, edit);
        }
        for v in &mut self.validations {
            rewrite_all(vec![&mut v.formula1, &mut v.formula2], home, edit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(s: &str) -> CellRef {
        CellRef::parse(s).unwrap()
    }

    fn range(s: &str) -> Range {
        Range::parse(s).unwrap()
    }

    /// A book with 1..=10 in A1:A10.
    fn numbers() -> Book {
        let mut b = Book::new();
        for i in 1..=10 {
            b.set_input(0, CellRef::new(i - 1, 0), &i.to_string()).unwrap();
        }
        b
    }

    fn red() -> CfFormat {
        presets()[0].1.clone()
    }

    /// The rows (1-based, counted from `first`) of ten cells in column A
    /// that the book's rules fill.
    fn filled_from(b: &Book, first: u32) -> Vec<u32> {
        (0..10).filter(|&r| b.decoration(0, CellRef::new(first + r, 0)).fill.is_some()).map(|r| r + 1).collect()
    }

    fn filled(b: &Book) -> Vec<u32> {
        filled_from(b, 0)
    }

    fn with(rule: CfRule) -> Book {
        let mut b = numbers();
        b.add_conditional_format(0, ConditionalFormat::new(vec![range("A1:A10")], rule, red()));
        b
    }

    #[test]
    fn cell_value_rules() {
        let cell_is = |op, a: &str, b: &str| CfRule::CellIs { op, a: a.into(), b: b.into() };
        assert_eq!(filled(&with(cell_is(Operator::Greater, "7", ""))), vec![8, 9, 10]);
        assert_eq!(filled(&with(cell_is(Operator::Less, "3", ""))), vec![1, 2]);
        assert_eq!(filled(&with(cell_is(Operator::Between, "6", "4"))), vec![4, 5, 6]);
        assert_eq!(filled(&with(cell_is(Operator::NotBetween, "2", "9"))), vec![1, 10]);
        assert_eq!(filled(&with(cell_is(Operator::Equal, "5", ""))), vec![5]);
        assert_eq!(filled(&with(cell_is(Operator::NotEqual, "5", ""))).len(), 9);
        assert_eq!(filled(&with(cell_is(Operator::GreaterOrEqual, "9", ""))), vec![9, 10]);
        assert_eq!(filled(&with(cell_is(Operator::LessOrEqual, "1", ""))), vec![1]);
        // An operand can be a formula.
        let mut b = with(cell_is(Operator::Greater, "$C$1", ""));
        b.set_input(0, cell("C1"), "8").unwrap();
        assert_eq!(filled(&b), vec![9, 10]);
    }

    #[test]
    fn text_dates_blanks_errors() {
        let today = today_serial(false);
        let make = |rule: CfRule| {
            let mut b = Book::new();
            let entries = ["apple pie".to_string(), "Banana".into(), "grape".into(), String::new(), "=1/0".into(), format!("={today}"), format!("={}", today - 1.0)];
            for (i, t) in entries.iter().enumerate() {
                b.set_input(0, CellRef::new(i as u32, 0), t).unwrap();
            }
            b.add_conditional_format(0, ConditionalFormat::new(vec![range("A1:A7")], rule, red()));
            (0..7).filter(|&r| b.decoration(0, CellRef::new(r, 0)).fill.is_some()).map(|r| r + 1).collect::<Vec<u32>>()
        };
        assert_eq!(make(CfRule::Text { op: TextOp::Contains, text: "AP".into() }), vec![1, 3]);
        assert_eq!(make(CfRule::Text { op: TextOp::BeginsWith, text: "ban".into() }), vec![2]);
        assert_eq!(make(CfRule::Text { op: TextOp::EndsWith, text: "pie".into() }), vec![1]);
        assert_eq!(make(CfRule::Text { op: TextOp::NotContains, text: "a".into() }), vec![4, 6, 7]);
        assert_eq!(make(CfRule::Dates(DatePeriod::Today)), vec![6]);
        assert_eq!(make(CfRule::Dates(DatePeriod::Yesterday)), vec![7]);
        assert_eq!(make(CfRule::Dates(DatePeriod::Last7Days)), vec![6, 7]);
        assert!(make(CfRule::Dates(DatePeriod::ThisMonth)).contains(&6));
        assert_eq!(make(CfRule::Dates(DatePeriod::NextMonth)), Vec::<u32>::new());
        assert_eq!(make(CfRule::Blanks(true)), vec![4]);
        assert_eq!(make(CfRule::Blanks(false)), vec![1, 2, 3, 6, 7]);
        assert_eq!(make(CfRule::Errors(true)), vec![5]);
        assert_eq!(make(CfRule::Errors(false)).len(), 6);
    }

    #[test]
    fn duplicates_top_bottom_average() {
        let mut b = numbers();
        b.set_input(0, cell("A10"), "3").unwrap();
        b.add_conditional_format(0, ConditionalFormat::new(vec![range("A1:A10")], CfRule::Duplicates { unique: false }, red()));
        assert_eq!(filled(&b), vec![3, 10]);
        let top = |bottom, percent, rank| CfRule::Top { bottom, percent, rank };
        assert_eq!(filled(&with(top(false, false, 3))), vec![8, 9, 10]);
        assert_eq!(filled(&with(top(true, false, 2))), vec![1, 2]);
        assert_eq!(filled(&with(top(false, true, 20))), vec![9, 10]);
        assert_eq!(filled(&with(top(true, true, 5))), vec![1]);
        let avg = |below, equal, std_dev| CfRule::Average { below, equal, std_dev };
        assert_eq!(filled(&with(avg(false, false, 0))), vec![6, 7, 8, 9, 10]);
        assert_eq!(filled(&with(avg(true, false, 0))), vec![1, 2, 3, 4, 5]);
        // Mean 5.5, population standard deviation 2.87: one above is 8.37.
        assert_eq!(filled(&with(avg(false, false, 1))), vec![9, 10]);
        assert_eq!(filled(&with(avg(true, false, 1))), vec![1, 2]);
    }

    #[test]
    fn formula_rules_are_relative_to_the_first_cell() {
        let mut b = numbers();
        for r in (0..10).step_by(2) {
            b.set_input(0, CellRef::new(r, 1), "x").unwrap();
        }
        b.add_conditional_format(0, ConditionalFormat::new(vec![range("A1:A10")], CfRule::Formula("$B1=\"x\"".into()), red()));
        assert_eq!(filled(&b), vec![1, 3, 5, 7, 9]);
    }

    #[test]
    fn priority_and_stop_if_true() {
        let mut b = numbers();
        let blue = CfFormat { fill: Some(0x0000FF), bold: Some(true), ..CfFormat::default() };
        let green = CfFormat { fill: Some(0x00FF00), italic: Some(true), ..CfFormat::default() };
        b.add_conditional_format(0, ConditionalFormat::new(vec![range("A1:A10")], CfRule::Formula("TRUE".into()), green));
        let mut first = ConditionalFormat::new(vec![range("A1:A5")], CfRule::Formula("TRUE".into()), blue);
        b.add_conditional_format(0, first.clone());
        let d = b.decoration(0, cell("A1"));
        assert_eq!((d.fill, d.bold, d.italic), (Some(0x0000FF), Some(true), Some(true)));
        assert_eq!(b.decoration(0, cell("A6")).fill, Some(0x00FF00));
        first.stop_if_true = true;
        let mut rules = b.sheet(0).rules.conditional.clone();
        rules[0] = first;
        b.set_conditional_formats(0, rules);
        let d = b.decoration(0, cell("A1"));
        assert_eq!((d.fill, d.italic), (Some(0x0000FF), None));
        assert!(b.undo());
        assert_eq!(b.decoration(0, cell("A1")).italic, Some(true));
    }

    #[test]
    fn scales_bars_and_icons() {
        let b = with(CfRule::Scale(ColorScale::preset(0)));
        assert_eq!(b.decoration(0, cell("A1")).fill, Some(0xF8696B));
        assert_eq!(b.decoration(0, cell("A10")).fill, Some(0x63BE7B));
        assert_ne!(b.decoration(0, cell("A5")).fill, Some(0xF8696B));
        let two = with(CfRule::Scale(ColorScale::preset(6)));
        assert_eq!(two.decoration(0, cell("A10")).fill, Some(0xFCFCFF));

        let b = with(CfRule::Bar(Box::new(BarRule::new(0x638EC6, true))));
        let bar = |c: &str| b.decoration(0, cell(c)).bar.unwrap();
        assert_eq!(bar("A10").fraction, 1.0);
        assert!((bar("A5").fraction - 0.5).abs() < 1e-6);
        assert_eq!(bar("A1").color, 0x638EC6);
        let mut neg = with(CfRule::Bar(Box::new(BarRule::new(0x638EC6, false))));
        neg.set_input(0, cell("A1"), "-10").unwrap();
        let d = neg.decoration(0, cell("A1")).bar.unwrap();
        assert_eq!((d.fraction, d.color), (1.0, 0xFF0000));

        let style = IconStyle::TrafficLights3;
        let mut rule = IconRule::new(style);
        let b = with(CfRule::Icons(rule.clone()));
        assert_eq!(b.decoration(0, cell("A1")).icon, Some(style.colour(0)));
        assert_eq!(b.decoration(0, cell("A5")).icon, Some(style.colour(1)));
        assert_eq!(b.decoration(0, cell("A10")).icon, Some(style.colour(2)));
        rule.reverse = true;
        rule.icon_only = true;
        let b = with(CfRule::Icons(rule));
        let d = b.decoration(0, cell("A1"));
        assert_eq!((d.icon, d.color), (Some(style.colour(2)), Some(0xFFFFFF)));
        assert_eq!(IconStyle::ALL.iter().map(|s| s.count()).sum::<usize>(), 3 * 10 + 4 * 5 + 5 * 5);
    }

    #[test]
    fn clearing_and_following_the_sheet() {
        let mut b = with(CfRule::Formula("A1>5".into()));
        b.clear_conditional_formats(0, Some(&[range("A1:A3")]));
        let cf = &b.sheet(0).rules.conditional[0];
        assert_eq!(cf.ranges, vec![range("A4:A10")]);
        // The formula moved with the rule's first cell, so every cell still
        // asks about itself.
        assert_eq!(cf.rule, CfRule::Formula("A4>5".into()));
        assert_eq!(filled(&b), vec![6, 7, 8, 9, 10]);
        assert!(b.undo());
        b.insert_rows(0, 0, 2);
        let cf = &b.sheet(0).rules.conditional[0];
        assert_eq!(cf.ranges, vec![range("A3:A12")]);
        assert_eq!(cf.rule, CfRule::Formula("A3>5".into()));
        assert_eq!(filled_from(&b, 2), vec![6, 7, 8, 9, 10]);
        b.clear_conditional_formats(0, None);
        assert!(b.sheet(0).rules.conditional.is_empty());
        assert_eq!(subtract(range("A1:C3"), range("B2")).len(), 4);
        assert_eq!(parse_ranges("=$A$1:$B$2,D4").unwrap(), vec![range("A1:B2"), range("D4")]);
        assert_eq!(ranges_text(&[range("A1:B2"), range("D4")]), "=$A$1:$B$2,$D$4");
    }

    fn rule(kind: ValidationKind, op: Operator, f1: &str, f2: &str) -> Validation {
        Validation { kind, op, formula1: f1.into(), formula2: f2.into(), ..Validation::default() }
    }

    #[test]
    fn validation_refuses_typing() {
        let mut b = Book::new();
        let a = [range("A1:A5")];
        b.set_validation(0, &a, Some(rule(ValidationKind::Whole, Operator::Between, "1", "10")));
        assert!(b.set_input(0, cell("A1"), "5").is_ok());
        assert!(b.set_input(0, cell("A1"), "11").is_err());
        assert!(b.set_input(0, cell("A1"), "2.5").is_err());
        assert!(b.set_input(0, cell("A1"), "abc").is_err());
        assert!(b.set_input(0, cell("A1"), "=20").is_err());
        assert!(b.set_input(0, cell("A1"), "").is_ok());
        assert!(b.set_input(0, cell("B1"), "11").is_ok());
        // Pasting is not checked, and Circle Invalid Data finds it.
        b.paste_text(0, cell("A2"), "99");
        assert_eq!(b.invalid_cells(0), vec![cell("A2")]);
        assert!(!circled(&b, 0, cell("A2")));
        b.set_validation_circles(0, true);
        assert!(circled(&b, 0, cell("A2")));
        assert!(!circled(&b, 0, cell("B1")));

        let cases: [(Validation, &str, &str); 9] = [
            (rule(ValidationKind::Decimal, Operator::Greater, "0.5", ""), "0.75", "0.25"),
            (rule(ValidationKind::TextLength, Operator::LessOrEqual, "3", ""), "abc", "abcd"),
            (rule(ValidationKind::List, Operator::Between, "\"Red,Green, Blue\"", ""), "blue", "Pink"),
            (rule(ValidationKind::List, Operator::Between, "$C$1:$C$3", ""), "two", "four"),
            (rule(ValidationKind::Date, Operator::GreaterOrEqual, "45292", ""), "2/1/2024", "12/31/2023"),
            (rule(ValidationKind::Time, Operator::Less, "0.5", ""), "9:00", "13:00"),
            (rule(ValidationKind::Custom, Operator::Between, "ISNUMBER(A1)", ""), "12", "x"),
            (rule(ValidationKind::Custom, Operator::Between, "COUNTIF($A$1:$A$5,A1)=1", ""), "7", "1"),
            (rule(ValidationKind::Whole, Operator::NotEqual, "$D$1", ""), "4", "3"),
        ];
        for (v, good, bad) in cases {
            let mut b = Book::new();
            for (i, t) in ["one", "two", "three"].iter().enumerate() {
                b.set_input(0, CellRef::new(i as u32, 2), t).unwrap();
            }
            b.set_input(0, cell("A2"), "1").unwrap();
            b.set_input(0, cell("D1"), "3").unwrap();
            b.set_validation(0, &a, Some(v.clone()));
            assert!(b.set_input(0, cell("A1"), good).is_ok(), "{v:?} takes {good}");
            assert!(b.set_input(0, cell("A1"), bad).is_err(), "{v:?} refuses {bad}");
        }
    }

    #[test]
    fn alerts_and_lists() {
        let mut b = Book::new();
        let mut v = rule(ValidationKind::List, Operator::Between, "\"Yes,No\"", "");
        v.error_style = ErrorStyle::Warning;
        v.error_title = "Careful".into();
        v.input_title = "Pick".into();
        b.set_validation(0, &[range("A1:A3")], Some(v));
        assert_eq!(list_items(&b, 0, cell("A2")), Some(vec!["Yes".to_string(), "No".to_string()]));
        assert!(has_dropdown(&b, 0, cell("A1")));
        assert_eq!(input_message(&b, 0, cell("A1")).map(|m| m.0), Some("Pick".into()));
        let alert = entry_alert(&b, 0, cell("A1"), "Maybe").unwrap();
        assert_eq!((alert.style, alert.title.as_str()), (ErrorStyle::Warning, "Careful"));
        assert!(entry_alert(&b, 0, cell("A1"), "yes").is_none());
        assert!(entry_alert(&b, 0, cell("B1"), "Maybe").is_none());
        // A warning is the user's to answer: the entry itself goes in.
        assert!(b.set_input(0, cell("A1"), "Maybe").is_ok());
        b.set_validation(0, &[range("A2")], None);
        assert_eq!(b.sheet(0).rules.validations[0].ranges, vec![range("A1"), range("A3")]);
        assert!(validation_at(&b, 0, cell("A2")).is_none());
        b.delete_rows(0, 0, 1);
        assert_eq!(b.sheet(0).rules.validations[0].ranges, vec![range("A2")]);
        assert!(b.undo());
        assert_eq!(b.sheet(0).rules.validations[0].ranges, vec![range("A1"), range("A3")]);
    }

    #[test]
    fn typed_operands_and_sources() {
        assert_eq!(operand_formula("5"), "5");
        assert_eq!(operand_formula("=$B$1"), "$B$1");
        assert_eq!(operand_formula("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(shown_operand("\"say \"\"hi\"\"\""), "say \"hi\"");
        assert_eq!(shown_operand("$B$1"), "=$B$1");
        assert_eq!(list_formula("a,b"), "\"a,b\"");
        assert_eq!(shown_list("\"a,b\""), "a,b");
        assert_eq!(shown_list("Sheet2!$A$1:$A$4"), "=Sheet2!$A$1:$A$4");
        assert_eq!(value_formula("1/1/2024", false).as_deref(), Ok("45292"));
        assert_eq!(value_formula("12:00", false).as_deref(), Ok("0.5"));
        assert_eq!(value_formula("=$A$1+1", false).as_deref(), Ok("$A$1+1"));
        assert!(value_formula("soon", false).is_err());
        assert!(value_formula("=SUM(", false).is_err());
        assert_eq!(shown_value("45292", ValidationKind::Date, false), "1/1/2024");
        assert_eq!(shown_value("0.5", ValidationKind::Time, false), "12:00:00 PM");
        assert_eq!(shown_value("$A$1", ValidationKind::Whole, false), "=$A$1");
    }
}
