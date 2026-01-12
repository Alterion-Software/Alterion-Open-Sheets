//! The Review tab: Spelling over cell text, Workbook Statistics, Check
//! Accessibility, Protect Sheet, Protect Workbook, Allow Edit Ranges and the
//! cells' own Locked and Hidden. The protection model is `aos_core::protect`;
//! the dialogs are `dialogs/protect.rs`. Comments and Notes are WP7's.
//!
//! Spelling uses the word lists the machine already has, as Open Project's
//! checker does: nothing is shipped, because English word lists carry
//! licences the product does not want. The lists are read once per session;
//! words the user adds are kept in the application's own folder.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;

use alterion_shell::ribbon::{SMALL, col};
use aos_core::protect::{self, Act};
use aos_core::{Book, CellRef, Range, Value};
use gpui::{AnyElement, App, Window};

use crate::contextmenu::Rows;
use crate::controls::MenuOption;
use crate::dialogs::protect as dialog;
use crate::keymap::Action;
use crate::ribbon::{Kit, Slot};
use crate::state::{AppState, ContextMenu, Dialog, Edit};
use crate::workspace::{Shared, run_action};

/// Whether the Review tab is shown and `Action::Spelling` is offered.
pub const READY: bool = true;

/// The title protection's messages go under.
const TITLE: &str = "Protected";

/// Spelling, Workbook Statistics and Check Accessibility in
/// `Slot::ReviewProofing`; Protect Sheet, Protect Workbook, Allow Edit
/// Ranges and the cells' protection in `Slot::ReviewProtect`.
pub fn ribbon(slot: Slot, k: &Kit, cx: &App) -> Vec<AnyElement> {
    match slot {
        Slot::ReviewProofing => vec![
            k.big("review-spelling", "spelling", "Spelling", true, |shared, window, cx| run_action(shared, Action::Spelling, window, cx), cx),
            col(vec![
                k.small("review-statistics", "calculate", "Workbook Statistics", true, open(dialog::STATISTICS), cx),
                k.small("review-accessibility", "inspect", "Check Accessibility", true, open(dialog::ACCESSIBILITY), cx),
            ]),
        ],
        Slot::ReviewProtect => {
            let s = k.host.state.read(cx);
            let (sheet_on, book_on) = (protect::is_protected(&s.book, s.sheet), s.book.workbook_protected());
            let locked = !s.active_style().unlocked;
            vec![
                k.big(
                    "review-protect-sheet",
                    "eye-off",
                    if sheet_on { "Unprotect Sheet" } else { "Protect Sheet" },
                    true,
                    |shared, _, cx| shared.state.edit(cx, |s| toggle_sheet(s, s.sheet)),
                    cx,
                ),
                k.big(
                    "review-protect-book",
                    "file-spreadsheet",
                    if book_on { "Unprotect Workbook" } else { "Protect Workbook" },
                    true,
                    |shared, _, cx| shared.state.edit(cx, toggle_workbook),
                    cx,
                ),
                col(vec![
                    k.small("review-edit-ranges", "select-all", "Allow Edit Ranges", !sheet_on, open(dialog::EDIT_RANGES), cx),
                    k.menu(
                        ("review-cell-protection", "format-painter"),
                        if locked { "Locked" } else { "Unlocked" },
                        SMALL.enabled(!sheet_on),
                        vec![
                            MenuOption::new("check", "Lock Cell", "lock"),
                            MenuOption::new("eye", "Unlock Cell", "unlock"),
                            MenuOption::separator(),
                            MenuOption::new("settings", "Format Cell Protection...", "dialog"),
                        ],
                        |shared, value, _, cx| {
                            shared.state.edit(cx, |s| match value {
                                "dialog" => {
                                    let sheet = s.sheet;
                                    dialog::open(s, dialog::CELL_PROTECTION, sheet);
                                }
                                lock => set_locked(s, lock == "lock"),
                            })
                        },
                        cx,
                    ),
                    k.small("review-encrypt", "settings", "Encrypt with Password", true, open(dialog::ENCRYPT), cx),
                ]),
            ]
        }
        _ => Vec::new(),
    }
}

