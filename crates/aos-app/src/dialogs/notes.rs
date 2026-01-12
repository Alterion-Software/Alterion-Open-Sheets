//! Insert Hyperlink (Ctrl+K), New Comment, and the Comments pane.
//!
//! Owned by WP7. `arg` says which: [`LINK`], [`NEW`] or [`PANE`]. Excel's
//! Comments pane sits beside the grid; until the window has a place for
//! panes it is a dialog that stays open while replies are posted.

use alterion_shell::dialogs::{Shape, form_row, grow, hint, problem};
use aos_core::notes::{Comment, Hyperlink, Thread};
use aos_core::{CellRef, Range};
use gpui::{App, Context, Entity, FontWeight, Window, div, prelude::*, px};

use super::{DialogHost, Panel, panel_change};
use crate::controls::{Button, Choice, Select, TextInput};
use crate::notes::author;
use crate::state::{AppState, Dialog, Edit};
use crate::theme::ActiveTheme;
use crate::workspace::Shared;

/// This file's key in `dialogs::PANELS`.
pub const KEY: &str = "notes";

/// Insert Hyperlink, or Edit Hyperlink on a linked cell.
pub const LINK: usize = 0;
/// New Comment on the active cell.
pub const NEW: usize = 1;
/// The Comments pane: every thread of the sheet, with replies.
pub const PANE: usize = 2;

/// Insert Link (Ctrl+K) on the selection.
pub fn open_link(s: &mut AppState) {
    s.dialog = Some(Dialog::Panel { key: KEY, arg: LINK });
}

/// New Comment (`new`) or the Comments pane. A cell with a note takes no
/// comment, as in Excel; a cell with a thread opens it in the pane.
pub fn open_comments(s: &mut AppState, new: bool) {
    let (sheet, cell) = (s.sheet, s.active());
    if new && s.book.note(sheet, cell).is_some() {
        s.note("This cell has a note. Delete the note, or convert it to a comment, to start a conversation here.");
        return;
    }
    let new = new && s.book.thread(sheet, cell).is_none();
    s.dialog = Some(Dialog::Panel { key: KEY, arg: if new { NEW } else { PANE } });
}

/// The dialog `arg` names, as it opens.
pub fn build(arg: usize, host: &mut DialogHost, window: &mut Window, cx: &mut Context<'_, DialogHost>) -> Box<dyn Panel> {
    match arg {
        LINK => Box::new(LinkPanel::new(host, window, cx)),
        _ => {
            let (sheet, cell, first) = {
                let s = host.shared().state.read(cx);
                let first = s.sheet_ref().notes.threads.keys().next().copied();
                (s.sheet, s.active(), first)
            };
            let new = arg == NEW;
            let selected = if new || host.shared().state.read(cx).book.thread(sheet, cell).is_some() { Some(cell) } else { first };
            let input = host.input(if new { "Start a conversation" } else { "Reply" }, "", window, cx);
            Box::new(CommentsPanel { shared: host.shared().clone(), sheet, new, cell: selected, input, editing: None, error: None })
        }
    }
}

// ------------------------------------------------------------- hyperlinks

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Web,
    Place,
    Mail,
}

impl Kind {
    fn value(self) -> &'static str {
        match self {
            Kind::Web => "web",
            Kind::Place => "place",
            Kind::Mail => "mail",
        }
    }
}

/// What Insert Hyperlink has been told so far.
struct LinkPanel {
    shared: Shared,
    sheet: usize,
    ranges: Vec<Range>,
    /// The active cell had a link: the dialog edits it and can remove it.
    existing: bool,
    kind: Kind,
    /// Text to display; None when the cell holds a formula, whose text the
    /// link does not change.
    text: Option<Entity<TextInput>>,
    address: Entity<TextInput>,
    reference: Entity<TextInput>,
    /// The place: `s<index>` for a sheet, `n<name>` for a defined name.
    place: String,
    mail: Entity<TextInput>,
    subject: Entity<TextInput>,
    tip: Entity<TextInput>,
    error: Option<String>,
}

