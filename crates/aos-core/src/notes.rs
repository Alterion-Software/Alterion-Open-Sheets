//! Notes, threaded comments and hyperlinks.
//!
//! Owned by WP7 (with `aos-app/src/notes.rs`). A note is Excel's old
//! comment: a yellow box with an author and some text, shown while the
//! pointer is over its cell or all the time. A threaded comment is Excel
//! 365's comment: a conversation of replies, each with its author and time,
//! that can be resolved. A hyperlink is an address on a cell, or a place in
//! the workbook.
//!
//! In an .xlsx a note is a `comments` part with a VML drawing that places
//! its box; a thread is a `threadedComments` part, a `persons` part naming
//! its authors, and a legacy comment in the `comments` part for versions of
//! Excel that do not know threads; hyperlinks are the worksheet's
//! `<hyperlinks>` element, external addresses being relationships.
//! rust_xlsxwriter writes the notes and the legacy comments; [`patch_xlsx`]
//! adds the threads, the persons and the hyperlinks to the finished archive.

use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

use rust_xlsxwriter::{Note as XlsxNote, Worksheet, XlsxError};
use serde::{Deserialize, Serialize};

use crate::addr::{CellRef, MAX_COLS, MAX_ROWS, Range};
use crate::book::{Book, BookResolver};
use crate::decor::Decoration;
use crate::formula::eval::{Ctx, number_text};
use crate::formula::parser;
use crate::io::parts::{SheetSource, resolve};
use crate::io::xml::{Ev, Node, esc, tree, walk};
use crate::sheet::{Sheet, SheetPart, shift_index};
use crate::style::Rgb;
use crate::value::Value;

/// The triangle a note puts in its cell's corner.
pub const NOTE_MARK: Rgb = 0xE0_20_20;
/// The mark a threaded comment puts there.
pub const COMMENT_MARK: Rgb = 0x8A_3F_C8;
/// The colour of the Hyperlink cell style.
pub const LINK_COLOR: Rgb = 0x05_63_C1;
/// A note box's size, in pixels at 100% zoom, unless it was resized.
pub const NOTE_SIZE: (u32, u32) = (144, 80);

/// The most cells one link (or one `ref` read from a file) covers: a whole
/// column is a million cells, and Excel links the part in use.
const MOST_ROWS: u32 = 10_000;
const MOST_COLS: u32 = 256;

/// What one sheet has attached to its cells. Changed through
/// `Book::edit_meta` (`m.notes`) or the `Book` methods below.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SheetNotes {
    pub notes: BTreeMap<CellRef, Note>,
    pub threads: BTreeMap<CellRef, Thread>,
    pub links: BTreeMap<CellRef, Hyperlink>,
}

/// A note (Excel's old comment): who wrote it, what it says, and its box.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Note {
    pub author: String,
    pub text: String,
    /// Shown all the time (Show/Hide Note), not only under the pointer.
    #[serde(default)]
    pub visible: bool,
    /// The box's size in pixels when it was resized.
    #[serde(default)]
    pub size: Option<(u32, u32)>,
    /// Where the box was moved to, in pixels from where it sits by default
    /// (just right of the cell's top right corner). Not kept in an .xlsx:
    /// rust_xlsxwriter places the box itself.
    #[serde(default)]
    pub offset: Option<(i32, i32)>,
}

impl Note {
    pub fn new(author: &str, text: &str) -> Self {
        Note { author: author.to_string(), text: text.to_string(), ..Note::default() }
    }

    pub fn box_size(&self) -> (u32, u32) {
        self.size.unwrap_or(NOTE_SIZE)
    }
}

/// A threaded comment: the first comment and its replies, oldest first.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Thread {
    pub comments: Vec<Comment>,
    /// Resolved threads stay, greyed, until they are reopened or deleted.
    #[serde(default)]
    pub resolved: bool,
}

impl Thread {
    /// A thread started by `author` saying `text`, now.
    pub fn start(author: &str, text: &str) -> Self {
        Thread { comments: vec![Comment::now(author, text)], resolved: false }
    }
}

/// One comment of a thread.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Comment {
    /// A GUID in braces, as Excel writes them.
    pub id: String,
    pub author: String,
    /// The author's id in the workbook's persons part.
    pub person: String,
    /// When it was written, `2026-12-15T09:30:00.00` (UTC).
    pub time: String,
    pub text: String,
}

impl Comment {
    /// A comment by `author` written now.
    pub fn now(author: &str, text: &str) -> Self {
        let now = chrono::Utc::now();
        // Hundredths, as Excel writes them (chrono has no `%.2f`).
        let time = format!("{}.{:02}", now.format("%Y-%m-%dT%H:%M:%S"), now.timestamp_subsec_millis() / 10);
        Comment {
            id: guid(&format!("{author}\u{1}{text}\u{1}{time}")),
            author: author.to_string(),
            person: person_id(author),
            time,
            text: text.to_string(),
        }
    }

    /// The time as a person reads it, such as `15 Dec 2026, 09:30`.
    pub fn shown_time(&self) -> String {
        let t = self.time.trim_end_matches('Z');
        chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f")
            .map(|d| d.format("%-d %b %Y, %H:%M").to_string())
            .unwrap_or_else(|_| self.time.clone())
    }
}

/// A hyperlink. `target` is an address outside the workbook (a web page, a
/// file, `mailto:`); `location` a place in it (`Sheet2!A1`, a defined name).
/// A link may have both, as a link to a bookmark in a file does.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Hyperlink {
    pub target: String,
    #[serde(default)]
    pub location: String,
    /// The text Excel recorded as the link's display text.
    #[serde(default)]
    pub display: String,
    /// The ScreenTip shown under the pointer.
    #[serde(default)]
    pub tooltip: String,
}

impl Hyperlink {
    /// The link as one address, for its tip and its dialog.
    pub fn address(&self) -> String {
        match (self.target.is_empty(), self.location.is_empty()) {
            (false, false) => format!("{}#{}", self.target, self.location),
            (false, true) => self.target.clone(),
            _ => self.location.clone(),
        }
    }
}

/// Where following a link goes.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    /// Open with the system: a web page, a file, an e-mail.
    External(String),
    /// A reference or a defined name in this workbook, as Go To takes it.
    Place(String),
}

/// A GUID in braces made from `seed` and the clock, for comment ids.
pub fn guid(seed: &str) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
    format_guid(&format!("{seed}\u{1}{nanos}"))
}

/// The person id an author is given: the same for the same name, so one
/// person is written once however many comments they made.
pub fn person_id(author: &str) -> String {
    format_guid(&format!("person\u{1}{author}"))
}

fn format_guid(seed: &str) -> String {
    let half = |salt: u8| {
        let mut h = DefaultHasher::new();
        salt.hash(&mut h);
        seed.hash(&mut h);
        h.finish()
    };
    let (a, b) = (half(1), half(2));
    format!(
        "{{{:08X}-{:04X}-4{:03X}-{:04X}-{:012X}}}",
        a >> 32,
        (a >> 16) & 0xFFFF,
        a & 0x0FFF,
        0x8000 | ((b >> 48) & 0x3FFF),
        b & 0xFFFF_FFFF_FFFF
    )
}

// ---------------------------------------------------------------------------
// Following the cells.