/// A ribbon command that opens one of the dialogs on the current sheet.
fn open(which: usize) -> impl Fn(&Shared, &mut Window, &mut App) + 'static {
    move |shared, _, cx| {
        shared.state.edit(cx, |s| {
            let sheet = s.sheet;
            dialog::open(s, which, sheet);
        })
    }
}

/// Protect Sheet, or Unprotect Sheet when it is protected: with no password
/// it is unprotected at once, as in Excel.
fn toggle_sheet(s: &mut AppState, sheet: usize) {
    match s.book.sheet(sheet).protection.as_ref().filter(|p| p.on) {
        None => dialog::open(s, dialog::PROTECT_SHEET, sheet),
        Some(p) if p.password.is_some() => dialog::open(s, dialog::UNPROTECT_SHEET, sheet),
        Some(_) => {
            if let Err(why) = s.apply(|b| b.unprotect_sheet(sheet, "")) {
                refused(s, why);
            }
        }
    }
}

/// Protect Workbook, or unprotect it.
fn toggle_workbook(s: &mut AppState) {
    match s.book.parts().protection.as_ref().filter(|p| p.structure || p.windows) {
        None => dialog::open(s, dialog::PROTECT_WORKBOOK, 0),
        Some(p) if p.password.is_some() => dialog::open(s, dialog::UNPROTECT_WORKBOOK, 0),
        Some(_) => {
            if let Err(why) = s.apply(|b| b.unprotect_workbook("")) {
                refused(s, why);
            }
        }
    }
}

/// Lock Cell and Unlock Cell over the selection; refused on a protected
/// sheet, as Excel greys them out there.
pub fn set_locked(s: &mut AppState, locked: bool) {
    if let Err(why) = protect::check(&s.book, s.sheet, Act::Never) {
        refused(s, why);
        return;
    }
    s.restyle(|st| st.unlocked = !locked);
    s.note(if locked { "Cells locked" } else { "Cells unlocked" });
}

/// Say why an edit was refused, in a message box.
pub fn refused(s: &mut AppState, why: String) {
    s.dialog = Some(Dialog::Message { title: TITLE.into(), body: why });
}

/// Protect Sheet on a sheet tab's menu, which unprotects a protected one.
pub fn context_menu(menu: &ContextMenu, rows: &mut Rows, cx: &App) {
    let ContextMenu::SheetTab { sheet, .. } = *menu else { return };
    rows.item("eye-off", "Protect Sheet...", None, true, move |shared, _, cx| shared.state.edit(cx, |s| toggle_sheet(s, sheet)), cx);
}

/// `Action::Spelling` (F7): check the selection when it is more than one
/// cell, else the whole sheet from the active cell on.
pub fn run(shared: &Shared, action: Action, _window: &mut Window, cx: &mut App) {
    if action == Action::Spelling {
        shared.state.edit(cx, |s| {
            let sheet = s.sheet;
            dialog::open(s, dialog::SPELLING, sheet);
        });
    }
}

// ------------------------------------------------------------- spelling

/// The words spelling knows.
#[derive(Default)]
pub struct Dictionary {
    words: HashSet<String>,
}

thread_local! {
    /// Read from the machine's word lists the first time spelling runs.
    static DICTIONARY: RefCell<Option<Dictionary>> = const { RefCell::new(None) };
}

/// Do something with the dictionary, reading it first if this is the first
/// time.
pub fn with_dictionary<R>(f: impl FnOnce(&mut Dictionary) -> R) -> R {
    DICTIONARY.with(|d| f(d.borrow_mut().get_or_insert_with(Dictionary::load)))
}

impl Dictionary {
    fn from_words(words: impl IntoIterator<Item = String>) -> Dictionary {
        Dictionary { words: words.into_iter().map(|w| w.to_lowercase()).collect() }
    }

