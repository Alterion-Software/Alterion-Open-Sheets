//! Application state and every command the ribbon can fire.
//!
//! One `Entity<AppState>` is created at the root and handed to every view.
//! Mutations go through methods here rather than being written inline in the
//! views, so the undo history and the unsaved changes flag can never be
//! forgotten. The workbook itself, its formulas and its history are
//! `aos_core::Book`; what lives here is everything around it: which cell is
//! selected, which page of the backstage is open, who is signed in.

use aos_core::protect::Act;
use std::path::PathBuf;

use aos_core::{Book, CellRef, Clear, FileFormat, HAlign, Range, Style, VAlign};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RibbonTab {
    Home,
    Insert,
    PageLayout,
    Formulas,
    Data,
    Review,
    View,
    Help,
}

impl RibbonTab {
    /// Every tab, in Excel's order.
    pub const ORDER: [RibbonTab; 8] = [
        RibbonTab::Home,
        RibbonTab::Insert,
        RibbonTab::PageLayout,
        RibbonTab::Formulas,
        RibbonTab::Data,
        RibbonTab::Review,
        RibbonTab::View,
        RibbonTab::Help,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RibbonTab::Home => "Home",
            RibbonTab::Insert => "Insert",
            RibbonTab::PageLayout => "Page Layout",
            RibbonTab::Formulas => "Formulas",
            RibbonTab::Data => "Data",
            RibbonTab::Review => "Review",
            RibbonTab::View => "View",
            RibbonTab::Help => "Help",
        }
    }

    /// Whether the tab has anything on it yet. Page Layout belongs to WP8 and
    /// Review to WP9; each shows once its package says it is ready, because a
    /// tab of commands that do nothing reads as broken.
    pub fn ready(self) -> bool {
        match self {
            RibbonTab::PageLayout => crate::pagelayout::READY,
            RibbonTab::Review => crate::review::READY,
            _ => true,
        }
    }

    /// The tabs the strip shows.
    pub fn shown() -> &'static [RibbonTab] {
        static SHOWN: std::sync::OnceLock<Vec<RibbonTab>> = std::sync::OnceLock::new();
        SHOWN.get_or_init(|| RibbonTab::ORDER.into_iter().filter(|tab| tab.ready()).collect())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackstagePage {
    Home,
    Info,
    New,
    Open,
    Save,
    SaveAs,
    Print,
    Export,
    Account,
    About,
    Options,
}

impl BackstagePage {
    pub fn label(self) -> &'static str {
        match self {
            BackstagePage::Home => "Home",
            BackstagePage::Info => "Info",
            BackstagePage::New => "New",
            BackstagePage::Open => "Open",
            BackstagePage::Save => "Save",
            BackstagePage::SaveAs => "Save As",
            BackstagePage::Print => "Print",
            BackstagePage::Export => "Export",
            BackstagePage::Account => "Account",
            BackstagePage::About => "About",
            BackstagePage::Options => "Options",
        }
    }

    /// The glyph shown beside the entry in the File menu.
    pub fn glyph(self) -> &'static str {
        match self {
            BackstagePage::Home => "home",
            BackstagePage::Info => "info-circle",
            BackstagePage::New => "file-new",
            BackstagePage::Open => "folder-open",
            BackstagePage::Save => "save-mono",
            BackstagePage::SaveAs => "save-as",
            BackstagePage::Print => "printer",
            BackstagePage::Export => "file-output",
            BackstagePage::Account => "account",
            BackstagePage::About => "badge-info",
            BackstagePage::Options => "settings",
        }
    }
}

/// Categories down the left of the Options page, as Excel groups them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionsPage {
    General,
    Display,
    Advanced,
    Account,
    Keyboard,
}

impl OptionsPage {
    pub const ORDER: [OptionsPage; 5] = [
        OptionsPage::General,
        OptionsPage::Display,
        OptionsPage::Advanced,
        OptionsPage::Account,
        OptionsPage::Keyboard,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OptionsPage::General => "General",
            OptionsPage::Display => "Display",
            OptionsPage::Advanced => "Advanced",
            OptionsPage::Account => "Alterion Account",
            OptionsPage::Keyboard => "Keyboard",
        }
    }
}

/// Writing the workbook's state from outside a view of it.
///
/// `update` followed by `notify`, because every write to the state is
/// something the window has to redraw for, and a write that forgets the
/// notify is a change nobody sees until something else happens to redraw.
pub trait Edit {
    fn edit<R>(&self, cx: &mut gpui::App, f: impl FnOnce(&mut AppState) -> R) -> R;
}

impl Edit for gpui::Entity<AppState> {
    fn edit<R>(&self, cx: &mut gpui::App, f: impl FnOnce(&mut AppState) -> R) -> R {
        self.update(cx, |state, cx| {
            let out = f(state);
            cx.notify();
            out
        })
    }
}

/// An open right-click menu and the window position it was opened at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ContextMenu {
    /// On a cell or a selection.
    Cells { x: f64, y: f64 },
    /// On a column letter.
    Columns { x: f64, y: f64 },
    /// On a row number.
    Rows { x: f64, y: f64 },
    /// On a sheet's tab.
    SheetTab { x: f64, y: f64, sheet: usize },
}

impl ContextMenu {
    pub fn position(&self) -> (f64, f64) {
        match *self {
            ContextMenu::Cells { x, y }
            | ContextMenu::Columns { x, y }
            | ContextMenu::Rows { x, y }
            | ContextMenu::SheetTab { x, y, .. } => (x, y),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    /// Asks what to do about unsaved work before something discards it.
    UnsavedChanges(PendingAction),
    /// Offers back work left behind by a session that never finished.
    Recover(crate::recovery::Recovered),
    /// A newer release, what this copy may do about it, and how to get it
    /// where it may not.
    UpdateAvailable,
    /// Saving would write over a file that is already there. Carrying the
    /// path rather than reading it back from the pane, because the pane can
    /// be typed into while the question is on screen.
    ConfirmOverwrite {
        path: PathBuf,
        /// The name that would be used instead, worked out once so the button
        /// can say it rather than promising something vague.
        beside: PathBuf,
    },
    /// Find, or Find and Replace when `replace` is set.
    Find { replace: bool },
    /// Go to a reference or a name.
    GoTo,
    /// Pick a function and put it in the active cell.
    InsertFunction,
    /// Give the selection a name.
    DefineName,
    /// Rename one sheet.
    RenameSheet(usize),
    /// Set the width of the selected columns.
    ColumnWidth,
    /// Set the height of the selected rows.
    RowHeight,
    /// A dialog that lives in its own file under `dialogs/`, found by the
    /// key that file registers; `arg` is the file's own to interpret (which
    /// of its dialogs, which chart). See `dialogs::Panel`.
    Panel { key: &'static str, arg: usize },
    Message { title: String, body: String },
}

/// What each Excel parity work package keeps between frames, each type in
/// the package's own file. Cleared when another workbook is opened.
#[derive(Default)]
pub struct Features {
    /// The open filter drop-down (WP2).
    pub filter: crate::filter::Ui,
    /// The selected chart, and a chart being moved (WP3).
    pub chart: crate::chart::Ui,
    /// The PivotTable Fields pane (WP4).
    pub pivot: crate::pivotpane::Ui,
    /// The note under the pointer (WP7).
    pub notes: crate::notes::Ui,
    /// Page Break Preview and the page layout view (WP8).
    pub pagelayout: crate::pagelayout::Ui,
    /// The function list under the cell being typed in (WP10).
    pub autocomplete: crate::autocomplete::Ui,
    /// Trace arrows and the Evaluate Formula steps (WP10).
    pub audit: crate::audit::Ui,
    /// Format Painter, when it is armed (WP12).
    pub clipboard: crate::clipboard::Ui,
}

/// What the user was doing when unsaved work got in the way.
///
/// Held so the answer to "save first?" can be acted on and then the original
/// action carried out, rather than the user having to ask for it twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAction {
    /// Quit the application.
    Quit,
    /// Close the workbook and start an empty one.
    CloseWorkbook,
    /// Start a new workbook from a template, or blank when the id is empty.
    NewFromTemplate(String),
    /// Open a file from disk.
    Open(PathBuf),
}

impl PendingAction {
    /// What the buttons should say this will discard.
    pub fn describe(&self) -> &'static str {
        match self {
            PendingAction::Quit => "closing",
            PendingAction::CloseWorkbook => "closing this workbook",
            PendingAction::NewFromTemplate(_) => "starting a new workbook",
            PendingAction::Open(_) => "opening another workbook",
        }
    }
}

/// The zoom steps the status bar and the View tab move between, in percent.
pub const ZOOM_STEPS: [u16; 10] = [25, 50, 75, 90, 100, 110, 125, 150, 200, 300];

/// What the network is doing, if anything.
///
/// A sign in waits on a person in a browser, which can be minutes. Anything
/// that long has to say what it is waiting for, or it gets pressed again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Working {
    SigningIn,
    SigningOut,
    ReadingAccount,
}

impl Working {
    /// What to show while it runs.
    pub fn waiting(self) -> &'static str {
        match self {
            Working::SigningIn => {
                "Your browser has opened. This window is waiting for you to finish signing in there."
            }
            Working::SigningOut => "Signing out...",
            Working::ReadingAccount => "Reading your account details again...",
        }
    }
}

/// Which machine a session is bound to, in a form worth showing.
///
/// Enough of the fingerprint to tell one of your machines from another, and no
/// more: the whole value identifies a machine and has no business being copied
/// about. A session is sealed to it, so a stolen file is no use elsewhere.
fn describe_device() -> Option<String> {
    let components = crate::cloud::device::components().ok()?;
    let fingerprint = components.fingerprint_hex();
    let short: String = fingerprint.chars().take(8).collect();
    Some(format!("{} ({short})", components.platform))
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecentEntry {
    pub name: String,
    pub path: PathBuf,
}

/// Whether a file browser should offer this file.
///
/// One answer for every browser, so a file the application can read is never
/// hidden by one of them. `saving` narrows it to what Save As can write.
pub fn offered_in_browser(path: &std::path::Path, saving: bool) -> bool {
    match FileFormat::from_path(path) {
        Some(format) => !saving || format.can_write(),
        None => false,
    }
}

/// The places a browser can start from when there is nowhere above the
/// current folder.
///
/// On Windows the parent of `C:\` is nothing, so walking up from a folder
/// strands you on whichever drive you began on: a workbook on `D:` or a
/// network share simply cannot be reached. Every other platform has one root
/// that contains everything, so this is empty there and the Up button alone
/// is enough.
pub fn browser_roots() -> Vec<(String, std::path::PathBuf)> {
    #[cfg(windows)]
    {
        // Probing letters is how this is done without pulling in a Windows
        // API crate for one list; a drive that is not there simply fails.
        (b'A'..=b'Z')
            .map(|letter| format!("{}:\\", letter as char))
            .filter(|root| std::path::Path::new(root).exists())
            .map(|root| (root.clone(), std::path::PathBuf::from(root)))
            .collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// How stale the account details may get before something worth a request has
/// happened.
pub const ACCOUNT_RECHECK: std::time::Duration = std::time::Duration::from_secs(20);

/// What is selected: one or more ranges, and the cell typing goes into.
///
/// The last range is the one the keyboard extends; the others are the ones
/// added with Ctrl. The anchor is the corner the last range grows from, which
/// is not always the active cell once Enter has moved through a range.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub ranges: Vec<Range>,
    pub active: CellRef,
    pub anchor: CellRef,
}

impl Selection {
    pub fn at(cell: CellRef) -> Self {
        Self { ranges: vec![Range::cell(cell)], active: cell, anchor: cell }
    }

    /// The range the keyboard and the ribbon act on first.
    pub fn current(&self) -> Range {
        self.ranges.last().copied().unwrap_or_else(|| Range::cell(self.active))
    }

    pub fn contains(&self, cell: CellRef) -> bool {
        self.ranges.iter().any(|r| r.contains(cell))
    }
}

/// A cell being edited.
///
/// The text itself lives in the two text inputs (the one over the cell and the
/// one in the formula bar), which `editing.rs` keeps in step. This is what
/// the rest of the application needs to know about the edit.
#[derive(Debug, Clone, PartialEq)]
pub struct Editing {
    pub sheet: usize,
    pub cell: CellRef,
    /// Started by typing over the cell, so the arrow keys commit and move as
    /// they do in Excel's Enter mode. F2 and a click in the formula bar edit
    /// the text instead, and there the arrows move the caret.
    pub enter_mode: bool,
    /// Where the reference last put in by clicking a cell sits in the text,
    /// so a second click replaces it rather than adding another.
    pub point: Option<std::ops::Range<usize>>,
}

/// Where Enter, Tab and the arrows send the selection after a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Stay,
    Down,
    Up,
    Right,
    Left,
}

/// The borders Format Cells sets: each edge given is drawn on that edge of
/// every selected range (the inside ones between its cells); None leaves
/// the edge as it is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BorderEdits {
    pub top: Option<aos_core::Border>,
    pub bottom: Option<aos_core::Border>,
    pub left: Option<aos_core::Border>,
    pub right: Option<aos_core::Border>,
    pub inside_h: Option<aos_core::Border>,
    pub inside_v: Option<aos_core::Border>,
}