fn shift_map<T>(map: &mut BTreeMap<CellRef, T>, rows: bool, at: u32, count: u32, insert: bool) {
    let max = if rows { MAX_ROWS } else { MAX_COLS };
    *map = std::mem::take(map)
        .into_iter()
        .filter_map(|(c, v)| {
            let moved = if rows {
                shift_index(c.row, at, count, insert, max).map(|r| CellRef::new(r, c.col))
            } else {
                shift_index(c.col, at, count, insert, max).map(|k| CellRef::new(c.row, k))
            };
            moved.map(|m| (m, v))
        })
        .collect();
}

/// Notes, comments and links move with their cells when rows and columns
/// are inserted, and go with them when they are deleted. A link's place in
/// the workbook is left as it was typed, as Excel leaves it.
impl SheetPart for SheetNotes {
    fn shift(&mut self, rows: bool, at: u32, count: u32, insert: bool) {
        shift_map(&mut self.notes, rows, at, count, insert);
        shift_map(&mut self.threads, rows, at, count, insert);
        shift_map(&mut self.links, rows, at, count, insert);
    }
}

/// What a copied range has attached, relative to its top left, for pasting
/// with its cells.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Attached {
    pub notes: Vec<(u32, u32, Note)>,
    pub threads: Vec<(u32, u32, Thread)>,
    pub links: Vec<(u32, u32, Hyperlink)>,
}

fn within<T: Clone>(map: &BTreeMap<CellRef, T>, r: Range) -> Vec<(u32, u32, T)> {
    map.range(r.start..=r.end)
        .filter(|(c, _)| r.contains(**c))
        .map(|(c, v)| (c.row - r.start.row, c.col - r.start.col, v.clone()))
        .collect()
}

fn clear_in<T>(map: &mut BTreeMap<CellRef, T>, r: Range) {
    map.retain(|c, _| !r.contains(*c));
}

/// A copy of a thread with fresh comment ids, as Excel gives a pasted one.
fn fresh_ids(mut t: Thread) -> Thread {
    for c in &mut t.comments {
        c.id = guid(&c.id);
    }
    t
}

/// Each cell of a range, up to the most one link covers.
fn cells_of(r: Range) -> impl Iterator<Item = CellRef> {
    let rows = r.start.row..=r.end.row.min(r.start.row + MOST_ROWS - 1);
    rows.flat_map(move |row| (r.start.col..=r.end.col.min(r.start.col + MOST_COLS - 1)).map(move |col| CellRef::new(row, col)))
}

impl SheetNotes {
    fn has_any(&self, c: CellRef) -> bool {
        self.notes.contains_key(&c) || self.threads.contains_key(&c) || self.links.contains_key(&c)
    }
}

impl Book {
    pub fn note(&self, sheet: usize, c: CellRef) -> Option<&Note> {
        self.sheets.get(sheet)?.notes.notes.get(&c)
    }

    pub fn thread(&self, sheet: usize, c: CellRef) -> Option<&Thread> {
        self.sheets.get(sheet)?.notes.threads.get(&c)
    }

    pub fn link(&self, sheet: usize, c: CellRef) -> Option<&Hyperlink> {
        self.sheets.get(sheet)?.notes.links.get(&c)
    }

    /// Put a note on a cell, or take it off (None). One undo step.
    pub fn set_note(&mut self, sheet: usize, c: CellRef, note: Option<Note>) {
        self.edit_meta(sheet, |m| match note {
            Some(n) => {
                m.notes.notes.insert(c, n);
            }
            None => {
                m.notes.notes.remove(&c);
            }
        });
    }

    /// Put a thread on a cell, or take it off (None). One undo step.
    pub fn set_thread(&mut self, sheet: usize, c: CellRef, thread: Option<Thread>) {
        self.edit_meta(sheet, |m| match thread {
            Some(t) => {
                m.notes.threads.insert(c, t);
            }
            None => {
                m.notes.threads.remove(&c);
            }
        });
    }

    /// Change the thread on a cell, if it has one. One undo step; a thread
    /// left with no comments goes.
    pub fn edit_thread(&mut self, sheet: usize, c: CellRef, f: impl FnOnce(&mut Thread)) {
        self.edit_meta(sheet, |m| {
            if let Some(t) = m.notes.threads.get_mut(&c) {
                f(t);
                if t.comments.is_empty() {
                    m.notes.threads.remove(&c);
                }
            }
        });
    }

    /// Delete the notes (`notes`) and the threads (`threads`) on every cell
    /// of `ranges`. One undo step.
    pub fn delete_notes(&mut self, sheet: usize, ranges: &[Range], notes: bool, threads: bool) {
        self.edit_meta(sheet, |m| {
            for r in ranges {
                if notes {
                    clear_in(&mut m.notes.notes, *r);
                }
                if threads {
                    clear_in(&mut m.notes.threads, *r);
                }
            }
        });
    }

    /// Show or hide the notes on every cell of `ranges`. One undo step.
    pub fn show_notes(&mut self, sheet: usize, ranges: &[Range], visible: bool) {
        self.edit_meta(sheet, |m| {
            for (c, n) in m.notes.notes.iter_mut() {
                if ranges.iter().any(|r| r.contains(*c)) {
                    n.visible = visible;
                }
            }
        });
    }

    /// Convert to Comments: every note of the sheet becomes a thread started
    /// by its author with its text. One undo step. Returns how many.
    pub fn convert_notes(&mut self, sheet: usize) -> usize {
        let notes = self.sheets[sheet].notes.notes.clone();
        self.edit_meta(sheet, |m| {
            for (c, n) in &notes {
                m.notes.threads.entry(*c).or_insert_with(|| Thread::start(&n.author, &n.text));
                m.notes.notes.remove(c);
            }
        });
        notes.len()
    }

    /// Link every cell of `ranges`, as Insert Link does: `display`, when
    /// given and different, is written into the first cell of each range,
    /// and the cells take the Hyperlink style, blue and underlined. One undo
    /// step.
    pub fn add_link(&mut self, sheet: usize, ranges: &[Range], link: Hyperlink, display: Option<&str>) -> Result<(), String> {
        self.transaction(|b| {
            if let Some(text) = display {
                for r in ranges {
                    if b.input_text(sheet, r.start) != text {
                        b.set_input(sheet, r.start, &literal(text))?;
                    }
                }
            }
            b.apply_style(sheet, ranges, &|s| {
                s.color = Some(LINK_COLOR);
                s.underline = true;
            });
            b.exec_meta(sheet, |m| {
                for r in ranges {
                    for c in cells_of(*r) {
                        m.notes.links.insert(c, link.clone());
                    }
                }
            });
            b.commit(false);
            Ok(())
        })
    }

    /// Remove the links on every cell of `ranges`: Clear Hyperlinks, or with
    /// `formats` Remove Hyperlinks, which takes the Hyperlink style's colour
    /// and underline off as well. One undo step.
    pub fn remove_links(&mut self, sheet: usize, ranges: &[Range], formats: bool) {
        self.transaction(|b| {
            let linked: Vec<Range> =
                b.sheets[sheet].notes.links.keys().filter(|c| ranges.iter().any(|r| r.contains(**c))).map(|c| Range::cell(*c)).collect();
            b.exec_meta(sheet, |m| {
                for r in ranges {
                    clear_in(&mut m.notes.links, *r);
                }
            });
            b.commit(false);
            if formats && !linked.is_empty() {
                b.apply_style(sheet, &linked, &|s| {
                    s.color = None;
                    s.underline = false;
                });
            }
        });
    }

