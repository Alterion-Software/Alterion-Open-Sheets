//! Conditional formatting and data validation in .xlsx:
//! `<conditionalFormatting>` and `<dataValidations>` in the worksheet part,
//! their Excel 2010 extensions (`x14:conditionalFormatting`, which carries a
//! data bar's border, negative colours, axis and direction, and the icon
//! sets Excel 2007 lacked; `x14:dataValidations`, for lists on other
//! sheets), and the `<dxfs>` in the styles part that a rule's format is.

use std::collections::HashMap;

use rust_xlsxwriter::{
    Color, ConditionalFormat2ColorScale, ConditionalFormat3ColorScale, ConditionalFormatAverage,
    ConditionalFormatAverageRule, ConditionalFormatBlank, ConditionalFormatCell, ConditionalFormatCellRule,
    ConditionalFormatCustomIcon, ConditionalFormatDataBar, ConditionalFormatDataBarAxisPosition,
    ConditionalFormatDataBarDirection, ConditionalFormatDate, ConditionalFormatDateRule, ConditionalFormatDuplicate,
    ConditionalFormatError, ConditionalFormatFormula, ConditionalFormatIconSet, ConditionalFormatIconType,
    ConditionalFormatText, ConditionalFormatTextRule, ConditionalFormatTop, ConditionalFormatTopRule,
    ConditionalFormatType, ConditionalFormatValue, DataValidation, DataValidationErrorStyle, DataValidationRule,
    Format, FormatBorder, FormatPattern, FormatUnderline, Formula, Worksheet, XlsxError,
};

use super::parts::SheetSource;
use super::xml::{Ev, Node, tree, walk};
use crate::addr::Range;
use crate::rules::{
    BarAxis, BarDirection, BarRule, CfFormat, CfRule, Cfvo, CfvoKind, ColorScale, ConditionalFormat, DatePeriod,
    ErrorStyle, IconRule, IconStyle, Operator, TextOp, Threshold, Validation, ValidationKind, parse_ranges,
};
use crate::sheet::Sheet;
use crate::style::Rgb;

// ------------------------------------------------------------------ reading

/// The Office theme's colours in the order styles index them (light 1,
/// dark 1, light 2, dark 2, the six accents), for files without a theme.
const OFFICE: [Rgb; 10] =
    [0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47];

/// Read the sheet's rules into `sheet.rules`. The styles part, for the
/// differential formats, is `src.part("xl/styles.xml")`.
pub(crate) fn read(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    let found = collect(src.xml)?;
    if found.is_empty() {
        return Ok(());
    }
    let theme = src
        .part("xl/theme/theme1.xml")
        .and_then(|t| tree(&t).ok())
        .map(|t| theme_colours(&t))
        .filter(|c| c.len() >= 10)
        .unwrap_or_else(|| OFFICE.to_vec());
    let dxfs: Vec<CfFormat> = src
        .part("xl/styles.xml")
        .and_then(|x| tree(&x).ok())
        .and_then(|st| st.child("dxfs").map(|d| d.all("dxf").map(|n| dxf(n, &theme)).collect()))
        .unwrap_or_default();

    let (cfs, dvs): (Vec<&Node>, Vec<&Node>) = found.iter().partition(|n| n.name == "conditionalFormatting");
    // The 2010 rules, by id: the extension of a rule in the main list, or a
    // rule of their own.
    let mut x14: HashMap<String, (&Node, Option<Vec<Range>>)> = HashMap::new();
    for block in cfs.iter().filter(|b| b.attr("sqref").is_none()) {
        let ranges = block.child("sqref").and_then(|s| parse_ranges(&s.text));
        for rule in block.all("cfRule") {
            if let Some(id) = rule.attr("id") {
                x14.insert(id.to_string(), (rule, ranges.clone()));
            }
        }
    }
    let mut rules: Vec<(i64, ConditionalFormat)> = Vec::new();
    for block in cfs.iter().filter(|b| b.attr("sqref").is_some()) {
        let Some(ranges) = block.attr("sqref").and_then(parse_ranges) else { continue };
        for rule in block.all("cfRule") {
            let ext = rule.find("id").and_then(|id| x14.remove(id.text.trim())).map(|(n, _)| n);
            if let Some(found) = cf_rule(rule, ext, &ranges, &dxfs, &theme) {
                rules.push(found);
            }
        }
    }
    for (rule, ranges) in x14.into_values() {
        if let Some(ranges) = ranges
            && let Some(found) = cf_rule(rule, None, &ranges, &dxfs, &theme)
        {
            rules.push(found);
        }
    }
    rules.sort_by_key(|(priority, _)| *priority);
    sheet.rules.conditional = rules.into_iter().map(|(_, cf)| cf).collect();

    for block in dvs {
        sheet.rules.validations.extend(block.all("dataValidation").filter_map(validation));
    }
    Ok(())
}

