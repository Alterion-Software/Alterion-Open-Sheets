//! The worksheet: headings, cells, the selection, and everything the mouse
//! and the keyboard do to them.
//!
//! Virtualised in both directions. Only the rows and columns that fit in the
//! window are looked at, found by binary search over the sheet's axes, so a
//! sheet a million rows long scrolls as cheaply as one with ten. Nothing is
//! kept between frames except where the view is scrolled to and the shape of
//! the last frame, which the mouse needs to find the cell under it.
//!
//! ```text
//!   +--------+-------------------- column headings ----------------------+
//!   | corner |  frozen columns  ||  scrolled columns                      |
//!   +--------+==================++=======================================+
//!   | frozen |  never moves     ||  moves sideways                        |
//!   |  rows  |                  ||                                        |
//!   +--------+==================++=======================================+
//!   |  row   |  moves up and    ||  moves both ways                       |
//!   |headings|  down            ||                                  [  ]  |  <- scrollbars
//!   +--------+------------------++---------------------------------------+
//! ```
//!
//! Positions are worked out in sheet pixels (the sheet's own sizes at 100%)
//! and multiplied by the zoom only when they reach the screen, so a zoom
//! changes nothing but the drawing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use aos_core::{BorderStyle, CellRef, HAlign, Range, VAlign};
use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, Font, FontStyle, FontWeight, Hsla,
    KeyBinding, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Render, ScrollDelta, ScrollEvent, SharedString, StrikethroughStyle, TextAlign, TextRun,
    UnderlineStyle, Window, actions, canvas, div, fill, point, prelude::*, px, size,
};

use crate::state::{AppState, Edit};
use crate::theme::{ActiveTheme, Colours};
use crate::workspace::Shared;

actions!(
    grid,
    [
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        ExtendUp,
        ExtendDown,
        ExtendLeft,
        ExtendRight,
        JumpUp,
        JumpDown,
        JumpLeft,
        JumpRight,
        JumpExtendUp,
        JumpExtendDown,
        JumpExtendLeft,
        JumpExtendRight,
        RowStart,
        RowStartExtend,
        SheetStart,
        SheetStartExtend,
        SheetEnd,
        SheetEndExtend,
        PageUp,
        PageDown,
        PageUpExtend,
        PageDownExtend,
        NextCell,
        PreviousCell,
        Enter,
        EnterBack,
        EditCell,
        BackspaceCell,
        SelectAll,
        SelectColumn,
        SelectRow,
        Dismiss,
    ]
);

/// The key context the grid declares, below the workspace's.
pub const CONTEXT: &str = "Grid";

/// The grid's own keys. Bound in its context, so they win over the
/// workspace's while the grid has the focus and give way to a text input's
/// while a cell is being typed in.
pub fn bindings() -> Vec<KeyBinding> {
    let c = Some(CONTEXT);
    // gpui keeps a binding's keys as a static string, so the platform's
    // command key is chosen when the literal is written.
    macro_rules! accel {
        ($keys:literal) => {
            if cfg!(target_os = "macos") { concat!("cmd-", $keys) } else { concat!("ctrl-", $keys) }
        };
    }
    vec![
        KeyBinding::new("up", MoveUp, c),
        KeyBinding::new("down", MoveDown, c),
        KeyBinding::new("left", MoveLeft, c),
        KeyBinding::new("right", MoveRight, c),
        KeyBinding::new("shift-up", ExtendUp, c),
        KeyBinding::new("shift-down", ExtendDown, c),
        KeyBinding::new("shift-left", ExtendLeft, c),
        KeyBinding::new("shift-right", ExtendRight, c),
        KeyBinding::new(accel!("up"), JumpUp, c),
        KeyBinding::new(accel!("down"), JumpDown, c),
        KeyBinding::new(accel!("left"), JumpLeft, c),
        KeyBinding::new(accel!("right"), JumpRight, c),
        KeyBinding::new(accel!("shift-up"), JumpExtendUp, c),
        KeyBinding::new(accel!("shift-down"), JumpExtendDown, c),
        KeyBinding::new(accel!("shift-left"), JumpExtendLeft, c),
        KeyBinding::new(accel!("shift-right"), JumpExtendRight, c),
        KeyBinding::new("home", RowStart, c),
        KeyBinding::new("shift-home", RowStartExtend, c),
        KeyBinding::new(accel!("home"), SheetStart, c),
        KeyBinding::new(accel!("shift-home"), SheetStartExtend, c),
        KeyBinding::new(accel!("end"), SheetEnd, c),
        KeyBinding::new(accel!("shift-end"), SheetEndExtend, c),
        KeyBinding::new("pageup", PageUp, c),
        KeyBinding::new("pagedown", PageDown, c),
        KeyBinding::new("shift-pageup", PageUpExtend, c),
        KeyBinding::new("shift-pagedown", PageDownExtend, c),
        KeyBinding::new("tab", NextCell, c),
        KeyBinding::new("shift-tab", PreviousCell, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("shift-enter", EnterBack, c),
        KeyBinding::new("f2", EditCell, c),
        KeyBinding::new("backspace", BackspaceCell, c),
        KeyBinding::new(accel!("a"), SelectAll, c),
        KeyBinding::new("ctrl-space", SelectColumn, c),
        KeyBinding::new("shift-space", SelectRow, c),
        KeyBinding::new("escape", Dismiss, c),
    ]
}

/// The heading band across the top, in sheet pixels.
const HEAD_H: f32 = 20.0;
/// The width of the scrollbars.
const BAR: f32 = 12.0;
/// How close to a heading's edge the pointer has to be to resize it.
const GRIP: f32 = 4.0;
/// The fill handle's size, on screen.
const HANDLE: f32 = 6.0;
/// Rows and columns kept past the used range when working out how far a
/// scrollbar can go, so there is always somewhere to scroll to.
const SLACK_ROWS: u32 = 60;
const SLACK_COLS: u32 = 12;

/// One visible row or column: which, where it starts on screen relative to
/// the grid's top left, and how big it is there.
#[derive(Debug, Clone, Copy)]
struct Line {
    index: u32,
    at: f32,
    size: f32,
}

/// The shape of the last frame, kept for the mouse, and handed to the work
/// packages' layers so what they draw and hit test lines up with the cells.
/// Positions are relative to the grid's top left: `local` turns a window
/// position into one, `rect_of` finds a range, `col_at` and `row_at` find
/// what is under a point.
#[derive(Debug, Clone, Default)]
pub struct Frame {
    origin: Point<Pixels>,
    width: f32,
    height: f32,
    head_w: f32,
    head_h: f32,
    rows: Vec<Line>,
    cols: Vec<Line>,
    /// Where the frozen bands end on screen, relative to the grid.
    frozen_x: f32,
    frozen_y: f32,
    /// How many rows a Page Down moves.
    page_rows: u32,
    /// The scrollbar thumbs, relative to the grid, for dragging.
    v_thumb: (f32, f32),
    h_thumb: (f32, f32),
    v_range: f64,
    h_range: f64,
}

impl Frame {
    pub fn local(&self, at: Point<Pixels>) -> (f32, f32) {
        (f32::from(at.x - self.origin.x), f32::from(at.y - self.origin.y))
    }

    /// The column under `x`, carrying on past either edge by whole columns so
    /// a drag outside the grid still extends.
    pub fn col_at(&self, x: f32) -> Option<u32> {
        let first = self.cols.first()?;
        let last = self.cols.last()?;
        if x < first.at {
            return Some(first.index.saturating_sub(1));
        }
        if x >= last.at + last.size {
            return Some((last.index + 1).min(aos_core::MAX_COLS - 1));
        }
        self.cols.iter().find(|c| x >= c.at && x < c.at + c.size.max(1.0)).map(|c| c.index)
    }

    pub fn row_at(&self, y: f32) -> Option<u32> {
        let first = self.rows.first()?;
        let last = self.rows.last()?;
        if y < first.at {
            return Some(first.index.saturating_sub(1));
        }
        if y >= last.at + last.size {
            return Some((last.index + 1).min(aos_core::MAX_ROWS - 1));
        }
        self.rows.iter().find(|r| y >= r.at && y < r.at + r.size.max(1.0)).map(|r| r.index)
    }

    /// Where a range is on screen, clipped to what is visible, or nothing when
    /// none of it is.
    pub fn rect_of(&self, range: Range) -> Option<(f32, f32, f32, f32)> {
        let cols: Vec<&Line> =
            self.cols.iter().filter(|c| c.index >= range.start.col && c.index <= range.end.col).collect();
        let rows: Vec<&Line> =
            self.rows.iter().filter(|r| r.index >= range.start.row && r.index <= range.end.row).collect();
        let (left, right) = (cols.first()?, cols.last()?);
        let (top, bottom) = (rows.first()?, rows.last()?);
        // A range that starts in the frozen band and runs into the scrolled
        // one is two pieces on screen; one box over both is what Excel draws.
        Some((left.at, top.at, right.at + right.size - left.at, bottom.at + bottom.size - top.at))
    }

    /// The visible rows: index, top and height, relative to the grid.
    pub fn visible_rows(&self) -> impl Iterator<Item = (u32, f32, f32)> + '_ {
        self.rows.iter().map(|l| (l.index, l.at, l.size))
    }

    /// The visible columns: index, left and width, relative to the grid.
    pub fn visible_cols(&self) -> impl Iterator<Item = (u32, f32, f32)> + '_ {
        self.cols.iter().map(|l| (l.index, l.at, l.size))
    }

    /// Where the cells start (past the headings) and where the grid ends,
    /// relative to the grid: left, top, right, bottom.
    pub fn cell_area(&self) -> (f32, f32, f32, f32) {
        (self.head_w, self.head_h, self.width, self.height)
    }
}