/// A border preset from the Home tab's Borders menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderPreset {
    None,
    All,
    Outside,
    Bottom,
    Top,
    Left,
    Right,
    ThickBox,
}

pub struct AppState {
    // ---- the workbook --------------------------------------------------
    pub book: Book,
    /// Where the workbook lives, once it has been opened from or saved to a
    /// file.
    pub path: Option<PathBuf>,
    /// What the book's generation was when it last matched its file, which is
    /// what "unsaved changes" is measured against. A counter rather than a
    /// flag, so undoing back to the saved state reads as saved again.
    saved_generation: u64,
    /// The sheet on screen.
    pub sheet: usize,
    pub selection: Selection,
    pub editing: Option<Editing>,
    /// What Copy or Cut last took, with formulas and formats, so a paste
    /// inside this application keeps them. The system clipboard carries the
    /// text, for every other program.
    pub clip: Option<aos_core::Clip>,
    /// The range Cut marked, which moves on the next paste.
    pub cut: Option<(usize, Range)>,
    /// The range Copy or Cut marked, drawn with a dashed outline until the
    /// next edit, as Excel's marching ants are.
    pub marquee: Option<(usize, Range)>,
    /// Zoom, in percent.
    pub zoom: u16,
    /// The size of the cell area at the last paint, in screen pixels, for
    /// Zoom to Selection.
    pub view_size: std::cell::Cell<(f32, f32)>,
    /// Formulas shown in the cells instead of their results.
    pub show_formulas: bool,
    /// What the status bar says.
    pub status: String,
    /// The work packages' own state, one field each.
    pub features: Features,

    // ---- the window around it ------------------------------------------
    pub after_save: Option<PendingAction>,
    pub quit_requested: bool,
    pub tab: RibbonTab,
    pub backstage: Option<BackstagePage>,
    pub dialog: Option<Dialog>,
    pub context_menu: Option<ContextMenu>,
    /// A confirmation shown on the current Backstage page.
    pub backstage_message: Option<String>,
    pub ribbon_collapsed: bool,
    pub options_page: OptionsPage,
    /// The start-up splash, dismissed once the first frame is drawn.
    pub splash: bool,
    pub recent: Vec<RecentEntry>,
    pub greetings: Vec<crate::welcome::Greeting>,

    // ---- preferences -----------------------------------------------------
    pub user_name: String,
    pub user_initials: String,
    pub company: String,
    pub theme: crate::theme::ThemeChoice,
    pub show_formula_bar: bool,
    pub show_headings: bool,
    pub enter_moves: crate::settings::EnterMoves,
    pub keys: crate::keymap::Keymap,
    pub idp_issuer: String,
    pub idp_client_id: String,
    pub idp_account_url: String,
    pub sign_in: bool,
    pub licence_acknowledged: String,
    pub licence_acknowledged_at: String,
    pub last_version: String,
    pub patch_notes: bool,
    pub support_page: bool,
    pub update_check: bool,
    /// The one version that has been skipped, if any.
    pub skip_version: String,
    /// The font families picked lately, the latest first, for the font list's
    /// Recently Used section. A preference, so it is kept in the settings.
    pub recent_fonts: Vec<String>,

    // ---- updates ---------------------------------------------------------
    /// A newer release, once one has been found.
    pub update_found: Option<alterion_shell::updates::Found>,
    /// The last thing the updater had to say, for the page that asked. Never
    /// raised on its own: failing to reach a release host is not news.
    pub update_message: Option<String>,
    /// Whether the updater is doing something at this moment.
    pub updating: bool,
    /// An installer that has been fetched and checked, waiting to be run.
    pub update_ready: Option<alterion_shell::updates::Installed>,

    // ---- the account -----------------------------------------------------
    /// Whoever is signed in.
    ///
    /// Taken out of here while a worker is using it and put back when it comes
    /// home. There is deliberately no way to copy one: the server spends a
    /// refresh token the moment it is used and treats a second use of the same
    /// one as theft.
    pub session: Option<crate::cloud::Session>,
    /// Who that is, kept beside the session so the page can still say who is
    /// signed in while a worker has it.
    pub account: Option<crate::cloud::Account>,
    /// The machine this session is bound to.
    pub device: Option<String>,
    pub working: Option<Working>,
    /// The last thing the account machinery had to say.
    pub cloud_message: Option<String>,
    /// Whether somebody has been sent to the provider's account page, so the
    /// details are read again when this window gets the focus back.
    pub account_page_opened: bool,
    pub account_checked_at: Option<std::time::Instant>,
}

impl AppState {
    pub fn new() -> Self {
        let book = Book::new();
        let saved_generation = book.generation();
        Self {
            book,
            path: None,
            saved_generation,
            sheet: 0,
            selection: Selection::at(CellRef::new(0, 0)),
            editing: None,
            clip: None,
            cut: None,
            marquee: None,
            zoom: 100,
            view_size: std::cell::Cell::new((800.0, 500.0)),
            show_formulas: false,
            status: "Ready".into(),
            features: Features::default(),
            after_save: None,
            quit_requested: false,
            tab: RibbonTab::Home,
            backstage: Some(BackstagePage::Home),
            dialog: None,
            context_menu: None,
            backstage_message: None,
            ribbon_collapsed: false,
            options_page: OptionsPage::General,
            splash: true,
            recent: load_recent(),
            greetings: Vec::new(),
            user_name: String::new(),
            user_initials: String::new(),
            company: String::new(),
            theme: crate::theme::ThemeChoice::default(),
            show_formula_bar: true,
            show_headings: true,
            enter_moves: crate::settings::EnterMoves::Down,
            keys: crate::keymap::Keymap::default(),
            idp_issuer: String::new(),
            idp_client_id: String::new(),
            idp_account_url: String::new(),
            sign_in: false,
            licence_acknowledged: String::new(),
            licence_acknowledged_at: String::new(),
            last_version: String::new(),
            patch_notes: true,
            support_page: true,
            update_check: true,
            skip_version: String::new(),
            recent_fonts: Vec::new(),
            update_found: None,
            update_message: None,
            updating: false,
            update_ready: None,
            session: None,
            account: None,
            device: None,
            working: None,
            cloud_message: None,
            account_page_opened: false,
            account_checked_at: None,
        }
    }

    // ---- the workbook as a file ---------------------------------------------

    /// Whether the workbook differs from its file.
    pub fn dirty(&self) -> bool {
        self.book.generation() != self.saved_generation
    }

    /// The workbook's name, starred while it has unsaved changes.
    pub fn title(&self) -> String {
        format!("{}{}", self.name(), if self.dirty() { "*" } else { "" })
    }

