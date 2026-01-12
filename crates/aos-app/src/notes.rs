//! Notes, comments and hyperlinks on the grid: the card a note or a thread
//! shows when the pointer is over its cell, the note box being edited (moved
//! by its top edge and resized by its corner), following a link, and their
//! commands on the ribbon, the keyboard and the cells menu. The model, and
//! the corner marks drawn through `Book::decoration`, are `aos_core::notes`;
//! the Insert Hyperlink dialog and the Comments pane are `dialogs/notes.rs`.
//!
//! Owned by WP7.

use alterion_shell::ribbon::LARGE;
use aos_core::notes::{LinkTarget, NOTE_SIZE, Note};
use aos_core::{CellRef, Range};
use gpui::{AnyElement, App, Entity, Focusable, FontWeight, Global, MouseButton, Pixels, Point, Subscription, Window, div, prelude::*, px};

use crate::contextmenu::Rows;
use crate::controls::{MenuOption, TextInput, TextInputEvent};
use crate::dialogs::notes as dialog;
use crate::grid::{Frame, rgb};
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Edit};
use crate::theme::Colours;
use crate::workspace::{Shared, run_action};

/// Whether `Action::NewNote` and `Action::InsertLink` are offered.
pub const READY: bool = true;

/// A note box's fill, border and ink, as Excel draws them in either theme.
const NOTE_FILL: u32 = 0xFF_FF_E1;
const NOTE_LINE: u32 = 0x60_60_60;
const NOTE_INK: u32 = 0x00_00_00;
/// How far right of its cell, and how far down, a note box sits by default.
const NOTE_GAP: (f32, f32) = (12.0, -6.0);
/// The smallest a box can be resized to.
const NOTE_MIN: (f32, f32) = (48.0, 24.0);

/// The application's state for the listeners that are handed none (the
/// note box's own, the cells menu). Set from every hook that is handed it,
/// so it is the window last used.
struct Host(Shared);

impl Global for Host {}

fn remember(shared: &Shared, cx: &mut App) {
    cx.set_global(Host(shared.clone()));
}

fn host(cx: &App) -> Option<Shared> {
    cx.try_global::<Host>().map(|h| h.0.clone())
}

/// What the grid shows of notes between frames.
#[derive(Default)]
pub struct Ui {
    /// The cell (sheet, cell) whose card shows, because the pointer is over
    /// it or Previous and Next went to it.
    hover: Option<(usize, CellRef)>,
    /// Previous or Next chose `hover`: it stays while that cell is active.
    pinned: bool,
    /// Show All Notes.
    show_all: bool,
    /// The note box being typed in.
    editing: Option<Editing>,
    /// An edge of that box being dragged.
    drag: Option<BoxDrag>,
}

/// A note being written: the box's text field and the note as it will be
/// kept, whose size and place dragging changes before it is.
struct Editing {
    sheet: usize,
    cell: CellRef,
    note: Note,
    input: Entity<TextInput>,
    _events: Subscription,
}

#[derive(Clone, Copy)]
struct BoxDrag {
    /// Resizing by the corner, or moving by the top edge.
    resize: bool,
    start: Point<Pixels>,
    now: Point<Pixels>,
}

impl BoxDrag {
    /// How far the pointer went, in sheet pixels at 100%.
    fn moved(&self, scale: f32) -> (f32, f32) {
        (f32::from(self.now.x - self.start.x) / scale, f32::from(self.now.y - self.start.y) / scale)
    }
}

/// A note's box with a drag applied: (offset, size) at 100%.
fn geometry(note: &Note, drag: Option<BoxDrag>, scale: f32) -> ((f32, f32), (f32, f32)) {
    let mut off = note.offset.map_or((0.0, 0.0), |(x, y)| (x as f32, y as f32));
    let (w, h) = note.box_size();
    let mut size = (w as f32, h as f32);
    if let Some(d) = drag {
        let (dx, dy) = d.moved(scale);
        if d.resize {
            size = ((size.0 + dx).max(NOTE_MIN.0), (size.1 + dy).max(NOTE_MIN.1));
        } else {
            off = (off.0 + dx, off.1 + dy);
        }
    }
    (off, size)
}

