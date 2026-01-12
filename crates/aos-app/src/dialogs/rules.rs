//! Conditional Formatting Rules Manager, New Formatting Rule, the Highlight
//! Cells and Top/Bottom quick rules, Data Validation, the alert a typed
//! value that breaks its rule raises, and a list rule's in-cell picker.
//!
//! Open one with `open(s, arg)`, `arg` one of this file's constants.

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem};
use alterion_shell::theme::Colours;
use aos_core::rules::{
    self, Alert, BAR_PRESETS, BarAxis, BarDirection, BarRule, CfFormat, CfRule, Cfvo, CfvoKind, ColorScale,
    ConditionalFormat, DatePeriod, ErrorStyle, IconRule, IconStyle, Operator, SCALE_PRESETS, TextOp,
    Validation, ValidationKind,
};
use aos_core::{CellRef, Range, Rgb};
use gpui::{App, Context, Div, Entity, FontWeight, Focusable, Hsla, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::{Button, Checkbox, Choice, Select, TextInput};
use crate::state::{AppState, Dialog, Edit, Step};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "rules";

/// Conditional Formatting Rules Manager.
pub const MANAGE: usize = 0;
/// New Formatting Rule, for the selection.
pub const NEW: usize = 1;
/// Data Validation, for the selection.
pub const VALIDATION: usize = 2;
/// The error alert for what is being typed into the cell being edited.
pub const ALERT: usize = 3;
/// The in-cell drop-down of the active cell's list rule.
pub const PICK: usize = 4;
/// `QUICK_BASE + i` is the quick rule `QUICK[i]`.
pub const QUICK_BASE: usize = 16;

/// Open one of this file's dialogs.
pub fn open(s: &mut AppState, arg: usize) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg });
}

/// A row of the Conditional Formatting menu: Highlight Cells Rules,
/// Top/Bottom Rules and the three graphic kinds, each opening a dialog on
/// its rule.
pub struct Quick {
    pub menu: &'static str,
    pub glyph: &'static str,
    title: &'static str,
    prompt: &'static str,
    rule: fn() -> CfRule,
    /// Opens the whole New Formatting Rule dialog rather than a small one.
    full: bool,
}

const fn quick(menu: &'static str, glyph: &'static str, title: &'static str, prompt: &'static str, rule: fn() -> CfRule) -> Quick {
    Quick { menu, glyph, title, prompt, rule, full: false }
}

const fn full(menu: &'static str, glyph: &'static str, rule: fn() -> CfRule) -> Quick {
    Quick { menu, glyph, title: "New Formatting Rule", prompt: "", rule, full: true }
}

fn cell_is(op: Operator) -> CfRule {
    CfRule::CellIs { op, a: String::new(), b: String::new() }
}

pub const QUICK: [Quick; 16] = [
    quick("Greater Than...", "highlight", "Greater Than", "Format cells that are GREATER THAN:", || cell_is(Operator::Greater)),
    quick("Less Than...", "highlight", "Less Than", "Format cells that are LESS THAN:", || cell_is(Operator::Less)),
    quick("Between...", "highlight", "Between", "Format cells that are BETWEEN:", || cell_is(Operator::Between)),
    quick("Equal To...", "highlight", "Equal To", "Format cells that are EQUAL TO:", || cell_is(Operator::Equal)),
    quick("Text that Contains...", "highlight", "Text That Contains", "Format cells that contain the text:", || {
        CfRule::Text { op: TextOp::Contains, text: String::new() }
    }),
    quick("A Date Occurring...", "highlight", "A Date Occurring", "Format cells that contain a date occurring:", || {
        CfRule::Dates(DatePeriod::Yesterday)
    }),
    quick("Duplicate Values...", "highlight", "Duplicate Values", "Format cells that contain:", || {
        CfRule::Duplicates { unique: false }
    }),
    quick("Top 10 Items...", "sort-desc", "Top 10 Items", "Format cells that rank in the TOP:", || {
        CfRule::Top { bottom: false, percent: false, rank: 10 }
    }),
    quick("Top 10%...", "percent", "Top 10%", "Format cells that rank in the TOP:", || {
        CfRule::Top { bottom: false, percent: true, rank: 10 }
    }),
    quick("Bottom 10 Items...", "sort-asc", "Bottom 10 Items", "Format cells that rank in the BOTTOM:", || {
        CfRule::Top { bottom: true, percent: false, rank: 10 }
    }),
    quick("Bottom 10%...", "percent", "Bottom 10%", "Format cells that rank in the BOTTOM:", || {
        CfRule::Top { bottom: true, percent: true, rank: 10 }
    }),
    quick("Above Average...", "sort-desc", "Above Average", "Format cells that are ABOVE AVERAGE:", || {
        CfRule::Average { below: false, equal: false, std_dev: 0 }
    }),
    quick("Below Average...", "sort-asc", "Below Average", "Format cells that are BELOW AVERAGE:", || {
        CfRule::Average { below: true, equal: false, std_dev: 0 }
    }),
    full("Data Bars...", "palette", || CfRule::Bar(Box::new(BarRule::new(BAR_PRESETS[0].1, true)))),
    full("Color Scales...", "palette", || CfRule::Scale(ColorScale::preset(0))),
    full("Icon Sets...", "check", || CfRule::Icons(IconRule::new(IconStyle::Arrows3))),
];

/// The dialog `arg` names, as it opens.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    match arg {
        VALIDATION => build_validation(host, window, cx),
        ALERT => build_alert(host, cx),
        PICK => build_pick(host, cx),
        _ => build_rules(arg, host, window, cx),
    }
}

// ------------------------------------------------------------ colours

/// The colours a rule's colour boxes offer: Excel's standard ten, the
/// quick formats' fills and inks, and the galleries' bar and scale colours.
const PALETTE: [(&str, Rgb); 28] = [
    ("Black", 0x000000),
    ("White", 0xFFFFFF),
    ("Grey", 0x808080),
    ("Dark Red", 0xC00000),
    ("Red", 0xFF0000),
    ("Orange", 0xFFC000),
    ("Yellow", 0xFFFF00),
    ("Light Green", 0x92D050),
    ("Green", 0x00B050),
    ("Light Blue", 0x00B0F0),
    ("Blue", 0x0070C0),
    ("Dark Blue", 0x002060),
    ("Purple", 0x7030A0),
    ("Light Red Fill", 0xFFC7CE),
    ("Dark Red Text", 0x9C0006),
    ("Yellow Fill", 0xFFEB9C),
    ("Dark Yellow Text", 0x9C5700),
    ("Green Fill", 0xC6EFCE),
    ("Dark Green Text", 0x006100),
    ("Bar Blue", 0x638EC6),
    ("Bar Green", 0x63C384),
    ("Bar Red", 0xFF555A),
    ("Bar Orange", 0xFFB628),
    ("Bar Light Blue", 0x008AEF),
    ("Bar Purple", 0xD6007B),
    ("Scale Red", 0xF8696B),
    ("Scale Yellow", 0xFFEB84),
    ("Scale Green", 0x63BE7B),
];

fn colour_value(c: Option<Rgb>) -> String {
    c.map(|c| format!("{c:06X}")).unwrap_or_else(|| "none".into())
}

fn colour_parse(v: &str) -> Option<Rgb> {
    u32::from_str_radix(v, 16).ok()
}

/// A colour box's choices: `none` first when the colour may be left unset,
/// and the current colour when the palette lacks it.
fn colour_choices(current: Option<Rgb>, none: Option<&str>) -> Vec<Choice> {
    let mut out: Vec<Choice> = none.map(|n| Choice::new("none", n)).into_iter().collect();
    if let Some(c) = current
        && !PALETTE.iter().any(|(_, p)| *p == c)
    {
        out.push(Choice::new(colour_value(Some(c)), format!("Custom #{c:06X}")));
    }
    out.extend(PALETTE.iter().map(|(name, rgb)| Choice::new(colour_value(Some(*rgb)), *name)));
    out
}

fn swatch(colour: Option<Rgb>, c: Colours) -> Div {
    div()
        .size(px(16.0))
        .flex_none()
        .rounded(px(2.0))
        .border_1()
        .border_color(c.line)
        .when_some(colour, |d, rgb| d.bg(gpui::rgb(rgb)))
}

/// A labelled colour box with its swatch.
fn colour_row(
    label: &'static str,
    id: &'static str,
    current: Option<Rgb>,
    none: Option<&str>,
    on: impl Fn(&str, &mut Window, &mut App) + 'static,
    c: Colours,
) -> Div {
    form_row(label, c)
        .child(swatch(current, c))
        .child(Select::new(id, colour_value(current), colour_choices(current, none)).width(200.0).on_change(on))
}

fn checkbox(id: &'static str, label: &'static str, on: bool, change: impl Fn(&str, &mut Window, &mut App) + 'static) -> Checkbox {
    Checkbox::new(id, on).label(label).on_toggle(move |on, window, cx| change(if on { "1" } else { "" }, window, cx))
}