/// A sheet name as a reference writes it, quoted when it has to be.
fn sheet_ref(name: &str) -> String {
    let plain = name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') && !name.starts_with(|c: char| c.is_ascii_digit());
    if plain { name.to_string() } else { format!("'{}'", name.replace('\'', "''")) }
}

/// `%20` for a space and so on, for the subject of a `mailto:` address.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(v) = text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The fields a link fills in: (kind, address, place, reference, mail,
/// subject).
fn fields_of(link: &Hyperlink, s: &AppState) -> (Kind, String, String, String, String, String) {
    let current = format!("s{}", s.sheet);
    if let Some(rest) = link.target.strip_prefix("mailto:") {
        let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
        let subject = query.split('&').find_map(|p| p.strip_prefix("subject=")).map(decode).unwrap_or_default();
        return (Kind::Mail, String::new(), current, String::new(), decode(addr), subject);
    }
    if !link.target.is_empty() {
        return (Kind::Web, link.address(), current, String::new(), String::new(), String::new());
    }
    let loc = link.location.as_str();
    let (place, reference) = match loc.rsplit_once('!') {
        Some((sheet, r)) => {
            let name = sheet.trim_matches('\'').replace("''", "'");
            let i = s.book.sheet_index(&name).unwrap_or(s.sheet);
            (format!("s{i}"), r.to_string())
        }
        None if s.book.names().iter().any(|n| n.name.eq_ignore_ascii_case(loc)) => (format!("n{loc}"), String::new()),
        None => (current, loc.to_string()),
    };
    (Kind::Place, String::new(), place, reference, String::new(), String::new())
}

impl LinkPanel {
    fn new(host: &mut DialogHost, window: &mut Window, cx: &mut Context<DialogHost>) -> Self {
        let shared = host.shared().clone();
        let (sheet, ranges, link, shown, formula, fields) = {
            let s = shared.state.read(cx);
            let (sheet, cell) = (s.sheet, s.active());
            let link = s.book.link(sheet, cell).cloned();
            let fields = fields_of(link.as_ref().unwrap_or(&Hyperlink::default()), s);
            let formula = s.book.sheet(sheet).get(cell).is_some_and(|c| c.formula.is_some());
            (sheet, s.ranges(), link, s.book.view(sheet, cell).text, formula, fields)
        };
        let (kind, address, place, reference, mail, subject) = fields;
        let kind = if link.is_some() { kind } else { Kind::Web };
        let text = (!formula).then(|| host.input("Text to display", shown, window, cx));
        let address = host.input("https://", address, window, cx);
        let reference = host.input("A1", if reference.is_empty() { "A1".to_string() } else { reference }, window, cx);
        let mail = host.input("someone@example.com", mail, window, cx);
        let subject = host.input("Subject", subject, window, cx);
        let tip = host.input("ScreenTip", link.as_ref().map(|l| l.tooltip.clone()).unwrap_or_default(), window, cx);
        LinkPanel { shared, sheet, ranges, existing: link.is_some(), kind, text, address, reference, place, mail, subject, tip, error: None }
    }