// ---------------------------------------------------------------- commands

fn active(s: &AppState) -> (usize, CellRef) {
    (s.sheet, s.active())
}

/// Who new notes and comments are by: the name in Options, or the account's.
pub fn author(s: &AppState) -> String {
    let name = s.display_name();
    if name.is_empty() { "Author".to_string() } else { name }
}

/// New Note, or Edit Note on a cell that has one (Shift+F2): the box opens
/// for typing. On a cell with a thread its comments open instead, as in
/// Excel.
pub fn edit_note(shared: &Shared, window: &mut Window, cx: &mut App) {
    remember(shared, cx);
    finish_edit(shared, window, cx);
    let (sheet, cell, note, thread) = {
        let s = shared.state.read(cx);
        let (sheet, cell) = active(s);
        let note = s.book.note(sheet, cell).cloned().unwrap_or_else(|| Note::new(&author(s), ""));
        (sheet, cell, note, s.book.thread(sheet, cell).is_some())
    };
    if thread {
        shared.state.edit(cx, |s| dialog::open_comments(s, false));
        return;
    }
    let text = note.text.clone();
    let input = cx.new(|cx| {
        let mut input = TextInput::multi_line("", cx).bare();
        input.set_text(text, cx);
        input
    });
    let back = shared.clone();
    let events = window.subscribe(&input, cx, move |_, event: &TextInputEvent, window, cx| {
        if *event == TextInputEvent::Cancel {
            finish_edit(&back, window, cx);
        }
    });
    window.focus(&input.focus_handle(cx), cx);
    shared.state.edit(cx, |s| {
        let ui = &mut s.features.notes;
        ui.editing = Some(Editing { sheet, cell, note, input, _events: events });
        ui.hover = None;
        ui.drag = None;
    });
}

/// Keep what was typed in the note box, as one undo step with the box's
/// new size and place, and give the keyboard back to the grid.
fn finish_edit(shared: &Shared, window: &mut Window, cx: &mut App) {
    let Some(editing) = shared.state.edit(cx, |s| {
        s.features.notes.drag = None;
        s.features.notes.editing.take()
    }) else {
        return;
    };
    let mut note = editing.note.clone();
    note.text = editing.input.read(cx).text().to_string();
    shared.state.edit(cx, |s| {
        if s.book.note(editing.sheet, editing.cell) != Some(&note) {
            s.apply(|b| b.set_note(editing.sheet, editing.cell, Some(note)));
        }
    });
    window.focus(&shared.grid_focus, cx);
}

fn delete_notes(s: &mut AppState) {
    let (sheet, ranges) = (s.sheet, s.ranges());
    s.apply(|b| b.delete_notes(sheet, &ranges, true, false));
}

fn delete_comments(s: &mut AppState) {
    let (sheet, ranges) = (s.sheet, s.ranges());
    s.apply(|b| b.delete_notes(sheet, &ranges, false, true));
}

/// Show/Hide Note on the selection: shown when the active cell's is hidden.
fn toggle_shown(s: &mut AppState) {
    let (sheet, cell) = active(s);
    let Some(shown) = s.book.note(sheet, cell).map(|n| n.visible) else {
        s.note("The active cell has no note.");
        return;
    };
    let ranges = s.ranges();
    s.apply(|b| b.show_notes(sheet, &ranges, !shown));
}

/// Previous Note, Next Note, Previous Comment, Next Comment: the cell is
/// selected and its card shows.
pub fn step(s: &mut AppState, forward: bool, threads: bool) {
    let (sheet, cell) = active(s);
    match s.book.next_note(sheet, cell, forward, threads) {
        Some(next) => {
            s.select_cell(next);
            s.features.notes.hover = Some((sheet, next));
            s.features.notes.pinned = true;
        }
        None => s.note(if threads { "There are no comments on this sheet." } else { "There are no notes on this sheet." }),
    }
}

