//! The root view: the window's layout, the status bar, the timers that keep
//! the workbook safe, and the keyboard.
//!
//! See `ARCHITECTURE.md` beside this file for how the pieces fit.
//!
//! ```text
//!   Workspace (this file, root view, key context "Workspace")
//!   +- ribbon::TitleBar        chrome::drag_region + chrome::window_buttons
//!   +- ribbon::Ribbon          tab strip and the ribbon body
//!   +- formulabar::FormulaBar  name box, fx, the active cell's text
//!   +- grid::Grid              the sheet (key context "Grid")
//!   +- sheettabs::SheetTabs    the sheets of the workbook
//!   +- status bar              (here)
//!   +- overlays, each a view that draws only while its state says so:
//!        backstage, context menu, dialogs, welcome
//! ```

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, MouseButton, Render, Window,
    div, prelude::*, px,
};

use crate::controls::TextInput;
use crate::keymap::{self, Action, Run};
use crate::settings::Settings;
use crate::state::{AppState, BackstagePage, Dialog, Edit, PendingAction};
use crate::theme::{self, ActiveTheme, metrics, text};
use alterion_shell::keymap::Cancel;

/// The handles every view is built with.
///
/// The workbook's state, the two places a cell's text can be typed (which
/// `editing` keeps in step), and the grid's focus, which everything hands the
/// keyboard back to when it is done with it.
#[derive(Clone)]
pub struct Shared {
    pub state: Entity<AppState>,
    pub cell_input: Entity<TextInput>,
    pub bar_input: Entity<TextInput>,
    pub grid_focus: FocusHandle,
}

/// The welcome pages read and answer through the workbook's state.
impl crate::welcome::WelcomeHost for Shared {
    fn greeting(&self, cx: &App) -> Option<crate::welcome::Greeting> {
        self.state.read(cx).greetings.first().copied()
    }

    fn acknowledge_licence(&self, cx: &mut App) {
        self.state.edit(cx, |s| s.acknowledge_licence());
    }

    fn answered(&self, cx: &mut App) {
        self.state.edit(cx, |s| s.greeting_answered());
    }

    fn patch_notes(&self, cx: &App) -> bool {
        self.state.read(cx).patch_notes
    }

    fn set_patch_notes(&self, on: bool, cx: &mut App) {
        self.state.edit(cx, |s| s.patch_notes = on);
    }

    fn support_page(&self, cx: &App) -> bool {
        self.state.read(cx).support_page
    }

    fn set_support_page(&self, on: bool, cx: &mut App) {
        self.state.edit(cx, |s| s.support_page = on);
    }
}

pub struct Workspace {
    shared: Shared,
    title_bar: Entity<crate::ribbon::TitleBar>,
    ribbon: Entity<crate::ribbon::Ribbon>,
    formula_bar: Entity<crate::formulabar::FormulaBar>,
    grid: Entity<crate::grid::Grid>,
    tabs: Entity<crate::sheettabs::SheetTabs>,
    backstage: Entity<crate::backstage::Backstage>,
    context_menu: Entity<crate::contextmenu::ContextMenuHost>,
    dialogs: Entity<crate::dialogs::DialogHost>,
    welcome: Entity<crate::welcome::Welcome<Shared>>,
    /// The preferences as last written, so they are saved only when they
    /// actually differ. Seeded from the file rather than from the state; see
    /// the note where it is compared.
    written: Settings,
    /// The keymap as last handed to gpui, so bindings are reinstalled only
    /// when the keyboard page changed one.
    installed_keys: keymap::Keymap,
    /// Whether the first frame has been seen.
    reported_ready: bool,
    /// Something outside asked for this window (a workbook handed over by a
    /// later launch), so it should come to the front on the next render.
    come_forward: bool,
}

impl Workspace {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cell_input = cx.new(|cx| TextInput::overlay("", cx));
        let bar_input = cx.new(|cx| TextInput::new("", cx));
        let shared = Shared { state: state.clone(), cell_input: cell_input.clone(), bar_input: bar_input.clone(), grid_focus: cx.focus_handle() };

        for (input, from_bar) in [(cell_input, false), (bar_input, true)] {
            let shared = shared.clone();
            cx.subscribe_in(&input, window, move |_, _, event, window, cx| {
                crate::editing::on_event(&shared, from_bar, *event, window, cx)
            })
            .detach();
        }

