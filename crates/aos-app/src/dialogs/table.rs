//! The table dialogs: Create Table, the table style gallery (Format as
//! Table, Table Styles), Resize Table and the table's name.
//!
//! Owned by WP6. `arg` says which: below `GALLERY` it is Create Table with
//! a style chosen (see [`open_create`]), then the gallery, Resize Table and
//! Rename.

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem, tick};
use aos_core::table::{self, Look};
use aos_core::{CellRef, Range};
use gpui::{App, Context, Entity, Window, div, prelude::*, px, rgb};

use super::{DialogHost, Panel, panel_change};
use crate::controls::TextInput;
use crate::state::{AppState, Dialog, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "table";

/// Create Table with the default style; `CREATE + 1 + i` takes the `i`th
/// built-in style, `CREATE_PLAIN` none.
const CREATE: usize = 0;
const CREATE_PLAIN: usize = 61;
const GALLERY: usize = 100;
const RESIZE: usize = 200;
const RENAME: usize = 201;

/// Create Table (Ctrl+T, Insert > Table), with `style` as an index into
/// `table::style_names()`, or None for no style; `default` for Excel's.
pub fn open_create(s: &mut AppState, style: Option<Option<usize>>) {
    let arg = match style {
        None => CREATE,
        Some(Some(i)) => CREATE + 1 + i,
        Some(None) => CREATE_PLAIN,
    };
    s.dialog = Some(Dialog::Panel { key: KEY, arg });
}

/// The style gallery: Format as Table, or Table Styles on a table.
pub fn open_gallery(s: &mut AppState) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg: GALLERY });
}

pub fn open_resize(s: &mut AppState) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg: RESIZE });
}

pub fn open_rename(s: &mut AppState) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg: RENAME });
}

/// The dialog `arg` names, as it opens.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    let (sheet, active, region, header) = {
        let s = host.shared().state.read(cx);
        let region = s.data_region();
        (s.sheet, s.active(), region, s.looks_like_header(region))
    };
    let current = host.shared().state.read(cx).book.table_at(sheet, active).map(|i| {
        let t = &host.shared().state.read(cx).book.sheet(sheet).tables.tables[i];
        (i, t.name.clone(), t.range)
    });
    match (arg, current) {
        (GALLERY, _) => Box::new(GalleryPanel),
        (RESIZE, Some((idx, _, range))) => {
            let input = host.input("Range", format!("={}", crate::state::absolute(range)), window, cx);
            Box::new(FieldPanel { what: Field::Resize, sheet, idx, input, error: None })
        }
        (RENAME, Some((idx, name, _))) => {
            let input = host.input("Table name", name, window, cx);
            Box::new(FieldPanel { what: Field::Rename, sheet, idx, input, error: None })
        }
        _ => {
            let names = table::style_names();
            let style = match arg {
                CREATE_PLAIN => String::new(),
                a if a > CREATE && a <= CREATE + names.len() => names[a - CREATE - 1].clone(),
                _ => table::DEFAULT_STYLE.to_string(),
            };
            let range = host.input("Where is the data for your table?", format!("={}", crate::state::absolute(region)), window, cx);
            Box::new(CreatePanel { range, headers: header, style, error: None })
        }
    }
}

/// A range typed the way Excel shows one, `=$A$1:$C$9`, a sheet name before
/// it allowed.
fn parse_range(text: &str) -> Option<Range> {
    let text = text.trim().trim_start_matches('=');
    let text = text.rsplit_once('!').map_or(text, |(_, r)| r).replace('$', "");
    Range::parse(&text).or_else(|| CellRef::parse(&text).map(Range::cell))
}

struct CreatePanel {
    range: Entity<TextInput>,
    headers: bool,
    style: String,
    error: Option<String>,
}

impl Panel for CreatePanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let toggle = panel_change(cx, |panel: &mut CreatePanel, _| panel.headers = !panel.headers);
        let body = div()
            .child(hint("Where is the data for your table?", c))
            .child(grow(self.range.clone()))
            .child(
                div()
                    .id("table-headers")
                    .mt(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| toggle("", window, cx))
                    .child(tick(self.headers, c, cx))
                    .child("My table has headers"),
            )
            .children(self.error.clone().map(|e| problem(e, c)));
        Shape::new("Create Table", 380.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let Some(range) = parse_range(self.range.read(cx).text()) else {
            self.error = Some("The reference isn't valid. Type a range such as =$A$1:$C$9.".into());
            return false;
        };
        let (headers, style) = (self.headers, self.style.clone());
        let done = shared.state.edit(cx, |s| {
            let sheet = s.sheet;
            s.apply(|b| b.create_table(sheet, range, headers, &style))
        });
        match done {
            Ok(_) => true,
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.range.clone()]
    }
}