/// What a press started, carried until the button comes up.
#[derive(Debug, Clone, PartialEq)]
enum Drag {
    None,
    /// Selecting cells; `add` when Ctrl started a new range beside the others.
    Cells,
    Columns { from: u32 },
    Rows { from: u32 },
    /// The fill handle: the selection as it was, and where it would fill to.
    Fill { source: Range, target: Range },
    ResizeCol { col: u32, from_x: f32, from_size: f32 },
    ResizeRow { row: u32, from_y: f32, from_size: f32 },
    /// Clicking cells into a formula: where the reference started.
    Point { from: CellRef },
    ScrollV { grab: f32 },
    ScrollH { grab: f32 },
}

pub struct Grid {
    shared: Shared,
    /// How far the scrolled band is scrolled, in sheet pixels.
    scroll_x: f64,
    scroll_y: f64,
    frame: Rc<RefCell<Frame>>,
    drag: Drag,
    /// The active cell and sheet at the last render, so moving the selection
    /// off screen scrolls it back in, and nothing else does.
    seen: (usize, CellRef),
}


impl Grid {
    pub fn new(shared: &Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.focus(&shared.grid_focus, cx);
        cx.observe(&shared.state, |_, _, cx| cx.notify()).detach();
        Self {
            shared: shared.clone(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            frame: Rc::new(RefCell::new(Frame::default())),
            drag: Drag::None,
            seen: (usize::MAX, CellRef::new(0, 0)),
        }
    }

    fn state(&self) -> &Entity<AppState> {
        &self.shared.state
    }

    // ---- keyboard ------------------------------------------------------------

    fn act(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut AppState)) {
        self.state().edit(cx, f);
    }

    fn page_rows(&self) -> i32 {
        self.frame.borrow().page_rows.max(1) as i32
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        let Some(typed) = keystroke.key_char.as_ref() else {
            return;
        };
        if typed.is_empty() || typed.chars().any(char::is_control) {
            return;
        }
        // Typing over a cell replaces what is in it, as Excel does, and the
        // arrows then commit and move rather than walking the caret.
        crate::editing::begin(&self.shared, Some(typed.clone()), true, window, cx);
        cx.stop_propagation();
    }

    fn edit_cell(&mut self, _: &EditCell, window: &mut Window, cx: &mut Context<Self>) {
        crate::editing::begin(&self.shared, None, false, window, cx);
    }

    fn backspace(&mut self, _: &BackspaceCell, window: &mut Window, cx: &mut Context<Self>) {
        crate::editing::begin(&self.shared, Some(String::new()), true, window, cx);
    }

    fn dismiss(&mut self, _: &Dismiss, _: &mut Window, cx: &mut Context<Self>) {
        self.state().edit(cx, |s| {
            s.marquee = None;
            s.cut = None;
        });
    }

    // ---- mouse ---------------------------------------------------------------

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let frame = self.frame.borrow().clone();
        let (x, y) = frame.local(event.position);
        let shift = event.modifiers.shift;
        let add = event.modifiers.control || event.modifiers.platform;

        // The scrollbars first: they sit over the cells' edge.
        if x >= frame.width - BAR && y >= frame.head_h && y < frame.height - BAR {
            let (top, len) = frame.v_thumb;
            let grab = if y >= top && y < top + len { y - top } else { len / 2.0 };
            self.drag = Drag::ScrollV { grab };
            self.scroll_bar_to(y - grab, true, &frame);
            cx.notify();
            return;
        }
        if y >= frame.height - BAR && x >= frame.head_w && x < frame.width - BAR {
            let (left, len) = frame.h_thumb;
            let grab = if x >= left && x < left + len { x - left } else { len / 2.0 };
            self.drag = Drag::ScrollH { grab };
            self.scroll_bar_to(x - grab, false, &frame);
            cx.notify();
            return;
        }
        // What the work packages put over the cells takes the press first:
        // a filter button (WP2), a chart (WP3).
        if crate::filter::mouse_down(&self.shared, &frame, x, y, window, cx)
            || crate::chart::mouse_down(&self.shared, &frame, x, y, window, cx)
        {
            cx.notify();
            return;
        }

        // A click anywhere while a cell is being typed in either points at a
        // cell for the formula, or finishes the typing first.
        let editing = self.state().read(cx).editing.is_some();
        if editing && x >= frame.head_w && y >= frame.head_h {
            if let (Some(col), Some(row)) = (frame.col_at(x), frame.row_at(y))
                && crate::editing::can_point(&self.shared, window, cx)
            {
                let cell = CellRef::new(row, col);
                crate::editing::point_at(&self.shared, Range::cell(cell), window, cx);
                self.drag = Drag::Point { from: cell };
                return;
            }
            if !crate::editing::commit(&self.shared, crate::state::Step::Stay, window, cx) {
                return;
            }
        }
        window.focus(&self.shared.grid_focus, cx);

        if x < frame.head_w && y < frame.head_h {
            self.state().edit(cx, |s| s.select_all());
            return;
        }

        if y < frame.head_h {
            // A heading's right edge resizes; a double click there fits it.
            if let Some(edge) = self.col_edge(&frame, x) {
                if event.click_count >= 2 {
                    self.autofit_col(edge, window, cx);
                    return;
                }
                let width = self.state().read(cx).sheet_ref().cols.size(edge);
                self.drag = Drag::ResizeCol { col: edge, from_x: x, from_size: width };
                return;
            }
            let Some(col) = frame.col_at(x) else { return };
            self.state().edit(cx, |s| {
                let from = if shift { s.selection.anchor.col } else { col };
                if shift {
                    let range = Range::new(CellRef::new(0, from), CellRef::new(aos_core::MAX_ROWS - 1, col));
                    if let Some(last) = s.selection.ranges.last_mut() {
                        *last = range;
                    }
                } else {
                    s.select_columns(col, col, add);
                }
            });
            self.drag = Drag::Columns { from: col };
            return;
        }

        if x < frame.head_w {
            if let Some(edge) = self.row_edge(&frame, y) {
                if event.click_count >= 2 {
                    self.autofit_row(edge, window, cx);
                    return;
                }
                let height = self.state().read(cx).sheet_ref().rows.size(edge);
                self.drag = Drag::ResizeRow { row: edge, from_y: y, from_size: height };
                return;
            }
            let Some(row) = frame.row_at(y) else { return };
            self.state().edit(cx, |s| {
                if shift {
                    let from = s.selection.anchor.row;
                    let range = Range::new(CellRef::new(from, 0), CellRef::new(row, aos_core::MAX_COLS - 1));
                    if let Some(last) = s.selection.ranges.last_mut() {
                        *last = range;
                    }
                } else {
                    s.select_rows(row, row, add);
                }
            });
            self.drag = Drag::Rows { from: row };
            return;
        }

        // The fill handle, at the bottom right of the selection.
        let source = self.state().read(cx).selection.current();
        if let Some((left, top, width, height)) = frame.rect_of(source) {
            let (hx, hy) = (left + width, top + height);
            if (x - hx).abs() <= HANDLE && (y - hy).abs() <= HANDLE {
                self.drag = Drag::Fill { source, target: source };
                return;
            }
        }