fn button(id: &'static str, label: &'static str, enabled: bool, on: impl Fn(&str, &mut Window, &mut App) + 'static) -> Button {
    Button::new(id, label).disabled(!enabled).on_click(move |_, window, cx| on("", window, cx))
}

/// What a rule does to a cell, drawn the way the dialogs preview it.
fn preview(f: &CfFormat, c: Colours) -> Div {
    let ink: Hsla = gpui::rgb(f.color.unwrap_or(0x000000)).into();
    div()
        .flex_1()
        .h(px(24.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(f.border.map(|b| Hsla::from(gpui::rgb(b))).unwrap_or(c.line))
        .rounded(px(2.0))
        .bg(gpui::rgb(f.fill.unwrap_or(0xFFFFFF)))
        .text_color(ink)
        .when(f.bold == Some(true), |d| d.font_weight(FontWeight::BOLD))
        .when(f.italic == Some(true), |d| d.italic())
        .when(f.underline == Some(true), |d| d.underline())
        .when(f.strike == Some(true), |d| d.line_through())
        .child("AaBbCcYyZz")
}

/// A threshold's or a scale point's value as its box shows it.
fn point_text(p: &Cfvo) -> String {
    match p.kind {
        CfvoKind::Formula if !p.value.is_empty() => format!("={}", p.value),
        _ => p.value.clone(),
    }
}

/// The value a point gets when its type is picked.
fn point_default(kind: CfvoKind) -> &'static str {
    match kind {
        CfvoKind::Number => "0",
        CfvoKind::Percent | CfvoKind::Percentile => "50",
        _ => "",
    }
}

/// A point's box, read back: a formula loses its `=`, the rest must be
/// numbers, a percent between 0 and 100.
fn point_read(kind: CfvoKind, text: &str, what: &str) -> Result<String, String> {
    let t = text.trim();
    if !kind.takes_value() {
        return Ok(String::new());
    }
    if let Some(f) = t.strip_prefix('=') {
        aos_core::formula::check(f.trim())?;
        return Ok(f.trim().to_string());
    }
    if kind == CfvoKind::Formula {
        aos_core::formula::check(t)?;
        return Ok(t.to_string());
    }
    match t.parse::<f64>() {
        Ok(n) if matches!(kind, CfvoKind::Percent | CfvoKind::Percentile) && !(0.0..=100.0).contains(&n) => {
            Err(format!("The {what} must be a percent between 0 and 100."))
        }
        Ok(_) => Ok(t.to_string()),
        Err(_) => Err(format!("Enter a number for the {what}.")),
    }
}

fn kind_choices(kinds: &[CfvoKind]) -> Vec<Choice> {
    kinds.iter().map(|k| Choice::new(k.ooxml(), k.label())).collect()
}

// ------------------------------------------------------------ rules

/// The rule types New Formatting Rule offers, as (value, label).
const TYPES: [(&str, &str); 13] = [
    ("cell", "Format only cells that contain: Cell Value"),
    ("text", "Format only cells that contain: Specific Text"),
    ("dates", "Format only cells that contain: Dates Occurring"),
    ("blanks", "Format only cells that contain: Blanks or No Blanks"),
    ("errors", "Format only cells that contain: Errors or No Errors"),
    ("top", "Format only top or bottom ranked values"),
    ("average", "Format only values that are above or below average"),
    ("dup", "Format only unique or duplicate values"),
    ("formula", "Use a formula to determine which cells to format"),
    ("scale2", "Format all cells based on their values: 2-Color Scale"),
    ("scale3", "Format all cells based on their values: 3-Color Scale"),
    ("bar", "Format all cells based on their values: Data Bar"),
    ("icons", "Format all cells based on their values: Icon Sets"),
];

fn type_of(rule: &CfRule) -> &'static str {
    match rule {
        CfRule::CellIs { .. } => "cell",
        CfRule::Text { .. } => "text",
        CfRule::Dates(_) => "dates",
        CfRule::Blanks(_) => "blanks",
        CfRule::Errors(_) => "errors",
        CfRule::Top { .. } => "top",
        CfRule::Average { .. } => "average",
        CfRule::Duplicates { .. } => "dup",
        CfRule::Formula(_) => "formula",
        CfRule::Scale(s) if s.mid.is_some() => "scale3",
        CfRule::Scale(_) => "scale2",
        CfRule::Bar(_) => "bar",
        CfRule::Icons(_) => "icons",
    }
}

fn scale_preset(three: bool) -> ColorScale {
    ColorScale::preset(SCALE_PRESETS.iter().position(|p| p.2.is_some() == three).unwrap_or(0))
}

fn rule_of_type(t: &str) -> CfRule {
    match t {
        "text" => CfRule::Text { op: TextOp::Contains, text: String::new() },
        "dates" => CfRule::Dates(DatePeriod::Yesterday),
        "blanks" => CfRule::Blanks(true),
        "errors" => CfRule::Errors(true),
        "top" => CfRule::Top { bottom: false, percent: false, rank: 10 },
        "average" => CfRule::Average { below: false, equal: false, std_dev: 0 },
        "dup" => CfRule::Duplicates { unique: false },
        "formula" => CfRule::Formula(String::new()),
        "scale2" => CfRule::Scale(scale_preset(false)),
        "scale3" => CfRule::Scale(scale_preset(true)),
        "bar" => CfRule::Bar(Box::new(BarRule::new(BAR_PRESETS[0].1, true))),
        "icons" => CfRule::Icons(IconRule::new(IconStyle::Arrows3)),
        _ => cell_is(Operator::Between),
    }
}

/// The text boxes a rule editor has: the rule's own values in 0 to 4, the
/// cells it applies to in 5.
const FIELDS: usize = 6;
const APPLIES: usize = 5;

/// A rule being written, in New Formatting Rule, a quick rule's dialog or
/// the Rules Manager's Edit Rule.
struct Editor {
    rule: CfRule,
    format: CfFormat,
    stop_if_true: bool,
    ranges: Vec<Range>,
    /// A quick rule's small dialog: no rule type, no Applies to.
    quick: Option<usize>,
    /// The rule being edited in the Rules Manager's list, None for a new one.
    replaces: Option<usize>,
    error: Option<String>,
}

impl Editor {
    fn new(rule: CfRule, ranges: Vec<Range>, quick: Option<usize>) -> Self {
        let format = if rule.is_graphic() { CfFormat::default() } else { rules::presets()[0].1.clone() };
        Editor { rule, format, stop_if_true: false, ranges, quick, replaces: None, error: None }
    }

    fn of(cf: &ConditionalFormat, replaces: Option<usize>) -> Self {
        Editor {
            rule: cf.rule.clone(),
            format: cf.format.clone(),
            stop_if_true: cf.stop_if_true,
            ranges: cf.ranges.clone(),
            quick: None,
            replaces,
            error: None,
        }
    }

    /// What each text box holds for this rule.
    fn texts(&self) -> Vec<(usize, String)> {
        let mut out = match &self.rule {
            CfRule::CellIs { a, b, .. } => vec![(0, rules::shown_operand(a)), (1, rules::shown_operand(b))],
            CfRule::Text { text, .. } => vec![(0, text.clone())],
            CfRule::Top { rank, .. } => vec![(0, rank.to_string())],
            CfRule::Formula(f) => vec![(0, if f.is_empty() { String::new() } else { format!("={f}") })],
            CfRule::Scale(s) => vec![
                (0, point_text(&s.min.0)),
                (1, s.mid.as_ref().map(|m| point_text(&m.0)).unwrap_or_default()),
                (2, point_text(&s.max.0)),
            ],
            CfRule::Bar(b) => vec![(0, point_text(&b.min)), (1, point_text(&b.max))],
            CfRule::Icons(i) => i.thresholds.iter().enumerate().map(|(j, t)| (j, point_text(&t.point))).collect(),
            _ => Vec::new(),
        };
        out.push((APPLIES, rules::ranges_text(&self.ranges)));
        out
    }

    /// The text boxes on screen, in the order Tab visits them.
    fn shown(&self) -> Vec<usize> {
        let mut out = match &self.rule {
            CfRule::CellIs { op, .. } if op.two() => vec![0, 1],
            CfRule::CellIs { .. } | CfRule::Text { .. } | CfRule::Top { .. } | CfRule::Formula(_) => vec![0],
            CfRule::Scale(s) => [(0, s.min.0.kind), (2, s.max.0.kind)]
                .into_iter()
                .chain(s.mid.as_ref().map(|m| (1, m.0.kind)))
                .filter(|(_, k)| k.takes_value())
                .map(|(i, _)| i)
                .collect(),
            CfRule::Bar(b) => [(0, b.min.kind), (1, b.max.kind)].into_iter().filter(|(_, k)| k.takes_value()).map(|(i, _)| i).collect(),
            CfRule::Icons(i) => (0..i.thresholds.len()).rev().collect(),
            _ => Vec::new(),
        };
        out.sort_unstable();
        if self.quick.is_none() {
            out.push(APPLIES);
        }
        out
    }