fn convert(s: &mut AppState) {
    let sheet = s.sheet;
    let n = s.apply(|b| b.convert_notes(sheet));
    s.note(match n {
        0 => "There are no notes on this sheet to convert.".to_string(),
        1 => "1 note converted to a comment.".to_string(),
        n => format!("{n} notes converted to comments."),
    });
}

/// Open the link on a cell: a page or a file with the system, a place in
/// the workbook by going to it. False when the cell has no link.
pub fn follow(shared: &Shared, sheet: usize, cell: CellRef, cx: &mut App) -> bool {
    let (target, folder) = {
        let s = shared.state.read(cx);
        (s.book.link_target(sheet, cell), s.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf()))
    };
    match target {
        Some(LinkTarget::External(address)) => {
            cx.open_url(&external_url(&address, folder.as_deref()));
            shared.state.edit(cx, |s| s.note(format!("Opening {address}")));
            true
        }
        Some(LinkTarget::Place(place)) => {
            shared.state.edit(cx, |s| {
                if !s.go_to(&place) {
                    s.note("Reference isn't valid.");
                }
            });
            true
        }
        None => false,
    }
}

/// An address as the system opens it: a web or mail address as it is, a
/// file by its path, taken from the workbook's folder when it is relative.
fn external_url(address: &str, folder: Option<&std::path::Path>) -> String {
    let lower = address.to_ascii_lowercase();
    if address.contains("://") || lower.starts_with("mailto:") {
        return address.to_string();
    }
    if lower.starts_with("www.") {
        return format!("http://{address}");
    }
    let file = address.split('#').next().unwrap_or(address);
    let path = std::path::Path::new(file);
    let full = match folder {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path.to_path_buf(),
    };
    format!("file://{}", full.display())
}

fn open_active_link(shared: &Shared, cx: &mut App) {
    let (sheet, cell) = active(shared.state.read(cx));
    if !follow(shared, sheet, cell, cx) {
        shared.state.edit(cx, |s| s.note("The active cell has no link."));
    }
}

fn remove_links(s: &mut AppState) {
    let (sheet, ranges) = (s.sheet, s.ranges());
    s.apply(|b| b.remove_links(sheet, &ranges, true));
}

/// `Action::NewNote` (Shift+F2) and `Action::InsertLink` (Ctrl+K).
pub fn run(shared: &Shared, action: Action, window: &mut Window, cx: &mut App) {
    remember(shared, cx);
    match action {
        Action::NewNote => edit_note(shared, window, cx),
        Action::InsertLink => shared.state.edit(cx, dialog::open_link),
        _ => {}
    }
}

// ------------------------------------------------------------------ ribbon