    /// The machine's word lists, and the user's additions.
    fn load() -> Dictionary {
        let mut d = Dictionary::from_words(sources().iter().flat_map(|p| words_from(p)));
        d.words.extend(additions_path().map(|p| words_from(&p)).unwrap_or_default());
        d
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Whether a word is spelt right: known in lower case, or with a
    /// possessive 's taken off.
    pub fn contains(&self, word: &str) -> bool {
        let w = word.to_lowercase();
        self.words.contains(&w) || w.strip_suffix("'s").is_some_and(|stem| self.words.contains(stem))
    }

    /// Add to Dictionary: known from now on, and kept for next time.
    pub fn add(&mut self, word: &str) {
        let w = word.to_lowercase();
        if self.words.insert(w.clone())
            && let Some(path) = additions_path()
        {
            let mut text = std::fs::read_to_string(&path).unwrap_or_default();
            text.push_str(&w);
            text.push('\n');
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, text);
        }
    }

    /// Up to `limit` known words within two edits of `word`, nearest first,
    /// with its capital.
    pub fn suggest(&self, word: &str, limit: usize) -> Vec<String> {
        let w: Vec<char> = word.to_lowercase().chars().collect();
        let mut found: Vec<(usize, usize, &String)> = self
            .words
            .iter()
            .filter(|c| c.chars().count().abs_diff(w.len()) <= 2)
            .filter_map(|c| {
                let cand: Vec<char> = c.chars().collect();
                let d = distance(&w, &cand);
                (d <= 2).then_some((d, cand.len().abs_diff(w.len()), c))
            })
            .collect();
        found.sort();
        let capital = word.chars().next().is_some_and(char::is_uppercase);
        found
            .into_iter()
            .take(limit)
            .map(|(_, _, c)| {
                let mut chars = c.chars();
                match chars.next() {
                    Some(first) if capital => first.to_uppercase().chain(chars).collect(),
                    _ => c.clone(),
                }
            })
            .collect()
    }
}

/// Edits from one word to another (insert, delete, change, swap two
/// neighbours), giving up past 2.
fn distance(a: &[char], b: &[char]) -> usize {
    let (n, m) = (a.len(), b.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        let mut best = usize::MAX;
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
            best = best.min(v);
        }
        if best > 2 {
            return 3;
        }
    }
    d[n][m]
}

/// Word lists this machine is likely to have.
fn sources() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> =
        ["/usr/share/dict/words", "/usr/share/dict/american-english", "/usr/share/dict/british-english", "/usr/share/dict/web2"]
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
    // Hunspell and myspell ship `.dic` files: words with affix codes.
    for dir in ["/usr/share/hunspell", "/usr/share/myspell/dicts", "/usr/share/myspell"] {
        if let Ok(entries) = std::fs::read_dir(dir) {
            found.extend(entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "dic")));
        }
    }
    found
}

/// The words in one list: plain lines, or a hunspell `.dic` whose first
/// line is a count and whose entries carry affix codes after a slash.
fn words_from(path: &std::path::Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let dic = path.extension().is_some_and(|e| e == "dic");
    text.lines()
        .skip(usize::from(dic))
        .map(|line| line.split('/').next().unwrap_or(line).trim())
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-'))
        .map(str::to_lowercase)
        .collect()
}

/// Where Add to Dictionary keeps its words.
fn additions_path() -> Option<PathBuf> {
    crate::settings::config_root().map(|root| root.join("dictionary-added.txt"))
}

/// The words of a cell's text to check, with where each starts (in bytes).
/// Words in capitals, words with digits and web or mail addresses are left
/// alone, as Excel's defaults leave them.
pub fn words_in(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    for token in text.split_whitespace() {
        let at = token.as_ptr() as usize - text.as_ptr() as usize;
        if token.contains(['@', '/', ':']) || token.trim_end_matches(['.', ',', ';', '!', '?']).contains('.') || token.chars().any(|c| c.is_ascii_digit()) {
            continue;
        }
        for (off, word) in split_words(token) {
            let letters = || word.chars().filter(|c| c.is_alphabetic());
            if letters().count() < 2 || letters().all(char::is_uppercase) {
                continue;
            }
            out.push((at + off, word));
        }
    }
    out
}

