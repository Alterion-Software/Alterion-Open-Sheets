//! The clipboard: Copy, Cut and Paste between this application and every
//! other program, Paste Special and the paste options, Format Painter, and
//! the copy marquee's marching ants.
//!
//! Owned by WP12. What a paste does to the workbook is `aos_core::paste`;
//! this file decides what is pasted from where. A copy goes on the system
//! clipboard twice over, as tab-separated text and as an HTML table with its
//! looks (Excel's own flavours), and is kept here with its formulas, notes and
//! rules for a paste inside this application.
//!
//! ```text
//!   Copy ──> s.clip (cells) + Ui::carried (notes, rules, merges, widths)
//!        └─> system clipboard: text/plain (TSV) + text/html (styled table)
//!   Paste ─> ours?  paste_special(clip, carried)       one undo step
//!            html?  paste_special(clip_from_html)      one undo step
//!            text   paste_text_into (typed, tiled)     one undo step
//! ```

use std::cell::Cell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use alterion_shell::ribbon::{SMALL, col};
use aos_core::paste::{Carried, Paste, PasteSpecial, parse_html};
use aos_core::{CellRef, Clear, Clip, MAX_COLS, MAX_ROWS, Range};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, DispatchPhase, Global, Hsla, MouseButton, MouseDownEvent,
    Pixels, Point, Window, fill, point, px, size,
};

use crate::contextmenu::Rows;
use crate::controls::MenuOption;
use crate::grid::Frame;
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Dialog, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// Whether Paste Special is offered (its key, its menu row).
pub const READY: bool = true;

/// Two presses of Format Painter closer than this are a double click, which
/// keeps it on until Escape or another press.
const DOUBLE_CLICK: Duration = Duration::from_millis(450);

/// How often the marching ants take a step.
const TICK: Duration = Duration::from_millis(160);

/// The paste options a menu offers, Excel's most used ones: glyph, label,
/// what is pasted, and whether it is transposed.
const OPTIONS: [(&str, &str, Paste, bool); 5] = [
    ("paste", "Keep Source Formatting", Paste::All, false),
    ("hash", "Values", Paste::Values, false),
    ("function", "Formulas", Paste::Formulas, false),
    ("move", "Transpose", Paste::All, true),
    ("format-painter", "Formatting", Paste::Formats, false),
];

/// What the clipboard keeps between frames: what the last copy carries
/// besides its cells, Format Painter when it is armed, and the last paste,
/// for its options button.
#[derive(Debug, Default)]
pub struct Ui {
    carried: Option<Carried>,
    painter: Option<Painter>,
    /// When Format Painter was last pressed, to tell a double click.
    painter_pressed: Option<Instant>,
    last: Option<LastPaste>,
    /// Where the paste options menu opens, under its button, in window
    /// coordinates; None while the button is not drawn.
    options_at: Cell<Option<(f32, f32)>>,
    /// A step of the marching ants is on its way.
    ticking: Cell<bool>,
}

/// Format Painter, armed: the look it carries and where it came from.
#[derive(Debug)]
struct Painter {
    sheet: usize,
    range: Range,
    clip: Clip,
    carried: Carried,
    /// Double clicked: it stays on after painting.
    sticky: bool,
}

/// The last paste, which a choice from its options replaces while nothing
/// else has changed.
#[derive(Debug, Clone, Copy)]
struct LastPaste {
    generation: u64,
    sheet: usize,
    /// The selection it was pasted into, and the cells it covered.
    target: Range,
    covered: Range,
}

/// The handles, for menus, listeners and timers that are handed only the
/// app. Set by everything that is handed them.
struct Host(Shared);

impl Global for Host {}

fn remember(shared: &Shared, cx: &mut App) {
    if !cx.has_global::<Host>() {
        cx.set_global(Host(shared.clone()));
    }
}