        let (Some(col), Some(row)) = (frame.col_at(x), frame.row_at(y)) else {
            return;
        };
        let cell = CellRef::new(row, col);
        if event.click_count >= 2 {
            self.state().edit(cx, |s| s.select_cell(cell));
            crate::editing::begin(&self.shared, None, false, window, cx);
            return;
        }
        self.state().edit(cx, |s| {
            if shift {
                s.extend_to(cell);
            } else if add {
                s.add_cell(cell);
            } else {
                s.select_cell(cell);
            }
        });
        self.drag = Drag::Cells;
    }

    fn right_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let frame = self.frame.borrow().clone();
        let (x, y) = frame.local(event.position);
        if self.state().read(cx).editing.is_some()
            && !crate::editing::commit(&self.shared, crate::state::Step::Stay, window, cx)
        {
            return;
        }
        window.focus(&self.shared.grid_focus, cx);
        let (wx, wy) = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
        let menu = if y < frame.head_h && x >= frame.head_w {
            let Some(col) = frame.col_at(x) else { return };
            self.state().edit(cx, |s| {
                let range = s.selection.current();
                if !(range.is_whole_cols() && col >= range.start.col && col <= range.end.col) {
                    s.select_columns(col, col, false);
                }
            });
            crate::state::ContextMenu::Columns { x: wx, y: wy }
        } else if x < frame.head_w && y >= frame.head_h {
            let Some(row) = frame.row_at(y) else { return };
            self.state().edit(cx, |s| {
                let range = s.selection.current();
                if !(range.is_whole_rows() && row >= range.start.row && row <= range.end.row) {
                    s.select_rows(row, row, false);
                }
            });
            crate::state::ContextMenu::Rows { x: wx, y: wy }
        } else {
            if let (Some(col), Some(row)) = (frame.col_at(x), frame.row_at(y)) {
                let cell = CellRef::new(row, col);
                self.state().edit(cx, |s| {
                    if !s.selection.contains(cell) {
                        s.select_cell(cell);
                    }
                });
            }
            crate::state::ContextMenu::Cells { x: wx, y: wy }
        };
        self.state().edit(cx, |s| s.context_menu = Some(menu));
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag == Drag::None {
            // Hovering: a note's card shows over its cell (WP7).
            let frame = self.frame.borrow();
            let (x, y) = frame.local(event.position);
            if crate::notes::hover(&self.shared, &frame, x, y, cx) {
                cx.notify();
            }
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.finish_drag(window, cx);
            return;
        }
        let frame = self.frame.borrow().clone();
        let (x, y) = frame.local(event.position);
        self.edge_scroll(&frame, x, y);
        match self.drag.clone() {
            Drag::None => {}
            Drag::Cells => {
                if let (Some(col), Some(row)) = (frame.col_at(x), frame.row_at(y)) {
                    self.state().edit(cx, |s| s.extend_to(CellRef::new(row, col)));
                }
            }
            Drag::Columns { from } => {
                if let Some(col) = frame.col_at(x) {
                    self.state().edit(cx, |s| {
                        let range = Range::new(CellRef::new(0, from), CellRef::new(aos_core::MAX_ROWS - 1, col));
                        if let Some(last) = s.selection.ranges.last_mut() {
                            *last = range;
                        }
                    });
                }
            }
            Drag::Rows { from } => {
                if let Some(row) = frame.row_at(y) {
                    self.state().edit(cx, |s| {
                        let range = Range::new(CellRef::new(from, 0), CellRef::new(row, aos_core::MAX_COLS - 1));
                        if let Some(last) = s.selection.ranges.last_mut() {
                            *last = range;
                        }
                    });
                }
            }
            Drag::Fill { source, .. } => {
                if let (Some(col), Some(row)) = (frame.col_at(x), frame.row_at(y)) {
                    self.drag = Drag::Fill { source, target: fill_target(source, CellRef::new(row, col)) };
                    cx.notify();
                }
            }
            Drag::ResizeCol { col, from_x, from_size } => {
                let scale = self.state().read(cx).scale();
                let width = (from_size + (x - from_x) / scale).max(0.0);
                self.state().edit(cx, |s| {
                    let sheet = s.sheet;
                    s.book.set_col_width(sheet, col, col, width.round());
                });
            }
            Drag::ResizeRow { row, from_y, from_size } => {
                let scale = self.state().read(cx).scale();
                let height = (from_size + (y - from_y) / scale).max(0.0);
                self.state().edit(cx, |s| {
                    let sheet = s.sheet;
                    s.book.set_row_height(sheet, row, row, height.round());
                });
            }
            Drag::Point { from } => {
                if let (Some(col), Some(row)) = (frame.col_at(x), frame.row_at(y)) {
                    crate::editing::point_at(&self.shared, Range::new(from, CellRef::new(row, col)), window, cx);
                }
            }
            Drag::ScrollV { grab } => {
                self.scroll_bar_to(y - grab, true, &frame);
                cx.notify();
            }
            Drag::ScrollH { grab } => {
                self.scroll_bar_to(x - grab, false, &frame);
                cx.notify();
            }
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_drag(window, cx);
        // A selection made with Format Painter armed takes its format (WP12).
        crate::clipboard::mouse_up(&self.shared, window, cx);
    }

    fn finish_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::Fill { source, target } if target != source => {
                self.state().edit(cx, |s| s.fill_to(target));
            }
            Drag::Point { .. } => crate::editing::refocus(&self.shared, window, cx),
            _ => {}
        }
        cx.notify();
    }

    /// While a drag runs past an edge, the sheet scrolls to follow it.
    fn edge_scroll(&mut self, frame: &Frame, x: f32, y: f32) {
        if !matches!(self.drag, Drag::Cells | Drag::Fill { .. } | Drag::Point { .. } | Drag::Columns { .. } | Drag::Rows { .. }) {
            return;
        }
        let step = 24.0;
        if y > frame.height - BAR && !matches!(self.drag, Drag::Columns { .. }) {
            self.scroll_y += step;
        } else if y < frame.head_h && y > 0.0 && self.scroll_y > 0.0 && !matches!(self.drag, Drag::Columns { .. }) {
            self.scroll_y = (self.scroll_y - step).max(0.0);
        }
        if x > frame.width - BAR && !matches!(self.drag, Drag::Rows { .. }) {
            self.scroll_x += step;
        } else if x < frame.head_w && x > 0.0 && self.scroll_x > 0.0 && !matches!(self.drag, Drag::Rows { .. }) {
            self.scroll_x = (self.scroll_x - step).max(0.0);
        }
    }

    fn scroll_bar_to(&mut self, at: f32, vertical: bool, frame: &Frame) {
        if vertical {
            let track = (frame.height - BAR - frame.frozen_y).max(1.0);
            let fraction = ((at - frame.frozen_y) / (track - frame.v_thumb.1).max(1.0)).clamp(0.0, 1.0);
            self.scroll_y = f64::from(fraction) * frame.v_range;
        } else {
            let track = (frame.width - BAR - frame.frozen_x).max(1.0);
            let fraction = ((at - frame.frozen_x) / (track - frame.h_thumb.1).max(1.0)).clamp(0.0, 1.0);
            self.scroll_x = f64::from(fraction) * frame.h_range;
        }
    }

    fn col_edge(&self, frame: &Frame, x: f32) -> Option<u32> {
        frame.cols.iter().find(|c| (x - (c.at + c.size)).abs() <= GRIP).map(|c| c.index)
    }

    fn row_edge(&self, frame: &Frame, y: f32) -> Option<u32> {
        frame.rows.iter().find(|r| (y - (r.at + r.size)).abs() <= GRIP).map(|r| r.index)
    }

    /// Fit a column to the widest thing shown in it, as a double click on its
    /// edge does in Excel. Every selected column when the one clicked is
    /// among them.
    fn autofit_col(&mut self, col: u32, window: &mut Window, cx: &mut Context<Self>) {
        let (first, last) = {
            let s = self.state().read(cx);
            let range = s.selection.current();
            if range.is_whole_cols() && col >= range.start.col && col <= range.end.col {
                (range.start.col, range.end.col)
            } else {
                (col, col)
            }
        };
        autofit_cols(self.state(), first, last, window, cx);
    }

    /// Fit a row to the tallest thing in it, every selected row when the one
    /// clicked is among them.
    fn autofit_row(&mut self, row: u32, window: &mut Window, cx: &mut Context<Self>) {
        let (first, last) = {
            let s = self.state().read(cx);
            let range = s.selection.current();
            if range.is_whole_rows() && row >= range.start.row && row <= range.end.row {
                (range.start.row, range.end.row)
            } else {
                (row, row)
            }
        };
        autofit_rows(self.state(), first, last, window, cx);
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let row = f64::from(self.state().read(cx).sheet_ref().rows.default_size());
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(p) => (f64::from(f32::from(p.x)), f64::from(f32::from(p.y))),
            ScrollDelta::Lines(l) => (f64::from(l.x) * row * 3.0, f64::from(l.y) * row * 3.0),
        };
        if event.modifiers.control || event.modifiers.platform {
            self.state().edit(cx, |s| if dy > 0.0 { s.zoom_in() } else if dy < 0.0 { s.zoom_out() });
            return;
        }
        let scale = f64::from(self.state().read(cx).scale());
        if event.modifiers.shift && dx == 0.0 {
            self.scroll_x = (self.scroll_x - dy / scale).max(0.0);
        } else {
            self.scroll_x = (self.scroll_x - dx / scale).max(0.0);
            self.scroll_y = (self.scroll_y - dy / scale).max(0.0);
        }
        cx.notify();
    }

    /// Scroll so the active cell is on screen, when it has moved since the
    /// last frame. Moving the selection is the only thing that does this:
    /// scrolling away from it with the wheel leaves it where it is.
    fn follow_active(&mut self, cx: &mut Context<Self>) {
        let (sheet, active, freeze, scale) = {
            let s = self.state().read(cx);
            (s.sheet, s.selection.active, s.sheet_ref().freeze, s.scale())
        };
        if self.seen == (sheet, active) {
            return;
        }
        if self.seen.0 != sheet {
            self.scroll_x = 0.0;
            self.scroll_y = 0.0;
        }
        self.seen = (sheet, active);
        let frame = self.frame.borrow().clone();
        if frame.width <= 0.0 {
            return;
        }
        let s = self.state().read(cx);
        let axes = s.sheet_ref();
        let (fr, fc) = freeze.map(|f| (f.row, f.col)).unwrap_or((0, 0));
        let view_w = f64::from((frame.width - BAR - frame.frozen_x) / scale);
        let view_h = f64::from((frame.height - BAR - frame.frozen_y) / scale);
        let frozen_w = axes.cols.offset(fc);
        let frozen_h = axes.rows.offset(fr);
        if active.col >= fc {
            let left = axes.cols.offset(active.col) - frozen_w;
            let right = left + f64::from(axes.cols.size(active.col));
            if left < self.scroll_x {
                self.scroll_x = left;
            } else if right > self.scroll_x + view_w {
                self.scroll_x = (right - view_w).max(0.0);
            }
        }
        if active.row >= fr {
            let top = axes.rows.offset(active.row) - frozen_h;
            let bottom = top + f64::from(axes.rows.size(active.row));
            if top < self.scroll_y {
                self.scroll_y = top;
            } else if bottom > self.scroll_y + view_h {
                self.scroll_y = (bottom - view_h).max(0.0);
            }
        }
    }
}