/// Runs of letters and inner apostrophes in a token.
fn split_words(token: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    let chars: Vec<(usize, char)> = token.char_indices().collect();
    for (k, &(i, c)) in chars.iter().enumerate() {
        let inner_apostrophe = c == '\'' && start.is_some() && chars.get(k + 1).is_some_and(|(_, n)| n.is_alphabetic());
        if c.is_alphabetic() || inner_apostrophe {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            out.push((s, &token[s..i]));
        }
    }
    if let Some(s) = start {
        out.push((s, &token[s..]));
    }
    out
}

/// The text cells spelling visits, in order: the selection when it is more
/// than one cell, else the sheet from the active cell on, and round to the
/// cells before it. Formulas are not checked, as in Excel.
pub fn spelling_cells(s: &AppState, sheet: usize) -> Vec<CellRef> {
    let current = s.selection.current();
    let whole = current.rows() == 1 && current.cols() == 1;
    let area = if whole { s.book.sheet(sheet).used_range() } else { Some(current) };
    let Some(area) = area else { return Vec::new() };
    let mut cells: Vec<CellRef> = s
        .book
        .sheet(sheet)
        .cells_in(area)
        .filter(|(_, cell)| cell.formula.is_none() && matches!(cell.value, Value::Text(_)))
        .map(|(c, _)| c)
        .collect();
    cells.sort_by_key(|c| (c.row, c.col));
    if whole {
        let active = s.active();
        let at = cells.iter().position(|c| (c.row, c.col) >= (active.row, active.col)).unwrap_or(0);
        cells.rotate_left(at);
    }
    cells
}

// ------------------------------------------- statistics and accessibility

/// What Workbook Statistics counts, for one sheet or the whole workbook.
#[derive(Default, Clone, Copy)]
struct Count {
    data: usize,
    formulas: usize,
    tables: usize,
    pivots: usize,
    charts: usize,
    notes: usize,
    comments: usize,
}

impl Count {
    fn of(book: &Book, sheet: usize) -> Count {
        let s = book.sheet(sheet);
        let mut n = Count {
            tables: s.tables.tables.len(),
            pivots: s.pivots.tables.len(),
            charts: s.drawings.charts.len(),
            notes: s.notes.notes.len(),
            comments: s.notes.threads.len(),
            ..Count::default()
        };
        if let Some(used) = s.used_range() {
            for (_, cell) in s.cells_in(used) {
                n.formulas += usize::from(cell.formula.is_some());
                n.data += usize::from(cell.formula.is_some() || !matches!(cell.value, Value::Empty));
            }
        }
        n
    }

    fn plus(self, b: Count) -> Count {
        Count {
            data: self.data + b.data,
            formulas: self.formulas + b.formulas,
            tables: self.tables + b.tables,
            pivots: self.pivots + b.pivots,
            charts: self.charts + b.charts,
            notes: self.notes + b.notes,
            comments: self.comments + b.comments,
        }
    }
}

/// Workbook Statistics: label, the current sheet's figure, the workbook's,
/// as Excel lists them.
pub fn statistics(book: &Book, sheet: usize) -> Vec<(&'static str, String, String)> {
    let here = Count::of(book, sheet);
    let all = (0..book.sheets().len()).map(|i| Count::of(book, i)).fold(Count::default(), Count::plus);
    let end = book.sheet(sheet).used_range().map_or("A1".to_string(), |r| r.end.a1());
    let row = |label: &'static str, f: fn(&Count) -> usize| (label, f(&here).to_string(), f(&all).to_string());
    vec![
        ("End of sheet", end, String::new()),
        ("Sheets", String::new(), book.sheets().len().to_string()),
        row("Cells with data", |c| c.data),
        row("Tables", |c| c.tables),
        row("PivotTables", |c| c.pivots),
        row("Formulas", |c| c.formulas),
        row("Charts", |c| c.charts),
        row("Comments", |c| c.comments),
        row("Notes", |c| c.notes),
    ]
}

/// One finding of Check Accessibility: how serious, what, where.
pub struct Finding {
    pub severity: &'static str,
    pub issue: &'static str,
    pub sheet: usize,
    pub at: Option<CellRef>,
    pub detail: String,
}