/// Paste Special (a menu of the paste options and the dialog) and Format
/// Painter, in Home's Clipboard group.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    if slot != Slot::HomeClipboard {
        return Vec::new();
    }
    let mut options = vec![MenuOption::new("paste", "Paste Special...", "dialog"), MenuOption::separator()];
    options.extend(OPTIONS.iter().enumerate().map(|(i, (glyph, label, _, _))| MenuOption::new(glyph, label, &i.to_string())));
    options.extend([
        MenuOption::new("borders", "No Borders", "no-borders"),
        MenuOption::new("column-settings", "Keep Source Column Widths", "widths"),
        MenuOption::new("hash", "Values & Number Formatting", "values-numbers"),
        MenuOption::new("hash", "Values & Source Formatting", "values-looks"),
    ]);
    if linkable(k.host.state.read(cx)) {
        options.push(MenuOption::new("link", "Paste Link", "link"));
    }
    let menu = k.menu(("home-paste-special", "paste"), "Paste Special", SMALL, options, pick, cx);
    let painter = k.small("home-format-painter", "format-painter", "Format Painter", true, press_painter, cx);
    vec![col(vec![menu, painter])]
}

/// A choice from the ribbon's Paste Special menu.
fn pick(shared: &Shared, value: &str, _: &mut Window, cx: &mut App) {
    let paste = match value {
        "dialog" => return open_dialog(shared, cx),
        "link" => return paste_link(shared, cx),
        "no-borders" => Paste::AllExceptBorders,
        "widths" => Paste::KeepSourceColumnWidths,
        "values-numbers" => Paste::ValuesAndNumberFormats,
        "values-looks" => Paste::ValuesAndSourceFormatting,
        i => {
            let Some((_, _, paste, transpose)) = i.parse::<usize>().ok().and_then(|i| OPTIONS.get(i)) else { return };
            return paste_special(shared, PasteSpecial { transpose: *transpose, ..PasteSpecial::new(*paste) }, cx);
        }
    };
    paste_special(shared, PasteSpecial::new(paste), cx);
}

/// Paste Special and the paste options, under Paste in every right-click
/// menu on the grid.
pub fn paste_rows(rows: &mut Rows, cx: &App) {
    rows.action("paste", "Paste Special...", Action::PasteSpecial, cx);
    options_rows(rows, cx);
}

/// The paste options: the same paste again, made differently.
fn options_rows(rows: &mut Rows, cx: &App) {
    rows.header("Paste Options");
    for (glyph, label, paste, transpose) in OPTIONS {
        let how = PasteSpecial { transpose, ..PasteSpecial::new(paste) };
        rows.item(glyph, label, None, true, move |shared, _, cx| paste_special(shared, how, cx), cx);
    }
    let link = cx.try_global::<Host>().is_some_and(|h| linkable(h.0.state.read(cx)));
    rows.item("link", "Paste Link", None, link, |shared, _, cx| paste_link(shared, cx), cx);
}

/// Whether what was copied here can be linked to.
fn linkable(s: &AppState) -> bool {
    s.clip.is_some() && s.features.clipboard.carried.as_ref().is_some_and(Carried::linkable)
}