        // Every write to the state redraws the window. Settings and the
        // keymap ride on the same notification, so a change to either is
        // noticed wherever it came from.
        cx.observe(&state, |this, _, cx| {
            this.after_state_changed(cx);
            cx.notify();
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify()).detach();
        // The account page belongs to the provider, so coming back to this
        // window is the moment to read the account's details again.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.account_maybe_changed(cx);
            }
        })
        .detach();
        crate::chrome::guard_close(
            {
                let state = state.clone();
                move |_, cx| {
                    state.edit(cx, |s| s.guard(PendingAction::Quit));
                    state.read(cx).quit_requested
                }
            },
            window,
            cx,
        );

        let keys = state.read(cx).keys.clone();
        alterion_shell::keymap::install(&keys, fixed_bindings, |action| Box::new(Run(action)), cx);

        let this = Self {
            title_bar: cx.new(|cx| crate::ribbon::TitleBar::new(&shared, window, cx)),
            ribbon: cx.new(|cx| crate::ribbon::Ribbon::new(&shared, window, cx)),
            formula_bar: cx.new(|cx| crate::formulabar::FormulaBar::new(&shared, window, cx)),
            grid: cx.new(|cx| crate::grid::Grid::new(&shared, window, cx)),
            tabs: cx.new(|cx| crate::sheettabs::SheetTabs::new(&shared, window, cx)),
            backstage: cx.new(|cx| crate::backstage::Backstage::new(&shared, window, cx)),
            context_menu: cx.new(|cx| crate::contextmenu::ContextMenuHost::new(&shared, window, cx)),
            dialogs: cx.new(|cx| crate::dialogs::DialogHost::new(&shared, window, cx)),
            welcome: cx.new(|_| crate::welcome::Welcome::new(shared.clone())),
            shared,
            written: Settings::load(),
            installed_keys: keys,
            reported_ready: false,
            come_forward: false,
        };
        this.start_timers(cx);

        // Work left behind by a session that never finished is offered back
        // once, at the start, rather than silently loaded over whatever was
        // opened.
        if let Some(found) = crate::recovery::find_abandoned().into_iter().next() {
            state.edit(cx, |s| s.dialog = Some(Dialog::Recover(found)));
        }
        this
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    /// Preferences and the keymap, after anything wrote to the state.
    fn after_state_changed(&mut self, cx: &mut Context<Self>) {
        // Preferences are written whenever they actually differ from what is
        // on disk, rather than by each control that changes one remembering
        // to ask. Scattering the call is how a new setting silently fails to
        // persist. Seeded from the file rather than from the state, because
        // start up already changes one preference: the version this copy last
        // ran as is recorded before the first frame.
        let current = self.state().read(cx).settings();
        if current != self.written {
            current.save();
            self.written = current;
        }
        let keys = self.state().read(cx).keys.clone();
        if keys != self.installed_keys {
            alterion_shell::keymap::install(&keys, fixed_bindings, |action| Box::new(Run(action)), cx);
            self.installed_keys = keys;
        }
        // Once the unsaved changes question has been answered, the window
        // closes for real.
        if self.state().read(cx).quit_requested {
            cx.quit();
        }
    }

    /// Read the account's details again when this window comes back to the
    /// front, but only when somebody was sent to the provider's account page
    /// or it has been a while. The window gains the focus for a dozen
    /// reasons and none of the others is worth a request.
    fn account_maybe_changed(&mut self, cx: &mut Context<Self>) {
        let due = {
            let read = self.state().read(cx);
            read.session.is_some()
                && (read.account_page_opened
                    || read
                        .account_checked_at
                        .is_none_or(|at| at.elapsed() >= crate::state::ACCOUNT_RECHECK))
        };
        if !due {
            return;
        }
        let state = self.state().clone();
        state.edit(cx, |s| {
            s.account_page_opened = false;
            s.account_checked_at = Some(std::time::Instant::now());
        });
        crate::account::refresh_account(&state, cx);
    }

    fn start_timers(&self, cx: &mut Context<Self>) {
        // Snapshot the workbook on a timer so that a crash, a kill, or a power
        // cut costs at most one interval of work. Nothing is written while the
        // workbook matches its file.
        every(cx, Duration::from_secs(crate::recovery::INTERVAL_SECONDS), |this, cx| {
            this.state().read(cx).snapshot();
        });

        // Workbooks handed over by later launches. The last one only, because
        // they are all a request to open a workbook and only one is open at a
        // time.
        every(cx, Duration::from_millis(HANDOFF_POLL_MILLIS), |this, cx| {
            let Some(crate::handoff::Handed::Path(path)) = crate::handoff::arrivals().pop() else {
                return;
            };
            // Through the guard, not around it: a workbook arriving from the
            // file manager may not throw away unsaved work either.
            this.state().edit(cx, |s| s.guard(crate::state::PendingAction::Open(path)));
            this.come_forward = true;
            cx.notify();
        });

        // Look for a newer release once, quietly, and only if that has been
        // asked for. After a moment, so a slow name resolution is not the
        // first thing a start up does.
        cx.spawn(async move |this, cx| {
            alterion_shell::updates::sweep_previous();
            cx.background_executor()
                .timer(Duration::from_secs(alterion_shell::updates::STARTUP_DELAY_SECONDS))
                .await;
            let _ = this.update(cx, |this, cx| {
                let state = this.state().clone();
                crate::updates::ask_in_background(&state, cx);
            });
        })
        .detach();
    }

    /// Open the workbook named on the command line once the first frame has
    /// been drawn. The launcher is told the window is ready by `main`, before
    /// the window opens, so nothing here answers to it.
    fn after_first_frame(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.reported_ready {
            return;
        }
        self.reported_ready = true;
        let state = self.state().clone();
        window.on_next_frame(move |_, cx| {
            crate::applog::applog!("window: first frame drawn");
            state.edit(cx, |s| s.splash = false);
            // The workbook named on the command line is opened after the
            // first paint, not during it, so a large workbook's parse is never
            // what keeps the window black.
            if let Some(what) = crate::state::asked_for_on_the_command_line() {
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(350)).await;
                    cx.update(|cx| state.edit(cx, |s| s.open_what_was_asked(what)));
                })
                .detach();
            }
        });
    }

    fn run(&mut self, Run(action): &Run, window: &mut Window, cx: &mut Context<Self>) {
        if self.something_modal(cx) {
            crate::applog::applog_verbose!("key: {action:?} swallowed, something modal is up");
            return;
        }
        crate::applog::applog_verbose!("key: {action:?}");
        let shared = self.shared.clone();
        run_action(&shared, *action, window, cx);
    }

    /// Never steal keys while a dialog or a menu is up, or while a start up
    /// page is waiting to be answered: nothing behind one of those is meant to
    /// be reachable, and a shortcut would reach it.
    fn something_modal(&self, cx: &App) -> bool {
        let s = self.state().read(cx);
        s.dialog.is_some() || s.backstage.is_some() || s.context_menu.is_some() || !s.greetings.is_empty()
    }

    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *cx.colours();
        let needs_calc = self.state().read(cx).book.needs_calc();
        let (status, zoom, available, dirty, summary, editing) = {
            let s = self.state().read(cx);
            (
                s.status.clone(),
                s.zoom,
                s.update_found.as_ref().map(|found| found.version.clone()),
                s.dirty(),
                s.selection_summary(),
                s.editing.as_ref().map(|e| e.enter_mode),
            )
        };
        let mode = match editing {
            Some(true) => "Enter",
            Some(false) => "Edit",
            None => "Ready",
        };

        let chip = |text: String| div().whitespace_nowrap().child(text);
        let zoom_button = |id: &'static str, glyph: &'static str, inward: bool, state: Entity<AppState>| {
            div()
                .id(id)
                .tooltip(crate::controls::Tooltip::text(if inward { "Zoom In" } else { "Zoom Out" }))
                .w(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .hover(move |s| s.bg(c.hover).text_color(c.accent_bright))
                .on_click(move |_, _, cx| state.edit(cx, |s| if inward { s.zoom_in() } else { s.zoom_out() }))
                .child(glyph)
        };
        let update_state = self.state().clone();

        div()
            .h(px(metrics::STATUS_BAR_H))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(10.0))
            .bg(c.surface_2)
            .border_t_1()
            .border_color(c.line)
            .text_size(px(text::SMALL))
            .text_color(c.ink_soft)
            .child(chip(mode.into()))
            .child(chip(status))
            .when(dirty, |bar| bar.child(chip("Unsaved changes".into())))
            .when(needs_calc, |bar| bar.child(chip("Calculate".into())))
            .child(div().flex_1())
            // What Excel puts here: the sum, average and count of what is
            // selected, once more than one cell is.
            .when_some(summary, |bar, (count, numbers, sum)| {
                bar.when(numbers > 0, |bar| {
                    bar.child(chip(format!("Average: {}", figure(sum / numbers as f64))))
                })
                .child(chip(format!("Count: {count}")))
                .when(numbers > 0, |bar| bar.child(chip(format!("Sum: {}", figure(sum)))))
            })
            // Quiet, and out of the way. A new version is worth knowing about
            // and is not worth a modal in front of somebody's work.
            .when_some(available, |bar, version| {
                bar.child(
                    div()
                        .id("update-chip")
                        .text_color(c.accent_bright)
                        .hover(|s| s.underline())
                        .tooltip(crate::controls::Tooltip::text("A newer version is available"))
                        .on_click(move |_, _, cx| update_state.edit(cx, |s| s.dialog = Some(Dialog::UpdateAvailable)))
                        .child(format!("Version {version} available")),
                )
            })
            .child(
                div()
                    .flex()
                    .h(px(19.0))
                    .border_1()
                    .border_color(c.line)
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .child(zoom_button("zoom-out", "\u{2212}", false, self.state().clone()))
                    .child(
                        div()
                            .min_w(px(52.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_l_1()
                            .border_r_1()
                            .border_color(c.line)
                            .child(format!("{zoom}%")),
                    )
                    .child(zoom_button("zoom-in", "+", true, self.state().clone())),
            )
    }
}