    /// The workbook's name without the star.
    pub fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| UNTITLED.to_string())
    }

    /// Put a fresh book in place of the old one, and everything that pointed
    /// into the old one back to the start.
    fn replace_book(&mut self, book: Book, path: Option<PathBuf>) {
        self.book = book;
        self.saved_generation = self.book.generation();
        self.path = path;
        self.sheet = 0;
        self.selection = Selection::at(CellRef::new(0, 0));
        self.editing = None;
        self.cut = None;
        self.marquee = None;
        self.backstage = None;
        self.dialog = None;
        self.context_menu = None;
        self.features = Features::default();
    }

    /// Start a new, empty workbook. Asking about unsaved changes happens before
    /// this is reached, through `guard`.
    pub fn new_workbook(&mut self) {
        self.replace_book(Book::new(), None);
        self.note("New workbook");
    }

    /// Start a new workbook from one of the templates.
    pub fn new_from_template(&mut self, id: &str) {
        match aos_core::templates::build(id) {
            Some(book) => {
                self.replace_book(book, None);
                let title = aos_core::templates::ALL
                    .iter()
                    .find(|(known, _, _)| *known == id)
                    .map(|(_, title, _)| *title)
                    .unwrap_or("template");
                self.note(format!("New workbook from the {title} template"));
            }
            None => self.new_workbook(),
        }
    }

    /// Open a workbook, choosing the reader by what the file is called.
    pub fn open_workbook(&mut self, path: PathBuf) {
        match aos_core::open(&path) {
            Ok(book) => {
                self.push_recent(&path);
                self.replace_book(book, Some(path));
                self.status = "Ready".into();
            }
            Err(why) => {
                self.status = format!("Could not open {}: {why}", path.display());
                self.backstage_message = Some(self.status.clone());
            }
        }
    }

    /// Write the workbook, choosing the writer by what it is being called.
    /// A name with no extension, or one nothing here can write, becomes `.xlsx`.
    pub fn save_workbook(&mut self, path: PathBuf) {
        let (path, format) = match FileFormat::from_path(&path).filter(|f| f.can_write()) {
            Some(format) => (path, format),
            None => (path.with_extension("xlsx"), FileFormat::Xlsx),
        };
        match aos_core::save(&self.book, &path, format, self.sheet) {
            Ok(()) => {
                self.status = format!("Saved to {}", path.display());
                self.backstage_message = Some(format!("Saved {}", path.display()));
                // Only a workbook format keeps everything; a CSV holds one
                // sheet's values, so a workbook saved as one is still unsaved
                // as a workbook. Saying it is saved would lose the rest on the
                // way out without a question.
                if matches!(format, FileFormat::Xlsx | FileFormat::Ods) {
                    self.saved_generation = self.book.generation();
                    self.push_recent(&path);
                    self.path = Some(path);
                    crate::recovery::discard();
                }
                self.backstage = None;
                if let Some(action) = self.after_save.take() {
                    self.carry_out(action);
                }
            }
            Err(why) => {
                self.status = format!("Could not save: {why}");
                self.backstage_message = Some(self.status.clone());
                self.after_save = None;
            }
        }
    }

    /// Save to the file the workbook came from. False when there is no such
    /// file yet, or it is a format that cannot hold the whole workbook, so the
    /// caller opens Save As instead.
    pub fn save(&mut self) -> bool {
        let Some(path) = self.path.clone() else {
            return false;
        };
        if !matches!(FileFormat::from_path(&path), Some(FileFormat::Xlsx | FileFormat::Ods)) {
            return false;
        }
        self.save_workbook(path);
        true
    }

    /// Write the active sheet as CSV or TSV, without changing where the
    /// workbook is saved.
    pub fn export_delimited(&mut self, path: PathBuf, tabs: bool) {
        let format = if tabs { FileFormat::Tsv } else { FileFormat::Csv };
        match aos_core::save(&self.book, &path, format, self.sheet) {
            Ok(()) => {
                self.note(format!("Exported {}", path.display()));
                self.backstage_message = Some(format!("Exported {}", path.display()));
            }
            Err(why) => {
                self.status = format!("Could not export: {why}");
                self.backstage_message = Some(self.status.clone());
            }
        }
    }

    /// Snapshot the workbook for crash recovery, if there is anything the file
    /// does not already have.
    pub fn snapshot(&self) {
        if self.dirty() {
            crate::recovery::write(&self.book, self.sheet, self.path.as_deref());
        }
    }

    /// Take back work from a session that never finished.
    ///
    /// The workbook comes back unsaved and pointed wherever it came from, so
    /// the user still decides where it lands.
    pub fn recover(&mut self, found: crate::recovery::Recovered) {
        match aos_core::open(&found.snapshot) {
            Ok(book) => {
                self.replace_book(book, found.origin.clone());
                // Unsaved, which is the whole point: these are changes the
                // file on disk does not have.
                self.saved_generation = self.book.generation().wrapping_add(1);
                self.status = match &found.origin {
                    Some(path) => format!(
                        "Recovered unsaved changes to {}. Save to keep them.",
                        path.display()
                    ),
                    None => "Recovered an unsaved workbook. Save to keep it.".into(),
                };
            }
            Err(error) => {
                self.dialog = Some(Dialog::Message { title: "Could not recover".into(), body: error });
            }
        }
        crate::recovery::clear(&found.snapshot);
    }

    /// Do something that discards the workbook, asking about unsaved work
    /// first.
    pub fn guard(&mut self, action: PendingAction) {
        if self.dirty() {
            self.dialog = Some(Dialog::UnsavedChanges(action));
        } else {
            self.carry_out(action);
        }
    }

    /// Carry out a guarded action, once unsaved work is no longer in the way.
    ///
    /// Quitting only raises a flag: closing the window needs the window, which
    /// belongs to the workspace, so that one is left for it to notice.
    pub fn carry_out(&mut self, action: PendingAction) {
        self.dialog = None;
        match action {
            PendingAction::Quit => {
                crate::recovery::discard();
                self.quit_requested = true;
            }
            PendingAction::CloseWorkbook => {
                self.new_workbook();
                self.note("Closed the workbook");
            }
            PendingAction::NewFromTemplate(id) if id.is_empty() => self.new_workbook(),
            PendingAction::NewFromTemplate(id) => self.new_from_template(&id),
            PendingAction::Open(path) => self.open_workbook(path),
        }
    }

    /// Save, so a guarded action can go ahead. A workbook that has never been
    /// saved has nowhere to go yet, so this opens Save As and remembers what to
    /// do once a name has been chosen.
    pub fn save_then(&mut self, action: PendingAction) {
        if self.save() {
            self.carry_out(action);
            return;
        }
        self.after_save = Some(action);
        self.dialog = None;
        self.backstage = Some(BackstagePage::SaveAs);
    }

    fn push_recent(&mut self, path: &std::path::Path) {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| UNTITLED.into());
        self.recent.retain(|entry| entry.path != path);
        self.recent.insert(0, RecentEntry { name, path: path.to_path_buf() });
        self.recent.truncate(12);
        save_recent(&self.recent);
    }

    pub fn note(&mut self, message: impl Into<String>) {
        self.status = message.into();
    }

    // ---- selection ------------------------------------------------------------

    pub fn active(&self) -> CellRef {
        self.selection.active
    }

    /// Every selected range, for commands that act on all of them.
    pub fn ranges(&self) -> Vec<Range> {
        self.selection.ranges.clone()
    }

    /// Something other than the selection changed what is on screen, so the
    /// copy marquee no longer means anything.
    fn touched(&mut self) {
        self.marquee = None;
        self.cut = None;
    }

    pub fn select_cell(&mut self, cell: CellRef) {
        let cell = clamp(cell);
        let range = self.merged_or_cell(cell);
        self.selection = Selection { ranges: vec![range], active: cell, anchor: cell };
    }

    /// Grow the current range from its anchor to `cell`, as Shift does.
    pub fn extend_to(&mut self, cell: CellRef) {
        let cell = clamp(cell);
        let range = self.with_merges(Range::new(self.selection.anchor, cell));
        if let Some(last) = self.selection.ranges.last_mut() {
            *last = range;
        }
    }

    /// Start another range beside the ones already selected, as Ctrl does.
    pub fn add_cell(&mut self, cell: CellRef) {
        let cell = clamp(cell);
        let range = self.merged_or_cell(cell);
        self.selection.ranges.push(range);
        self.selection.active = cell;
        self.selection.anchor = cell;
    }

    /// Whole columns, from `first` to `last`.
    pub fn select_columns(&mut self, first: u32, last: u32, add: bool) {
        let range = Range::new(CellRef::new(0, first), CellRef::new(aos_core::MAX_ROWS - 1, last));
        let active = CellRef::new(0, first.min(last));
        self.set_range(range, active, CellRef::new(0, first), add);
    }

    /// Whole rows, from `first` to `last`.
    pub fn select_rows(&mut self, first: u32, last: u32, add: bool) {
        let range = Range::new(CellRef::new(first, 0), CellRef::new(last, aos_core::MAX_COLS - 1));
        let active = CellRef::new(first.min(last), 0);
        self.set_range(range, active, CellRef::new(first, 0), add);
    }

    pub fn select_all(&mut self) {
        let range = Range::new(
            CellRef::new(0, 0),
            CellRef::new(aos_core::MAX_ROWS - 1, aos_core::MAX_COLS - 1),
        );
        self.selection = Selection { ranges: vec![range], active: CellRef::new(0, 0), anchor: CellRef::new(0, 0) };
    }

    /// Ctrl+A as Excel has it: the block of data around the active cell first,
    /// and the whole sheet when that block is already selected.
    pub fn select_region_or_all(&mut self) {
        let region = current_region(self.sheet_ref(), self.selection.active);
        if region == self.selection.current() || (region.rows() == 1 && region.cols() == 1) {
            self.select_all();
        } else {
            let active = self.selection.active;
            self.selection = Selection { ranges: vec![region], active, anchor: region.start };
        }
    }

    /// Go To Special: select the cells of the selection (the whole sheet when
    /// one cell is selected) that `kind` picks. False, with the selection
    /// left alone, when there are none.
    pub fn go_to_special(&mut self, kind: Special) -> bool {
        let sheet = self.sheet;
        let current = self.selection.current();
        let area = if current.area() > 1 {
            current
        } else {
            Range::new(CellRef::new(0, 0), CellRef::new(aos_core::MAX_ROWS - 1, aos_core::MAX_COLS - 1))
        };
        let ranges = match kind {
            Special::CurrentRegion => vec![current_region(self.sheet_ref(), self.selection.active)],
            Special::LastCell => match self.sheet_ref().used_range() {
                Some(u) => vec![Range::cell(u.end)],
                None => vec![Range::cell(CellRef::new(0, 0))],
            },
            Special::VisibleCells => {
                let s = self.sheet_ref();
                let used = s.used_range().and_then(|u| u.intersection(&area)).unwrap_or(current);
                let rows: Vec<u32> = (used.start.row..=used.end.row).filter(|r| !s.rows.is_hidden(*r)).collect();
                let cols: Vec<u32> = (used.start.col..=used.end.col).filter(|c| !s.cols.is_hidden(*c)).collect();
                if rows.len() as u64 * cols.len() as u64 > 2_000_000 {
                    vec![used]
                } else {
                    cells_to_ranges(rows.iter().flat_map(|&r| cols.iter().map(move |&c| CellRef::new(r, c))).collect())
                }
            }
            _ => cells_to_ranges(special_cells(&self.book, sheet, area, kind)),
        };
        if ranges.is_empty() {
            return false;
        }
        let active = ranges[0].start;
        self.selection = Selection { ranges, active, anchor: active };
        true
    }

    /// Select a range, with the active cell at its top left.
    pub fn select_range(&mut self, range: Range) {
        self.selection = Selection { ranges: vec![range], active: range.start, anchor: range.start };
    }

    fn set_range(&mut self, range: Range, active: CellRef, anchor: CellRef, add: bool) {
        if add {
            self.selection.ranges.push(range);
            self.selection.active = active;
            self.selection.anchor = anchor;
        } else {
            self.selection = Selection { ranges: vec![range], active, anchor };
        }
    }

    fn merged_or_cell(&self, cell: CellRef) -> Range {
        self.sheet_ref().merge_at(cell).unwrap_or_else(|| Range::cell(cell))
    }

    /// Grow a range until no merged area hangs half out of it, which is what
    /// Excel does as a selection is dragged across one.
    fn with_merges(&self, mut range: Range) -> Range {
        let merges = &self.sheet_ref().merges;
        loop {
            let mut grown = range;
            for merge in merges {
                if merge.intersects(&grown) {
                    grown = Range::new(
                        CellRef::new(grown.start.row.min(merge.start.row), grown.start.col.min(merge.start.col)),
                        CellRef::new(grown.end.row.max(merge.end.row), grown.end.col.max(merge.end.col)),
                    );
                }
            }
            if grown == range {
                return range;
            }
            range = grown;
        }
    }

    pub fn sheet_ref(&self) -> &aos_core::Sheet {
        self.book.sheet(self.sheet)
    }

    /// Step the active cell, skipping hidden rows and columns and stepping
    /// over a merged area as one cell.
    pub fn step(&mut self, dr: i32, dc: i32, extend: bool) {
        let from = if extend { self.extend_corner() } else { self.selection.active };
        let to = self.neighbour(from, dr, dc);
        if extend {
            self.extend_to(to);
        } else {
            self.select_cell(to);
        }
    }

    /// The corner of the current range the keyboard moves when extending,
    /// which is the one opposite the anchor.
    fn extend_corner(&self) -> CellRef {
        let range = self.selection.current();
        let anchor = self.selection.anchor;
        CellRef::new(
            if anchor.row == range.start.row { range.end.row } else { range.start.row },
            if anchor.col == range.start.col { range.end.col } else { range.start.col },
        )
    }

    fn neighbour(&self, from: CellRef, dr: i32, dc: i32) -> CellRef {
        let sheet = self.sheet_ref();
        // Leave a merged area from its far edge, so one press crosses it.
        let area = sheet.merge_at(from).unwrap_or_else(|| Range::cell(from));
        let mut row = i64::from(if dr > 0 { area.end.row } else if dr < 0 { area.start.row } else { from.row });
        let mut col = i64::from(if dc > 0 { area.end.col } else if dc < 0 { area.start.col } else { from.col });
        loop {
            row += i64::from(dr);
            col += i64::from(dc);
            if row < 0 || col < 0 || row >= i64::from(aos_core::MAX_ROWS) || col >= i64::from(aos_core::MAX_COLS) {
                return from;
            }
            let (r, c) = (row as u32, col as u32);
            if (dr != 0 && sheet.rows.is_hidden(r)) || (dc != 0 && sheet.cols.is_hidden(c)) {
                continue;
            }
            return CellRef::new(r, c);
        }
    }

    /// Ctrl and an arrow: to the edge of the block of data, as Excel goes.
    pub fn jump(&mut self, dr: i32, dc: i32, extend: bool) {
        let from = if extend { self.extend_corner() } else { self.selection.active };
        let to = self.sheet_ref().edge(from, dr, dc);
        if extend {
            self.extend_to(to);
        } else {
            self.select_cell(to);
        }
    }

    /// Home: the first column of the row, or the first one right of a frozen
    /// pane.
    pub fn home(&mut self, extend: bool) {
        let col = self.sheet_ref().freeze.map(|f| f.col).unwrap_or(0);
        let to = CellRef::new(self.selection.active.row, col);
        if extend { self.extend_to(to) } else { self.select_cell(to) }
    }

    /// Ctrl+Home: the top left, or the first cell outside a frozen pane.
    pub fn ctrl_home(&mut self, extend: bool) {
        let to = self.sheet_ref().freeze.unwrap_or_default();
        if extend { self.extend_to(to) } else { self.select_cell(to) }
    }

    /// Ctrl+End: the last row and the last column that hold anything.
    pub fn ctrl_end(&mut self, extend: bool) {
        let to = self.sheet_ref().used_range().map(|r| r.end).unwrap_or_default();
        if extend { self.extend_to(to) } else { self.select_cell(to) }
    }

    /// Page Up and Page Down, by however many rows the grid shows.
    pub fn page(&mut self, rows: i32, extend: bool) {
        let from = if extend { self.extend_corner() } else { self.selection.active };
        let row = (i64::from(from.row) + i64::from(rows)).clamp(0, i64::from(aos_core::MAX_ROWS - 1)) as u32;
        let to = CellRef::new(row, from.col);
        if extend { self.extend_to(to) } else { self.select_cell(to) }
    }

    /// Where Enter and Tab go after a commit. Inside a selection of more than
    /// one cell they cycle through it and leave it selected, as Excel does;
    /// otherwise they step.
    pub fn advance(&mut self, step: Step) {
        let (dr, dc) = match step {
            Step::Stay => return,
            Step::Down => (1, 0),
            Step::Up => (-1, 0),
            Step::Right => (0, 1),
            Step::Left => (0, -1),
        };
        let range = self.selection.current();
        let several = self.selection.ranges.len() == 1
            && (range.rows() > 1 || range.cols() > 1)
            && range.rows() < aos_core::MAX_ROWS
            && range.cols() < aos_core::MAX_COLS;
        if !several {
            self.step(dr, dc, false);
            return;
        }
        let active = self.selection.active;
        let (mut row, mut col) = (i64::from(active.row), i64::from(active.col));
        let (top, bottom) = (i64::from(range.start.row), i64::from(range.end.row));
        let (left, right) = (i64::from(range.start.col), i64::from(range.end.col));
        if dr != 0 {
            row += i64::from(dr);
            if row > bottom {
                row = top;
                col = if col >= right { left } else { col + 1 };
            } else if row < top {
                row = bottom;
                col = if col <= left { right } else { col - 1 };
            }
        } else {
            col += i64::from(dc);
            if col > right {
                col = left;
                row = if row >= bottom { top } else { row + 1 };
            } else if col < left {
                col = right;
                row = if row <= top { bottom } else { row - 1 };
            }
        }
        self.selection.active = CellRef::new(row as u32, col as u32);
    }

    /// Where Enter sends the selection, from the preference.
    pub fn enter_step(&self, backwards: bool) -> Step {
        use crate::settings::EnterMoves;
        match (self.enter_moves, backwards) {
            (EnterMoves::Down, false) => Step::Down,
            (EnterMoves::Down, true) => Step::Up,
            (EnterMoves::Right, false) => Step::Right,
            (EnterMoves::Right, true) => Step::Left,
            (EnterMoves::Stay, _) => Step::Stay,
        }
    }

    pub fn select_sheet(&mut self, index: usize) {
        if index < self.book.sheets().len() && index != self.sheet {
            self.sheet = index;
            self.selection = Selection::at(CellRef::new(0, 0));
            self.editing = None;
        }
    }

    // ---- editing cells --------------------------------------------------------

    /// Write what was typed into the cell being edited and step on.
    ///
    /// A formula that does not parse is refused with the reason, and the edit
    /// stays open so it can be corrected, which is what Excel does.
    pub fn commit(&mut self, text: &str, step: Step) -> bool {
        let Some(editing) = self.editing.clone() else {
            return true;
        };
        match self.book.set_input(editing.sheet, editing.cell, text) {
            Ok(()) => {
                self.editing = None;
                self.touched();
                if editing.sheet == self.sheet {
                    self.advance(step);
                }
                true
            }
            Err(why) => {
                self.dialog = Some(Dialog::Message { title: "There's a problem with this formula".into(), body: why });
                false
            }
        }
    }

    /// Write the same text into every cell of the current range, as Ctrl+Enter
    /// does, with relative references moving with each cell.
    pub fn commit_everywhere(&mut self, text: &str) -> bool {
        let Some(editing) = self.editing.clone() else {
            return true;
        };
        let range = self.selection.current();
        if let Err(why) = self.book.set_input(editing.sheet, range.start, text) {
            self.dialog = Some(Dialog::Message { title: "There's a problem with this formula".into(), body: why });
            return false;
        }
        if range.rows() > 1 || range.cols() > 1 {
            self.book.fill(editing.sheet, Range::cell(range.start), range);
        }
        self.editing = None;
        self.touched();
        true
    }

    /// Make any change to the workbook as one undo step, however many edits
    /// `f` makes, and drop the copy marquee as every edit does. This is the
    /// one way a work package edits the workbook from the interface:
    ///
    /// ```text
    /// shared.state.edit(cx, |s| s.apply(|book| book.edit_meta(sheet, |m| m.tables.tables.push(t))))
    /// ```
    pub fn apply<R>(&mut self, f: impl FnOnce(&mut Book) -> R) -> R {
        let out = self.book.transaction(f);
        self.touched();
        out
    }

    /// Whether a protected sheet (or workbook structure) allows `act`. When
    /// it does not, Excel's message says why and nothing changes.
    pub fn allowed(&mut self, act: aos_core::protect::Act) -> bool {
        match aos_core::protect::check(&self.book, self.sheet, act) {
            Ok(()) => true,
            Err(why) => {
                self.dialog = Some(Dialog::Message { title: aos_core::APP_NAME.into(), body: why });
                false
            }
        }
    }

    /// Clear what is selected, as Delete does with `Clear::Contents`.
    pub fn clear(&mut self, what: Clear) {
        let (sheet, ranges) = (self.sheet, self.ranges());
        let act = if matches!(what, Clear::Formats) { Act::Format } else { Act::Contents(&ranges) };
        if !self.allowed(act) {
            return;
        }
        self.apply(|book| book.clear(sheet, &ranges, what));
    }

    pub fn undo(&mut self) {
        if self.book.undo() {
            self.touched();
            self.keep_sheet_in_range();
            self.note("Undone");
        }
    }

    pub fn redo(&mut self) {
        if self.book.redo() {
            self.touched();
            self.keep_sheet_in_range();
            self.note("Redone");
        }
    }

    /// Undoing an added sheet can take away the one on screen.
    fn keep_sheet_in_range(&mut self) {
        let count = self.book.sheets().len();
        if self.sheet >= count {
            self.sheet = count - 1;
            self.selection = Selection::at(CellRef::new(0, 0));
        }
    }

    // ---- formatting -----------------------------------------------------------

    /// The style of the active cell, which is what the ribbon's toggles show.
    pub fn active_style(&self) -> &Style {
        self.book.style_at(self.sheet, self.selection.active)
    }

    /// Change the style of everything selected.
    pub fn restyle(&mut self, change: impl Fn(&mut Style)) {
        if !self.allowed(Act::Format) {
            return;
        }
        let ranges = self.ranges();
        self.book.apply_style(self.sheet, &ranges, &change);
    }

    pub fn toggle_bold(&mut self) {
        let on = !self.active_style().bold;
        self.restyle(|s| s.bold = on);
    }

    pub fn toggle_italic(&mut self) {
        let on = !self.active_style().italic;
        self.restyle(|s| s.italic = on);
    }

    pub fn toggle_underline(&mut self) {
        let on = !self.active_style().underline;
        self.restyle(|s| s.underline = on);
    }

    pub fn toggle_strike(&mut self) {
        let on = !self.active_style().strike;
        self.restyle(|s| s.strike = on);
    }

    pub fn toggle_wrap(&mut self) {
        let on = !self.active_style().wrap;
        self.restyle(|s| s.wrap = on);
    }

    /// Align left, centre or right; pressing the one already on puts the
    /// cell back to General, as Excel's buttons do.
    pub fn align(&mut self, how: HAlign) {
        let to = if self.active_style().h_align == how { HAlign::General } else { how };
        self.restyle(|s| s.h_align = to);
    }

    pub fn valign(&mut self, how: VAlign) {
        self.restyle(|s| s.v_align = how);
    }

    pub fn indent(&mut self, by: i32) {
        let now = i32::from(self.active_style().indent);
        let to = (now + by).clamp(0, 15) as u8;
        self.restyle(|s| {
            s.indent = to;
            if to > 0 && matches!(s.h_align, HAlign::General | HAlign::Center | HAlign::Fill) {
                s.h_align = HAlign::Left;
            }
        });
    }

    /// Put a family at the front of the font list's Recently Used section,
    /// and keep it for next time.
    pub fn remember_font(&mut self, family: &str) {
        crate::fontlist::remember(&mut self.recent_fonts, family);
        self.settings().save();
    }

    pub fn set_font(&mut self, family: &str) {
        let family = family.trim().to_string();
        if family.is_empty() {
            return;
        }
        self.restyle(|s| s.font = Some(family.clone()));
    }

    pub fn set_size(&mut self, points: f32) {
        if !(1.0..=409.0).contains(&points) {
            return;
        }
        self.restyle(|s| s.size = Some(points));
    }

    /// One step up or down the ribbon's size list.
    pub fn step_size(&mut self, by: i32) {
        let now = self.active_style().size.unwrap_or(DEFAULT_POINTS);
        let sizes: Vec<f32> = crate::ribbon::FONT_SIZES.iter().filter_map(|s| s.parse().ok()).collect();
        let to = if by > 0 {
            sizes.iter().copied().find(|s| *s > now).unwrap_or(now)
        } else {
            sizes.iter().rev().copied().find(|s| *s < now).unwrap_or(now)
        };
        self.set_size(to);
    }

    pub fn set_text_colour(&mut self, colour: Option<u32>) {
        self.restyle(|s| s.color = colour);
    }

    pub fn set_fill(&mut self, colour: Option<u32>) {
        self.restyle(|s| s.fill = colour);
    }

    pub fn set_number_format(&mut self, code: &str) {
        let code = code.to_string();
        self.restyle(|s| s.num_fmt = code.clone());
    }

    /// Add or take away a decimal place on the active cell's format, applied
    /// to the whole selection.
    pub fn step_decimals(&mut self, by: i32) {
        let now = self.active_style().num_fmt.clone();
        let value = self.book.value(self.sheet, self.selection.active).clone();
        let code = step_decimals(&now, by, &value);
        self.set_number_format(&code);
    }

    /// Format Cells' OK: `change` on every selected cell and the borders it
    /// asks for, as one undo step.
    pub fn format_cells(&mut self, change: &dyn Fn(&mut Style), edges: Option<BorderEdits>) {
        if !self.allowed(Act::Format) {
            return;
        }
        let ranges = self.ranges();
        let sheet = self.sheet;
        self.book.transaction(|b| {
            b.apply_style(sheet, &ranges, change);
            let Some(e) = edges else { return };
            for r in &ranges {
                let (r0, c0, r1, c1) = (r.start.row, r.start.col, r.end.row, r.end.col);
                let span = |a: u32, b: u32, c: u32, d: u32| Range::new(CellRef::new(a, b), CellRef::new(c, d));
                if let Some(x) = e.top {
                    b.apply_style(sheet, &[span(r0, c0, r0, c1)], &|s| s.borders.top = x);
                }
                if let Some(x) = e.bottom {
                    b.apply_style(sheet, &[span(r1, c0, r1, c1)], &|s| s.borders.bottom = x);
                }
                if let Some(x) = e.left {
                    b.apply_style(sheet, &[span(r0, c0, r1, c0)], &|s| s.borders.left = x);
                }
                if let Some(x) = e.right {
                    b.apply_style(sheet, &[span(r0, c1, r1, c1)], &|s| s.borders.right = x);
                }
                if let Some(x) = e.inside_h
                    && r1 > r0
                {
                    b.apply_style(sheet, &[span(r0, c0, r1 - 1, c1)], &|s| s.borders.bottom = x);
                    b.apply_style(sheet, &[span(r0 + 1, c0, r1, c1)], &|s| s.borders.top = x);
                }
                if let Some(x) = e.inside_v
                    && c1 > c0
                {
                    b.apply_style(sheet, &[span(r0, c0, r1, c1 - 1)], &|s| s.borders.right = x);
                    b.apply_style(sheet, &[span(r0, c0 + 1, r1, c1)], &|s| s.borders.left = x);
                }
            }
        });
    }

    pub fn borders(&mut self, preset: BorderPreset) {
        use aos_core::{Border, BorderStyle};
        let thin = Border { style: BorderStyle::Thin, color: None };
        let thick = Border { style: BorderStyle::Medium, color: None };
        if !self.allowed(Act::Format) {
            return;
        }
        let ranges = self.ranges();
        let sheet = self.sheet;
        let edges = |pick: fn(&Range) -> Range| ranges.iter().map(pick).collect::<Vec<Range>>();
        let top = |r: &Range| Range::new(r.start, CellRef::new(r.start.row, r.end.col));
        let bottom = |r: &Range| Range::new(CellRef::new(r.end.row, r.start.col), r.end);
        let left = |r: &Range| Range::new(r.start, CellRef::new(r.end.row, r.start.col));
        let right = |r: &Range| Range::new(CellRef::new(r.start.row, r.end.col), r.end);
        match preset {
            BorderPreset::None => self.book.apply_style(sheet, &ranges, &|s| s.borders = Default::default()),
            BorderPreset::All => self.book.apply_style(sheet, &ranges, &|s| {
                s.borders.left = thin;
                s.borders.right = thin;
                s.borders.top = thin;
                s.borders.bottom = thin;
            }),
            BorderPreset::Outside | BorderPreset::ThickBox => {
                let edge = if preset == BorderPreset::ThickBox { thick } else { thin };
                self.book.apply_style(sheet, &edges(top), &|s| s.borders.top = edge);
                self.book.apply_style(sheet, &edges(bottom), &|s| s.borders.bottom = edge);
                self.book.apply_style(sheet, &edges(left), &|s| s.borders.left = edge);
                self.book.apply_style(sheet, &edges(right), &|s| s.borders.right = edge);
            }
            BorderPreset::Bottom => self.book.apply_style(sheet, &edges(bottom), &|s| s.borders.bottom = thin),
            BorderPreset::Top => self.book.apply_style(sheet, &edges(top), &|s| s.borders.top = thin),
            BorderPreset::Left => self.book.apply_style(sheet, &edges(left), &|s| s.borders.left = thin),
            BorderPreset::Right => self.book.apply_style(sheet, &edges(right), &|s| s.borders.right = thin),
        }
    }

    /// Merge the current range and centre what is in it, or take a merge
    /// apart when the active cell is already in one.
    pub fn merge_and_centre(&mut self) {
        if !self.allowed(Act::Never) {
            return;
        }
        let sheet = self.sheet;
        if let Some(merged) = self.sheet_ref().merge_at(self.selection.active) {
            self.book.unmerge(sheet, merged);
            return;
        }
        let range = self.selection.current();
        if range.rows() == 1 && range.cols() == 1 {
            return;
        }
        self.book.merge(sheet, range);
        self.book.apply_style(sheet, &[range], &|s| s.h_align = HAlign::Center);
        self.select_range(range);
    }

    /// Merge the current range into one cell (`across` false) or each of
    /// its rows into one cell (`across` true), without changing alignment.
    pub fn merge_cells(&mut self, across: bool) {
        if !self.allowed(Act::Never) {
            return;
        }
        let sheet = self.sheet;
        let range = self.selection.current();
        if range.cols() == 1 && (across || range.rows() == 1) {
            return;
        }
        self.book.transaction(|b| {
            if across {
                for row in range.start.row..=range.end.row {
                    b.merge(sheet, Range::new(CellRef::new(row, range.start.col), CellRef::new(row, range.end.col)));
                }
            } else {
                b.merge(sheet, range);
            }
        });
        self.select_range(range);
    }

    /// Take apart every merged area the selection touches.
    pub fn unmerge_cells(&mut self) {
        if !self.allowed(Act::Never) {
            return;
        }
        let sheet = self.sheet;
        let range = self.with_merges(self.selection.current());
        let merged: Vec<Range> = self.sheet_ref().merges.iter().filter(|m| m.intersects(&range)).copied().collect();
        if merged.is_empty() {
            return;
        }
        self.book.transaction(|b| {
            for m in merged {
                b.unmerge(sheet, m);
            }
        });
    }

    /// Zoom so the selection fills the view, between 10% and 400% as Excel
    /// allows.
    pub fn zoom_to_selection(&mut self) {
        let (width, height) = self.view_size.get();
        let r = self.selection.current();
        let sheet = self.sheet_ref();
        let w: f32 = (r.start.col..=r.end.col).map(|c| sheet.cols.size(c)).sum();
        let h: f32 = (r.start.row..=r.end.row).map(|row| sheet.rows.size(row)).sum();
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        // Screen pixels are sheet pixels times the zoom.
        let fit = (width / w).min(height / h) * 100.0;
        self.zoom = fit.floor().clamp(10.0, 400.0) as u16;
    }

    // ---- rows, columns and cells ----------------------------------------------

    /// The rows the selection covers, as one span.
    fn row_span(&self) -> (u32, u32) {
        let r = self.selection.current();
        (r.start.row, r.end.row)
    }

    fn col_span(&self) -> (u32, u32) {
        let r = self.selection.current();
        (r.start.col, r.end.col)
    }

    /// Insert cells the size of the selection, pushing what is there down
    /// (`down`) or right.
    pub fn insert_cells(&mut self, down: bool) {
        let r = self.selection.current();
        let span = if down {
            Range::new(r.start, aos_core::CellRef::new(aos_core::MAX_ROWS - 1, r.end.col))
        } else {
            Range::new(r.start, aos_core::CellRef::new(r.end.row, aos_core::MAX_COLS - 1))
        };
        if !self.allowed(Act::Contents(&[span])) {
            return;
        }
        self.book.insert_cells(self.sheet, r, down);
        self.touched();
    }

    /// Delete the selected cells, pulling what is below up (`up`) or what is
    /// to the right across.
    pub fn delete_cells(&mut self, up: bool) {
        let r = self.selection.current();
        let span = if up {
            Range::new(r.start, aos_core::CellRef::new(aos_core::MAX_ROWS - 1, r.end.col))
        } else {
            Range::new(r.start, aos_core::CellRef::new(r.end.row, aos_core::MAX_COLS - 1))
        };
        if !self.allowed(Act::Contents(&[span])) {
            return;
        }
        self.book.delete_cells(self.sheet, r, up);
        self.touched();
    }

    pub fn insert_rows(&mut self) {
        if !self.allowed(Act::InsertRows) {
            return;
        }
        let (first, last) = self.row_span();
        self.book.insert_rows(self.sheet, first, last - first + 1);
        self.touched();
    }

    pub fn delete_rows(&mut self) {
        let (first, last) = self.row_span();
        if !self.allowed(Act::DeleteRows(first, last)) {
            return;
        }
        self.book.delete_rows(self.sheet, first, last - first + 1);
        self.touched();
    }

    pub fn insert_cols(&mut self) {
        if !self.allowed(Act::InsertColumns) {
            return;
        }
        let (first, last) = self.col_span();
        self.book.insert_cols(self.sheet, first, last - first + 1);
        self.touched();
    }

    pub fn delete_cols(&mut self) {
        let (first, last) = self.col_span();
        if !self.allowed(Act::DeleteColumns(first, last)) {
            return;
        }
        self.book.delete_cols(self.sheet, first, last - first + 1);
        self.touched();
    }

    pub fn set_col_width(&mut self, px: f32) {
        if !self.allowed(Act::FormatColumns) {
            return;
        }
        let (first, last) = self.col_span();
        self.book.set_col_width(self.sheet, first, last, px.clamp(0.0, 2000.0));
    }

    pub fn set_row_height(&mut self, px: f32) {
        if !self.allowed(Act::FormatRows) {
            return;
        }
        let (first, last) = self.row_span();
        self.book.set_row_height(self.sheet, first, last, px.clamp(0.0, 600.0));
    }

    pub fn hide(&mut self, rows: bool) {
        if !self.allowed(if rows { Act::FormatRows } else { Act::FormatColumns }) {
            return;
        }
        let (first, last) = if rows { self.row_span() } else { self.col_span() };
        self.book.set_hidden(self.sheet, rows, first, last, true);
    }

    /// Show the rows or columns of the selection. The neighbours are taken in
    /// too, so selecting either side of a hidden column and choosing Unhide
    /// brings it back, as Excel's does.
    pub fn unhide(&mut self, rows: bool) {
        if !self.allowed(if rows { Act::FormatRows } else { Act::FormatColumns }) {
            return;
        }
        let (first, last) = if rows { self.row_span() } else { self.col_span() };
        self.book.set_hidden(self.sheet, rows, first.saturating_sub(1), last + 1, false);
    }

    pub fn fill_down(&mut self) {
        let range = self.selection.current();
        if !self.allowed(Act::Contents(&[range])) {
            return;
        }
        if range.rows() < 2 {
            if range.start.row == 0 {
                return;
            }
            // A single row takes the row above, as Ctrl+D does in Excel.
            let source = Range::new(
                CellRef::new(range.start.row - 1, range.start.col),
                CellRef::new(range.start.row - 1, range.end.col),
            );
            self.book.fill(self.sheet, source, Range::new(source.start, range.end));
        } else {
            let source = Range::new(range.start, CellRef::new(range.start.row, range.end.col));
            self.book.fill(self.sheet, source, range);
        }
        self.touched();
    }

    pub fn fill_right(&mut self) {
        let range = self.selection.current();
        if !self.allowed(Act::Contents(&[range])) {
            return;
        }
        if range.cols() < 2 {
            if range.start.col == 0 {
                return;
            }
            let source = Range::new(
                CellRef::new(range.start.row, range.start.col - 1),
                CellRef::new(range.end.row, range.start.col - 1),
            );
            self.book.fill(self.sheet, source, Range::new(source.start, range.end));
        } else {
            let source = Range::new(range.start, CellRef::new(range.end.row, range.start.col));
            self.book.fill(self.sheet, source, range);
        }
        self.touched();
    }

    /// The fill handle let go: the selection is the source, `target` where
    /// it was dragged to.
    pub fn fill_to(&mut self, target: Range) {
        let source = self.selection.current();
        if target == source || !self.allowed(Act::Contents(&[target])) {
            return;
        }
        self.book.fill(self.sheet, source, target);
        self.select_range(target);
        self.touched();
    }

    pub fn autosum(&mut self, func: &str) {
        let range = self.selection.current();
        if !self.allowed(Act::Contents(&[range])) {
            return;
        }
        if let Some(cell) = self.book.autosum(self.sheet, range, func) {
            self.select_cell(cell);
        }
        self.touched();
    }

    // ---- sort and filter ------------------------------------------------------

    /// The range a sort or a filter acts on: the selection when it is more
    /// than one cell, otherwise the block of data around the active cell, as
    /// Excel picks it.
    pub fn data_region(&self) -> Range {
        let range = self.selection.current();
        if range.rows() > 1 || range.cols() > 1 {
            let used = self.sheet_ref().used_range().unwrap_or(range);
            // A whole column selected means the data in it, not a million rows.
            return Range::new(
                range.start,
                CellRef::new(range.end.row.min(used.end.row), range.end.col.min(used.end.col)),
            );
        }
        current_region(self.sheet_ref(), self.selection.active)
    }

    /// Whether the first row of `range` looks like headings: text over a
    /// column whose second row is not text, which is the guess Excel makes.
    pub fn looks_like_header(&self, range: Range) -> bool {
        if range.rows() < 2 {
            return false;
        }
        let sheet = self.sheet;
        (range.start.col..=range.end.col).any(|col| {
            let top = self.book.value(sheet, CellRef::new(range.start.row, col));
            let next = self.book.value(sheet, CellRef::new(range.start.row + 1, col));
            matches!(top, aos_core::Value::Text(_)) && !matches!(next, aos_core::Value::Text(_))
        })
    }

    pub fn sort(&mut self, ascending: bool) {
        let range = self.data_region();
        let header = self.looks_like_header(range);
        let col = self.selection.active.col.clamp(range.start.col, range.end.col);
        let sheet = self.sheet;
        if !self.allowed(Act::Sort(range)) {
            return;
        }
        self.apply(|book| book.sort(sheet, range, &[(col, ascending)], header));
        self.note(format!("Sorted {}", range.a1()));
    }

    pub fn sort_by(&mut self, range: Range, col: u32, ascending: bool, header: bool) {
        let sheet = self.sheet;
        self.apply(|book| book.sort(sheet, range, &[(col, ascending)], header));
    }

    pub fn toggle_filter(&mut self) {
        if !self.allowed(Act::Never) {
            return;
        }
        if self.sheet_ref().filter.is_some() {
            self.book.set_filter(self.sheet, None);
            self.note("Filter off");
        } else {
            let range = self.data_region();
            self.book.set_filter(self.sheet, Some(range));
            self.note(format!("Filter on {}", range.a1()));
        }
    }

    // ---- sheets -----------------------------------------------------------------

    pub fn add_sheet(&mut self) {
        if !self.allowed(Act::Structure) {
            return;
        }
        let at = self.sheet + 1;
        let index = self.book.add_sheet(at);
        self.sheet = index;
        self.selection = Selection::at(CellRef::new(0, 0));
    }

    pub fn delete_sheet(&mut self, index: usize) {
        if !self.allowed(Act::Structure) {
            return;
        }
        if self.book.delete_sheet(index) {
            self.sheet = self.sheet.min(self.book.sheets().len() - 1);
            self.selection = Selection::at(CellRef::new(0, 0));
            self.touched();
        } else {
            self.note("A workbook must keep at least one sheet");
        }
    }

    pub fn move_sheet(&mut self, from: usize, to: usize) {
        if !self.allowed(Act::Structure) {
            return;
        }
        let count = self.book.sheets().len();
        if from >= count || to >= count || from == to {
            return;
        }
        self.book.move_sheet(from, to);
        if self.sheet == from {
            self.sheet = to;
        } else if from < self.sheet && to >= self.sheet {
            self.sheet -= 1;
        } else if from > self.sheet && to <= self.sheet {
            self.sheet += 1;
        }
    }

    // ---- view --------------------------------------------------------------------

    /// Freeze above and left of the active cell, or unfreeze.
    pub fn freeze_here(&mut self) {
        let at = if self.sheet_ref().freeze.is_some() { None } else { Some(self.selection.active) };
        self.book.set_freeze(self.sheet, at);
    }

    pub fn freeze(&mut self, at: Option<CellRef>) {
        self.book.set_freeze(self.sheet, at);
    }

    pub fn toggle_gridlines(&mut self) {
        let on = !self.sheet_ref().show_gridlines;
        self.book.set_gridlines(self.sheet, on);
    }

    pub fn zoom_in(&mut self) {
        self.zoom = ZOOM_STEPS.iter().copied().find(|z| *z > self.zoom).unwrap_or(self.zoom);
    }

    pub fn zoom_out(&mut self) {
        self.zoom = ZOOM_STEPS.iter().rev().copied().find(|z| *z < self.zoom).unwrap_or(self.zoom);
    }

    /// The zoom as a factor for drawing.
    pub fn scale(&self) -> f32 {
        f32::from(self.zoom) / 100.0
    }

    /// Go to a reference typed in the name box or the Go To dialog: a cell, a
    /// range, `Sheet2!B4`, or a defined name. False when it names nothing.
    pub fn go_to(&mut self, text: &str) -> bool {
        self.go_to_within(text, 0)
    }

    fn go_to_within(&mut self, text: &str, depth: u8) -> bool {
        let text = text.trim();
        let (sheet, target) = match text.rsplit_once('!') {
            Some((sheet, target)) => {
                let sheet = sheet.trim_matches('\'').replace("''", "'");
                match self.book.sheets().iter().position(|s| s.name.eq_ignore_ascii_case(&sheet)) {
                    Some(index) => (index, target.replace('$', "")),
                    None => return false,
                }
            }
            None => (self.sheet, text.replace('$', "")),
        };
        if let Some(range) = Range::parse(&target) {
            self.select_sheet(sheet);
            self.select_range(range);
            return true;
        }
        // A name refers to a range, perhaps through another name; a few hops
        // is plenty, and the bound stops two names naming each other.
        if depth > 4 {
            return false;
        }
        let named = self
            .book
            .names()
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(&target))
            .map(|n| n.refers_to.clone());
        match named {
            Some(refers) => self.go_to_within(&refers, depth + 1),
            None => false,
        }
    }

    pub fn define_name(&mut self, name: &str) -> Result<(), String> {
        let range = self.selection.current();
        let sheet = &self.sheet_ref().name;
        let refers = format!("'{}'!{}", sheet.replace('\'', "''"), absolute(range));
        self.book.define_name(name, &refers)
    }

    pub fn recalculate(&mut self) {
        self.book.recalc_all();
        self.note("Calculated");
    }

    /// Count, how many of those are numbers, and their sum, for the status
    /// bar. Nothing while a single cell is selected, as in Excel.
    pub fn selection_summary(&self) -> Option<(usize, usize, f64)> {
        let sheet = self.sheet_ref();
        let mut count = 0;
        let mut numbers = 0;
        let mut sum = 0.0;
        for range in &self.selection.ranges {
            for (_, cell) in sheet.cells_in(*range) {
                match cell.value {
                    aos_core::Value::Empty => {}
                    aos_core::Value::Number(n) => {
                        count += 1;
                        numbers += 1;
                        sum += n;
                    }
                    _ => count += 1,
                }
            }
        }
        (count > 1).then_some((count, numbers, sum))
    }

    // ---- preferences --------------------------------------------------------------

    pub fn settings(&self) -> crate::settings::Settings {
        crate::settings::Settings {
            core: alterion_shell::settings::CoreSettings {
                user_name: self.user_name.clone(),
                user_initials: self.user_initials.clone(),
                company: self.company.clone(),
                theme: self.theme,
                idp_issuer: self.idp_issuer.clone(),
                idp_client_id: self.idp_client_id.clone(),
                idp_account_url: self.idp_account_url.clone(),
                sign_in: self.sign_in,
                licence_acknowledged: self.licence_acknowledged.clone(),
                licence_acknowledged_at: self.licence_acknowledged_at.clone(),
                last_version: self.last_version.clone(),
                patch_notes: self.patch_notes,
                support_page: self.support_page,
                update_check: self.update_check,
                skip_version: self.skip_version.clone(),
                recent_fonts: self.recent_fonts.clone(),
            },
            show_formula_bar: self.show_formula_bar,
            show_headings: self.show_headings,
            enter_moves: self.enter_moves,
            keys: self.keys.clone(),
        }
    }

    fn apply_settings(&mut self, mut settings: crate::settings::Settings) {
        // The one moment the running version is news: a skip this copy has
        // already gone past means somebody updated by another route.
        settings.forget_a_spent_skip(crate::identity::IDENTITY.version);
        let crate::settings::Settings { core, show_formula_bar, show_headings, enter_moves, keys } = settings;
        self.user_name = core.user_name;
        self.user_initials = core.user_initials;
        self.company = core.company;
        self.theme = core.theme;
        self.show_formula_bar = show_formula_bar;
        self.show_headings = show_headings;
        self.enter_moves = enter_moves;
        self.idp_issuer = core.idp_issuer;
        self.idp_client_id = core.idp_client_id;
        self.idp_account_url = core.idp_account_url;
        self.sign_in = core.sign_in;
        self.licence_acknowledged = core.licence_acknowledged;
        self.licence_acknowledged_at = core.licence_acknowledged_at;
        self.last_version = core.last_version;
        self.patch_notes = core.patch_notes;
        self.support_page = core.support_page;
        self.update_check = core.update_check;
        self.recent_fonts = core.recent_fonts;
        self.skip_version = core.skip_version;
        self.keys = keys;
    }

    // ---- the licence, what changed, and the ask ---------------------------------

    /// Work out which start up pages this launch owes, and record the version
    /// it is running as.
    pub fn begin_greetings(&mut self) {
        let settings = self.settings();
        self.greetings = crate::welcome::on_start(&settings, crate::identity::IDENTITY.version);
        self.last_version = crate::identity::IDENTITY.version.to_string();
    }

    /// The licence has been read. Recorded with the version it was shown for
    /// and the moment.
    pub fn acknowledge_licence(&mut self) {
        self.licence_acknowledged = crate::identity::IDENTITY.version.to_string();
        self.licence_acknowledged_at = chrono::Utc::now().to_rfc3339();
        self.greeting_answered();
    }

    /// Done with whichever page was in front.
    pub fn greeting_answered(&mut self) {
        if !self.greetings.is_empty() {
            self.greetings.remove(0);
        }
    }

    /// Open the support page because somebody went looking for it.
    pub fn show_support(&mut self) {
        self.backstage = None;
        self.greetings.insert(0, crate::welcome::Greeting::Support { after_update: false });
    }

    // ---- updates ------------------------------------------------------------------

    /// What a check came back with.
    pub fn update_landed(&mut self, outcome: Result<Option<alterion_shell::updates::Found>, String>) {
        self.updating = false;
        match outcome {
            Ok(Some(found)) if crate::settings::is_skipped(&self.skip_version, &found.version) => {
                self.update_found = None;
                self.update_message = Some(format!(
                    "Version {} is available. You chose to skip it, so it is not offered. \
                     Options, under General, offers it again.",
                    found.version
                ));
            }
            Ok(Some(found)) => {
                self.note(format!("Version {} is available", found.version));
                self.update_message = None;
                self.update_found = Some(found);
            }
            Ok(None) => {
                self.update_found = None;
                self.update_message =
                    Some(format!("Version {} is the newest there is.", crate::identity::IDENTITY.version));
            }
            Err(why) => {
                self.update_found = None;
                self.update_message = Some(why);
            }
        }
    }

    /// Why an update cannot be installed at this moment, if it cannot.
    pub fn update_blocked(&self) -> Option<String> {
        if self.dirty() {
            return Some(
                "This workbook has unsaved changes. Save it first, because installing an update \
                 replaces the running program."
                    .into(),
            );
        }
        if self.updating {
            return Some("An update is already being fetched.".into());
        }
        self.update_found.as_ref().and_then(|found| found.why_not())
    }

    /// Never offer this particular release again.
    pub fn skip_the_found_version(&mut self) {
        let Some(found) = self.update_found.take() else {
            return;
        };
        self.note(format!("Version {} will not be offered again. Later versions still will.", found.version));
        self.skip_version = found.version;
        self.update_message = None;
    }

    /// Withdraw a skip, so the version it named is offered again.
    pub fn offer_the_skipped_version_again(&mut self) {
        if self.skip_version.is_empty() {
            return;
        }
        self.note(format!("Version {} will be offered again at the next check.", self.skip_version));
        self.skip_version.clear();
    }

    /// What an install came back with.
    pub fn install_landed(&mut self, outcome: Result<alterion_shell::updates::Installed, String>) {
        self.updating = false;
        match outcome {
            Ok(installed) => {
                self.update_message = Some(match &installed {
                    alterion_shell::updates::Installed::Replaced { kept } => format!(
                        "The new version is in place and starts the next time you open this \
                         application. The previous one has been kept at {}.",
                        kept.display()
                    ),
                    alterion_shell::updates::Installed::Downloaded { .. } => {
                        "The installer has been downloaded and checked against its published \
                         checksum. Installing closes this application, which is what frees its \
                         files to be replaced, and starts the new version when it is done."
                            .into()
                    }
                });
                self.update_ready = Some(installed);
                self.update_found = None;
            }
            Err(why) => self.update_message = Some(why),
        }
    }

    // ---- the account ----------------------------------------------------------------

    /// Pick up the last run's sign in. Reads the store and no more, so start
    /// up is never held up by a server that is slow or absent.
    pub fn restore_session(&mut self) {
        let Some(session) = crate::cloud::restore() else {
            return;
        };
        crate::applog::applog!("restore: signed in as {}", session.account().name);
        self.account = Some(session.account().clone());
        self.device = describe_device();
        self.session = Some(session);
    }

    /// The name shown against this person: the account's while there is one,
    /// what was typed in Options otherwise.
    pub fn display_name(&self) -> String {
        match self.account.as_ref() {
            Some(account) if !account.name.trim().is_empty() => account.name.trim().to_string(),
            _ => self.user_name.trim().to_string(),
        }
    }

    /// Where Manage account opens, if there is anywhere to open.
    pub fn account_page_url(&self) -> Option<String> {
        let issuer = match self.session.as_ref() {
            Some(session) => session.issuer().to_string(),
            None => self.idp_issuer.clone(),
        };
        crate::cloud::account_page(&issuer, &self.idp_account_url)
    }

    /// Which provider this sign in came from, and how long the current pass
    /// has left.
    pub fn session_summary(&self) -> Option<(String, String)> {
        let session = self.session.as_ref()?;
        Some((
            session.issuer().to_string(),
            session.expires_at().naive_local().format("%Y-%m-%d %H:%M").to_string(),
        ))
    }

    /// Take the session for a worker, and say what it is doing.
    pub fn hand_over(&mut self, working: Working) -> Option<crate::cloud::Session> {
        if self.working.is_some() {
            return None;
        }
        let session = self.session.take()?;
        self.working = Some(working);
        self.cloud_message = None;
        Some(session)
    }

    /// Take the session back when the work is done.
    pub fn hand_back(&mut self, session: crate::cloud::Session) {
        self.account = Some(session.account().clone());
        self.session = Some(session);
        self.working = None;
    }

    /// A worker that never came back. The session went with it, so what is
    /// left is whatever the store holds.
    pub fn worker_lost(&mut self, what: &str) {
        self.working = None;
        self.cloud_message = Some(format!("{what} stopped unexpectedly. Try it again."));
        if self.session.is_none() {
            self.restore_session();
        }
    }

    /// What is missing before a sign in can be started, if anything.
    pub fn sign_in_blocked(&self) -> Option<&'static str> {
        if self.idp_issuer.trim().is_empty() {
            return Some("Fill in the identity provider address first.");
        }
        if self.idp_client_id.trim().is_empty() {
            return Some("Fill in the client ID first.");
        }
        if self.working.is_some() {
            return Some("Something else is talking to the server. Wait for it to finish.");
        }
        None
    }

    /// Hand over what a sign in needs, and mark this copy as waiting.
    pub fn start_sign_in(&mut self) -> Option<(String, String)> {
        if self.sign_in_blocked().is_some() {
            return None;
        }
        self.working = Some(Working::SigningIn);
        self.cloud_message = None;
        Some((self.idp_issuer.trim().to_string(), self.idp_client_id.trim().to_string()))
    }

    pub fn sign_in_landed(&mut self, outcome: Result<crate::cloud::Session, crate::cloud::SignInError>) {
        self.working = None;
        match outcome {
            Ok(session) => {
                let account = session.account().clone();
                let who = if account.email.is_empty() { account.name.clone() } else { account.email.clone() };
                self.device = describe_device();
                self.account = Some(account);
                self.session = Some(session);
                self.cloud_message = Some(format!("Signed in as {who}."));
                self.status = format!("Signed in as {who}");
            }
            Err(error) => self.cloud_message = Some(error.to_string()),
        }
    }

    pub fn sign_out_landed(&mut self, outcome: Result<(), String>) {
        self.working = None;
        self.session = None;
        self.account = None;
        self.device = None;
        self.cloud_message = Some(match outcome {
            Ok(()) => "Signed out. Nothing has been removed from this machine.".to_string(),
            Err(why) => why,
        });
        self.status = "Signed out".into();
    }

    pub fn close_menu(&mut self) {
        self.context_menu = None;
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// What an unsaved, unnamed workbook is called, as Excel calls its first one.
pub const UNTITLED: &str = "Book1";

/// The default font size, in points, when a cell does not say.
pub const DEFAULT_POINTS: f32 = 11.0;

fn clamp(cell: CellRef) -> CellRef {
    CellRef::new(cell.row.min(aos_core::MAX_ROWS - 1), cell.col.min(aos_core::MAX_COLS - 1))
}

/// A range written with `$` on both ends, the way a defined name holds one.
pub fn absolute(range: Range) -> String {
    let cell = |c: CellRef| format!("${}${}", aos_core::col_name(c.col), c.row + 1);
    if range.start == range.end {
        cell(range.start)
    } else {
        format!("{}:{}", cell(range.start), cell(range.end))
    }
}

/// The block of filled cells around `cell`, bounded by empty rows and columns,
/// which is what Excel's Ctrl+A and Sort pick when one cell is selected.
/// What Go To Special selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Notes,
    Constants,
    Formulas,
    Errors,
    Blanks,
    CurrentRegion,
    LastCell,
    VisibleCells,
}