/// The marching ants around what Copy, Cut and Format Painter took, and the
/// paste options button beside what was just pasted.
pub fn paint_overlay(ui: &Ui, s: &AppState, frame: &Frame, window: &mut Window, cx: &mut App) {
    let c = *cx.colours();
    let (ox, oy) = frame.local(point(px(0.0), px(0.0)));
    let at = move |x: f32, y: f32| point(px(x - ox), px(y - oy));
    let marked = [s.marquee, ui.painter.as_ref().map(|p| (p.sheet, p.range))];
    let mut marching = false;
    for (_, range) in marked.into_iter().flatten().filter(|(sheet, _)| *sheet == s.sheet) {
        marching = true;
        if let Some(r) = frame.rect_of(range) {
            ants(r, &at, c.accent_bright, c.paper, window);
        }
    }
    ui.options_at.set(None);
    if let Some(last) = ui.last
        && last.generation == s.book.generation()
        && last.sheet == s.sheet
        && s.editing.is_none()
        && let Some((x, y, w, h)) = frame.rect_of(last.covered)
    {
        let (bx, by) = (x + w + 2.0, y + h + 2.0);
        let bounds = Bounds::new(at(bx, by), size(px(24.0), px(18.0)));
        window.paint_quad(gpui::quad(bounds, px(3.0), c.surface_2, px(1.0), c.line, gpui::BorderStyle::Solid));
        clipboard_glyph(&at, (bx, by), c.ink_soft, window);
        ui.options_at.set(Some((f32::from(bounds.origin.x), f32::from(bounds.bottom()))));
        window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || e.button != MouseButton::Left || !bounds.contains(&e.position) {
                return;
            }
            cx.stop_propagation();
            if let Some(state) = cx.try_global::<Host>().map(|h| h.0.state.clone()) {
                state.update(cx, |s, cx| {
                    options_key(s);
                    cx.notify();
                });
            }
        });
    }
    if marching && !ui.ticking.get() {
        ui.ticking.set(true);
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(TICK).await;
            cx.update(|cx| {
                if let Some(host) = cx.try_global::<Host>() {
                    host.0.state.read(cx).features.clipboard.ticking.set(false);
                }
                let _ = handle.update(cx, |_, window, _| window.refresh());
            });
        })
        .detach();
    }
}

/// A marquee of dashes that march around a range, as Excel's do: a line of
/// paper under dashes of ink, the dashes a step further on each tick.
fn ants((x, y, w, h): (f32, f32, f32, f32), at: &impl Fn(f32, f32) -> Point<Pixels>, ink: Hsla, paper: Hsla, window: &mut Window) {
    const DASH: f32 = 4.0;
    const WIDTH: f32 = 2.0;
    static START: OnceLock<Instant> = OnceLock::new();
    let steps = START.get_or_init(Instant::now).elapsed().as_millis() / TICK.as_millis();
    let phase = (steps % (2 * DASH as u128)) as f32;
    let (x0, y0, x1, y1) = (x - 1.0, y - 1.0, x + w - WIDTH + 1.0, y + h - WIDTH + 1.0);
    // Each side as it is walked clockwise: where it starts, which way it
    // goes, and how long it is.
    let sides = [
        ((x0, y0), (1.0, 0.0), x1 - x0),
        ((x1, y0), (0.0, 1.0), y1 - y0),
        ((x1, y1), (-1.0, 0.0), x1 - x0),
        ((x0, y1), (0.0, -1.0), y1 - y0),
    ];
    let mut walked = 0.0;
    for ((sx, sy), (dx, dy), len) in sides {
        let line = |from: f32, to: f32| {
            let (ax, ay) = (sx + dx * from, sy + dy * from);
            let (bx, by) = (sx + dx * to, sy + dy * to);
            Bounds::new(at(ax.min(bx), ay.min(by)), size(px((bx - ax).abs() + WIDTH), px((by - ay).abs() + WIDTH)))
        };
        window.paint_quad(fill(line(0.0, len), paper));
        let mut d = -((walked - phase).rem_euclid(2.0 * DASH));
        while d < len {
            let (from, to) = (d.max(0.0), (d + DASH).min(len));
            if to > from {
                window.paint_quad(fill(line(from, to), ink));
            }
            d += 2.0 * DASH;
        }
        walked += len;
    }
}

/// The paste options button's face: a small clipboard.
fn clipboard_glyph(at: &impl Fn(f32, f32) -> Point<Pixels>, (x, y): (f32, f32), ink: Hsla, window: &mut Window) {
    let board = Bounds::new(at(x + 8.0, y + 3.0), size(px(9.0), px(12.0)));
    window.paint_quad(gpui::quad(board, px(1.0), gpui::transparent_black(), px(1.0), ink, gpui::BorderStyle::Solid));
    window.paint_quad(fill(Bounds::new(at(x + 10.0, y + 2.0), size(px(5.0), px(3.0))), ink));
}