fn state_cmd(f: impl Fn(&mut AppState) + 'static) -> impl Fn(&Shared, &mut Window, &mut App) + 'static {
    move |shared: &Shared, _: &mut Window, cx: &mut App| {
        remember(shared, cx);
        shared.state.edit(cx, &f)
    }
}

fn column(items: Vec<AnyElement>) -> AnyElement {
    div().flex().flex_col().gap(px(1.0)).children(items).into_any_element()
}

/// Link in `Slot::InsertLinks`, Comment in `Slot::InsertComments`, and the
/// Review tab's `Slot::ReviewComments` and `Slot::ReviewNotes`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    match slot {
        Slot::InsertLinks => vec![k.big(
            "insert-link",
            "link",
            "Link",
            true,
            |shared: &Shared, window: &mut Window, cx: &mut App| run_action(shared, Action::InsertLink, window, cx),
            cx,
        )],
        Slot::InsertComments => vec![k.big("insert-comment", "notes", "Comment", true, state_cmd(|s| dialog::open_comments(s, true)), cx)],
        Slot::ReviewComments => vec![
            k.big("review-new-comment", "notes", "New Comment", true, state_cmd(|s| dialog::open_comments(s, true)), cx),
            column(vec![
                k.small("review-delete-comment", "trash", "Delete", true, state_cmd(delete_comments), cx),
                k.small("review-previous-comment", "caret-up", "Previous", true, state_cmd(|s| step(s, false, true)), cx),
                k.small("review-next-comment", "caret-down", "Next", true, state_cmd(|s| step(s, true, true)), cx),
            ]),
            k.big("review-show-comments", "details-pane", "Show Comments", true, state_cmd(|s| dialog::open_comments(s, false)), cx),
        ],
        Slot::ReviewNotes => {
            let s = k.host.state.read(cx);
            let (sheet, cell) = active(s);
            let note = s.book.note(sheet, cell);
            let options = vec![
                MenuOption::new("notes", if note.is_some() { "Edit Note" } else { "New Note" }, "edit"),
                MenuOption::new("caret-up", "Previous Note", "previous"),
                MenuOption::new("caret-down", "Next Note", "next"),
                MenuOption::separator(),
                MenuOption::new("eye", "Show/Hide Note", "show").checked(note.is_some_and(|n| n.visible)),
                MenuOption::new("eye", "Show All Notes", "show-all").checked(s.features.notes.show_all),
                MenuOption::separator(),
                MenuOption::new("trash", "Delete Note", "delete"),
                MenuOption::new("notes", "Convert to Comments", "convert"),
            ];
            let pick = |shared: &Shared, value: &str, window: &mut Window, cx: &mut App| {
                remember(shared, cx);
                match value {
                    "edit" => edit_note(shared, window, cx),
                    "previous" => shared.state.edit(cx, |s| step(s, false, false)),
                    "next" => shared.state.edit(cx, |s| step(s, true, false)),
                    "show" => shared.state.edit(cx, toggle_shown),
                    "show-all" => shared.state.edit(cx, |s| s.features.notes.show_all = !s.features.notes.show_all),
                    "delete" => shared.state.edit(cx, delete_notes),
                    _ => shared.state.edit(cx, convert),
                }
            };
            vec![k.menu(("review-notes", "notes"), "Notes", LARGE, options, pick, cx)]
        }
        _ => Vec::new(),
    }
}

// ------------------------------------------------------------- cells menu

/// The note, comment and link rows of the cells menu, by what the active
/// cell has.
pub fn context_menu(menu: &ContextMenu, rows: &mut Rows, cx: &App) {
    if !matches!(menu, ContextMenu::Cells { .. }) {
        return;
    }
    let Some(shared) = host(cx) else { return };
    let s = shared.state.read(cx);
    let (sheet, cell) = active(s);
    let note = s.book.note(sheet, cell).map(|n| n.visible);
    let thread = s.book.thread(sheet, cell).is_some();
    let link = s.book.link_target(sheet, cell).is_some();
    rows.separator();
    if thread {
        rows.item("notes", "Reply to Comment", None, true, |shared, _, cx| shared.state.edit(cx, |s| dialog::open_comments(s, false)), cx);
        rows.item("trash", "Delete Comment", None, true, |shared, _, cx| shared.state.edit(cx, delete_comments), cx);
    } else {
        rows.item("notes", "New Comment", None, note.is_none(), |shared, _, cx| shared.state.edit(cx, |s| dialog::open_comments(s, true)), cx);
    }
    match note {
        Some(visible) => {
            rows.action("notes", "Edit Note", Action::NewNote, cx);
            rows.item("trash", "Delete Note", None, true, |shared, _, cx| shared.state.edit(cx, delete_notes), cx);
            let label = if visible { "Hide Note" } else { "Show/Hide Note" };
            rows.item("eye", label, None, true, |shared, _, cx| shared.state.edit(cx, toggle_shown), cx);
        }
        None if !thread => rows.action("notes", "New Note", Action::NewNote, cx),
        None => {}
    }
    if link {
        rows.action("link", "Edit Hyperlink...", Action::InsertLink, cx);
        rows.item("globe", "Open Hyperlink", None, true, |shared, _, cx| open_active_link(shared, cx), cx);
        rows.item("unlink", "Remove Hyperlink", None, true, |shared, _, cx| shared.state.edit(cx, remove_links), cx);
    } else {
        rows.action("link", "Link", Action::InsertLink, cx);
    }
}

// ------------------------------------------------------------ the pointer