/// Where a fill handle dragged to `to` fills: down, up, right or left of the
/// source, whichever way the pointer has gone furthest, as Excel decides.
fn fill_target(source: Range, to: CellRef) -> Range {
    let below = i64::from(to.row) - i64::from(source.end.row);
    let above = i64::from(source.start.row) - i64::from(to.row);
    let right = i64::from(to.col) - i64::from(source.end.col);
    let left = i64::from(source.start.col) - i64::from(to.col);
    let vertical = below.max(above);
    let sideways = right.max(left);
    if vertical <= 0 && sideways <= 0 {
        return source;
    }
    if vertical >= sideways {
        if below > 0 {
            Range::new(source.start, CellRef::new(to.row, source.end.col))
        } else {
            Range::new(CellRef::new(to.row, source.start.col), source.end)
        }
    } else if right > 0 {
        Range::new(source.start, CellRef::new(source.end.row, to.col))
    } else {
        Range::new(CellRef::new(source.start.row, to.col), source.end)
    }
}

// ---- drawing ----------------------------------------------------------------------

/// A family name the machine can draw, worked out once per name.
fn family(name: &str) -> SharedString {
    thread_local! {
        static RESOLVED: RefCell<HashMap<String, SharedString>> = RefCell::new(HashMap::new());
    }
    RESOLVED.with(|resolved| {
        resolved
            .borrow_mut()
            .entry(name.to_string())
            .or_insert_with(|| SharedString::from(crate::fonts::resolve(name)))
            .clone()
    })
}

/// The font a cell is drawn in. A cell with no font of its own is in the
/// workbook's default font, `default_font`.
fn font_of(style: &aos_core::Style, default_font: &str) -> Font {
    let mut font = gpui::font(family(style.font.as_deref().unwrap_or(default_font)));
    if style.bold {
        font.weight = FontWeight::BOLD;
    }
    if style.italic {
        font.style = FontStyle::Italic;
    }
    font
}

/// Points to pixels, at the zoom: Excel's 11 point text is about 15 pixels.
fn font_px(style: &aos_core::Style, scale: f32) -> Pixels {
    px(style.points() * 96.0 / 72.0 * scale)
}

fn shape(
    text: &str,
    style: &aos_core::Style,
    default_font: &str,
    colour: Hsla,
    scale: f32,
    window: &mut Window,
) -> gpui::ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: font_of(style, default_font),
        color: colour,
        background_color: None,
        underline: style.underline.then_some(UnderlineStyle { thickness: px(1.0), color: Some(colour), wavy: false }),
        strikethrough: style.strike.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(colour) }),
    };
    window.text_system().shape_line(SharedString::from(text.to_string()), font_px(style, scale), &[run], None)
}

/// A cell's text in its rich runs, each in its own font and colour over the
/// cell's style, at the cell's size.
fn shape_rich(
    rich: &aos_core::rich::RichText,
    style: &aos_core::Style,
    default_font: &str,
    colour: Hsla,
    scale: f32,
    window: &mut Window,
) -> gpui::ShapedLine {
    let mut text = String::new();
    let mut runs = Vec::with_capacity(rich.runs.len());
    for run in &rich.runs {
        if run.text.is_empty() {
            continue;
        }
        let own = run.font.as_ref().map(|f| f.over(style));
        let st = own.as_ref().unwrap_or(style);
        let ink = own.as_ref().and_then(|o| o.color).map(rgb).unwrap_or(colour);
        text.push_str(&run.text);
        runs.push(TextRun {
            len: run.text.len(),
            font: font_of(st, default_font),
            color: ink,
            background_color: None,
            underline: st.underline.then_some(UnderlineStyle { thickness: px(1.0), color: Some(ink), wavy: false }),
            strikethrough: st.strike.then_some(StrikethroughStyle { thickness: px(1.0), color: Some(ink) }),
        });
    }
    window.text_system().shape_line(SharedString::from(text), font_px(style, scale), &runs, None)
}

pub fn rgb(colour: u32) -> Hsla {
    gpui::rgb(colour).into()
}

/// Fit columns `first..=last` to the widest text shown in them (AutoFit
/// Column Width).
pub fn autofit_cols(state: &Entity<AppState>, first: u32, last: u32, window: &mut Window, cx: &mut App) {
    // A whole-sheet selection fits only the columns in use.
    let Some(used) = state.read(cx).sheet_ref().used_range() else { return };
    let last = last.min(used.end.col);
    if first > last {
        return;
    }
    let widths: Vec<(u32, f32)> = {
        let s = state.read(cx);
        let sheet = s.sheet;
        (first..=last)
            .map(|c| {
                let mut widest: f32 = 0.0;
                let column = Range::new(CellRef::new(0, c), CellRef::new(aos_core::MAX_ROWS - 1, c));
                for (at, _) in s.sheet_ref().cells_in_columns(column).take(20_000) {
                    let view = s.book.view(sheet, at);
                    if view.text.is_empty() {
                        continue;
                    }
                    let style = s.book.style_at(sheet, at);
                    for line in view.text.split('\n') {
                        let shaped = shape(line, style, s.book.default_font(), Hsla::default(), 1.0, window);
                        widest = widest.max(f32::from(shaped.width()) + f32::from(style.indent) * 9.0);
                    }
                }
                (c, if widest == 0.0 { s.sheet_ref().cols.default_size() } else { (widest + 10.0).ceil() })
            })
            .collect()
    };
    state.edit(cx, |s| {
        let sheet = s.sheet;
        s.book.transaction(|b| {
            for (c, width) in widths {
                b.set_col_width(sheet, c, c, width);
            }
        });
    });
}

/// Fit rows `first..=last` to the tallest text in them, wrapped text by the
/// lines it takes in its column (AutoFit Row Height).
pub fn autofit_rows(state: &Entity<AppState>, first: u32, last: u32, window: &mut Window, cx: &mut App) {
    let Some(used) = state.read(cx).sheet_ref().used_range() else { return };
    let last = last.min(used.end.row);
    if first > last {
        return;
    }
    let heights: Vec<(u32, f32)> = {
        let s = state.read(cx);
        let sheet = s.sheet;
        let shown = s.sheet_ref();
        let base = shown.rows.default_size();
        let rows = Range::new(CellRef::new(first, 0), CellRef::new(last, aos_core::MAX_COLS - 1));
        let mut tallest: std::collections::BTreeMap<u32, f32> = (first..=last).map(|r| (r, 0.0)).collect();
        for (at, _) in shown.cells_in(rows).take(200_000) {
            if shown.merge_at(at).is_some() {
                continue;
            }
            let view = s.book.view(sheet, at);
            let style = s.book.style_at(sheet, at);
            let line_h = f32::from(font_px(style, 1.0)) * 1.25;
            if view.text.is_empty() {
                continue;
            }
            let lines = if style.wrap {
                let width = shown.cols.size(at.col) - 6.0 - f32::from(style.indent) * 9.0;
                wrap(&view.text, style, s.book.default_font(), 1.0, width.max(1.0), window).len().max(1)
            } else {
                view.text.split('\n').count()
            };
            let need = line_h * lines as f32 + 1.0;
            if let Some(t) = tallest.get_mut(&at.row) {
                *t = t.max(need);
            }
        }
        tallest.into_iter().map(|(r, h)| (r, if h == 0.0 { base } else { h.max(base).ceil() })).collect()
    };
    state.edit(cx, |s| {
        let sheet = s.sheet;
        s.book.transaction(|b| {
            for (r, height) in heights {
                b.set_row_height(sheet, r, r, height);
            }
        });
    });
}

/// Break `text` into lines no wider than `width`, at spaces where it can.
fn wrap(
    text: &str,
    style: &aos_core::Style,
    default_font: &str,
    scale: f32,
    width: f32,
    window: &mut Window,
) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            let wide = f32::from(shape(&candidate, style, default_font, Hsla::default(), scale, window).width());
            if wide > width && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            } else {
                line = candidate;
            }
        }
        lines.push(line);
    }
    lines
}

/// Everything the paint needs, read from the state before the closure that
/// paints runs, so the paint never has to hold the state.
struct Picture {
    colours: Colours,
    scale: f32,
    scroll_x: f64,
    scroll_y: f64,
    show_headings: bool,
    show_formulas: bool,
    fill_preview: Option<Range>,
    /// The references in the formula being typed.
    references: Vec<(Option<String>, Range)>,
}

fn paint_grid(
    state: &Entity<AppState>,
    picture: Picture,
    frame_out: &Rc<RefCell<Frame>>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    // Leased rather than read, so the workbook can be walked while text is
    // shaped and painted, which needs the app mutably. Nothing is changed.
    state.update(cx, |s, cx| paint_sheet(s, picture, frame_out, bounds, window, cx));
}