    /// The rule as the boxes say, or what is wrong with them.
    fn finish(&mut self, t: &[String]) -> Result<ConditionalFormat, String> {
        match &mut self.rule {
            CfRule::CellIs { op, a, b } => {
                if t[0].trim().is_empty() || (op.two() && t[1].trim().is_empty()) {
                    return Err("Enter a value to compare the cells with.".into());
                }
                for typed in [&t[0], &t[1]] {
                    if let Some(f) = typed.trim().strip_prefix('=') {
                        aos_core::formula::check(f.trim())?;
                    }
                }
                *a = rules::operand_formula(&t[0]);
                *b = if op.two() { rules::operand_formula(&t[1]) } else { String::new() };
            }
            CfRule::Text { text, .. } => *text = t[0].clone(),
            CfRule::Top { percent, rank, .. } => {
                let most = if *percent { 100 } else { 1000 };
                *rank = match t[0].trim().parse::<u32>() {
                    Ok(n) if (1..=most).contains(&n) => n,
                    _ => return Err(format!("Enter a whole number between 1 and {most}.")),
                };
            }
            CfRule::Formula(f) => {
                let typed = t[0].trim();
                let typed = typed.strip_prefix('=').unwrap_or(typed).trim();
                if typed.is_empty() {
                    return Err("Enter a formula.".into());
                }
                aos_core::formula::check(typed)?;
                *f = typed.to_string();
            }
            CfRule::Scale(s) => {
                s.min.0.value = point_read(s.min.0.kind, &t[0], "minimum")?;
                if let Some(m) = &mut s.mid {
                    m.0.value = point_read(m.0.kind, &t[1], "midpoint")?;
                }
                s.max.0.value = point_read(s.max.0.kind, &t[2], "maximum")?;
            }
            CfRule::Bar(b) => {
                b.min.value = point_read(b.min.kind, &t[0], "minimum")?;
                b.max.value = point_read(b.max.kind, &t[1], "maximum")?;
            }
            CfRule::Icons(i) => {
                for (j, th) in i.thresholds.iter_mut().enumerate() {
                    th.point.value = point_read(th.point.kind, &t[j], "icon's value")?;
                }
            }
            _ => {}
        }
        if self.quick.is_none() {
            self.ranges = rules::parse_ranges(&t[APPLIES])
                .filter(|r| !r.is_empty())
                .ok_or("Enter the cells the rule applies to, such as =$A$1:$A$10.")?;
        }
        let mut cf = ConditionalFormat::new(self.ranges.clone(), self.rule.clone(), self.format.clone());
        if cf.rule.is_graphic() {
            cf.format = CfFormat::default();
        }
        cf.stop_if_true = self.stop_if_true;
        Ok(cf)
    }
}

/// Conditional formatting's dialogs: the Rules Manager, and over it or on
/// its own, a rule editor.
struct RulesPanel {
    sheet: usize,
    fields: Vec<Entity<TextInput>>,
    manager: Option<Manager>,
    editor: Option<Editor>,
    /// Text to put into boxes on the next draw, after a change that gave
    /// the rule new values.
    reload: Vec<(usize, String)>,
}

/// The Rules Manager's working copy of the sheet's rules.
struct Manager {
    rules: Vec<ConditionalFormat>,
    selection: Vec<Range>,
    whole_sheet: bool,
    chosen: Option<usize>,
}

impl Manager {
    /// The rules the list shows: those over the selection, or all of them.
    fn shown(&self) -> Vec<usize> {
        (0..self.rules.len())
            .filter(|&i| self.whole_sheet || self.rules[i].ranges.iter().any(|r| self.selection.iter().any(|s| r.intersects(s))))
            .collect()
    }
}

fn build_rules(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (sheet, ranges, rules_now, active_text) = {
        let s = host.shared().state.read(cx);
        let text = s.book.input_text(s.sheet, s.active());
        (s.sheet, s.ranges(), s.book.sheet(s.sheet).rules.conditional.clone(), text)
    };
    let (manager, editor) = match arg {
        MANAGE => (Some(Manager { rules: rules_now, selection: ranges, whole_sheet: false, chosen: None }), None),
        n if n >= QUICK_BASE && n - QUICK_BASE < QUICK.len() => {
            let i = n - QUICK_BASE;
            let q = &QUICK[i];
            (None, Some(Editor::new((q.rule)(), ranges, (!q.full).then_some(i))))
        }
        _ => (None, Some(Editor::new(cell_is(Operator::Between), ranges, None))),
    };
    let mut texts = vec![String::new(); FIELDS];
    if let Some(e) = &editor {
        for (i, t) in e.texts() {
            texts[i] = t;
        }
        // Excel starts a value rule from the active cell's value.
        if matches!(e.rule, CfRule::CellIs { .. } | CfRule::Text { .. }) && !active_text.starts_with('=') {
            texts[0] = active_text;
        }
    }
    let fields = texts.into_iter().map(|t| host.input("", t, window, cx)).collect();
    Box::new(RulesPanel { sheet, fields, manager, editor, reload: Vec::new() })
}

/// A callback that changes the rule being written.
fn edit(
    cx: &mut Context<DialogHost>,
    change: impl Fn(&mut Editor, &str, &mut Vec<(usize, String)>) + 'static,
) -> impl Fn(&str, &mut Window, &mut App) + 'static {
    panel_change(cx, move |p: &mut RulesPanel, value| {
        if let Some(e) = p.editor.as_mut() {
            change(e, value, &mut p.reload);
        }
    })
}

/// A callback that changes the Rules Manager's list.
fn manage(cx: &mut Context<DialogHost>, change: impl Fn(&mut RulesPanel, &str) + 'static) -> impl Fn(&str, &mut Window, &mut App) + 'static {
    panel_change(cx, change)
}

/// Move Up (true) or Move Down: the chosen rule swaps with its neighbour in
/// the list as shown.
fn mover(cx: &mut Context<DialogHost>, up: bool) -> impl Fn(&str, &mut Window, &mut App) + 'static {
    manage(cx, move |p, _| {
        let Some(m) = p.manager.as_mut() else { return };
        let shown = m.shown();
        let Some(i) = m.chosen else { return };
        let Some(at) = shown.iter().position(|&s| s == i) else { return };
        let other = if up { at.checked_sub(1) } else { (at + 1 < shown.len()).then_some(at + 1) };
        if let Some(other) = other.map(|o| shown[o]) {
            m.rules.swap(i, other);
            m.chosen = Some(other);
        }
    })
}

impl RulesPanel {
    fn field(&self, i: usize) -> Div {
        grow(self.fields[i].clone())
    }

    fn open_editor(&mut self, editor: Editor) {
        self.reload = editor.texts();
        self.editor = Some(editor);
    }