/// The cell under (`x`, `y`) when the point is on a cell.
fn cell_at(frame: &Frame, x: f32, y: f32) -> Option<CellRef> {
    let cell = CellRef::new(frame.row_at(y)?, frame.col_at(x)?);
    let (left, top, w, h) = frame.rect_of(Range::cell(cell))?;
    (x >= left && x < left + w && y >= top && y < top + h).then_some(cell)
}

/// The pointer is over the grid at (`x`, `y`) with no button down. True
/// when what shows changed and the grid should draw again.
pub fn hover(shared: &Shared, frame: &Frame, x: f32, y: f32, cx: &mut App) -> bool {
    remember(shared, cx);
    let (want, now, pinned) = {
        let s = shared.state.read(cx);
        let ui = &s.features.notes;
        if ui.drag.is_some() {
            return false;
        }
        let want = cell_at(frame, x, y).filter(|c| {
            let n = &s.sheet_ref().notes;
            n.notes.contains_key(c) || n.threads.contains_key(c) || s.book.link_target(s.sheet, *c).is_some()
        });
        (want.map(|c| (s.sheet, c)), ui.hover, ui.pinned)
    };
    // A card Previous or Next showed stays until the pointer finds another.
    if want == now || (pinned && want.is_none()) {
        return false;
    }
    shared.state.edit(cx, |s| {
        s.features.notes.hover = want;
        s.features.notes.pinned = false;
    });
    true
}

/// Laid over a linked cell while the pointer is on it, so a click follows
/// the link as in Excel. A link to a place in the workbook takes the press
/// (the selection goes there); a link out lets the grid select the cell as
/// well. With Ctrl, Shift or Alt held the press only selects.
fn link_target_area(sheet: usize, cell: CellRef, rect: (f32, f32, f32, f32)) -> AnyElement {
    let (x, y, w, h) = rect;
    div()
        .id("link-area")
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
            let m = ev.modifiers;
            if m.control || m.shift || m.alt || m.platform {
                return;
            }
            let Some(shared) = host(cx) else { return };
            let place = {
                let s = shared.state.read(cx);
                if s.editing.is_some() || s.features.notes.editing.is_some() {
                    return;
                }
                matches!(s.book.link_target(sheet, cell), Some(LinkTarget::Place(_)))
            };
            if follow(&shared, sheet, cell, cx) && place {
                cx.stop_propagation();
            }
        })
        .into_any_element()
}

// ---------------------------------------------------------------- drawing

fn note_box(note: &Note, text: Option<AnyElement>, at: (f32, f32), size: (f32, f32), scale: f32) -> gpui::Div {
    let body = text.unwrap_or_else(|| div().child(note.text.clone()).into_any_element());
    div()
        .absolute()
        .left(px(at.0))
        .top(px(at.1))
        .w(px(size.0 * scale))
        .h(px(size.1 * scale))
        .p(px(4.0 * scale))
        .overflow_hidden()
        .bg(rgb(NOTE_FILL))
        .border_1()
        .border_color(rgb(NOTE_LINE))
        .shadow_sm()
        .text_size(px(11.0 * scale))
        .line_height(px(14.0 * scale))
        .text_color(rgb(NOTE_INK))
        .flex()
        .flex_col()
        .when(!note.author.is_empty(), |d| d.child(div().font_weight(FontWeight::BOLD).child(format!("{}:", note.author))))
        .child(div().flex_1().min_h_0().child(body))
}

/// Where a note box sits for a cell on screen, at the zoom.
fn box_at(frame: &Frame, cell: CellRef, off: (f32, f32), scale: f32) -> Option<(f32, f32)> {
    let (x, y, w, _) = frame.rect_of(Range::cell(cell))?;
    Some((x + w + (NOTE_GAP.0 + off.0) * scale, y + (NOTE_GAP.1 + off.1) * scale))
}