    /// The next cell after `from` (or before it, `forward` false) with a note
    /// (`threads` false) or a thread, along the rows, going round from the
    /// end to the start.
    pub fn next_note(&self, sheet: usize, from: CellRef, forward: bool, threads: bool) -> Option<CellRef> {
        let n = &self.sheets.get(sheet)?.notes;
        let keys: Vec<CellRef> = if threads { n.threads.keys().copied().collect() } else { n.notes.keys().copied().collect() };
        if forward {
            keys.iter().find(|c| **c > from).or_else(|| keys.first()).copied()
        } else {
            keys.iter().rev().find(|c| **c < from).or_else(|| keys.last()).copied()
        }
    }

    /// Where following the link on a cell goes: its hyperlink, or the first
    /// argument of a `HYPERLINK()` formula, where a `#` in front means a
    /// place in this workbook, as in Excel.
    pub fn link_target(&self, sheet: usize, c: CellRef) -> Option<LinkTarget> {
        if let Some(l) = self.link(sheet, c) {
            return Some(if l.target.is_empty() { LinkTarget::Place(l.location.clone()) } else { LinkTarget::External(l.address()) });
        }
        let formula = self.sheets.get(sheet)?.get(c)?.formula.as_deref()?;
        let Value::Text(t) = self.eval_text(sheet, c, hyperlink_arg(formula)?) else { return None };
        let t = t.trim();
        match t.strip_prefix('#') {
            Some(place) if !place.is_empty() => Some(LinkTarget::Place(place.to_string())),
            _ if !t.is_empty() => Some(LinkTarget::External(t.to_string())),
            _ => None,
        }
    }

    fn eval_text(&self, sheet: usize, c: CellRef, src: &str) -> Value {
        let Ok(parsed) = parser::parse(src, sheet, &BookResolver { sheets: &self.sheets, names: &self.names }, 0) else {
            return Value::Empty;
        };
        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let mut cx = Ctx { sheets: &self.sheets, sheet, cell: c, date1904: self.date1904, now: 0.0, rng: &mut rng };
        match cx.eval_top(&parsed.expr) {
            Value::Number(n) => Value::Text(number_text(n)),
            v => v,
        }
    }

    // ---- for the edits that move cells, so attachments follow them ----
    //
    // Each records its change without committing: it is called inside the
    // edit that moved the cells, before that edit commits.

    /// Cut and paste moved `from` by (`dr`, `dc`): what was attached there
    /// moves with it, and what was on the cells it landed on goes.
    pub fn move_attached(&mut self, sheet: usize, from: Range, dr: i64, dc: i64) {
        let (Some(s), Some(e)) = (from.start.offset(dr, dc), from.end.offset(dr, dc)) else { return };
        let dest = Range::new(s, e);
        fn go<T: Clone>(map: &mut BTreeMap<CellRef, T>, from: Range, dest: Range) {
            let moving = within(map, from);
            clear_in(map, from);
            clear_in(map, dest);
            for (r, c, v) in moving {
                map.insert(CellRef::new(dest.start.row + r, dest.start.col + c), v);
            }
        }
        self.exec_meta(sheet, |m| {
            go(&mut m.notes.notes, from, dest);
            go(&mut m.notes.threads, from, dest);
            go(&mut m.notes.links, from, dest);
        });
    }

    /// Clear All: the notes, threads and links on `ranges` go with the cells.
    pub fn clear_attached(&mut self, sheet: usize, ranges: &[Range]) {
        let n = &self.sheets[sheet].notes;
        let any = |r: &Range| {
            n.notes.range(r.start..=r.end).any(|(c, _)| r.contains(*c))
                || n.threads.range(r.start..=r.end).any(|(c, _)| r.contains(*c))
                || n.links.range(r.start..=r.end).any(|(c, _)| r.contains(*c))
        };
        if !ranges.iter().any(any) {
            return;
        }
        let ranges = ranges.to_vec();
        self.exec_meta(sheet, |m| {
            for r in &ranges {
                clear_in(&mut m.notes.notes, *r);
                clear_in(&mut m.notes.threads, *r);
                clear_in(&mut m.notes.links, *r);
            }
        });
    }

    /// A sort put line `src` where line `dst` was, for each `(dst, src)`
    /// pair, over the cells `across` (the columns of a sort by rows, the
    /// rows of a sort by columns): what was attached travels with its line.
    pub fn reorder_attached(&mut self, sheet: usize, columns: bool, moves: &[(u32, u32)], across: (u32, u32)) {
        let dst_of: HashMap<u32, u32> = moves.iter().map(|&(dst, src)| (src, dst)).collect();
        fn go<T>(map: &mut BTreeMap<CellRef, T>, dst_of: &HashMap<u32, u32>, across: (u32, u32), columns: bool) {
            let mut moved = Vec::new();
            for (c, v) in std::mem::take(map) {
                let (line, i) = if columns { (c.col, c.row) } else { (c.row, c.col) };
                match dst_of.get(&line) {
                    Some(&dst) if i >= across.0 && i <= across.1 => {
                        moved.push((if columns { CellRef::new(i, dst) } else { CellRef::new(dst, i) }, v));
                    }
                    _ => {
                        map.insert(c, v);
                    }
                }
            }
            map.extend(moved);
        }
        self.exec_meta(sheet, |m| {
            go(&mut m.notes.notes, &dst_of, across, columns);
            go(&mut m.notes.threads, &dst_of, across, columns);
            go(&mut m.notes.links, &dst_of, across, columns);
        });
    }

    /// A fill copied cell `src` to `dst` for each `(src, dst)` pair: notes
    /// and links are copied too (threads with fresh ids), and what the
    /// target cells had goes.
    pub fn copy_attached(&mut self, sheet: usize, pairs: &[(CellRef, CellRef)]) {
        let n = &self.sheets[sheet].notes;
        if !pairs.iter().any(|(s, d)| n.has_any(*s) || n.has_any(*d)) {
            return;
        }
        fn put<T: Clone>(map: &mut BTreeMap<CellRef, T>, src: CellRef, dst: CellRef, f: impl Fn(T) -> T) {
            match map.get(&src).cloned() {
                Some(v) => {
                    map.insert(dst, f(v));
                }
                None => {
                    map.remove(&dst);
                }
            }
        }
        self.exec_meta(sheet, |m| {
            for &(src, dst) in pairs {
                put(&mut m.notes.notes, src, dst, |v| v);
                put(&mut m.notes.threads, src, dst, fresh_ids);
                put(&mut m.notes.links, src, dst, |v| v);
            }
        });
    }

    /// What a copy of `r` carries besides its cells, for
    /// [`Book::paste_attached`].
    pub fn attached_in(&self, sheet: usize, r: Range) -> Attached {
        let n = &self.sheets[sheet].notes;
        Attached { notes: within(&n.notes, r), threads: within(&n.threads, r), links: within(&n.links, r) }
    }