fn paint_sheet(
    s: &AppState,
    picture: Picture,
    frame_out: &Rc<RefCell<Frame>>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let c = picture.colours;
    let scale = picture.scale;
    let sheet_index = s.sheet;
    let sheet = s.sheet_ref();
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let origin = bounds.origin;
    let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
    let rect = |x: f32, y: f32, w: f32, h: f32| Bounds::new(at(x, y), size(px(w.max(0.0)), px(h.max(0.0))));

    // ---- where everything is ----
    let (fr, fc) = sheet.freeze.map(|f| (f.row, f.col)).unwrap_or((0, 0));
    let last_row_label = {
        let bottom = sheet.rows.index_at(picture.scroll_y + sheet.rows.offset(fr) + f64::from(height / scale));
        (bottom + 1).to_string()
    };
    let head_w = if picture.show_headings { (last_row_label.len() as f32 * 7.5 + 14.0).max(34.0) * scale } else { 0.0 };
    let head_h = if picture.show_headings { HEAD_H * scale } else { 0.0 };
    let body_w = width - BAR;
    let body_h = height - BAR;
    s.view_size.set(((body_w - head_w).max(1.0), (body_h - head_h).max(1.0)));

    let mut cols = Vec::new();
    let mut x = head_w;
    for col in 0..fc {
        let w = sheet.cols.size(col) * scale;
        cols.push(Line { index: col, at: x, size: w });
        x += w;
    }
    let frozen_x = x;
    let frozen_w = sheet.cols.offset(fc);
    let mut col = sheet.cols.index_at(frozen_w + picture.scroll_x).max(fc);
    let mut x = frozen_x + ((sheet.cols.offset(col) - frozen_w - picture.scroll_x) as f32) * scale;
    while x < body_w && col < aos_core::MAX_COLS {
        let w = sheet.cols.size(col) * scale;
        cols.push(Line { index: col, at: x, size: w });
        x += w;
        col += 1;
    }

    let mut rows = Vec::new();
    let mut y = head_h;
    for row in 0..fr {
        let h = sheet.rows.size(row) * scale;
        rows.push(Line { index: row, at: y, size: h });
        y += h;
    }
    let frozen_y = y;
    let frozen_h = sheet.rows.offset(fr);
    let mut row = sheet.rows.index_at(frozen_h + picture.scroll_y).max(fr);
    let mut y = frozen_y + ((sheet.rows.offset(row) - frozen_h - picture.scroll_y) as f32) * scale;
    let first_scrolled = row;
    while y < body_h && row < aos_core::MAX_ROWS {
        let h = sheet.rows.size(row) * scale;
        rows.push(Line { index: row, at: y, size: h });
        y += h;
        row += 1;
    }
    let page_rows = row.saturating_sub(first_scrolled).saturating_sub(1).max(1);

    let used = sheet.used_range().map(|r| r.end).unwrap_or_default();
    let v_content = sheet.rows.offset((used.row + SLACK_ROWS).min(aos_core::MAX_ROWS)) - frozen_h;
    let h_content = sheet.cols.offset((used.col + SLACK_COLS).min(aos_core::MAX_COLS)) - frozen_w;
    let view_h = f64::from((body_h - frozen_y) / scale).max(1.0);
    let view_w = f64::from((body_w - frozen_x) / scale).max(1.0);
    let v_range = (v_content - view_h).max(picture.scroll_y).max(0.0);
    let h_range = (h_content - view_w).max(picture.scroll_x).max(0.0);
    let v_track = body_h - frozen_y;
    let h_track = body_w - frozen_x;
    let v_len = (v_track * (view_h / (view_h + v_range)) as f32).clamp(16.0, v_track.max(16.0));
    let h_len = (h_track * (view_w / (view_w + h_range)) as f32).clamp(16.0, h_track.max(16.0));
    let v_top = frozen_y + if v_range > 0.0 { ((picture.scroll_y / v_range) as f32) * (v_track - v_len) } else { 0.0 };
    let h_left = frozen_x + if h_range > 0.0 { ((picture.scroll_x / h_range) as f32) * (h_track - h_len) } else { 0.0 };

    let frame = Frame {
        origin,
        width,
        height,
        head_w,
        head_h,
        rows: rows.clone(),
        cols: cols.clone(),
        frozen_x,
        frozen_y,
        page_rows,
        v_thumb: (v_top, v_len),
        h_thumb: (h_left, h_len),
        v_range,
        h_range,
    };

    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        // ---- the paper and the gridlines ----
        window.paint_quad(fill(rect(0.0, 0.0, width, height), c.paper));
        let right_edge = cols.last().map(|l| l.at + l.size).unwrap_or(head_w).min(body_w);
        let bottom_edge = rows.last().map(|l| l.at + l.size).unwrap_or(head_h).min(body_h);
        if sheet.show_gridlines {
            for line in &cols {
                if line.size > 0.0 {
                    window.paint_quad(fill(rect(line.at + line.size - 1.0, head_h, 1.0, bottom_edge - head_h), c.grid_line));
                }
            }
            for line in &rows {
                if line.size > 0.0 {
                    window.paint_quad(fill(rect(head_w, line.at + line.size - 1.0, right_edge - head_w, 1.0), c.grid_line));
                }
            }
        }

        let merges: Vec<Range> = sheet
            .merges
            .iter()
            .copied()
            .filter(|m| frame.rect_of(*m).is_some())
            .collect();
        let in_merge = |cell: CellRef| merges.iter().find(|m| m.contains(cell)).copied();

        // ---- fills, then the merged areas over the gridlines ----
        for r in &rows {
            for cl in &cols {
                let cell = CellRef::new(r.index, cl.index);
                if in_merge(cell).is_some() {
                    continue;
                }
                let style = s.book.style_at(sheet_index, cell);
                let decor = s.book.decoration(sheet_index, cell);
                if let Some(colour) = decor.fill.or(style.fill) {
                    window.paint_quad(fill(rect(cl.at, r.at, cl.size, r.size), rgb(colour)));
                }
                paint_decoration(&decor, origin, (cl.at, r.at, cl.size, r.size), scale, window);
            }
        }
        for merge in &merges {
            if let Some((mx, my, mw, mh)) = frame.rect_of(*merge) {
                let style = s.book.style_at(sheet_index, merge.start);
                let decor = s.book.decoration(sheet_index, merge.start);
                let colour = decor.fill.or(style.fill).map(rgb).unwrap_or(c.paper);
                window.paint_quad(fill(rect(mx, my, mw - 1.0, mh - 1.0), colour));
                paint_decoration(&decor, origin, (mx, my, mw, mh), scale, window);
            }
        }

        // ---- borders ----
        for r in &rows {
            for cl in &cols {
                let cell = CellRef::new(r.index, cl.index);
                let borders = s.book.style_at(sheet_index, cell).borders;
                let edge = |b: aos_core::Border| -> Option<(f32, Hsla)> {
                    let w = match b.style {
                        BorderStyle::None => return None,
                        BorderStyle::Medium | BorderStyle::Double => 2.0,
                        BorderStyle::Thick => 3.0,
                        _ => 1.0,
                    };
                    Some((w, b.color.map(rgb).unwrap_or(gpui::black())))
                };
                if let Some((w, colour)) = edge(borders.top) {
                    window.paint_quad(fill(rect(cl.at - 1.0, r.at - 1.0, cl.size + 1.0, w), colour));
                }
                if let Some((w, colour)) = edge(borders.bottom) {
                    window.paint_quad(fill(rect(cl.at - 1.0, r.at + r.size - w, cl.size + 1.0, w), colour));
                }
                if let Some((w, colour)) = edge(borders.left) {
                    window.paint_quad(fill(rect(cl.at - 1.0, r.at - 1.0, w, r.size + 1.0), colour));
                }
                if let Some((w, colour)) = edge(borders.right) {
                    window.paint_quad(fill(rect(cl.at + cl.size - w, r.at - 1.0, w, r.size + 1.0), colour));
                }
            }
        }

        // ---- what the cells say ----
        let editing_here = s.editing.as_ref().filter(|e| e.sheet == sheet_index).map(|e| e.cell);
        let body = rect(head_w, head_h, body_w - head_w, body_h - head_h);
        window.with_content_mask(Some(gpui::ContentMask { bounds: body }), |window| {
            for r in &rows {
                if r.size <= 0.0 {
                    continue;
                }
                for (ci, cl) in cols.iter().enumerate() {
                    let cell = CellRef::new(r.index, cl.index);
                    if Some(cell) == editing_here {
                        continue;
                    }
                    let (cx0, cy0, cw, ch) = match in_merge(cell) {
                        Some(m) if m.start == cell => match frame.rect_of(m) {
                            Some(found) => found,
                            None => continue,
                        },
                        Some(_) => continue,
                        None => (cl.at, r.at, cl.size, r.size),
                    };
                    if cw <= 0.0 {
                        continue;
                    }
                    let Some(stored) = sheet.get(cell) else { continue };
                    let view = s.book.view(sheet_index, cell);
                    let text = if picture.show_formulas {
                        match &stored.formula {
                            Some(formula) => format!("={formula}"),
                            None => view.text.clone(),
                        }
                    } else {
                        view.text.clone()
                    };
                    if text.is_empty() {
                        continue;
                    }
                    // What a rule, a table or a link draws the text in, over
                    // the cell's own style.
                    let decor = s.book.decoration(sheet_index, cell);
                    let decorated;
                    let mut style = s.book.style_at(sheet_index, cell);
                    if decor.changes_font() {
                        decorated = aos_core::Style {
                            bold: decor.bold.unwrap_or(style.bold),
                            italic: decor.italic.unwrap_or(style.italic),
                            underline: decor.underline.unwrap_or(style.underline),
                            strike: decor.strike.unwrap_or(style.strike),
                            ..style.clone()
                        };
                        style = &decorated;
                    }
                    let colour = decor.color.or(view.color).or(style.color).map(rgb).unwrap_or(c.ink);
                    let pad = 3.0 * scale;
                    let indent = f32::from(style.indent) * 9.0 * scale;
                    let line_h = f32::from(font_px(style, scale)) * 1.25;

                    if style.wrap && !picture.show_formulas {
                        let lines = wrap(&text, style, s.book.default_font(), scale, cw - pad * 2.0, window);
                        let total = line_h * lines.len() as f32;
                        let mut ly = match style.v_align {
                            VAlign::Top => cy0 + 1.0,
                            VAlign::Center => cy0 + (ch - total) / 2.0,
                            VAlign::Bottom => cy0 + ch - total - 1.0,
                        };
                        window.with_content_mask(Some(gpui::ContentMask { bounds: rect(cx0, cy0, cw, ch) }), |window| {
                            for line in lines {
                                let shaped = shape(&line, style, s.book.default_font(), colour, scale, window);
                                let lw = f32::from(shaped.width());
                                let lx = align_x(view.align, cx0, cw, lw, pad, indent);
                                let _ = shaped.paint(at(lx, ly), px(line_h), TextAlign::Left, None, window, cx);
                                ly += line_h;
                            }
                        });
                        continue;
                    }

                    // Runs of their own fonts and colours, while the text is
                    // still the one they were made for.
                    let rich = stored
                        .rich
                        .as_deref()
                        .filter(|r| !picture.show_formulas && !decor.changes_font() && r.matches(&text));
                    let mut shaped = match rich {
                        Some(r) => shape_rich(r, style, s.book.default_font(), colour, scale, window),
                        None => shape(&text, style, s.book.default_font(), colour, scale, window),
                    };
                    let mut lw = f32::from(shaped.width());
                    // A number that does not fit shows as hashes, never cut
                    // short: a cut off number is a different number.
                    if view.is_number && lw > cw - pad && !picture.show_formulas {
                        let hash = f32::from(shape("#", style, s.book.default_font(), colour, scale, window).width()).max(1.0);
                        let count = ((cw - pad) / hash).floor().max(1.0) as usize;
                        shaped = shape(&"#".repeat(count), style, s.book.default_font(), colour, scale, window);
                        lw = f32::from(shaped.width());
                    }
                    // Text runs on over empty neighbours, as Excel lets it.
                    let mut clip_left = cx0;
                    let mut clip_right = cx0 + cw;
                    if !view.is_number && lw > cw - pad && in_merge(cell).is_none() {
                        let spill_right = matches!(view.align, HAlign::Left | HAlign::General | HAlign::Center);
                        let spill_left = matches!(view.align, HAlign::Right | HAlign::Center);
                        if spill_right {
                            for next in &cols[ci + 1..] {
                                if clip_right - cx0 >= lw + pad * 2.0 || !sheet.is_empty_at(CellRef::new(r.index, next.index)) {
                                    break;
                                }
                                clip_right = next.at + next.size;
                            }
                        }
                        if spill_left {
                            for prev in cols[..ci].iter().rev() {
                                if cx0 + cw - clip_left >= lw + pad * 2.0 || !sheet.is_empty_at(CellRef::new(r.index, prev.index)) {
                                    break;
                                }
                                clip_left = prev.at;
                            }
                        }
                    }
                    let lx = match view.align {
                        HAlign::Center | HAlign::CenterAcross => cx0 + (cw - lw) / 2.0,
                        HAlign::Right => clip_right.min(cx0 + cw) - pad - lw,
                        _ => cx0 + pad + indent,
                    };
                    let lx = if matches!(view.align, HAlign::Right) && clip_left < cx0 { cx0 + cw - pad - lw } else { lx };
                    let ly = match style.v_align {
                        VAlign::Top => cy0 + 1.0,
                        VAlign::Center => cy0 + (ch - line_h) / 2.0,
                        VAlign::Bottom => cy0 + ch - line_h - 1.0,
                    };
                    window.with_content_mask(
                        Some(gpui::ContentMask { bounds: rect(clip_left, cy0, clip_right - clip_left, ch) }),
                        |window| {
                            let _ = shaped.paint(at(lx, ly), px(line_h), TextAlign::Left, None, window, cx);
                        },
                    );
                }
            }

            // ---- the references of the formula being typed ----
            if let Some(editing) = s.editing.as_ref() {
                for (index, (on_sheet, range)) in picture.references.iter().cloned().enumerate() {
                    let here = match &on_sheet {
                        Some(name) => name.eq_ignore_ascii_case(&sheet.name),
                        None => editing.sheet == sheet_index,
                    };
                    if !here {
                        continue;
                    }
                    if let Some((rx, ry, rw, rh)) = frame.rect_of(range) {
                        let colour = crate::editing::reference_colour(index);
                        window.paint_quad(gpui::outline(rect(rx - 1.0, ry - 1.0, rw + 1.0, rh + 1.0), colour, gpui::BorderStyle::Solid));
                        window.paint_quad(fill(rect(rx, ry, rw - 1.0, rh - 1.0), colour.opacity(0.08)));
                    }
                }
            }

            // ---- the selection ----
            let selection = &s.selection;
            let several = selection.ranges.len() > 1 || selection.current().area() > 1;
            for range in &selection.ranges {
                if let Some((sx, sy, sw, sh)) = frame.rect_of(*range) {
                    if several {
                        window.paint_quad(fill(rect(sx, sy, sw, sh), c.selection));
                    }
                    if selection.ranges.len() == 1 {
                        window.paint_quad(gpui::quad(
                            rect(sx - 1.0, sy - 1.0, sw + 1.0, sh + 1.0),
                            0.0,
                            gpui::transparent_black(),
                            px(2.0),
                            c.accent,
                            gpui::BorderStyle::Solid,
                        ));
                    }
                }
            }
            // The active cell stays clear inside a shaded range, so what is
            // being typed into is never in doubt.
            let active_area = sheet.merge_at(selection.active).unwrap_or(Range::cell(selection.active));
            if let Some((ax, ay, aw, ah)) = frame.rect_of(active_area) {
                if several {
                    window.paint_quad(fill(rect(ax, ay, aw - 1.0, ah - 1.0), c.paper));
                    redraw_active(s, sheet_index, active_area.start, rect(ax, ay, aw, ah), &picture, window, cx);
                }
                window.paint_quad(gpui::quad(
                    rect(ax - 1.0, ay - 1.0, aw + 1.0, ah + 1.0),
                    0.0,
                    gpui::transparent_black(),
                    px(if selection.ranges.len() == 1 && !several { 2.0 } else { 1.0 }),
                    c.accent,
                    gpui::BorderStyle::Solid,
                ));
            }
            // The fill handle.
            if selection.ranges.len() == 1
                && let Some((hx, hy, hw, hh)) = frame.rect_of(selection.current())
            {
                let (x1, y1) = (hx + hw, hy + hh);
                window.paint_quad(fill(rect(x1 - HANDLE / 2.0 - 1.0, y1 - HANDLE / 2.0 - 1.0, HANDLE + 2.0, HANDLE + 2.0), c.paper));
                window.paint_quad(fill(rect(x1 - HANDLE / 2.0, y1 - HANDLE / 2.0, HANDLE, HANDLE), c.accent));
            }
            // Where a fill handle drag would fill.
            if let Some(target) = picture.fill_preview
                && let Some((tx, ty, tw, th)) = frame.rect_of(target)
            {
                window.paint_quad(gpui::quad(
                    rect(tx - 1.0, ty - 1.0, tw + 1.0, th + 1.0),
                    0.0,
                    gpui::transparent_black(),
                    px(1.0),
                    c.ink_soft,
                    gpui::BorderStyle::Dashed,
                ));
            }
            // What Copy or Cut marked, until the next edit.
            if let Some((on, range)) = s.marquee
                && on == sheet_index
                && let Some((mx, my, mw, mh)) = frame.rect_of(range)
            {
                window.paint_quad(gpui::quad(
                    rect(mx - 1.0, my - 1.0, mw + 1.0, mh + 1.0),
                    0.0,
                    gpui::transparent_black(),
                    px(2.0),
                    c.accent_bright,
                    gpui::BorderStyle::Dashed,
                ));
            }

            // ---- what the work packages draw over the cells ----
            paint_layers(s, &frame, window, cx);
        });

        // ---- the frozen panes' dividers ----
        if fc > 0 {
            window.paint_quad(fill(rect(frozen_x - 1.0, head_h, 1.0, body_h - head_h), c.ink_faint));
        }
        if fr > 0 {
            window.paint_quad(fill(rect(head_w, frozen_y - 1.0, body_w - head_w, 1.0), c.ink_faint));
        }

        // ---- the headings ----
        if picture.show_headings {
            let selected_cols = |col: u32| selection_touches(&s.selection.ranges, None, Some(col));
            let selected_rows = |row: u32| selection_touches(&s.selection.ranges, Some(row), None);
            let whole_col = |col: u32| s.selection.ranges.iter().any(|r| r.is_whole_cols() && col >= r.start.col && col <= r.end.col);
            let whole_row = |row: u32| s.selection.ranges.iter().any(|r| r.is_whole_rows() && row >= r.start.row && row <= r.end.row);
            let head_style = aos_core::Style::default();
            let head_text = c.ink_soft;
            window.paint_quad(fill(rect(0.0, 0.0, width, head_h), c.grid_header));
            window.paint_quad(fill(rect(0.0, 0.0, head_w, height), c.grid_header));
            for cl in &cols {
                if cl.size <= 0.0 {
                    continue;
                }
                let lit = selected_cols(cl.index);
                if lit {
                    let colour = if whole_col(cl.index) { c.accent } else { c.accent_dim };
                    window.paint_quad(fill(rect(cl.at, 0.0, cl.size, head_h), colour));
                    window.paint_quad(fill(rect(cl.at, head_h - 2.0, cl.size, 2.0), c.accent));
                }
                window.paint_quad(fill(rect(cl.at + cl.size - 1.0, 0.0, 1.0, head_h), c.line));
                let label = aos_core::col_name(cl.index);
                let ink = if lit && whole_col(cl.index) { c.on_accent } else { head_text };
                let shaped = shape_ui(&label, &head_style, ink, scale, window);
                let lw = f32::from(shaped.width());
                window.with_content_mask(Some(gpui::ContentMask { bounds: rect(cl.at, 0.0, cl.size, head_h) }), |window| {
                    let _ = shaped.paint(at(cl.at + (cl.size - lw) / 2.0, (head_h - 14.0 * scale) / 2.0), px(14.0 * scale), TextAlign::Left, None, window, cx);
                });
            }
            for r in &rows {
                if r.size <= 0.0 {
                    continue;
                }
                let lit = selected_rows(r.index);
                if lit {
                    let colour = if whole_row(r.index) { c.accent } else { c.accent_dim };
                    window.paint_quad(fill(rect(0.0, r.at, head_w, r.size), colour));
                    window.paint_quad(fill(rect(head_w - 2.0, r.at, 2.0, r.size), c.accent));
                }
                window.paint_quad(fill(rect(0.0, r.at + r.size - 1.0, head_w, 1.0), c.line));
                let label = (r.index + 1).to_string();
                let ink = if lit && whole_row(r.index) { c.on_accent } else { head_text };
                let shaped = shape_ui(&label, &head_style, ink, scale, window);
                let lw = f32::from(shaped.width());
                window.with_content_mask(Some(gpui::ContentMask { bounds: rect(0.0, r.at, head_w, r.size) }), |window| {
                    let _ = shaped.paint(at(head_w - lw - 5.0 * scale, r.at + (r.size - 14.0 * scale) / 2.0), px(14.0 * scale), TextAlign::Left, None, window, cx);
                });
            }
            window.paint_quad(fill(rect(0.0, head_h - 1.0, width, 1.0), c.line));
            window.paint_quad(fill(rect(head_w - 1.0, 0.0, 1.0, height), c.line));
            // The corner, which selects everything.
            window.paint_quad(fill(rect(0.0, 0.0, head_w - 1.0, head_h - 1.0), c.surface_3));
        }

        // ---- the scrollbars ----
        window.paint_quad(fill(rect(width - BAR, 0.0, BAR, height), c.surface_2));
        window.paint_quad(fill(rect(0.0, height - BAR, width, BAR), c.surface_2));
        window.paint_quad(gpui::quad(rect(width - BAR + 2.0, v_top, BAR - 4.0, v_len), px(3.0), c.surface_4, 0.0, gpui::transparent_black(), gpui::BorderStyle::Solid));
        window.paint_quad(gpui::quad(rect(h_left, height - BAR + 2.0, h_len, BAR - 4.0), px(3.0), c.surface_4, 0.0, gpui::transparent_black(), gpui::BorderStyle::Solid));
    });

    *frame_out.borrow_mut() = frame;
}