/// A status bar figure: as General shows it, so the sum of a column of
/// prices does not read 1234.5000000000002.
fn figure(value: f64) -> String {
    aos_core::numfmt::format_value(&aos_core::Value::Number(value), "General", false).text
}

/// The bindings that are not part of the keymap: the text inputs' editing
/// keys, Escape for the workspace, and the grid's keys. Cleared and reinstalled with the
/// keymap, so they are built by a function rather than once.
fn fixed_bindings() -> Vec<gpui::KeyBinding> {
    let mut bindings = crate::controls::text_input_bindings();
    bindings.push(gpui::KeyBinding::new("escape", Cancel, Some(alterion_shell::keymap::CONTEXT)));
    // The grid's own keys: typing, moving, and the formatting shortcuts.
    // Bound in the grid's deeper key context, so they win over the keymap's
    // same keystroke while the grid has the keyboard.
    bindings.extend(crate::grid::bindings());
    bindings
}

/// How often to look for a workbook handed over by another launch. Slow
/// enough to cost nothing, quick enough that double clicking a file and
/// having the window answer feels like one action.
const HANDOFF_POLL_MILLIS: u64 = 250;

/// Run `tick` on the workspace every `interval` until the workspace is gone.
fn every(
    cx: &mut Context<Workspace>,
    interval: Duration,
    tick: impl Fn(&mut Workspace, &mut Context<Workspace>) + 'static,
) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(interval).await;
            if this.update(cx, |this, cx| tick(this, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self.state().read(cx).theme;
        theme::sync(choice, window, cx);
        self.after_first_frame(window, cx);
        if std::mem::take(&mut self.come_forward) {
            // Best effort: a window manager is entitled to refuse, and
            // Wayland compositors will mark the window as wanting attention
            // instead. The workbook still opens in this window, which is what
            // matters.
            window.activate_window();
        }

        let c = *cx.colours();
        let font = cx.theme().font.clone();
        let (backstage, dialog, menu, greeting, formula_bar) = {
            let s = self.state().read(cx);
            (
                s.backstage.is_some(),
                s.dialog.is_some(),
                s.context_menu.is_some(),
                !s.greetings.is_empty(),
                s.show_formula_bar,
            )
        };

        div()
            .id("workspace")
            .key_context(alterion_shell::keymap::CONTEXT)
            .on_action(cx.listener(Self::run))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                this.state().edit(cx, |s| {
                    s.context_menu = None;
                    s.marquee = None;
                })
            }))
            .capture_any_mouse_down(|event, window, cx| {
                if event.button == MouseButton::Left && crate::chrome::begin_resize(event.position, window) {
                    cx.stop_propagation();
                }
            })
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.bg)
            .text_color(c.ink)
            .font_family(font)
            .text_size(px(text::BODY))
            .border_1()
            .border_color(c.line_soft)
            // The backstage covers the window, so what is under it is not
            // drawn at all. The views keep their own state while they are not
            // drawn, so coming back finds them as they were.
            .when(!backstage, |root| {
                root.child(self.title_bar.clone())
                    .child(self.ribbon.clone())
                    .when(formula_bar, |root| root.child(self.formula_bar.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(self.grid.clone())
                            // The PivotTable Fields pane, at the grid's right (WP4).
                            .children(crate::pivotpane::pane(&self.state().read(cx).features.pivot, &self.shared, cx)),
                    )
                    .child(self.tabs.clone())
                    .child(self.status_bar(cx))
            })
            .when(backstage, |root| root.child(self.backstage.clone()))
            .when(menu, |root| root.child(self.context_menu.clone()))
            .when(dialog, |root| root.child(self.dialogs.clone()))
            // Last, so it sits over everything else. On a first run the
            // licence is the only thing on screen and nothing behind it is
            // reachable until it has been answered.
            .when(greeting, |root| root.child(self.welcome.clone()))
            .child(crate::chrome::resize_edges(window))
    }
}