    /// Paste what a copy carried with its top left at `at`, over `rows` by
    /// `cols` cells: what those cells had goes, as Paste All replaces it.
    pub fn paste_attached(&mut self, sheet: usize, at: CellRef, rows: u32, cols: u32, a: &Attached) {
        let end = CellRef::new((at.row + rows.max(1) - 1).min(MAX_ROWS - 1), (at.col + cols.max(1) - 1).min(MAX_COLS - 1));
        let dest = Range::new(at, end);
        let n = &self.sheets[sheet].notes;
        let nothing = a.notes.is_empty() && a.threads.is_empty() && a.links.is_empty();
        if nothing && !n.notes.keys().chain(n.threads.keys()).chain(n.links.keys()).any(|c| dest.contains(*c)) {
            return;
        }
        fn put<T: Clone>(map: &mut BTreeMap<CellRef, T>, at: CellRef, dest: Range, items: &[(u32, u32, T)], f: impl Fn(T) -> T) {
            clear_in(map, dest);
            for (r, c, v) in items {
                if let Some(p) = at.offset(*r as i64, *c as i64) {
                    map.insert(p, f(v.clone()));
                }
            }
        }
        self.exec_meta(sheet, |m| {
            put(&mut m.notes.notes, at, dest, &a.notes, |v| v);
            put(&mut m.notes.threads, at, dest, &a.threads, fresh_ids);
            put(&mut m.notes.links, at, dest, &a.links, |v| v);
        });
    }
}

/// Text typed into a cell so it stays text: a display text that looks like
/// a number or a formula is still the text of a link.
fn literal(text: &str) -> String {
    let looks = text.starts_with(['=', '+', '-', '\'']) || text.trim().parse::<f64>().is_ok();
    if looks { format!("'{text}") } else { text.to_string() }
}

/// The source of the first argument of a formula that is a `HYPERLINK()`
/// call, such as `"#Sheet2!A1"` from `HYPERLINK("#Sheet2!A1","Go")`.
fn hyperlink_arg(formula: &str) -> Option<&str> {
    let f = formula.trim().trim_start_matches('=');
    if !f.get(..10)?.eq_ignore_ascii_case("HYPERLINK(") {
        return None;
    }
    let rest = &f[10..];
    let (mut depth, mut quoted) = (0i32, false);
    for (i, ch) in rest.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '{' => depth += 1,
            ')' | '}' if depth > 0 => depth -= 1,
            ',' | ';' | ')' if depth == 0 => return Some(rest[..i].trim()).filter(|a| !a.is_empty()),
            _ => {}
        }
    }
    None
}

/// `HYPERLINK(link_location, [friendly_name])`: the friendly name, or the
/// address when there is none. What a click does with it is
/// [`Book::link_target`]'s. Registered in `formula::functions::TABLES`.
pub(crate) mod function {
    use crate::formula::eval::{Ctx, V};
    use crate::formula::functions::Entry;
    use crate::formula::parser::Expr;
    use crate::value::Value;

    pub(crate) const TABLE: &[Entry] = &[("HYPERLINK", hyperlink, 1, 2, false)];

    fn hyperlink(cx: &mut Ctx, a: &[Expr]) -> V {
        let shown = a.get(1).filter(|e| !matches!(e, Expr::Missing)).unwrap_or(&a[0]);
        match cx.value(shown) {
            Value::Error(e) => V::err(e),
            Value::Empty => V::Val(Value::Number(0.0)),
            v => V::Val(v),
        }
    }
}

// ---------------------------------------------------------------------------
// The grid.

/// Mark the corner of a cell that has a note (red) or a thread (purple),
/// and draw a `HYPERLINK()` formula's text as a link when its style gives
/// it no colour of its own, as Excel does.
pub(crate) fn decorate(book: &Book, sheet: usize, c: CellRef, out: &mut Decoration) {
    let Some(s) = book.sheets.get(sheet) else { return };
    if s.notes.threads.contains_key(&c) {
        out.corner = Some(COMMENT_MARK);
    } else if s.notes.notes.contains_key(&c) {
        out.corner = Some(NOTE_MARK);
    }
    if out.color.is_none()
        && let Some(f) = s.get(c).and_then(|cell| cell.formula.as_deref())
        && hyperlink_arg(f).is_some()
        && book.style_at(sheet, c).color.is_none()
    {
        out.color = Some(LINK_COLOR);
        out.underline = Some(true);
    }
}

// ---------------------------------------------------------------------------
// Reading .xlsx.

/// How a legacy comment that stands for a thread names its author.
const THREAD_PREFIX: &str = "tc=";

/// A worksheet's relationships with targets as written, since an external
/// link's address is not a part name: id to (type, target, external).
fn raw_rels(src: &mut SheetSource) -> HashMap<String, (String, String, bool)> {
    let (dir, file) = src.path.rsplit_once('/').unwrap_or(("", src.path));
    let Some(xml) = src.part(&format!("{dir}/_rels/{file}.rels")) else { return HashMap::new() };
    let Ok(root) = tree(&xml) else { return HashMap::new() };
    root.all("Relationship")
        .filter_map(|r| {
            let kind = r.attr("Type").unwrap_or_default().rsplit('/').next().unwrap_or_default().to_string();
            let target = r.attr("Target")?.to_string();
            let external = r.attr("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External"));
            let target = if external { target } else { resolve(dir, &target) };
            Some((r.attr("Id")?.to_string(), (kind, target, external)))
        })
        .collect()
}

/// Read the notes (comments and their VML boxes), threaded comments and
/// hyperlinks a worksheet part points at.
pub(crate) fn read_xlsx(src: &mut SheetSource, sheet: &mut Sheet) -> Result<(), String> {
    let rels = raw_rels(src);
    let mut out = SheetNotes::default();

    walk(src.xml, |ev| {
        if let Ev::Empty("hyperlink", a) | Ev::Start("hyperlink", a) = ev
            && let Some(r) = a.get("ref").and_then(Range::parse)
        {
            let link = Hyperlink {
                target: a.get("id").and_then(|id| rels.get(id)).map(|(_, t, _)| t.clone()).unwrap_or_default(),
                location: a.get("location").unwrap_or_default().to_string(),
                display: a.get("display").unwrap_or_default().to_string(),
                tooltip: a.get("tooltip").unwrap_or_default().to_string(),
            };
            for c in cells_of(r) {
                out.links.insert(c, link.clone());
            }
        }
        Ok(())
    })?;

    let parts_of = |kind: &str| -> Vec<String> { rels.values().filter(|(k, _, ext)| k == kind && !ext).map(|(_, t, _)| t.clone()).collect() };

    let threaded = parts_of("threadedComment");
    if !threaded.is_empty() {
        let persons = read_persons(src);
        for part in threaded {
            if let Some(xml) = src.part(&part) {
                read_threads(&xml, &persons, &mut out.threads);
            }
        }
    }

    for part in parts_of("comments") {
        if let Some(xml) = src.part(&part) {
            read_comments(&xml, &mut out);
        }
    }

    for part in parts_of("vmlDrawing") {
        if let Some(xml) = src.part(&part) {
            read_vml(&xml, &mut out.notes);
        }
    }

    sheet.notes = out;
    Ok(())
}

