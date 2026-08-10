//! Format Cells (Ctrl+1), with Excel's Number, Alignment, Font, Border, Fill
//! and Protection pages. It starts from the active cell's style; OK applies
//! only what was changed, to every selected cell, as one undo step, so a
//! selection of mixed styles keeps whatever the dialog was not asked to
//! change.

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem, tick};
use aos_core::{Border, BorderStyle, HAlign, Rgb, Style, VAlign};
use gpui::{App, Context, Div, Entity, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::{Choice, Select, TextInput};
use crate::state::{BorderEdits, Edit};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "formatcells";

/// The pages, as `arg` names them.
pub const NUMBER: usize = 0;
pub const ALIGNMENT: usize = 1;
pub const FONT: usize = 2;
pub const BORDER: usize = 3;
pub const FILL: usize = 4;
pub const PROTECTION: usize = 5;
const PAGES: [&str; 6] = ["Number", "Alignment", "Font", "Border", "Fill", "Protection"];

const H_ALIGNS: [(&str, HAlign); 7] = [
    ("General", HAlign::General),
    ("Left", HAlign::Left),
    ("Center", HAlign::Center),
    ("Right", HAlign::Right),
    ("Fill", HAlign::Fill),
    ("Justify", HAlign::Justify),
    ("Center Across Selection", HAlign::CenterAcross),
];
const V_ALIGNS: [(&str, VAlign); 3] = [("Top", VAlign::Top), ("Center", VAlign::Center), ("Bottom", VAlign::Bottom)];
pub const LINES: [(&str, BorderStyle); 8] = [
    ("None", BorderStyle::None),
    ("Thin", BorderStyle::Thin),
    ("Medium", BorderStyle::Medium),
    ("Thick", BorderStyle::Thick),
    ("Dashed", BorderStyle::Dashed),
    ("Dotted", BorderStyle::Dotted),
    ("Double", BorderStyle::Double),
    ("Hair", BorderStyle::Hair),
];
/// The edges the Border page can set, in `BorderEdits` order.
const EDGES: [&str; 6] = ["Top", "Bottom", "Left", "Right", "Inside horizontal", "Inside vertical"];

/// The dialog on page `arg`, filled from the active cell.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let style = {
        let s = host.shared().state.read(cx);
        s.book.style_at(s.sheet, s.active()).clone()
    };
    let mut input = |placeholder: &str, value: String| host.input(placeholder, value, window, cx);
    let code = if style.format_code().is_empty() { "General".to_string() } else { style.num_fmt.clone() };
    let panel = FormatPanel {
        tab: arg.min(PROTECTION),
        code: input("General", code),
        font: input("Default font", style.font.clone().unwrap_or_default()),
        size: input("11", style.size.map(|s| format!("{s}")).unwrap_or_default()),
        color: input("Automatic", style.color.map(hex).unwrap_or_default()),
        fill: input("No colour", style.fill.map(hex).unwrap_or_default()),
        indent: input("0", style.indent.to_string()),
        line_color: input("Automatic", String::new()),
        line: BorderStyle::Thin,
        edges: [false; 6],
        fill_code: None,
        orig: style.clone(),
        style,
        error: None,
    };
    Box::new(panel)
}

struct FormatPanel {
    tab: usize,
    /// The style as the dialog's choices have changed it; the text fields
    /// are read on OK.
    style: Style,
    /// The active cell's style when the dialog opened, to tell what changed.
    orig: Style,
    code: Entity<TextInput>,
    font: Entity<TextInput>,
    size: Entity<TextInput>,
    color: Entity<TextInput>,
    fill: Entity<TextInput>,
    indent: Entity<TextInput>,
    line_color: Entity<TextInput>,
    /// The line the Border page draws, and the edges it draws it on.
    line: BorderStyle,
    edges: [bool; 6],
    /// A format picked from the list, to put in the Type field on the next
    /// draw.
    fill_code: Option<String>,
    error: Option<String>,
}

/// A colour as `#RRGGBB`.
pub fn hex(c: Rgb) -> String {
    format!("#{:06X}", c & 0xFF_FFFF)
}

/// `#RRGGBB`, `RRGGBB` or `#RGB`; blank is None (automatic).
pub fn parse_colour(field: &str, text: &str) -> Result<Option<Rgb>, String> {
    let t = text.trim().trim_start_matches('#');
    if t.is_empty() {
        return Ok(None);
    }
    let full = match t.len() {
        3 => t.chars().flat_map(|ch| [ch, ch]).collect::<String>(),
        6 => t.to_string(),
        _ => String::new(),
    };
    u32::from_str_radix(&full, 16)
        .ok()
        .filter(|_| !full.is_empty())
        .map(Some)
        .ok_or_else(|| format!("{field} needs a colour such as #1F6FEB; \"{}\" is not one.", text.trim()))
}