/// The `<conditionalFormatting>` and `<dataValidations>` elements of a
/// worksheet, both the main ones and the 2010 extension's, as trees. The
/// rest of the part (the cells) is walked past without being built.
fn collect(xml: &str) -> Result<Vec<Node>, String> {
    const WANTED: [&str; 2] = ["conditionalFormatting", "dataValidations"];
    let mut found = Vec::new();
    let mut stack: Vec<Node> = Vec::new();
    walk(xml, |ev| {
        match ev {
            Ev::Start(name, attrs) if !stack.is_empty() || WANTED.contains(&name) => {
                stack.push(Node { name: name.to_string(), attrs: attrs.clone(), ..Node::default() });
            }
            Ev::Empty(name, attrs) => {
                if let Some(top) = stack.last_mut() {
                    top.children.push(Node { name: name.to_string(), attrs: attrs.clone(), ..Node::default() });
                }
            }
            Ev::End(_) => {
                if let Some(done) = stack.pop() {
                    match stack.last_mut() {
                        Some(top) => top.children.push(done),
                        None => found.push(done),
                    }
                }
            }
            Ev::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(t);
                }
            }
            Ev::Start(..) => {}
        }
        Ok(())
    })?;
    Ok(found)
}

fn theme_colours(theme: &Node) -> Vec<Rgb> {
    let Some(scheme) = theme.find("clrScheme") else { return Vec::new() };
    let mut colours: Vec<Rgb> = scheme
        .children
        .iter()
        .map(|c| {
            c.children
                .first()
                .and_then(|x| x.attr("val").filter(|_| x.name == "srgbClr").or_else(|| x.attr("lastClr")))
                .and_then(|v| u32::from_str_radix(v, 16).ok())
                .unwrap_or(0)
        })
        .collect();
    if colours.len() >= 4 {
        colours.swap(0, 1);
        colours.swap(2, 3);
    }
    colours
}

/// A `<color>`: rgb="FFRRGGBB", theme="n" with a tint, or indexed="n".
fn colour(node: Option<&Node>, theme: &[Rgb]) -> Option<Rgb> {
    let n = node?;
    let tint: f64 = n.attrs.num("tint").unwrap_or(0.0);
    let base = if let Some(rgb) = n.attr("rgb") {
        u32::from_str_radix(rgb, 16).ok().map(|v| v & 0xFF_FFFF)
    } else if let Some(t) = n.attrs.num::<usize>("theme") {
        theme.get(t).copied()
    } else if let Some(i) = n.attrs.num::<usize>("indexed") {
        crate::numfmt::indexed_color(i)
    } else {
        None
    }?;
    let ch = |shift: u32| {
        let c = ((base >> shift) & 0xFF) as f64;
        let v = if tint < 0.0 { c * (1.0 + tint) } else { c + (255.0 - c) * tint };
        (v.round().clamp(0.0, 255.0) as u32) << shift
    };
    Some(if tint == 0.0 { base } else { ch(16) | ch(8) | ch(0) })
}

/// A differential format: the font, fill, number format and border a rule
/// lays over its cells.
fn dxf(n: &Node, theme: &[Rgb]) -> CfFormat {
    let mut f = CfFormat::default();
    let on = |e: Option<&Node>| e.map(|e| e.attrs.flag("val").unwrap_or(true));
    if let Some(font) = n.child("font") {
        f.bold = on(font.child("b"));
        f.italic = on(font.child("i"));
        f.strike = on(font.child("strike"));
        f.underline = font.child("u").map(|u| u.attr("val") != Some("none"));
        f.color = colour(font.child("color"), theme);
    }
    if let Some(p) = n.child("fill").and_then(|fill| fill.child("patternFill"))
        && p.attr("patternType") != Some("none")
    {
        f.fill = colour(p.child("bgColor"), theme).or_else(|| colour(p.child("fgColor"), theme));
    }
    f.num_fmt = n.child("numFmt").and_then(|x| x.attr("formatCode")).map(str::to_string);
    f.border = n.child("border").and_then(|b| {
        b.children.iter().find(|side| side.attr("style").is_some()).and_then(|side| colour(side.child("color"), theme))
    });
    f
}

/// A `<cfvo>`: its type, and its `val` or the formula of a 2010 one.
fn cfvo(n: &Node) -> Cfvo {
    let kind = n.attr("type").and_then(CfvoKind::from_ooxml).unwrap_or(CfvoKind::Number);
    let value = if kind.takes_value() {
        n.attr("val").map(str::to_string).or_else(|| n.child("f").map(|f| f.text.clone())).unwrap_or_default()
    } else {
        String::new()
    };
    Cfvo { kind, value }
}

/// The formulas of a rule, main (`<formula>`) or 2010 (`<xm:f>`).
fn formulas(rule: &Node) -> Vec<String> {
    rule.children.iter().filter(|c| c.name == "formula" || c.name == "f").map(|c| c.text.clone()).collect()
}