    /// The part of the editor that depends on the rule's type.
    fn rule_body(&self, e: &Editor, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let body = div().flex().flex_col();
        match &e.rule {
            CfRule::CellIs { op, .. } => {
                let ops = Operator::ALL.iter().map(|o| Choice::new(o.ooxml(), o.label())).collect();
                let pick = edit(cx, |e, v, _| {
                    if let (CfRule::CellIs { op, .. }, Some(new)) = (&mut e.rule, Operator::from_ooxml(v)) {
                        *op = new;
                    }
                });
                let mut row = div().flex().items_center().gap(px(8.0)).mb(px(11.0));
                if e.quick.is_none() {
                    row = row.child(Select::new("cf-op", op.ooxml(), ops).width(170.0).on_change(pick));
                }
                row = row.child(self.field(0));
                if op.two() {
                    row = row.child("and").child(self.field(1));
                }
                body.child(row)
            }
            CfRule::Text { op, .. } => {
                let ops = TextOp::ALL.iter().map(|o| Choice::new(o.ooxml(), o.label())).collect();
                let pick = edit(cx, |e, v, _| {
                    if let (CfRule::Text { op, .. }, Some(new)) = (&mut e.rule, TextOp::from_ooxml(v)) {
                        *op = new;
                    }
                });
                let mut row = div().flex().items_center().gap(px(8.0)).mb(px(11.0));
                if e.quick.is_none() {
                    row = row.child(Select::new("cf-text-op", op.ooxml(), ops).width(170.0).on_change(pick));
                }
                body.child(row.child(self.field(0)))
            }
            CfRule::Dates(p) => {
                let periods = DatePeriod::ALL.iter().map(|d| Choice::new(d.ooxml(), d.label())).collect();
                let pick = edit(cx, |e, v, _| {
                    if let Some(p) = DatePeriod::from_ooxml(v) {
                        e.rule = CfRule::Dates(p);
                    }
                });
                body.child(form_row("Date occurring", c).child(Select::new("cf-dates", p.ooxml(), periods).on_change(pick)))
            }
            CfRule::Blanks(on) | CfRule::Errors(on) => {
                let blanks = matches!(e.rule, CfRule::Blanks(_));
                let (yes, no) = if blanks { ("Blanks", "No Blanks") } else { ("Errors", "No Errors") };
                let pick = edit(cx, move |e, v, _| {
                    let on = v == "yes";
                    e.rule = if blanks { CfRule::Blanks(on) } else { CfRule::Errors(on) };
                });
                body.child(
                    form_row("Cells with", c).child(
                        Select::new("cf-blanks", if *on { "yes" } else { "no" }, vec![Choice::new("yes", yes), Choice::new("no", no)])
                            .on_change(pick),
                    ),
                )
            }
            CfRule::Duplicates { unique } => {
                let pick = edit(cx, |e, v, _| e.rule = CfRule::Duplicates { unique: v == "unique" });
                body.child(
                    form_row("Format all", c).child(
                        Select::new(
                            "cf-dup",
                            if *unique { "unique" } else { "dup" },
                            vec![Choice::new("dup", "Duplicate"), Choice::new("unique", "Unique")],
                        )
                        .on_change(pick),
                    ),
                )
            }
            CfRule::Top { bottom, percent, .. } => {
                let side = edit(cx, |e, v, _| {
                    if let CfRule::Top { bottom, .. } = &mut e.rule {
                        *bottom = v == "bottom";
                    }
                });
                let pct = edit(cx, |e, v, _| {
                    if let CfRule::Top { percent, .. } = &mut e.rule {
                        *percent = !v.is_empty();
                    }
                });
                let mut row = div().flex().items_center().gap(px(8.0)).mb(px(11.0));
                if e.quick.is_none() {
                    row = row.child(
                        Select::new(
                            "cf-top",
                            if *bottom { "bottom" } else { "top" },
                            vec![Choice::new("top", "Top"), Choice::new("bottom", "Bottom")],
                        )
                        .width(110.0)
                        .on_change(side),
                    );
                }
                row = row.child(self.field(0));
                body.child(row).child(checkbox("cf-top-pct", "% of the selected range", *percent, pct))
            }
            CfRule::Average { below, equal, std_dev } => {
                const CHOICES: [(&str, &str); 10] = [
                    ("a-0", "above"),
                    ("b-0", "below"),
                    ("ae0", "equal or above"),
                    ("be0", "equal or below"),
                    ("a-1", "1 std dev above"),
                    ("b-1", "1 std dev below"),
                    ("a-2", "2 std dev above"),
                    ("b-2", "2 std dev below"),
                    ("a-3", "3 std dev above"),
                    ("b-3", "3 std dev below"),
                ];
                let value = format!(
                    "{}{}{}",
                    if *below { "b" } else { "a" },
                    if *equal && *std_dev == 0 { "e" } else { "-" },
                    std_dev
                );
                let pick = edit(cx, |e, v, _| {
                    let b = v.as_bytes();
                    if b.len() == 3 {
                        e.rule = CfRule::Average { below: b[0] == b'b', equal: b[1] == b'e', std_dev: u32::from(b[2] - b'0') };
                    }
                });
                if e.quick.is_some() {
                    return body;
                }
                body.child(
                    form_row("Format values that are", c).child(
                        Select::new("cf-average", value, CHOICES.iter().map(|(v, l)| Choice::new(*v, *l)).collect())
                            .on_change(pick),
                    ),
                )
            }
            CfRule::Formula(_) => body.child(form_row("Format values where this formula is true", c).child(self.field(0))),
            CfRule::Scale(s) => self.scale_body(s, body, cx),
            CfRule::Bar(b) => self.bar_body(b, body, cx),
            CfRule::Icons(i) => self.icon_body(i, body, cx),
        }
    }

    fn scale_body(&self, s: &ColorScale, body: Div, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let presets: Vec<Choice> = std::iter::once(Choice::new("custom", "Custom"))
            .chain(SCALE_PRESETS.iter().enumerate().map(|(i, p)| Choice::new(i.to_string(), p.0)))
            .collect();
        let current = SCALE_PRESETS
            .iter()
            .position(|p| p.1 == s.min.1 && p.2 == s.mid.as_ref().map(|m| m.1) && p.3 == s.max.1)
            .map(|i| i.to_string())
            .unwrap_or_else(|| "custom".into());
        let preset = edit(cx, |e, v, reload| {
            let (Ok(i), CfRule::Scale(s)) = (v.parse::<usize>(), &mut e.rule) else { return };
            let (_, lo, mid, hi) = SCALE_PRESETS[i];
            s.min.1 = lo;
            s.max.1 = hi;
            match (mid, &mut s.mid) {
                (Some(m), Some(point)) => point.1 = m,
                (Some(m), None) => {
                    s.mid = Some((Cfvo::new(CfvoKind::Percentile, "50"), m));
                    reload.push((1, "50".into()));
                }
                (None, _) => s.mid = None,
            }
        });
        let mut body = body.child(form_row("Preset", c).child(Select::new("cf-scale-preset", current, presets).on_change(preset)));
        let ends = [CfvoKind::Number, CfvoKind::Percent, CfvoKind::Formula, CfvoKind::Percentile];
        let rows = [(0, "Minimum", Some(&s.min)), (1, "Midpoint", s.mid.as_ref()), (2, "Maximum", Some(&s.max))];
        for (slot, label, point) in rows {
            let Some((p, colour)) = point else { continue };
            let kinds: Vec<CfvoKind> = match slot {
                0 => std::iter::once(CfvoKind::Min).chain(ends).collect(),
                2 => std::iter::once(CfvoKind::Max).chain(ends).collect(),
                _ => ends.to_vec(),
            };
            let kind = edit(cx, move |e, v, reload| {
                let (Some(k), CfRule::Scale(s)) = (CfvoKind::from_ooxml(v), &mut e.rule) else { return };
                let point = match slot {
                    0 => Some(&mut s.min),
                    1 => s.mid.as_mut(),
                    _ => Some(&mut s.max),
                };
                if let Some(point) = point {
                    point.0 = Cfvo::new(k, point_default(k));
                    reload.push((slot, point_default(k).into()));
                }
            });
            let paint = edit(cx, move |e, v, _| {
                let (Some(rgb), CfRule::Scale(s)) = (colour_parse(v), &mut e.rule) else { return };
                match slot {
                    0 => s.min.1 = rgb,
                    1 => {
                        if let Some(m) = &mut s.mid {
                            m.1 = rgb;
                        }
                    }
                    _ => s.max.1 = rgb,
                }
            });
            let ids = [("cf-scale-kind-0", "cf-scale-colour-0"), ("cf-scale-kind-1", "cf-scale-colour-1"), ("cf-scale-kind-2", "cf-scale-colour-2")];
            let (kind_id, colour_id) = ids[slot];
            body = body.child(
                form_row(label, c)
                    .child(Select::new(kind_id, p.kind.ooxml(), kind_choices(&kinds)).width(150.0).on_change(kind))
                    .when(p.kind.takes_value(), |r| r.child(self.field(slot)))
                    .child(swatch(Some(*colour), c))
                    .child(Select::new(colour_id, colour_value(Some(*colour)), colour_choices(Some(*colour), None)).width(150.0).on_change(paint)),
            );
        }
        body
    }