/// Carry out one action, however it was asked for: a key, a ribbon button or
/// a menu row. Public so the ribbon and the context menus run exactly what
/// the keyboard runs.
pub fn run_action(shared: &Shared, action: Action, window: &mut Window, cx: &mut App) {
    let state = &shared.state;

    match action {
        Action::New => state.edit(cx, |s| s.backstage = Some(BackstagePage::New)),
        Action::Open => state.edit(cx, |s| s.backstage = Some(BackstagePage::Open)),
        Action::Save => state.edit(cx, |s| {
            if !s.save() {
                s.backstage = Some(BackstagePage::SaveAs);
            }
        }),
        Action::SaveAs => state.edit(cx, |s| s.backstage = Some(BackstagePage::SaveAs)),
        Action::Print => state.edit(cx, |s| s.backstage = Some(BackstagePage::Print)),
        Action::Export => state.edit(cx, |s| s.backstage = Some(BackstagePage::Export)),
        Action::CloseWorkbook => state.edit(cx, |s| s.guard(PendingAction::CloseWorkbook)),

        Action::Undo => state.edit(cx, |s| s.undo()),
        Action::Redo => state.edit(cx, |s| s.redo()),
        Action::Copy => crate::clipboard::copy(shared, false, cx),
        Action::Cut => crate::clipboard::copy(shared, true, cx),
        Action::Paste => crate::clipboard::paste(shared, cx),
        Action::Delete => state.edit(cx, |s| s.clear(aos_core::Clear::Contents)),
        Action::FillDown => state.edit(cx, |s| s.fill_down()),
        Action::FillRight => state.edit(cx, |s| s.fill_right()),
        Action::Find => state.edit(cx, |s| s.dialog = Some(Dialog::Find { replace: false })),
        Action::Replace => state.edit(cx, |s| s.dialog = Some(Dialog::Find { replace: true })),
        Action::GoTo => state.edit(cx, |s| s.dialog = Some(Dialog::GoTo)),

        Action::Bold => state.edit(cx, |s| s.toggle_bold()),
        Action::Italic => state.edit(cx, |s| s.toggle_italic()),
        Action::Underline => state.edit(cx, |s| s.toggle_underline()),
        Action::FormatCells => state.edit(cx, |s| s.dialog = Some(Dialog::Panel { key: crate::dialogs::formatcells::KEY, arg: 0 })),

        Action::AutoSum => state.edit(cx, |s| s.autosum("SUM")),
        Action::InsertFunction => state.edit(cx, |s| s.dialog = Some(Dialog::InsertFunction)),
        Action::Recalculate => state.edit(cx, |s| s.recalculate()),

        Action::ZoomIn => state.edit(cx, |s| s.zoom_in()),
        Action::ZoomOut => state.edit(cx, |s| s.zoom_out()),

        // The work packages' commands, each carried out in its own file.
        Action::ToggleFilter => crate::filter::run(shared, action, window, cx),
        Action::InsertChart => crate::chart::run(shared, action, window, cx),
        Action::InsertPivotTable => crate::pivotpane::run(shared, action, window, cx),
        Action::InsertTable => crate::tables::run(shared, action, window, cx),
        Action::NewNote | Action::InsertLink => crate::notes::run(shared, action, window, cx),
        Action::Spelling => crate::review::run(shared, action, window, cx),
        Action::NameManager => crate::audit::run(shared, action, window, cx),
        Action::PasteSpecial => crate::clipboard::run(shared, action, window, cx),
    }
    // Whatever ran, the keyboard belongs to the grid afterwards unless the
    // action opened something that took it.
    if state.read(cx).editing.is_none() && window.focused(cx).is_none() {
        window.focus(&shared.grid_focus, cx);
    }
}

/// What the window's close button and the window manager's close do: ask
/// about unsaved work first, as Quit does.
pub fn ask_to_quit(state: &Entity<AppState>) -> impl Fn(&mut Window, &mut App) + 'static {
    let state = state.clone();
    move |_, cx| state.edit(cx, |s| s.guard(PendingAction::Quit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bar_figures_are_shown_as_general_shows_them() {
        assert_eq!(figure(0.1 + 0.2), "0.3");
        assert_eq!(figure(1234.5), "1234.5");
    }
}