/// One `<cfRule>` with its 2010 extension, if any: its priority and the rule.
fn cf_rule(n: &Node, ext: Option<&Node>, ranges: &[Range], dxfs: &[CfFormat], theme: &[Rgb]) -> Option<(i64, ConditionalFormat)> {
    let f = formulas(n);
    let first = || f.first().cloned().unwrap_or_default();
    let flag = |k: &str, default: bool| n.attrs.flag(k).unwrap_or(default);
    let rule = match n.attr("type")? {
        "cellIs" => CfRule::CellIs {
            op: n.attr("operator").and_then(Operator::from_ooxml).unwrap_or(Operator::Equal),
            a: first(),
            b: f.get(1).cloned().unwrap_or_default(),
        },
        t @ ("containsText" | "notContainsText" | "beginsWith" | "endsWith") => {
            CfRule::Text { op: TextOp::from_ooxml(t)?, text: n.attr("text").unwrap_or_default().to_string() }
        }
        "timePeriod" => CfRule::Dates(n.attr("timePeriod").and_then(DatePeriod::from_ooxml)?),
        "containsBlanks" => CfRule::Blanks(true),
        "notContainsBlanks" => CfRule::Blanks(false),
        "containsErrors" => CfRule::Errors(true),
        "notContainsErrors" => CfRule::Errors(false),
        "duplicateValues" => CfRule::Duplicates { unique: false },
        "uniqueValues" => CfRule::Duplicates { unique: true },
        "top10" => CfRule::Top {
            bottom: flag("bottom", false),
            percent: flag("percent", false),
            rank: n.attrs.num("rank").unwrap_or(10),
        },
        "aboveAverage" => CfRule::Average {
            below: !flag("aboveAverage", true),
            equal: flag("equalAverage", false),
            std_dev: n.attrs.num("stdDev").unwrap_or(0),
        },
        "expression" => CfRule::Formula(first()),
        "colorScale" => {
            let s = n.child("colorScale")?;
            let points: Vec<Cfvo> = s.all("cfvo").map(cfvo).collect();
            let colours: Vec<Rgb> = s.all("color").map(|c| colour(Some(c), theme).unwrap_or(0)).collect();
            let at = |i: usize| Some((points.get(i)?.clone(), *colours.get(i)?));
            match points.len() {
                2 => CfRule::Scale(ColorScale { min: at(0)?, mid: None, max: at(1)? }),
                3 => CfRule::Scale(ColorScale { min: at(0)?, mid: at(1), max: at(2)? }),
                _ => return None,
            }
        }
        "dataBar" => CfRule::Bar(Box::new(data_bar(n, ext, theme)?)),
        "iconSet" => {
            let s = n.child("iconSet")?;
            let style = s.attr("iconSet").and_then(IconStyle::from_ooxml).unwrap_or(IconStyle::TrafficLights3);
            let thresholds = s
                .all("cfvo")
                .skip(1)
                .map(|c| Threshold { point: cfvo(c), gte: c.attrs.flag("gte").unwrap_or(true) })
                .collect();
            CfRule::Icons(IconRule {
                style,
                thresholds,
                reverse: s.attrs.flag("reverse").unwrap_or(false),
                icon_only: s.attrs.flag("showValue") == Some(false),
            })
        }
        _ => return None,
    };
    let format = match n.child("dxf") {
        Some(inline) => dxf(inline, theme),
        None => n.attrs.num::<usize>("dxfId").and_then(|i| dxfs.get(i).cloned()).unwrap_or_default(),
    };
    let mut cf = ConditionalFormat::new(ranges.to_vec(), rule, format);
    cf.stop_if_true = flag("stopIfTrue", false);
    Some((n.attrs.num("priority").unwrap_or(i64::MAX), cf))
}

/// A data bar from its main element, with what the 2010 extension adds.
fn data_bar(n: &Node, ext: Option<&Node>, theme: &[Rgb]) -> Option<BarRule> {
    let main = n.child("dataBar");
    // A rule found only in the extension is its own extension.
    let x = ext.and_then(|e| e.child("dataBar")).or_else(|| main.filter(|_| n.attr("id").is_some()));
    let points: Vec<Cfvo> = x.or(main).map(|d| d.all("cfvo").map(cfvo).collect()).unwrap_or_default();
    let color = colour(main.and_then(|d| d.child("color")).or_else(|| x.and_then(|d| d.child("fillColor"))), theme)?;
    let mut bar = BarRule::new(color, true);
    bar.min = points.first().cloned().unwrap_or(bar.min);
    bar.max = points.get(1).cloned().unwrap_or(bar.max);
    bar.bar_only = main.and_then(|d| d.attrs.flag("showValue")) == Some(false);
    match x {
        Some(x) => {
            bar.gradient = x.attrs.flag("gradient").unwrap_or(true);
            bar.border = if x.attrs.flag("border").unwrap_or(false) { colour(x.child("borderColor"), theme) } else { None };
            bar.negative = if x.attrs.flag("negativeBarColorSameAsPositive").unwrap_or(false) {
                color
            } else {
                colour(x.child("negativeFillColor"), theme).unwrap_or(0xFF0000)
            };
            bar.negative_border = if x.attrs.flag("negativeBarBorderColorSameAsPositive").unwrap_or(true) {
                bar.border
            } else {
                colour(x.child("negativeBorderColor"), theme)
            };
            bar.axis = match x.attr("axisPosition") {
                Some("middle") => BarAxis::Middle,
                Some("none") => BarAxis::None,
                _ => BarAxis::Automatic,
            };
            bar.axis_color = colour(x.child("axisColor"), theme).unwrap_or(0);
            bar.direction = match x.attr("direction") {
                Some("leftToRight") => BarDirection::LeftToRight,
                Some("rightToLeft") => BarDirection::RightToLeft,
                _ => BarDirection::Context,
            };
        }
        // An Excel 2007 bar: a gradient without a border.
        None => {
            bar.border = None;
            bar.negative_border = None;
        }
    }
    Some(bar)
}