    /// The link the fields describe, and the address shown when no text to
    /// display was typed.
    fn link(&self, s: &AppState, cx: &App) -> Result<(Hyperlink, String), String> {
        let read = |e: &Entity<TextInput>| e.read(cx).text().trim().to_string();
        let tooltip = read(&self.tip);
        match self.kind {
            Kind::Web => {
                let a = read(&self.address);
                if a.is_empty() {
                    return Err("Type the address of a web page or a file.".into());
                }
                let target = if a.to_ascii_lowercase().starts_with("www.") { format!("http://{a}") } else { a.clone() };
                let (target, location) = match target.split_once('#') {
                    Some((t, l)) if !t.is_empty() => (t.to_string(), l.to_string()),
                    _ => (target, String::new()),
                };
                Ok((Hyperlink { target, location, tooltip, ..Default::default() }, a))
            }
            Kind::Place => {
                let location = if let Some(name) = self.place.strip_prefix('n') {
                    name.to_string()
                } else {
                    let i: usize = self.place.strip_prefix('s').and_then(|i| i.parse().ok()).unwrap_or(s.sheet);
                    let r = read(&self.reference);
                    let r = r.trim_start_matches('=');
                    if Range::parse(&r.replace('$', "")).is_none() {
                        return Err("The cell reference is not valid. Type one such as A1 or B2:C9.".into());
                    }
                    let name = s.book.sheets().get(i).map(|sh| sh.name.clone()).unwrap_or_default();
                    format!("{}!{r}", sheet_ref(&name))
                };
                Ok((Hyperlink { location: location.clone(), tooltip, ..Default::default() }, location))
            }
            Kind::Mail => {
                let addr = read(&self.mail);
                if !addr.contains('@') {
                    return Err("Type an e-mail address, such as someone@example.com.".into());
                }
                let addr = addr.strip_prefix("mailto:").unwrap_or(&addr).to_string();
                let subject = read(&self.subject);
                let mut target = format!("mailto:{addr}");
                if !subject.is_empty() {
                    target.push_str(&format!("?subject={}", encode(&subject)));
                }
                Ok((Hyperlink { target: target.clone(), tooltip, ..Default::default() }, target))
            }
        }
    }
}

impl Panel for LinkPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        let kinds = vec![
            Choice::new(Kind::Web.value(), "Existing File or Web Page"),
            Choice::new(Kind::Place.value(), "Place in This Document"),
            Choice::new(Kind::Mail.value(), "E-mail Address"),
        ];
        let pick_kind = panel_change(cx, |p: &mut LinkPanel, v| {
            p.kind = match v {
                "place" => Kind::Place,
                "mail" => Kind::Mail,
                _ => Kind::Web,
            };
            p.error = None;
        });
        let mut body = div().child(form_row("Link to:", c).child(Select::new("link-kind", self.kind.value(), kinds).on_change(pick_kind)));
        body = body.child(match &self.text {
            Some(t) => form_row("Text to display:", c).child(grow(t.clone())),
            None => form_row("Text to display:", c).child(div().text_color(c.ink_faint).child("<<Selection in Document>>")),
        });
        body = match self.kind {
            Kind::Web => body.child(form_row("Address:", c).child(grow(self.address.clone()))),
            Kind::Place => {
                let s = self.shared.state.read(cx);
                let mut places: Vec<Choice> =
                    s.book.sheets().iter().enumerate().map(|(i, sh)| Choice::new(format!("s{i}"), format!("Sheet: {}", sh.name))).collect();
                places.extend(s.book.names().iter().map(|n| Choice::new(format!("n{}", n.name), format!("Defined name: {}", n.name))));
                let pick_place = panel_change(cx, |p: &mut LinkPanel, v| p.place = v.to_string());
                let named = self.place.starts_with('n');
                body.child(form_row("Place:", c).child(Select::new("link-place", self.place.clone(), places).on_change(pick_place)))
                    .when(!named, |b| b.child(form_row("Cell reference:", c).child(grow(self.reference.clone()))))
            }
            Kind::Mail => body
                .child(form_row("E-mail address:", c).child(grow(self.mail.clone())))
                .child(form_row("Subject:", c).child(grow(self.subject.clone()))),
        };
        body = body
            .child(form_row("ScreenTip:", c).child(grow(self.tip.clone())))
            .when(self.kind == Kind::Web, |b| b.child(hint("A web address, such as https://example.com, or the path of a file.", c)))
            .children(self.error.clone().map(|e| problem(e, c)));
        let title = if self.existing { "Edit Hyperlink" } else { "Insert Hyperlink" };
        let mut shape = Shape::new(title, 500.0, body);
        if self.existing {
            let (shared, sheet, ranges) = (self.shared.clone(), self.sheet, self.ranges.clone());
            shape = shape.foot(Button::new("link-remove", "Remove Link").on_click(move |_, window, cx| {
                shared.state.edit(cx, |s| {
                    s.apply(|b| b.remove_links(sheet, &ranges, true));
                    s.dialog = None;
                });
                window.focus(&shared.grid_focus, cx);
            }));
        }
        shape.spacer().foot(host.cancel_button(cx)).foot(host.ok_button("OK", cx))
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let made = self.link(shared.state.read(cx), cx);
        let (mut link, address) = match made {
            Ok(made) => made,
            Err(e) => {
                self.error = Some(e);
                return false;
            }
        };
        let display = self.text.as_ref().map(|t| {
            let typed = t.read(cx).text().to_string();
            if typed.trim().is_empty() { address.clone() } else { typed }
        });
        link.display = display.clone().unwrap_or_default();
        let (sheet, ranges) = (self.sheet, self.ranges.clone());
        let done = shared.state.edit(cx, |s| s.apply(|b| b.add_link(sheet, &ranges, link, display.as_deref())));
        match done {
            Ok(()) => true,
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        let mut out: Vec<Entity<TextInput>> = self.text.iter().cloned().collect();
        match self.kind {
            Kind::Web => out.push(self.address.clone()),
            Kind::Place => out.push(self.reference.clone()),
            Kind::Mail => out.extend([self.mail.clone(), self.subject.clone()]),
        }
        out.push(self.tip.clone());
        out
    }
}