#[derive(Clone, Copy)]
enum Field {
    Resize,
    Rename,
}

/// Resize Table and the table's name: one field each.
struct FieldPanel {
    what: Field,
    sheet: usize,
    idx: usize,
    input: Entity<TextInput>,
    error: Option<String>,
}

impl Panel for FieldPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let (title, label, note) = match self.what {
            Field::Resize => ("Resize Table", "New range", "The headers must stay in the same row, and the new range must overlap the table."),
            Field::Rename => ("Table Name", "Name", "Letters, numbers, periods and underscores, starting with a letter."),
        };
        let body = div()
            .child(form_row(label, c).child(grow(self.input.clone())))
            .child(hint(note, c))
            .children(self.error.clone().map(|e| problem(e, c)));
        Shape::new(title, 420.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let text = self.input.read(cx).text().trim().to_string();
        let (what, sheet, idx) = (self.what, self.sheet, self.idx);
        let done = match what {
            Field::Resize => match parse_range(&text) {
                Some(r) => shared.state.edit(cx, |s| s.apply(|b| b.resize_table(sheet, idx, r))),
                None => Err("The reference isn't valid. Type a range such as =$A$1:$C$9.".into()),
            },
            Field::Rename => shared.state.edit(cx, |s| s.apply(|b| b.rename_table(sheet, idx, &text))),
        };
        match done {
            Ok(()) => true,
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.input.clone()]
    }
}

/// The table style gallery: None, then Light, Medium and Dark, each drawn
/// from the colours it uses. Picking one styles the table the selection is
/// in, or goes on to Create Table with it.
struct GalleryPanel;

/// A small table drawn in a style: header, four banded rows.
fn swatch(look: Option<Look>, line: gpui::Hsla) -> gpui::Div {
    let look = look.unwrap_or_default();
    let cell = |fill: Option<u32>| {
        let d = div().w(px(12.0)).h(px(6.0));
        match fill {
            Some(f) => d.bg(rgb(f)),
            None => d,
        }
    };
    let row = |fill: Option<u32>| div().flex().children((0..4).map(move |_| cell(fill)));
    div()
        .border_1()
        .border_color(line)
        .bg(rgb(0xFFFFFF))
        .child(row(look.header_fill.or(Some(0xD0D0D0))))
        .children((0..4).map(|k| row(if k % 2 == 0 { look.band_fill.or(look.body_fill) } else { look.body_fill })))
}

impl Panel for GalleryPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let shared = host.shared().clone();
        let names = table::style_names();
        let pick = move |style: Option<usize>, window: &mut Window, cx: &mut App| {
            let shared2 = shared.clone();
            shared.state.edit(cx, |s| {
                let sheet = s.sheet;
                match s.book.table_at(sheet, s.active()) {
                    Some(idx) => {
                        let name = style.map(|i| table::style_names()[i].clone()).unwrap_or_default();
                        s.apply(|b| b.set_table_look(sheet, idx, |t| t.style = name));
                        s.dialog = None;
                    }
                    None => open_create(s, Some(style)),
                }
            });
            window.focus(&shared2.grid_focus, cx);
        };
        let pick = std::rc::Rc::new(pick);
        let tile = |id: usize, label: String, style: Option<usize>| {
            let pick = pick.clone();
            div()
                .id(("table-style", id))
                .p(px(3.0))
                .rounded(px(3.0))
                .cursor_pointer()
                .hover(|d| d.bg(c.line))
                .on_click(move |_, window, cx| pick(style, window, cx))
                .child(swatch(style.and_then(|i| table::look(&table::style_names()[i])), c.line))
                .tooltip(crate::controls::Tooltip::text(label))
        };
        let mut body = div().id("table-gallery").max_h(px(460.0)).overflow_y_scroll();
        body = body.child(hint("None", c)).child(div().flex().child(tile(0, "None".into(), None)));
        let mut at = 0;
        for (family, count) in table::FAMILIES {
            let tiles: Vec<_> = (at..at + count as usize).map(|i| tile(i + 1, names[i].replace("TableStyle", ""), Some(i))).collect();
            body = body.child(hint(family, c)).child(div().flex().flex_wrap().gap(px(2.0)).children(tiles));
            at += count as usize;
        }
        Shape::new("Table Styles", 470.0, body).foot(host.cancel_button(cx))
    }

    fn confirm(&mut self, _shared: &Shared, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_read_as_excel_writes_them() {
        assert_eq!(parse_range("=$A$1:$C$9"), Range::parse("A1:C9"));
        assert_eq!(parse_range("Sheet1!B2:D4"), Range::parse("B2:D4"));
        assert_eq!(parse_range("=C3"), CellRef::parse("C3").map(Range::cell));
        assert_eq!(parse_range("nonsense"), None);
    }
}