/// One `<dataValidation>`, main or 2010.
fn validation(n: &Node) -> Option<Validation> {
    let ranges = n.attr("sqref").map(str::to_string).or_else(|| n.child("sqref").map(|s| s.text.clone()))?;
    let formula = |name: &str| {
        n.child(name).map(|f| f.child("f").map(|x| x.text.clone()).unwrap_or_else(|| f.text.clone())).unwrap_or_default()
    };
    let flag = |k: &str| n.attrs.flag(k).unwrap_or(false);
    let text = |k: &str| n.attr(k).unwrap_or_default().to_string();
    Some(Validation {
        ranges: parse_ranges(&ranges)?,
        kind: n.attr("type").and_then(ValidationKind::from_ooxml).unwrap_or_default(),
        op: n.attr("operator").and_then(Operator::from_ooxml).unwrap_or_default(),
        formula1: formula("formula1"),
        formula2: formula("formula2"),
        ignore_blank: flag("allowBlank"),
        // showDropDown="1" hides the arrow.
        dropdown: !flag("showDropDown"),
        show_input: flag("showInputMessage"),
        input_title: text("promptTitle"),
        input_message: text("prompt"),
        show_error: flag("showErrorMessage"),
        error_style: ErrorStyle::from_ooxml(n.attr("errorStyle").unwrap_or_default()),
        error_title: text("errorTitle"),
        error_message: text("error"),
    })
}

// ------------------------------------------------------------------ writing

/// Write them (rust_xlsxwriter's `ConditionalFormat*` and `DataValidation`),
/// conditional formats in priority order.
pub(crate) fn write(sheet: &Sheet, ws: &mut Worksheet) -> Result<(), XlsxError> {
    for cf in &sheet.rules.conditional {
        write_rule(cf, ws)?;
    }
    for v in &sheet.rules.validations {
        write_validation(v, ws)?;
    }
    Ok(())
}

/// The range list as rust_xlsxwriter's multi-range takes it, when there is
/// more than one range.
fn multi(ranges: &[Range]) -> Option<String> {
    (ranges.len() > 1).then(|| ranges.iter().map(Range::a1).collect::<Vec<_>>().join(" "))
}

fn format(f: &CfFormat) -> Format {
    let mut out = Format::new();
    if let Some(c) = f.fill {
        out = out.set_pattern(FormatPattern::Solid).set_background_color(Color::RGB(c));
    }
    if let Some(c) = f.color {
        out = out.set_font_color(Color::RGB(c));
    }
    if f.bold == Some(true) {
        out = out.set_bold();
    }
    if f.italic == Some(true) {
        out = out.set_italic();
    }
    if f.underline == Some(true) {
        out = out.set_underline(FormatUnderline::Single);
    }
    if f.strike == Some(true) {
        out = out.set_font_strikethrough();
    }
    if let Some(code) = &f.num_fmt {
        out = out.set_num_format(code);
    }
    if let Some(c) = f.border {
        out = out.set_border(FormatBorder::Thin).set_border_color(Color::RGB(c));
    }
    out
}

/// A point's type and value as rust_xlsxwriter takes them.
fn point(p: &Cfvo) -> (ConditionalFormatType, ConditionalFormatValue) {
    let kind = match p.kind {
        CfvoKind::Min => ConditionalFormatType::Lowest,
        CfvoKind::Max => ConditionalFormatType::Highest,
        CfvoKind::AutoMin | CfvoKind::AutoMax => ConditionalFormatType::Automatic,
        CfvoKind::Number => ConditionalFormatType::Number,
        CfvoKind::Percent => ConditionalFormatType::Percent,
        CfvoKind::Percentile => ConditionalFormatType::Percentile,
        CfvoKind::Formula => ConditionalFormatType::Formula,
    };
    let value = match p.value.trim().parse::<f64>() {
        Ok(n) => n.into(),
        Err(_) if p.value.trim().is_empty() => 0.into(),
        Err(_) => Formula::new(p.value.trim()).into(),
    };
    (kind, value)
}

fn cell_rule(op: Operator, a: &str, b: &str) -> ConditionalFormatCellRule<Formula> {
    let (a, b) = (Formula::new(a), Formula::new(b));
    match op {
        Operator::Between => ConditionalFormatCellRule::Between(a, b),
        Operator::NotBetween => ConditionalFormatCellRule::NotBetween(a, b),
        Operator::Equal => ConditionalFormatCellRule::EqualTo(a),
        Operator::NotEqual => ConditionalFormatCellRule::NotEqualTo(a),
        Operator::Greater => ConditionalFormatCellRule::GreaterThan(a),
        Operator::Less => ConditionalFormatCellRule::LessThan(a),
        Operator::GreaterOrEqual => ConditionalFormatCellRule::GreaterThanOrEqualTo(a),
        Operator::LessOrEqual => ConditionalFormatCellRule::LessThanOrEqualTo(a),
    }
}