fn thread_card(s: &AppState, cell: CellRef, frame: &Frame, c: &Colours) -> Option<AnyElement> {
    let t = s.book.thread(s.sheet, cell)?;
    let (x, y, w, _) = frame.rect_of(Range::cell(cell))?;
    let comments = t.comments.iter().map(|m| {
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .py(px(5.0))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(div().font_weight(FontWeight::BOLD).child(m.author.clone()))
                    .child(div().text_color(c.ink_faint).text_size(px(10.5)).child(m.shown_time())),
            )
            .child(div().child(m.text.clone()))
    });
    Some(
        div()
            .absolute()
            .left(px(x + w + 8.0))
            .top(px(y))
            .w(px(260.0))
            .p(px(10.0))
            .bg(c.surface_4)
            .border_1()
            .border_color(c.line)
            .rounded(px(4.0))
            .shadow_md()
            .text_size(px(12.0))
            .text_color(c.ink)
            .when(t.resolved, |d| d.child(div().text_size(px(10.5)).text_color(c.ink_soft).child("Resolved")))
            .children(comments)
            .child(div().pt(px(4.0)).text_size(px(10.5)).text_color(c.ink_faint).child("Review > Show Comments to reply."))
            .into_any_element(),
    )
}

fn link_tip(s: &AppState, cell: CellRef, frame: &Frame, c: &Colours) -> Option<AnyElement> {
    let (x, y, _, h) = frame.rect_of(Range::cell(cell))?;
    let what = match s.book.link(s.sheet, cell) {
        Some(l) if !l.tooltip.is_empty() => l.tooltip.clone(),
        Some(l) => l.address(),
        None => match s.book.link_target(s.sheet, cell)? {
            LinkTarget::External(a) | LinkTarget::Place(a) => a,
        },
    };
    Some(
        div()
            .absolute()
            .left(px(x + 12.0))
            .top(px(y + h + 4.0))
            .max_w(px(360.0))
            .px(px(8.0))
            .py(px(5.0))
            .bg(c.surface_4)
            .border_1()
            .border_color(c.line)
            .rounded(px(3.0))
            .shadow_md()
            .text_size(px(11.5))
            .text_color(c.ink)
            .child(div().child(what))
            .child(div().text_color(c.ink_soft).child("Click once to follow. Hold Ctrl and click to select this cell."))
            .into_any_element(),
    )
}

/// The note boxes shown (Show/Hide Note, Show All Notes), the card of the
/// cell under the pointer, and the box being typed in, over the grid.
pub fn elements(ui: &Ui, s: &AppState, frame: &Frame, c: &Colours) -> Vec<AnyElement> {
    let scale = s.scale();
    let sheet = s.sheet;
    let mut out = Vec::new();
    let editing = ui.editing.as_ref().filter(|e| e.sheet == sheet);
    let hover = ui.hover.filter(|(sh, cell)| *sh == sheet && (!ui.pinned || *cell == s.active())).map(|(_, cell)| cell);

    for (cell, note) in &s.sheet_ref().notes.notes {
        let shown = note.visible || ui.show_all || hover == Some(*cell);
        if !shown || editing.is_some_and(|e| e.cell == *cell) {
            continue;
        }
        let (off, size) = geometry(note, None, scale);
        if let Some(at) = box_at(frame, *cell, off, scale) {
            out.push(note_box(note, None, at, size, scale).into_any_element());
        }
    }

    if let Some(cell) = hover.filter(|c| editing.is_none_or(|e| e.cell != *c)) {
        if s.book.link_target(sheet, cell).is_some()
            && let Some(rect) = frame.rect_of(Range::cell(cell))
        {
            out.push(link_target_area(sheet, cell, rect));
        }
        if s.book.thread(sheet, cell).is_some() {
            out.extend(thread_card(s, cell, frame, c));
        } else if s.book.note(sheet, cell).is_none() {
            out.extend(link_tip(s, cell, frame, c));
        }
    }

    if let Some(e) = editing {
        let (off, size) = geometry(&e.note, ui.drag, scale);
        if let Some(at) = box_at(frame, e.cell, off, scale) {
            out.push(editable_box(e, at, size, scale, c));
        }
    }
    if ui.drag.is_some() {
        out.push(drag_layer());
    }
    out
}