/// What a cell's decoration adds besides its fill: a data bar, an icon set's
/// mark, and the corner triangle of a note or comment. `area` is the cell's
/// rectangle relative to the grid's `origin`, as `rect` takes them.
fn paint_decoration(decor: &aos_core::Decoration, origin: Point<Pixels>, area: (f32, f32, f32, f32), scale: f32, window: &mut Window) {
    let (x, y, w, h) = area;
    let at = |px_x: f32, px_y: f32| point(origin.x + px(px_x), origin.y + px(px_y));
    if let Some(bar) = decor.bar {
        let inset = 2.0 * scale;
        let width = ((w - inset * 2.0) * bar.fraction.clamp(0.0, 1.0)).max(0.0);
        window.paint_quad(fill(Bounds::new(at(x + inset, y + inset), size(px(width), px((h - inset * 2.0).max(0.0)))), rgb(bar.color).opacity(0.6)));
    }
    if let Some(icon) = decor.icon {
        let d = (h * 0.45).min(10.0 * scale);
        window.paint_quad(gpui::quad(
            Bounds::new(at(x + 3.0 * scale, y + (h - d) / 2.0), size(px(d), px(d))),
            px(d / 2.0),
            rgb(icon),
            0.0,
            gpui::transparent_black(),
            gpui::BorderStyle::Solid,
        ));
    }
    if let Some(corner) = decor.corner {
        let side = 6.0 * scale;
        let mut path = gpui::PathBuilder::fill();
        path.move_to(at(x + w - side - 1.0, y));
        path.line_to(at(x + w - 1.0, y));
        path.line_to(at(x + w - 1.0, y + side));
        if let Ok(path) = path.build() {
            window.paint_path(path, rgb(corner));
        }
    }
}