impl Special {
    pub const ALL: [(Special, &'static str); 8] = [
        (Special::Notes, "Notes and comments"),
        (Special::Constants, "Constants"),
        (Special::Formulas, "Formulas"),
        (Special::Errors, "Formulas that give errors"),
        (Special::Blanks, "Blanks"),
        (Special::CurrentRegion, "Current region"),
        (Special::LastCell, "Last cell"),
        (Special::VisibleCells, "Visible cells only"),
    ];
}

/// Cells as ranges: runs along each row, then runs of rows with the same
/// columns joined into blocks, so a column of blanks is one range.
pub fn cells_to_ranges(mut cells: Vec<CellRef>) -> Vec<Range> {
    cells.sort_by_key(|c| (c.row, c.col));
    cells.dedup();
    let mut runs: Vec<Range> = Vec::new();
    for c in cells {
        match runs.last_mut() {
            Some(r) if r.end.row == c.row && r.end.col + 1 == c.col => r.end.col = c.col,
            _ => runs.push(Range::cell(c)),
        }
    }
    let mut blocks: Vec<Range> = Vec::new();
    for run in runs {
        if let Some(b) = blocks
            .iter_mut()
            .rev()
            .take_while(|b| b.end.row + 1 >= run.start.row)
            .find(|b| b.end.row + 1 == run.start.row && b.start.col == run.start.col && b.end.col == run.end.col)
        {
            b.end.row = run.end.row;
        } else {
            blocks.push(run);
        }
    }
    blocks
}

/// Every cell of `area` on `sheet` that `kind` picks.
pub fn special_cells(book: &Book, sheet: usize, area: Range, kind: Special) -> Vec<CellRef> {
    let s = book.sheet(sheet);
    match kind {
        Special::Notes => {
            let n = &s.notes;
            n.notes.keys().chain(n.threads.keys()).copied().filter(|c| area.contains(*c)).collect()
        }
        Special::Constants => s.cells_in(area).filter(|(_, c)| c.formula.is_none() && c.value != aos_core::Value::Empty).map(|(at, _)| at).collect(),
        Special::Formulas => s.cells_in(area).filter(|(_, c)| c.formula.is_some()).map(|(at, _)| at).collect(),
        Special::Errors => s
            .cells_in(area)
            .filter(|(_, c)| c.formula.is_some() && matches!(c.value, aos_core::Value::Error(_)))
            .map(|(at, _)| at)
            .collect(),
        Special::Blanks => {
            // Blanks within the cells in use, not the million rows below.
            let Some(used) = s.used_range().and_then(|u| u.intersection(&area)) else { return Vec::new() };
            if used.area() > 2_000_000 {
                return Vec::new();
            }
            let mut out = Vec::new();
            for row in used.start.row..=used.end.row {
                for col in used.start.col..=used.end.col {
                    let at = CellRef::new(row, col);
                    if s.get(at).is_none_or(|c| c.value == aos_core::Value::Empty && c.formula.is_none()) {
                        out.push(at);
                    }
                }
            }
            out
        }
        Special::CurrentRegion | Special::LastCell | Special::VisibleCells => Vec::new(),
    }
}

pub fn current_region(sheet: &aos_core::Sheet, cell: CellRef) -> Range {
    let filled = |r: Range| sheet.cells_in(r).any(|(_, c)| c.value != aos_core::Value::Empty || c.formula.is_some());
    let mut range = Range::cell(cell);
    loop {
        let mut grown = range;
        let top = grown.start.row.saturating_sub(1);
        let left = grown.start.col.saturating_sub(1);
        let bottom = (grown.end.row + 1).min(aos_core::MAX_ROWS - 1);
        let right = (grown.end.col + 1).min(aos_core::MAX_COLS - 1);
        if grown.start.row > 0 && filled(Range::new(CellRef::new(top, left), CellRef::new(top, right))) {
            grown.start.row = top;
        }
        if bottom > grown.end.row && filled(Range::new(CellRef::new(bottom, left), CellRef::new(bottom, right))) {
            grown.end.row = bottom;
        }
        if grown.start.col > 0 && filled(Range::new(CellRef::new(top, left), CellRef::new(bottom, left))) {
            grown.start.col = left;
        }
        if right > grown.end.col && filled(Range::new(CellRef::new(top, right), CellRef::new(bottom, right))) {
            grown.end.col = right;
        }
        if grown == range {
            return range;
        }
        range = grown;
    }
}

/// One more or one fewer decimal place on a number format.
///
/// General has no decimals to step, so it is first turned into the format that
/// shows the value as General would, as Excel does.
pub fn step_decimals(code: &str, by: i32, value: &aos_core::Value) -> String {
    let code = if code.is_empty() || code.eq_ignore_ascii_case("general") {
        let places = match value {
            aos_core::Value::Number(n) => {
                let shown = aos_core::numfmt::format_value(&aos_core::Value::Number(*n), "General", false).text;
                shown.split_once('.').map(|(_, d)| d.chars().take_while(char::is_ascii_digit).count()).unwrap_or(0)
            }
            _ => 0,
        };
        if places == 0 { "0".to_string() } else { format!("0.{}", "0".repeat(places)) }
    } else {
        code.to_string()
    };
    // Each section of the format is stepped alike, so a negative section in red
    // keeps the same number of places as the positive one.
    code.split(';').map(|section| step_section(section, by)).collect::<Vec<_>>().join(";")
}

fn step_section(section: &str, by: i32) -> String {
    let chars: Vec<char> = section.chars().collect();
    let is_place = |c: char| matches!(c, '0' | '#' | '?');
    // The last digit placeholder ends the number; whatever follows (a percent
    // sign, a closing bracket) is kept as it is.
    let Some(last) = chars.iter().rposition(|c| is_place(*c)) else {
        return section.to_string();
    };
    let head: String = chars[..=last].iter().collect();
    let tail: String = chars[last + 1..].iter().collect();
    let dot = head.rfind('.');
    let mut out = head;
    if by > 0 {
        if dot.is_some() {
            out.push('0');
        } else {
            out.push_str(".0");
        }
    } else if let Some(dot) = dot {
        // Drop one decimal place; drop the point too once none are left.
        out.pop();
        if out.len() == dot + 1 {
            out.pop();
        }
    }
    out + &tail
}

/// Start with the settings, and with whatever account the last run left.
pub fn from_command_line() -> AppState {
    let mut state = AppState::new();
    state.apply_settings(crate::settings::Settings::load());
    if state.sign_in {
        state.restore_session();
    } else {
        crate::applog::applog!("restore: signing in is switched off, so no session is read");
    }
    state.begin_greetings();
    state
}

/// The workbook the command line asked for, if it asked for one. Kept back
/// rather than opened where the state is built, so a large workbook's parse
/// is never what keeps the window black.
pub fn asked_for_on_the_command_line() -> Option<crate::handoff::Handed> {
    std::env::args().nth(1).as_deref().and_then(crate::handoff::Handed::from_argument)
}

impl AppState {
    /// Open what the command line asked for, once there is something on screen.
    pub fn open_what_was_asked(&mut self, asked: crate::handoff::Handed) {
        match asked {
            crate::handoff::Handed::Path(path) => self.open_workbook(path),
            // A link is a shared document on a server, and Open Sheets has
            // none yet: the argument is ignored and the window opens as it
            // would with nothing asked.
            crate::handoff::Handed::Link(_) => {}
        }
        self.splash = false;
    }
}

// ---- recent file list -----------------------------------------------------------

fn recent_path() -> Option<PathBuf> {
    crate::settings::config_root().map(|dir| dir.join("recent.json"))
}

fn load_recent() -> Vec<RecentEntry> {
    let Some(path) = recent_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(paths) = serde_json::from_str::<Vec<String>>(&text) else {
        return Vec::new();
    };
    paths
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .map(|path| RecentEntry {
            name: path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| UNTITLED.into()),
            path,
        })
        .collect()
}