/// The notes of a comments part, leaving out the legacy copies of threads.
fn read_comments(xml: &str, out: &mut SheetNotes) {
    let Ok(root) = tree(xml) else { return };
    let authors: Vec<String> = root.find("authors").map(|a| a.all("author").map(|n| n.text.clone()).collect()).unwrap_or_default();
    let Some(list) = root.find("commentList") else { return };
    for c in list.all("comment") {
        let Some(at) = c.attr("ref").and_then(CellRef::parse) else { continue };
        let author = c.attr("authorId").and_then(|i| i.parse::<usize>().ok()).and_then(|i| authors.get(i)).cloned().unwrap_or_default();
        if author.starts_with(THREAD_PREFIX) || out.threads.contains_key(&at) {
            continue;
        }
        let mut text = String::new();
        if let Some(t) = c.child("text") {
            gather_text(t, &mut text);
        }
        out.notes.insert(at, Note::new(&author, strip_author(&text, &author)));
    }
}

fn gather_text(n: &Node, out: &mut String) {
    if n.name == "t" {
        out.push_str(&n.text);
    }
    // Phonetic runs are readings of the text, not more of it.
    for c in n.children.iter().filter(|c| c.name != "rPh") {
        gather_text(c, out);
    }
}

/// A note's text without the bold `Author:` line Excel starts it with.
fn strip_author<'a>(text: &'a str, author: &str) -> &'a str {
    if author.is_empty() {
        return text;
    }
    match text.strip_prefix(author).and_then(|t| t.strip_prefix(':')) {
        Some(rest) => rest.strip_prefix("\r\n").or_else(|| rest.strip_prefix('\n')).unwrap_or(rest),
        None => text,
    }
}

/// The persons part, by id: the authors of threaded comments.
fn read_persons(src: &mut SheetSource) -> HashMap<String, String> {
    let mut part = "xl/persons/person.xml".to_string();
    if let Some(rels) = src.part("xl/_rels/workbook.xml.rels")
        && let Ok(root) = tree(&rels)
        && let Some(t) = root.all("Relationship").find(|r| r.attr("Type").is_some_and(|t| t.ends_with("/person"))).and_then(|r| r.attr("Target"))
    {
        part = resolve("xl", t);
    }
    let Some(xml) = src.part(&part) else { return HashMap::new() };
    let Ok(root) = tree(&xml) else { return HashMap::new() };
    root.all("person").filter_map(|p| Some((p.attr("id")?.to_string(), p.attr("displayName").unwrap_or_default().to_string()))).collect()
}

fn read_threads(xml: &str, persons: &HashMap<String, String>, out: &mut BTreeMap<CellRef, Thread>) {
    let Ok(root) = tree(xml) else { return };
    // The cell each comment's thread is on, so a reply finds its root.
    let mut home: HashMap<String, CellRef> = HashMap::new();
    for t in root.all("threadedComment") {
        let Some(at) = t.attr("ref").and_then(CellRef::parse) else { continue };
        let person = t.attr("personId").unwrap_or_default().to_string();
        let comment = Comment {
            id: t.attr("id").unwrap_or_default().to_string(),
            author: persons.get(&person).cloned().unwrap_or_default(),
            person,
            time: t.attr("dT").unwrap_or_default().to_string(),
            text: t.child("text").map(|x| x.text.clone()).unwrap_or_default(),
        };
        let parent = t.attr("parentId");
        let cell = parent.and_then(|p| home.get(p).copied()).unwrap_or(at);
        home.insert(comment.id.clone(), cell);
        let thread = out.entry(cell).or_default();
        if parent.is_none() {
            thread.resolved = t.attr("done").is_some_and(|d| d == "1" || d.eq_ignore_ascii_case("true"));
        }
        thread.comments.push(comment);
    }
}

/// A length as written in a VML style (`108pt`, `1.5in`, `144px`) in pixels.
fn vml_px(v: &str) -> Option<u32> {
    let v = v.trim();
    let (num, unit) = v.find(|c: char| c.is_ascii_alphabetic()).map_or((v, ""), |i| v.split_at(i));
    let n: f64 = num.trim().parse().ok()?;
    let px = match unit {
        "pt" | "" => n * 96.0 / 72.0,
        "in" => n * 96.0,
        "px" => n,
        "cm" => n * 96.0 / 2.54,
        "mm" => n * 96.0 / 25.4,
        _ => return None,
    };
    (px >= 8.0).then_some(px.round() as u32)
}