/// What the Excel parity work packages draw over the cells, bottom first:
/// page breaks, filter buttons, trace arrows, charts, the Format Painter's
/// marquee. Inside the cells' clip, so nothing runs over the headings.
fn paint_layers(s: &AppState, frame: &Frame, window: &mut Window, cx: &mut App) {
    let f = &s.features;
    crate::pagelayout::paint_overlay(&f.pagelayout, s, frame, window, cx); // WP8
    crate::filter::paint_overlay(&f.filter, s, frame, window, cx); // WP2
    crate::audit::paint_overlay(&f.audit, s, frame, window, cx); // WP10
    crate::chart::paint_overlay(&f.chart, s, frame, window, cx); // WP3
    crate::clipboard::paint_overlay(&f.clipboard, s, frame, window, cx); // WP12
}

/// The active cell's text again, after the selection shading covered it.
fn redraw_active(
    s: &AppState,
    sheet_index: usize,
    cell: CellRef,
    bounds: Bounds<Pixels>,
    picture: &Picture,
    window: &mut Window,
    cx: &mut App,
) {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if s.editing.as_ref().is_some_and(|e| e.sheet == sheet_index && e.cell == cell) {
        return;
    }
    let view = s.book.view(sheet_index, cell);
    if view.text.is_empty() {
        return;
    }
    let style = s.book.style_at(sheet_index, cell);
    let colour = view.color.map(rgb).or(style.color.map(rgb)).unwrap_or(picture.colours.ink);
    let shaped = shape(&view.text, style, s.book.default_font(), colour, picture.scale, window);
    let lw = f32::from(shaped.width());
    let pad = 3.0 * picture.scale;
    let line_h = f32::from(font_px(style, picture.scale)) * 1.25;
    let lx = align_x(view.align, x, w, lw, pad, 0.0);
    let ly = match style.v_align {
        VAlign::Top => y + 1.0,
        VAlign::Center => y + (h - line_h) / 2.0,
        VAlign::Bottom => y + h - line_h - 1.0,
    };
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        let _ = shaped.paint(point(px(lx), px(ly)), px(line_h), TextAlign::Left, None, window, cx);
    });
}

fn align_x(align: HAlign, x: f32, w: f32, lw: f32, pad: f32, indent: f32) -> f32 {
    match align {
        HAlign::Center | HAlign::CenterAcross => x + (w - lw) / 2.0,
        HAlign::Right => x + w - pad - lw - indent,
        _ => x + pad + indent,
    }
}

/// Heading labels, in the interface's own face rather than the sheet's.
fn shape_ui(text: &str, _style: &aos_core::Style, colour: Hsla, scale: f32, window: &mut Window) -> gpui::ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: gpui::font(crate::fonts::UI_FAMILY),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(SharedString::from(text.to_string()), px(11.0 * scale), &[run], None)
}