    fn bar_body(&self, b: &BarRule, body: Div, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let ends = [CfvoKind::Number, CfvoKind::Percent, CfvoKind::Formula, CfvoKind::Percentile];
        let mut body = body;
        for (slot, label, p) in [(0, "Minimum", &b.min), (1, "Maximum", &b.max)] {
            let kinds: Vec<CfvoKind> = if slot == 0 { vec![CfvoKind::AutoMin, CfvoKind::Min] } else { vec![CfvoKind::AutoMax, CfvoKind::Max] }
                .into_iter()
                .chain(ends)
                .collect();
            let kind = edit(cx, move |e, v, reload| {
                let (Some(k), CfRule::Bar(b)) = (CfvoKind::from_ooxml(v), &mut e.rule) else { return };
                let p = if slot == 0 { &mut b.min } else { &mut b.max };
                *p = Cfvo::new(k, point_default(k));
                reload.push((slot, point_default(k).into()));
            });
            body = body.child(
                form_row(label, c)
                    .child(Select::new(if slot == 0 { "cf-bar-min" } else { "cf-bar-max" }, p.kind.ooxml(), kind_choices(&kinds)).width(170.0).on_change(kind))
                    .when(p.kind.takes_value(), |r| r.child(self.field(slot))),
            );
        }
        let preset = edit(cx, |e, v, _| {
            if let (Ok(i), CfRule::Bar(b)) = (v.parse::<usize>(), &mut e.rule) {
                let gradient = b.gradient;
                let (min, max, bar_only) = (b.min.clone(), b.max.clone(), b.bar_only);
                **b = BarRule::new(BAR_PRESETS[i].1, gradient);
                (b.min, b.max, b.bar_only) = (min, max, bar_only);
            }
        });
        let presets = std::iter::once(Choice::new("custom", "Custom"))
            .chain(BAR_PRESETS.iter().enumerate().map(|(i, p)| Choice::new(i.to_string(), p.0)))
            .collect();
        let current = BAR_PRESETS.iter().position(|p| p.1 == b.color).map(|i| i.to_string()).unwrap_or_else(|| "custom".into());
        let fill = edit(cx, |e, v, _| {
            if let CfRule::Bar(b) = &mut e.rule {
                b.gradient = v == "gradient";
            }
        });
        let colour = edit(cx, |e, v, _| {
            if let (Some(rgb), CfRule::Bar(b)) = (colour_parse(v), &mut e.rule) {
                b.color = rgb;
            }
        });
        let border = edit(cx, |e, v, _| {
            if let CfRule::Bar(b) = &mut e.rule {
                b.border = colour_parse(v);
            }
        });
        let negative = edit(cx, |e, v, _| {
            if let (Some(rgb), CfRule::Bar(b)) = (colour_parse(v), &mut e.rule) {
                b.negative = rgb;
            }
        });
        let negative_border = edit(cx, |e, v, _| {
            if let CfRule::Bar(b) = &mut e.rule {
                b.negative_border = colour_parse(v);
            }
        });
        let axis = edit(cx, |e, v, _| {
            if let CfRule::Bar(b) = &mut e.rule {
                b.axis = match v {
                    "middle" => BarAxis::Middle,
                    "none" => BarAxis::None,
                    _ => BarAxis::Automatic,
                };
            }
        });
        let axis_colour = edit(cx, |e, v, _| {
            if let (Some(rgb), CfRule::Bar(b)) = (colour_parse(v), &mut e.rule) {
                b.axis_color = rgb;
            }
        });
        let direction = edit(cx, |e, v, _| {
            if let CfRule::Bar(b) = &mut e.rule {
                b.direction = match v {
                    "ltr" => BarDirection::LeftToRight,
                    "rtl" => BarDirection::RightToLeft,
                    _ => BarDirection::Context,
                };
            }
        });
        let bar_only = edit(cx, |e, v, _| {
            if let CfRule::Bar(b) = &mut e.rule {
                b.bar_only = !v.is_empty();
            }
        });
        let axis_value = match b.axis {
            BarAxis::Automatic => "auto",
            BarAxis::Middle => "middle",
            BarAxis::None => "none",
        };
        let direction_value = match b.direction {
            BarDirection::Context => "context",
            BarDirection::LeftToRight => "ltr",
            BarDirection::RightToLeft => "rtl",
        };
        body.child(form_row("Preset", c).child(Select::new("cf-bar-preset", current, presets).on_change(preset)))
            .child(
                form_row("Fill", c).child(
                    Select::new(
                        "cf-bar-fill",
                        if b.gradient { "gradient" } else { "solid" },
                        vec![Choice::new("gradient", "Gradient Fill"), Choice::new("solid", "Solid Fill")],
                    )
                    .on_change(fill),
                ),
            )
            .child(colour_row("Bar color", "cf-bar-colour", Some(b.color), None, colour, c))
            .child(colour_row("Border", "cf-bar-border", b.border, Some("No Border"), border, c))
            .child(colour_row("Negative fill", "cf-bar-negative", Some(b.negative), None, negative, c))
            .child(colour_row("Negative border", "cf-bar-negative-border", b.negative_border, Some("No Border"), negative_border, c))
            .child(
                form_row("Axis", c).child(
                    Select::new(
                        "cf-bar-axis",
                        axis_value,
                        vec![
                            Choice::new("auto", "Automatic"),
                            Choice::new("middle", "Cell midpoint"),
                            Choice::new("none", "None (negative bars in the positive direction)"),
                        ],
                    )
                    .on_change(axis),
                ),
            )
            .child(colour_row("Axis color", "cf-bar-axis-colour", Some(b.axis_color), None, axis_colour, c))
            .child(
                form_row("Bar direction", c).child(
                    Select::new(
                        "cf-bar-direction",
                        direction_value,
                        vec![Choice::new("context", "Context"), Choice::new("ltr", "Left-to-Right"), Choice::new("rtl", "Right-to-Left")],
                    )
                    .on_change(direction),
                ),
            )
            .child(checkbox("cf-bar-only", "Show Bar Only", b.bar_only, bar_only))
    }