/// The note boxes of a VML drawing: shown or not, and their size.
fn read_vml(xml: &str, notes: &mut BTreeMap<CellRef, Note>) {
    #[derive(Default)]
    struct Shape {
        style: String,
        note: bool,
        visible: bool,
        row: Option<u32>,
        col: Option<u32>,
    }
    let mut shape: Option<Shape> = None;
    let mut field = "";
    let _ = walk(xml, |ev| {
        match ev {
            Ev::Start("shape", a) => shape = Some(Shape { style: a.get("style").unwrap_or_default().to_string(), ..Shape::default() }),
            Ev::Start("ClientData", a) | Ev::Empty("ClientData", a) => {
                if let Some(s) = shape.as_mut() {
                    s.note = a.get("ObjectType").is_some_and(|t| t.eq_ignore_ascii_case("Note"));
                }
            }
            Ev::Start("Visible", _) | Ev::Empty("Visible", _) => {
                if let Some(s) = shape.as_mut() {
                    s.visible = true;
                }
            }
            Ev::Start("Row", _) => field = "row",
            Ev::Start("Column", _) => field = "col",
            Ev::Text(t) => {
                if let Some(s) = shape.as_mut() {
                    match field {
                        "row" => s.row = t.trim().parse().ok(),
                        "col" => s.col = t.trim().parse().ok(),
                        _ => {}
                    }
                }
            }
            Ev::End("Row" | "Column") => field = "",
            Ev::End("shape") => {
                if let Some(s) = shape.take()
                    && s.note
                    && let (Some(row), Some(col)) = (s.row, s.col)
                    && let Some(n) = notes.get_mut(&CellRef::new(row, col))
                {
                    n.visible = s.visible;
                    let get = |k: &str| s.style.split(';').find_map(|p| p.split_once(':').filter(|(n, _)| n.trim() == k).and_then(|(_, v)| vml_px(v)));
                    if let (Some(w), Some(h)) = (get("width"), get("height"))
                        && (w, h) != NOTE_SIZE
                    {
                        n.size = Some((w, h));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    });
}

// ---------------------------------------------------------------------------
// Writing .xlsx.

/// The text Excel puts in the legacy comment that stands for a thread, for
/// versions of Excel that do not read threads.
fn legacy_text(t: &Thread) -> String {
    let mut s = String::from(
        "[Threaded comment]\n\nYour version of Excel allows you to read this threaded comment; however, any edits to it will get removed if the file is opened in a newer version of Excel. Learn more: https://go.microsoft.com/fwlink/?linkid=870924\n\nComment:\n",
    );
    for (i, c) in t.comments.iter().enumerate() {
        if i > 0 {
            s.push_str("\nReply:\n");
        }
        s.push_str("    ");
        s.push_str(&c.text);
    }
    s
}

/// Write the notes, and a legacy comment for each thread (rust_xlsxwriter's
/// `insert_note`). The threads themselves and the hyperlinks are added by
/// [`patch_xlsx`].
pub(crate) fn write_xlsx(sheet: &Sheet, ws: &mut Worksheet) -> Result<(), XlsxError> {
    for (c, n) in &sheet.notes.notes {
        if sheet.notes.threads.contains_key(c) {
            continue;
        }
        let mut note = XlsxNote::new(&n.text).set_visible(n.visible).add_author_prefix(!n.author.is_empty());
        if !n.author.is_empty() {
            note = note.set_author(&n.author);
        }
        if let Some((w, h)) = n.size {
            note = note.set_width(w).set_height(h);
        }
        ws.insert_note(c.row, c.col as u16, &note)?;
    }
    for (c, t) in &sheet.notes.threads {
        let Some(first) = t.comments.first() else { continue };
        let note = XlsxNote::new(legacy_text(t)).set_author(format!("{THREAD_PREFIX}{}", first.id)).add_author_prefix(false);
        ws.insert_note(c.row, c.col as u16, &note)?;
    }
    Ok(())
}

/// Whether [`patch_xlsx`] has anything to add.
pub fn wants_patch(book: &Book) -> bool {
    book.sheets.iter().any(|s| !s.notes.threads.is_empty() || !s.notes.links.is_empty())
}

const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const THREAD_NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_HYPERLINK: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
const REL_THREADS: &str = "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";
const REL_PERSON: &str = "http://schemas.microsoft.com/office/2017/10/relationships/person";
const TYPE_THREADS: &str = "application/vnd.ms-excel.threadedcomments+xml";
const TYPE_PERSON: &str = "application/vnd.ms-excel.person+xml";
const PERSONS: &str = "xl/persons/person.xml";

/// Worksheet elements that come after `<hyperlinks>` (CT_Worksheet).
const AFTER_HYPERLINKS: [&str; 20] = [
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "drawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

fn file_index(files: &[(String, Vec<u8>)], name: &str) -> Option<usize> {
    files.iter().position(|(n, _)| n == name)
}

/// Add relationships `(type, target, external)` to a relationships part,
/// made if missing, each with an id the part does not use. Returns the ids
/// in order.
fn add_rels(files: &mut Vec<(String, Vec<u8>)>, path: &str, rels: &[(&str, String, bool)]) -> Vec<String> {
    let at = match file_index(files, path) {
        Some(i) => i,
        None => {
            files.push((
                path.to_string(),
                b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".to_vec(),
            ));
            files.len() - 1
        }
    };
    let xml = String::from_utf8_lossy(&files[at].1).into_owned();
    let mut add = String::new();
    let mut ids = Vec::new();
    let mut n = 1;
    for (kind, target, external) in rels {
        let id = loop {
            let id = format!("rIdN{n}");
            n += 1;
            if !xml.contains(&format!("\"{id}\"")) {
                break id;
            }
        };
        let mode = if *external { " TargetMode=\"External\"" } else { "" };
        add.push_str(&format!("<Relationship Id=\"{id}\" Type=\"{kind}\" Target=\"{}\"{mode}/>", esc(target)));
        ids.push(id);
    }
    let xml = match xml.rfind("</Relationships>") {
        Some(i) => format!("{}{add}{}", &xml[..i], &xml[i..]),
        // A relationships part written as one empty element.
        None => match xml.rfind("/>") {
            Some(i) => format!("{}>{add}</Relationships>", &xml[..i]),
            None => xml,
        },
    };
    files[at].1 = xml.into_bytes();
    ids
}

fn add_override(files: &mut [(String, Vec<u8>)], part: &str, kind: &str) {
    if let Some(i) = file_index(files, "[Content_Types].xml") {
        let xml = String::from_utf8_lossy(&files[i].1);
        let add = format!("<Override PartName=\"/{part}\" ContentType=\"{kind}\"/>");
        files[i].1 = xml.replacen("</Types>", &format!("{add}</Types>"), 1).into_bytes();
    }
}

/// Where the first of `names` starts among a worksheet's top-level elements,
/// or its end tag when none of them is there.
fn insert_point(xml: &str, names: &[&str]) -> Option<usize> {
    let mut best = xml.rfind("</worksheet>").or_else(|| xml.rfind("</x:worksheet>"))?;
    for n in names {
        for prefix in ["<", "<x:"] {
            let tag = format!("{prefix}{n}");
            let mut from = 0;
            while let Some(i) = xml[from..].find(&tag).map(|i| i + from) {
                let next = xml.as_bytes().get(i + tag.len()).copied().unwrap_or(b'>');
                if matches!(next, b' ' | b'/' | b'>' | b'\n' | b'\r' | b'\t') {
                    best = best.min(i);
                    break;
                }
                from = i + tag.len();
            }
        }
    }
    Some(best)
}

fn hyperlinks_xml(sheet: &Sheet, ids: &[String], declare: bool) -> String {
    let mut ids = ids.iter();
    let mut x = String::from("<hyperlinks");
    if declare {
        x.push_str(&format!(" xmlns:r=\"{REL_NS}\""));
    }
    x.push('>');
    for (c, l) in &sheet.notes.links {
        x.push_str(&format!("<hyperlink ref=\"{}\"", c.a1()));
        if !l.target.is_empty()
            && let Some(id) = ids.next()
        {
            x.push_str(&format!(" r:id=\"{id}\""));
        }
        for (k, v) in [("location", &l.location), ("display", &l.display), ("tooltip", &l.tooltip)] {
            if !v.is_empty() {
                x.push_str(&format!(" {k}=\"{}\"", esc(v)));
            }
        }
        x.push_str("/>");
    }
    x.push_str("</hyperlinks>");
    x
}

fn person_of(c: &Comment) -> String {
    if c.person.is_empty() { person_id(&c.author) } else { c.person.clone() }
}

fn threads_xml(sheet: &Sheet) -> String {
    let mut x = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<ThreadedComments xmlns=\"{THREAD_NS}\" xmlns:x=\"{MAIN_NS}\">");
    for (c, t) in &sheet.notes.threads {
        let Some(first) = t.comments.first() else { continue };
        for (i, m) in t.comments.iter().enumerate() {
            x.push_str(&format!("<threadedComment ref=\"{}\" dT=\"{}\" personId=\"{}\" id=\"{}\"", c.a1(), esc(&m.time), esc(&person_of(m)), esc(&m.id)));
            if i > 0 {
                x.push_str(&format!(" parentId=\"{}\"", esc(&first.id)));
            } else if t.resolved {
                x.push_str(" done=\"1\"");
            }
            x.push_str(&format!("><text>{}</text></threadedComment>", esc(&m.text)));
        }
    }
    x.push_str("</ThreadedComments>");
    x
}

fn persons_xml(book: &Book) -> String {
    let mut seen: Vec<(String, String)> = Vec::new();
    for c in book.sheets.iter().flat_map(|s| s.notes.threads.values()).flat_map(|t| &t.comments) {
        let id = person_of(c);
        if !seen.iter().any(|(i, _)| *i == id) {
            seen.push((id, c.author.clone()));
        }
    }
    let mut x = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<personList xmlns=\"{THREAD_NS}\" xmlns:x=\"{MAIN_NS}\">");
    for (id, name) in seen {
        let name = esc(&name);
        x.push_str(&format!("<person displayName=\"{name}\" id=\"{}\" userId=\"{name}\" providerId=\"None\"/>", esc(&id)));
    }
    x.push_str("</personList>");
    x
}

/// Add the threads, the persons who wrote them and the hyperlinks to the
/// archive rust_xlsxwriter made. Runs before `keep::patch_xlsx`, which
/// then sees the `<hyperlinks>` element present and does not add a kept one.
pub fn patch_xlsx(book: &Book, files: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut next_part = 0;
    for (i, sheet) in book.sheets.iter().enumerate() {
        let part = format!("xl/worksheets/sheet{}.xml", i + 1);
        let rels = format!("xl/worksheets/_rels/sheet{}.xml.rels", i + 1);
        let Some(f) = file_index(files, &part) else { continue };

        if !sheet.notes.links.is_empty() {
            let external: Vec<(&str, String, bool)> =
                sheet.notes.links.values().filter(|l| !l.target.is_empty()).map(|l| (REL_HYPERLINK, l.target.clone(), true)).collect();
            let ids = add_rels(files, &rels, &external);
            let xml = String::from_utf8_lossy(&files[f].1).into_owned();
            let head = &xml[..xml.find("sheetData").unwrap_or(xml.len())];
            let declare = !head.contains(&format!("=\"{REL_NS}\""));
            let element = hyperlinks_xml(sheet, &ids, declare);
            let at = insert_point(&xml, &AFTER_HYPERLINKS).ok_or("A worksheet part has no end tag.")?;
            files[f].1 = format!("{}{element}{}", &xml[..at], &xml[at..]).into_bytes();
        }

        if !sheet.notes.threads.is_empty() {
            let name = loop {
                next_part += 1;
                let n = format!("xl/threadedComments/threadedComment{next_part}.xml");
                if file_index(files, &n).is_none() {
                    break n;
                }
            };
            files.push((name.clone(), threads_xml(sheet).into_bytes()));
            add_override(files, &name, TYPE_THREADS);
            add_rels(files, &rels, &[(REL_THREADS, format!("/{name}"), false)]);
        }
    }
    if book.sheets.iter().any(|s| !s.notes.threads.is_empty()) && file_index(files, PERSONS).is_none() {
        files.push((PERSONS.to_string(), persons_xml(book).into_bytes()));
        add_override(files, PERSONS, TYPE_PERSON);
        add_rels(files, "xl/_rels/workbook.xml.rels", &[(REL_PERSON, format!("/{PERSONS}"), false)]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read, Write};

    use super::*;
    use crate::formula::eval::V;
    use crate::formula::parser::Expr;

    fn cell(a: &str) -> CellRef {
        CellRef::parse(a).unwrap()
    }

    fn range(a: &str) -> Range {
        Range::parse(a).unwrap()
    }

    fn web(url: &str) -> Hyperlink {
        Hyperlink { target: url.into(), ..Default::default() }
    }

    #[test]
    fn a_note_is_one_undo_step_and_marks_its_corner() {
        let mut b = Book::new();
        b.set_note(0, cell("B2"), Some(Note::new("Ann", "Check this")));
        assert_eq!(b.decoration(0, cell("B2")).corner, Some(NOTE_MARK));
        assert_eq!(b.decoration(0, cell("B3")).corner, None);
        b.set_thread(0, cell("C3"), Some(Thread::start("Bo", "Why?")));
        assert_eq!(b.decoration(0, cell("C3")).corner, Some(COMMENT_MARK));
        assert!(b.undo());
        assert!(b.thread(0, cell("C3")).is_none());
        assert!(b.undo());
        assert!(b.note(0, cell("B2")).is_none());
    }

    #[test]
    fn a_thread_takes_replies_and_goes_with_its_last_comment() {
        let mut b = Book::new();
        b.set_thread(0, cell("A1"), Some(Thread::start("Ann", "Why?")));
        b.edit_thread(0, cell("A1"), |t| t.comments.push(Comment::now("Bo", "Because.")));
        b.edit_thread(0, cell("A1"), |t| t.resolved = true);
        let t = b.thread(0, cell("A1")).unwrap();
        assert_eq!((t.comments.len(), t.resolved), (2, true));
        b.edit_thread(0, cell("A1"), |t| t.comments.clear());
        assert!(b.thread(0, cell("A1")).is_none());
        assert!(b.undo());
        assert!(b.thread(0, cell("A1")).is_some());
    }

    #[test]
    fn notes_follow_rows_and_columns_inserted_and_deleted() {
        let mut b = Book::new();
        b.set_note(0, cell("B2"), Some(Note::new("A", "x")));
        b.set_thread(0, cell("D5"), Some(Thread::start("A", "y")));
        b.add_link(0, &[range("C3")], web("https://example.com"), None).unwrap();
        b.insert_rows(0, 0, 2);
        assert!(b.note(0, cell("B4")).is_some());
        assert!(b.thread(0, cell("D7")).is_some());
        assert!(b.link(0, cell("C5")).is_some());
        b.delete_cols(0, 1, 1);
        assert!(b.note(0, cell("B4")).is_none(), "the note's column was deleted");
        assert!(b.thread(0, cell("C7")).is_some());
        assert!(b.link(0, cell("B5")).is_some());
        assert!(b.undo());
        assert!(b.note(0, cell("B4")).is_some());
    }

    #[test]
    fn moving_sorting_filling_and_pasting_carry_what_is_attached() {
        let mut b = Book::new();
        b.set_note(0, cell("A1"), Some(Note::new("A", "first")));
        b.set_note(0, cell("A2"), Some(Note::new("A", "second")));
        b.set_note(0, cell("C5"), Some(Note::new("A", "landed on")));
        b.transaction(|b| b.move_attached(0, range("A1:A2"), 4, 2));
        assert_eq!(b.note(0, cell("C5")).unwrap().text, "first");
        assert_eq!(b.note(0, cell("C6")).unwrap().text, "second");
        assert!(b.note(0, cell("A1")).is_none());

        // Rows 5 and 6 swap; column A is outside the sort.
        b.set_note(0, cell("A5"), Some(Note::new("A", "outside")));
        b.transaction(|b| b.reorder_attached(0, false, &[(4, 5), (5, 4)], (1, 5)));
        assert_eq!(b.note(0, cell("C5")).unwrap().text, "second");
        assert_eq!(b.note(0, cell("C6")).unwrap().text, "first");
        assert_eq!(b.note(0, cell("A5")).unwrap().text, "outside");

        b.transaction(|b| b.copy_attached(0, &[(cell("C5"), cell("C7"))]));
        assert_eq!(b.note(0, cell("C7")).unwrap().text, "second");

        let a = b.attached_in(0, range("C5:C6"));
        assert_eq!(a.notes.len(), 2);
        b.transaction(|b| b.paste_attached(0, cell("E1"), 2, 1, &a));
        assert_eq!(b.note(0, cell("E2")).unwrap().text, "first");
        assert!(b.undo());
        assert!(b.note(0, cell("E2")).is_none());
    }

    #[test]
    fn a_link_styles_its_cell_and_can_be_removed() {
        let mut b = Book::new();
        let link = Hyperlink { tooltip: "Tip".into(), ..web("https://example.com") };
        b.add_link(0, &[range("A1")], link, Some("Example")).unwrap();
        assert_eq!(b.input_text(0, cell("A1")), "Example");
        assert_eq!(b.style_at(0, cell("A1")).color, Some(LINK_COLOR));
        assert!(b.style_at(0, cell("A1")).underline);
        assert_eq!(b.link_target(0, cell("A1")), Some(LinkTarget::External("https://example.com".into())));
        assert!(b.undo(), "one step");
        assert!(b.link(0, cell("A1")).is_none());
        assert_eq!(b.input_text(0, cell("A1")), "");
        assert!(b.redo());
        b.remove_links(0, &[range("A1")], true);
        assert!(b.link(0, cell("A1")).is_none());
        assert_eq!(b.style_at(0, cell("A1")).color, None);
        assert_eq!(b.input_text(0, cell("A1")), "Example", "the text stays");
        b.add_link(0, &[range("B1")], web("https://example.com"), Some("12")).unwrap();
        assert_eq!(b.value(0, cell("B1")), &Value::Text("12".into()), "a number to display stays text");
    }

    #[test]
    fn a_hyperlink_formula_is_followed_by_its_first_argument() {
        let mut b = Book::new();
        b.set_input(0, cell("B1"), "Sheet1!C9").unwrap();
        b.set_input(0, cell("A1"), "=HYPERLINK(\"#\"&B1,\"Go, there\")").unwrap();
        assert_eq!(b.link_target(0, cell("A1")), Some(LinkTarget::Place("Sheet1!C9".into())));
        b.set_input(0, cell("A2"), "=hyperlink(\"https://example.com/a?b=1\")").unwrap();
        assert_eq!(b.link_target(0, cell("A2")), Some(LinkTarget::External("https://example.com/a?b=1".into())));
        assert_eq!(b.decoration(0, cell("A2")).color, Some(LINK_COLOR));
        assert_eq!(hyperlink_arg("HYPERLINK(IF(A1,\"x\",\"y\"),2)"), Some("IF(A1,\"x\",\"y\")"));
        assert_eq!(hyperlink_arg("SUM(1)"), None);
    }

    #[test]
    fn hyperlink_shows_its_friendly_name_or_its_address() {
        let book = Book::new();
        let mut rng = 1u64;
        let mut cx = Ctx { sheets: book.sheets(), sheet: 0, cell: cell("A1"), date1904: false, now: 0.0, rng: &mut rng };
        let f = function::TABLE[0].1;
        let shown = |v: V| match v {
            V::Val(v) => v,
            _ => Value::Empty,
        };
        assert_eq!(shown(f(&mut cx, &[Expr::Str("https://a.b".into())])), Value::Text("https://a.b".into()));
        assert_eq!(shown(f(&mut cx, &[Expr::Str("https://a.b".into()), Expr::Str("Here".into())])), Value::Text("Here".into()));
    }

    #[test]
    fn next_and_previous_go_round() {
        let mut b = Book::new();
        for a in ["B2", "A5", "C1"] {
            b.set_note(0, cell(a), Some(Note::new("A", a)));
        }
        assert_eq!(b.next_note(0, cell("A1"), true, false), Some(cell("C1")));
        assert_eq!(b.next_note(0, cell("C1"), true, false), Some(cell("B2")));
        assert_eq!(b.next_note(0, cell("A5"), true, false), Some(cell("C1")), "round to the start");
        assert_eq!(b.next_note(0, cell("C1"), false, false), Some(cell("A5")), "round to the end");
        assert_eq!(b.next_note(0, cell("A1"), true, true), None);
    }

    #[test]
    fn notes_convert_to_threads_and_show_and_hide() {
        let mut b = Book::new();
        b.set_note(0, cell("A1"), Some(Note::new("Ann", "Old note")));
        b.show_notes(0, &[range("A1:B2")], true);
        assert!(b.note(0, cell("A1")).unwrap().visible);
        assert_eq!(b.convert_notes(0), 1);
        let t = b.thread(0, cell("A1")).unwrap();
        assert_eq!((t.comments[0].author.as_str(), t.comments[0].text.as_str()), ("Ann", "Old note"));
        assert!(b.note(0, cell("A1")).is_none());
        assert!(b.undo());
        assert!(b.note(0, cell("A1")).is_some());
        b.delete_notes(0, &[range("A1")], true, true);
        assert!(b.note(0, cell("A1")).is_none());
    }

    #[test]
    fn ids_look_like_excels_and_a_person_keeps_theirs() {
        let id = guid("x");
        assert_eq!(id.len(), 38);
        assert!(id.starts_with('{') && id.ends_with('}'));
        assert_eq!(person_id("Ann"), person_id("Ann"));
        assert_ne!(person_id("Ann"), person_id("Bo"));
        let c = Comment { time: "2026-12-15T09:30:00.00".into(), ..Default::default() };
        assert_eq!(c.shown_time(), "15 Dec 2026, 09:30");
        assert_eq!(strip_author("Ann:\nHello", "Ann"), "Hello");
        assert_eq!(strip_author("Hello", "Ann"), "Hello");
        assert_eq!(vml_px("108pt"), Some(144));
    }

    /// Save, run [`patch_xlsx`] on the archive as `parts::finish` does once
    /// the WP7 hook is in (not twice when it is), and open again.
    fn round_trip(book: &Book, name: &str) -> Book {
        let dir = std::env::temp_dir().join(format!("aos-notes-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.xlsx");
        crate::io::save(book, &path, crate::io::FileFormat::Xlsx, 0).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(std::fs::read(&path).unwrap())).unwrap();
        let mut files = Vec::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).unwrap();
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            files.push((f.name().unwrap().to_string(), data));
        }
        let patched = files.iter().any(|(n, d)| n.starts_with("xl/threadedComments/") || String::from_utf8_lossy(d).contains("<hyperlinks"));
        if !patched {
            patch_xlsx(book, &mut files).unwrap();
        }
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (n, d) in &files {
            out.start_file(n.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
            out.write_all(d).unwrap();
        }
        std::fs::write(&path, out.finish().unwrap().into_inner()).unwrap();
        let back = crate::io::open(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        back
    }

    #[test]
    fn notes_threads_and_links_survive_an_xlsx_round_trip() {
        let mut b = Book::new();
        let mut note = Note::new("Ann Lee", "Line one\nLine two & <more>");
        note.visible = true;
        note.size = Some((200, 120));
        b.set_note(0, cell("B2"), Some(note.clone()));
        b.set_note(0, cell("C3"), Some(Note::new("", "No author")));
        let mut thread = Thread::start("Bo", "Is this right?");
        thread.comments.push(Comment::now("Cy", "Yes."));
        thread.resolved = true;
        b.set_thread(0, cell("D4"), Some(thread.clone()));
        let site = Hyperlink { tooltip: "Go".into(), ..web("https://example.com/?a=1&b=2") };
        b.add_link(0, &[range("E5")], site.clone(), Some("Example")).unwrap();
        let place = Hyperlink { location: "'Sheet1'!A1".into(), ..Default::default() };
        b.add_link(0, &[range("E6")], place.clone(), None).unwrap();

        let back = round_trip(&b, "all");
        assert_eq!(back.note(0, cell("B2")), Some(&note));
        assert_eq!(back.note(0, cell("C3")).unwrap().text, "No author");
        assert_eq!(back.thread(0, cell("D4")), Some(&thread));
        assert!(back.note(0, cell("D4")).is_none(), "the legacy copy of a thread is not a note");
        assert_eq!(back.link(0, cell("E5")), Some(&site));
        assert_eq!(back.link(0, cell("E6")), Some(&place));
        assert_eq!(back.input_text(0, cell("E5")), "Example");
        assert!(back.style_at(0, cell("E5")).underline);
        assert!(crate::io::keep::claimed("hyperlinks", back.sheet(0)), "read here, so not kept as well");
        assert!(back.sheet(0).kept.elements.iter().all(|e| !e.contains("hyperlink")));
    }
}