/// Whether any selected range covers this row (or this column).
fn selection_touches(ranges: &[Range], row: Option<u32>, col: Option<u32>) -> bool {
    ranges.iter().any(|r| match (row, col) {
        (Some(row), _) => row >= r.start.row && row <= r.end.row,
        (_, Some(col)) => col >= r.start.col && col <= r.end.col,
        _ => false,
    })
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_active(cx);
        // The focus comes back here whenever nothing else holds it, so the
        // arrows always mean something.
        if window.focused(cx).is_none() {
            window.focus(&self.shared.grid_focus, cx);
        }
        let c = *cx.colours();
        let (scale, show_headings, show_formulas, editing) = {
            let s = self.state().read(cx);
            (s.scale(), s.show_headings, s.show_formulas, s.editing.clone())
        };
        let picture = Picture {
            colours: c,
            scale,
            scroll_x: self.scroll_x,
            scroll_y: self.scroll_y,
            show_headings,
            show_formulas,
            fill_preview: match self.drag {
                Drag::Fill { target, .. } => Some(target),
                _ => None,
            },
            references: if editing.is_some() {
                crate::editing::references(self.shared.cell_input.read(cx).text())
            } else {
                Vec::new()
            },
        };
        // Elements the work packages float over the grid: a note's card
        // (WP7), the function list under the cell being typed in (WP10).
        let floating: Vec<AnyElement> = {
            let s = self.state().read(cx);
            let frame = self.frame.borrow();
            let mut out = crate::notes::elements(&s.features.notes, s, &frame, &c);
            out.extend(crate::autocomplete::elements(&s.features.autocomplete, s, &frame, &c));
            out
        };
        let state = self.state().clone();
        let frame = self.frame.clone();

        // The editor over the cell being typed in, placed from the last
        // frame: the cell is where it was a moment ago unless something
        // scrolled, and scrolling draws again.
        let overlay = editing.and_then(|editing| {
            let s = self.state().read(cx);
            if editing.sheet != s.sheet {
                return None;
            }
            let area = s.sheet_ref().merge_at(editing.cell).unwrap_or(Range::cell(editing.cell));
            let frame = self.frame.borrow();
            let (x, y, w, h) = frame.rect_of(area)?;
            let style = s.book.style_at(s.sheet, editing.cell).clone();
            // Wide enough for what has been typed, as Excel's editor grows.
            let typed = self.shared.cell_input.read(cx).text().to_string();
            let default_font = s.book.default_font();
            let wide = f32::from(shape(&typed, &style, default_font, Hsla::default(), scale, window).width()) + 12.0;
            let room = frame.width - BAR - x;
            let face = family(style.font.as_deref().unwrap_or(default_font));
            Some((x, y, w.max(wide).min(room.max(w)), h, style, face))
        });

        let mut cursor = CursorStyle::Arrow;
        if let Some(position) = Some(window.mouse_position()) {
            let frame = self.frame.borrow();
            let (x, y) = frame.local(position);
            if y >= 0.0 && y < frame.head_h && x >= frame.head_w && self.col_edge(&frame, x).is_some() {
                cursor = CursorStyle::ResizeLeftRight;
            } else if x >= 0.0 && x < frame.head_w && y >= frame.head_h && self.row_edge(&frame, y).is_some() {
                cursor = CursorStyle::ResizeUpDown;
            }
        }
        if matches!(self.drag, Drag::ResizeCol { .. }) {
            cursor = CursorStyle::ResizeLeftRight;
        } else if matches!(self.drag, Drag::ResizeRow { .. }) {
            cursor = CursorStyle::ResizeUpDown;
        } else if matches!(self.drag, Drag::Fill { .. }) {
            cursor = CursorStyle::Crosshair;
        }

        div()
            .id("grid")
            .key_context(CONTEXT)
            .track_focus(&self.shared.grid_focus)
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .size_full()
            .overflow_hidden()
            .cursor(cursor)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.act(cx, |s| s.step(-1, 0, false))))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.act(cx, |s| s.step(1, 0, false))))
            .on_action(cx.listener(|this, _: &MoveLeft, _, cx| this.act(cx, |s| s.step(0, -1, false))))
            .on_action(cx.listener(|this, _: &MoveRight, _, cx| this.act(cx, |s| s.step(0, 1, false))))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.act(cx, |s| s.step(-1, 0, true))))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.act(cx, |s| s.step(1, 0, true))))
            .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| this.act(cx, |s| s.step(0, -1, true))))
            .on_action(cx.listener(|this, _: &ExtendRight, _, cx| this.act(cx, |s| s.step(0, 1, true))))
            .on_action(cx.listener(|this, _: &JumpUp, _, cx| this.act(cx, |s| s.jump(-1, 0, false))))
            .on_action(cx.listener(|this, _: &JumpDown, _, cx| this.act(cx, |s| s.jump(1, 0, false))))
            .on_action(cx.listener(|this, _: &JumpLeft, _, cx| this.act(cx, |s| s.jump(0, -1, false))))
            .on_action(cx.listener(|this, _: &JumpRight, _, cx| this.act(cx, |s| s.jump(0, 1, false))))
            .on_action(cx.listener(|this, _: &JumpExtendUp, _, cx| this.act(cx, |s| s.jump(-1, 0, true))))
            .on_action(cx.listener(|this, _: &JumpExtendDown, _, cx| this.act(cx, |s| s.jump(1, 0, true))))
            .on_action(cx.listener(|this, _: &JumpExtendLeft, _, cx| this.act(cx, |s| s.jump(0, -1, true))))
            .on_action(cx.listener(|this, _: &JumpExtendRight, _, cx| this.act(cx, |s| s.jump(0, 1, true))))
            .on_action(cx.listener(|this, _: &RowStart, _, cx| this.act(cx, |s| s.home(false))))
            .on_action(cx.listener(|this, _: &RowStartExtend, _, cx| this.act(cx, |s| s.home(true))))
            .on_action(cx.listener(|this, _: &SheetStart, _, cx| this.act(cx, |s| s.ctrl_home(false))))
            .on_action(cx.listener(|this, _: &SheetStartExtend, _, cx| this.act(cx, |s| s.ctrl_home(true))))
            .on_action(cx.listener(|this, _: &SheetEnd, _, cx| this.act(cx, |s| s.ctrl_end(false))))
            .on_action(cx.listener(|this, _: &SheetEndExtend, _, cx| this.act(cx, |s| s.ctrl_end(true))))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                let rows = this.page_rows();
                this.act(cx, |s| s.page(-rows, false))
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                let rows = this.page_rows();
                this.act(cx, |s| s.page(rows, false))
            }))
            .on_action(cx.listener(|this, _: &PageUpExtend, _, cx| {
                let rows = this.page_rows();
                this.act(cx, |s| s.page(-rows, true))
            }))
            .on_action(cx.listener(|this, _: &PageDownExtend, _, cx| {
                let rows = this.page_rows();
                this.act(cx, |s| s.page(rows, true))
            }))
            .on_action(cx.listener(|this, _: &NextCell, _, cx| this.act(cx, |s| s.advance(crate::state::Step::Right))))
            .on_action(cx.listener(|this, _: &PreviousCell, _, cx| this.act(cx, |s| s.advance(crate::state::Step::Left))))
            .on_action(cx.listener(|this, _: &Enter, _, cx| {
                this.act(cx, |s| {
                    let step = s.enter_step(false);
                    s.advance(step)
                })
            }))
            .on_action(cx.listener(|this, _: &EnterBack, _, cx| {
                this.act(cx, |s| {
                    let step = s.enter_step(true);
                    s.advance(step)
                })
            }))
            .on_action(cx.listener(Self::edit_cell))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.act(cx, |s| s.select_region_or_all())))
            .on_action(cx.listener(|this, _: &SelectColumn, _, cx| {
                this.act(cx, |s| {
                    let r = s.selection.current();
                    s.select_columns(r.start.col, r.end.col, false)
                })
            }))
            .on_action(cx.listener(|this, _: &SelectRow, _, cx| {
                this.act(cx, |s| {
                    let r = s.selection.current();
                    s.select_rows(r.start.row, r.end.row, false)
                })
            }))
            .on_action(cx.listener(Self::dismiss))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(
                canvas(|_, _, _| {}, move |bounds, (), window, cx| paint_grid(&state, picture, &frame, bounds, window, cx))
                    .size_full(),
            )
            .children(floating)
            .when_some(overlay, |grid, (x, y, w, h, style, face)| {
                grid.child(
                    div()
                        .absolute()
                        .left(px(x - 1.0))
                        .top(px(y - 1.0))
                        .w(px(w + 1.0))
                        .h(px(h + 1.0))
                        .bg(style.fill.map(rgb).unwrap_or(c.paper))
                        .border_2()
                        .border_color(c.accent)
                        .text_size(font_px(&style, scale))
                        .font_family(face)
                        .text_color(style.color.map(rgb).unwrap_or(c.ink))
                        .when(style.bold, |d| d.font_weight(FontWeight::BOLD))
                        .when(style.italic, |d| d.italic())
                        .child(self.shared.cell_input.clone()),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(at: &str) -> CellRef {
        CellRef::parse(at).expect("a cell")
    }

    fn range(at: &str) -> Range {
        Range::parse(at).expect("a range")
    }

    #[test]
    fn the_fill_handle_fills_the_way_it_was_dragged_furthest() {
        let source = range("B2:C3");
        assert_eq!(fill_target(source, cell("C9")), range("B2:C9"));
        assert_eq!(fill_target(source, cell("H3")), range("B2:H3"));
        assert_eq!(fill_target(source, cell("B1")), range("B1:C3"));
        assert_eq!(fill_target(source, cell("A2")), range("A2:C3"));
        assert_eq!(fill_target(source, cell("C3")), source, "inside the source fills nothing");
        assert_eq!(fill_target(source, cell("F12")), range("B2:C12"), "down beats right when further");
    }

    #[test]
    fn a_selection_lights_the_headings_it_covers() {
        let ranges = [range("B2:D4")];
        assert!(selection_touches(&ranges, Some(2), None));
        assert!(!selection_touches(&ranges, Some(5), None));
        assert!(selection_touches(&ranges, None, Some(3)));
        assert!(!selection_touches(&ranges, None, Some(0)));
    }

    #[test]
    fn the_frame_finds_the_cell_under_the_pointer_and_past_its_edges() {
        let frame = Frame {
            cols: vec![Line { index: 4, at: 40.0, size: 64.0 }, Line { index: 5, at: 104.0, size: 64.0 }],
            rows: vec![Line { index: 9, at: 20.0, size: 20.0 }, Line { index: 10, at: 40.0, size: 20.0 }],
            ..Frame::default()
        };
        assert_eq!(frame.col_at(50.0), Some(4));
        assert_eq!(frame.col_at(110.0), Some(5));
        assert_eq!(frame.col_at(500.0), Some(6), "past the right edge is the next column");
        assert_eq!(frame.col_at(10.0), Some(3), "past the left edge is the one before");
        assert_eq!(frame.row_at(45.0), Some(10));
        assert_eq!(frame.rect_of(range("E10:F11")), Some((40.0, 20.0, 128.0, 40.0)));
        assert_eq!(frame.rect_of(range("A1:B2")), None);
    }
}