fn tab_strip(current: usize, c: Colours, cx: &mut Context<DialogHost>) -> Div {
    let mut strip = div().flex().gap(px(2.0)).mb(px(12.0)).border_b_1().border_color(c.line);
    for (i, name) in PAGES.iter().enumerate() {
        let pick = panel_change(cx, move |panel: &mut FormatPanel, _| panel.tab = i);
        let on = i == current;
        strip = strip.child(
            div()
                .id(("format-tab", i))
                .px(px(10.0))
                .py(px(5.0))
                .cursor_pointer()
                .when(on, |d| d.border_b_2().border_color(c.accent).text_color(c.accent_bright))
                .when(!on, |d| d.text_color(c.ink_soft))
                .child(*name)
                .on_click(move |_, window, cx| pick("", window, cx)),
        );
    }
    strip
}

/// A tick box with its label that flips something on the panel.
fn flag(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    on: bool,
    c: Colours,
    cx: &mut Context<DialogHost>,
    flip: impl Fn(&mut FormatPanel) + 'static,
) -> impl IntoElement {
    let change = panel_change(cx, move |panel: &mut FormatPanel, _| flip(panel));
    div()
        .id(id.into())
        .flex()
        .items_center()
        .gap(px(7.0))
        .h(px(22.0))
        .cursor_pointer()
        .child(tick(on, c, cx))
        .child(label)
        .on_click(move |_, window, cx| change("", window, cx))
}