/// The note being written: its text field, a top edge that moves it and a
/// corner that resizes it. A press anywhere else keeps the text.
fn editable_box(e: &Editing, at: (f32, f32), size: (f32, f32), scale: f32, c: &Colours) -> AnyElement {
    let grab = |resize: bool| {
        move |ev: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
            let Some(shared) = host(cx) else { return };
            shared.state.edit(cx, |s| s.features.notes.drag = Some(BoxDrag { resize, start: ev.position, now: ev.position }));
            cx.stop_propagation();
        }
    };
    let input = div().size_full().child(e.input.clone()).into_any_element();
    note_box(&e.note, Some(input), at, size, scale)
        .id("note-editing")
        .border_2()
        .border_color(c.accent)
        .on_mouse_down_out(|_, window, cx| {
            if let Some(shared) = host(cx)
                && shared.state.read(cx).features.notes.drag.is_none()
            {
                finish_edit(&shared, window, cx);
            }
        })
        .child(
            div()
                .id("note-move")
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(5.0))
                .cursor_move()
                .on_mouse_down(MouseButton::Left, grab(false)),
        )
        .child(
            div()
                .id("note-resize")
                .absolute()
                .right_0()
                .bottom_0()
                .size(px(9.0))
                .bg(c.accent)
                .cursor_nwse_resize()
                .on_mouse_down(MouseButton::Left, grab(true)),
        )
        .into_any_element()
}

/// Over the whole grid while an edge of the box is dragged, so the pointer
/// is followed wherever it goes; letting go keeps the new size or place in
/// the note being written.
fn drag_layer() -> AnyElement {
    div()
        .id("note-drag")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .on_mouse_move(|ev, _, cx| {
            if let Some(shared) = host(cx) {
                shared.state.edit(cx, |s| {
                    if let Some(d) = s.features.notes.drag.as_mut() {
                        d.now = ev.position;
                    }
                });
            }
        })
        .on_mouse_up(MouseButton::Left, |ev, _, cx| {
            let Some(shared) = host(cx) else { return };
            shared.state.edit(cx, |s| {
                let scale = s.scale();
                let ui = &mut s.features.notes;
                let Some(mut d) = ui.drag.take() else { return };
                d.now = ev.position;
                if let Some(e) = ui.editing.as_mut() {
                    let (off, size) = geometry(&e.note, Some(d), scale);
                    e.note.offset = Some((off.0.round() as i32, off.1.round() as i32)).filter(|o| *o != (0, 0));
                    e.note.size = Some((size.0.round() as u32, size.1.round() as u32)).filter(|z| *z != NOTE_SIZE);
                }
            });
            cx.stop_propagation();
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_the_corner_resizes_and_dragging_the_edge_moves() {
        let note = Note::new("A", "x");
        let d = |resize: bool, dx: f32, dy: f32| BoxDrag {
            resize,
            start: Point::new(px(10.0), px(10.0)),
            now: Point::new(px(10.0 + dx), px(10.0 + dy)),
        };
        assert_eq!(geometry(&note, None, 1.0), ((0.0, 0.0), (144.0, 80.0)));
        assert_eq!(geometry(&note, Some(d(true, 20.0, 10.0)), 2.0), ((0.0, 0.0), (154.0, 85.0)), "pointer pixels count half at 200%");
        assert_eq!(geometry(&note, Some(d(true, -500.0, -500.0)), 1.0).1, NOTE_MIN);
        assert_eq!(geometry(&note, Some(d(false, -5.0, 7.0)), 1.0), ((-5.0, 7.0), (144.0, 80.0)));
    }

    #[test]
    fn addresses_open_as_the_system_takes_them() {
        assert_eq!(external_url("https://a.b/c", None), "https://a.b/c");
        assert_eq!(external_url("mailto:x@y.z", None), "mailto:x@y.z");
        assert_eq!(external_url("www.example.com", None), "http://www.example.com");
        let dir = std::path::Path::new("/home/u/docs");
        assert_eq!(external_url("other.xlsx#Sheet1!A1", Some(dir)), "file:///home/u/docs/other.xlsx");
        assert_eq!(external_url("/tmp/a.txt", Some(dir)), "file:///tmp/a.txt");
    }
}
