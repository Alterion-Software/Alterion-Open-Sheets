//! Typing into a cell: starting, finishing, abandoning, and pointing.
//!
//! There are two places to type, the editor laid over the cell and the
//! formula bar, and they hold the same text: whatever is typed into one is
//! copied into the other as it happens, as Excel's two do.
//!
//! ```text
//!   type a key on the grid --> begin(typed, enter mode)   arrows commit
//!   F2 or a double click   --> begin(None, edit mode)     arrows move the caret
//!   click the formula bar  --> begin_in_bar               arrows move the caret
//!
//!   Enter / Tab / an arrow --> commit, then step
//!   Ctrl+Enter             --> commit into every selected cell
//!   Escape                 --> cancel, nothing written
//! ```
//!
//! **Pointing.** While a formula is being typed and the caret sits after
//! something that wants an operand (`=`, `(`, `,`, an operator), clicking a
//! cell, dragging over a range or pressing an arrow puts its reference in at
//! the caret instead of finishing the edit. A second click replaces the
//! reference the first one put in rather than adding another, which is how
//! somebody corrects a click without reaching for Backspace.

use aos_core::Range;
use gpui::{App, Focusable, Hsla, Window};

use crate::controls::{Direction, TextInputEvent};
use crate::state::{Editing, Edit, Step};
use crate::workspace::Shared;

/// Start typing into the active cell.
///
/// `typed` replaces what the cell holds, which is what typing over a cell
/// does; `None` edits what is there. `enter_mode` makes the arrows finish the
/// edit and move, as they do once somebody has typed over a cell.
pub fn begin(shared: &Shared, typed: Option<String>, enter_mode: bool, window: &mut Window, cx: &mut App) {
    let (sheet, cell, current) = {
        let s = shared.state.read(cx);
        (s.sheet, s.active(), s.book.input_text(s.sheet, s.active()))
    };
    let text = typed.unwrap_or(current);
    shared.state.edit(cx, |s| {
        s.editing = Some(Editing { sheet, cell, enter_mode, point: None });
        s.context_menu = None;
    });
    shared.cell_input.update(cx, |input, cx| {
        input.set_text(text.clone(), cx);
        input.set_arrows_leave(enter_mode);
    });
    shared.bar_input.update(cx, |input, cx| input.set_text(text, cx));
    let focus = shared.cell_input.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
}

/// The formula bar was clicked into. The caret is already where the click
/// put it, so only the edit itself has to start.
pub fn begin_in_bar(shared: &Shared, cx: &mut App) {
    if shared.state.read(cx).editing.is_some() {
        return;
    }
    let (sheet, cell, text) = {
        let s = shared.state.read(cx);
        (s.sheet, s.active(), s.book.input_text(s.sheet, s.active()))
    };
    shared.state.edit(cx, |s| s.editing = Some(Editing { sheet, cell, enter_mode: false, point: None }));
    shared.cell_input.update(cx, |input, cx| {
        input.set_text(text, cx);
        input.set_arrows_leave(false);
    });
}

/// Write what was typed and step on. False when the formula was refused, in
/// which case the edit stays open with the reason on screen.
pub fn commit(shared: &Shared, step: Step, window: &mut Window, cx: &mut App) -> bool {
    let text = shared.cell_input.read(cx).text().to_string();
    let written = shared.state.edit(cx, |s| s.commit(&text, step));
    if written {
        finish(shared, window, cx);
    }
    written
}

fn commit_everywhere(shared: &Shared, window: &mut Window, cx: &mut App) {
    let text = shared.cell_input.read(cx).text().to_string();
    if shared.state.edit(cx, |s| s.commit_everywhere(&text)) {
        finish(shared, window, cx);
    }
}

/// Abandon the edit. Nothing is written.
pub fn cancel(shared: &Shared, window: &mut Window, cx: &mut App) {
    shared.state.edit(cx, |s| s.editing = None);
    finish(shared, window, cx);
}

/// Back to the grid, with the formula bar showing the active cell again.
fn finish(shared: &Shared, window: &mut Window, cx: &mut App) {
    shared.cell_input.update(cx, |input, _| input.set_arrows_leave(false));
    show_active(shared, cx);
    window.focus(&shared.grid_focus, cx);
}

