//! Page Setup, with its Page, Margins, Header/Footer and Sheet pages, as
//! Excel lays it out. Opened on a page by `arg` (`PAGE`, `MARGINS`,
//! `HEADER`, `SHEET`); OK writes the whole setup to the active sheet as one
//! undo step.

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem, tick};
use aos_core::print::{HEADER_PRESETS, Margins, Paper, PrintSetup, SheetPrint};
use aos_core::{Range, col_index, col_name};
use gpui::{App, Context, Div, Entity, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::{Choice, Select, TextInput};
use crate::state::Edit;
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "pagesetup";

/// The pages, as `arg` names them.
pub const PAGE: usize = 0;
pub const MARGINS: usize = 1;
pub const HEADER: usize = 2;
pub const SHEET: usize = 3;
const PAGES: [&str; 4] = ["Page", "Margins", "Header/Footer", "Sheet"];
const MARGIN_NAMES: [&str; 6] = ["Top", "Bottom", "Left", "Right", "Header", "Footer"];

/// The dialog, filled from the active sheet's print settings.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let p = host.shared().state.read(cx).sheet_ref().print.clone();
    let st = p.setup.clone();
    let m = st.margins;
    let (wide, tall) = st.fit.unwrap_or((1, 1));
    let inch = |v: f32| format!("{v:.2}");
    let mut input = |placeholder: &str, value: String| host.input(placeholder, value, window, cx);
    let panel = SetupPanel {
        tab: arg.min(SHEET),
        scale: input("100", st.scale.to_string()),
        wide: input("1", wide.to_string()),
        tall: input("1", tall.to_string()),
        first_page: input("Auto", st.first_page.map(|n| n.to_string()).unwrap_or_default()),
        margins: [
            input("0.75", inch(m.top)),
            input("0.75", inch(m.bottom)),
            input("0.70", inch(m.left)),
            input("0.70", inch(m.right)),
            input("0.30", inch(m.header)),
            input("0.30", inch(m.footer)),
        ],
        header: input("&CPage &P", p.header.clone()),
        footer: input("&CPage &P", p.footer.clone()),
        area: input("A1:H40", st.area.map(|r| r.a1()).unwrap_or_default()),
        rows: input("$1:$1", p.title_rows.map(|(a, b)| format!("${}:${}", a + 1, b + 1)).unwrap_or_default()),
        cols: input("$A:$A", p.title_cols.map(|(a, b)| format!("${}:${}", col_name(a), col_name(b))).unwrap_or_default()),
        print: p,
        fill_header: None,
        fill_footer: None,
        error: None,
    };
    Box::new(panel)
}

struct SetupPanel {
    tab: usize,
    /// The settings as chosen so far; the text fields are read on OK.
    print: SheetPrint,
    scale: Entity<TextInput>,
    wide: Entity<TextInput>,
    tall: Entity<TextInput>,
    first_page: Entity<TextInput>,
    /// Top, bottom, left, right, header, footer, in inches.
    margins: [Entity<TextInput>; 6],
    header: Entity<TextInput>,
    footer: Entity<TextInput>,
    area: Entity<TextInput>,
    rows: Entity<TextInput>,
    cols: Entity<TextInput>,
    /// A preset picked from a list, to put in its field on the next draw.
    fill_header: Option<String>,
    fill_footer: Option<String>,
    error: Option<String>,
}

/// Rows to repeat: `$1:$2`, `1:2` or `1`, as 0-based first and last.
pub fn parse_rows(text: &str) -> Result<Option<(u32, u32)>, String> {
    let t = text.trim().rsplit('!').next().unwrap_or_default().replace('$', "");
    if t.is_empty() {
        return Ok(None);
    }
    let (a, b) = t.split_once(':').unwrap_or((&t, &t));
    match (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
        (Ok(a), Ok(b)) if a >= 1 && b >= a => Ok(Some((a - 1, b - 1))),
        _ => Err(format!("\"{}\" is not a row range, such as $1:$2.", text.trim())),
    }
}

/// Columns to repeat: `$A:$B`, `A:B` or `A`.
pub fn parse_cols(text: &str) -> Result<Option<(u32, u32)>, String> {
    let t = text.trim().rsplit('!').next().unwrap_or_default().replace('$', "");
    if t.is_empty() {
        return Ok(None);
    }
    let (a, b) = t.split_once(':').unwrap_or((&t, &t));
    match (col_index(a.trim()), col_index(b.trim())) {
        (Some(a), Some(b)) if b >= a => Ok(Some((a, b))),
        _ => Err(format!("\"{}\" is not a column range, such as $A:$B.", text.trim())),
    }
}

fn number<T: std::str::FromStr>(field: &str, text: &str) -> Result<T, String> {
    text.trim().parse().map_err(|_| format!("{field} needs a number; \"{}\" is not one.", text.trim()))
}

