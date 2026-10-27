//! The grid's right-click menus: on cells, on column letters, on row
//! numbers, and on a sheet's tab.
//!
//! Drawn on the same pieces as `floating::menu` (a deferred, anchored panel
//! at the `floating::layer::MENU` priority, kept on screen by gpui) rather
//! than through `menu` itself, because a menu here carries headings as well as
//! rows.
//!
//! Rows run `workspace::run_action` where an action exists, so a menu row and
//! its shortcut do the same thing, and the shortcut shown beside a row is the
//! one the keymap currently binds rather than a label written here.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, MouseButton, SharedString, Window, anchored, deferred, div, point, prelude::*, px};

use crate::keymap::Action;
use crate::state::{ContextMenu, Dialog, Edit};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::{Shared, run_action};

/// What a row does when it is chosen.
type Handler = Rc<dyn Fn(&Shared, &mut Window, &mut App)>;

/// Whichever right-click menu `state.context_menu` names.
pub struct ContextMenuHost {
    shared: Shared,
}

impl ContextMenuHost {
    pub fn new(shared: &Shared, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { shared: shared.clone() }
    }
}

impl Render for ContextMenuHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.shared.state.clone();
        let Some(menu) = state.read(cx).context_menu else {
            return div().into_any_element();
        };
        let c = *cx.colours();
        let (x, y) = menu.position();
        let at = point(px(x as f32), px(y as f32));

        let mut rows = Rows::new(self.shared.clone(), c);
        match menu {
            ContextMenu::Cells { .. } => cells_menu(&mut rows, cx),
            ContextMenu::Columns { .. } => line_menu(&mut rows, false, cx),
            ContextMenu::Rows { .. } => line_menu(&mut rows, true, cx),
            ContextMenu::SheetTab { sheet, .. } => sheet_menu(&mut rows, sheet, cx),
        }
        for hook in MENU_HOOKS {
            hook(&menu, &mut rows, cx);
        }

        // The menu scrolls when it is taller than the room there is.
        let room = window.viewport_size().height * 0.8;
        let list = div()
            .id("ctxmenu")
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .w(px(MENU_WIDTH))
            .max_h(room)
            .overflow_y_scroll()
            .p(px(4.0))
            .bg(c.surface_4)
            .border_1()
            .border_color(c.line)
            .rounded(px(5.0))
            .shadow(cx.theme().shadow())
            .flex()
            .flex_col()
            .children(rows.out);

        let close = state.clone();
        let close_right = state.clone();
        // The scrim takes the click that closes the menu, so that click does
        // not also land on the grid and move the selection.
        div()
            .id("ctx-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| close.edit(cx, |s| s.close_menu()))
            .on_mouse_down(MouseButton::Right, move |_, _, cx| close_right.edit(cx, |s| s.close_menu()))
            .child(
                deferred(anchored().position(at).snap_to_window_with_margin(px(8.0)).child(list))
                    .with_priority(crate::floating::layer::MENU),
            )
            .into_any_element()
    }
}

/// How wide the menu is drawn, as the old stylesheet had it.
const MENU_WIDTH: f32 = 232.0;

/// A work package's rows for a menu, added at its end. Each looks at which
/// menu it is (`ContextMenu::Cells`, `SheetTab`, ...) and adds nothing to the
/// others. Paste Special is the exception: it belongs under Paste, so the
/// clipboard rows call `clipboard::context_menu` themselves.
type MenuHook = fn(&ContextMenu, &mut Rows, &App);

const MENU_HOOKS: [MenuHook; 7] = [
    crate::filter::context_menu,     // WP2
    crate::tables::context_menu,     // WP6
    crate::pivotpane::context_menu,  // WP4
    crate::chart::context_menu,      // WP3
    crate::notes::context_menu,      // WP7
    crate::audit::context_menu,      // WP10
    crate::review::context_menu,     // WP9
];

