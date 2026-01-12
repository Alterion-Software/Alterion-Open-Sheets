//! The sheet tabs along the bottom: pick, add, rename, delete, reorder.
//!
//! A click picks a sheet, a double click renames it, a right click opens its
//! menu, and dragging a tab along the row and letting go over another moves
//! it there. The `+` at the end adds a sheet after the one on screen.

use gpui::{Context, Entity, MouseButton, Render, Window, div, prelude::*, px};

use crate::controls::Tooltip;
use crate::state::{AppState, ContextMenu, Dialog, Edit, Step};
use crate::theme::{ActiveTheme, text};
use crate::workspace::Shared;

pub struct SheetTabs {
    shared: Shared,
    /// The tab a press started on, while the button is down.
    dragging: Option<usize>,
}

impl SheetTabs {
    pub fn new(shared: &Shared, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&shared.state, |_, _, cx| cx.notify()).detach();
        Self { shared: shared.clone(), dragging: None }
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }
}

impl Render for SheetTabs {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let (names, colours, active) = {
            let s = self.state().read(cx);
            (
                s.book.sheets().iter().map(|sheet| sheet.name.clone()).collect::<Vec<_>>(),
                s.book.sheets().iter().map(|sheet| sheet.tab_color).collect::<Vec<_>>(),
                s.sheet,
            )
        };
        let dragging = self.dragging;

        let tabs = names.into_iter().enumerate().map(|(index, name)| {
            let picked = index == active;
            let shared = self.shared.clone();
            let menu = self.state().clone();
            let colour = colours[index].map(crate::grid::rgb);
            div()
                .id(("sheet-tab", index))
                .h_full()
                .flex()
                .items_center()
                .px(px(14.0))
                .border_r_1()
                .border_color(c.line)
                .cursor_pointer()
                .when(picked, |tab| tab.bg(c.paper).text_color(c.accent_bright).font_weight(gpui::FontWeight::SEMIBOLD))
                .when(!picked, |tab| tab.text_color(c.ink_soft).hover(move |s| s.bg(c.hover).text_color(c.ink)))
                .when(dragging.is_some_and(|from| from != index), |tab| tab.border_l_2().border_color(c.accent_line))
                .when_some(colour, |tab, colour| tab.border_b_2().border_color(colour))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        let state = this.state().clone();
                        if state.read(cx).editing.is_some()
                            && !crate::editing::commit(&this.shared, Step::Stay, window, cx)
                        {
                            return;
                        }
                        if event.click_count >= 2 {
                            state.edit(cx, |s| s.dialog = Some(Dialog::RenameSheet(index)));
                            return;
                        }
                        state.edit(cx, |s| s.select_sheet(index));
                        this.dragging = Some(index);
                        window.focus(&shared.grid_focus, cx);
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(from) = this.dragging.take()
                            && from != index
                        {
                            this.state().edit(cx, |s| s.move_sheet(from, index));
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                    let (x, y) = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
                    menu.edit(cx, |s| {
                        s.select_sheet(index);
                        s.context_menu = Some(ContextMenu::SheetTab { x, y, sheet: index });
                    });
                })
                .child(name)
        });

        let add = self.state().clone();
        div()
            .flex_none()
            .h(px(26.0))
            .flex()
            .items_center()
            .bg(c.surface_2)
            .border_t_1()
            .border_color(c.line)
            .text_size(px(text::BODY))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dragging = None;
                    cx.notify();
                }),
            )
            .child(div().w(px(8.0)))
            .child(div().id("sheet-tabs").h_full().flex().overflow_x_scroll().children(tabs))
            .child(
                div()
                    .id("sheet-add")
                    .w(px(26.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.0))
                    .text_color(c.ink_soft)
                    .hover(move |s| s.bg(c.hover).text_color(c.accent_bright))
                    .tooltip(Tooltip::text("New Sheet"))
                    .on_click(move |_, _, cx| add.edit(cx, |s| s.add_sheet()))
                    .child("+"),
            )
            .child(div().flex_1())
    }
}