fn save_recent(entries: &[RecentEntry]) {
    let Some(path) = recent_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let paths: Vec<String> = entries.iter().map(|e| e.path.to_string_lossy().to_string()).collect();
    if let Ok(text) = serde_json::to_string_pretty(&paths) {
        let _ = std::fs::write(path, text);
    }
}

/// A name beside `path` that is not taken: `book.xlsx` becomes `book (1).xlsx`.
///
/// Bounded, because a folder containing every name up to the bound is a
/// stranger situation than one more overwrite prompt.
pub fn free_name_beside(path: &std::path::Path) -> Option<PathBuf> {
    if !path.exists() {
        return Some(path.to_path_buf());
    }
    let parent = path.parent().unwrap_or(std::path::Path::new("."));
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let extension = path.extension().map(|e| e.to_string_lossy().to_string());
    for n in 1..=999u32 {
        let mut name = format!("{stem} ({n})");
        if let Some(extension) = &extension {
            name.push('.');
            name.push_str(extension);
        }
        let candidate = parent.join(name);
        if !candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

/// The user's home folder.
///
/// `HOME` is a Unix variable. Windows does not set it and uses `USERPROFILE`,
/// so both are asked for, in the order that suits the platform.
pub fn home_dir() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["USERPROFILE", "HOME"] } else { &["HOME", "USERPROFILE"] };
    for name in names {
        if let Some(value) = std::env::var_os(name) {
            let path = PathBuf::from(value);
            if !path.as_os_str().is_empty() {
                return Some(path);
            }
        }
    }
    match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
        (Some(drive), Some(rest)) => {
            let mut path = drive;
            path.push(rest);
            Some(PathBuf::from(path))
        }
        _ => None,
    }
}

