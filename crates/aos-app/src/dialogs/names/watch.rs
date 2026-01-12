//! The Watch Window, which keeps chosen cells' values in view as the
//! workbook changes, and Error Checking, which lists what the green
//! triangles on the sheet mean and puts each right.

use alterion_shell::dialogs::{Shape, hint};
use aos_core::CellRef;
use gpui::{App, Context, FontWeight, Window, div, prelude::*, px};

use super::{cell_text, list_box, list_row, shown};
use crate::audit::check;
use crate::controls::Button;
use crate::dialogs::{DialogHost, Panel, panel_change};
use crate::state::{AppState, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

pub fn watch(host: &mut DialogHost) -> Box<dyn Panel> {
    Box::new(Watch { shared: host.shared().clone(), selected: None })
}

pub fn errors(host: &mut DialogHost) -> Box<dyn Panel> {
    Box::new(Errors { shared: host.shared().clone() })
}

/// Go to a cell, on whichever sheet it is.
fn go(s: &mut AppState, sheet: usize, cell: CellRef) {
    if s.sheet != sheet {
        s.select_sheet(sheet);
    }
    s.select_cell(cell);
}

/// Close, the keyboard back on the sheet.
fn close_button(shared: &Shared) -> Button {
    let shared = shared.clone();
    Button::new("watch-close", "Close").primary().on_click(move |_, window, cx| {
        shared.state.edit(cx, |s| s.dialog = None);
        window.focus(&shared.grid_focus, cx);
    })
}

struct Watch {
    shared: Shared,
    selected: Option<usize>,
}

impl Panel for Watch {
    fn shape(&mut self, _host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let rows: Vec<[String; 4]> = {
            let s = self.shared.state.read(cx);
            s.features
                .audit
                .watches
                .iter()
                .filter_map(|&(sheet, cell)| {
                    let sh = s.book.sheets().get(sheet)?;
                    let formula = sh.get(cell).and_then(|c| c.formula.clone()).map(|f| format!("={f}")).unwrap_or_default();
                    Some([sh.name.clone(), cell.a1(), shown(s.book.value(sheet, cell), &s.book), formula])
                })
                .collect()
        };
        let widths = [90.0, 60.0, 110.0, 200.0];
        let head = ["Sheet", "Cell", "Value", "Formula"].into_iter().zip(widths).fold(
            div().flex().gap(px(8.0)).px(px(6.0)).pb(px(3.0)).text_color(c.ink_soft).font_weight(FontWeight::SEMIBOLD),
            |d, (t, w)| d.child(cell_text(t, w)),
        );
        let mut list = list_box("watch-list", 180.0, c);
        for (i, row) in rows.into_iter().enumerate() {
            let pick = panel_change(cx, move |p: &mut Watch, _| p.selected = Some(i));
            let shared = self.shared.clone();
            let mut line = list_row(("watch-row", i), self.selected == Some(i), c).on_click(move |event, window, cx| {
                pick("", window, cx);
                if event.click_count() >= 2 {
                    shared.state.edit(cx, |s| {
                        if let Some(&(sheet, cell)) = s.features.audit.watches.get(i) {
                            s.dialog = None;
                            go(s, sheet, cell);
                        }
                    });
                }
            });
            for (text, w) in row.into_iter().zip(widths) {
                line = line.child(cell_text(text, w));
            }
            list = list.child(line);
        }
        let shared = self.shared.clone();
        let add = Button::new("watch-add", "Add Watch").on_click(move |_, _, cx| shared.state.edit(cx, crate::audit::add_watches));
        let shared = self.shared.clone();
        let selected = self.selected;
        let unpick = panel_change(cx, |p: &mut Watch, _| p.selected = None);
        let delete = Button::new("watch-delete", "Delete Watch").disabled(selected.is_none()).on_click(move |_, window, cx| {
            if let Some(i) = selected {
                shared.state.edit(cx, |s| {
                    if i < s.features.audit.watches.len() {
                        s.features.audit.watches.remove(i);
                    }
                });
                unpick("", window, cx);
            }
        });
        let body = div()
            .child(div().flex().gap(px(6.0)).mb(px(8.0)).child(add).child(delete))
            .child(head)
            .child(list)
            .child(hint("Add Watch watches the selected cells. Double-click a watch to go to its cell.", c));
        Shape::new("Watch Window", 560.0, body).foot(close_button(&self.shared))
    }

    fn confirm(&mut self, _shared: &Shared, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }
}

struct Errors {
    shared: Shared,
}

impl Panel for Errors {
    fn shape(&mut self, _host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let found: Vec<(usize, CellRef, check::Issue)> = {
            let s = self.shared.state.read(cx);
            let sheet = s.sheet;
            let mut found: Vec<(usize, CellRef, check::Issue)> = s
                .sheet_ref()
                .all_cells()
                .filter(|(cell, _)| !s.features.audit.ignored.contains(&(sheet, *cell)))
                .filter_map(|(cell, _)| check::check(&s.book, sheet, cell).map(|i| (sheet, cell, i)))
                .collect();
            found.sort_by_key(|(_, cell, _)| (cell.row, cell.col));
            found
        };
        let body = if found.is_empty() {
            div().child(hint("The error check of the sheet is complete. Nothing was found.", c))
        } else {
            let mut list = list_box("errors-list", 240.0, c);
            for (i, (sheet, cell, issue)) in found.into_iter().enumerate() {
                let shared = self.shared.clone();
                let mut line = list_row(("errors-row", i), false, c)
                    .on_click(move |_, _, cx| shared.state.edit(cx, |s| go(s, sheet, cell)))
                    .child(cell_text(cell.a1(), 60.0))
                    .child(div().flex_1().min_w_0().child(issue.title()));
                if let Some((label, fix)) = issue.fix() {
                    let shared = self.shared.clone();
                    line = line.child(Button::new(("errors-fix", i), label).on_click(move |_, _, cx| {
                        shared.state.edit(cx, |s| {
                            if let Err(why) = s.apply(|b| b.set_input(sheet, cell, &fix)) {
                                s.status = why;
                            }
                        })
                    }));
                }
                let shared = self.shared.clone();
                line = line.child(Button::new(("errors-ignore", i), "Ignore Error").on_click(move |_, _, cx| {
                    shared.state.edit(cx, |s| {
                        s.features.audit.ignored.insert((sheet, cell));
                    })
                }));
                list = list.child(line);
            }
            div().child(list).child(hint("Click a row to go to its cell. Show Calculation Steps is Evaluate Formula.", c))
        };
        Shape::new("Error Checking", 560.0, body).foot(close_button(&self.shared))
    }

    fn confirm(&mut self, _shared: &Shared, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }
}