/// Put what the active cell holds into the formula bar, when nothing is being
/// typed there.
pub fn show_active(shared: &Shared, cx: &mut App) {
    let text = {
        let s = shared.state.read(cx);
        if s.editing.is_some() {
            return;
        }
        s.book.input_text(s.sheet, s.active())
    };
    if shared.bar_input.read(cx).text() != text {
        shared.bar_input.update(cx, |input, cx| input.set_text(text, cx));
    }
}

/// Whichever of the two inputs has the caret, and where in the text it is.
fn caret(shared: &Shared, window: &Window, cx: &App) -> usize {
    let bar = shared.bar_input.read(cx);
    if bar.focus_handle(cx).is_focused(window) {
        bar.caret()
    } else {
        shared.cell_input.read(cx).caret()
    }
}

/// Whether a click on a cell, or an arrow, should put a reference into the
/// formula rather than finish it.
pub fn can_point(shared: &Shared, window: &Window, cx: &App) -> bool {
    let Some(editing) = shared.state.read(cx).editing.clone() else {
        return false;
    };
    let text = shared.cell_input.read(cx).text().to_string();
    wants_operand(&text, caret(shared, window, cx), editing.point.as_ref())
}

/// The rule behind `can_point`, apart from the inputs so it can be tested.
fn wants_operand(text: &str, caret: usize, point: Option<&std::ops::Range<usize>>) -> bool {
    if !text.starts_with('=') {
        return false;
    }
    if point.is_some_and(|span| span.end == caret) {
        return true;
    }
    let before = text.get(..caret).unwrap_or(text).trim_end();
    before.chars().last().is_some_and(|c| "=(+-*/^&<>,;:".contains(c))
}

/// Put a reference to `range` into the formula at the caret, or in place of
/// the one the last click put in.
pub fn point_at(shared: &Shared, range: Range, window: &mut Window, cx: &mut App) {
    let Some(editing) = shared.state.read(cx).editing.clone() else {
        return;
    };
    let text = shared.cell_input.read(cx).text().to_string();
    let at = caret(shared, window, cx);
    let (pointing_sheet, editing_sheet, name) = {
        let s = shared.state.read(cx);
        (s.sheet, editing.sheet, s.sheet_ref().name.clone())
    };
    let reference = reference_text(range, (pointing_sheet != editing_sheet).then_some(name.as_str()));
    let span = match editing.point {
        Some(span) if span.end == at && span.end <= text.len() => span,
        _ => at..at,
    };
    let start = span.start;
    shared.cell_input.update(cx, |input, cx| input.splice(span.clone(), &reference, cx));
    shared.bar_input.update(cx, |input, cx| input.splice(span, &reference, cx));
    shared.state.edit(cx, |s| {
        if let Some(editing) = s.editing.as_mut() {
            editing.point = Some(start..start + reference.len());
        }
    });
    refocus(shared, window, cx);
}

/// How a pointed range is written into a formula: `B3`, `B3:C5`, or with the
/// sheet in front when it is on another one.
fn reference_text(range: Range, sheet: Option<&str>) -> String {
    let body = if range.start == range.end { range.start.a1() } else { range.a1() };
    match sheet {
        Some(name) if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => format!("{name}!{body}"),
        Some(name) => format!("'{}'!{body}", name.replace('\'', "''")),
        None => body,
    }
}

/// The caret back in whichever input was being typed in.
pub fn refocus(shared: &Shared, window: &mut Window, cx: &mut App) {
    let bar = shared.bar_input.read(cx).focus_handle(cx);
    if bar.is_focused(window) {
        return;
    }
    let cell = shared.cell_input.read(cx).focus_handle(cx);
    window.focus(&cell, cx);
}

/// An arrow while pointing: move the pointed cell, starting from the one the
/// last reference named, or from the cell being edited.
fn point_by_key(shared: &Shared, direction: Direction, window: &mut Window, cx: &mut App) {
    let Some(editing) = shared.state.read(cx).editing.clone() else {
        return;
    };
    let text = shared.cell_input.read(cx).text().to_string();
    let from = editing
        .point
        .as_ref()
        .and_then(|span| text.get(span.clone()))
        .and_then(|written| Range::parse(written.rsplit('!').next().unwrap_or(written)))
        .map(|r| r.start)
        .unwrap_or(editing.cell);
    let (dr, dc) = match direction {
        Direction::Up => (-1, 0),
        Direction::Down => (1, 0),
        Direction::Left => (0, -1),
        Direction::Right => (0, 1),
    };
    let to = from.offset(dr, dc).unwrap_or(from);
    point_at(shared, Range::cell(to), window, cx);
}