fn icon_type(s: IconStyle) -> ConditionalFormatIconType {
    use ConditionalFormatIconType as T;
    match s {
        IconStyle::Arrows3 => T::ThreeArrows,
        IconStyle::ArrowsGray3 => T::ThreeArrowsGray,
        IconStyle::Triangles3 => T::ThreeTriangles,
        IconStyle::Arrows4 => T::FourArrows,
        IconStyle::ArrowsGray4 => T::FourArrowsGray,
        IconStyle::Arrows5 => T::FiveArrows,
        IconStyle::ArrowsGray5 => T::FiveArrowsGray,
        IconStyle::TrafficLights3 => T::ThreeTrafficLights,
        IconStyle::TrafficLightsRimmed3 => T::ThreeTrafficLightsWithRim,
        IconStyle::Signs3 => T::ThreeSigns,
        IconStyle::TrafficLights4 => T::FourTrafficLights,
        IconStyle::RedToBlack4 => T::FourRedToBlack,
        IconStyle::SymbolsCircled3 => T::ThreeSymbolsCircled,
        IconStyle::Symbols3 => T::ThreeSymbols,
        IconStyle::Flags3 => T::ThreeFlags,
        IconStyle::Stars3 => T::ThreeStars,
        IconStyle::Rating4 => T::FourHistograms,
        IconStyle::Quarters5 => T::FiveQuadrants,
        IconStyle::Rating5 => T::FiveHistograms,
        IconStyle::Boxes5 => T::FiveBoxes,
    }
}

fn write_rule(cf: &ConditionalFormat, ws: &mut Worksheet) -> Result<(), XlsxError> {
    let Some(first) = cf.ranges.first() else { return Ok(()) };
    let (r0, c0, r1, c1) = (first.start.row, first.start.col as u16, first.end.row, first.end.col as u16);
    let fmt = format(&cf.format);
    let multi = multi(&cf.ranges);
    // Every rule type has the same setters, but each as its own methods.
    macro_rules! add {
        ($rule:expr) => {{
            let mut rule = $rule.set_stop_if_true(cf.stop_if_true);
            if let Some(m) = &multi {
                rule = rule.set_multi_range(m.as_str());
            }
            ws.add_conditional_format(r0, c0, r1, c1, &rule)?;
        }};
    }
    match &cf.rule {
        CfRule::CellIs { op, a, b } => add!(ConditionalFormatCell::new().set_rule(cell_rule(*op, a, b)).set_format(fmt)),
        CfRule::Text { op, text } => {
            let t = text.clone();
            let rule = match op {
                TextOp::Contains => ConditionalFormatTextRule::Contains(t),
                TextOp::NotContains => ConditionalFormatTextRule::DoesNotContain(t),
                TextOp::BeginsWith => ConditionalFormatTextRule::BeginsWith(t),
                TextOp::EndsWith => ConditionalFormatTextRule::EndsWith(t),
            };
            add!(ConditionalFormatText::new().set_rule(rule).set_format(fmt))
        }
        CfRule::Dates(p) => {
            use ConditionalFormatDateRule as D;
            let rule = match p {
                DatePeriod::Yesterday => D::Yesterday,
                DatePeriod::Today => D::Today,
                DatePeriod::Tomorrow => D::Tomorrow,
                DatePeriod::Last7Days => D::Last7Days,
                DatePeriod::LastWeek => D::LastWeek,
                DatePeriod::ThisWeek => D::ThisWeek,
                DatePeriod::NextWeek => D::NextWeek,
                DatePeriod::LastMonth => D::LastMonth,
                DatePeriod::ThisMonth => D::ThisMonth,
                DatePeriod::NextMonth => D::NextMonth,
            };
            add!(ConditionalFormatDate::new().set_rule(rule).set_format(fmt))
        }
        CfRule::Blanks(true) => add!(ConditionalFormatBlank::new().set_format(fmt)),
        CfRule::Blanks(false) => add!(ConditionalFormatBlank::new().invert().set_format(fmt)),
        CfRule::Errors(true) => add!(ConditionalFormatError::new().set_format(fmt)),
        CfRule::Errors(false) => add!(ConditionalFormatError::new().invert().set_format(fmt)),
        CfRule::Duplicates { unique: false } => add!(ConditionalFormatDuplicate::new().set_format(fmt)),
        CfRule::Duplicates { unique: true } => add!(ConditionalFormatDuplicate::new().invert().set_format(fmt)),
        CfRule::Top { bottom, percent, rank } => {
            let n = (*rank).clamp(1, 1000) as u16;
            let rule = match (bottom, percent) {
                (false, false) => ConditionalFormatTopRule::Top(n),
                (true, false) => ConditionalFormatTopRule::Bottom(n),
                (false, true) => ConditionalFormatTopRule::TopPercent(n.min(100)),
                (true, true) => ConditionalFormatTopRule::BottomPercent(n.min(100)),
            };
            add!(ConditionalFormatTop::new().set_rule(rule).set_format(fmt))
        }
        CfRule::Average { below, equal, std_dev } => {
            use ConditionalFormatAverageRule as A;
            let rule = match (*below, *equal, *std_dev) {
                (false, false, 0) => A::AboveAverage,
                (true, false, 0) => A::BelowAverage,
                (false, true, 0) => A::EqualOrAboveAverage,
                (true, true, 0) => A::EqualOrBelowAverage,
                (false, _, 1) => A::OneStandardDeviationAbove,
                (true, _, 1) => A::OneStandardDeviationBelow,
                (false, _, 2) => A::TwoStandardDeviationsAbove,
                (true, _, 2) => A::TwoStandardDeviationsBelow,
                (false, _, _) => A::ThreeStandardDeviationsAbove,
                (true, _, _) => A::ThreeStandardDeviationsBelow,
            };
            add!(ConditionalFormatAverage::new().set_rule(rule).set_format(fmt))
        }
        CfRule::Formula(f) => add!(ConditionalFormatFormula::new().set_rule(Formula::new(f)).set_format(fmt)),
        CfRule::Scale(s) => {
            let (lo, hi) = (point(&s.min.0), point(&s.max.0));
            match &s.mid {
                None => add!(ConditionalFormat2ColorScale::new()
                    .set_minimum(lo.0, lo.1)
                    .set_maximum(hi.0, hi.1)
                    .set_minimum_color(Color::RGB(s.min.1))
                    .set_maximum_color(Color::RGB(s.max.1))),
                Some((p, mid)) => {
                    let m = point(p);
                    add!(ConditionalFormat3ColorScale::new()
                        .set_minimum(lo.0, lo.1)
                        .set_midpoint(m.0, m.1)
                        .set_maximum(hi.0, hi.1)
                        .set_minimum_color(Color::RGB(s.min.1))
                        .set_midpoint_color(Color::RGB(*mid))
                        .set_maximum_color(Color::RGB(s.max.1)))
                }
            }
        }
        CfRule::Bar(b) => {
            let (lo, hi) = (point(&b.min), point(&b.max));
            let mut bar = ConditionalFormatDataBar::new()
                .set_minimum(lo.0, lo.1)
                .set_maximum(hi.0, hi.1)
                .set_fill_color(Color::RGB(b.color))
                .set_solid_fill(!b.gradient)
                .set_negative_fill_color(Color::RGB(b.negative))
                .set_axis_color(Color::RGB(b.axis_color))
                .set_bar_only(b.bar_only)
                .set_axis_position(match b.axis {
                    BarAxis::Automatic => ConditionalFormatDataBarAxisPosition::Automatic,
                    BarAxis::Middle => ConditionalFormatDataBarAxisPosition::Midpoint,
                    BarAxis::None => ConditionalFormatDataBarAxisPosition::None,
                })
                .set_direction(match b.direction {
                    BarDirection::Context => ConditionalFormatDataBarDirection::Context,
                    BarDirection::LeftToRight => ConditionalFormatDataBarDirection::LeftToRight,
                    BarDirection::RightToLeft => ConditionalFormatDataBarDirection::RightToLeft,
                });
            bar = match b.border {
                Some(c) => bar.set_border_color(Color::RGB(c)),
                None => bar.set_border_off(true),
            };
            if let Some(c) = b.negative_border {
                bar = bar.set_negative_border_color(Color::RGB(c));
            }
            add!(bar)
        }
        CfRule::Icons(i) => {
            let mut icons = vec![ConditionalFormatCustomIcon::new().set_rule(ConditionalFormatType::Percent, 0)];
            icons.extend(i.thresholds.iter().map(|t| {
                let (kind, value) = point(&t.point);
                ConditionalFormatCustomIcon::new().set_rule(kind, value).set_greater_than(!t.gte)
            }));
            add!(ConditionalFormatIconSet::new()
                .set_icon_type(icon_type(i.style))
                .reverse_icons(i.reverse)
                .show_icons_only(i.icon_only)
                .set_icons(&icons))
        }
    }
    Ok(())
}