    fn icon_body(&self, i: &IconRule, body: Div, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let styles = IconStyle::ALL.iter().map(|s| Choice::new(s.ooxml(), s.label())).collect();
        let style = edit(cx, |e, v, reload| {
            let Some(style) = IconStyle::from_ooxml(v) else { return };
            let CfRule::Icons(i) = &mut e.rule else { return };
            let (reverse, icon_only) = (i.reverse, i.icon_only);
            *i = IconRule { reverse, icon_only, ..IconRule::new(style) };
            reload.extend(i.thresholds.iter().enumerate().map(|(j, t)| (j, point_text(&t.point))));
        });
        let reverse = edit(cx, |e, v, _| {
            if let CfRule::Icons(i) = &mut e.rule {
                i.reverse = !v.is_empty();
            }
        });
        let icon_only = edit(cx, |e, v, _| {
            if let CfRule::Icons(i) = &mut e.rule {
                i.icon_only = !v.is_empty();
            }
        });
        let mut body = body
            .child(form_row("Icon Style", c).child(Select::new("cf-icon-style", i.style.ooxml(), styles).on_change(style)))
            .child(div().flex().gap(px(16.0)).mb(px(11.0)).child(checkbox("cf-icon-reverse", "Reverse Icon Order", i.reverse, reverse)).child(checkbox(
                "cf-icon-only",
                "Show Icon Only",
                i.icon_only,
                icon_only,
            )));
        let n = i.style.count();
        let colour_of = |k: usize| i.style.colour(if i.reverse { n - 1 - k } else { k });
        let ids = [("cf-icon-op-0", "cf-icon-kind-0"), ("cf-icon-op-1", "cf-icon-kind-1"), ("cf-icon-op-2", "cf-icon-kind-2"), ("cf-icon-op-3", "cf-icon-kind-3")];
        // Excel lists the icons from the highest values down.
        for (j, t) in i.thresholds.iter().enumerate().rev() {
            let op = edit(cx, move |e, v, _| {
                if let CfRule::Icons(i) = &mut e.rule
                    && let Some(t) = i.thresholds.get_mut(j)
                {
                    t.gte = v == "gte";
                }
            });
            let kind = edit(cx, move |e, v, reload| {
                if let (Some(k), CfRule::Icons(i)) = (CfvoKind::from_ooxml(v), &mut e.rule)
                    && let Some(t) = i.thresholds.get_mut(j)
                {
                    t.point = Cfvo::new(k, point_default(k));
                    reload.push((j, point_default(k).into()));
                }
            });
            let (op_id, kind_id) = ids[j.min(3)];
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .mb(px(8.0))
                    .child(swatch(Some(colour_of(j + 1)), c).rounded_full())
                    .child(div().w(px(90.0)).text_color(c.ink_soft).child("when value is"))
                    .child(
                        Select::new(op_id, if t.gte { "gte" } else { "gt" }, vec![Choice::new("gte", ">="), Choice::new("gt", ">")])
                            .width(64.0)
                            .on_change(op),
                    )
                    .child(self.field(j))
                    .child(
                        Select::new(
                            kind_id,
                            t.point.kind.ooxml(),
                            kind_choices(&[CfvoKind::Number, CfvoKind::Percent, CfvoKind::Formula, CfvoKind::Percentile]),
                        )
                        .width(120.0)
                        .on_change(kind),
                    ),
            );
        }
        body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .mb(px(8.0))
                .child(swatch(Some(colour_of(0)), c).rounded_full())
                .child(div().text_color(c.ink_soft).child("for the values below")),
        )
    }

    /// What a rule that holds does to its cells: a quick format, or one
    /// built from fill, font colour and font style.
    fn format_body(&self, e: &Editor, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let f = &e.format;
        let presets = rules::presets();
        let current = presets.iter().position(|(_, p)| p == f).map(|i| i.to_string()).unwrap_or_else(|| "custom".into());
        let choices = presets
            .iter()
            .enumerate()
            .map(|(i, (name, _))| Choice::new(i.to_string(), *name))
            .chain(std::iter::once(Choice::new("custom", "Custom Format")))
            .collect();
        let preset = edit(cx, |e, v, _| {
            if let Ok(i) = v.parse::<usize>()
                && let Some((_, f)) = rules::presets().into_iter().nth(i)
            {
                e.format = f;
            }
        });
        let fill = edit(cx, |e, v, _| e.format.fill = colour_parse(v));
        let ink = edit(cx, |e, v, _| e.format.color = colour_parse(v));
        let border = edit(cx, |e, v, _| e.format.border = colour_parse(v));
        let flag = |on: Option<bool>| on == Some(true);
        let bold = edit(cx, |e, v, _| e.format.bold = (!v.is_empty()).then_some(true));
        let italic = edit(cx, |e, v, _| e.format.italic = (!v.is_empty()).then_some(true));
        let underline = edit(cx, |e, v, _| e.format.underline = (!v.is_empty()).then_some(true));
        let strike = edit(cx, |e, v, _| e.format.strike = (!v.is_empty()).then_some(true));
        div()
            .flex()
            .flex_col()
            .mt(px(6.0))
            .pt(px(10.0))
            .border_t_1()
            .border_color(c.line_soft)
            .child(form_row(if e.quick.is_some() { "with" } else { "Format" }, c).child(Select::new("cf-format", current, choices).on_change(preset)))
            .child(colour_row("Fill", "cf-fill", f.fill, Some("No Color"), fill, c))
            .child(colour_row("Font color", "cf-ink", f.color, Some("Automatic"), ink, c))
            .child(colour_row("Border", "cf-border", f.border, Some("No Border"), border, c))
            .child(
                div()
                    .flex()
                    .gap(px(14.0))
                    .mb(px(11.0))
                    .child(checkbox("cf-bold", "Bold", flag(f.bold), bold))
                    .child(checkbox("cf-italic", "Italic", flag(f.italic), italic))
                    .child(checkbox("cf-underline", "Underline", flag(f.underline), underline))
                    .child(checkbox("cf-strike", "Strikethrough", flag(f.strike), strike)),
            )
            .child(form_row("Preview", c).child(preview(f, c)))
    }

    fn editor_shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let Some(e) = self.editor.as_ref() else { return Shape::new("", 400.0, div()) };
        let mut body = div().flex().flex_col();
        let title = match e.quick {
            Some(i) => {
                body = body.child(div().mb(px(10.0)).child(QUICK[i].prompt));
                QUICK[i].title
            }
            None if e.replaces.is_some() => "Edit Formatting Rule",
            None => {
                let pick = edit(cx, |e, v, reload| {
                    e.rule = rule_of_type(v);
                    *reload = e.texts();
                });
                body = body.child(
                    form_row("Rule type", c).child(
                        Select::new("cf-type", type_of(&e.rule), TYPES.iter().map(|(v, l)| Choice::new(*v, *l)).collect())
                            .on_change(pick),
                    ),
                );
                "New Formatting Rule"
            }
        };
        if e.quick.is_none() && e.replaces.is_some() {
            body = body.child(form_row("Rule type", c).child(div().text_color(c.ink_soft).child(
                TYPES.iter().find(|(v, _)| *v == type_of(&e.rule)).map(|(_, l)| *l).unwrap_or_default(),
            )));
        }
        body = body.child(self.rule_body(e, cx));
        if !e.rule.is_graphic() {
            body = body.child(self.format_body(e, cx));
        }
        if e.quick.is_none() {
            let stop = edit(cx, |e, v, _| e.stop_if_true = !v.is_empty());
            body = body
                .child(form_row("Applies to", c).child(self.field(APPLIES)))
                .child(checkbox("cf-stop", "Stop If True", e.stop_if_true, stop));
        }
        if let Some(why) = &e.error {
            body = body.child(problem(why.clone(), c));
        }
        let shape = Shape::new(title, 620.0, body);
        if self.manager.is_some() {
            let back = manage(cx, |p, _| p.editor = None);
            shape.foot(button("cf-back", "Cancel", true, back)).foot(host.ok_button("OK", cx))
        } else {
            shape.foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
        }
    }

    fn manager_shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let Some(m) = self.manager.as_ref() else { return Shape::new("", 400.0, div()) };
        let shown = m.shown();
        let chosen = m.chosen.filter(|i| shown.contains(i));
        let scope = manage(cx, |p, v| {
            if let Some(m) = p.manager.as_mut() {
                m.whole_sheet = v == "sheet";
            }
        });
        let new = manage(cx, |p, _| {
            let Some(m) = p.manager.as_ref() else { return };
            let ranges = m.selection.clone();
            p.open_editor(Editor::new(cell_is(Operator::Between), ranges, None));
        });
        let edit_rule = manage(cx, |p, _| {
            let Some(m) = p.manager.as_ref() else { return };
            if let Some(i) = m.chosen
                && let Some(cf) = m.rules.get(i)
            {
                let editor = Editor::of(cf, Some(i));
                p.open_editor(editor);
            }
        });
        let delete = manage(cx, |p, _| {
            if let Some(m) = p.manager.as_mut()
                && let Some(i) = m.chosen
                && i < m.rules.len()
            {
                m.rules.remove(i);
                m.chosen = (!m.rules.is_empty()).then(|| i.min(m.rules.len() - 1));
            }
        });
        let duplicate = manage(cx, |p, _| {
            if let Some(m) = p.manager.as_mut()
                && let Some(i) = m.chosen
                && let Some(cf) = m.rules.get(i).cloned()
            {
                m.rules.insert(i, cf);
            }
        });
        let (up, down) = (mover(cx, true), mover(cx, false));
        let can_up = chosen.is_some_and(|i| shown.first() != Some(&i));
        let can_down = chosen.is_some_and(|i| shown.last() != Some(&i));
        let tools = div()
            .flex()
            .gap(px(6.0))
            .mb(px(8.0))
            .child(button("cf-new", "New Rule...", true, new))
            .child(button("cf-edit", "Edit Rule...", chosen.is_some(), edit_rule))
            .child(button("cf-delete", "Delete Rule", chosen.is_some(), delete))
            .child(button("cf-duplicate", "Duplicate Rule", chosen.is_some(), duplicate))
            .child(Button::icon_only("cf-up", "sort-asc").tooltip("Move Up").disabled(!can_up).on_click(move |_, w, cx| up("", w, cx)))
            .child(Button::icon_only("cf-down", "sort-desc").tooltip("Move Down").disabled(!can_down).on_click(move |_, w, cx| down("", w, cx)));
        let header = div()
            .flex()
            .gap(px(8.0))
            .px(px(6.0))
            .py(px(4.0))
            .text_color(c.ink_soft)
            .border_b_1()
            .border_color(c.line)
            .child(div().w(px(230.0)).child("Rule (applied in order shown)"))
            .child(div().w(px(130.0)).child("Format"))
            .child(div().flex_1().child("Applies to"))
            .child(div().w(px(80.0)).child("Stop If True"));
        let mut list = div().flex().flex_col().h(px(240.0)).overflow_hidden().border_1().border_color(c.line).rounded(px(3.0)).child(header);
        for &i in &shown {
            let cf = &m.rules[i];
            let pick = manage(cx, move |p, _| {
                if let Some(m) = p.manager.as_mut() {
                    m.chosen = Some(i);
                }
            });
            let stop = manage(cx, move |p, _| {
                if let Some(m) = p.manager.as_mut()
                    && let Some(cf) = m.rules.get_mut(i)
                {
                    cf.stop_if_true = !cf.stop_if_true;
                }
            });
            let format = match &cf.rule {
                CfRule::Scale(s) => div()
                    .flex_1()
                    .flex()
                    .h(px(20.0))
                    .child(swatch(Some(s.min.1), c).flex_1())
                    .when_some(s.mid.as_ref(), |d, m| d.child(swatch(Some(m.1), c).flex_1()))
                    .child(swatch(Some(s.max.1), c).flex_1()),
                CfRule::Bar(b) => div().flex_1().h(px(20.0)).child(swatch(Some(b.color), c).w(px(80.0)).h(px(18.0))),
                CfRule::Icons(ic) => div()
                    .flex()
                    .gap(px(3.0))
                    .children((0..ic.style.count()).map(|k| swatch(Some(ic.style.colour(k)), c).rounded_full())),
                _ => preview(&cf.format, c),
            };
            let applies = rules::ranges_text(&cf.ranges);
            list = list.child(
                div()
                    .id(("cf-rule", i))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .cursor_pointer()
                    .when(chosen == Some(i), |d| d.bg(c.selection))
                    .hover(move |s| s.bg(c.hover))
                    .on_click(move |_, w, cx| pick("", w, cx))
                    .child(div().w(px(230.0)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(cf.rule.describe()))
                    .child(div().w(px(130.0)).flex().child(format))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(applies))
                    .child(
                        div()
                            .w(px(80.0))
                            .child(Checkbox::new(("cf-stop", i), cf.stop_if_true).on_toggle(move |_, w, cx| stop("", w, cx))),
                    ),
            );
        }
        if shown.is_empty() {
            list = list.child(div().p(px(10.0)).text_color(c.ink_faint).child("No rules."));
        }
        let body = div()
            .flex()
            .flex_col()
            .child(
                form_row("Show formatting rules for", c).child(
                    Select::new(
                        "cf-scope",
                        if m.whole_sheet { "sheet" } else { "selection" },
                        vec![Choice::new("selection", "Current Selection"), Choice::new("sheet", "This Worksheet")],
                    )
                    .on_change(scope),
                ),
            )
            .child(tools)
            .child(list)
            .child(hint("Rules higher in the list are applied first. Stop If True ends the list for a cell its rule formats.", c));
        Shape::new("Conditional Formatting Rules Manager", 760.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }
}