/// The rows of one menu, collected in order. Work packages add theirs with
/// `item`, `action` and `separator`.
pub struct Rows {
    shared: Shared,
    c: Colours,
    out: Vec<AnyElement>,
    next_id: usize,
}

impl Rows {
    fn new(shared: Shared, c: Colours) -> Self {
        Self { shared, c, out: Vec::new(), next_id: 0 }
    }

    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    /// A heading: what was right-clicked, or what the rows under it are about.
    pub fn header(&mut self, text: impl Into<SharedString>) {
        let c = self.c;
        self.out.push(
            div()
                .px(px(9.0))
                .pt(px(5.0))
                .pb(px(6.0))
                .text_size(px(10.5))
                .text_color(c.ink_faint)
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(text.into().to_uppercase())
                .into_any_element(),
        );
    }

    pub fn separator(&mut self) {
        let c = self.c;
        self.out.push(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(c.line).into_any_element());
    }

    /// A row with a glyph.
    pub fn item(
        &mut self,
        glyph: &'static str,
        label: impl Into<SharedString>,
        shortcut: Option<String>,
        enabled: bool,
        on: impl Fn(&Shared, &mut Window, &mut App) + 'static,
        cx: &App,
    ) {
        self.row(glyph, label.into(), shortcut, enabled, Rc::new(on), cx);
    }

    fn row(
        &mut self,
        glyph: &'static str,
        label: SharedString,
        shortcut: Option<String>,
        enabled: bool,
        on: Handler,
        cx: &App,
    ) {
        let c = self.c;
        let id = self.id();
        let shared = self.shared.clone();
        let lead = div()
            .w(px(16.0))
            .flex_none()
            .flex()
            .justify_center()
            .child(crate::icons::icon(glyph, 15.0, cx).text_color(c.accent));
        let mut row = div()
            .id(("ctx-item", id))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.0))
            .w_full()
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(3.0))
            .text_size(px(12.0))
            .text_color(c.ink)
            .child(lead)
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(label))
            .children(shortcut.map(|keys| {
                div().text_size(px(10.5)).text_color(c.ink_faint).whitespace_nowrap().child(keys)
            }));
        if enabled {
            row = row
                .hover(move |s| s.bg(c.accent_dim).text_color(c.accent_bright))
                .on_click(move |_, window, cx| {
                    shared.state.edit(cx, |s| s.close_menu());
                    on(&shared, window, cx);
                });
        } else {
            row = row.opacity(0.34);
        }
        self.out.push(row.into_any_element());
    }
}

// ---------------------------------------------------------------- menus

impl Rows {
    /// The workspace the menu belongs to.
    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// A row that runs an action, with the shortcut the keymap binds to it.
    pub fn action(&mut self, glyph: &'static str, label: &'static str, action: Action, cx: &App) {
        let shortcut = self.shared.state.read(cx).keys.binding(action);
        self.item(glyph, label, shortcut, true, move |shared, window, cx| run_action(shared, action, window, cx), cx);
    }

    /// The clipboard rows every menu on the grid starts with.
    fn clipboard(&mut self, cx: &App) {
        self.action("cut", "Cut", Action::Cut, cx);
        self.action("copy", "Copy", Action::Copy, cx);
        self.action("paste", "Paste", Action::Paste, cx);
        crate::clipboard::paste_rows(self, cx); // WP12: Paste Special
        self.separator();
    }
}