/// What one of the two inputs said.
pub fn on_event(shared: &Shared, from_bar: bool, event: TextInputEvent, window: &mut Window, cx: &mut App) {
    match event {
        TextInputEvent::Changed => {
            if from_bar && shared.state.read(cx).editing.is_none() {
                begin_in_bar(shared, cx);
            }
            let (source, other) = if from_bar {
                (&shared.bar_input, &shared.cell_input)
            } else {
                (&shared.cell_input, &shared.bar_input)
            };
            let text = source.read(cx).text().to_string();
            // Function suggestions follow what is typed (WP10).
            crate::autocomplete::changed(shared, &text, window, cx);
            other.update(cx, |input, cx| input.set_text(text, cx));
            // Typing is not pointing: the next click adds a reference rather
            // than replacing the last one.
            shared.state.edit(cx, |s| {
                if let Some(editing) = s.editing.as_mut() {
                    editing.point = None;
                }
            });
        }
        TextInputEvent::Submit => {
            let step = shared.state.read(cx).enter_step(false);
            commit(shared, step, window, cx);
        }
        TextInputEvent::SubmitBack => {
            let step = shared.state.read(cx).enter_step(true);
            commit(shared, step, window, cx);
        }
        TextInputEvent::SubmitEverywhere => commit_everywhere(shared, window, cx),
        TextInputEvent::Tab { back } => {
            commit(shared, if back { Step::Left } else { Step::Right }, window, cx);
        }
        TextInputEvent::Cancel => cancel(shared, window, cx),
        TextInputEvent::Leave(direction) => {
            let Some(editing) = shared.state.read(cx).editing.clone() else {
                return;
            };
            if can_point(shared, window, cx) {
                point_by_key(shared, direction, window, cx);
            } else if editing.enter_mode && !from_bar {
                let step = match direction {
                    Direction::Up => Step::Up,
                    Direction::Down => Step::Down,
                    Direction::Left => Step::Left,
                    Direction::Right => Step::Right,
                };
                commit(shared, step, window, cx);
            }
        }
    }
}

/// The references in the formula being typed, with the sheet each names, for
/// the coloured boxes drawn round them.
pub fn references(text: &str) -> Vec<(Option<String>, Range)> {
    let Some(body) = text.strip_prefix('=') else {
        return Vec::new();
    };
    aos_core::formula::references(body).into_iter().map(|(_, sheet, range)| (sheet, range)).collect()
}

/// The colour of the `index`th reference, in the order Excel deals them out.
pub fn reference_colour(index: usize) -> Hsla {
    const COLOURS: [u32; 7] = [0x2F6FDE, 0xD13438, 0x8B4FC0, 0x2E8B57, 0xC06000, 0x0097A7, 0xB8256F];
    crate::grid::rgb(COLOURS[index % COLOURS.len()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use aos_core::CellRef;

    #[test]
    fn a_formula_wants_an_operand_after_an_operator_and_not_after_a_value() {
        assert!(wants_operand("=", 1, None));
        assert!(wants_operand("=SUM(", 5, None));
        assert!(wants_operand("=A1+", 4, None));
        assert!(wants_operand("=A1 + ", 6, None));
        assert!(wants_operand("=IF(A1>", 7, None));
        assert!(!wants_operand("=A1", 3, None));
        assert!(!wants_operand("hello", 5, None));
        assert!(!wants_operand("=SUM(A1)", 8, None));
    }

    #[test]
    fn a_second_click_replaces_the_first_reference() {
        assert!(wants_operand("=A1", 3, Some(&(1..3))), "right after a pointed reference");
        assert!(!wants_operand("=A1", 2, Some(&(1..3))), "anywhere else it does not");
    }

    #[test]
    fn a_pointed_reference_names_its_sheet_only_when_it_is_elsewhere() {
        let one = Range::cell(CellRef::new(2, 1));
        let block = Range::new(CellRef::new(2, 1), CellRef::new(4, 2));
        assert_eq!(reference_text(one, None), "B3");
        assert_eq!(reference_text(block, None), "B3:C5");
        assert_eq!(reference_text(one, Some("Sheet2")), "Sheet2!B3");
        assert_eq!(reference_text(one, Some("Q1 Sales")), "'Q1 Sales'!B3");
        assert_eq!(reference_text(one, Some("Bob's")), "'Bob''s'!B3");
    }

    #[test]
    fn only_a_formula_has_references_to_box() {
        assert!(references("A1+B2").is_empty());
    }
}