/// What Excel's checker would point out among what this workbook models:
/// charts without alternative text, tables without a header row, merged
/// cells, and sheets still called "Sheet1".
pub fn accessibility(book: &Book) -> Vec<Finding> {
    let mut out = Vec::new();
    for (i, s) in book.sheets().iter().enumerate() {
        for chart in &s.drawings.charts {
            // The chart model has no alternative text yet (a WP3 hook), so
            // every chart lacks it.
            out.push(Finding { severity: "Error", issue: "Missing alternative text", sheet: i, at: None, detail: chart.name.clone() });
        }
        for t in s.tables.tables.iter().filter(|t| !t.header_row) {
            out.push(Finding { severity: "Error", issue: "No header row", sheet: i, at: Some(t.range.start), detail: t.name.clone() });
        }
        for m in &s.merges {
            out.push(Finding { severity: "Warning", issue: "Merged cells", sheet: i, at: Some(m.start), detail: m.a1() });
        }
        if default_sheet_name(&s.name) {
            out.push(Finding { severity: "Tip", issue: "Default sheet name", sheet: i, at: None, detail: s.name.clone() });
        }
    }
    out
}

/// "Sheet" and a number, as new sheets are called.
fn default_sheet_name(name: &str) -> bool {
    name.strip_prefix("Sheet").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The ranges of Allow Edit Ranges' "Refers to cells", "A1:B3,D4", with an
/// `=`, dollar signs and sheet names allowed and ignored.
pub fn parse_ranges(text: &str) -> Option<Vec<Range>> {
    let text = text.trim().trim_start_matches('=');
    let ranges: Option<Vec<Range>> = text
        .split([',', ' ', ';'])
        .filter(|p| !p.trim().is_empty())
        .map(|p| {
            let p = p.trim().replace('$', "");
            Range::parse(p.rsplit_once('!').map_or(p.as_str(), |(_, r)| r))
        })
        .collect();
    ranges.filter(|r| !r.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_skip_capitals_numbers_and_addresses() {
        let words: Vec<&str> =
            words_in("Teh quick NASA it's x2 www.example.com mail@x.org fox,jumped end.").into_iter().map(|(_, w)| w).collect();
        assert_eq!(words, vec!["Teh", "quick", "it's", "fox", "jumped", "end"]);
        let text = "  hello  wrold";
        let (at, w) = words_in(text)[1];
        assert_eq!(&text[at..at + w.len()], "wrold");
    }

    #[test]
    fn dictionary_checks_and_suggests() {
        let d = Dictionary::from_words(["the", "quick", "brown", "world", "word", "dog"].map(String::from));
        assert!(d.contains("The") && d.contains("dog's") && !d.contains("teh"));
        assert_eq!(d.suggest("Teh", 3), vec!["The"]);
        assert_eq!(d.suggest("wrold", 2)[0], "world");
        assert!(d.suggest("zzzzzzzz", 3).is_empty());
    }

    #[test]
    fn default_sheet_names_and_ranges() {
        assert!(default_sheet_name("Sheet12") && !default_sheet_name("Sheet") && !default_sheet_name("Budget"));
        assert_eq!(parse_ranges("=Sheet1!$A$1:$B$2, D4"), Some(vec![Range::parse("A1:B2").expect("range"), Range::parse("D4").expect("range")]));
        assert_eq!(parse_ranges("nonsense!"), None);
    }

    #[test]
    fn accessibility_and_statistics() {
        let mut b = Book::new();
        b.merge(0, Range::parse("A1:B1").expect("range"));
        b.set_input(0, CellRef::new(2, 0), "=1+2").expect("types");
        let found = accessibility(&b);
        assert!(found.iter().any(|f| f.issue == "Merged cells"));
        assert!(found.iter().any(|f| f.issue == "Default sheet name"));
        let stats = statistics(&b, 0);
        assert_eq!(stats[1].2, "1");
        assert_eq!((stats[5].1.as_str(), stats[5].2.as_str()), ("1", "1"));
    }
}