impl Panel for RulesPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        for (i, text) in std::mem::take(&mut self.reload) {
            if let Some(field) = self.fields.get(i) {
                field.update(cx, |f, cx| f.set_text(text, cx));
            }
        }
        if self.editor.is_some() { self.editor_shape(host, cx) } else { self.manager_shape(host, cx) }
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let sheet = self.sheet;
        if let Some(e) = self.editor.as_mut() {
            let texts: Vec<String> = self.fields.iter().map(|f| f.read(cx).text().to_string()).collect();
            let finished = e.finish(&texts);
            let cf = match finished {
                Ok(cf) => cf,
                Err(why) => {
                    e.error = Some(why);
                    shared.state.update(cx, |_, cx| cx.notify());
                    return false;
                }
            };
            let replaces = e.replaces;
            let Some(m) = self.manager.as_mut() else {
                shared.state.edit(cx, |s| s.apply(|b| b.add_conditional_format(sheet, cf)));
                return true;
            };
            match replaces.filter(|&i| i < m.rules.len()) {
                Some(i) => m.rules[i] = cf,
                None => m.rules.insert(0, cf),
            }
            m.chosen = Some(replaces.unwrap_or(0));
            self.editor = None;
            shared.state.update(cx, |_, cx| cx.notify());
            return false;
        }
        if let Some(m) = self.manager.take() {
            shared.state.edit(cx, |s| {
                if s.book.sheet(sheet).rules.conditional != m.rules {
                    s.apply(|b| b.set_conditional_formats(sheet, m.rules));
                }
            });
        }
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.editor.as_ref().map(|e| e.shown().into_iter().map(|i| self.fields[i].clone()).collect()).unwrap_or_default()
    }
}

// ------------------------------------------------------------ validation

/// Data Validation's text boxes: the rule's two values, then the input
/// message's title and text, then the error alert's.
const VALUE1: usize = 0;
const VALUE2: usize = 1;
const INPUT_TITLE: usize = 2;
const INPUT_MESSAGE: usize = 3;
const ERROR_TITLE: usize = 4;
const ERROR_MESSAGE: usize = 5;

struct ValidationPanel {
    sheet: usize,
    ranges: Vec<Range>,
    v: Validation,
    date1904: bool,
    /// Settings, Input Message, Error Alert.
    tab: usize,
    fields: Vec<Entity<TextInput>>,
    reload: Vec<(usize, String)>,
    error: Option<String>,
}

/// A rule's value as its box shows it.
fn shown_formula(kind: ValidationKind, formula: &str, date1904: bool) -> String {
    match kind {
        ValidationKind::Any => String::new(),
        ValidationKind::List => rules::shown_list(formula),
        ValidationKind::Custom if formula.trim().is_empty() => String::new(),
        ValidationKind::Custom => format!("={}", formula.trim()),
        _ => rules::shown_value(formula, kind, date1904),
    }
}

fn build_validation(host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (sheet, ranges, v, date1904) = {
        let s = host.shared().state.read(cx);
        let v = rules::validation_at(&s.book, s.sheet, s.active()).cloned().unwrap_or_default();
        (s.sheet, s.ranges(), v, s.book.date1904())
    };
    let texts = [
        shown_formula(v.kind, &v.formula1, date1904),
        shown_formula(v.kind, &v.formula2, date1904),
        v.input_title.clone(),
        v.input_message.clone(),
        v.error_title.clone(),
        v.error_message.clone(),
    ];
    let fields = texts.into_iter().map(|t| host.input("", t, window, cx)).collect();
    Box::new(ValidationPanel { sheet, ranges, v, date1904, tab: 0, fields, reload: Vec::new(), error: None })
}

impl ValidationPanel {
    fn field(&self, i: usize) -> Div {
        grow(self.fields[i].clone())
    }

    /// The boxes on screen, in order.
    fn shown(&self) -> Vec<usize> {
        match self.tab {
            1 => vec![INPUT_TITLE, INPUT_MESSAGE],
            2 => vec![ERROR_TITLE, ERROR_MESSAGE],
            _ => match self.v.kind {
                ValidationKind::Any => Vec::new(),
                ValidationKind::List | ValidationKind::Custom => vec![VALUE1],
                _ if self.v.op.two() => vec![VALUE1, VALUE2],
                _ => vec![VALUE1],
            },
        }
    }

    fn settings(&self, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let v = &self.v;
        let allow = panel_change(cx, |p: &mut ValidationPanel, value| {
            if let Some(kind) = ValidationKind::from_ooxml(value)
                && kind != p.v.kind
            {
                p.v.kind = kind;
                p.v.formula1.clear();
                p.v.formula2.clear();
                p.reload.extend([(VALUE1, String::new()), (VALUE2, String::new())]);
            }
        });
        let data = panel_change(cx, |p: &mut ValidationPanel, value| {
            if let Some(op) = Operator::from_ooxml(value) {
                p.v.op = op;
            }
        });
        let blank = panel_change(cx, |p: &mut ValidationPanel, value| p.v.ignore_blank = !value.is_empty());
        let dropdown = panel_change(cx, |p: &mut ValidationPanel, value| p.v.dropdown = !value.is_empty());
        let mut body = div()
            .flex()
            .flex_col()
            .child(
                form_row("Allow", c).child(
                    Select::new("dv-allow", v.kind.ooxml(), ValidationKind::ALL.iter().map(|k| Choice::new(k.ooxml(), k.label())).collect())
                        .on_change(allow),
                ),
            )
            .when(v.kind != ValidationKind::Any, |b| b.child(div().mb(px(11.0)).child(checkbox("dv-blank", "Ignore blank", v.ignore_blank, blank))));
        if v.kind.has_operator() {
            body = body.child(
                form_row("Data", c)
                    .child(Select::new("dv-data", v.op.ooxml(), Operator::ALL.iter().map(|o| Choice::new(o.ooxml(), o.label())).collect()).on_change(data)),
            );
            let (low, high, one) = match v.kind {
                ValidationKind::Date => ("Start date", "End date", "Date"),
                ValidationKind::Time => ("Start time", "End time", "Time"),
                ValidationKind::TextLength => ("Minimum", "Maximum", "Length"),
                _ => ("Minimum", "Maximum", "Value"),
            };
            let single = match v.op {
                Operator::Greater | Operator::GreaterOrEqual => low,
                Operator::Less | Operator::LessOrEqual => high,
                _ => one,
            };
            body = if v.op.two() {
                body.child(form_row(low, c).child(self.field(VALUE1))).child(form_row(high, c).child(self.field(VALUE2)))
            } else {
                body.child(form_row(single, c).child(self.field(VALUE1)))
            };
        }
        match v.kind {
            ValidationKind::List => {
                body = body
                    .child(form_row("Source", c).child(self.field(VALUE1)))
                    .child(checkbox("dv-dropdown", "In-cell dropdown", v.dropdown, dropdown))
                    .child(hint("Items separated by commas, or a reference to them, such as =$A$1:$A$9.", c));
            }
            ValidationKind::Custom => body = body.child(form_row("Formula", c).child(self.field(VALUE1))),
            _ => {}
        }
        body
    }

    fn input_tab(&self, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let show = panel_change(cx, |p: &mut ValidationPanel, value| p.v.show_input = !value.is_empty());
        div()
            .flex()
            .flex_col()
            .child(div().mb(px(11.0)).child(checkbox("dv-show-input", "Show input message when cell is selected", self.v.show_input, show)))
            .child(hint("When cell is selected, show this input message:", c).mb(px(8.0)))
            .child(form_row("Title", c).child(self.field(INPUT_TITLE)))
            .child(form_row("Input message", c).child(self.field(INPUT_MESSAGE)))
    }

    fn error_tab(&self, cx: &mut Context<DialogHost>) -> Div {
        let c = *cx.colours();
        let show = panel_change(cx, |p: &mut ValidationPanel, value| p.v.show_error = !value.is_empty());
        let style = panel_change(cx, |p: &mut ValidationPanel, value| p.v.error_style = ErrorStyle::from_ooxml(value));
        div()
            .flex()
            .flex_col()
            .child(div().mb(px(11.0)).child(checkbox("dv-show-error", "Show error alert after invalid data is entered", self.v.show_error, show)))
            .child(hint("When user enters invalid data, show this error alert:", c).mb(px(8.0)))
            .child(
                form_row("Style", c).child(
                    Select::new("dv-style", self.v.error_style.ooxml(), ErrorStyle::ALL.iter().map(|s| Choice::new(s.ooxml(), s.label())).collect())
                        .on_change(style),
                ),
            )
            .child(form_row("Title", c).child(self.field(ERROR_TITLE)))
            .child(form_row("Error message", c).child(self.field(ERROR_MESSAGE)))
    }

    /// The rule as the boxes say, or what is wrong with them.
    fn finish(&self, t: &[String]) -> Result<Validation, String> {
        let mut v = self.v.clone();
        v.formula1.clear();
        v.formula2.clear();
        match v.kind {
            ValidationKind::Any => {}
            ValidationKind::List => {
                v.formula1 = rules::list_formula(&t[VALUE1]);
                if v.formula1.is_empty() {
                    return Err("Enter the list's items, separated by commas, or a reference to them.".into());
                }
                if let Some(f) = t[VALUE1].trim().strip_prefix('=') {
                    aos_core::formula::check(f.trim())?;
                }
            }
            ValidationKind::Custom => {
                let typed = t[VALUE1].trim();
                let f = typed.strip_prefix('=').unwrap_or(typed).trim();
                if f.is_empty() {
                    return Err("Enter a formula.".into());
                }
                aos_core::formula::check(f)?;
                v.formula1 = f.to_string();
            }
            _ => {
                v.formula1 = rules::value_formula(&t[VALUE1], self.date1904)?;
                if v.op.two() {
                    v.formula2 = rules::value_formula(&t[VALUE2], self.date1904)?;
                    if let (Ok(a), Ok(b)) = (v.formula1.parse::<f64>(), v.formula2.parse::<f64>())
                        && a > b
                    {
                        return Err("The Maximum must be greater than or equal to the Minimum.".into());
                    }
                }
            }
        }
        v.input_title = t[INPUT_TITLE].clone();
        v.input_message = t[INPUT_MESSAGE].clone();
        v.error_title = t[ERROR_TITLE].clone();
        v.error_message = t[ERROR_MESSAGE].clone();
        Ok(v)
    }
}