/// On a cell or a range.
fn cells_menu(rows: &mut Rows, cx: &App) {
    let filtering = rows.shared.state.read(cx).sheet_ref().filter.is_some();
    rows.clipboard(cx);
    rows.item("rows-insert", "Insert Cells, Shift Down", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.insert_cells(true)), cx);
    rows.item("cols-insert", "Insert Cells, Shift Right", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.insert_cells(false)), cx);
    rows.item("trash", "Delete Cells, Shift Up", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.delete_cells(true)), cx);
    rows.item("trash", "Delete Cells, Shift Left", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.delete_cells(false)), cx);
    rows.separator();
    rows.item("rows-insert", "Insert Rows", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.insert_rows()), cx);
    rows.item("cols-insert", "Insert Columns", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.insert_cols()), cx);
    rows.item("trash", "Delete Rows", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.delete_rows()), cx);
    rows.item("trash", "Delete Columns", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.delete_cols()), cx);
    rows.action("clear", "Clear Contents", Action::Delete, cx);
    rows.separator();
    rows.item("sort-asc", "Sort A to Z", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.sort(true)), cx);
    rows.item("sort-desc", "Sort Z to A", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.sort(false)), cx);
    rows.item("filter", if filtering { "Clear Filter" } else { "Filter" }, None, true, |shared, _, cx| {
        shared.state.edit(cx, |s| s.toggle_filter())
    }, cx);
    rows.separator();
    rows.action("text-styles", "Format Cells...", Action::FormatCells, cx);
    rows.item("tag", "Define Name...", None, true, |shared, _, cx| {
        shared.state.edit(cx, |s| s.dialog = Some(Dialog::DefineName))
    }, cx);
}

/// On column letters, or on row numbers when `rows_menu`.
fn line_menu(rows: &mut Rows, rows_menu: bool, cx: &App) {
    rows.clipboard(cx);
    rows.item("rows-insert", "Insert", None, true, move |shared, _, cx| {
        shared.state.edit(cx, |s| if rows_menu { s.insert_rows() } else { s.insert_cols() })
    }, cx);
    rows.item("trash", "Delete", None, true, move |shared, _, cx| {
        shared.state.edit(cx, |s| if rows_menu { s.delete_rows() } else { s.delete_cols() })
    }, cx);
    rows.action("clear", "Clear Contents", Action::Delete, cx);
    rows.separator();
    rows.action("text-styles", "Format Cells...", Action::FormatCells, cx);
    rows.item("column-settings", if rows_menu { "Row Height..." } else { "Column Width..." }, None, true, move |shared, _, cx| {
        shared.state.edit(cx, |s| s.dialog = Some(if rows_menu { Dialog::RowHeight } else { Dialog::ColumnWidth }))
    }, cx);
    rows.item("eye-off", "Hide", None, true, move |shared, _, cx| shared.state.edit(cx, |s| s.hide(rows_menu)), cx);
    rows.item("eye", "Unhide", None, true, move |shared, _, cx| shared.state.edit(cx, |s| s.unhide(rows_menu)), cx);
}

/// On a sheet's tab.
fn sheet_menu(rows: &mut Rows, sheet: usize, cx: &App) {
    let count = rows.shared.state.read(cx).book.sheets().len();
    let name = rows.shared.state.read(cx).book.sheets().get(sheet).map(|s| s.name.clone()).unwrap_or_default();
    rows.header(name);
    rows.item("plus", "Insert Sheet", None, true, |shared, _, cx| shared.state.edit(cx, |s| s.add_sheet()), cx);
    rows.item("trash", "Delete", None, count > 1, move |shared, _, cx| shared.state.edit(cx, |s| s.delete_sheet(sheet)), cx);
    rows.item("text-styles", "Rename", None, true, move |shared, _, cx| {
        shared.state.edit(cx, |s| s.dialog = Some(Dialog::RenameSheet(sheet)))
    }, cx);
    rows.separator();
    rows.item("caret-left", "Move Left", None, sheet > 0, move |shared, _, cx| {
        shared.state.edit(cx, |s| s.move_sheet(sheet, sheet - 1))
    }, cx);
    rows.item("caret-right", "Move Right", None, sheet + 1 < count, move |shared, _, cx| {
        shared.state.edit(cx, |s| s.move_sheet(sheet, sheet + 1))
    }, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_has_a_position_to_open_at() {
        let menu = ContextMenu::SheetTab { x: 10.0, y: 20.0, sheet: 1 };
        assert_eq!(menu.position(), (10.0, 20.0));
        assert_eq!(ContextMenu::Cells { x: 3.0, y: 4.0 }.position(), (3.0, 4.0));
    }
}