/// Text cut to what Excel allows in a validation's title or message.
fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn write_validation(v: &Validation, ws: &mut Worksheet) -> Result<(), XlsxError> {
    let Some(first) = v.ranges.first() else { return Ok(()) };
    let (a, b) = (Formula::new(&v.formula1), Formula::new(&v.formula2));
    let rule = match v.op {
        Operator::Between => DataValidationRule::Between(a, b),
        Operator::NotBetween => DataValidationRule::NotBetween(a, b),
        Operator::Equal => DataValidationRule::EqualTo(a),
        Operator::NotEqual => DataValidationRule::NotEqualTo(a),
        Operator::Greater => DataValidationRule::GreaterThan(a),
        Operator::Less => DataValidationRule::LessThan(a),
        Operator::GreaterOrEqual => DataValidationRule::GreaterThanOrEqualTo(a),
        Operator::LessOrEqual => DataValidationRule::LessThanOrEqualTo(a),
    };
    let dv = DataValidation::new();
    let mut dv = match v.kind {
        _ if v.formula1.trim().is_empty() => dv.allow_any_value(),
        ValidationKind::Any => dv.allow_any_value(),
        ValidationKind::Whole => dv.allow_whole_number_formula(rule),
        ValidationKind::Decimal => dv.allow_decimal_number_formula(rule),
        ValidationKind::Date => dv.allow_date_formula(rule),
        ValidationKind::Time => dv.allow_time_formula(rule),
        ValidationKind::TextLength => dv.allow_text_length_formula(rule),
        ValidationKind::List => dv.allow_list_formula(Formula::new(&v.formula1)),
        ValidationKind::Custom => dv.allow_custom(Formula::new(&v.formula1)),
    };
    dv = dv
        .ignore_blank(v.ignore_blank)
        .show_dropdown(v.dropdown)
        .show_input_message(v.show_input)
        .show_error_message(v.show_error)
        .set_error_style(match v.error_style {
            ErrorStyle::Stop => DataValidationErrorStyle::Stop,
            ErrorStyle::Warning => DataValidationErrorStyle::Warning,
            ErrorStyle::Information => DataValidationErrorStyle::Information,
        });
    if !v.input_title.is_empty() {
        dv = dv.set_input_title(cut(&v.input_title, 32))?;
    }
    if !v.input_message.is_empty() {
        dv = dv.set_input_message(cut(&v.input_message, 255))?;
    }
    if !v.error_title.is_empty() {
        dv = dv.set_error_title(cut(&v.error_title, 32))?;
    }
    if !v.error_message.is_empty() {
        dv = dv.set_error_message(cut(&v.error_message, 255))?;
    }
    if let Some(m) = multi(&v.ranges) {
        dv = dv.set_multi_range(m);
    }
    ws.add_data_validation(first.start.row, first.start.col as u16, first.end.row, first.end.col as u16, &dv)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::addr::CellRef;
    use crate::book::Book;
    use crate::rules::presets;

    fn range(s: &str) -> Range {
        Range::parse(s).unwrap()
    }

    /// Save and open again.
    fn round_trip(book: &Book, name: &str) -> Book {
        let dir = std::env::temp_dir().join(format!("aos-rules-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("rules.xlsx");
        crate::io::save(book, &path, crate::io::FileFormat::Xlsx, 0).unwrap();
        let back = crate::io::open(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        back
    }

    fn every_rule() -> Vec<ConditionalFormat> {
        let red = presets()[0].1.clone();
        let fancy = CfFormat {
            bold: Some(true),
            italic: Some(true),
            underline: Some(true),
            strike: Some(true),
            color: Some(0x0070C0),
            ..CfFormat::default()
        };
        let mut bar = BarRule::new(0x63C384, false);
        bar.axis = BarAxis::Middle;
        bar.direction = BarDirection::RightToLeft;
        bar.border = Some(0x112233);
        bar.negative = 0x00FF00;
        bar.negative_border = Some(0x00FF00);
        bar.bar_only = true;
        bar.min = Cfvo::new(CfvoKind::Number, "2");
        bar.max = Cfvo::new(CfvoKind::Percentile, "90");
        // rust_xlsxwriter writes the 2010-only sets (3 Stars, 3 Triangles,
        // 5 Boxes) without Reverse, Show Icon Only or ">": those options are
        // tried on a set Excel 2007 has.
        let mut icons = IconRule::new(IconStyle::Flags3);
        icons.reverse = true;
        icons.icon_only = true;
        icons.thresholds[1] = Threshold { point: Cfvo::new(CfvoKind::Formula, "$Z$1"), gte: false };
        let rules = vec![
            CfRule::CellIs { op: Operator::Between, a: "1".into(), b: "$B$1".into() },
            CfRule::CellIs { op: Operator::Greater, a: "\"x\"".into(), b: String::new() },
            CfRule::Text { op: TextOp::Contains, text: "ab".into() },
            CfRule::Text { op: TextOp::NotContains, text: "ab".into() },
            CfRule::Text { op: TextOp::BeginsWith, text: "ab".into() },
            CfRule::Text { op: TextOp::EndsWith, text: "ab".into() },
            CfRule::Dates(DatePeriod::LastMonth),
            CfRule::Blanks(true),
            CfRule::Blanks(false),
            CfRule::Errors(true),
            CfRule::Errors(false),
            CfRule::Duplicates { unique: false },
            CfRule::Duplicates { unique: true },
            CfRule::Top { bottom: true, percent: true, rank: 15 },
            CfRule::Average { below: true, equal: true, std_dev: 0 },
            CfRule::Average { below: false, equal: false, std_dev: 2 },
            CfRule::Formula("MOD(ROW(),2)=0".into()),
            CfRule::Scale(ColorScale::preset(0)),
            CfRule::Scale(ColorScale::preset(8)),
            CfRule::Bar(Box::new(BarRule::new(0x638EC6, true))),
            CfRule::Bar(Box::new(bar)),
            CfRule::Icons(IconRule::new(IconStyle::Arrows5)),
            CfRule::Icons(IconRule::new(IconStyle::Stars3)),
            CfRule::Icons(icons),
        ];
        rules
            .into_iter()
            .enumerate()
            .map(|(i, rule)| {
                let ranges = if i == 0 { vec![range("A1:A10"), range("C1:C3")] } else { vec![range("A1:A10")] };
                let format = if rule.is_graphic() {
                    CfFormat::default()
                } else if i % 2 == 0 {
                    red.clone()
                } else {
                    fancy.clone()
                };
                let mut cf = ConditionalFormat::new(ranges, rule, format);
                cf.stop_if_true = i == 1;
                cf
            })
            .collect()
    }

    #[test]
    fn conditional_formats_round_trip() {
        let mut book = Book::new();
        for r in 0..10 {
            book.set_input(0, CellRef::new(r, 0), &(r + 1).to_string()).unwrap();
        }
        let rules = every_rule();
        book.set_conditional_formats(0, rules.clone());
        let back = round_trip(&book, "cf");
        let got = &back.sheet(0).rules.conditional;
        assert_eq!(got.len(), rules.len());
        for (want, got) in rules.iter().zip(got) {
            assert_eq!(want, got);
        }
        // What the grid draws comes back the same.
        for r in 0..10 {
            let c = CellRef::new(r, 0);
            assert_eq!(book.decoration(0, c), back.decoration(0, c));
        }
    }

    #[test]
    fn validations_round_trip() {
        let mut book = Book::new();
        let want = vec![
            Validation {
                ranges: vec![range("A1:A5"), range("C2")],
                kind: ValidationKind::List,
                formula1: "\"Red,Green,Blue\"".into(),
                input_title: "Colour".into(),
                input_message: "Pick one".into(),
                error_style: ErrorStyle::Warning,
                error_title: "Not a colour".into(),
                error_message: "Pick from the list".into(),
                ..Validation::default()
            },
            Validation {
                ranges: vec![range("B1:B9")],
                kind: ValidationKind::Whole,
                op: Operator::NotBetween,
                formula1: "1".into(),
                formula2: "$D$1".into(),
                ignore_blank: false,
                show_input: false,
                ..Validation::default()
            },
            Validation {
                ranges: vec![range("E1:E3")],
                kind: ValidationKind::Custom,
                formula1: "ISNUMBER(E1)".into(),
                error_style: ErrorStyle::Information,
                ..Validation::default()
            },
            Validation {
                ranges: vec![range("F1")],
                kind: ValidationKind::List,
                formula1: "$H$1:$H$3".into(),
                dropdown: false,
                show_error: false,
                ..Validation::default()
            },
            Validation {
                ranges: vec![range("G1")],
                kind: ValidationKind::Date,
                op: Operator::GreaterOrEqual,
                formula1: "45292".into(),
                ..Validation::default()
            },
        ];
        for v in &want {
            book.set_validation(0, &v.ranges, Some(v.clone()));
        }
        let back = round_trip(&book, "dv");
        assert_eq!(&back.sheet(0).rules.validations, &want);
    }

    #[test]
    fn reads_what_excel_writes() {
        // A 2010 data bar with its extension, an icon set only the extension
        // has, a theme-coloured dxf and a list on another sheet.
        let ws = r#"<worksheet xmlns:x14="x" xmlns:xm="m"><sheetData/>
<conditionalFormatting sqref="A1:A5"><cfRule type="dataBar" priority="2"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar><extLst><ext><x14:id>{1}</x14:id></ext></extLst></cfRule></conditionalFormatting>
<conditionalFormatting sqref="B1:B5"><cfRule type="expression" dxfId="0" priority="1" stopIfTrue="1"><formula>$B1&gt;2</formula></cfRule></conditionalFormatting>
<extLst><ext><x14:conditionalFormattings>
<x14:conditionalFormatting><x14:cfRule type="dataBar" id="{1}"><x14:dataBar minLength="0" maxLength="100" gradient="0" border="1" axisPosition="middle" direction="rightToLeft"><x14:cfvo type="autoMin"/><x14:cfvo type="autoMax"/><x14:borderColor rgb="FF112233"/><x14:negativeFillColor rgb="FF00FF00"/><x14:axisColor rgb="FF000000"/></x14:dataBar></x14:cfRule><xm:sqref>A1:A5</xm:sqref></x14:conditionalFormatting>
<x14:conditionalFormatting><x14:cfRule type="iconSet" priority="3" id="{2}"><x14:iconSet iconSet="3Stars" showValue="0"><x14:cfvo type="percent"><xm:f>0</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>33</xm:f></x14:cfvo><x14:cfvo type="percent"><xm:f>67</xm:f></x14:cfvo></x14:iconSet></x14:cfRule><xm:sqref>C1:C5</xm:sqref></x14:conditionalFormatting>
</x14:conditionalFormattings></ext>
<ext><x14:dataValidations><x14:dataValidation type="list" allowBlank="1" showInputMessage="1" showErrorMessage="1"><x14:formula1><xm:f>Lists!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>D1:D4</xm:sqref></x14:dataValidation></x14:dataValidations></ext></extLst></worksheet>"#;
        let styles = r#"<styleSheet><dxfs count="1"><dxf><font><b/><color theme="4" tint="-0.5"/></font><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf></dxfs></styleSheet>"#;
        let mut read_part = |name: &str| (name == "xl/styles.xml").then(|| styles.to_string());
        let mut src = SheetSource::new(ws, "xl/worksheets/sheet1.xml", &mut read_part);
        let mut sheet = Sheet::new("S");
        read(&mut src, &mut sheet).unwrap();
        let cf = &sheet.rules.conditional;
        assert_eq!(cf.len(), 3);
        assert_eq!(cf[0].rule, CfRule::Formula("$B1>2".into()));
        assert!(cf[0].stop_if_true);
        assert_eq!((cf[0].format.bold, cf[0].format.fill), (Some(true), Some(0xFFC7CE)));
        assert_eq!(cf[0].format.color, Some(0x223962));
        let CfRule::Bar(bar) = &cf[1].rule else { panic!("a data bar") };
        assert_eq!((bar.gradient, bar.border, bar.negative), (false, Some(0x112233), 0x00FF00));
        assert_eq!((bar.axis, bar.direction, bar.min.kind), (BarAxis::Middle, BarDirection::RightToLeft, CfvoKind::AutoMin));
        let CfRule::Icons(icons) = &cf[2].rule else { panic!("an icon set") };
        assert_eq!((icons.style, icons.icon_only, icons.thresholds[1].point.value.as_str()), (IconStyle::Stars3, true, "67"));
        assert_eq!(cf[2].ranges, vec![range("C1:C5")]);
        let v = &sheet.rules.validations[0];
        assert_eq!((v.kind, v.formula1.as_str(), v.ranges.clone()), (ValidationKind::List, "Lists!$A$1:$A$3", vec![range("D1:D4")]));
    }
}