/// Open the paste options menu under its button, if the button is showing,
/// as pressing Ctrl does in Excel. True when it opened.
pub fn options_key(s: &mut AppState) -> bool {
    let Some((x, y)) = s.features.clipboard.options_at.get() else { return false };
    s.context_menu = Some(ContextMenu::Cells { x: f64::from(x), y: f64::from(y) });
    true
}

/// Escape: Format Painter put down and the paste options button gone.
pub fn cancel(s: &mut AppState) {
    s.features.clipboard.painter = None;
    s.features.clipboard.last = None;
}

/// Format Painter's button: one press arms it for one paint, a double click
/// keeps it on, and a press while it is on puts it down.
fn press_painter(shared: &Shared, _: &mut Window, cx: &mut App) {
    remember(shared, cx);
    shared.state.edit(cx, |s| {
        let ui = &mut s.features.clipboard;
        let double = ui.painter_pressed.is_some_and(|t| t.elapsed() < DOUBLE_CLICK);
        ui.painter_pressed = Some(Instant::now());
        if let Some(p) = ui.painter.as_mut() {
            if double {
                p.sticky = true;
            } else {
                cancel(s);
            }
            return;
        }
        let sheet = s.sheet;
        let range = clip_to_used(s, s.selection.current());
        let clip = s.book.copy(sheet, range);
        let carried = s.book.carry(sheet, range);
        s.features.clipboard.painter = Some(Painter { sheet, range, clip, carried, sticky: false });
    });
}

/// The mouse came up on the grid: with Format Painter armed, the selection
/// just made takes its format, repeated to fill it as a paste would be.
pub fn mouse_up(shared: &Shared, _window: &mut Window, cx: &mut App) {
    remember(shared, cx);
    shared.state.edit(cx, |s| {
        let Some(p) = &s.features.clipboard.painter else { return };
        let target = s.selection.current();
        if s.editing.is_some() || s.context_menu.is_some() || s.dialog.is_some() || (p.sheet == s.sheet && p.range == target) {
            return;
        }
        let (clip, carried, sticky) = (p.clip.clone(), p.carried.clone(), p.sticky);
        let sheet = s.sheet;
        s.apply(|b| b.paste_special(sheet, target, &clip, Some(&carried), PasteSpecial::new(Paste::Formats)));
        if !sticky {
            s.features.clipboard.painter = None;
        }
    });
}

/// `Action::PasteSpecial`: the Paste Special dialog.
pub fn run(shared: &Shared, action: Action, _window: &mut Window, cx: &mut App) {
    if matches!(action, Action::PasteSpecial) {
        open_dialog(shared, cx);
    }
}

fn open_dialog(shared: &Shared, cx: &mut App) {
    remember(shared, cx);
    shared.state.edit(cx, |s| s.dialog = Some(Dialog::Panel { key: crate::dialogs::paste::KEY, arg: 0 }));
}