/// The default folder the Save As and Open panes start in: Documents when
/// there is one, the home folder otherwise.
pub fn documents_dir() -> PathBuf {
    let Some(home) = home_dir() else {
        return PathBuf::from(".");
    };
    let documents = home.join("Documents");
    if documents.is_dir() { documents } else { home }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new workbook's state, with the application named first, as `main`
    /// names it, since the state reaches into the shell.
    fn fresh() -> AppState {
        crate::named();
        AppState::new()
    }

    fn cell(at: &str) -> CellRef {
        CellRef::parse(at).expect("a cell reference")
    }

    #[test]
    fn cells_join_into_blocks() {
        let cells = ["A1", "B1", "A2", "B2", "D2", "A4"].map(cell).to_vec();
        let got: Vec<String> = cells_to_ranges(cells).iter().map(|r| r.a1()).collect();
        assert_eq!(got, vec!["A1:B2", "D2", "A4"]);
    }

    #[test]
    fn go_to_special_finds_formulas_constants_and_blanks() {
        let mut s = fresh();
        s.book.set_input(0, cell("A1"), "1").unwrap();
        s.book.set_input(0, cell("A2"), "=A1/0").unwrap();
        s.book.set_input(0, cell("B3"), "x").unwrap();
        assert!(s.go_to_special(Special::Formulas));
        assert_eq!(s.selection.ranges, vec![Range::cell(cell("A2"))]);
        s.select_range(Range::cell(cell("A1")));
        assert!(s.go_to_special(Special::Constants));
        assert_eq!(s.selection.ranges.len(), 2);
        s.select_range(Range::cell(cell("A1")));
        assert!(s.go_to_special(Special::Errors));
        s.select_range(Range::cell(cell("A1")));
        assert!(s.go_to_special(Special::Blanks));
        let blanks: Vec<String> = s.selection.ranges.iter().map(|r| r.a1()).collect();
        assert_eq!(blanks, vec!["B1:B2", "A3"]);
        s.select_range(Range::cell(cell("A1")));
        assert!(!s.go_to_special(Special::Notes));
        assert!(s.go_to_special(Special::LastCell));
        assert_eq!(s.selection.active, cell("B3"));
    }

    fn range(at: &str) -> Range {
        Range::parse(at).expect("a range")
    }

    fn typed(state: &mut AppState, at: &str, text: &str) {
        let sheet = state.sheet;
        state.book.set_input(sheet, cell(at), text).expect("accepted");
    }

    #[test]
    fn apply_makes_one_undo_step_of_several_edits() {
        let mut state = fresh();
        state.apply(|book| {
            book.set_input(0, cell("A1"), "1").expect("accepted");
            book.set_input(0, cell("A2"), "2").expect("accepted");
        });
        state.undo();
        assert!(state.book.sheet(0).get(cell("A1")).is_none());
        assert!(state.book.sheet(0).get(cell("A2")).is_none());
        assert!(!state.book.can_undo());
    }

    #[test]
    fn a_tab_with_nothing_on_it_yet_is_not_shown() {
        assert_eq!(RibbonTab::shown().contains(&RibbonTab::PageLayout), crate::pagelayout::READY);
        assert_eq!(RibbonTab::shown().contains(&RibbonTab::Review), crate::review::READY);
        assert!(RibbonTab::shown().contains(&RibbonTab::Home));
    }

    #[test]
    fn the_browser_offers_what_can_be_read_and_saves_only_what_can_be_written() {
        assert!(offered_in_browser(std::path::Path::new("a.xlsx"), true));
        assert!(offered_in_browser(std::path::Path::new("a.XLS"), false));
        assert!(!offered_in_browser(std::path::Path::new("a.xls"), true));
        assert!(offered_in_browser(std::path::Path::new("a.csv"), true));
        assert!(!offered_in_browser(std::path::Path::new("notes.txt"), false));
    }

    #[test]
    fn enter_cycles_inside_a_selection_and_steps_outside_one() {
        let mut state = fresh();
        state.select_range(range("A1:B2"));
        state.advance(Step::Down);
        assert_eq!(state.active(), cell("A2"));
        state.advance(Step::Down);
        assert_eq!(state.active(), cell("B1"));
        state.select_cell(cell("C3"));
        state.advance(Step::Right);
        assert_eq!(state.active(), cell("D3"));
    }

    #[test]
    fn shift_extends_from_the_anchor() {
        let mut state = fresh();
        state.select_cell(cell("B2"));
        state.step(1, 0, true);
        state.step(0, 1, true);
        assert_eq!(state.selection.current(), range("B2:C3"));
        assert_eq!(state.active(), cell("B2"));
    }

    #[test]
    fn ctrl_arrow_runs_to_the_edge_of_the_data() {
        let mut state = fresh();
        for at in ["A1", "A2", "A3"] {
            typed(&mut state, at, "1");
        }
        state.select_cell(cell("A1"));
        state.jump(1, 0, false);
        assert_eq!(state.active(), cell("A3"));
    }

    #[test]
    fn the_current_region_stops_at_an_empty_row_and_column() {
        let mut state = fresh();
        for at in ["A1", "B1", "A2", "B2", "D5"] {
            typed(&mut state, at, "1");
        }
        assert_eq!(current_region(state.sheet_ref(), cell("A1")), range("A1:B2"));
    }

    #[test]
    fn a_saved_workbook_reads_clean_and_an_edit_reads_dirty_again() {
        let mut state = fresh();
        assert!(!state.dirty());
        typed(&mut state, "A1", "5");
        assert!(state.dirty());
    }

    #[test]
    fn decimals_step_up_and_down_through_the_format() {
        let empty = aos_core::Value::Empty;
        assert_eq!(step_decimals("0", 1, &empty), "0.0");
        assert_eq!(step_decimals("0.00", -1, &empty), "0.0");
        assert_eq!(step_decimals("0.0", -1, &empty), "0");
        assert_eq!(step_decimals("#,##0.00;[Red]-#,##0.00", 1, &empty), "#,##0.000;[Red]-#,##0.000");
        assert_eq!(step_decimals("0%", 1, &empty), "0.0%");
        assert_eq!(step_decimals("General", 1, &aos_core::Value::Number(1.5)), "0.00");
    }

    #[test]
    fn go_to_reads_cells_ranges_sheets_and_names() {
        let mut state = fresh();
        assert!(state.go_to("C7"));
        assert_eq!(state.active(), cell("C7"));
        assert!(state.go_to("B2:D4"));
        assert_eq!(state.selection.current(), range("B2:D4"));
        state.define_name("Totals").expect("a fresh name");
        state.select_cell(CellRef::new(0, 0));
        assert!(state.go_to("totals"));
        assert_eq!(state.selection.current(), range("B2:D4"));
        assert!(!state.go_to("Nowhere!A1"));
    }

    #[test]
    fn a_formula_that_will_not_parse_keeps_the_edit_open() {
        let mut state = fresh();
        state.editing = Some(Editing { sheet: 0, cell: CellRef::new(0, 0), enter_mode: true, point: None });
        assert!(!state.commit("=SUM(", Step::Down));
        assert!(state.editing.is_some());
        assert!(matches!(state.dialog, Some(Dialog::Message { .. })));
    }

    #[test]
    fn ctrl_enter_writes_the_formula_into_every_cell_with_its_references_moving() {
        let mut state = fresh();
        typed(&mut state, "A1", "1");
        typed(&mut state, "A2", "2");
        state.select_range(range("B1:B2"));
        state.editing = Some(Editing { sheet: 0, cell: cell("B1"), enter_mode: true, point: None });
        assert!(state.commit_everywhere("=A1*10"));
        assert_eq!(state.book.value(0, cell("B2")), &aos_core::Value::Number(20.0));
    }
}