fn swatch(text: &str, c: Colours) -> Div {
    let colour = parse_colour("", text).ok().flatten();
    div()
        .w(px(22.0))
        .h(px(22.0))
        .flex_none()
        .ml(px(6.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(c.line)
        .when_some(colour, |d, rgb| d.bg(crate::grid::rgb(rgb)))
}

impl FormatPanel {
    fn number(&mut self, sample: String, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let code = self.code.read(cx).text().to_string();
        let current = crate::ribbon::NUMBER_FORMATS.iter().find(|(_, p)| *p == code).map(|(n, _)| *n).unwrap_or("Custom");
        let mut choices: Vec<Choice> = crate::ribbon::NUMBER_FORMATS.iter().map(|(n, _)| Choice::plain(*n)).collect();
        choices.push(Choice::plain("Custom"));
        let category = Select::new("format-category", current, choices).width(220.0).on_change(panel_change(
            cx,
            |panel: &mut FormatPanel, v| {
                if let Some((_, preset)) = crate::ribbon::NUMBER_FORMATS.iter().find(|(n, _)| *n == v) {
                    panel.fill_code = Some(preset.to_string());
                }
            },
        ));
        let sample =
            div().px(px(8.0)).py(px(5.0)).border_1().border_color(c.line).rounded(px(3.0)).bg(c.paper).min_h(px(28.0)).child(sample);
        div()
            .flex()
            .flex_col()
            .child(form_row("Category", c).child(category))
            .child(form_row("Sample", c).child(div().flex_1().child(sample)))
            .child(form_row("Type", c).child(grow(self.code.clone())))
            .child(hint(
                "Sections separated by semicolons: positive; negative; zero; text. 0 and # are digits, a comma \
                 groups thousands, % multiplies by 100, and d, m, y, h and s are date and time parts.",
                c,
            ))
    }

    fn alignment(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let st = &self.style;
        let h_name = H_ALIGNS.iter().find(|(_, a)| *a == st.h_align).map(|(n, _)| *n).unwrap_or("General");
        let v_name = V_ALIGNS.iter().find(|(_, a)| *a == st.v_align).map(|(n, _)| *n).unwrap_or("Bottom");
        let horizontal = Select::new("format-h", h_name, H_ALIGNS.iter().map(|(n, _)| Choice::plain(*n)).collect())
            .width(220.0)
            .on_change(panel_change(cx, |panel: &mut FormatPanel, v| {
                if let Some((_, a)) = H_ALIGNS.iter().find(|(n, _)| *n == v) {
                    panel.style.h_align = *a;
                }
            }));
        let vertical = Select::new("format-v", v_name, V_ALIGNS.iter().map(|(n, _)| Choice::plain(*n)).collect())
            .width(220.0)
            .on_change(panel_change(cx, |panel: &mut FormatPanel, v| {
                if let Some((_, a)) = V_ALIGNS.iter().find(|(n, _)| *n == v) {
                    panel.style.v_align = *a;
                }
            }));
        div()
            .flex()
            .flex_col()
            .child(form_row("Horizontal", c).child(horizontal))
            .child(form_row("Indent", c).child(grow(self.indent.clone())))
            .child(form_row("Vertical", c).child(vertical))
            .child(div().mt(px(6.0)).text_color(c.ink_soft).child("Text control"))
            .child(flag("format-wrap", "Wrap text", st.wrap, c, cx, |p| p.style.wrap = !p.style.wrap))
    }

    fn font_page(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let st = &self.style;
        let colour = self.color.read(cx).text().to_string();
        div()
            .flex()
            .flex_col()
            .child(form_row("Font", c).child(grow(self.font.clone())))
            .child(form_row("Size", c).child(grow(self.size.clone())))
            .child(form_row("Colour", c).child(div().flex().flex_1().items_center().child(grow(self.color.clone())).child(swatch(&colour, c))))
            .child(div().mt(px(6.0)).text_color(c.ink_soft).child("Effects"))
            .child(flag("format-bold", "Bold", st.bold, c, cx, |p| p.style.bold = !p.style.bold))
            .child(flag("format-italic", "Italic", st.italic, c, cx, |p| p.style.italic = !p.style.italic))
            .child(flag("format-underline", "Underline", st.underline, c, cx, |p| p.style.underline = !p.style.underline))
            .child(flag("format-strike", "Strikethrough", st.strike, c, cx, |p| p.style.strike = !p.style.strike))
            .child(hint("Leave the font blank for the workbook's font, and the colour blank for automatic.", c))
    }

    fn border(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let line_name = LINES.iter().find(|(_, l)| *l == self.line).map(|(n, _)| *n).unwrap_or("Thin");
        let line = Select::new("format-line", line_name, LINES.iter().map(|(n, _)| Choice::plain(*n)).collect())
            .width(220.0)
            .on_change(panel_change(cx, |panel: &mut FormatPanel, v| {
                if let Some((_, l)) = LINES.iter().find(|(n, _)| *n == v) {
                    panel.line = *l;
                }
            }));
        let preset = |id: &'static str, label: &'static str, set: [bool; 6], line: Option<BorderStyle>, cx: &mut Context<DialogHost>| {
            let change = panel_change(cx, move |panel: &mut FormatPanel, _| {
                panel.edges = set;
                if let Some(l) = line {
                    panel.line = l;
                }
            });
            div()
                .id(id)
                .px(px(10.0))
                .py(px(4.0))
                .border_1()
                .border_color(c.line)
                .rounded(px(3.0))
                .cursor_pointer()
                .hover(move |s| s.bg(c.hover))
                .child(label)
                .on_click(move |_, window, cx| change("", window, cx))
        };
        let presets = div()
            .flex()
            .gap(px(8.0))
            .mb(px(8.0))
            .child(preset("format-border-none", "None", [true; 6], Some(BorderStyle::None), cx))
            .child(preset("format-border-outline", "Outline", [true, true, true, true, false, false], None, cx))
            .child(preset("format-border-inside", "Inside", [false, false, false, false, true, true], None, cx));
        let colour = self.line_color.read(cx).text().to_string();
        let mut edges = div().flex().flex_col();
        for (i, name) in EDGES.iter().enumerate() {
            edges = edges.child(flag(("format-edge", i), name, self.edges[i], c, cx, move |p| p.edges[i] = !p.edges[i]));
        }
        div()
            .flex()
            .flex_col()
            .child(form_row("Line style", c).child(line))
            .child(
                form_row("Line colour", c)
                    .child(div().flex().flex_1().items_center().child(grow(self.line_color.clone())).child(swatch(&colour, c))),
            )
            .child(div().mt(px(6.0)).mb(px(4.0)).text_color(c.ink_soft).child("Presets"))
            .child(presets)
            .child(div().text_color(c.ink_soft).child("Draw the line on"))
            .child(edges)
            .child(hint("Edges not ticked keep the borders they have. The None preset takes every border away.", c))
    }

    fn fill_page(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let colour = self.fill.read(cx).text().to_string();
        div()
            .flex()
            .flex_col()
            .child(form_row("Background", c).child(div().flex().flex_1().items_center().child(grow(self.fill.clone())).child(swatch(&colour, c))))
            .child(hint("Any colour as #RRGGBB. Leave it blank for no fill.", c))
    }

    fn protection(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let st = &self.style;
        div()
            .flex()
            .flex_col()
            .child(flag("format-locked", "Locked", !st.unlocked, c, cx, |p| p.style.unlocked = !p.style.unlocked))
            .child(flag("format-hidden", "Hidden", st.hidden, c, cx, |p| p.style.hidden = !p.style.hidden))
            .child(hint("Locking cells or hiding formulas has no effect until the sheet is protected (Review > Protect Sheet).", c))
    }

    /// The text fields read into the style, checked.
    fn read(&self, cx: &App) -> Result<(Style, Option<BorderEdits>), String> {
        let text = |e: &Entity<TextInput>| e.read(cx).text().trim().to_string();
        let mut st = self.style.clone();
        let code = text(&self.code);
        st.num_fmt = if code.eq_ignore_ascii_case("general") { String::new() } else { code };
        let font = text(&self.font);
        st.font = (!font.is_empty()).then_some(font);
        let size = text(&self.size);
        st.size = if size.is_empty() {
            None
        } else {
            let n: f32 = size.parse().map_err(|_| format!("The size needs a number; \"{size}\" is not one."))?;
            if !(1.0..=409.0).contains(&n) {
                return Err("The size must be between 1 and 409 points.".into());
            }
            Some(n)
        };
        st.color = parse_colour("The font colour", &text(&self.color))?;
        st.fill = parse_colour("The fill", &text(&self.fill))?;
        let indent = text(&self.indent);
        st.indent = if indent.is_empty() {
            0
        } else {
            indent.parse::<u8>().ok().filter(|n| *n <= 15).ok_or("The indent must be a whole number from 0 to 15.")?
        };
        let edges = if self.edges.iter().any(|e| *e) {
            let colour = parse_colour("The line colour", &text(&self.line_color))?;
            let b = Border { style: self.line, color: if self.line == BorderStyle::None { None } else { colour } };
            let pick = |i: usize| self.edges[i].then_some(b);
            Some(BorderEdits { top: pick(0), bottom: pick(1), left: pick(2), right: pick(3), inside_h: pick(4), inside_v: pick(5) })
        } else {
            None
        };
        Ok((st, edges))
    }
}

/// The fields of `to` that differ from `from`, as a change to apply to
/// other styles.
pub fn difference(from: &Style, to: &Style) -> impl Fn(&mut Style) + use<> {
    let (from, to) = (from.clone(), to.clone());
    move |s: &mut Style| {
        if from.format_code() != to.format_code() {
            s.num_fmt = to.num_fmt.clone();
        }
        if from.font != to.font {
            s.font = to.font.clone();
        }
        if from.size.map(f32::to_bits) != to.size.map(f32::to_bits) {
            s.size = to.size;
        }
        macro_rules! copy {
            ($($f:ident),*) => {$( if from.$f != to.$f { s.$f = to.$f; } )*};
        }
        copy!(bold, italic, underline, strike, color, fill, h_align, v_align, wrap, indent, unlocked, hidden);
    }
}

impl Panel for FormatPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let page = match self.tab {
            NUMBER => {
                if let Some(code) = self.fill_code.take() {
                    self.code.update(cx, |i, cx| i.set_text(code, cx));
                }
                // The active cell's value in the format typed so far.
                let code = self.code.read(cx).text().to_string();
                let sample = {
                    let s = host.shared().state.read(cx);
                    let value = s.book.value(s.sheet, s.active()).clone();
                    aos_core::numfmt::format_value(&value, &code, s.book.date1904()).text
                };
                self.number(sample, c, cx)
            }
            ALIGNMENT => self.alignment(c, cx),
            FONT => self.font_page(c, cx),
            BORDER => self.border(c, cx),
            FILL => self.fill_page(c, cx),
            _ => self.protection(c, cx),
        };
        let body = div()
            .flex()
            .flex_col()
            .child(tab_strip(self.tab, c, cx))
            .child(page)
            .children(self.error.clone().map(|e| problem(e, c)));
        Shape::new("Format Cells", 560.0, body).spacer().foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        match self.read(cx) {
            Ok((style, edges)) => {
                let change = difference(&self.orig, &style);
                shared.state.edit(cx, |s| s.format_cells(&change, edges));
                true
            }
            Err(why) => {
                self.error = Some(why);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        match self.tab {
            NUMBER => vec![self.code.clone()],
            ALIGNMENT => vec![self.indent.clone()],
            FONT => vec![self.font.clone(), self.size.clone(), self.color.clone()],
            BORDER => vec![self.line_color.clone()],
            FILL => vec![self.fill.clone()],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_as_typed() {
        assert_eq!(parse_colour("x", "#1F6FEB"), Ok(Some(0x1F6FEB)));
        assert_eq!(parse_colour("x", "fff"), Ok(Some(0xFFFFFF)));
        assert_eq!(parse_colour("x", " "), Ok(None));
        assert!(parse_colour("x", "#12345").is_err());
        assert!(parse_colour("x", "blue").is_err());
        assert_eq!(hex(0x00AB12), "#00AB12");
    }

    #[test]
    fn only_what_changed_is_applied() {
        let from = Style { bold: true, size: Some(14.0), ..Style::default() };
        let to = Style { bold: true, size: Some(14.0), italic: true, ..Style::default() };
        let change = difference(&from, &to);
        let mut other = Style { bold: false, size: Some(9.0), ..Style::default() };
        change(&mut other);
        assert!(other.italic, "the change is made");
        assert!(!other.bold, "what was not changed is left alone");
        assert_eq!(other.size, Some(9.0));
    }
}