impl Panel for ValidationPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        for (i, text) in std::mem::take(&mut self.reload) {
            if let Some(field) = self.fields.get(i) {
                field.update(cx, |f, cx| f.set_text(text, cx));
            }
        }
        let tabs = ["Settings", "Input Message", "Error Alert"];
        let ids = ["dv-tab-0", "dv-tab-1", "dv-tab-2"];
        let mut strip = div().flex().gap(px(4.0)).mb(px(12.0)).pb(px(6.0)).border_b_1().border_color(c.line_soft);
        for (i, (label, id)) in tabs.into_iter().zip(ids).enumerate() {
            let go = panel_change(cx, move |p: &mut ValidationPanel, _| p.tab = i);
            strip = strip.child(Button::new(id, label).ghost().selected(self.tab == i).on_click(move |_, w, cx| go("", w, cx)));
        }
        let page = match self.tab {
            1 => self.input_tab(cx),
            2 => self.error_tab(cx),
            _ => self.settings(cx),
        };
        let clear = panel_change(cx, |p: &mut ValidationPanel, _| {
            p.v = Validation::default();
            p.reload = (0..FIELDS).map(|i| (i, String::new())).collect();
            p.error = None;
        });
        let body = div()
            .flex()
            .flex_col()
            .child(strip)
            .child(page)
            .child(hint(format!("Applies to {}", rules::ranges_text(&self.ranges).trim_start_matches('=')), c))
            .when_some(self.error.clone(), |b, why| b.child(problem(why, c)));
        Shape::new("Data Validation", 520.0, body)
            .foot(button("dv-clear", "Clear All", true, clear))
            .spacer()
            .foot(host.cancel_button(cx))
            .foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let texts: Vec<String> = self.fields.iter().map(|f| f.read(cx).text().to_string()).collect();
        let v = match self.finish(&texts) {
            Ok(v) => v,
            Err(why) => {
                self.error = Some(why);
                self.tab = 0;
                shared.state.update(cx, |_, cx| cx.notify());
                return false;
            }
        };
        // Any Value with no input message is no rule at all.
        let rule = (v.kind != ValidationKind::Any || !(v.input_title.is_empty() && v.input_message.is_empty())).then_some(v);
        let (sheet, ranges) = (self.sheet, self.ranges.clone());
        shared.state.edit(cx, |s| {
            let had = rules::validation_at(&s.book, sheet, s.active()).is_some() || s.book.sheet(sheet).rules.validations.iter().any(|v| {
                v.ranges.iter().any(|r| ranges.iter().any(|s| r.intersects(s)))
            });
            if rule.is_some() || had {
                s.apply(|b| b.set_validation(sheet, &ranges, rule));
            }
        });
        true
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.shown().into_iter().map(|i| self.fields[i].clone()).collect()
    }
}

// ------------------------------------------------------------ the alert

/// Retry, Yes or OK writes or goes back as the alert's style says; No goes
/// back to the cell; Cancel abandons what was typed.
#[derive(Clone, Copy)]
enum Answer {
    Write,
    Edit,
    Discard,
}

struct AlertPanel {
    alert: Option<Alert>,
}

fn build_alert(host: &mut DialogHost, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let shared = host.shared().clone();
    let text = shared.cell_input.read(cx).text().to_string();
    let s = shared.state.read(cx);
    let alert = s.editing.as_ref().and_then(|e| rules::entry_alert(&s.book, e.sheet, e.cell, &text));
    Box::new(AlertPanel { alert })
}

fn answer(shared: &Shared, how: Answer, window: &mut Window, cx: &mut App) {
    match how {
        Answer::Write => {
            let text = shared.cell_input.read(cx).text().to_string();
            // The alert is still up, so the commit does not raise it again.
            let written = shared.state.edit(cx, |s| {
                let ok = s.commit(&text, Step::Down);
                if ok {
                    s.dialog = None;
                }
                ok
            });
            if written {
                shared.cell_input.update(cx, |input, _| input.set_arrows_leave(false));
                crate::editing::show_active(shared, cx);
                window.focus(&shared.grid_focus, cx);
            }
        }
        Answer::Edit => {
            shared.state.edit(cx, |s| s.dialog = None);
            let handle = shared.cell_input.focus_handle(cx);
            window.focus(&handle, cx);
            shared.cell_input.update(cx, |input, cx| input.select_everything(cx));
        }
        Answer::Discard => {
            shared.state.edit(cx, |s| s.dialog = None);
            crate::editing::cancel(shared, window, cx);
        }
    }
}

impl Panel for AlertPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let Some(alert) = &self.alert else {
            return Shape::new(aos_core::APP_NAME, 360.0, div().child("The value is valid.")).foot(host.ok_button("OK", cx));
        };
        let shared = host.shared().clone();
        let act = |id: &'static str, label: &'static str, how: Answer, primary: bool| {
            let shared = shared.clone();
            let b = Button::new(id, label).on_click(move |_, window, cx| answer(&shared, how, window, cx));
            if primary { b.primary() } else { b }
        };
        let (glyph_colour, buttons) = match alert.style {
            ErrorStyle::Stop => (c.danger, vec![act("dv-retry", "Retry", Answer::Edit, true), act("dv-cancel", "Cancel", Answer::Discard, false)]),
            ErrorStyle::Warning => (
                c.warn,
                vec![
                    act("dv-yes", "Yes", Answer::Write, false),
                    act("dv-no", "No", Answer::Edit, true),
                    act("dv-cancel", "Cancel", Answer::Discard, false),
                ],
            ),
            ErrorStyle::Information => (c.accent, vec![act("dv-ok", "OK", Answer::Write, true), act("dv-cancel", "Cancel", Answer::Discard, false)]),
        };
        let glyph = match alert.style {
            ErrorStyle::Stop => "x",
            ErrorStyle::Warning => "!",
            ErrorStyle::Information => "i",
        };
        let body = div()
            .flex()
            .gap(px(12.0))
            .items_start()
            .child(
                div()
                    .size(px(28.0))
                    .flex_none()
                    .rounded_full()
                    .bg(glyph_colour)
                    .text_color(c.on_accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_weight(FontWeight::BOLD)
                    .child(glyph),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(alert.message.clone())
                    .when(alert.style == ErrorStyle::Warning, |d| d.child(div().mt(px(8.0)).child("Continue?"))),
            );
        buttons.into_iter().fold(Shape::new(alert.title.clone(), 420.0, body), |shape, b| shape.foot(b))
    }

    /// Enter is the alert's default button: Retry, No, or OK.
    fn confirm(&mut self, shared: &Shared, window: &mut Window, cx: &mut App) -> bool {
        let Some(alert) = &self.alert else { return true };
        let how = if alert.style == ErrorStyle::Information { Answer::Write } else { Answer::Edit };
        answer(shared, how, window, cx);
        // The answer has closed the alert and put the keyboard where it
        // belongs; closing again would hand it to the grid.
        false
    }
}

// ------------------------------------------------------------ the picker

struct PickPanel {
    sheet: usize,
    cell: CellRef,
    items: Vec<String>,
}

fn build_pick(host: &mut DialogHost, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let s = host.shared().state.read(cx);
    let (sheet, cell) = (s.sheet, s.active());
    let items = rules::list_items(&s.book, sheet, cell).unwrap_or_default();
    Box::new(PickPanel { sheet, cell, items })
}

impl Panel for PickPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let shared = host.shared().clone();
        let (sheet, cell) = (self.sheet, self.cell);
        let rows = self.items.iter().enumerate().map(|(i, item)| {
            let shared = shared.clone();
            let item = item.clone();
            div()
                .id(("dv-item", i))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(2.0))
                .cursor_pointer()
                .hover(move |s| s.bg(c.hover))
                .child(item.clone())
                .on_click(move |_, window, cx| {
                    shared.state.edit(cx, |s| {
                        s.dialog = None;
                        if let Err(body) = s.apply(|b| b.set_input(sheet, cell, &item)) {
                            s.dialog = Some(Dialog::Message { title: aos_core::APP_NAME.into(), body });
                        }
                    });
                    crate::editing::show_active(&shared, cx);
                    window.focus(&shared.grid_focus, cx);
                })
        });
        let body = div()
            .flex()
            .flex_col()
            .max_h(px(300.0))
            .overflow_hidden()
            .children(rows)
            .when(self.items.is_empty(), |d| d.child(div().text_color(c.ink_faint).child("The list is empty.")));
        Shape::new("Pick from the list", 280.0, body).foot(host.cancel_button(cx))
    }

    fn confirm(&mut self, _shared: &Shared, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }
}