/// Copy or cut the selection: the text goes on the system clipboard as tab
/// separated values and as a styled HTML table, which is what Excel reads and
/// writes, and the formulas, formats, notes and rules are kept here for a
/// paste inside this application.
pub fn copy(shared: &Shared, cut: bool, cx: &mut App) {
    remember(shared, cx);
    let taken = shared.state.edit(cx, |s| {
        if s.selection.ranges.len() > 1 {
            s.dialog = Some(Dialog::Message {
                title: if cut { "Cut".into() } else { "Copy".into() },
                body: "This action won't work on multiple selections.".into(),
            });
            return None;
        }
        let sheet = s.sheet;
        let range = clip_to_used(s, s.selection.current());
        let clip = s.book.copy(sheet, range);
        let text = clip.tsv.clone();
        let html = s.book.copy_html(sheet, range);
        s.features.clipboard.carried = Some(s.book.carry(sheet, range));
        s.features.clipboard.last = None;
        s.clip = Some(clip);
        s.marquee = Some((sheet, range));
        s.cut = cut.then_some((sheet, range));
        Some((text, html))
    });
    if let Some((text, html)) = taken
        && !system::write(&html, &text)
    {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}

/// A whole column or row copies what is in it, not a million empty cells.
fn clip_to_used(s: &AppState, range: Range) -> Range {
    let Some(used) = s.sheet_ref().used_range() else {
        return Range::cell(range.start);
    };
    Range::new(
        range.start,
        CellRef::new(range.end.row.min(used.end.row.max(range.start.row)), range.end.col.min(used.end.col.max(range.start.col))),
    )
}

/// Paste into the selection: what was copied here, with its formulas and
/// formats, when the clipboard still holds it; otherwise another program's
/// HTML table with its looks, or its text, split on tabs and lines.
pub fn paste(shared: &Shared, cx: &mut App) {
    paste_with(shared, None, cx);
}

/// A paste option or a Paste Special choice. Chosen straight after a paste,
/// with nothing changed since, it replaces that paste, as a choice from the
/// paste options button does in Excel.
pub fn paste_special(shared: &Shared, how: PasteSpecial, cx: &mut App) {
    paste_with(shared, Some(how), cx);
}

fn paste_with(shared: &Shared, how: Option<PasteSpecial>, cx: &mut App) {
    remember(shared, cx);
    let text = cx.read_from_clipboard().and_then(|item| item.text());
    let ours = is_ours(shared.state.read(cx), text.as_deref());
    let html = if ours { None } else { system::read_html() };
    shared.state.edit(cx, |s| {
        if how.is_some() {
            replace_last(s);
        }
        let target = s.selection.current();
        let moving = ours && s.cut.is_some();
        let Some(covered) = put(s, target, how, ours, text.as_deref(), html.as_deref()) else { return };
        // Select what was pasted, as Excel does.
        s.select_range(covered);
        s.features.clipboard.last = (!moving).then(|| LastPaste { generation: s.book.generation(), sheet: s.sheet, target, covered });
    });
}

/// Whether the system clipboard still holds what was copied here, so the
/// paste can bring its formulas, formats and notes.
fn is_ours(s: &AppState, text: Option<&str>) -> bool {
    s.clip.as_ref().is_some_and(|clip| text.is_none_or(|t| same_text(t, &clip.tsv)))
}

/// Undo the last paste when a choice from its options is to replace it.
fn replace_last(s: &mut AppState) {
    if let Some(last) = s.features.clipboard.last.take()
        && last.generation == s.book.generation()
        && last.sheet == s.sheet
        && s.selection.current() == last.covered
        && s.book.undo()
    {
        s.select_range(last.target);
    }
}

/// Paste into `target` from wherever the paste comes from, as one undo
/// step, and give back the cells covered.
fn put(s: &mut AppState, target: Range, how: Option<PasteSpecial>, ours: bool, text: Option<&str>, html: Option<&str>) -> Option<Range> {
    let sheet = s.sheet;
    // A protected sheet refuses the paste, and a cut from locked cells.
    let source = s.cut.filter(|(from_sheet, _)| *from_sheet == sheet && ours).map(|(_, from)| from);
    let touched: Vec<Range> = std::iter::once(target).chain(source).collect();
    if !s.allowed(aos_core::protect::Act::Contents(&touched)) {
        return None;
    }
    if ours {
        let carried = s.features.clipboard.carried.clone();
        if let Some((from_sheet, from)) = s.cut.take() {
            // Cut moves the cells: on the same sheet formulas that point at
            // them follow; from another sheet they are pasted and cleared.
            let clip = s.clip.take()?;
            s.marquee = None;
            s.features.clipboard.carried = None;
            let to = target.start;
            if from_sheet == sheet {
                s.book.cut_paste(sheet, from, to);
            } else {
                s.book.transaction(|b| {
                    b.paste_special(sheet, Range::cell(to), &clip, carried.as_ref(), PasteSpecial::default());
                    b.clear(from_sheet, &[from], Clear::All);
                });
            }
            let end = CellRef::new((to.row + from.rows() - 1).min(MAX_ROWS - 1), (to.col + from.cols() - 1).min(MAX_COLS - 1));
            return Some(Range::new(to, end));
        }
        let clip = s.clip.clone()?;
        return Some(s.book.paste_special(sheet, target, &clip, carried.as_ref(), how.unwrap_or_default()));
    }
    s.marquee = None;
    if let Some(table) = html.and_then(parse_html) {
        let (clip, carried) = s.book.clip_from_html(&table, target.start);
        return Some(s.book.paste_special(sheet, target, &clip, Some(&carried), how.unwrap_or_default()));
    }
    let text = text?;
    Some(match how {
        None => s.book.paste_text_into(sheet, target, text),
        Some(how) => {
            let clip = s.book.clip_from_text(sheet, text, target.start);
            s.book.paste_special(sheet, target, &clip, None, how)
        }
    })
}

/// Paste Link: formulas pointing at what was copied here.
pub fn paste_link(shared: &Shared, cx: &mut App) {
    remember(shared, cx);
    let text = cx.read_from_clipboard().and_then(|item| item.text());
    shared.state.edit(cx, |s| {
        let ours = is_ours(s, text.as_deref());
        let Some(carried) = s.features.clipboard.carried.clone().filter(|c| ours && c.linkable()) else { return };
        replace_last(s);
        let (sheet, target) = (s.sheet, s.selection.current());
        let covered = s.book.paste_link(sheet, target, &carried);
        s.select_range(covered);
        s.features.clipboard.last = Some(LastPaste { generation: s.book.generation(), sheet, target, covered });
    });
}

/// Whether Paste Link has anything to point at, for the dialog's button.
pub fn can_link(s: &AppState) -> bool {
    linkable(s)
}

/// Whether the clipboard still holds what was copied here, allowing for the
/// line endings another program may have rewritten on the way through.
fn same_text(clipboard: &str, ours: &str) -> bool {
    clipboard.replace("\r\n", "\n").trim_end_matches('\n') == ours.replace("\r\n", "\n").trim_end_matches('\n')
}

/// The HTML flavour of the system clipboard, which gpui does not carry. On
/// Windows, macOS and X11 it goes through `arboard`, which writes the HTML and
/// the text together and reads HTML from Excel, LibreOffice, Google Sheets and
/// browsers. Under Wayland that would go through XWayland, whose clipboard
/// the compositor need not pass on, so there gpui writes the text alone.
mod system {
    use std::cell::RefCell;

    thread_local! {
        /// Kept for the life of the application: on X11 the clipboard's
        /// contents are served from it.
        static BOARD: RefCell<Option<arboard::Clipboard>> = const { RefCell::new(None) };
    }

    fn with<R>(f: impl FnOnce(&mut arboard::Clipboard) -> Option<R>) -> Option<R> {
        if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return None;
        }
        BOARD.with(|board| {
            let mut board = board.borrow_mut();
            if board.is_none() {
                *board = arboard::Clipboard::new().ok();
            }
            board.as_mut().and_then(f)
        })
    }

    /// Put both flavours on the clipboard. False when it could not be done
    /// here, for the caller to write the text another way.
    pub fn write(html: &str, text: &str) -> bool {
        with(|c| c.set_html(html, Some(text)).ok()).is_some()
    }

    pub fn read_html() -> Option<String> {
        with(|c| c.get().html().ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_is_still_ours_whatever_happened_to_its_line_endings() {
        assert!(same_text("a\tb\r\nc\td\r\n", "a\tb\nc\td\n"));
        assert!(same_text("a\tb\nc\td", "a\tb\nc\td\n"));
        assert!(!same_text("a\tb", "a\tc"));
    }

    #[test]
    fn every_paste_option_takes_something() {
        assert!(OPTIONS.iter().all(|(_, label, paste, _)| !label.is_empty() && (paste.takes_contents() || *paste == Paste::Formats)));
        assert_eq!(OPTIONS.iter().filter(|(_, _, _, transpose)| *transpose).count(), 1);
    }
}