// --------------------------------------------------------------- comments

/// New Comment, and the Comments pane: the sheet's threads, the chosen one
/// open with its replies, and a field that posts a reply or an edit.
struct CommentsPanel {
    shared: Shared,
    sheet: usize,
    /// Starting a thread on `cell`.
    new: bool,
    /// The thread chosen.
    cell: Option<CellRef>,
    input: Entity<TextInput>,
    /// The comment of the chosen thread being edited, by index.
    editing: Option<usize>,
    error: Option<String>,
}

/// A cell carried through a control's value, `row,col`.
fn cell_value(c: CellRef) -> String {
    format!("{},{}", c.row, c.col)
}

fn parse_cell(v: &str) -> Option<CellRef> {
    let (r, c) = v.split_once(',')?;
    Some(CellRef::new(r.parse().ok()?, c.parse().ok()?))
}

fn link_button(id: (&'static str, usize), label: &'static str, on: impl Fn(&mut Window, &mut App) + 'static, c: crate::theme::Colours) -> impl IntoElement {
    div()
        .id(id)
        .text_size(px(11.0))
        .text_color(c.accent)
        .cursor_pointer()
        .hover(|d| d.underline())
        .on_click(move |_, window, cx| on(window, cx))
        .child(label)
}

impl Panel for CommentsPanel {
    fn shape(&mut self, host: &mut DialogHost, cx: &mut Context<DialogHost>) -> Shape {
        let c = *cx.colours();
        if self.new {
            let at = self.cell.map(|c| c.a1()).unwrap_or_default();
            let body = div()
                .child(hint(format!("A conversation on {at}, as {}.", author(self.shared.state.read(cx))), c))
                .child(div().mt(px(8.0)).child(grow(self.input.clone())))
                .children(self.error.clone().map(|e| problem(e, c)));
            return Shape::new("New Comment", 420.0, body).foot(host.cancel_button(cx)).foot(host.ok_button("Post", cx));
        }

        let (threads, me) = {
            let s = self.shared.state.read(cx);
            let threads: Vec<(CellRef, Thread)> = s.book.sheet(self.sheet).notes.threads.iter().map(|(k, v)| (*k, v.clone())).collect();
            (threads, author(s))
        };
        if self.cell.is_some_and(|cell| !threads.iter().any(|(k, _)| *k == cell)) {
            self.cell = threads.first().map(|(k, _)| *k);
            self.editing = None;
        }

        let mut list = div().id("comments-list").max_h(px(380.0)).overflow_y_scroll().flex().flex_col().gap(px(6.0));
        if threads.is_empty() {
            list = list.child(hint("There are no comments on this sheet. Select a cell and choose New Comment to start one.", c));
        }
        for (i, (cell, t)) in threads.iter().enumerate() {
            let chosen = self.cell == Some(*cell);
            let pick = panel_change(cx, |p: &mut CommentsPanel, v| {
                p.cell = parse_cell(v);
                p.editing = None;
            });
            let (shared, value, at) = (self.shared.clone(), cell_value(*cell), *cell);
            let mut card = div()
                .id(("thread", i))
                .p(px(8.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if chosen { c.accent } else { c.line })
                .when(t.resolved, |d| d.opacity(0.7))
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    shared.state.edit(cx, |s| s.select_cell(at));
                    pick(&value, window, cx);
                })
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .text_size(px(11.0))
                        .text_color(c.ink_soft)
                        .child(cell.a1())
                        .when(t.resolved, |d| d.child("Resolved")),
                );
            let shown: Vec<(usize, &Comment)> = if chosen { t.comments.iter().enumerate().collect() } else { t.comments.iter().enumerate().take(1).collect() };
            for (j, m) in shown {
                let mut head = div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().font_weight(FontWeight::BOLD).child(m.author.clone()))
                    .child(div().text_size(px(10.5)).text_color(c.ink_faint).child(m.shown_time()));
                if chosen {
                    if m.author == me {
                        let (input, text) = (self.input.clone(), m.text.clone());
                        let start = panel_change(cx, move |p: &mut CommentsPanel, _| p.editing = Some(j));
                        head = head.child(link_button(
                            ("comment-edit", j),
                            "Edit",
                            move |window, cx| {
                                input.update(cx, |i, cx| i.set_text(text.clone(), cx));
                                start("", window, cx);
                            },
                            c,
                        ));
                    }
                    let (shared, sheet, at) = (self.shared.clone(), self.sheet, *cell);
                    let done = panel_change(cx, |p: &mut CommentsPanel, _| p.editing = None);
                    head = head.child(link_button(
                        ("comment-delete", j),
                        "Delete",
                        move |window, cx| {
                            shared.state.edit(cx, |s| {
                                s.apply(|b| {
                                    b.edit_thread(sheet, at, |t| {
                                        if j == 0 {
                                            t.comments.clear();
                                        } else if j < t.comments.len() {
                                            t.comments.remove(j);
                                        }
                                    })
                                })
                            });
                            done("", window, cx);
                        },
                        c,
                    ));
                }
                card = card.child(div().pt(px(5.0)).child(head).child(div().child(m.text.clone())));
            }
            if !chosen && t.comments.len() > 1 {
                let n = t.comments.len() - 1;
                card = card.child(div().pt(px(4.0)).text_size(px(11.0)).text_color(c.ink_soft).child(if n == 1 { "1 reply".to_string() } else { format!("{n} replies") }));
            }
            list = list.child(card);
        }

        let label = match (self.cell, self.editing) {
            (None, _) => None,
            (Some(_), Some(_)) => Some("Edit the comment, then press Enter to save it."),
            (Some(_), None) => Some("Reply, then press Enter to post."),
        };
        let body = div()
            .w_full()
            .child(list)
            .children(label.map(|l| div().mt(px(10.0)).child(hint(l, c)).child(div().mt(px(4.0)).child(grow(self.input.clone())))))
            .children(self.error.clone().map(|e| problem(e, c)));

        let mut shape = Shape::new("Comments", 460.0, body);
        if let Some(cell) = self.cell {
            let resolved = threads.iter().find(|(k, _)| *k == cell).is_some_and(|(_, t)| t.resolved);
            let (shared, sheet) = (self.shared.clone(), self.sheet);
            shape = shape.foot(Button::new("thread-resolve", if resolved { "Reopen" } else { "Resolve" }).on_click(move |_, _, cx| {
                shared.state.edit(cx, |s| s.apply(|b| b.edit_thread(sheet, cell, |t| t.resolved = !t.resolved)));
            }));
            let shared = self.shared.clone();
            let gone = panel_change(cx, |p: &mut CommentsPanel, _| p.editing = None);
            shape = shape.foot(Button::new("thread-delete", "Delete Thread").on_click(move |_, window, cx| {
                shared.state.edit(cx, |s| s.apply(|b| b.set_thread(sheet, cell, None)));
                gone("", window, cx);
            }));
            for (forward, id, label) in [(false, "thread-previous", "Previous"), (true, "thread-next", "Next")] {
                let shared = self.shared.clone();
                let go = panel_change(cx, |p: &mut CommentsPanel, v| {
                    p.cell = parse_cell(v);
                    p.editing = None;
                });
                shape = shape.foot(Button::new(id, label).on_click(move |_, window, cx| {
                    let next = shared.state.read(cx).book.next_note(sheet, cell, forward, true);
                    if let Some(next) = next {
                        shared.state.edit(cx, |s| s.select_cell(next));
                        go(&cell_value(next), window, cx);
                    }
                }));
            }
        }
        let shared = self.shared.clone();
        shape = shape.spacer().foot(Button::new("comments-close", "Close").on_click(move |_, window, cx| {
            shared.state.edit(cx, |s| s.dialog = None);
            window.focus(&shared.grid_focus, cx);
        }));
        if self.cell.is_some() {
            shape = shape.foot(host.ok_button("Post", cx));
        }
        shape
    }

    fn confirm(&mut self, shared: &Shared, _window: &mut Window, cx: &mut App) -> bool {
        let text = self.input.read(cx).text().trim().to_string();
        let Some(cell) = self.cell else { return !self.new };
        if text.is_empty() {
            self.error = Some("Type something to post.".into());
            return false;
        }
        self.error = None;
        let (sheet, new, editing) = (self.sheet, self.new, self.editing.take());
        shared.state.edit(cx, |s| {
            let me = author(s);
            s.apply(|b| match (new, editing) {
                (true, _) => b.set_thread(sheet, cell, Some(Thread::start(&me, &text))),
                (false, Some(i)) => b.edit_thread(sheet, cell, |t| {
                    if let Some(m) = t.comments.get_mut(i) {
                        m.text = text.clone();
                    }
                }),
                (false, None) => b.edit_thread(sheet, cell, |t| {
                    // A reply reopens a resolved thread, as in Excel.
                    t.resolved = false;
                    t.comments.push(Comment::now(&me, &text));
                }),
            })
        });
        if new {
            return true;
        }
        self.input.update(cx, |i, cx| i.set_text("", cx));
        false
    }

    fn inputs(&self) -> Vec<Entity<TextInput>> {
        vec![self.input.clone()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names_are_quoted_when_a_reference_needs_it() {
        assert_eq!(sheet_ref("Sheet1"), "Sheet1");
        assert_eq!(sheet_ref("My Sheet"), "'My Sheet'");
        assert_eq!(sheet_ref("Bob's"), "'Bob''s'");
        assert_eq!(sheet_ref("2024"), "'2024'");
    }

    #[test]
    fn a_mail_subject_survives_encoding() {
        let s = "Q3 report & notes";
        assert_eq!(encode(s), "Q3%20report%20%26%20notes");
        assert_eq!(decode(&encode(s)), s);
        assert_eq!(parse_cell(&cell_value(CellRef::new(4, 7))), Some(CellRef::new(4, 7)));
    }
}