fn tab_strip(current: usize, c: Colours, cx: &mut Context<DialogHost>) -> Div {
    let mut strip = div().flex().gap(px(2.0)).mb(px(12.0)).border_b_1().border_color(c.line);
    for (i, name) in PAGES.iter().enumerate() {
        let pick = panel_change(cx, move |panel: &mut SetupPanel, _| panel.tab = i);
        let on = i == current;
        strip = strip.child(
            div()
                .id(("setup-tab", i))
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

/// A tick box with its label, that flips a setting.
fn flag(
    id: &'static str,
    label: &'static str,
    on: bool,
    c: Colours,
    cx: &mut Context<DialogHost>,
    flip: fn(&mut PrintSetup),
) -> impl IntoElement {
    let change = panel_change(cx, move |panel: &mut SetupPanel, _| flip(&mut panel.print.setup));
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(7.0))
        .h(px(22.0))
        .cursor_pointer()
        .child(tick(on, c, cx))
        .child(label)
        .on_click(move |_, window, cx| change("", window, cx))
}

impl SetupPanel {
    fn page(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let st = self.print.setup.clone();
        let orientation = Select::new(
            "setup-orientation",
            if st.landscape { "Landscape" } else { "Portrait" },
            vec![Choice::plain("Portrait"), Choice::plain("Landscape")],
        )
        .width(160.0)
        .on_change(panel_change(cx, |panel: &mut SetupPanel, v| panel.print.setup.landscape = v == "Landscape"));
        let paper = Select::new("setup-paper", st.paper.name(), Paper::ALL.iter().map(|p| Choice::plain(p.name())).collect())
            .width(160.0)
            .on_change(panel_change(cx, |panel: &mut SetupPanel, v| {
                if let Some(p) = Paper::named(v) {
                    panel.print.setup.paper = p;
                }
            }));
        let fitting = st.fit.is_some();
        let mode = Select::new(
            "setup-scaling",
            if fitting { "Fit to" } else { "Adjust to" },
            vec![Choice::plain("Adjust to"), Choice::plain("Fit to")],
        )
        .width(160.0)
        .on_change(panel_change(cx, |panel: &mut SetupPanel, v| {
            panel.print.setup.fit = (v == "Fit to").then_some((1, 1));
        }));
        let body = div()
            .flex()
            .flex_col()
            .child(form_row("Orientation", c).child(orientation))
            .child(form_row("Paper size", c).child(paper))
            .child(form_row("Scaling", c).child(mode));
        let body = if fitting {
            body.child(form_row("Pages wide", c).child(grow(self.wide.clone())))
                .child(form_row("Pages tall", c).child(grow(self.tall.clone())))
                .child(hint("0 leaves that direction free: 1 wide by 0 tall fits every column on one page.", c))
        } else {
            body.child(form_row("Percent of normal", c).child(grow(self.scale.clone())))
        };
        body.child(form_row("First page number", c).child(grow(self.first_page.clone())))
    }

    fn margins(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let st = self.print.setup.clone();
        let mut body = div().flex().flex_col();
        for (label, field) in MARGIN_NAMES.iter().zip(&self.margins) {
            body = body.child(form_row(label, c).child(grow(field.clone())));
        }
        body.child(hint("In inches. Header and footer are measured from the edge of the paper.", c))
            .child(div().mt(px(8.0)).text_color(c.ink_soft).child("Centre on page"))
            .child(flag("setup-center-h", "Horizontally", st.center_h, c, cx, |s| s.center_h = !s.center_h))
            .child(flag("setup-center-v", "Vertically", st.center_v, c, cx, |s| s.center_v = !s.center_v))
    }

    fn header(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        if let Some(code) = self.fill_header.take() {
            self.header.update(cx, |i, cx| i.set_text(code, cx));
        }
        if let Some(code) = self.fill_footer.take() {
            self.footer.update(cx, |i, cx| i.set_text(code, cx));
        }
        let presets = || HEADER_PRESETS.iter().map(|(name, _)| Choice::plain(*name)).collect::<Vec<_>>();
        let pick_header = Select::new("setup-header-preset", "Choose...", presets()).width(220.0).on_change(panel_change(
            cx,
            |panel: &mut SetupPanel, v| {
                if let Some((_, code)) = HEADER_PRESETS.iter().find(|(n, _)| *n == v) {
                    panel.fill_header = Some(code.to_string());
                }
            },
        ));
        let pick_footer = Select::new("setup-footer-preset", "Choose...", presets()).width(220.0).on_change(panel_change(
            cx,
            |panel: &mut SetupPanel, v| {
                if let Some((_, code)) = HEADER_PRESETS.iter().find(|(n, _)| *n == v) {
                    panel.fill_footer = Some(code.to_string());
                }
            },
        ));
        div()
            .flex()
            .flex_col()
            .child(form_row("Header", c).child(pick_header))
            .child(form_row("Header codes", c).child(grow(self.header.clone())))
            .child(form_row("Footer", c).child(pick_footer))
            .child(form_row("Footer codes", c).child(grow(self.footer.clone())))
            .child(hint(
                "&L, &C and &R start the left, centre and right parts. &P is the page number, &N the number of \
                 pages, &D the date, &T the time, &A the sheet name and &F the file name.",
                c,
            ))
    }

    fn sheet(&mut self, c: Colours, cx: &mut Context<DialogHost>) -> Div {
        let st = self.print.setup.clone();
        div()
            .flex()
            .flex_col()
            .child(form_row("Print area", c).child(grow(self.area.clone())))
            .child(div().mt(px(4.0)).mb(px(6.0)).text_color(c.ink_soft).child("Print titles"))
            .child(form_row("Rows to repeat", c).child(grow(self.rows.clone())))
            .child(form_row("Columns to repeat", c).child(grow(self.cols.clone())))
            .child(div().mt(px(4.0)).text_color(c.ink_soft).child("Print"))
            .child(flag("setup-gridlines", "Gridlines", st.gridlines, c, cx, |s| s.gridlines = !s.gridlines))
            .child(flag("setup-headings", "Row and column headings", st.headings, c, cx, |s| s.headings = !s.headings))
    }

    /// Everything typed, checked and gathered into one `SheetPrint`.
    fn read(&self, cx: &App) -> Result<SheetPrint, String> {
        let text = |e: &Entity<TextInput>| e.read(cx).text().to_string();
        let mut p = self.print.clone();
        let st = &mut p.setup;
        if st.fit.is_some() {
            let w: u32 = number("Pages wide", &text(&self.wide))?;
            let t: u32 = number("Pages tall", &text(&self.tall))?;
            st.fit = Some((w, t));
            st.scale = 100;
        } else {
            let scale: u16 = number("Scaling", &text(&self.scale))?;
            if !(10..=400).contains(&scale) {
                return Err("Scaling must be between 10% and 400%.".into());
            }
            st.scale = scale;
        }
        let first = text(&self.first_page);
        st.first_page = if first.trim().is_empty() || first.trim().eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(number("First page number", &first)?)
        };
        let mut v = [0.0f32; 6];
        for (i, field) in self.margins.iter().enumerate() {
            let name = MARGIN_NAMES[i].to_lowercase();
            let n: f32 = number(&format!("The {name} margin"), &text(field))?;
            if !(0.0..=10.0).contains(&n) {
                return Err(format!("The {name} margin must be between 0 and 10 inches."));
            }
            v[i] = n;
        }
        st.margins = Margins { top: v[0], bottom: v[1], left: v[2], right: v[3], header: v[4], footer: v[5] };
        let area = text(&self.area);
        let area = area.trim().rsplit('!').next().unwrap_or_default().replace('$', "");
        st.area = if area.is_empty() {
            None
        } else {
            Some(Range::parse(&area).ok_or_else(|| format!("\"{area}\" is not a range, such as A1:H40."))?)
        };
        p.title_rows = parse_rows(&text(&self.rows))?;
        p.title_cols = parse_cols(&text(&self.cols))?;
        p.header = text(&self.header);
        p.footer = text(&self.footer);
        Ok(p)
    }
}

impl Panel for SetupPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let page = match self.tab {
            PAGE => self.page(c, cx),
            MARGINS => self.margins(c, cx),
            HEADER => self.header(c, cx),
            _ => self.sheet(c, cx),
        };
        let body = div()
            .flex()
            .flex_col()
            .child(tab_strip(self.tab, c, cx))
            .child(page)
            .children(self.error.clone().map(|e| problem(e, c)));
        Shape::new("Page Setup", 520.0, body).spacer().foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        match self.read(cx) {
            Ok(p) => {
                shared.state.edit(cx, |s| {
                    let sheet = s.sheet;
                    s.apply(|b| b.edit_meta(sheet, |m| m.print = p));
                });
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
            PAGE => vec![self.scale.clone(), self.wide.clone(), self.tall.clone(), self.first_page.clone()],
            MARGINS => self.margins.to_vec(),
            HEADER => vec![self.header.clone(), self.footer.clone()],
            _ => vec![self.area.clone(), self.rows.clone(), self.cols.clone()],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_parse_as_excel_writes_them() {
        assert_eq!(parse_rows("$1:$2"), Ok(Some((0, 1))));
        assert_eq!(parse_rows("3"), Ok(Some((2, 2))));
        assert_eq!(parse_rows("Sheet1!$1:$1"), Ok(Some((0, 0))));
        assert_eq!(parse_rows(""), Ok(None));
        assert!(parse_rows("A:B").is_err());
        assert_eq!(parse_cols("$A:$C"), Ok(Some((0, 2))));
        assert_eq!(parse_cols("b"), Ok(Some((1, 1))));
        assert!(parse_cols("1:2").is_err());
    }
}
